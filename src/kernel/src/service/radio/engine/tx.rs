//! Unified TX Control, PTT Arbitration, 1750 Hz Tone Burst & TX Safety Guards.

use super::super::channel::VfoSlot;
use super::super::claims::{Actor, ClaimIntent, RfRes, claim_flags, tier};
use super::super::event::RadioEvent;
use super::super::tone::{CssTailMode, SubaudibleTone};
use super::super::tx::{
    PttMode, PttOutcome, RadioEnv, ThermalAction, TxPayload, TxPhase, TxRefusal, eval_thermal,
};
use super::super::watch::CrossBandMode;
use super::super::{RadioService, RfLedState};
use super::Radio;

impl<R: RadioService> Radio<R> {
    fn begin_tx_hw(&mut self, slot: VfoSlot, payload: TxPayload) {
        self.tx_slot = slot;
        self.tot_elapsed_10ms = 0;
        self.tot_warned = false;
        self.thermal_folded = false;
        let idx = slot.index().min(2);
        let tx_freq = self.channels[idx].effective_tx_freq();
        let tx_sub = self.channels[idx].effective_tx_subaudible();
        let pwr = self.channels[idx].power_level() as u8;
        let lead_ms: u16 = if tx_sub != SubaudibleTone::None {
            30
        } else {
            0
        };

        self.chip.mute_audio(true);
        self.applied.audio_muted = true;
        self.chip.set_rf_led(RfLedState::TxRed);
        self.applied.led = RfLedState::TxRed;
        self.chip.set_tx_frequency(tx_freq);
        self.chip.set_tx_subaudible(tx_sub);
        self.chip.tx_prepare();
        self.chip.tx_unmute_source(payload != TxPayload::Voice);
        self.chip.tx_ramp_up(pwr);
        self.applied.tx_active = true;

        if lead_ms > 0 && payload == TxPayload::Voice {
            self.chip.mute_mic(true);
            self.tx_phase = TxPhase::LeadIn {
                rem_ms: lead_ms,
                payload,
            };
        } else {
            // Unmute BK4829 master TX modulator (`REG_50 = 0x3B18`) for ALL active TX payloads
            // (Voice, Tone1750, Fsk). `REG_50[15]` mutes tones and FSK as well as mic; mic
            // isolation for non-voice TX is already enforced by `tx_unmute_source(true)` (`REG_30 = 0xC3FA`).
            self.chip.mute_mic(false);
            self.tx_phase = TxPhase::Active { payload };
        }
    }

    /// Immediately unkey PA, restore RX hardware cleanly, and converge state.
    pub fn stop_tx_now(&mut self) {
        if self.tone_burst_rem_ms > 0 {
            self.chip.mute_tones();
            self.tone_burst_rem_ms = 0;
        }
        self.chip.send_css_tail(CssTailMode::None);
        self.chip.mute_mic(false);
        self.chip.tx_mute();
        self.chip.tx_ramp_down();
        self.chip.tx_conclude();

        self.tx_phase = TxPhase::Idle;
        self.ptt_latched = false;
        self.thermal_folded = false;
        self.tot_elapsed_10ms = 0;
        self.tot_warned = false;
        self.watch.on_tx_done();
        self.claims.revoke_intent(ClaimIntent::Tx);
        if matches!(
            self.cross_band,
            CrossBandMode::FixedTxOnA | CrossBandMode::FixedTxOnB
        ) {
            self.listening_vfo = self.active_vfo;
        }
        // Force full RX channel re-apply after TX.
        self.commit_rx();
    }

    pub fn request_tx_start(
        &mut self,
        actor: Actor,
        req_tier: u8,
        payload: TxPayload,
        env: &RadioEnv,
    ) -> TxRefusal {
        let slot = self.effective_tx_slot();
        let ref_code = self.check_tx(slot, actor, req_tier, env);
        if !ref_code.is_granted() {
            return ref_code;
        }
        if matches!(self.tx_phase, TxPhase::Tail { .. }) {
            self.tx_phase = TxPhase::Active { payload };
            self.chip.tx_unmute_source(payload != TxPayload::Voice);
            self.chip.mute_mic(false);
            return TxRefusal::Granted;
        }
        let _ = self.claims.acquire(
            actor,
            req_tier,
            RfRes::TX.union(RfRes::SPK),
            slot,
            ClaimIntent::Tx,
            u16::MAX,
            claim_flags::MUTE_SPK,
        );
        self.begin_tx_hw(slot, payload);
        TxRefusal::Granted
    }

    pub fn request_tx_stop(&mut self) {
        self.tot_locked_out = false;
        if self.tone_burst_rem_ms > 0 {
            self.chip.mute_tones();
            self.tone_burst_rem_ms = 0;
        }
        if !self.is_tx() {
            return;
        }
        let tx_ch = self.slot(self.tx_slot);
        let ste_mode = tx_ch.ste_mode();
        if tx_ch.effective_tx_subaudible().is_ctcss() && ste_mode != CssTailMode::None {
            self.chip.send_css_tail(ste_mode);
            self.chip.mute_mic(true);
            self.tx_phase = TxPhase::Tail {
                rem_ms: 150,
                ste: ste_mode,
            };
        } else {
            self.stop_tx_now();
        }
    }

