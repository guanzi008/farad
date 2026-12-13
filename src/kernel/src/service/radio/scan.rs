//! Decoupled Frequency & Memory Channel Scan State Machine (`ScanPlan`).
//!
//! Zero-heap, deterministic scanner engine usable by the microkernel coordinator,
//! background sweep services, and external `.krx` scanner applications.

use super::birdie::{BirdieGuard, DEFAULT_RF_XTAL_HZ};
use super::squelch::SignalMetrics;

/// Dynamic scan dwell decision computed from live channel telemetry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanDwellAction {
    /// Channel is dead-quiet well below threshold; safe to advance early (`~2x` scan speed).
    SkipEarly,
    /// Keep normal dwell timer.
    Normal,
    /// Marginal / weak-voice activity detected; extend dwell time to avoid missing weak signals.
    ExtendProbe(u16),
}

/// Adaptive Scan Dwell Evaluator (zero-state, deterministic).
pub struct AdaptiveScanDwell;

impl AdaptiveScanDwell {
    /// Evaluate whether a scanning step at `elapsed_ms` should skip early, continue normally,
    /// or extend dwell to confirm a marginal weak-voice carrier.
    pub fn evaluate(
        metrics: &SignalMetrics,
        floor_dbm: i16,
        base_dwell_ms: u16,
        elapsed_ms: u16,
    ) -> ScanDwellAction {
        if metrics.carrier_open {
            return ScanDwellAction::Normal;
        }
        let fast_ms = (base_dwell_ms / 2).max(15);
        let voice_p = metrics.voice_probability();
        if voice_p >= 40 || metrics.rssi_dbm >= floor_dbm.saturating_add(6) {
            return ScanDwellAction::ExtendProbe((base_dwell_ms.saturating_mul(2)).min(250));
        }
        if elapsed_ms >= fast_ms
            && metrics.rssi_dbm <= floor_dbm.saturating_add(2)
            && metrics.noise >= 70
        {
            return ScanDwellAction::SkipEarly;
        }
        ScanDwellAction::Normal
    }
}

/// Resume policy after a carrier is detected during scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScanResumeMode {
    /// Pause on carrier until carrier drops + hang delay elapses (Carrier-Operated).
    Carrier = 0,
    /// Dwell for a fixed timeout even while carrier stays active (Time-Operated).
    Timed = 1,
    /// Stop scanning immediately upon the first valid carrier hit (Search / One-Shot).
    StopOnHit = 2,
}

/// Active state of a [`ScanPlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ScanState {
    Idle = 0,
    Stepping = 1,
    Holding = 2,
    Locked = 3,
}

/// Output action produced by [`ScanPlan::tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStepResult {
    /// Remain on the current frequency; no retune needed.
    Stay,
    /// Retune receiver to the given frequency in Hz.
    Tune(u32),
    /// Carrier hit confirmed under [`ScanResumeMode::StopOnHit`]; scanner halted.
    HitStopped(u32),
}

/// Compact, zero-allocation frequency range scanner state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ScanPlan {
    pub start_hz: u32,
    pub end_hz: u32,
    pub current_hz: u32,
    pub step_hz: u32,
    pub dwell_ms: u16,
    pub hang_ms: u16,
    pub elapsed_ms: u16,
    pub resume: ScanResumeMode,
    pub state: ScanState,
}

impl ScanPlan {
    pub const fn new(
        start_hz: u32,
        end_hz: u32,
        step_hz: u32,
        dwell_ms: u16,
        hang_ms: u16,
        resume: ScanResumeMode,
    ) -> Self {
        let (lo, hi) = if start_hz <= end_hz {
            (start_hz, end_hz)
        } else {
            (end_hz, start_hz)
        };
        let step = if step_hz == 0 { 12_500 } else { step_hz };
        Self {
            start_hz: lo,
            end_hz: hi,
            current_hz: lo,
            step_hz: step,
            dwell_ms,
            hang_ms,
            elapsed_ms: 0,
            resume,
            state: ScanState::Idle,
        }
    }

    #[inline(always)]
    pub fn start(&mut self) -> u32 {
        self.current_hz = self.start_hz;
        self.elapsed_ms = 0;
        self.state = ScanState::Stepping;
        self.current_hz
    }

    #[inline(always)]
    pub fn stop(&mut self) {
        self.state = ScanState::Idle;
        self.elapsed_ms = 0;
    }

