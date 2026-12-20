//! Single-Owner Declarative Radio Engine (`Radio<R>`).
//!
//! Owns the primary RF transceiver `R: RadioService` privately (`R-SINGLE-RF-OWNER`),
//! unifies VFOs (`[ChannelRecord; 3]`), orthogonal 6-slot `ClaimTable`, `TxGate` +
//! non-blocking `TxPhase`, `Watch`, `RxSteController`, and declarative `resolve -> reconcile`
//! hardware convergence inside one lean, host-fuzzable `#![no_std]` kernel engine.

use super::channel::{RfPowerLevel, StepSetting, VfoSlot};
use super::claims::{Actor, ClaimIntent, ClaimTable, RfRes, claim_flags, tier};
use super::event::RadioEvent;
use super::modulation::{Bandwidth, ModulationMode};
use super::record::ChannelRecord;
use super::tone::{CssTailMode, RxSteController, SubaudibleTone};
use super::tuner::AudioCrossbarSource;
use super::tx::{
    BcloPolicy, PttMode, PttOutcome, RadioEnv, ThermalAction, TxGate, TxPayload, TxPhase,
    TxRefusal, eval_thermal,
};
use super::view::{
    RADIO_FLAG_DUAL_WATCH, RADIO_FLAG_RX_OPEN, RADIO_FLAG_SUBAUDIBLE, RADIO_FLAG_TX, RadioView,
};
use super::watch::{CrossBandMode, DwTxPolicy, Watch, WatchMode};
use super::{RadioService, RfLedState};
use utils::units::Frequency;

/// Converged physical hardware state tracked by the reconciler to eliminate redundant bus writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HwApplied {
    tx_active: bool,
    audio_muted: bool,
    led: RfLedState,
    configured_slot: u8,
    rx_gen: u16,
}

impl HwApplied {
    const INIT: Self = Self {
        tx_active: false,
        audio_muted: true,
        led: RfLedState::Off,
        configured_slot: 0xFF,
        rx_gen: 0,
    };
}

/// Desired converged hardware state computed purely by `Radio::resolve()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HwDesired {
    audio_muted: bool,
    led: RfLedState,
    slot: u8,
}

/// Single-owner declarative microkernel radio engine.
/// Hot scalars sit at offset `0..32` for single-instruction Cortex-M0+ `ldrb`/`ldrh` access;
/// large `channels` and `chip` (540+ B BK4829 shadow cache) sit at the tail.
#[repr(C)]
pub struct Radio<R> {
    // ── Hot 1-byte scalars (offset 0..31: 1-insn Thumb-1 ldrb) ──
    pub active_vfo: VfoSlot,
    pub listening_vfo: VfoSlot,
    pub tx_slot: VfoSlot,
    pub cross_band: CrossBandMode,
    pub bclo: BcloPolicy,
    pub dw_tx: DwTxPolicy,
    pub audio_source: AudioCrossbarSource,
    pub carrier_open: bool,
    pub tone_matched: bool,
    pub monitor: bool,
    pub ptt_latched: bool,
    pub ptt_released_since_boot: bool,
    pub tot_locked_out: bool,
    pub tot_warned: bool,
    pub tot_lead_s: u8,
    pub thermal_folded: bool,
    pub thermal_lockout: bool,
    ste_muted: bool,
    /// `0` = inactive; `1..=254` = owning `Actor::Proc(pid)`; `0xFF` = system/input actor.
    profile_owner: u8,
    pub tx_phase: TxPhase,
    pub watch_mode: WatchMode,
    ste: RxSteController,

    // ── Hot 2/4-byte scalars ──
    pub tot_limit_s: u16,
    pub tot_elapsed_10ms: u16,
    tone_burst_rem_ms: u16,
    rx_gen: u16,
    last_ptt_ms: u32,
    pub watch: Watch,
    pub claims: ClaimTable,
    applied: HwApplied,
    active_profile: ::abi::KrxRfProfile,

    // ── Per-VFO telemetry, canonical 64 B records & transceiver driver at tail ──
    pub activity: [u16; 3],
    pub rssi_avg: [i16; 3],
    pub fine_dhz: [i16; 3],
    pub mem_index: [Option<u16>; 3],
    pub channels: [ChannelRecord; 3],
    chip: R,
}

impl<R> Radio<R> {
    /// Construct a new `Radio<R>` owning `chip` privately.
    pub const fn new(chip: R) -> Self {
        let mut ch_a = ChannelRecord::new(433_500_000);
        ch_a.power_mw = 5000;
        ch_a.bandwidth_50hz = 250;

        let mut ch_b = ChannelRecord::new(145_500_000);
        ch_b.power_mw = 500;
        ch_b.bandwidth_50hz = 500;
        ch_b.flags = ChannelRecord::FLAG_WIDE_FILTER;

        let mut ch_c = ChannelRecord::new(144_800_000);
        ch_c.power_mw = 500;
        ch_c.bandwidth_50hz = 250;

        Self {
            chip,
            active_vfo: VfoSlot::VfoA,
            listening_vfo: VfoSlot::VfoA,
            tx_slot: VfoSlot::VfoA,
            cross_band: CrossBandMode::Off,
            bclo: BcloPolicy::CarrierOnly,
            dw_tx: DwTxPolicy::ActiveVfo,
            audio_source: AudioCrossbarSource::Primary,
            carrier_open: false,
            tone_matched: false,
            monitor: false,
            ptt_latched: false,
            ptt_released_since_boot: true,
            tot_locked_out: false,
            tot_warned: false,
            tot_lead_s: 10,
            thermal_folded: false,
            thermal_lockout: false,
            ste_muted: false,
            ste: RxSteController::new(),
            tot_limit_s: 60,
            tot_elapsed_10ms: 0,
            tone_burst_rem_ms: 0,
            rx_gen: 1,
            last_ptt_ms: u32::MAX - 500,
            tx_phase: TxPhase::Idle,
            watch_mode: WatchMode::Off,
            watch: Watch::new(),
            claims: ClaimTable::new(),
            applied: HwApplied::INIT,
            activity: [0; 3],
            rssi_avg: [-120; 3],
            fine_dhz: [0; 3],
            mem_index: [None, Some(1), None],
            channels: [ch_a, ch_b, ch_c],
            profile_owner: 0,
            active_profile: ::abi::KrxRfProfile {
                mode: 0,
                bandwidth: 0,
                agc: 0,
                af_filter: 0,
                audio_route: 0,
                compander: 0,
                scrambler: 0,
                flags: 0,
                deviation_hz: 0,
                bfo_offset_hz: 0,
                demod_tap: 0,
                squelch_mode: 0,
                reserved: 0,
            },
        }
    }

