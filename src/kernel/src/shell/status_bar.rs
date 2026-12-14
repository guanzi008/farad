//! Zero-Clutter Context-Aware Status Bar Engine (`kernel::shell::status_bar`).
//!
//! Enforces strict iconographic priority budgeting across `128 px`+ displays:
//! - `IconicHome` & `IconicRadio`: zero unsolicited text titles; crisp 5 px live glyphs only.
//! - `TitledApp`: concise single-token title in remaining left budget with `6 px` quiet gap.
//! - `MinimalOverlay`: critical safety indicators only (`TX`, `Torch`, `Lock`, `LowBatt`).
//! - `BareFullscreen`: status bar hidden so module owns full display canvas.

use crate::ui::Icon;
use abi::StatusBarContext;

/// Live kernel-fed hardware & RF indicator state (`16 B`, exact $2^4$).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct SystemIndicators {
    pub rf_flags: u8,
    pub hw_flags: u8,
    pub rssi_bars: u8,
    pub batt_pct: u8,
    pub aux_flags: u8,
    pub reserved: [u8; 3],
    pub title_hash: u32,
    pub extra_hash: u32,
}

const _: () = assert!(core::mem::size_of::<SystemIndicators>() == 16);

impl SystemIndicators {
    pub const RF_TUNED: u8 = 1 << 0;
    pub const RF_RX_OPEN: u8 = 1 << 1;
    pub const RF_TX_ACTIVE: u8 = 1 << 2;
    pub const RF_SCANNING: u8 = 1 << 3;
    pub const RF_DUAL_WATCH: u8 = 1 << 4;
    pub const RF_FM_BG: u8 = 1 << 5;
    pub const RF_TX_LOCKED: u8 = 1 << 6;

    pub const HW_TORCH_ON: u8 = 1 << 0;
    pub const HW_KEY_LOCKED: u8 = 1 << 1;
    pub const HW_F_ACTIVE: u8 = 1 << 2;
    pub const HW_USB_CONN: u8 = 1 << 3;
    pub const HW_SERIAL_ACT: u8 = 1 << 4;
    pub const HW_BLE_CONN: u8 = 1 << 5;
    pub const HW_GNSS_FIX: u8 = 1 << 6;
    pub const HW_AUTH_ELEVATED: u8 = 1 << 7;

    /// Deterministic 64-bit digest to skip SPI1 Page-0 DMA blit when unchanged.
    #[inline]
    pub const fn dirty_digest(&self, ctx: StatusBarContext) -> u64 {
        let lo = (ctx as u32)
            | ((self.rf_flags as u32) << 8)
            | ((self.hw_flags as u32) << 16)
            | ((self.rssi_bars as u32) << 24);
        let hi = (self.batt_pct as u32)
            | ((self.aux_flags as u32) << 8)
            | (self.title_hash.rotate_left(7) ^ self.extra_hash);
        ((hi as u64) << 32) | (lo as u64)
    }
}

/// Fast-attack, `150 ms` smooth-decay hysteresis filter for the 4-bar RSSI micro-meter.
#[derive(Debug, Clone, Copy, Default)]
pub struct RssiBarFilter {
    current_bars: u8,
    hold_until_ms: u32,
}

impl RssiBarFilter {
    pub const DECAY_HOLD_MS: u32 = 150;

    pub const fn new() -> Self {
        Self {
            current_bars: 0,
            hold_until_ms: 0,
        }
    }

    /// Map calibrated RSSI in dBm (`-127..=0`) to `0..=4` visual bars.
    #[inline]
    pub const fn dbm_to_bars(rssi_dbm: i16, squelch_open: bool) -> u8 {
        if !squelch_open {
            return 0;
        }
        if rssi_dbm >= -75 {
            4
        } else if rssi_dbm >= -90 {
            3
        } else if rssi_dbm >= -105 {
            2
        } else {
            1
        }
    }

    /// Update filtered bar count: instant attack on rising signal, `150 ms` decay on drop.
    pub fn update(&mut self, rssi_dbm: i16, squelch_open: bool, now_ms: u32) -> u8 {
        let target = Self::dbm_to_bars(rssi_dbm, squelch_open);
        if target >= self.current_bars {
            self.current_bars = target;
            self.hold_until_ms = now_ms.wrapping_add(Self::DECAY_HOLD_MS);
        } else if now_ms.wrapping_sub(self.hold_until_ms) < 0x8000_0000 {
            self.current_bars = self.current_bars.saturating_sub(1).max(target);
            self.hold_until_ms = now_ms.wrapping_add(Self::DECAY_HOLD_MS);
        }
        self.current_bars
    }
}