    #[inline(always)]
    pub fn is_active(&self) -> bool {
        matches!(self.state, ScanState::Stepping | ScanState::Holding)
    }

    /// Advance the scan state machine by `dt_ms` given current `carrier_active`.
    pub fn tick(&mut self, dt_ms: u16, carrier_active: bool) -> ScanStepResult {
        match self.state {
            ScanState::Idle | ScanState::Locked => ScanStepResult::Stay,
            ScanState::Stepping => {
                if carrier_active {
                    self.elapsed_ms = 0;
                    if self.resume == ScanResumeMode::StopOnHit {
                        self.state = ScanState::Locked;
                        return ScanStepResult::HitStopped(self.current_hz);
                    }
                    self.state = ScanState::Holding;
                    return ScanStepResult::Stay;
                }
                self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms);
                if self.elapsed_ms >= self.dwell_ms {
                    self.elapsed_ms = 0;
                    let next = self.current_hz.saturating_add(self.step_hz);
                    self.current_hz = if next > self.end_hz {
                        self.start_hz
                    } else {
                        next
                    };
                    ScanStepResult::Tune(self.current_hz)
                } else {
                    ScanStepResult::Stay
                }
            }
            ScanState::Holding => {
                let should_count = match self.resume {
                    ScanResumeMode::Carrier => !carrier_active,
                    ScanResumeMode::Timed => true,
                    ScanResumeMode::StopOnHit => false,
                };
                if should_count {
                    self.elapsed_ms = self.elapsed_ms.saturating_add(dt_ms);
                    if self.elapsed_ms >= self.hang_ms {
                        self.elapsed_ms = 0;
                        self.state = ScanState::Stepping;
                        let next = self.current_hz.saturating_add(self.step_hz);
                        self.current_hz = if next > self.end_hz {
                            self.start_hz
                        } else {
                            next
                        };
                        return ScanStepResult::Tune(self.current_hz);
                    }
                } else {
                    self.elapsed_ms = 0;
                }
                ScanStepResult::Stay
            }
        }
    }
}

/// Compact `32 B` (256-bit) `O(1)` double-hashed Bloom filter for `SKIP MEM` frequency masking.
///
/// Allows a VFO or spectrum scanner to skip hundreds of already-known memory channels in
/// constant time (`0` flash reads, `0` heap, exact power-of-two `32 B` SRAM).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct FreqSkipFilter {
    bits: [u64; 4],
    count: u16,
}

impl FreqSkipFilter {
    pub const fn new() -> Self {
        Self {
            bits: [0; 4],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.bits = [0; 4];
        self.count = 0;
    }

    #[inline(always)]
    pub const fn len(&self) -> u16 {
        self.count
    }

    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Quantize frequency to 2.5 kHz buckets (`freq_hz >> 11`) so minor ±500 Hz offset
    /// variations still match the same memory channel bucket.
    #[inline(always)]
    const fn hashes(freq_hz: u32) -> (usize, usize) {
        let key = freq_hz >> 11;
        let h1 = key.wrapping_mul(0x9E37_79B1);
        let h2 = (key ^ (h1 >> 16)).wrapping_mul(0x85EB_CA6B);
        (((h1 >> 24) & 0xFF) as usize, ((h2 >> 24) & 0xFF) as usize)
    }

    #[inline]
    pub fn insert(&mut self, freq_hz: u32) {
        if freq_hz == 0 {
            return;
        }
        let (b1, b2) = Self::hashes(freq_hz);
        self.bits[b1 >> 6] |= 1u64 << (b1 & 63);
        self.bits[b2 >> 6] |= 1u64 << (b2 & 63);
        self.count = self.count.saturating_add(1);
    }

    /// Returns `true` if `freq_hz` is probably in the skip set (guaranteed zero false negatives).
    #[inline]
    pub const fn may_contain(&self, freq_hz: u32) -> bool {
        if self.count == 0 || freq_hz == 0 {
            return false;
        }
        let (b1, b2) = Self::hashes(freq_hz);
        ((self.bits[b1 >> 6] >> (b1 & 63)) & 1) != 0 && ((self.bits[b2 >> 6] >> (b2 & 63)) & 1) != 0
    }
}

/// Exact zero-heap session lockout ring for instant manual channel/spur temp-skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockoutList<const N: usize> {
    freqs: [u32; N],
    len: u8,
    cursor: u8,
}

