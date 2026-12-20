//! Industrial-Standard 19-Bit Parallel Multi-Key Matrix Scanner & Debounce Engine.

pub mod keys;
pub mod matrix;

pub use keys::*;
pub use matrix::*;

use heapless::Deque;
use kern_platform_traits::input::KeyMatrix;
use kernel::event::{KeyCode, KeyState};

#[repr(C)]
pub struct KeypadScanner<M: KeyMatrix> {
    // Keep hot scalars in the first 32 bytes for Cortex-M0+ Thumb-1 imm5 offsets.
    /// Key index currently tracked for Hold and Repeat (0..19)
    held_idx: Option<u8>,
    /// Flag indicating whether the active key has crossed the initial hold threshold
    key_being_held: bool,
    /// Accumulated duration of currently held key in milliseconds
    held_ms: u16,
    /// Exact duration in milliseconds of the last released key (for Morse/CW)
    last_held_duration_ms: u16,
    /// Timing configuration
    pub hold_delay_ms: u16,
    /// Currently debounced active key bitmask
    debounced: u32,
    /// Monotonic timestamp of last scan call
    last_scan_ms: u32,
    /// Multi-sample raw contact bitmask history (for robust flutter-free debounce confirmation)
    raw_history: [u32; 3],
    /// FIFO event queue for dispatched key transitions
    event_queue: Deque<(KeyCode, KeyState), 8>,
    /// Board keypad matrix bus (ZST on hardware targets).
    matrix: M,
}

impl<M: KeyMatrix> KeypadScanner<M> {
    /// Create a new scanner with DeltaFW standard timing defaults
    pub const fn new(matrix: M) -> Self {
        Self {
            raw_history: [0; 3],
            debounced: 0,
            held_idx: None,
            held_ms: 0,
            key_being_held: false,
            last_held_duration_ms: 0,
            last_scan_ms: 0,
            hold_delay_ms: 400, // DeltaFW standard: 400ms hold delay
            event_queue: Deque::new(),
            matrix,
        }
    }