    /// Zero-stack in-place initialization for static `.uninit` firmware placement.
    ///
    /// # Safety
    /// `ptr` must point to valid, aligned, uninitialized storage for `Self`.
    pub unsafe fn init_in_place(ptr: *mut Self, chip: R) {
        unsafe {
            core::ptr::write_bytes(ptr as *mut u8, 0, core::mem::size_of::<Self>());
            Self::init_zeroed_with(ptr, |c| core::ptr::write(c, chip));
        }
    }

    /// Initialize in-place on already-zeroed memory, constructing `chip` in-place via `init_chip`.
    pub unsafe fn init_zeroed_with(ptr: *mut Self, init_chip: impl FnOnce(*mut R)) {
        unsafe {
            init_chip(core::ptr::addr_of_mut!((*ptr).chip));
            let s = &mut *ptr;
            const INIT_CH: [(u32, RfPowerLevel, Bandwidth); 3] = [
                (433_500_000, RfPowerLevel::High, Bandwidth::Narrow12k5),
                (145_500_000, RfPowerLevel::Low, Bandwidth::Wide25k),
                (144_800_000, RfPowerLevel::Low, Bandwidth::Narrow12k5),
            ];
            for (i, &(freq, power, bw)) in INIT_CH.iter().enumerate() {
                let mut ch = ChannelRecord::new(freq);
                ch.set_power_level(power);
                ch.set_bandwidth(bw);
                s.channels[i] = ch;
            }
            s.mem_index[1] = Some(1);
            s.bclo = BcloPolicy::CarrierOnly;
            s.ptt_released_since_boot = true;
            s.tot_limit_s = 60;
            s.tot_lead_s = 10;
            s.rx_gen = 1;
            s.last_ptt_ms = u32::MAX - 500;
            s.watch = Watch::new();
            s.applied = HwApplied::INIT;
            s.rssi_avg = [-120; 3];
        }
    }

    /// Controlled access to the underlying transceiver for boot/calib/tone-sequencer/bench paths.
    #[inline(always)]
    pub fn chip_mut(&mut self) -> &mut R {
        &mut self.chip
    }

    /// Initialize the underlying RF transceiver through its `Driver` contract.
    #[inline(always)]
    pub fn init_hardware(&mut self) -> Result<(), ()>
    where
        R: crate::dev::Driver,
    {
        self.chip.init()
    }

    /// Apply baseband volume, tone gain, and mic gain through `RfAudioPath`.
    #[inline(always)]
    pub fn apply_audio_levels(&mut self, volume: u8, tone_gain: u8, mic_gain: u8)
    where
        R: super::af::RfAudioPath,
    {
        self.chip.set_rf_volume(volume);
        self.chip.set_tone_gain(tone_gain);
        self.chip.set_mic_gain(mic_gain);
    }

    /// Board/driver-level configuration hook (e.g., attaching active calibration tables).
    #[inline(always)]
    pub fn configure_transceiver(&mut self, f: impl FnOnce(&mut R)) {
        f(&mut self.chip);
    }

    #[inline(always)]
    pub fn chip(&self) -> &R {
        &self.chip
    }

    #[inline(always)]
    pub const fn is_tx(&self) -> bool {
        self.tx_phase.is_active()
    }

    #[inline(always)]
    pub fn slot(&self, s: VfoSlot) -> &ChannelRecord {
        &self.channels[s.index().min(2)]
    }

    #[inline(always)]
    pub fn slot_mut(&mut self, s: VfoSlot) -> &mut ChannelRecord {
        &mut self.channels[s.index().min(2)]
    }

    #[inline(always)]
    pub fn active(&self) -> &ChannelRecord {
        self.slot(self.active_vfo)
    }

    #[inline(always)]
    pub fn listening(&self) -> &ChannelRecord {
        self.slot(self.listening_vfo)
    }

    #[inline(always)]
    pub fn rssi(&self, s: VfoSlot) -> i16 {
        self.rssi_avg[s.index().min(2)]
    }

    /// Effective VFO slot targeted by transmission under current cross-band & DW policies.
    pub fn effective_tx_slot(&self) -> VfoSlot {
        match self.cross_band {
            CrossBandMode::Off => match self.dw_tx {
                DwTxPolicy::ActiveVfo => self.active_vfo,
                DwTxPolicy::FollowCarrier => {
                    if (self.carrier_open || self.watch.is_held())
                        && self.watch_mode != WatchMode::Off
                    {
                        self.listening_vfo
                    } else {
                        self.active_vfo
                    }
                }
            },
            CrossBandMode::FixedTxOnA => VfoSlot::VfoA,
            CrossBandMode::FixedTxOnB => VfoSlot::VfoB,
            CrossBandMode::MasterFollowsRx => self.listening_vfo,
        }
    }

    #[inline(always)]
    pub fn is_slot_tx(&self, slot: VfoSlot) -> bool {
        self.is_tx() && self.tx_slot == slot
    }

    #[inline(always)]
    pub fn is_slot_rx(&self, slot: VfoSlot) -> bool {
        (self.listening_vfo == slot && self.carrier_open)
            || self
                .claims
                .winner(RfRes::PRIMARY)
                .is_some_and(|c| c.vfo_slot() == slot)
    }

    #[inline(always)]
    fn bump_rx_gen(&mut self) {
        self.rx_gen = self.rx_gen.wrapping_add(1).max(1);
    }

    /// Pure TX safety gatekeeper shared between UI previews and actual key-up.
    #[inline(never)]
    pub fn check_tx(&self, slot: VfoSlot, actor: Actor, req_tier: u8, env: &RadioEnv) -> TxRefusal {
        if self.thermal_lockout && env.mcu_temp_deci_c > 800 {
            return TxRefusal::ThermalCutoff;
        }
        let ch = self.slot(slot);
        let carrier_here = self.carrier_open && self.listening_vfo == slot;
        let tone_here = ch.effective_rx_subaudible() != SubaudibleTone::None
            && self.tone_matched
            && self.listening_vfo == slot;
        TxGate::check(
            ch,
            env,
            &self.claims,
            actor,
            req_tier,
            self.bclo,
            carrier_here,
            tone_here,
            self.tot_locked_out,
            self.ptt_released_since_boot,
            self.tx_phase.is_keyed(),
        )
    }

    /// Purely compute the desired physical hardware state from current intent & claims.
    fn resolve(&self) -> HwDesired {
        if self.is_tx() {
            return HwDesired {
                audio_muted: true,
                led: RfLedState::TxRed,
                slot: self.tx_slot.index() as u8,
            };
        }

        let primary_claim = self.claims.winner(RfRes::PRIMARY);
        let target_slot = match primary_claim {
            Some(c) => c.slot.min(2),
            None => self.listening_vfo.index().min(2) as u8,
        };

        let spk_claim = self.claims.winner(RfRes::SPK);
        let claim_mutes = spk_claim.is_some_and(|c| {
            let muted = (c.flags & claim_flags::MUTE_SPK) != 0;
            let voice_ok = (c.flags & claim_flags::VOICE_OVERRIDE) != 0 && self.carrier_open;
            muted && !voice_ok
        });

        let audio_muted = if self.monitor {
            false
        } else if claim_mutes || !self.carrier_open || self.ste_muted {
            true
        } else {
            false
        };

        let led = if self.carrier_open || self.monitor {
            RfLedState::RxGreen
        } else {
            RfLedState::Off
        };

        HwDesired {
            audio_muted,
            led,
            slot: target_slot,
        }
    }

