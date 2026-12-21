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

/// Timing descriptor for a `HoldKind` gesture (8 bytes, power-of-two).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct HoldTiming {
    pub required_ms: u16,
    pub delay_add_ms: u16,
    pub min_start_ms: u16,
    pub max_start_ms: u16,
}

const _: () = assert!(core::mem::size_of::<HoldTiming>() == 8);

/// Canonical timing table indexed by `HoldKind as usize`.
pub const HOLD_TIMINGS: [HoldTiming; 4] = [
    // Sleep
    HoldTiming {
        required_ms: 1000,
        delay_add_ms: 200,
        min_start_ms: 550,
        max_start_ms: 950,
    },
    // CloseApp
    HoldTiming {
        required_ms: 1000,
        delay_add_ms: 650,
        min_start_ms: 1000,
        max_start_ms: 1400,
    },
    // Unlock
    HoldTiming {
        required_ms: 850,
        delay_add_ms: 150,
        min_start_ms: 550,
        max_start_ms: 750,
    },
    // Lock
    HoldTiming {
        required_ms: 650,
        delay_add_ms: 150,
        min_start_ms: 550,
        max_start_ms: 750,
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
        .saturating_add(t.delay_add_ms)
        .clamp(t.min_start_ms, t.max_start_ms);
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