impl<const N: usize> LockoutList<N> {
    pub const fn new() -> Self {
        Self {
            freqs: [0; N],
            len: 0,
            cursor: 0,
        }
    }

    pub fn clear(&mut self) {
        self.freqs = [0; N];
        self.len = 0;
        self.cursor = 0;
    }

    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    pub fn contains(&self, freq_hz: u32) -> bool {
        if freq_hz == 0 {
            return false;
        }
        let n = self.len as usize;
        let mut i = 0;
        while i < n {
            if self.freqs[i] == freq_hz {
                return true;
            }
            i += 1;
        }
        false
    }

    /// Add `freq_hz` to the exact lockout list (FIFO ring eviction when full).
    pub fn add(&mut self, freq_hz: u32) {
        if freq_hz == 0 || N == 0 || self.contains(freq_hz) {
            return;
        }
        let idx = self.cursor as usize;
        self.freqs[idx] = freq_hz;
        self.cursor = ((idx + 1) % N) as u8;
        if (self.len as usize) < N {
            self.len += 1;
        }
    }
}

/// High-speed scan profile controlling coarse-to-fine dwell and hit thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FastScanMode {
    /// Balanced sensitivity & speed (`~450–650 ch/s`, +5 dB over noise floor triggers Stage 2).
    Normal = 0,
    /// Ultra-fast turbo sweep (`~800–1,200 ch/s`, +8 dB over noise floor triggers Stage 2).
    Turbo = 1,
    /// Close-Call / near-field capture (`~1,000+ ch/s`, +18 dB strong local carrier threshold).
    CloseCall = 2,
}

impl FastScanMode {
    /// Coarse RSSI margin above adaptive noise floor (in dB) required to promote a hop
    /// from Stage 1 (single-reg RSSI probe) to Stage 2 (full demod/BirdieGuard confirm).
    #[inline(always)]
    pub const fn coarse_margin_db(self) -> i16 {
        match self {
            Self::Normal => 5,
            Self::Turbo => 8,
            Self::CloseCall => 18,
        }
    }

    /// Microsecond PLL settle hint for Stage-1 coarse RSSI probing.
    #[inline(always)]
    pub const fn stage1_settle_us(self, vco_recal: bool) -> u16 {
        if vco_recal {
            2_000
        } else {
            match self {
                Self::Normal => 1_200,
                Self::Turbo | Self::CloseCall => 800,
            }
        }
    }

    /// Microsecond settle hint for Stage-2 full noise/glitch/SNR/tone verification.
    #[inline(always)]
    pub const fn stage2_confirm_us(self) -> u16 {
        match self {
            Self::Normal => 4_000,
            Self::Turbo => 3_000,
            Self::CloseCall => 2_500,
        }
    }
}

/// Pipeline stage of [`FastScanEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FastScanStage {
    Idle = 0,
    /// Stage 1: ultra-fast single-register RSSI probe (~0.8–1.2 ms/step).
    CoarseRssi = 1,
    /// Stage 2: candidate passed coarse RSSI; confirming with full telemetry + `BirdieGuard`.
    Confirm = 2,
    /// Active verified carrier hit; holding per `ScanResumeMode`.
    Holding = 3,
    /// Locked on confirmed hit (`ScanResumeMode::StopOnHit`).
    Locked = 4,
}

/// Output command returned by [`FastScanEngine`] probe callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastScanAction {
    /// Stay on current frequency (holding carrier or idle).
    Stay,
    /// Retune via `tune_sweep_fast(freq_hz)` and wait `settle_us` before calling `on_coarse_rssi`.
    TuneFast { freq_hz: u32, settle_us: u16 },
    /// Candidate signal detected! Wait `settle_us` and call `on_confirm_metrics`.
    ProbeFull { freq_hz: u32, settle_us: u16 },
    /// Confirmed carrier hit under `StopOnHit` (or Close-Call lock).
    HitLocked(u32),
}