    /// Build a lock-free 32-byte `RadioView` snapshot for UI, syscalls, and RigWire.
    #[inline(never)]
    pub fn snapshot(&self, raw_rssi: u16, noise: u8, glitch: u8) -> RadioView {
        let act = self.active();
        let flags = (self.is_tx() as u8) * RADIO_FLAG_TX
            | (self.carrier_open as u8) * RADIO_FLAG_RX_OPEN
            | (self.tone_matched as u8) * RADIO_FLAG_SUBAUDIBLE
            | ((self.watch_mode != WatchMode::Off) as u8) * RADIO_FLAG_DUAL_WATCH;
        let rssi_dbm = self.rssi(self.listening_vfo);
        RadioView {
            vfo_a_hz: self.channels[0].rx_frequency_hz,
            vfo_b_hz: self.channels[1].rx_frequency_hz,
            active_freq_hz: act.rx_frequency_hz,
            rssi_dbm,
            raw_rssi,
            noise,
            glitch,
            snr_db: 0,
            s_meter: if rssi_dbm < -141 {
                0
            } else {
                (((rssi_dbm + 147) as u16 * 171) >> 10).min(9) as u8
            },
            active_vfo: self.active_vfo as u8,
            listening_vfo: self.listening_vfo as u8,
            flags,
            modulation: act.modulation,
            squelch_level: act.squelch_level,
            tx_power: act.power_level() as u8,
            band_idx: 0,
            _pad: [0; 5],
        }
    }

    /// Populate the canonical 18-byte `KrxRadioState` struct for `.pkg` syscalls.
    pub fn fill_krx_state(
        &self,
        actor: Actor,
        req_tier: u8,
        env: &RadioEnv,
        dst: &mut crate::proc::abi::KrxRadioState,
    ) {
        let tot_elapsed_s = utils::math::div100_u16(self.tot_elapsed_10ms).0;
        let tx_slot = self.effective_tx_slot();
        let fsk_active = self
            .claims
            .winner(RfRes::FSK)
            .is_some_and(|c| c.intent == ClaimIntent::FskListen);
        dst.active_vfo = self.active_vfo as u8;
        dst.listening_vfo = self.listening_vfo as u8;
        dst.dual_watch = self.watch_mode.code();
        dst.cross_band = self.cross_band as u8;
        dst.bclo_policy = self.bclo as u8;
        dst.ptt_active = self.is_tx() as u8;
        dst.squelch_open = self.carrier_open as u8;
        dst.subaudible_matched = self.tone_matched as u8;
        dst.tot_locked_out = self.tot_locked_out as u8;
        dst.lock_active = self.claims.has_any() as u8;
        dst.tx_perm = self.check_tx(tx_slot, actor, req_tier, env) as u8;
        dst._reserved = (self.monitor as u8)
            | ((fsk_active as u8) << 1)
            | ((self.thermal_folded as u8) << 2)
            | ((self.watch.is_held() as u8) << 3)
            | ((self.claims.count().min(3)) << 4);
        dst.tot_remaining_s = self.tot_limit_s.saturating_sub(tot_elapsed_s);
        dst.rssi_dbm = self.rssi(self.listening_vfo);
    }
}

impl<R: RadioService> Radio<R> {
    /// Minimal-diff hardware reconciler enforcing strict break-before-make safety.
    #[inline(never)]
    pub fn reconcile(&mut self) {
        let desired = self.resolve();

        // Sync listening_vfo when a primary claim pins a slot.
        if !self.is_tx() {
            let slot_enum = match desired.slot {
                1 => VfoSlot::VfoB,
                2 => VfoSlot::VfoC,
                _ => VfoSlot::VfoA,
            };
            self.listening_vfo = slot_enum;
        }

        // Apply RX channel config when not transmitting and slot or params changed.
        if !self.is_tx()
            && (self.applied.tx_active
                || self.applied.configured_slot != desired.slot
                || self.applied.rx_gen != self.rx_gen)
        {
            let idx = desired.slot as usize;
            self.ste.reset();
            self.ste_muted = false;
            self.chip.configure_channel(&self.channels[idx]);
            let mut fine = self.fine_dhz[idx];
            if self.profile_owner != 0 {
                self.chip.apply_rf_profile(&self.active_profile);
                if self.active_profile.bfo_offset_hz != 0 {
                    fine = self.active_profile.bfo_offset_hz.saturating_mul(10);
                }
            }
            if fine != 0 {
                let hz = self.channels[idx].effective_rx_freq().raw();
                self.chip.set_sub_hz_offset(hz, fine);
            }
            self.applied.configured_slot = desired.slot;
            self.applied.rx_gen = self.rx_gen;
            self.applied.tx_active = false;
        }

        if self.applied.audio_muted != desired.audio_muted {
            self.chip.mute_audio(desired.audio_muted);
            self.applied.audio_muted = desired.audio_muted;
        }

        if self.applied.led != desired.led {
            self.chip.set_rf_led(desired.led);
            self.applied.led = desired.led;
        }
    }

    // ── VFO & Channel Mutations (Pure Intent + Reconcile) ────────────────────

    pub fn select_vfo(&mut self, slot: VfoSlot) {
        if slot.index() < 3 {
            self.active_vfo = slot;
            if self.watch_mode == WatchMode::Off && !self.is_tx() {
                self.listening_vfo = slot;
            }
            self.reconcile();
        }
    }

    pub fn toggle_vfo(&mut self) {
        let next = match self.active_vfo {
            VfoSlot::VfoA => VfoSlot::VfoB,
            VfoSlot::VfoB => VfoSlot::VfoC,
            _ => VfoSlot::VfoA,
        };
        self.select_vfo(next);
    }

    #[inline(never)]
    fn commit_rx(&mut self) {
        self.bump_rx_gen();
        self.reconcile();
    }

    pub fn tune(
        &mut self,
        slot: VfoSlot,
        freq_hz: u32,
        bw: Option<Bandwidth>,
        step: Option<StepSetting>,
    ) {
        let idx = slot.index().min(2);
        self.channels[idx].rx_frequency_hz = freq_hz;
        if let Some(b) = bw {
            self.channels[idx].set_bandwidth(b);
        }
        if let Some(s) = step {
            self.channels[idx].set_step_setting(s);
        }
        self.commit_rx();
    }