/// Resolved context-aware status bar slots (zero heap, compact 12-byte plan).
#[derive(Debug, Clone, Copy)]
pub struct ResolvedStatusPlan {
    pub visible: bool,
    pub show_title: bool,
    pub show_divider: bool,
    pub signal_level: Option<u8>,
    pub left_icons: [Icon; 6],
    pub left_count: u8,
}

impl ResolvedStatusPlan {
    pub fn resolve(ctx: StatusBarContext, ind: &SystemIndicators) -> Self {
        let mut plan = Self {
            visible: ctx != StatusBarContext::BareFullscreen,
            show_title: ctx == StatusBarContext::TitledApp,
            show_divider: matches!(
                ctx,
                StatusBarContext::IconicHome
                    | StatusBarContext::IconicRadio
                    | StatusBarContext::TitledApp
            ),
            signal_level: None,
            left_icons: [Icon::Antenna; 6],
            left_count: 0,
        };
        if !plan.visible {
            return plan;
        }

        let push = |p: &mut Self, icon: Icon| {
            let n = p.left_count as usize;
            if n < p.left_icons.len() {
                p.left_icons[n] = icon;
                p.left_count = (n + 1) as u8;
            }
        };

        // P0: Active TX (↑) / RX (↓) arrows; both close together when full-duplex/dual.
        // No idle Antenna glyph is shown by default when merely tuned.
        let tx = (ind.rf_flags & SystemIndicators::RF_TX_ACTIVE) != 0;
        let rx = (ind.rf_flags & SystemIndicators::RF_RX_OPEN) != 0;
        if tx {
            push(&mut plan, Icon::Tx);
            if rx {
                push(&mut plan, Icon::Rx);
            }
        } else if ctx != StatusBarContext::IconicRadio && ctx != StatusBarContext::MinimalOverlay {
            // Outside VFO/Radio canvas: show live iconic RF state (never text!)
            if rx {
                plan.signal_level = Some(ind.rssi_bars.clamp(1, 4));
                push(&mut plan, Icon::Rx);
            }
            if (ind.rf_flags & SystemIndicators::RF_SCANNING) != 0 {
                push(&mut plan, Icon::Scan);
            } else if (ind.rf_flags & SystemIndicators::RF_DUAL_WATCH) != 0 {
                push(&mut plan, Icon::DualWatch);
            }
            if (ind.rf_flags & SystemIndicators::RF_FM_BG) != 0 {
                push(&mut plan, Icon::Broadcast);
            }
        }

        // P1: Hardware Torch is surfaced across EVERY visible context while LED is on
        if (ind.hw_flags & SystemIndicators::HW_TORCH_ON) != 0 {
            push(&mut plan, Icon::Flashlight);
        }
        if (ind.hw_flags & SystemIndicators::HW_AUTH_ELEVATED) != 0
            || (ind.rf_flags & SystemIndicators::RF_TX_LOCKED) != 0
        {
            push(&mut plan, Icon::Shield);
        }
        if (ind.hw_flags & SystemIndicators::HW_BLE_CONN) != 0 {
            push(&mut plan, Icon::Bluetooth);
        }
        if (ind.hw_flags & SystemIndicators::HW_GNSS_FIX) != 0 {
            push(&mut plan, Icon::Gps);
        }

        plan
    }

    #[inline(always)]
    pub fn icons(&self) -> &[Icon] {
        &self.left_icons[..self.left_count as usize]
    }
}

/// Stateful 64-bit digest gate for skipping unchanged status-bar renders and page-0 SPI blits
/// (Overhaul Plan §5.2).
#[derive(Debug, Clone, Copy, Default)]
pub struct StatusBarDirtyTracker {
    last_digest: u32,
    valid: bool,
}

impl StatusBarDirtyTracker {
    pub const fn new() -> Self {
        Self {
            last_digest: 0,
            valid: false,
        }
    }

    /// Force the next frame to redraw page 0 (e.g. after full-screen modal dismissal).
    #[inline(always)]
    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    /// Returns `true` if raw 32-bit `digest` changed since the last committed render, updating the cached digest.
    #[inline]
    pub fn check_digest(&mut self, digest: u32) -> bool {
        if self.valid && self.last_digest == digest {
            return false;
        }
        self.last_digest = digest;
        self.valid = true;
        true
    }