/// Two-Stage Ultra-Fast Hardware-Agnostic Scanner Engine (`800–1,200+ ch/s`).
///
/// Combines:
/// 1. **Stage 1 Coarse RSSI Instant-Reject**: tracks an adaptive noise floor EMA and skips
///    dead channels after a single `REG_67` read (`~800 µs` in-band PLL hop).
/// 2. **Stage 2 `BirdieGuard` + `AdaptiveScanDwell` Confirm**: verifies candidates with full
///    SNR/noise/glitch/tone metrics so `144/156/432 MHz` internal spurs never cause false locks.
/// 3. **`O(1)` `SKIP MEM` + Exact Session Lockout**: skips known memories and manually locked
///    channels in `0 µs` before touching the PLL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FastScanEngine {
    pub start_hz: u32,
    pub end_hz: u32,
    pub current_hz: u32,
    pub step_hz: u32,
    pub hang_ms: u16,
    pub hold_elapsed_ms: u16,
    pub noise_floor_dbm: i16,
    pub active_sysclk_hz: u32,
    pub xtal_hz: u32,
    pub mode: FastScanMode,
    pub resume: ScanResumeMode,
    pub stage: FastScanStage,
    pub skip_mem_enabled: bool,
    pub skip_mem: FreqSkipFilter,
    pub lockouts: LockoutList<16>,
    pub hops_total: u32,
    pub coarse_skips: u32,
    pub birdie_rejects: u32,
}

impl FastScanEngine {
    pub const fn new(
        start_hz: u32,
        end_hz: u32,
        step_hz: u32,
        hang_ms: u16,
        mode: FastScanMode,
        resume: ScanResumeMode,
    ) -> Self {
        let (lo, hi) = if start_hz <= end_hz {
            (start_hz, end_hz)
        } else {
            (end_hz, start_hz)
        };
        let step = if step_hz == 0 { 12_500 } else { step_hz };
        Self {
            start_hz: lo,
            end_hz: hi,
            current_hz: lo,
            step_hz: step,
            hang_ms,
            hold_elapsed_ms: 0,
            noise_floor_dbm: -120,
            active_sysclk_hz: 48_000_000,
            xtal_hz: DEFAULT_RF_XTAL_HZ,
            mode,
            resume,
            stage: FastScanStage::Idle,
            skip_mem_enabled: false,
            skip_mem: FreqSkipFilter::new(),
            lockouts: LockoutList::new(),
            hops_total: 0,
            coarse_skips: 0,
            birdie_rejects: 0,
        }
    }

    /// Start scanning from `start_hz`, advancing past any locked-out or `SKIP MEM` frequencies.
    pub fn start(&mut self) -> FastScanAction {
        self.current_hz = self.start_hz;
        self.hold_elapsed_ms = 0;
        self.stage = FastScanStage::CoarseRssi;
        if self.is_skipped(self.current_hz) {
            self.advance_to_next_unskipped();
        }
        self.hops_total = self.hops_total.saturating_add(1);
        FastScanAction::TuneFast {
            freq_hz: self.current_hz,
            settle_us: self.mode.stage1_settle_us(true),
        }
    }

    #[inline(always)]
    pub fn stop(&mut self) {
        self.stage = FastScanStage::Idle;
        self.hold_elapsed_ms = 0;
    }

    /// Lock out the current frequency for this scan session and immediately advance.
    pub fn lockout_current_and_advance(&mut self) -> FastScanAction {
        self.lockouts.add(self.current_hz);
        self.hold_elapsed_ms = 0;
        self.stage = FastScanStage::CoarseRssi;
        let prev = self.current_hz;
        self.advance_to_next_unskipped();
        self.tune_action(prev)
    }

    #[inline]
    fn is_skipped(&self, freq_hz: u32) -> bool {
        self.lockouts.contains(freq_hz)
            || (self.skip_mem_enabled && self.skip_mem.may_contain(freq_hz))
    }

    /// Advance `current_hz` to the next non-skipped step (bounded to prevent infinite loops
    /// if the entire range is masked).
    fn advance_to_next_unskipped(&mut self) {
        let span = self.end_hz.saturating_sub(self.start_hz);
        let max_steps = (span / self.step_hz).saturating_add(1).min(4096);
        for _ in 0..max_steps {
            let next = self.current_hz.saturating_add(self.step_hz);
            self.current_hz = if next > self.end_hz || next < self.start_hz {
                self.start_hz
            } else {
                next
            };
            if !self.is_skipped(self.current_hz) {
                break;
            }
        }
    }

