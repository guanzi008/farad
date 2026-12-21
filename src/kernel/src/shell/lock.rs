//! Hardware-agnostic keypad hold-gesture & lock policy (`kernel::shell::lock`).

/// Hold gesture classification shared between the microkernel shell and board UI overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HoldKind {
    Sleep = 0,
    CloseApp = 1,
    Unlock = 2,
    Lock = 3,
}

/// Compact timing descriptor for a `HoldKind` gesture (4 bytes, 50 ms units).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct HoldTiming {
    required_50ms: u8,
    delay_add_50ms: u8,
    min_start_50ms: u8,
    max_start_50ms: u8,
}

impl HoldTiming {
    #[inline(always)]
    pub const fn required_ms(&self) -> u16 {
        (self.required_50ms as u16) * 50
    }
}

const _: () = assert!(core::mem::size_of::<HoldTiming>() == 4);

/// Canonical timing table indexed by `HoldKind as usize`.
pub const HOLD_TIMINGS: [HoldTiming; 4] = [
    // Sleep: req 1000, add 200, min 550, max 950
    HoldTiming {
        required_50ms: 20,
        delay_add_50ms: 4,
        min_start_50ms: 11,
        max_start_50ms: 19,
    },
    // CloseApp: req 1000, add 650, min 1000, max 1400
    HoldTiming {
        required_50ms: 20,
        delay_add_50ms: 13,
        min_start_50ms: 20,
        max_start_50ms: 28,
    },
    // Unlock: req 850, add 150, min 550, max 750
    HoldTiming {
        required_50ms: 17,
        delay_add_50ms: 3,
        min_start_50ms: 11,
        max_start_50ms: 15,
    },
    // Lock: req 650, add 150, min 550, max 750
    HoldTiming {
        required_50ms: 13,
        delay_add_50ms: 3,
        min_start_50ms: 11,
        max_start_50ms: 15,
    },
];

/// Resolve the hold gesture kind and start threshold for a pressed key.
/// Returns `None` when deep sleep is suppressed (headless mode on Home).
pub fn resolve_hold_gesture(
    is_hash_f: bool,
    is_locked: bool,
    can_sleep: bool,
    is_headless: bool,
    base_hold_delay_ms: u16,
) -> Option<(u16, HoldKind)> {
    let kind = if is_hash_f {
        if is_locked {
            HoldKind::Unlock
        } else {
            HoldKind::Lock
        }
    } else if can_sleep {
        if is_headless {
            return None;
        }
        HoldKind::Sleep
    } else {
        HoldKind::CloseApp
    };
    let t = &HOLD_TIMINGS[kind as usize];
    let threshold = base_hold_delay_ms
        .saturating_add((t.delay_add_50ms as u16) * 50)
        .clamp(
            (t.min_start_50ms as u16) * 50,
            (t.max_start_50ms as u16) * 50,
        );
    Some((threshold, kind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_hold_gesture_covers_all_modes() {
        assert_eq!(
            resolve_hold_gesture(true, false, true, false, 400),
            Some((550, HoldKind::Lock))
        );
        assert_eq!(
            resolve_hold_gesture(true, true, false, false, 700),
            Some((750, HoldKind::Unlock))
        );
        assert_eq!(
            resolve_hold_gesture(false, false, true, false, 500),
            Some((700, HoldKind::Sleep))
        );
        assert_eq!(resolve_hold_gesture(false, false, true, true, 500), None);
        assert_eq!(
            resolve_hold_gesture(false, false, false, false, 500),
            Some((1150, HoldKind::CloseApp))
        );
    }
}
