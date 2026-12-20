//! Two-Stage Ultra-Fast Hardware-Agnostic Scanner Engine (`FastScanEngine`).

use super::super::birdie::{BirdieGuard, DEFAULT_RF_XTAL_HZ};
use super::super::squelch::SignalMetrics;
use super::{FreqSkipFilter, LockoutList, ScanResumeMode};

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