    #[inline]
    fn tune_action(&mut self, prev_hz: u32) -> FastScanAction {
        let vco_recal = (prev_hz >= 280_000_000) != (self.current_hz >= 280_000_000)
            || self.current_hz.abs_diff(prev_hz) >= 2_000_000;
        self.hops_total = self.hops_total.saturating_add(1);
        FastScanAction::TuneFast {
            freq_hz: self.current_hz,
            settle_us: self.mode.stage1_settle_us(vco_recal),
        }
    }

    /// Stage 1 callback: feed single-register calibrated RSSI (dBm) after `TuneFast` settles.
    pub fn on_coarse_rssi(&mut self, rssi_dbm: i16) -> FastScanAction {
        if self.stage != FastScanStage::CoarseRssi {
            return FastScanAction::Stay;
        }
        let threshold = self
            .noise_floor_dbm
            .saturating_add(self.mode.coarse_margin_db());
        if rssi_dbm < threshold {
            // Update slow noise-floor EMA only on quiet channels (`alpha = 1/8`)
            let diff = rssi_dbm.saturating_sub(self.noise_floor_dbm);
            self.noise_floor_dbm = self
                .noise_floor_dbm
                .saturating_add(diff / 8)
                .clamp(-145, -70);
            self.coarse_skips = self.coarse_skips.saturating_add(1);
            let prev = self.current_hz;
            self.advance_to_next_unskipped();
            return self.tune_action(prev);
        }
        self.stage = FastScanStage::Confirm;
        FastScanAction::ProbeFull {
            freq_hz: self.current_hz,
            settle_us: self.mode.stage2_confirm_us(),
        }
    }

    /// Stage 2 callback: feed full `SignalMetrics` + `tone_matched` after `ProbeFull` settles.
    pub fn on_confirm_metrics(
        &mut self,
        metrics: &SignalMetrics,
        tone_matched: bool,
    ) -> FastScanAction {
        if self.stage != FastScanStage::Confirm {
            return FastScanAction::Stay;
        }
        let accepted = BirdieGuard::accept_scan_hit(
            self.current_hz,
            self.active_sysclk_hz,
            self.xtal_hz,
            metrics,
            tone_matched,
        );
        if accepted {
            self.hold_elapsed_ms = 0;
            if self.resume == ScanResumeMode::StopOnHit || self.mode == FastScanMode::CloseCall {
                self.stage = FastScanStage::Locked;
                return FastScanAction::HitLocked(self.current_hz);
            }
            self.stage = FastScanStage::Holding;
            return FastScanAction::Stay;
        }
        if metrics.carrier_open {
            self.birdie_rejects = self.birdie_rejects.saturating_add(1);
        }
        self.stage = FastScanStage::CoarseRssi;
        let prev = self.current_hz;
        self.advance_to_next_unskipped();
        self.tune_action(prev)
    }

