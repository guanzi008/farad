//! Remote-control liveness: RigWire activity tracking, sleep inhibition and the
//! link-loss transmit failsafe for unattended nodes.

use crate::hardware::SystemHardware;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Hold-off window (ms) after the last valid RigWire frame during which Deep Sleep and APO
/// are inhibited so a remote operator over USB-C or 2-pin UART cannot lock themselves out.
const REMOTE_SLEEP_INHIBIT_MS: u32 = 30_000;
/// A remotely keyed transmitter is dropped once the link has been silent this long.
pub const REMOTE_TX_LINK_TIMEOUT_MS: u32 = 5_000;

static LAST_WIRE_ACTIVITY_MS: AtomicU32 = AtomicU32::new(0);
static WIRE_TX_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Record a valid inbound RigWire frame at `now`.
#[inline(always)]
pub fn note_wire_activity(now: u32) {
    LAST_WIRE_ACTIVITY_MS.store(now.max(1), Ordering::Relaxed);
}

/// Mark whether the transmitter is currently keyed by the wire link (not by PTT).
#[inline(always)]
pub fn set_wire_tx(active: bool) {
    WIRE_TX_ACTIVE.store(active, Ordering::Relaxed);
}

/// Reason Deep Sleep / STOP mode is currently inhibited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SleepBlock {
    None = 0,
    Headless = 1,
    Usb = 2,
    Remote = 3,
}

#[inline(always)]
pub(super) const fn sleep_block_reason(
    headless: bool,
    usb_connected: bool,
    wire_session_id: u32,
    last_wire_ms: u32,
    now: u32,
) -> SleepBlock {
    if headless {
        SleepBlock::Headless
    } else if usb_connected {
        SleepBlock::Usb
    } else if wire_session_id != 0
        && last_wire_ms != 0
        && now.wrapping_sub(last_wire_ms) < REMOTE_SLEEP_INHIBIT_MS
    {
        SleepBlock::Remote
    } else {
        SleepBlock::None
    }
}

#[cfg(test)]
#[inline(always)]
pub(super) fn should_inhibit_deep_sleep(
    headless: bool,
    usb_connected: bool,
    wire_session_id: u32,
    last_wire_ms: u32,
    now: u32,
) -> bool {
    !matches!(
        sleep_block_reason(headless, usb_connected, wire_session_id, last_wire_ms, now),
        SleepBlock::None
    )
}

/// `true` when a wire-keyed transmission has outlived its link.
#[inline(always)]
pub(super) fn tx_link_lost(wire_tx: bool, transmitting: bool, last_wire_ms: u32, now: u32) -> bool {
    wire_tx && transmitting && now.wrapping_sub(last_wire_ms) >= REMOTE_TX_LINK_TIMEOUT_MS
}

#[allow(unused_variables)]
pub(super) fn sleep_block_for(hw: &SystemHardware, now: u32) -> SleepBlock {
    #[cfg(feature = "usb")]
    let usb_connected = hw.usb.is_connected();
    #[cfg(not(feature = "usb"))]
    let usb_connected = false;

    #[cfg(any(feature = "uart", feature = "usb_cdc"))]
    let session_id = hw.wire.session.session_epoch;
    #[cfg(not(any(feature = "uart", feature = "usb_cdc")))]
    let session_id = 0u32;

    sleep_block_reason(
        super::is_headless(),
        usb_connected,
        session_id,
        LAST_WIRE_ACTIVITY_MS.load(Ordering::Relaxed),
        now,
    )
}

#[allow(unused_variables)]
pub(super) fn is_remote_control_active(hw: &SystemHardware, now: u32) -> bool {
    sleep_block_for(hw, now) != SleepBlock::None
}

/// Non-intrusive pre-flight query so `KeypadLockManager` can skip the 1 s Deep Sleep
/// progress bar when USB or a remote RigWire session already inhibits STOP mode.
pub fn sleep_block_now() -> SleepBlock {
    #[cfg(not(test))]
    {
        sleep_block_for(crate::kern_hw(), py32_hal::delay::millis())
    }
    #[cfg(test)]
    {
        if super::is_headless() {
            SleepBlock::Headless
        } else {
            SleepBlock::None
        }
    }
}

