//! Single Unified TX Safety Gate (`TxGate`) and Non-Blocking TX Sequencer.
//!
//! Every RF emission path (physical PTT, VOX, 1750 Hz burst, hardware FSK,
//! DAC baseband, timed CW/DTMF/WSPR, and RigWire) passes through `TxGate::check`
//! and `TxSeq`. Zero global `power_service()` lookups; all telemetry is passed via
//! `RadioEnv` so every thermal/voltage/BCLO/TOT invariant is host-testable.

use super::claims::{Actor, ClaimTable, RfRes};
use super::modulation::ModulationMode;
use super::record::ChannelRecord;
use super::tone::CssTailMode;

/// Snapshot of system environment fed into `Radio::tick` and `TxGate::check`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RadioEnv {
    pub mcu_temp_deci_c: i16,
    pub vdda_mv: u16,
    pub battery_low: bool,
    pub battery_critical: bool,
    pub is_charging: bool,
    pub calib_valid: bool,
    pub dry_tx: bool,
    pub pvd_quenched: bool,
    pub tx_locked: bool,
}

impl RadioEnv {
    pub const NOMINAL: Self = Self {
        mcu_temp_deci_c: 250,
        vdda_mv: 3300,
        battery_low: false,
        battery_critical: false,
        is_charging: false,
        calib_valid: true,
        dry_tx: false,
        pvd_quenched: false,
        tx_locked: false,
    };
}

/// Busy Channel Lockout (BCLO) policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BcloPolicy {
    Disabled = 0,
    CarrierOnly = 1,
    ToneMismatchOnly = 2,
}

impl BcloPolicy {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Disabled),
            1 => Some(Self::CarrierOnly),
            2 => Some(Self::ToneMismatchOnly),
            _ => None,
        }
    }
}

/// Physical PTT key behavior policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PttMode {
    Momentary = 0,
    Toggle = 1,
    DoublePressLatch = 2,
}

impl PttMode {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::Toggle,
            2 => Self::DoublePressLatch,
            _ => Self::Momentary,
        }
    }
}

/// Reason a transmission request was refused (shared between UI and TX gatekeeper).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TxRefusal {
    /// Allowed (used as `0` in compact ABI status fields).
    Granted = 0,
    BusyChannel = 1,
    ResourceLocked = 2,
    TxInhibited = 3,
    TotPenalty = 4,
    BatteryCritical = 5,
    ThermalCutoff = 6,
    ModeRxOnly = 7,
    CalibInvalid = 8,
    PttHeldAtBoot = 9,
    DryTx = 10,
    TxLocked = 11,
}

impl TxRefusal {
    #[inline(always)]
    pub const fn is_granted(self) -> bool {
        matches!(self, Self::Granted)
    }
}

/// Outcome of processing a physical or logical PTT transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PttOutcome {
    None,
    Started(TxRefusal),
    Stopped,
}

/// Active modulation payload during transmission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TxPayload {
    Voice = 0,
    Tone1750 = 1,
    Fsk = 2,
    Baseband = 3,
}

/// Non-blocking TX sequencer state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxPhase {
    Idle,
    LeadIn { rem_ms: u16, payload: TxPayload },
    Active { payload: TxPayload },
    Tail { rem_ms: u16, ste: CssTailMode },
}

impl TxPhase {
    #[inline(always)]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }

    #[inline(always)]
    pub const fn is_keyed(self) -> bool {
        matches!(self, Self::LeadIn { .. } | Self::Active { .. })
    }
}

/// Pure single-source TX safety gatekeeper.
pub struct TxGate;

