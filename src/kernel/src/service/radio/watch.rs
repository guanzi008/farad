//! Multi-VFO Watch Scheduler & Dwell Timing (`Off`, `Dual`, `Triple`, `Priority`, `Adaptive`).

use super::channel::VfoSlot;

/// Multi-VFO watch mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMode {
    Off,
    Equal { dwell_ms: u16 },
    Priority { priority: VfoSlot, check_ms: u16 },
    Adaptive,
    Triple { dwell_ms: u16 },
}

impl WatchMode {
    #[inline(always)]
    pub const fn code(self) -> u8 {
        match self {
            Self::Off => 0,
            Self::Equal { .. } => 1,
            Self::Priority { .. } => 2,
            Self::Adaptive => 3,
            Self::Triple { .. } => 4,
        }
    }

    pub const fn from_code(code: u8, priority: VfoSlot) -> Option<Self> {
        match code {
            0 => Some(Self::Off),
            1 => Some(Self::Equal { dwell_ms: 250 }),
            2 => Some(Self::Priority {
                priority,
                check_ms: 250,
            }),
            3 => Some(Self::Adaptive),
            4 => Some(Self::Triple { dwell_ms: 250 }),
            _ => None,
        }
    }
}

/// Cross-band transmit routing policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CrossBandMode {
    Off = 0,
    FixedTxOnA = 1,
    FixedTxOnB = 2,
    MasterFollowsRx = 3,
}

impl CrossBandMode {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Off),
            1 => Some(Self::FixedTxOnA),
            2 => Some(Self::FixedTxOnB),
            3 => Some(Self::MasterFollowsRx),
            _ => None,
        }
    }
}

/// Transmit VFO selection policy during Dual/Triple Watch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DwTxPolicy {
    ActiveVfo = 0,
    FollowCarrier = 1,
}

/// Compact multi-VFO dwell and post-carrier hold timer (`6 B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
    pub dwell_ms: u16,
    pub hold_ms: u16,
    pub resume_delay_ms: u16,
}

impl Watch {
    pub const DEFAULT_RESUME_MS: u16 = 1500;

    pub const fn new() -> Self {
        Self {
            dwell_ms: 0,
            hold_ms: 0,
            resume_delay_ms: Self::DEFAULT_RESUME_MS,
        }
    }

    #[inline(always)]
    pub fn reset(&mut self) {
        self.dwell_ms = 0;
    }

    #[inline(always)]
    pub fn hold_rx(&mut self) {
        self.hold_ms = self.resume_delay_ms;
    }

    #[inline(always)]
    pub fn on_tx_done(&mut self) {
        self.hold_ms = self.resume_delay_ms;
        self.dwell_ms = 0;
    }

    #[inline(always)]
    pub const fn is_held(&self) -> bool {
        self.hold_ms > 0
    }

    /// Advance by 10 ms; returns `Some(next_slot)` when a watch hop is due.
    pub fn step_10ms(
        &mut self,
        mode: WatchMode,
        listening: VfoSlot,
        rssi_dbm: i16,
        activity: u16,
    ) -> Option<VfoSlot> {
        if self.hold_ms > 0 {
            self.hold_ms = self.hold_ms.saturating_sub(10);
            return None;
        }
        let (target_ms, next) = match mode {
            WatchMode::Off => return None,
            WatchMode::Equal { dwell_ms } => (dwell_ms, listening.other()),
            WatchMode::Triple { dwell_ms } => {
                let next = match listening {
                    VfoSlot::VfoA => VfoSlot::VfoB,
                    VfoSlot::VfoB => VfoSlot::VfoC,
                    _ => VfoSlot::VfoA,
                };
                (dwell_ms, next)
            }
            WatchMode::Priority { priority, check_ms } => {
                if listening != priority {
                    (check_ms, priority)
                } else {
                    (100, priority.other())
                }
            }
            WatchMode::Adaptive => {
                let ms = if rssi_dbm > -105 || activity > 5 {
                    500
                } else {
                    250
                };
                (ms, listening.other())
            }
        };
        if self.dwell_ms >= target_ms {
            self.dwell_ms = 0;
            Some(next)
        } else {
            self.dwell_ms = self.dwell_ms.saturating_add(10);
            None
        }
    }
}

/// Target selected by [`FullWatch::tick`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullWatchTarget {
    /// Monitor a primary VFO slot (`VfoA` or `VfoB`).
    Vfo(VfoSlot),
    /// Monitor a priority channel frequency (`slot` in `0..4`, `freq_hz` in Hz).
    Priority { slot: u8, freq_hz: u32 },
}

/// Unified Dual-VFO + 4-Priority-Channel Watch Scheduler (`32 B`, zero-heap).
///
/// Structurally supersedes Falcon's `Full Watch`: interleaves `VfoA`, `VfoB`, and up to 4
/// priority channels (`0 = highest priority`), and still preemptively checks Priority 0
/// during an active non-priority carrier hold so emergency/dispatch traffic is never missed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FullWatch {
    pub priority_hz: [u32; 4],
    pub vfo_dwell_ms: u16,
    pub priority_period_ms: u16,
    pub hang_ms: u16,
    pub dwell_ms: u16,
    pub prio_elapsed_ms: u16,
    pub hold_ms: u16,
    pub active_idx: u8, // 0 = VfoA, 1 = VfoB, 2..=5 = Priority 0..3
    pub next_prio: u8,
    pub prio_count: u8,
    pub enabled: bool,
}