    pub fn step_freq(&mut self, slot: VfoSlot, delta_hz: i32) {
        let idx = slot.index().min(2);
        if self.channels[idx].freq_lock() {
            return;
        }
        let next = self.channels[idx]
            .rx_frequency_hz
            .saturating_add_signed(delta_hz)
            .clamp(18_000_000, 1_300_000_000);
        self.channels[idx].rx_frequency_hz = next;
        self.commit_rx();
    }

    pub fn set_fine_offset(&mut self, slot: VfoSlot, offset_dhz: i16) {
        let idx = slot.index().min(2);
        self.fine_dhz[idx] = offset_dhz;
        self.commit_rx();
    }

    pub fn load_channel(&mut self, slot: VfoSlot, mem_idx: Option<u16>, rec: &ChannelRecord) {
        let idx = slot.index().min(2);
        self.channels[idx] = *rec;
        self.mem_index[idx] = mem_idx;
        self.commit_rx();
    }

    pub fn save_channel(&self, slot: VfoSlot, dst: &mut ChannelRecord) {
        *dst = self.channels[slot.index().min(2)];
        dst.record_crc = dst.compute_crc();
    }

    pub fn set_modulation(&mut self, slot: VfoSlot, mode: ModulationMode) {
        self.channels[slot.index().min(2)].set_modulation_mode(mode);
        self.commit_rx();
    }

    /// Apply (or clear when `None`) a declarative physical RF profile that persists across tunes
    /// until explicitly cleared or the owning process exits (`revoke_actor`).
    #[inline(never)]
    pub fn set_rf_profile(&mut self, actor: Actor, profile: Option<&::abi::KrxRfProfile>) {
        if let Some(p) = profile {
            self.active_profile = *p;
            self.profile_owner = match actor {
                Actor::Proc(pid) if pid != 0 => pid,
                _ => 0xFF,
            };
            if (p.flags & ::abi::RF_PROF_SQUELCH_OPEN) != 0 || p.squelch_mode == 1 {
                self.monitor = true;
            }
        } else {
            self.profile_owner = 0;
        }
        self.commit_rx();
    }

    pub fn set_squelch(&mut self, slot: VfoSlot, level: u8) {
        self.channels[slot.index().min(2)].squelch_level = level.min(9);
        self.commit_rx();
    }

    pub fn set_power(&mut self, slot: VfoSlot, level: RfPowerLevel) {
        self.channels[slot.index().min(2)].set_power_level(level);
        if !self.is_tx() && self.listening_vfo == slot {
            self.chip.set_power_level(level);
        }
    }

    pub fn set_subaudible(&mut self, set_rx: bool, set_tx: bool, tone: SubaudibleTone) {
        let idx = self.active_vfo.index().min(2);
        if set_rx {
            self.channels[idx].set_rx_subaudible_tone(tone);
        }
        if set_tx {
            self.channels[idx].set_tx_subaudible_tone(tone);
            self.chip.set_tx_subaudible(tone);
        }
        if set_rx {
            self.commit_rx();
        }
    }

    pub fn set_monitor(&mut self, enabled: bool) {
        if self.is_tx() && enabled {
            return;
        }
        self.monitor = enabled;
        self.reconcile();
    }

    pub fn apply_watch_packed(&mut self, packed: u32) -> bool {
        let vfo = packed as u8;
        let dw = (packed >> 8) as u8;
        let cb = (packed >> 16) as u8;
        let bp = (packed >> 24) as u8;
        if vfo != 0xFF {
            let slot = match vfo {
                0 => VfoSlot::VfoA,
                1 => VfoSlot::VfoB,
                2 => VfoSlot::VfoC,
                _ => return false,
            };
            self.active_vfo = slot;
            if !self.is_tx() && self.watch_mode == WatchMode::Off {
                self.listening_vfo = slot;
            }
        }
        if dw != 0xFF {
            let Some(m) = WatchMode::from_code(dw, self.active_vfo) else {
                return false;
            };
            self.watch_mode = m;
            self.watch.reset();
        }
        if cb != 0xFF {
            let Some(m) = CrossBandMode::from_u8(cb) else {
                return false;
            };
            self.cross_band = m;
        }
        if bp != 0xFF {
            let Some(m) = BcloPolicy::from_u8(bp) else {
                return false;
            };
            self.bclo = m;
        }
        self.reconcile();
        true
    }

    // ── Claims & Atomic Actor Teardown ───────────────────────────────────────

    pub fn acquire_claim(
        &mut self,
        actor: Actor,
        req_tier: u8,
        res: RfRes,
        slot: VfoSlot,
        intent: ClaimIntent,
        ttl_ms: u16,
        flags: u8,
    ) -> bool {
        if self.is_tx() && res.intersects(RfRes::PRIMARY.union(RfRes::TX)) && req_tier < tier::SAFE
        {
            return false;
        }
        if self
            .claims
            .acquire(actor, req_tier, res, slot, intent, ttl_ms, flags)
        {
            self.watch.reset();
            self.reconcile();
            true
        } else {
            false
        }
    }

    /// Atomically revoke every claim owned by `actor` and stop TX if it owned TX.
    pub fn revoke_actor(&mut self, actor: Actor) -> bool {
        let had_prof = matches!(actor, Actor::Proc(pid) if pid != 0 && pid == self.profile_owner);
        if had_prof {
            self.profile_owner = 0;
            self.bump_rx_gen();
        }
        let had_tx = self
            .claims
            .winner(RfRes::TX)
            .is_some_and(|c| c.actor == actor);
        let removed = self.claims.revoke(actor);
        if had_tx && self.is_tx() {
            self.stop_tx_now();
        } else if removed || had_prof {
            self.watch.reset();
            self.reconcile();
        }
        removed || had_tx || had_prof
    }

    // ── Unified TX Control (Single Gatekeeper, Zero Bypass) ──────────────────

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

    /// Gate-checked RSSI sweep; restores converged RX state via `reconcile()`.
    pub fn sweep_rssi(&mut self, start_hz: u32, step_hz: u32, out: &mut [i16]) -> usize {
        if self.is_tx() {
            return 0;
        }
        let count = out.len().min(128);
        self.chip.mute_audio(true);
        self.applied.audio_muted = true;
        let mut freq = start_hz;
        for dst in &mut out[..count] {
            self.chip.set_rx_frequency(Frequency::new(freq));
            *dst = self.chip.get_rssi_dbm();
            freq = freq.saturating_add(step_hz);
        }
        self.commit_rx();
        count
    }