impl TxGate {
    #[allow(clippy::too_many_arguments)]
    pub fn check(
        ch: &ChannelRecord,
        env: &RadioEnv,
        claims: &ClaimTable,
        actor: Actor,
        req_tier: u8,
        bclo: BcloPolicy,
        carrier_on_slot: bool,
        tone_matched_on_slot: bool,
        tot_locked_out: bool,
        ptt_released_since_boot: bool,
        already_keyed: bool,
    ) -> TxRefusal {
        if already_keyed {
            return TxRefusal::ResourceLocked;
        }
        if env.tx_locked {
            return TxRefusal::TxLocked;
        }
        if env.dry_tx {
            return TxRefusal::DryTx;
        }
        if !ptt_released_since_boot && actor == Actor::INPUT {
            return TxRefusal::PttHeldAtBoot;
        }
        if !env.calib_valid {
            return TxRefusal::CalibInvalid;
        }
        if env.battery_critical && !env.is_charging {
            return TxRefusal::BatteryCritical;
        }
        let vdda_ok = env.vdda_mv < 1800 || env.vdda_mv >= 2850;
        if env.mcu_temp_deci_c >= 850 || !vdda_ok {
            return TxRefusal::ThermalCutoff;
        }
        if tot_locked_out {
            return TxRefusal::TotPenalty;
        }
        if ch.tx_inhibit() || ch.rx_frequency_hz == 0 || ch.effective_tx_freq().raw() == 0 {
            return TxRefusal::TxInhibited;
        }
        if matches!(
            ch.modulation_mode(),
            ModulationMode::Am | ModulationMode::AmB | ModulationMode::Wfm
        ) {
            return TxRefusal::ModeRxOnly;
        }
        if ch.busy_lock() && carrier_on_slot {
            let eff_bclo = if ch.tone_bclo() {
                BcloPolicy::ToneMismatchOnly
            } else {
                bclo
            };
            match eff_bclo {
                BcloPolicy::Disabled => {}
                BcloPolicy::CarrierOnly => return TxRefusal::BusyChannel,
                BcloPolicy::ToneMismatchOnly => {
                    if !tone_matched_on_slot {
                        return TxRefusal::BusyChannel;
                    }
                }
            }
        }
        if claims.is_blocked(actor, req_tier, RfRes::TX, false) {
            return TxRefusal::ResourceLocked;
        }
        TxRefusal::Granted
    }
}

/// Thermal / supply foldback decision evaluated periodically during TX.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalAction {
    None,
    FoldToMed,
    FoldToLow,
    AbortTx,
}

#[inline]
pub fn eval_thermal(env: &RadioEnv, current_power: u8, already_folded: bool) -> ThermalAction {
    let vdda_valid = env.vdda_mv >= 1800;
    if env.mcu_temp_deci_c >= 850 || (vdda_valid && env.vdda_mv < 2850) {
        ThermalAction::AbortTx
    } else if env.mcu_temp_deci_c >= 780 || (vdda_valid && env.vdda_mv < 2950) {
        if !already_folded || current_power != 0 {
            ThermalAction::FoldToLow
        } else {
            ThermalAction::None
        }
    } else if !already_folded
        && (env.mcu_temp_deci_c >= 650 || env.battery_low || (vdda_valid && env.vdda_mv < 3050))
        && current_power >= 2
    {
        ThermalAction::FoldToMed
    } else {
        ThermalAction::None
    }
}

/// Hysteresis-latched dynamic TX power derating governor (`4 B`).
///
/// Smoothly folds TX power (`High -> Mid -> Low`) before hard thermal (`85.0 °C`) or
/// brownout (`2.85 V`) cutoffs, with `3.0 °C` cooldown hysteresis so PA bias never
/// oscillates when hovering near a thermal threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxPowerGovernor {
    /// Active power cap: `2` = unlimited (High), `1` = Mid max, `0` = Low max.
    pub max_allowed_power: u8,
    pub thermal_folded: bool,
    pub battery_folded: bool,
    _pad: u8,
}

impl TxPowerGovernor {
    pub const fn new() -> Self {
        Self {
            max_allowed_power: 2,
            thermal_folded: false,
            battery_folded: false,
            _pad: 0,
        }
    }

    /// Evaluate live environment and return `(effective_power_level, derated)`.
    pub fn evaluate(&mut self, env: &RadioEnv, requested_power: u8) -> (u8, bool) {
        let req = requested_power.min(2);
        let vdda_valid = env.vdda_mv >= 1800;

        // Thermal ceiling with 3.0 °C hysteresis bands:
        // Enter Low @ >= 78.0 °C (clears <= 75.0 °C)
        // Enter Mid @ >= 70.0 °C (clears <= 67.0 °C)
        let thermal_cap = if env.mcu_temp_deci_c >= 780
            || (self.max_allowed_power == 0 && self.thermal_folded && env.mcu_temp_deci_c > 750)
        {
            self.thermal_folded = true;
            0u8
        } else if env.mcu_temp_deci_c >= 700 || (self.thermal_folded && env.mcu_temp_deci_c > 670) {
            self.thermal_folded = true;
            1u8
        } else {
            self.thermal_folded = false;
            2u8
        };

        // Supply / battery-sag cap (protects against mid-TX voltage collapse)
        let supply_cap = if vdda_valid && env.vdda_mv < 2950 {
            self.battery_folded = true;
            0u8
        } else if env.battery_low || (vdda_valid && env.vdda_mv < 3050) {
            self.battery_folded = true;
            1u8
        } else {
            self.battery_folded = false;
            2u8
        };

        self.max_allowed_power = thermal_cap.min(supply_cap);
        let eff = req.min(self.max_allowed_power);
        (eff, eff < req)
    }
}

