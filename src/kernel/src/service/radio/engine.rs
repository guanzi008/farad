//! Single-Owner Declarative Radio Engine (`Radio<R>`).
//!
//! Owns the primary RF transceiver `R: RadioService` privately (`R-SINGLE-RF-OWNER`),
//! unifies VFOs (`[ChannelRecord; 3]`), orthogonal 6-slot `ClaimTable`, `TxGate` +
//! non-blocking `TxPhase`, `Watch`, `RxSteController`, and declarative `resolve -> reconcile`
//! hardware convergence inside one lean, host-fuzzable `#![no_std]` kernel engine.

mod modem;
#[cfg(test)]
mod tests;
mod tx;

use super::channel::{RfPowerLevel, StepSetting, VfoSlot};
use super::claims::{Actor, ClaimIntent, ClaimTable, RfRes, claim_flags, tier};
use super::event::RadioEvent;
use super::modulation::{Bandwidth, ModulationMode};
use super::record::ChannelRecord;
use super::tone::{RxSteController, SubaudibleTone};
use super::tuner::AudioCrossbarSource;
use super::tx::{BcloPolicy, RadioEnv, TxGate, TxPhase, TxRefusal};
use super::view::{
    RADIO_FLAG_DUAL_WATCH, RADIO_FLAG_RX_OPEN, RADIO_FLAG_SUBAUDIBLE, RADIO_FLAG_TX, RadioView,
};
use super::watch::{CrossBandMode, DwTxPolicy, Watch, WatchMode};
use super::{RadioService, RfLedState};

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

        let prof_force_open = self.profile_owner != 0
            && ((self.active_profile.flags & ::abi::RF_PROF_SQUELCH_OPEN) != 0
                || self.active_profile.squelch_mode == ::abi::RF_SQL_FORCE_OPEN);
        let prof_muted = self.profile_owner != 0
            && self.active_profile.audio_route == ::abi::RF_ROUTE_MUTED;

        let audio_muted = if prof_muted {
            true
        } else if self.monitor || prof_force_open {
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
}