    /// Gate-checked hardware FSK packet transmission (fixes legacy TX bypass bug!).
    pub fn fsk_send(&mut self, actor: Actor, data: &[u8], env: &RadioEnv) -> Result<(), TxRefusal> {
        let perm = self.request_tx_start(actor, tier::FG, TxPayload::Fsk, env);
        if !perm.is_granted() {
            return Err(perm);
        }
        let mut words = [0u16; 64];
        let limit = data.len().div_ceil(2).min(words.len());
        for i in 0..limit {
            let b0 = data[i * 2] as u16;
            let b1 = data.get(i * 2 + 1).copied().unwrap_or(0) as u16;
            words[i] = (b0 << 8) | b1;
        }
        let res = self.chip.send_fsk_packet_with_timeout(&words[..limit], 500);
        self.stop_tx_now();
        if res.is_ok() {
            Ok(())
        } else {
            Err(TxRefusal::ResourceLocked)
        }
    }

    pub fn fsk_arm_rx(&mut self, baud: u16) {
        use super::fsk::{FskBaudRate, FskPhyConfig};
        let mut cfg = FskPhyConfig::default();
        cfg.baud_rate = match baud {
            2400 => FskBaudRate::Baud2400,
            4800 => FskBaudRate::Baud4800,
            9600 => FskBaudRate::Baud9600,
            _ => FskBaudRate::Baud1200,
        };
        cfg.raw_length_bytes = 64;
        if self.chip.fsk_configure_phy(&cfg).is_ok() {
            self.chip.fsk_clear_rx_fifo();
            self.chip.fsk_enable_rx(true);
            self.chip.fsk_enable(true);
        }
    }

    pub fn fsk_recv(&mut self, out: &mut [u8]) -> usize {
        let status = self.chip.fsk_read_status();
        let mut words = [0u16; 32];
        let count = if status.rx_words_available > 0 {
            self.chip.fsk_read_fifo(&mut words)
        } else {
            0
        };
        if status.rx_finished {
            self.chip.fsk_rearm_rx();
        }
        let mut n = 0;
        for &w in &words[..count] {
            if n < out.len() {
                out[n] = (w >> 8) as u8;
                n += 1;
            }
            if n < out.len() {
                out[n] = (w & 0xFF) as u8;
                n += 1;
            }
        }
        n
    }

    /// Emit a single tone/FSK frequency word ONLY while a `TxGate`-authorized TX session is active.
    pub fn emit_symbol_word(&mut self, freq_word: u16) -> bool {
        if !self.is_tx() {
            return false;
        }
        self.chip.set_tone1_freq_word(freq_word);
        true
    }

    pub fn set_dual_tones_hz(&mut self, t1: u16, g1: u8, t2: u16, g2: u8) {
        use super::tone_gen::calc_tone_word;
        self.chip
            .set_dual_tones_raw(calc_tone_word(t1), g1, calc_tone_word(t2), g2);
    }

    #[inline(always)]
    pub fn set_dual_tones_raw(&mut self, t1: u16, g1: u8, t2: u16, g2: u8) {
        self.chip.set_dual_tones_raw(t1, g1, t2, g2);
    }

    /// Borrow only the tone-generator facet of the transceiver (compile-time TX-gate isolation).
    #[inline(always)]
    pub fn tone_gen_mut(&mut self) -> &mut impl super::RfToneGenerator {
        &mut self.chip
    }

    #[inline(always)]
    pub fn rssi_dbm(&mut self) -> i16 {
        self.chip.get_rssi_dbm()
    }

    #[inline(always)]
    pub fn is_carrier_open(&mut self) -> bool {
        self.carrier_open || self.chip.is_carrier_open()
    }

    #[inline(always)]
    pub fn set_af_mode_raw(&mut self, mode: u8) {
        self.chip.set_af_mode_raw(mode);
    }

    #[inline(always)]
    pub fn mute_mic(&mut self, mute: bool) {
        self.chip.mute_mic(mute);
    }

    #[inline(always)]
    pub fn set_agc_enabled(&mut self, enabled: bool) {
        self.chip.set_agc_enabled(enabled);
    }

    #[inline(always)]
    pub fn send_css_tail(&mut self, mode: CssTailMode) {
        if self.is_tx() {
            self.chip.send_css_tail(mode);
        }
    }

    #[inline(always)]
    pub fn set_xtal_freq_trim(&mut self, trim: i16) {
        self.chip.set_xtal_freq_trim(trim);
    }

    #[inline(always)]
    pub fn refresh_squelch_hw(&mut self, level: u8) {
        self.chip.set_squelch_level(level);
    }

    #[inline(always)]
    pub fn read_diag_reg(&mut self, reg: u8) -> u16 {
        self.chip.read_diag_reg(reg)
    }

    /// TX-gated diagnostic register write (rejects PA/TX registers when not actively transmitting).
    #[inline(always)]
    pub fn write_diag_reg(&mut self, reg: u8, val: u16) -> bool {
        if matches!(reg, 0x30 | 0x36) && !self.is_tx() {
            return false;
        }
        self.chip.write_diag_reg(reg, val);
        true
    }

    #[inline(always)]
    pub fn read_gpio_state(&mut self) -> u16 {
        self.chip.read_gpio_state()
    }

    pub fn set_dtmf(&mut self, digit: u8, gain: u8) {
        static ROW: [u16; 4] = [7196, 7950, 8796, 9715];
        static COL: [u16; 4] = [12482, 13793, 15249, 16860];
        let norm = if digit.is_ascii_lowercase() {
            digit - 32
        } else {
            digit
        };
        let mut words = (0u16, 0u16);
        for (i, &k) in b"123A456B789C*0#D".iter().enumerate() {
            if k == norm {
                words = (ROW[i >> 2], COL[i & 3]);
                break;
            }
        }
        self.chip.set_dual_tones_raw(words.0, gain, words.1, gain);
    }

    pub fn sleep(&mut self) {
        if self.is_tx() {
            self.stop_tx_now();
        }
        self.chip.sleep();
        self.chip.set_rf_led(RfLedState::Off);
        self.applied.led = RfLedState::Off;
    }

    pub fn wake(&mut self) {
        self.chip.wake();
        self.commit_rx();
    }

    /// True when the radio needs 10 ms high-cadence polling (TX, active carrier, tone burst,
    /// dual-watch switching, or active app claim). When false, callers may relax to 40 ms idle RX.
    #[inline]
    pub fn needs_fast_tick(&self) -> bool {
        self.is_tx()
            || self.carrier_open
            || self.tone_burst_rem_ms > 0
            || self.watch_mode != WatchMode::Off
            || self.claims.winner(RfRes::PRIMARY).is_some()
    }

    // ── Main 10 ms Cooperative Tick ──────────────────────────────────────────

    pub fn tick_10ms(&mut self, env: &RadioEnv) -> (RadioEvent, RadioView) {
        let ev = self.step_10ms(env);
        (ev, self.snapshot(0, 0, 0))
    }