/// Transmission payload family bound to an active `TxPermit` (Blueprint Rev 2 §C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TxPayloadKind {
    Voice = 0,
    Tone1750 = 1,
    FskPacket = 2,
    SymbolStream = 3,
    BasebandDac = 4,
}

/// Short-lived, auditable TX authorization permit issued by `TxGate` (Blueprint Rev 2 §C).
///
/// Binds every emission (PTT, VOX, FSK, `rf_bulk::SYMBOLS`, RigWire) to a validated
/// frequency, power ceiling, payload kind, and hard deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxPermit {
    pub actor: Actor,
    pub freq_hz: u32,
    pub issued_ms: u32,
    pub max_duration_ms: u32,
    pub power_cap: u8,
    pub payload: TxPayloadKind,
}

impl TxPermit {
    /// Maximum aggregate duration (ms) permitted for a single `rf_bulk::SYMBOLS` burst.
    pub const MAX_SYMBOL_BURST_MS: u32 = 2_000;
    /// Maximum symbol count per burst call.
    pub const MAX_SYMBOLS_PER_BURST: usize = 256;

    /// Returns `true` if `now_ms` has passed this permit's hard deadline (wrap-safe).
    #[inline(always)]
    pub const fn is_expired(&self, now_ms: u32) -> bool {
        now_ms.wrapping_sub(self.issued_ms) >= self.max_duration_ms
    }

    /// Validate a bounded symbol-stream burst against this permit's payload kind and deadline.
    pub const fn admits_symbol_burst(&self, count: usize, total_us: u32, now_ms: u32) -> bool {
        if !matches!(self.payload, TxPayloadKind::SymbolStream) {
            return false;
        }
        if count == 0 || count > Self::MAX_SYMBOLS_PER_BURST || self.is_expired(now_ms) {
            return false;
        }
        let burst_ms = total_us.div_ceil(1000);
        if burst_ms > Self::MAX_SYMBOL_BURST_MS {
            return false;
        }
        let elapsed_ms = now_ms.wrapping_sub(self.issued_ms);
        elapsed_ms.saturating_add(burst_ms) <= self.max_duration_ms
    }
}

/// Monotonic PVD brownout quench latch (Blueprint Rev 2 §C).
///
/// Unlike a read-and-clear flag (which any intermediate `radio_env()` call could drop),
/// `PvdQuenchLatch` stays latched until radio-state reconciliation explicitly acknowledges
/// hardware TX-off convergence.
#[derive(Debug, Default)]
pub struct PvdQuenchLatch {
    epoch: core::sync::atomic::AtomicU32,
    acked_epoch: core::sync::atomic::AtomicU32,
}

impl PvdQuenchLatch {
    pub const fn new() -> Self {
        Self {
            epoch: core::sync::atomic::AtomicU32::new(0),
            acked_epoch: core::sync::atomic::AtomicU32::new(0),
        }
    }

    /// Called from the PVD brownout ISR (idempotent, wait-free, monotonic).
    #[inline(always)]
    pub fn latch_from_isr(&self) {
        use core::sync::atomic::Ordering;
        let cur = self.epoch.load(Ordering::Relaxed);
        self.epoch.store(cur.wrapping_add(1), Ordering::Release);
    }

    /// Snapshot current quench state without clearing it.
    #[inline(always)]
    pub fn is_latched(&self) -> bool {
        use core::sync::atomic::Ordering;
        self.epoch.load(Ordering::Acquire) != self.acked_epoch.load(Ordering::Acquire)
    }

    /// Snapshot the current latch epoch before reconciling hardware TX-off.
    #[inline(always)]
    pub fn snapshot_epoch(&self) -> u32 {
        self.epoch.load(core::sync::atomic::Ordering::Acquire)
    }