    /// Advance hang timer while in `FastScanStage::Holding`.
    pub fn tick_hold(&mut self, dt_ms: u16, carrier_active: bool) -> FastScanAction {
        if self.stage != FastScanStage::Holding {
            return FastScanAction::Stay;
        }
        let should_count = match self.resume {
            ScanResumeMode::Carrier => !carrier_active,
            ScanResumeMode::Timed => true,
            ScanResumeMode::StopOnHit => false,
        };
        if should_count {
            self.hold_elapsed_ms = self.hold_elapsed_ms.saturating_add(dt_ms);
            if self.hold_elapsed_ms >= self.hang_ms {
                self.hold_elapsed_ms = 0;
                self.stage = FastScanStage::CoarseRssi;
                let prev = self.current_hz;
                self.advance_to_next_unskipped();
                return self.tune_action(prev);
            }
        } else {
            self.hold_elapsed_ms = 0;
        }
        FastScanAction::Stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_plan_steps_wraps_and_holds_on_carrier() {
        let mut plan = ScanPlan::new(
            144_000_000,
            144_025_000,
            12_500,
            40,
            200,
            ScanResumeMode::Carrier,
        );
        assert_eq!(plan.start(), 144_000_000);
        assert_eq!(plan.tick(20, false), ScanStepResult::Stay);
        assert_eq!(plan.tick(20, false), ScanStepResult::Tune(144_012_500));
        // Carrier detected -> enters Holding
        assert_eq!(plan.tick(10, true), ScanStepResult::Stay);
        assert_eq!(plan.state, ScanState::Holding);
        // Carrier remains active -> stays holding
        assert_eq!(plan.tick(500, true), ScanStepResult::Stay);
        // Carrier drops -> waits hang_ms before advancing
        assert_eq!(plan.tick(100, false), ScanStepResult::Stay);
        assert_eq!(plan.tick(100, false), ScanStepResult::Tune(144_025_000));
        // Next step wraps around to start_hz
        assert_eq!(plan.tick(40, false), ScanStepResult::Tune(144_000_000));
    }

    #[test]
    fn scan_plan_stop_on_hit_locks_frequency() {
        let mut plan = ScanPlan::new(
            430_000_000,
            440_000_000,
            25_000,
            30,
            100,
            ScanResumeMode::StopOnHit,
        );
        plan.start();
        assert_eq!(plan.tick(30, false), ScanStepResult::Tune(430_025_000));
        assert_eq!(plan.tick(5, true), ScanStepResult::HitStopped(430_025_000));
        assert_eq!(plan.state, ScanState::Locked);
        assert!(!plan.is_active());
    }

    #[test]
    fn adaptive_scan_dwell_skips_dead_channels_and_extends_marginal_voice() {
        let dead = SignalMetrics {
            rssi_dbm: -120,
            snr: 0,
            noise: 120,
            glitch: 140,
            carrier_open: false,
        };
        assert_eq!(
            AdaptiveScanDwell::evaluate(&dead, -120, 40, 10),
            ScanDwellAction::Normal
        );
        assert_eq!(
            AdaptiveScanDwell::evaluate(&dead, -120, 40, 20),
            ScanDwellAction::SkipEarly
        );

        let weak_voice = SignalMetrics {
            rssi_dbm: -112,
            snr: 18,
            noise: 42,
            glitch: 20,
            carrier_open: false,
        };
        assert_eq!(
            AdaptiveScanDwell::evaluate(&weak_voice, -120, 40, 20),
            ScanDwellAction::ExtendProbe(80)
        );
    }

    #[test]
    fn fast_scan_engine_coarse_skips_rejects_birdies_and_honors_skip_mem_and_lockout() {
        let mut eng = FastScanEngine::new(
            155_975_000,
            156_050_000,
            25_000,
            150,
            FastScanMode::Turbo,
            ScanResumeMode::Carrier,
        );
        // Mask known memory channel 155.975 MHz via SKIP MEM
        eng.skip_mem.insert(155_975_000);
        eng.skip_mem_enabled = true;

        // Start skips 155.975 MHz in 0 us and jumps straight to 156.000 MHz!
        assert_eq!(
            eng.start(),
            FastScanAction::TuneFast {
                freq_hz: 156_000_000,
                settle_us: 2_000,
            }
        );

        // 156.000 MHz is a 6x26 MHz BK4829 XTAL birdie: strong RSSI promotes to Stage 2...
        assert_eq!(
            eng.on_coarse_rssi(-90),
            FastScanAction::ProbeFull {
                freq_hz: 156_000_000,
                settle_us: 3_000,
            }
        );
        // ...but Stage 2 BirdieGuard rejects unmodulated spur and hops in-band (800 us)!
        let silent_birdie = SignalMetrics {
            rssi_dbm: -90,
            snr: 4,
            noise: 108,
            glitch: 80,
            carrier_open: true,
        };
        assert_eq!(
            eng.on_confirm_metrics(&silent_birdie, false),
            FastScanAction::TuneFast {
                freq_hz: 156_025_000,
                settle_us: 800,
            }
        );
        assert_eq!(eng.birdie_rejects, 1);

        // 156.025 MHz is dead quiet -> instant Stage-1 coarse skip (800 us) to 156.050 MHz!
        assert_eq!(
            eng.on_coarse_rssi(-121),
            FastScanAction::TuneFast {
                freq_hz: 156_050_000,
                settle_us: 800,
            }
        );
        assert_eq!(eng.coarse_skips, 1);

        // 156.050 MHz has real voice -> locks into Holding
        assert!(matches!(
            eng.on_coarse_rssi(-85),
            FastScanAction::ProbeFull {
                freq_hz: 156_050_000,
                ..
            }
        ));
        let voice = SignalMetrics {
            rssi_dbm: -85,
            snr: 26,
            noise: 20,
            glitch: 8,
            carrier_open: true,
        };
        assert_eq!(eng.on_confirm_metrics(&voice, false), FastScanAction::Stay);
        assert_eq!(eng.stage, FastScanStage::Holding);

        // User presses lockout -> 156.050 MHz is skipped on wrap-around
        let next = eng.lockout_current_and_advance();
        assert!(eng.lockouts.contains(156_050_000));
        assert!(matches!(
            next,
            FastScanAction::TuneFast {
                freq_hz: 156_000_000,
                ..
            }
        ));
    }

    #[test]
    fn fuzz_fast_scan_birdie_watch_and_governors() {
        extern crate std;
        use super::super::squelch::SquelchHysteresisGuard;
        use super::super::tx::{RadioEnv, TxPowerGovernor};
        use super::super::watch::FullWatch;

        let scale: usize = std::env::var("KERN_FUZZ_SCALE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1)
            .clamp(1, 200);
        let iters = 1_500 * scale;
        let mut rng: u64 = 0x5CA1_F022_DEAD_BEEF;
        let mut next_u64 = || {
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };

        let mut eng = FastScanEngine::new(
            144_000_000,
            148_000_000,
            12_500,
            100,
            FastScanMode::Turbo,
            ScanResumeMode::Carrier,
        );
        // Populate SKIP MEM filter and verify ZERO false negatives
        let mut known = [0u32; 32];
        for (i, slot) in known.iter_mut().enumerate() {
            let f = 144_000_000 + (i as u32) * 100_000;
            *slot = f;
            eng.skip_mem.insert(f);
        }
        for &f in &known {
            assert!(eng.skip_mem.may_contain(f));
        }
        eng.skip_mem_enabled = true;
        eng.start();

        let mut fw = FullWatch::new(50, 150, 200);
        fw.set_priority(0, 156_800_000);
        fw.set_priority(1, 146_520_000);
        fw.enabled = true;

        let mut sql_guard = SquelchHysteresisGuard::new();
        let mut tx_gov = TxPowerGovernor::new();

        for i in 0..iters {
            let r = next_u64();
            let rssi = -135 + (r % 85) as i16;
            let metrics = SignalMetrics {
                rssi_dbm: rssi,
                snr: ((r >> 8) & 0x3F) as u8,
                noise: ((r >> 16) & 0x7F) as u8,
                glitch: ((r >> 24) & 0xFF) as u8,
                carrier_open: (r & 1) != 0,
            };

            match eng.stage {
                FastScanStage::CoarseRssi => {
                    let _ = eng.on_coarse_rssi(rssi);
                }
                FastScanStage::Confirm => {
                    let _ = eng.on_confirm_metrics(&metrics, ((r >> 32) & 7) == 0);
                }
                FastScanStage::Holding => {
                    let _ = eng.tick_hold(20, (r & 3) == 0);
                    if i % 97 == 0 {
                        let _ = eng.lockout_current_and_advance();
                    }
                }
                FastScanStage::Idle | FastScanStage::Locked => {
                    let _ = eng.start();
                }
            }
            assert!(eng.current_hz >= eng.start_hz && eng.current_hz <= eng.end_hz);

            // BirdieGuard never panics across full u32 frequency/clock range
            let _ = BirdieGuard::classify(
                (r as u32).saturating_add(1_000_000),
                48_000_000,
                DEFAULT_RF_XTAL_HZ,
            );

            // FullWatch never panics under randomized carrier bursts
            let _ = fw.tick(10 + ((r >> 40) % 40) as u16, (r & 3) == 0);

            // SquelchHysteresisGuard stays bounded and deterministic
            let _ = sql_guard.update(20, metrics.carrier_open);

            // TxPowerGovernor strictly enforces valid power tier [0..=2] and thermal/voltage safety
            let env = RadioEnv {
                mcu_temp_deci_c: -100 + ((r >> 48) % 1100) as i16,
                vdda_mv: 2600 + ((r >> 36) % 900) as u16,
                battery_low: ((r >> 28) & 1) != 0,
                battery_critical: ((r >> 29) & 1) != 0,
                ..RadioEnv::NOMINAL
            };
            let (eff_pwr, _folded) = tx_gov.evaluate(&env, ((r >> 30) % 3) as u8);
            assert!(eff_pwr <= 2);
        }
    }
}