    fn step_10ms(&mut self, env: &RadioEnv) -> RadioEvent {
        // 0. Hardware PVD brownout or global TX-Lock quench guard
        if (env.pvd_quenched || env.tx_locked) && self.is_tx() {
            self.stop_tx_now();
            return if env.pvd_quenched {
                RadioEvent::TotExpired
            } else {
                RadioEvent::TxEnded
            };
        }

        // 1. 1750 Hz tone burst countdown
        // 1. Update 5.0 °C thermal cooldown hysteresis latch (enters >= 85.0 °C, clears <= 80.0 °C).
        if env.mcu_temp_deci_c >= 850 {
            self.thermal_lockout = true;
        } else if env.mcu_temp_deci_c <= 800 {
            self.thermal_lockout = false;
        }

        if self.tone_burst_rem_ms > 0 {
            if self.tone_burst_rem_ms <= 10 {
                self.stop_1750hz();
            } else {
                self.tone_burst_rem_ms -= 10;
            }
        }

        // 2. Active TX sequencer (LeadIn, Thermal Foldback, TOT, Tail)
        if let Some(ev) = self.tick_tx(env) {
            return ev;
        }

        // 3. Deadman claim expiration -> automatic declarative convergence!
        let mut need_reconcile = self.claims.tick(10);
        if need_reconcile {
            self.watch.reset();
        }

        // 4. RX telemetry & squelch / STE
        let carrier = self.chip.is_carrier_open();
        let rssi = self.chip.get_rssi_dbm();
        let idx = self.listening_vfo.index().min(2);
        self.rssi_avg[idx] = (((self.rssi_avg[idx] as i32 * 3) + rssi as i32) >> 2) as i16;

        if matches!(
            self.channels[idx].modulation_mode(),
            ModulationMode::Am | ModulationMode::AmB
        ) {
            self.chip.compensate_am_linearity(rssi);
        }

        let mut ev = RadioEvent::None;

        if carrier {
            self.activity[idx] = self.activity[idx].saturating_add(1);
            self.watch.hold_rx();
            if !self.carrier_open {
                self.carrier_open = true;
                self.tone_matched = false;
                self.ste.reset();
                self.ste_muted = false;
                need_reconcile = true;
                ev = RadioEvent::CarrierOpened(self.listening_vfo);
            } else {
                let tone_cfg = self.channels[idx].rx_subaudible != 0;
                if tone_cfg {
                    let prev_tone = self.tone_matched;
                    let prev_ste = self.ste_muted;
                    let present = self.chip.is_subaudible_matched();
                    self.tone_matched = present;
                    let tail = self.chip.has_tail_burst_detected();
                    if let Some(m) = self.ste.process_tick_with_tail(true, true, present, tail) {
                        self.ste_muted = m;
                    }
                    if self.tone_matched != prev_tone || self.ste_muted != prev_ste {
                        need_reconcile = true;
                    }
                }
            }
        } else if self.carrier_open {
            self.carrier_open = false;
            self.tone_matched = false;
            self.ste.reset();
            self.ste_muted = false;
            need_reconcile = true;
            ev = RadioEvent::CarrierClosed(self.listening_vfo);
        } else if !self.monitor && self.claims.winner(RfRes::PRIMARY).is_none() {
            if let Some(next_slot) = self.watch.step_10ms(
                self.watch_mode,
                self.listening_vfo,
                self.rssi_avg[idx],
                self.activity[idx],
            ) {
                self.listening_vfo = next_slot;
                need_reconcile = true;
                ev = RadioEvent::DualWatchSwitched(next_slot);
            }
        }

        if need_reconcile {
            self.reconcile();
        }
        ev
    }

    #[inline(never)]
    fn tick_tx(&mut self, env: &RadioEnv) -> Option<RadioEvent> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::radio::*;

    struct MockChip {
        rx_hz: u32,
        tx_hz: u32,
        carrier: bool,
        muted: bool,
        tx_on: bool,
        pa_level: u8,
        led: RfLedState,
        cfg_count: u32,
        illegal_retune_while_tx: bool,
        tx_mod_muted: bool,
    }

    impl MockChip {
        fn new() -> Self {
            Self {
                rx_hz: 0,
                tx_hz: 0,
                carrier: false,
                muted: true,
                tx_on: false,
                pa_level: 0,
                led: RfLedState::Off,
                cfg_count: 0,
                illegal_retune_while_tx: false,
                tx_mod_muted: false,
            }
        }
    }