    /// Acknowledge only up to `reconciled_epoch` — if a second PVD IRQ fired during
    /// reconciliation, `is_latched()` remains `true`!
    #[inline(always)]
    pub fn acknowledge_after_reconcile(&self, reconciled_epoch: u32) {
        self.acked_epoch
            .store(reconciled_epoch, core::sync::atomic::Ordering::Release);
    }
}

/// Event emitted by [`TotCountdown`] on each active TX tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TotEvent {
    /// Normal transmission within timeout budget.
    Ok,
    /// Pre-expiry warning pip should sound (emitted once per second during final `warn_sec`).
    WarnPip { remaining_sec: u16 },
    /// Timeout limit reached: caller must immediately unkey PA and enter cooldown.
    Expired,
    /// Transmission blocked because PA cooldown penalty is still active.
    CooldownBlocked { cooldown_rem_ms: u32 },
}

/// Transmit Timeout Timer (TOT) with pre-expiry warning pips and mandatory PA cooldown lockout.
///
/// Prevents stuck-PTT PA thermal runaway and repeater hogging without floating-point math.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TotCountdown {
    /// Maximum continuous TX duration in seconds (`0` = disabled).
    pub limit_sec: u16,
    /// Pre-expiry warning window in seconds (e.g. `10` -> pips during final 10 seconds).
    pub warn_sec: u16,
    /// Mandatory cooldown lockout duration (ms) after a TOT expiry before TX is re-admitted.
    pub penalty_ms: u32,
    elapsed_ms: u32,
    cooldown_rem_ms: u32,
    last_warn_sec: u16,
}

impl Default for TotCountdown {
    fn default() -> Self {
        Self::new(180, 10, 5_000)
    }
}

impl TotCountdown {
    pub const fn new(limit_sec: u16, warn_sec: u16, penalty_ms: u32) -> Self {
        Self {
            limit_sec,
            warn_sec,
            penalty_ms,
            elapsed_ms: 0,
            cooldown_rem_ms: 0,
            last_warn_sec: u16::MAX,
        }
    }

    #[inline]
    pub const fn is_locked_out(&self) -> bool {
        self.cooldown_rem_ms > 0
    }

    #[inline]
    pub const fn remaining_sec(&self) -> u16 {
        if self.limit_sec == 0 {
            return u16::MAX;
        }
        let elapsed_sec = (self.elapsed_ms / 1_000) as u16;
        self.limit_sec.saturating_sub(elapsed_sec)
    }

    /// Call when PTT is released (resets active TX timer while preserving any cooldown penalty).
    #[inline]
    pub const fn on_unkey(&mut self) {
        self.elapsed_ms = 0;
        self.last_warn_sec = u16::MAX;
    }

    /// Advance cooldown timer while unkeyed.
    #[inline]
    pub const fn tick_idle(&mut self, dt_ms: u32) {
        self.cooldown_rem_ms = self.cooldown_rem_ms.saturating_sub(dt_ms);
    }

    /// Advance TOT by `dt_ms` while keyed.
    pub fn tick_tx(&mut self, dt_ms: u32) -> TotEvent {
        if self.cooldown_rem_ms > 0 {
            return TotEvent::CooldownBlocked {
                cooldown_rem_ms: self.cooldown_rem_ms,
            };
        }
        if self.limit_sec == 0 {
            return TotEvent::Ok;
        }
        self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms);
        let limit_ms = (self.limit_sec as u32) * 1_000;
        if self.elapsed_ms >= limit_ms {
            self.elapsed_ms = 0;
            self.last_warn_sec = u16::MAX;
            self.cooldown_rem_ms = self.penalty_ms;
            return TotEvent::Expired;
        }
        let rem_sec = ((limit_ms - self.elapsed_ms + 999) / 1_000) as u16;
        if self.warn_sec > 0 && rem_sec <= self.warn_sec && rem_sec < self.last_warn_sec {
            self.last_warn_sec = rem_sec;
            return TotEvent::WarnPip {
                remaining_sec: rem_sec,
            };
        }
        TotEvent::Ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tot_countdown_emits_warn_pips_expires_and_enforces_cooldown() {
        let mut tot = TotCountdown::new(30, 5, 4_000);
        assert!(!tot.is_locked_out());
        // 24 seconds of TX: OK, no warning yet
        assert_eq!(tot.tick_tx(24_000), TotEvent::Ok);
        // At 25.1s -> 5s remaining -> WarnPip(5)
        assert_eq!(tot.tick_tx(1_100), TotEvent::WarnPip { remaining_sec: 5 });
        // Same second -> no duplicate pip
        assert_eq!(tot.tick_tx(200), TotEvent::Ok);
        // At 29.1s -> 1s remaining -> WarnPip(1)
        assert_eq!(tot.tick_tx(3_800), TotEvent::WarnPip { remaining_sec: 1 });
        // At 30.1s -> Expired + 4s cooldown lockout
        assert_eq!(tot.tick_tx(1_000), TotEvent::Expired);
        assert!(tot.is_locked_out());
        assert_eq!(
            tot.tick_tx(100),
            TotEvent::CooldownBlocked {
                cooldown_rem_ms: 4_000
            }
        );
        // Wait out cooldown
        tot.tick_idle(2_500);
        assert!(tot.is_locked_out());
        tot.tick_idle(1_500);
        assert!(!tot.is_locked_out());
        assert_eq!(tot.tick_tx(500), TotEvent::Ok);
    }