    /// Initialize in-place on already-zeroed memory.
    pub unsafe fn init_zeroed(ptr: *mut Self, matrix: M) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).matrix), matrix);
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).held_idx), None);
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).event_queue), Deque::new());
            (*ptr).hold_delay_ms = 400;
        }
    }

    pub fn clear(&mut self) {
        self.raw_history = [0; 3];
        self.debounced = 0;
        self.held_idx = None;
        self.held_ms = 0;
        self.key_being_held = false;
        self.last_held_duration_ms = 0;
        self.event_queue.clear();
    }

    #[inline(always)]
    pub fn poll_raw_mask(&self) -> u32 {
        self.matrix.poll_raw_mask()
    }

    #[inline(always)]
    pub fn poll_matrix(&self) -> Option<KeyCode> {
        matrix::poll_matrix(&self.matrix)
    }

    #[inline(always)]
    pub fn reset_gpio_pins(&self) {
        self.matrix.reset_pins();
    }

    /// Retrieve the hold duration in milliseconds of the last released key (for CW/Morse)
    #[inline(always)]
    pub fn last_press_duration_ms(&self) -> u16 {
        self.last_held_duration_ms
    }

    /// Retrieve the ongoing hold duration of the currently active key (for real-time CW keying)
    #[inline(always)]
    pub fn current_press_duration_ms(&self) -> u16 {
        self.held_ms
    }

    /// Query whether a specific key is currently debounced down
    #[inline(always)]
    pub fn is_key_down(&self, key: KeyCode) -> bool {
        (self.debounced & key_to_bit(key)) != 0
    }

    /// Query whether any key is currently pressed
    #[inline(always)]
    pub fn is_any_key_down(&self) -> bool {
        self.debounced != 0
    }

    /// Direct access to the active debounced bitmask
    #[inline(always)]
    pub fn active_mask(&self) -> u32 {
        self.debounced
    }

    /// Configure user hold delay from MasterConfig
    pub fn configure(&mut self, hold_delay_ms: u16) {
        self.hold_delay_ms = hold_delay_ms;
    }

    /// Advance scanner state machine with elapsed time delta `dt_ms`.
    pub fn scan_with_dt(&mut self, dt_ms: u16) {
        self.scan_mask_with_dt(self.matrix.poll_raw_mask(), dt_ms);
    }

    /// Advance scanner state machine using an explicit raw key mask sample and `dt_ms`.
    pub fn scan_mask_with_dt(&mut self, curr_raw: u32, dt_ms: u16) {
        let dt = dt_ms.max(1);

        let newly_pressed = (curr_raw & self.raw_history[0]) & !self.debounced;
        let newly_released =
            (!curr_raw & !self.raw_history[0] & !self.raw_history[1] & !self.raw_history[2])
                & self.debounced;

        self.raw_history[2] = self.raw_history[1];
        self.raw_history[1] = self.raw_history[0];
        self.raw_history[0] = curr_raw;

        // Process newly pressed and released keys in a single pass over ALL_KEYS.
        let changed = newly_pressed | newly_released;
        if changed != 0 {
            for (i, &key) in ALL_KEYS.iter().enumerate() {
                let bit = 1u32 << i;
                if (changed & bit) == 0 {
                    continue;
                }
                let pressed = (newly_pressed & bit) != 0;
                let state = if pressed {
                    KeyState::Pressed
                } else {
                    KeyState::Released
                };
                if self.event_queue.push_back((key, state)).is_ok() {
                    if pressed {
                        self.debounced |= bit;
                        if self.held_idx.is_none() {
                            self.held_idx = Some(i as u8);
                            self.held_ms = 0;
                            self.key_being_held = false;
                        }
                    } else {
                        self.debounced &= !bit;
                        if self.held_idx == Some(i as u8) {
                            self.last_held_duration_ms = self.held_ms;
                            self.held_idx = None;
                            self.held_ms = 0;
                            self.key_being_held = false;
                        }
                    }
                }
            }
        }

        // 3. Handle Hold timing for active held_idx
        if let Some(idx) = self.held_idx {
            if (self.debounced & (1 << (idx as usize))) != 0 {
                self.held_ms = self.held_ms.saturating_add(dt);

                if !self.key_being_held
                    && self.held_ms >= self.hold_delay_ms
                    && self
                        .event_queue
                        .push_back((ALL_KEYS[idx as usize], KeyState::Held))
                        .is_ok()
                {
                    self.key_being_held = true;
                }
            } else {
                self.held_idx = None;
                self.held_ms = 0;
                self.key_being_held = false;
            }
        }
    }

    /// Retrieve the next pending event from the FIFO queue
    #[inline]
    pub fn pop_event(&mut self) -> Option<(KeyCode, KeyState)> {
        self.event_queue.pop_front()
    }

    /// Returns `true` when no keys are down, debounce history is clear, and no events are queued.
    ///
    /// When quiescent, the main loop can suspend 200 Hz keypad matrix polling and arm GPIO
    /// `EXTI` falling-edge wake interrupts until a key is pressed (Overhaul Plan §3 C8).
    #[inline(always)]
    pub fn is_quiescent(&self) -> bool {
        self.debounced == 0
            && self.held_idx.is_none()
            && self.raw_history == [0; 3]
            && self.event_queue.is_empty()
    }

    /// Returns `true` if the scanner is quiescent and has been idle for at least `idle_threshold_ms`.
    #[inline(always)]
    pub fn exti_sleep_ready(&self, now_ms: u32, idle_threshold_ms: u32) -> bool {
        self.is_quiescent() && now_ms.wrapping_sub(self.last_scan_ms) >= idle_threshold_ms
    }

    /// Notify the scanner that a GPIO `EXTI` key-press interrupt woke the MCU, resetting scan timing.
    #[inline(always)]
    pub fn notify_exti_wake(&mut self, now_ms: u32) {
        self.last_scan_ms = now_ms;
    }

    /// Primary scan routine called from main loop with monotonic time tracking
    pub fn scan(&mut self) -> Option<(KeyCode, KeyState)> {
        let now = self.matrix.now_ms();
        let dt = if self.last_scan_ms == 0 {
            5
        } else {
            now.wrapping_sub(self.last_scan_ms).min(100) as u16
        };
        self.last_scan_ms = now;
        self.scan_with_dt(dt.max(1));
        self.pop_event()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockMatrix;
    impl KeyMatrix for MockMatrix {
        fn poll_raw_mask(&self) -> u32 {
            0
        }
        fn reset_pins(&self) {}
        fn now_ms(&self) -> u32 {
            0
        }
    }

    #[test]
    fn full_queue_defers_debounced_transition_without_loss() {
        let mut scanner = KeypadScanner::new(MockMatrix);
        // Saturate the queue first
        for i in 0..scanner.event_queue.capacity() {
            assert!(
                scanner
                    .event_queue
                    .push_back((ALL_KEYS[i], KeyState::Pressed))
                    .is_ok()
            );
        }

        // Key 17 pressed over 2 samples while queue is full: must NOT commit debounced bit 17
        scanner.scan_mask_with_dt(1 << 17, 10);
        scanner.scan_mask_with_dt(1 << 17, 10);
        assert_eq!(scanner.active_mask() & (1 << 17), 0);

        // Drain 1 slot and re-scan key 17: deferred Pressed event is now emitted cleanly
        assert!(scanner.pop_event().is_some());
        scanner.scan_mask_with_dt(1 << 17, 10);
        assert_ne!(scanner.active_mask() & (1 << 17), 0);

        let mut drained = false;
        while let Some((k, st)) = scanner.pop_event() {
            if k == ALL_KEYS[17] && st == KeyState::Pressed {
                drained = true;
            }
        }
        assert!(drained);
    }

    #[test]
    fn keypad_quiescent_and_exti_sleep_readiness() {
        let mut scanner = KeypadScanner::new(MockMatrix);
        assert!(scanner.is_quiescent());
        assert!(scanner.exti_sleep_ready(150, 100));

        // Pressing a key immediately cancels EXTI sleep readiness
        scanner.scan_mask_with_dt(1 << 2, 5);
        assert!(!scanner.is_quiescent());
        assert!(!scanner.exti_sleep_ready(200, 100));

        // Releasing and draining queue returns to quiescent after 4 clear samples
        scanner.scan_mask_with_dt(1 << 2, 5);
        assert!(scanner.pop_event().is_some());
        for _ in 0..4 {
            scanner.scan_mask_with_dt(0, 5);
        }
        assert!(scanner.pop_event().is_some());
        assert!(scanner.is_quiescent());

        // EXTI wake resets idle clock
        scanner.notify_exti_wake(500);
        assert!(!scanner.exti_sleep_ready(550, 100));
        assert!(scanner.exti_sleep_ready(600, 100));
    }

    #[test]
    fn extra_keys_roundtrip_and_debounce() {
        let cases = [
            (20u8, KeyCode::Side3, 19u32),
            (21u8, KeyCode::Ab, 20u32),
            (22u8, KeyCode::Vm, 21u32),
            (23u8, KeyCode::Band, 22u32),
        ];
        assert_eq!(KeyCode::from_u8(24), None);

        let mut scanner = KeypadScanner::new(MockMatrix);
        for (raw_id, code, bit) in cases {
            assert_eq!(KeyCode::from_u8(raw_id), Some(code));
            assert_eq!(key_to_bit(code), 1 << bit);
            assert_eq!(first_key_from_mask(1 << bit), Some(code));

            scanner.scan_mask_with_dt(1 << bit, 5);
            scanner.scan_mask_with_dt(1 << bit, 5);
            assert_eq!(scanner.pop_event(), Some((code, KeyState::Pressed)));
            assert!(scanner.is_key_down(code));

            for _ in 0..4 {
                scanner.scan_mask_with_dt(0, 5);
            }
            assert_eq!(scanner.pop_event(), Some((code, KeyState::Released)));
            assert!(!scanner.is_key_down(code));
        }
    }

    #[test]
    fn monkey_test_keyboard_scanner_bounce_chords_and_quiescence() {
        let mut scanner = KeypadScanner::new(MockMatrix);
        let mut rng: u32 = 0x4E7B_0A2D;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let valid_mask: u32 = (1u32 << ALL_KEYS.len()) - 1;
        let mut raw_mask: u32 = 0;

        for step in 0..4000usize {
            let r = next_u32();
            if (r & 0x3F) == 0 {
                let presets = [250u16, 350, 500, 750];
                scanner.configure(presets[((r >> 6) as usize) & 3]);
            }
            // Simulate realistic press/release/bounce/chord transitions.
            if (r & 3) == 0 {
                let bit = 1u32 << (((r >> 8) as usize) % ALL_KEYS.len());
                raw_mask ^= bit;
            } else if (r & 0x1F) == 1 {
                raw_mask = (r >> 8) & valid_mask;
            }
            let dt = (((r >> 24) % 30) + 1) as u16;
            scanner.scan_mask_with_dt(raw_mask, dt);

            while let Some((code, state)) = scanner.pop_event() {
                match state {
                    KeyState::Pressed | KeyState::Held => {
                        assert!(
                            scanner.is_key_down(code) || (scanner.active_mask() & !valid_mask) == 0,
                            "unexpected active mask at step {step}"
                        );
                    }
                    KeyState::Released => {}
                }
            }
            assert_eq!(scanner.active_mask() & !valid_mask, 0);
        }

        // Releasing all keys and draining must ALWAYS return to quiescent.
        for _ in 0..8 {
            scanner.scan_mask_with_dt(0, 5);
            while scanner.pop_event().is_some() {}
        }
        assert!(
            scanner.is_quiescent(),
            "KeypadScanner failed to reach quiescent state after all keys released"
        );
        assert_eq!(scanner.active_mask(), 0);
    }
}