    impl RfChannel for MockChip {
        fn configure_channel(&mut self, config: &ChannelRecord) {
            if self.tx_on {
                self.illegal_retune_while_tx = true;
            }
            self.rx_hz = config.effective_rx_freq().raw();
            self.cfg_count += 1;
        }
        fn set_rx_frequency(&mut self, freq: Frequency<utils::units::Hertz>) {
            self.rx_hz = freq.raw();
        }
        fn set_tx_frequency(&mut self, freq: Frequency<utils::units::Hertz>) {
            self.tx_hz = freq.raw();
        }
        fn set_power_level(&mut self, _level: RfPowerLevel) {}
    }
    impl RfFineTuning for MockChip {
        fn set_crystal_trim(&mut self, _: i16) {}
        fn set_pll_offset_10hz(&mut self, _: i16) {}
        fn get_crystal_trim(&mut self) -> i16 {
            0
        }
        fn set_sub_hz_offset(&mut self, _: u32, _: i16) {}
    }
    impl RfModulation for MockChip {
        fn set_modulation(&mut self, _: ModulationMode) {}
        fn set_bandwidth(&mut self, _: Bandwidth) {}
        fn set_deviation(&mut self, _: DeviationLimit) {}
        fn set_compander(&mut self, _: CompanderMode) {}
        fn set_scrambler(&mut self, _: ScramblerMode) {}
    }
    impl RfSquelch for MockChip {
        fn set_squelch_level(&mut self, _: u8) {}
        fn set_squelch_thresholds(&mut self, _: &SquelchThresholds) {}
        fn get_signal_metrics(&mut self) -> SignalMetrics {
            SignalMetrics {
                rssi_dbm: -110,
                snr: 0,
                noise: 0,
                glitch: 0,
                carrier_open: self.carrier,
            }
        }
        fn is_carrier_open(&mut self) -> bool {
            self.carrier
        }
        fn get_rssi_dbm(&mut self) -> i16 {
            -110
        }
        fn get_snr(&mut self) -> u8 {
            0
        }
        fn get_glitch(&mut self) -> u8 {
            0
        }
        fn get_noise(&mut self) -> u8 {
            0
        }
    }
    impl RfSubaudible for MockChip {
        fn set_rx_subaudible(&mut self, _: SubaudibleTone) {}
        fn set_tx_subaudible(&mut self, _: SubaudibleTone) {}
        fn is_subaudible_matched(&mut self) -> bool {
            false
        }
        fn send_css_tail(&mut self, _: CssTailMode) {}
    }
    impl RfFskPhy for MockChip {
        fn fsk_configure_phy(&mut self, _: &FskPhyConfig) -> Result<(), ()> {
            Ok(())
        }
        fn fsk_enable(&mut self, _: bool) {}
        fn fsk_enable_rx(&mut self, _: bool) {}
        fn fsk_enable_tx(&mut self, _: bool) {}
        fn fsk_clear_rx_fifo(&mut self) {}
        fn fsk_clear_tx_fifo(&mut self) {}
        fn fsk_read_status(&mut self) -> FskPhyStatus {
            FskPhyStatus::default()
        }
        fn fsk_read_fifo(&mut self, _: &mut [u16]) -> usize {
            0
        }
        fn fsk_write_fifo(&mut self, _: &[u16]) -> usize {
            0
        }
        fn fsk_set_tone_gain(&mut self, _: u8) {}
        fn fsk_set_baud_divider(&mut self, _: u16) {}
        fn fsk_set_deviation(&mut self, _: u16) {}
        fn fsk_rearm_rx(&mut self) {}
        fn send_fsk_packet_with_timeout(&mut self, _: &[u16], _: u16) -> Result<(), ()> {
            Ok(())
        }
    }
    impl RfToneGenerator for MockChip {
        fn set_tone1_raw(&mut self, _: u16, _: u8, _: bool) {}
        fn set_tone2_raw(&mut self, _: u16, _: u8, _: bool) {}
        fn set_tone1_freq_word(&mut self, _: u16) {}
        fn set_tone2_freq_word(&mut self, _: u16) {}
        fn set_tone1_gain(&mut self, _: u8) {}
        fn set_tone2_gain(&mut self, _: u8) {}
        fn enable_tone1(&mut self, _: bool) {}
        fn enable_tone2(&mut self, _: bool) {}
        fn mute_tones(&mut self) {}
    }
    impl RfAudioPath for MockChip {
        fn set_af_response(&mut self, _: &AfResponse) {}
        fn set_mic_gain(&mut self, _: u8) {}
        fn set_rf_volume(&mut self, _: u8) {}
        fn set_tone_gain(&mut self, _: u8) {}
        fn mute_audio(&mut self, muted: bool) {
            self.muted = muted;
        }
        fn mute_mic(&mut self, m: bool) {
            self.tx_mod_muted = m;
        }
    }
    impl RfAgc for MockChip {
        fn set_agc_mode(&mut self, _: AgcListeningMode, _: bool) {}
        fn set_agc_speed(&mut self, _: AgcSpeed) {}
        fn set_agc_table(&mut self, _: &[u16; 5]) {}
        fn get_agc_index(&mut self) -> i8 {
            0
        }
    }
    impl RfPowerSequencer for MockChip {
        fn tx_prepare(&mut self) {
            self.tx_on = true;
        }
        fn tx_ramp_up(&mut self, level: u8) {
            self.pa_level = level;
        }
        fn tx_unmute(&mut self) {}
        fn tx_mute(&mut self) {}
        fn tx_ramp_down(&mut self) {
            self.pa_level = 0;
        }
        fn tx_conclude(&mut self) {
            self.tx_on = false;
        }
        fn tx_state(&self) -> TransceiverTxState {
            if self.tx_on {
                TransceiverTxState::ActiveTransmit
            } else {
                TransceiverTxState::IdleRx
            }
        }
    }
    impl RadioService for MockChip {
        fn sleep(&mut self) {}
        fn wake(&mut self) {}
        fn set_xtal_freq_trim(&mut self, _: i16) {}
        fn set_rf_led(&mut self, led: RfLedState) {
            self.led = led;
        }
    }

    #[test]
    fn declarative_tx_thermal_and_crash_recovery() {
        let mut r = Radio::new(MockChip::new());
        let env = RadioEnv::NOMINAL;

        // 1. Dry-TX bench safety blocks RF emission cleanly.
        let mut dry = env;
        dry.dry_tx = true;
        assert_eq!(
            r.request_tx_start(Actor::Wire(0), tier::FG, TxPayload::Voice, &dry),
            TxRefusal::DryTx
        );
        assert!(!r.is_tx());

        // 2. App acquires TX + crashes -> revoke_actor immediately unkeys & restores RX!
        assert_eq!(
            r.request_tx_start(Actor::Proc(3), tier::FG, TxPayload::Voice, &env),
            TxRefusal::Granted
        );
        assert!(r.is_tx() && r.chip().tx_on && r.chip().led == RfLedState::TxRed);
        assert!(r.revoke_actor(Actor::Proc(3)));
        assert!(!r.is_tx() && !r.chip().tx_on && r.chip().led == RfLedState::Off);
        assert!(!r.chip().illegal_retune_while_tx);

        // 3. Thermal 85C cutoff aborts TX automatically on tick.
        assert_eq!(
            r.request_tx_start(Actor::INPUT, tier::EXCL, TxPayload::Voice, &env),
            TxRefusal::Granted
        );
        let mut hot = env;
        hot.mcu_temp_deci_c = 860;
        let mut aborted = false;
        for _ in 0..35 {
            let (ev, _) = r.tick_10ms(&hot);
            if ev == RadioEvent::TotExpired {
                aborted = true;
                break;
            }
        }
        assert!(aborted && !r.is_tx() && !r.chip().tx_on);
        assert!(r.thermal_lockout);

        // Verify 5.0 °C thermal cooldown hysteresis: 83.0 °C stays locked, 79.5 °C unlocks.
        let mut warm = env;
        warm.mcu_temp_deci_c = 830;
        let _ = r.tick_10ms(&warm);
        assert!(r.thermal_lockout);
        assert_eq!(
            r.request_tx_start(Actor::INPUT, tier::EXCL, TxPayload::Voice, &warm),
            TxRefusal::ThermalCutoff
        );
        let mut cool = env;
        cool.mcu_temp_deci_c = 795;
        let _ = r.tick_10ms(&cool);
        assert!(!r.thermal_lockout);

        // 4. FSK TX respects TxGate (battery critical blocks FSK too!).
        let mut crit = env;
        crit.battery_critical = true;
        assert_eq!(
            r.fsk_send(Actor::Proc(4), b"HELLO", &crit),
            Err(TxRefusal::BatteryCritical)
        );
        // 5. 1750 Hz tone burst must NOT assert REG_50 master TX mute (which would mute Tone1!).
        assert!(r.trigger_1750hz(Actor::INPUT, 500, &env));
        assert!(r.is_tx() && !r.chip().tx_mod_muted);
        r.stop_tx_now();
    }