impl FullWatch {
    pub const fn new(vfo_dwell_ms: u16, priority_period_ms: u16, hang_ms: u16) -> Self {
        Self {
            priority_hz: [0; 4],
            vfo_dwell_ms: if vfo_dwell_ms < 20 { 20 } else { vfo_dwell_ms },
            priority_period_ms: if priority_period_ms < 50 {
                50
            } else {
                priority_period_ms
            },
            hang_ms,
            dwell_ms: 0,
            prio_elapsed_ms: 0,
            hold_ms: 0,
            active_idx: 0,
            next_prio: 0,
            prio_count: 0,
            enabled: false,
        }
    }

    pub fn set_priority(&mut self, slot: usize, freq_hz: u32) {
        if slot < 4 {
            self.priority_hz[slot] = freq_hz;
            let mut count = 0u8;
            for &f in &self.priority_hz {
                if f > 0 {
                    count += 1;
                }
            }
            self.prio_count = count;
        }
    }

    #[inline(always)]
    pub const fn current_target(&self) -> FullWatchTarget {
        match self.active_idx {
            0 => FullWatchTarget::Vfo(VfoSlot::VfoA),
            1 => FullWatchTarget::Vfo(VfoSlot::VfoB),
            p => {
                let s = (p - 2) & 3;
                FullWatchTarget::Priority {
                    slot: s,
                    freq_hz: self.priority_hz[s as usize],
                }
            }
        }
    }

    /// Advance by `dt_ms` given whether the currently monitored target has an active carrier.
    /// Returns `Some(target)` whenever the receiver should hop.
    pub fn tick(&mut self, dt_ms: u16, carrier_active: bool) -> Option<FullWatchTarget> {
        if !self.enabled {
            return None;
        }
        self.prio_elapsed_ms = self.prio_elapsed_ms.saturating_add(dt_ms);

        // Preemptive Priority-0 check even while holding a non-priority carrier
        if carrier_active {
            self.hold_ms = self.hang_ms;
            self.dwell_ms = 0;
            if self.active_idx != 2
                && self.priority_hz[0] > 0
                && self.prio_elapsed_ms >= self.priority_period_ms
            {
                self.prio_elapsed_ms = 0;
                self.active_idx = 2;
                return Some(self.current_target());
            }
            return None;
        }

        if self.hold_ms > 0 {
            self.hold_ms = self.hold_ms.saturating_sub(dt_ms);
            if self.hold_ms > 0 {
                return None;
            }
        }

        self.dwell_ms = self.dwell_ms.saturating_add(dt_ms);
        let dwell_limit = if self.active_idx >= 2 {
            // Fast probe dwell on priority slots so VFO audio stays crisp
            (self.vfo_dwell_ms / 2).max(20)
        } else {
            self.vfo_dwell_ms
        };
        if self.dwell_ms < dwell_limit {
            return None;
        }
        self.dwell_ms = 0;

        // Interleave next populated priority slot when priority period elapses
        if self.prio_count > 0 && self.prio_elapsed_ms >= self.priority_period_ms {
            self.prio_elapsed_ms = 0;
            for _ in 0..4 {
                let s = self.next_prio & 3;
                self.next_prio = (s + 1) & 3;
                if self.priority_hz[s as usize] > 0 {
                    self.active_idx = 2 + s;
                    return Some(self.current_target());
                }
            }
        }

        // Otherwise alternate VfoA <-> VfoB
        self.active_idx = if self.active_idx == 0 { 1 } else { 0 };
        Some(self.current_target())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_watch_interleaves_vfos_and_preempts_for_priority_zero() {
        let mut fw = FullWatch::new(60, 120, 200);
        fw.set_priority(0, 156_800_000); // Marine Ch 16 priority
        fw.set_priority(1, 146_520_000); // 2m calling priority
        fw.enabled = true;

        assert_eq!(fw.current_target(), FullWatchTarget::Vfo(VfoSlot::VfoA));
        assert_eq!(
            fw.tick(60, false),
            Some(FullWatchTarget::Vfo(VfoSlot::VfoB))
        );
        // At 120 ms elapsed, priority period fires -> checks Priority 0
        assert_eq!(
            fw.tick(60, false),
            Some(FullWatchTarget::Priority {
                slot: 0,
                freq_hz: 156_800_000
            })
        );
        // Priority slot has shorter probe dwell (30 ms) -> returns to VfoA
        assert_eq!(
            fw.tick(30, false),
            Some(FullWatchTarget::Vfo(VfoSlot::VfoA))
        );

        // Even while holding an active carrier on VfoA, Priority 0 preempts after 120 ms!
        assert_eq!(fw.tick(60, true), None);
        assert_eq!(
            fw.tick(60, true),
            Some(FullWatchTarget::Priority {
                slot: 0,
                freq_hz: 156_800_000
            })
        );
    }
}
