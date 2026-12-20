//! Decoupled Frequency & Memory Channel Scan State Machine (`ScanPlan`).
//!
//! Zero-heap, deterministic scanner engine usable by the microkernel coordinator,
//! background sweep services, and external `.pkg` scanner applications.

mod fast;
#[cfg(test)]
mod tests;

pub use fast::{FastScanAction, FastScanEngine, FastScanMode, FastScanStage};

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