    /// Returns `true` if `(ind, ctx)` changed since the last committed render, updating the cached digest.
    #[inline]
    pub fn check_and_commit(&mut self, ind: &SystemIndicators, ctx: StatusBarContext) -> bool {
        let d = ind.dirty_digest(ctx);
        self.check_digest((d as u32) ^ ((d >> 32) as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iconic_home_and_radio_never_show_text_titles_and_surface_torch() {
        let ind = SystemIndicators {
            rf_flags: SystemIndicators::RF_TUNED | SystemIndicators::RF_RX_OPEN,
            hw_flags: SystemIndicators::HW_TORCH_ON,
            rssi_bars: 3,
            ..Default::default()
        };

        let home = ResolvedStatusPlan::resolve(StatusBarContext::IconicHome, &ind);
        assert!(home.visible);
        assert!(!home.show_title);
        assert_eq!(home.signal_level, Some(3));
        assert!(home.icons().contains(&Icon::Rx));
        assert!(!home.icons().contains(&Icon::Antenna));
        assert!(home.icons().contains(&Icon::Flashlight));

        // Idle tuned (no RX/TX active) must not show a default Antenna icon
        let idle_ind = SystemIndicators {
            rf_flags: SystemIndicators::RF_TUNED,
            ..Default::default()
        };
        let idle = ResolvedStatusPlan::resolve(StatusBarContext::IconicHome, &idle_ind);
        assert!(!idle.icons().contains(&Icon::Antenna));
        assert!(!idle.icons().contains(&Icon::Rx));
        assert!(!idle.icons().contains(&Icon::Tx));

        // Simultaneous TX + RX shows both up and down arrows adjacent
        let duplex_ind = SystemIndicators {
            rf_flags: SystemIndicators::RF_TX_ACTIVE | SystemIndicators::RF_RX_OPEN,
            ..Default::default()
        };
        let duplex = ResolvedStatusPlan::resolve(StatusBarContext::IconicHome, &duplex_ind);
        assert_eq!(duplex.icons(), &[Icon::Tx, Icon::Rx]);

        // Radio canvas suppresses duplicate RSSI/Rx but preserves Torch!
        let radio = ResolvedStatusPlan::resolve(StatusBarContext::IconicRadio, &ind);
        assert!(!radio.show_title);
        assert_eq!(radio.signal_level, None);
        assert!(!radio.icons().contains(&Icon::Rx));
        assert!(radio.icons().contains(&Icon::Flashlight));

        // TitledApp shows title AND live background RF/RSSI + Torch
        let settings = ResolvedStatusPlan::resolve(StatusBarContext::TitledApp, &ind);
        assert!(settings.show_title);
        assert_eq!(settings.signal_level, Some(3));
        assert!(settings.icons().contains(&Icon::Flashlight));
        assert!(!settings.icons().contains(&Icon::Shield));

        // Shortcut-engaged TX Lock surfaces Shield without duplicating when auth is also elevated.
        let tx_lock_ind = SystemIndicators {
            rf_flags: SystemIndicators::RF_TX_LOCKED,
            ..Default::default()
        };
        let locked = ResolvedStatusPlan::resolve(StatusBarContext::IconicRadio, &tx_lock_ind);
        assert_eq!(locked.icons(), &[Icon::Shield]);
    }

    #[test]
    fn rssi_filter_has_instant_attack_and_150ms_decay() {
        let mut f = RssiBarFilter::new();
        assert_eq!(f.update(-70, true, 100), 4);
        // Immediate drop holds at 4 until 150ms elapses
        assert_eq!(f.update(-115, true, 200), 4);
        assert_eq!(f.update(-115, true, 260), 3);
    }

    #[test]
    fn status_bar_dirty_tracker_skips_unchanged_frames() {
        let mut tracker = StatusBarDirtyTracker::new();
        let mut ind = SystemIndicators {
            batt_pct: 80,
            rssi_bars: 2,
            ..Default::default()
        };
        assert!(tracker.check_and_commit(&ind, StatusBarContext::IconicHome));
        // Unchanged -> skip redraw!
        assert!(!tracker.check_and_commit(&ind, StatusBarContext::IconicHome));
        // Context or indicator change -> redraw
        assert!(tracker.check_and_commit(&ind, StatusBarContext::TitledApp));
        assert!(!tracker.check_and_commit(&ind, StatusBarContext::TitledApp));
        ind.batt_pct = 79;
        assert!(tracker.check_and_commit(&ind, StatusBarContext::TitledApp));
        // Explicit invalidation forces redraw even if state unchanged
        tracker.invalidate();
        assert!(tracker.check_and_commit(&ind, StatusBarContext::TitledApp));
    }
}