    pub fn handle_ptt(
        &mut self,
        mode: PttMode,
        pressed: bool,
        now_ms: u32,
        actor: Actor,
        env: &RadioEnv,
    ) -> PttOutcome {
        if !pressed {
            self.ptt_released_since_boot = true;
        }
        if self.ptt_latched && !self.is_tx() {
            self.ptt_latched = false;
        }
        let action = match mode {
            PttMode::Momentary => Some(pressed),
            PttMode::Toggle => {
                if pressed {
                    if self.is_tx() {
                        self.ptt_latched = false;
                        Some(false)
                    } else {
                        self.ptt_latched = true;
                        Some(true)
                    }
                } else {
                    None
                }
            }
            PttMode::DoublePressLatch => {
                if pressed {
                    if self.ptt_latched && self.is_tx() {
                        self.ptt_latched = false;
                        Some(false)
                    } else if now_ms.wrapping_sub(self.last_ptt_ms) <= 400 {
                        self.ptt_latched = true;
                        if self.is_tx() { None } else { Some(true) }
                    } else {
                        self.last_ptt_ms = now_ms;
                        Some(true)
                    }
                } else if self.ptt_latched {
                    None
                } else {
                    Some(false)
                }
            }
        };
        match action {
            Some(true) => {
                let res = self.request_tx_start(actor, tier::EXCL, TxPayload::Voice, env);
                if !res.is_granted() {
                    self.ptt_latched = false;
                }
                PttOutcome::Started(res)
            }
            Some(false) => {
                self.request_tx_stop();
                PttOutcome::Stopped
            }
            None => PttOutcome::None,
        }
    }

    pub fn trigger_1750hz(&mut self, actor: Actor, duration_ms: u16, env: &RadioEnv) -> bool {
        if !self.is_tx() {
            if !self
                .request_tx_start(actor, tier::FG, TxPayload::Tone1750, env)
                .is_granted()
            {
                return false;
            }
        } else {
            self.chip.tx_unmute_source(true);
        }
        // Keep master TX modulator unmuted (`REG_50 = 0x3B18`) so Tone1 reaches the FM modulator;
        // `tx_unmute_source(true)` (`REG_30 = 0xC3FA`) already powers down the MIC ADC.
        self.chip.mute_mic(false);
        self.chip.set_tone1(1750, 100);
        self.tone_burst_rem_ms = duration_ms.max(10);
        true
    }

    pub fn stop_1750hz(&mut self) {
        if self.tone_burst_rem_ms > 0 {
            self.chip.mute_tones();
            self.tone_burst_rem_ms = 0;
            if matches!(
                self.tx_phase,
                TxPhase::Active {
                    payload: TxPayload::Voice
                }
            ) {
                self.chip.tx_unmute_source(false);
                self.chip.mute_mic(false);
            }
        }
    }

    #[inline(never)]
    pub(super) fn tick_tx(&mut self, env: &RadioEnv) -> Option<RadioEvent> {
        match self.tx_phase {
            TxPhase::Idle => None,
            TxPhase::LeadIn { rem_ms, payload } => {
                if rem_ms <= 10 {
                    self.tx_phase = TxPhase::Active { payload };
                    if payload == TxPayload::Voice {
                        self.chip.mute_mic(false);
                    }
                } else {
                    self.tx_phase = TxPhase::LeadIn {
                        rem_ms: rem_ms - 10,
                        payload,
                    };
                }
                self.tick_tx_guards(env)
            }
            TxPhase::Active { .. } => self.tick_tx_guards(env),
            TxPhase::Tail { rem_ms, ste } => {
                if rem_ms <= 10 {
                    self.stop_tx_now();
                    Some(RadioEvent::TxEnded)
                } else {
                    self.tx_phase = TxPhase::Tail {
                        rem_ms: rem_ms - 10,
                        ste,
                    };
                    Some(RadioEvent::None)
                }
            }
        }
    }

    fn tick_tx_guards(&mut self, env: &RadioEnv) -> Option<RadioEvent> {
        self.tot_elapsed_10ms = self.tot_elapsed_10ms.saturating_add(1);

        if (self.tot_elapsed_10ms & 31) == 0 {
            let pwr = self.slot(self.tx_slot).power_level() as u8;
            match eval_thermal(env, pwr, self.thermal_folded) {
                ThermalAction::None => {}
                ThermalAction::FoldToMed => {
                    self.thermal_folded = true;
                    self.chip.tx_ramp_up(1);
                }
                ThermalAction::FoldToLow => {
                    self.thermal_folded = true;
                    self.chip.tx_ramp_up(0);
                }
                ThermalAction::AbortTx => {
                    self.thermal_folded = true;
                    self.thermal_lockout = true;
                    self.stop_tx_now();
                    return Some(RadioEvent::TotExpired);
                }
            }
        }

        if self.tot_limit_s > 0 {
            let limit_ticks = (self.tot_limit_s as u32) * 100;
            let elapsed = self.tot_elapsed_10ms as u32;
            if elapsed >= limit_ticks {
                self.stop_tx_now();
                self.tot_locked_out = true;
                return Some(RadioEvent::TotExpired);
            }
            let lead = (self.tot_lead_s.min((self.tot_limit_s >> 1) as u8) as u32) * 100;
            if limit_ticks > lead && elapsed == limit_ticks - lead && !self.tot_warned {
                self.tot_warned = true;
                return Some(RadioEvent::TotWarning {
                    remaining_sec: self.tot_lead_s,
                });
            }
        }
        Some(RadioEvent::None)
    }
}