/// Hardened remote-control sleep guard: returns `true` if Deep Sleep must be aborted,
/// surfacing a concise 128 px-safe toast and warning cue for attended operators.
pub(super) fn guard_deep_sleep(hw: &mut SystemHardware) -> bool {
    let block = sleep_block_for(hw, py32_hal::delay::millis());
    if block == SleepBlock::None {
        return false;
    }
    hw.orchestrator.reset_hold_tracking();
    let msg = match block {
        SleepBlock::Usb => Some("Unplug USB to sleep"),
        SleepBlock::Remote => Some("Remote link active"),
        SleepBlock::Headless | SleepBlock::None => None,
    };
    if let Some(msg) = msg {
        crate::orchestrator::compositor::active_modal_mut().show_toast(msg, 1500);
        crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Warning);
    }
    true
}

/// Failsafe: unkey a wire-keyed transmitter whose controlling link went silent.
pub(super) fn enforce_tx_failsafe(hw: &mut SystemHardware, now: u32) {
    if !WIRE_TX_ACTIVE.load(Ordering::Relaxed) {
        return;
    }
    let lost = tx_link_lost(
        true,
        hw.radio.is_tx(),
        LAST_WIRE_ACTIVITY_MS.load(Ordering::Relaxed),
        now,
    );
    if lost {
        hw.radio.stop_tx_now();
    }
    if lost || !hw.radio.is_tx() {
        set_wire_tx(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_sleep_inhibit_window() {
        assert_eq!(
            sleep_block_reason(true, true, 1, 100, 1000),
            SleepBlock::Headless
        );
        assert_eq!(sleep_block_reason(false, true, 0, 0, 1000), SleepBlock::Usb);
        assert_eq!(
            sleep_block_reason(false, false, 0x4B45_524E, 10_000, 39_999),
            SleepBlock::Remote
        );
        assert_eq!(
            sleep_block_reason(false, false, 0x4B45_524E, 10_000, 40_000),
            SleepBlock::None
        );
        assert!(should_inhibit_deep_sleep(false, true, 0, 0, 1000));
        assert!(!should_inhibit_deep_sleep(false, false, 0, 0, 1000));
        assert!(should_inhibit_deep_sleep(
            false,
            false,
            0x4B45_524E,
            10_000,
            39_999
        ));
        assert!(!should_inhibit_deep_sleep(
            false,
            false,
            0x4B45_524E,
            10_000,
            40_000
        ));
        assert!(should_inhibit_deep_sleep(
            false,
            false,
            0x4B45_524E,
            u32::MAX - 5_000,
            10_000
        ));
        assert!(!should_inhibit_deep_sleep(
            false,
            false,
            0x4B45_524E,
            u32::MAX - 5_000,
            30_000
        ));
    }

    #[test]
    fn headless_node_never_sleeps_itself_off_the_link() {
        // No USB, no session, long idle: an attended radio may sleep, a headless node never.
        assert!(!should_inhibit_deep_sleep(false, false, 0, 0, 3_600_000));
        assert!(should_inhibit_deep_sleep(true, false, 0, 0, 3_600_000));
    }

    #[test]
    fn wire_keyed_tx_drops_after_link_silence() {
        assert!(!tx_link_lost(true, true, 10_000, 14_999));
        assert!(tx_link_lost(true, true, 10_000, 15_000));
        // PTT-keyed (not wire) transmissions are never touched by the failsafe.
        assert!(!tx_link_lost(false, true, 10_000, 60_000));
        assert!(!tx_link_lost(true, false, 10_000, 60_000));
        // Wraparound.
        assert!(tx_link_lost(true, true, u32::MAX - 1_000, 4_000));
    }

    #[test]
    fn monkey_test_remote_sleep_and_tx_failsafe() {
        let mut rng: u32 = 0x2E30_7E01;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for _ in 0..3000 {
            let r1 = next_u32();
            let r2 = next_u32();
            let headless = (r1 & 1) != 0;
            let plugged = (r1 & 2) != 0;
            let session_id = if (r1 & 4) != 0 { r2 } else { 0 };
            let last_rx = r1.wrapping_mul(17);
            let now = last_rx.wrapping_add(r2 % 60_000);

            let reason = sleep_block_reason(headless, plugged, session_id, last_rx, now);
            assert_eq!(
                should_inhibit_deep_sleep(headless, plugged, session_id, last_rx, now),
                reason != SleepBlock::None
            );
            if headless {
                assert_eq!(reason, SleepBlock::Headless);
            } else if plugged {
                assert_eq!(reason, SleepBlock::Usb);
            }

            let wire_tx = (r1 & 8) != 0;
            let is_tx = (r1 & 16) != 0;
            let lost = tx_link_lost(wire_tx, is_tx, last_rx, now);
            if !wire_tx || !is_tx {
                assert!(!lost);
            }
        }
    }
}