    #[test]
    fn same_freq_vfos_do_not_alias_tx_slot() {
        let mut r = Radio::new(MockChip::new());
        r.tune(VfoSlot::VfoA, 145_500_000, None, None);
        r.tune(VfoSlot::VfoB, 145_500_000, None, None);
        assert_eq!(
            r.request_tx_start(
                Actor::INPUT,
                tier::EXCL,
                TxPayload::Voice,
                &RadioEnv::NOMINAL
            ),
            TxRefusal::Granted
        );
        assert!(r.is_slot_tx(VfoSlot::VfoA));
        assert!(!r.is_slot_tx(VfoSlot::VfoB));
        r.stop_tx_now();
        assert!(r.claims.winner(RfRes::SPK).is_none());

        // Regression: KRX Proc TX claim must also be released on stop_tx_now so RX unmutes.
        assert_eq!(
            r.request_tx_start(
                Actor::Proc(2),
                tier::FG,
                TxPayload::Voice,
                &RadioEnv::NOMINAL
            ),
            TxRefusal::Granted
        );
        r.request_tx_stop();
        assert!(r.claims.winner(RfRes::SPK).is_none());
        assert!(r.claims.winner(RfRes::TX).is_none());
        r.chip_mut().carrier = true;
        let _ = r.tick_10ms(&RadioEnv::NOMINAL);
        assert!(!r.chip().muted);
    }

    #[test]
    fn snapshot_computes_iaru_s_meter() {
        let mut r = Radio::new(MockChip::new());
        r.rssi_avg[0] = -93; // IARU VHF S9
        assert_eq!(r.snapshot(0, 0, 0).s_meter, 9);
        r.rssi_avg[0] = -123; // 30 dB below S9 -> S4
        assert_eq!(r.snapshot(0, 0, 0).s_meter, 4);
        r.rssi_avg[0] = -147; // noise floor -> S0
        assert_eq!(r.snapshot(0, 0, 0).s_meter, 0);
    }

    #[test]
    fn tx_lock_blocks_every_emission_path_and_quenches_active_tx() {
        let mut r = Radio::new(MockChip::new());
        r.tune(VfoSlot::VfoA, 145_500_000, None, None);

        let locked = RadioEnv {
            tx_locked: true,
            ..RadioEnv::NOMINAL
        };

        // 1. Physical PTT, Wire, KRX Proc, 1750 Hz burst, FSK, symbols, and PA diag writes all denied.
        assert_eq!(
            r.handle_ptt(PttMode::Momentary, true, 100, Actor::INPUT, &locked),
            PttOutcome::Started(TxRefusal::TxLocked)
        );
        assert_eq!(
            r.request_tx_start(Actor::Wire(0), tier::FG, TxPayload::Voice, &locked),
            TxRefusal::TxLocked
        );
        assert_eq!(
            r.request_tx_start(Actor::Proc(4), tier::FG, TxPayload::Baseband, &locked),
            TxRefusal::TxLocked
        );
        assert!(!r.trigger_1750hz(Actor::INPUT, 500, &locked));
        assert_eq!(
            r.fsk_send(Actor::Proc(2), b"APRS", &locked),
            Err(TxRefusal::TxLocked)
        );
        assert!(!r.emit_symbol_word(0x1234));
        assert!(!r.write_diag_reg(0x30, 0xC3FA));
        assert!(!r.write_diag_reg(0x36, 0xFFFF));
        assert!(!r.is_tx());
        assert!(!r.chip().tx_on);

        // 2. Enabling TX Lock mid-transmission immediately quenches active TX on next tick.
        assert_eq!(
            r.request_tx_start(Actor::INPUT, tier::EXCL, TxPayload::Voice, &RadioEnv::NOMINAL),
            TxRefusal::Granted
        );
        assert!(r.is_tx());
        let (ev, _) = r.tick_10ms(&locked);
        assert_eq!(ev, RadioEvent::TxEnded);
        assert!(!r.is_tx());
        assert!(!r.chip().tx_on);
    }

    #[test]
    fn declarative_rf_profile_persists_across_tunes_and_revokes_on_actor_exit() {
        let mut r = Radio::new(MockChip::new());
        let ook = ::abi::KrxRfProfile::OOK_ENVELOPE;
        r.set_rf_profile(Actor::Proc(7), Some(&ook));
        assert_eq!(r.profile_owner, 7);
        assert!(r.monitor);
        let gen_before = r.applied.rx_gen;

        // Sweeping frequencies via tune() must preserve the active profile.
        r.tune(VfoSlot::VfoA, 433_920_000, None, None);
        assert_eq!(r.profile_owner, 7);
        assert_ne!(r.applied.rx_gen, gen_before);
        assert_eq!(r.active_profile.mode, ::abi::RF_MODE_AM);
        assert_eq!(r.active_profile.bandwidth, ::abi::RF_BW_WIDE_OPEN);

        // Unrelated actor exit must NOT revoke PID 7's profile.
        assert!(!r.revoke_actor(Actor::Proc(8)));
        assert_eq!(r.profile_owner, 7);

        // Owning process exit automatically revokes the profile and reconciles back to VFO defaults.
        let gen_pre_revoke = r.applied.rx_gen;
        assert!(r.revoke_actor(Actor::Proc(7)));
        assert_eq!(r.profile_owner, 0);
        assert_ne!(r.applied.rx_gen, gen_pre_revoke);
    }

    #[test]
    fn fuzz_orthogonal_rf_profiles_and_presets() {
        let mut r = Radio::new(MockChip::new());
        // Verify all zero-cost const presets apply cleanly and revoke cleanly.
        for preset in [
            ::abi::KrxRfProfile::OOK_ENVELOPE,
            ::abi::KrxRfProfile::APRS_PACKET,
            ::abi::KrxRfProfile::SPECTRUM_SWEEP,
            ::abi::KrxRfProfile::CW,
            ::abi::KrxRfProfile::SSB_USB,
            ::abi::KrxRfProfile::RAW_DISCRIMINATOR,
        ] {
            r.set_rf_profile(Actor::Proc(3), Some(&preset));
            assert_eq!(r.profile_owner, 3);
            r.tune(VfoSlot::VfoA, 144_800_000, None, None);
            assert_eq!(r.profile_owner, 3);
            assert!(r.revoke_actor(Actor::Proc(3)));
            assert_eq!(r.profile_owner, 0);
        }

        // Fuzz 512 arbitrary/out-of-range KrxRfProfile structs (must never panic or OOB).
        let mut rng = 0x1357_9BDFu32;
        let mut next = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        for i in 0..512u32 {
            let p = ::abi::KrxRfProfile {
                mode: next() as u8,
                bandwidth: next() as u8,
                agc: next() as u8,
                af_filter: next() as u8,
                audio_route: next() as u8,
                compander: next() as u8,
                scrambler: next() as u8,
                flags: next() as u8,
                deviation_hz: next() as u16,
                bfo_offset_hz: next() as i16,
                demod_tap: next() as u8,
                squelch_mode: next() as u8,
                reserved: next() as u16,
            };
            let pid = ((i % 200) + 1) as u8;
            r.set_rf_profile(Actor::Proc(pid), Some(&p));
            r.tune(VfoSlot::VfoA, 433_920_000, None, None);
            assert!(r.revoke_actor(Actor::Proc(pid)));
            assert_eq!(r.profile_owner, 0);
        }
    }
}