    #[test]
    fn tx_power_governor_progressive_foldback_and_hysteresis() {
        let mut gov = TxPowerGovernor::new();
        let mut env = RadioEnv::NOMINAL;

        // Nominal -> full requested High power
        assert_eq!(gov.evaluate(&env, 2), (2, false));

        // 71.0 °C -> folds High to Mid
        env.mcu_temp_deci_c = 710;
        assert_eq!(gov.evaluate(&env, 2), (1, true));
        // 68.5 °C stays latched at Mid (3.0 °C hysteresis prevents flapping!)
        env.mcu_temp_deci_c = 685;
        assert_eq!(gov.evaluate(&env, 2), (1, true));
        // 79.0 °C -> folds further to Low
        env.mcu_temp_deci_c = 790;
        assert_eq!(gov.evaluate(&env, 2), (0, true));
        // 76.0 °C stays latched at Low
        env.mcu_temp_deci_c = 760;
        assert_eq!(gov.evaluate(&env, 2), (0, true));
        // 74.0 °C recovers from Low -> Mid (still > 67.0 °C)
        env.mcu_temp_deci_c = 740;
        assert_eq!(gov.evaluate(&env, 2), (1, true));
        // 66.0 °C recovers cleanly to full High
        env.mcu_temp_deci_c = 660;
        assert_eq!(gov.evaluate(&env, 2), (2, false));

        // Low battery folds High -> Mid; severe rail droop folds to Low
        env.battery_low = true;
        assert_eq!(gov.evaluate(&env, 2), (1, true));
        assert_eq!(gov.evaluate(&env, 1), (1, false));
        env.vdda_mv = 2900;
        assert_eq!(gov.evaluate(&env, 2), (0, true));
    }

    #[test]
    fn tx_permit_bounds_symbol_bursts_and_expiry() {
        let permit = TxPermit {
            actor: Actor::Proc(1),
            freq_hz: 144_800_000,
            issued_ms: 1_000,
            max_duration_ms: 1_500,
            power_cap: 1,
            payload: TxPayloadKind::SymbolStream,
        };
        assert!(permit.admits_symbol_burst(64, 500_000, 1_100));
        // Exceeds remaining permit duration (elapsed 1000ms + burst 800ms > 1500ms)
        assert!(!permit.admits_symbol_burst(64, 800_000, 2_000));
        // Exceeds symbol count cap
        assert!(!permit.admits_symbol_burst(300, 100_000, 1_100));
        // Expired permit
        assert!(permit.is_expired(2_500));
        assert!(!permit.admits_symbol_burst(10, 10_000, 2_500));
    }

    #[test]
    fn pvd_quench_latch_preserves_concurrent_isr_during_reconcile() {
        let latch = PvdQuenchLatch::new();
        assert!(!latch.is_latched());
        latch.latch_from_isr();
        assert!(latch.is_latched());
        // Reading never clears
        assert!(latch.is_latched());

        let ep = latch.snapshot_epoch();
        // A second brownout IRQ fires mid-reconciliation!
        latch.latch_from_isr();
        latch.acknowledge_after_reconcile(ep);
        // Must STILL be latched because epoch advanced past `ep`
        assert!(latch.is_latched());

        let ep2 = latch.snapshot_epoch();
        latch.acknowledge_after_reconcile(ep2);
        assert!(!latch.is_latched());
    }
}
