//! LCD & Keypad Backlight Controller for KERN
//! Provides SysTick-driven 1000 Hz 10-step software PWM with zero extra hardware interrupts.

use core::sync::atomic::{AtomicU8, Ordering};
#[cfg(feature = "rgb_backlight")]
use core::sync::atomic::AtomicU16;
pub use kern_platform_traits::display::BacklightOutput;

pub static BACKLIGHT_DUTY: AtomicU8 = AtomicU8::new(0);
#[cfg(not(feature = "rgb_backlight"))]
static BACKLIGHT_ACC: AtomicU8 = AtomicU8::new(0);
/// Packed 3x3-bit RGB perceptual levels (`r | (g << 3) | (b << 6)`, each `0..=7`) on RGB targets.
#[cfg(feature = "rgb_backlight")]
pub static RGB_LEVELS: AtomicU16 = AtomicU16::new(7 | (4 << 3));
/// Packed 3x4-bit Delta-Sigma accumulators (`a0 | (a1 << 4) | (a2 << 8)`, each `0..=15`).
#[cfg(feature = "rgb_backlight")]
static RGB_ACC: AtomicU16 = AtomicU16::new(0);

/// 8 eye-calibrated gamma-2.2 steps (`0..=7`) over power-of-two denominator `16` (branchless `& 0xF`).
#[cfg(feature = "rgb_backlight")]
const GAMMA_16: [u8; 8] = [0, 1, 2, 4, 6, 9, 12, 16];

/// 7 visually distinct ham-radio 128x64 LCD presets ordered most-to-least common (`r | (g << 3) | (b << 6)`).
#[cfg(feature = "rgb_backlight")]
const RGB_PRESETS: [u16; 7] = [
    7 | (4 << 3),            // 0: Amber      (16,  6,  0) — classic Kenwood/avionics orange-amber
    (5 << 3) | (7 << 6),     // 1: Ice Cyan   ( 0,  9, 16) — crisp modern aqua FSTN peak
    7 << 3,                  // 2: Emerald    ( 0, 16,  0) — classic green LCD, brightest per mA
    7 << 6,                  // 3: Cobalt     ( 0,  0, 16) — deep royal blue
    7,                       // 4: Night Red  (16,  0,  0) — pure 630nm dark-adapted night vision
    7 | (6 << 3) | (2 << 6), // 5: Warm Gold  (16, 12,  2) — soft warm incandescent reading light
    6 | (7 << 6),            // 6: Violet     (12,  0, 16) — low-glare magenta-purple
];

/// Apply a display backlight color preset (`0..=6`) or custom perceptual RGB triplet (`theme == 7`)
/// to the 3-channel RGB Delta-Sigma PWM controller. Zero-cost no-op on monochrome targets.
#[inline(always)]
pub fn set_rgb_color(theme: u8, custom: [u8; 3]) {
    #[cfg(feature = "rgb_backlight")]
    {
        let packed = if (theme as usize) < RGB_PRESETS.len() {
            RGB_PRESETS[theme as usize]
        } else {
            (custom[0].min(7) as u16)
                | ((custom[1].min(7) as u16) << 3)
                | ((custom[2].min(7) as u16) << 6)
        };
        RGB_LEVELS.store(packed, Ordering::Relaxed);
        RGB_ACC.store(0, Ordering::Relaxed);
    }
    #[cfg(not(feature = "rgb_backlight"))]
    {
        let _ = (theme, custom);
    }
}

/// Active RGB PWM backlight channels `(R, G, B)` (`0..=255`) for RigWire telemetry (`[0, 0, 0]` on monochrome targets).
#[inline(always)]
pub fn current_rgb_bytes() -> [u8; 3] {
    #[cfg(feature = "rgb_backlight")]
    {
        let p = RGB_LEVELS.load(Ordering::Relaxed);
        let scale = |v: u8| (v << 5) | (v << 2) | (v >> 1); // exact 0..7 -> 0..255
        [
            scale((p & 7) as u8),
            scale(((p >> 3) & 7) as u8),
            scale(((p >> 6) & 7) as u8),
        ]
    }
    #[cfg(not(feature = "rgb_backlight"))]
    {
        [0, 0, 0]
    }
}

/// Returns `true` only when intermediate software PWM is active.
///
/// When `duty == 0` (off) or `duty >= 10` with full/off channels, the caller can suspend
/// high-frequency SysTick software PWM ticks and enter tickless `WFI` sleep (Overhaul Plan §3 C1).
#[inline(always)]
pub fn needs_software_pwm() -> bool {
    let duty = BACKLIGHT_DUTY.load(Ordering::Relaxed);
    if duty == 0 {
        return false;
    }
    #[cfg(feature = "rgb_backlight")]
    {
        if duty < 10 {
            return true;
        }
        let p = RGB_LEVELS.load(Ordering::Relaxed);
        let r = p & 7;
        let g = (p >> 3) & 7;
        let b = (p >> 6) & 7;
        (r > 0 && r < 7) || (g > 0 && g < 7) || (b > 0 && b < 7)
    }
    #[cfg(not(feature = "rgb_backlight"))]
    {
        duty < 10
    }
}

/// Current backlight duty cycle in permille (`0..=1000`) for direct hardware timer PWM (`TIM14`/`TIM16`).
#[inline(always)]
pub fn hardware_pwm_permille() -> u16 {
    (BACKLIGHT_DUTY.load(Ordering::Relaxed).min(10) as u16) * 100
}

/// SysTick 1 kHz Delta-Sigma Rate Multiplier Software PWM Tick (called inside SysTick interrupt handler)
#[inline(always)]
pub fn systick_pwm_tick<O: BacklightOutput>(out: &mut O) {
    let duty = BACKLIGHT_DUTY.load(Ordering::Relaxed);
    if duty == 0 {
        out.set_output(false, 0);
        return;
    }

    #[cfg(feature = "rgb_backlight")]
    {
        let lvls = RGB_LEVELS.load(Ordering::Relaxed);
        let acc_in = RGB_ACC.load(Ordering::Relaxed);
        let mut acc_out = 0u16;
        let mut mask = 0u8;
        let full = duty >= 10;
        let mut ch = 0u32;
        while ch < 3 {
            let g = GAMMA_16[((lvls >> (ch * 3)) & 7) as usize];
            let eff = if full {
                g
            } else {
                (((g as u16 * duty as u16 + 5) * 205) >> 11) as u8
            };
            if eff >= 16 {
                mask |= 1u8 << ch;
            } else if eff > 0 {
                let shift = ch << 2;
                let next = ((acc_in >> shift) as u8 & 0xF) + eff;
                mask |= ((next >> 4) & 1) << ch;
                acc_out |= ((next & 0xF) as u16) << shift;
            }
            ch += 1;
        }
        RGB_ACC.store(acc_out, Ordering::Relaxed);
        out.set_output(mask != 0, mask);
        return;
    }

    #[cfg(not(feature = "rgb_backlight"))]
    {
        if duty >= 10 {
            out.set_output(true, 0b111);
            return;
        }
        // Delta-Sigma (Bresenham) rate dispersal:
        // Distributes pulses evenly across the tick train, maximizing frequency
        // (up to 10 kHz) and eliminating low-frequency beat patterns against ST7565 LCD scan.
        let acc = BACKLIGHT_ACC.load(Ordering::Relaxed);
        let next = acc + duty;
        if next >= 10 {
            BACKLIGHT_ACC.store(next - 10, Ordering::Relaxed);
            out.set_output(true, 0b111);
        } else {
            BACKLIGHT_ACC.store(next, Ordering::Relaxed);
            out.set_output(false, 0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BacklightMode {
    Off,
    Auto(u16), // Timeout in milliseconds
    On,
}

#[repr(align(4))]
pub struct BacklightController<O> {
    output: O,
    mode: BacklightMode,
    keypad_mode: u8, // 0=Off, 1=Sync Screen, 2=5s, 3=10s, 4=30s, 5=Always On
    keypad_elapsed_ms: u16,
    keypad_is_active: bool,
    backlight_max: u8, // 1..10
    backlight_min: u8, // 0..10
    elapsed_ms: u16,
    current_level: u8, // current PWM level 0..10
    target_level: u8,  // target PWM level 0..10
    fade_accumulator_ms: u16,
    is_active: bool,
    /// Headless latch: while set, no wake source (keys, syscalls, config, dialogs) can light the panel.
    held_dark: bool,
}

impl<O: BacklightOutput> BacklightController<O> {
    pub const fn new(output: O) -> Self {
        Self {
            output,
            mode: BacklightMode::Auto(5000), // Default 5s
            keypad_mode: 1,                  // Default Sync Screen
            keypad_elapsed_ms: 0,
            keypad_is_active: false,
            backlight_max: 10,
            backlight_min: 0,
            elapsed_ms: 0,
            current_level: 0,
            target_level: 0,
            fade_accumulator_ms: 0,
            is_active: false,
            held_dark: false,
        }
    }

    /// Initialize in-place on already-zeroed memory.
    pub unsafe fn init_zeroed(ptr: *mut Self, output: O) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).output), output);
            core::ptr::write(
                core::ptr::addr_of_mut!((*ptr).mode),
                BacklightMode::Auto(5000),
            );
            (*ptr).keypad_mode = 1;
            (*ptr).backlight_max = 10;
        }
    }

    pub fn init(&mut self) {
        self.apply_hardware();
    }

    pub fn set_mode(&mut self, mode: BacklightMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        match mode {
            BacklightMode::Off => {
                self.turn_off();
            }
            BacklightMode::On => {
                self.wake();
            }
            BacklightMode::Auto(_) => {
                if self.is_active {
                    self.elapsed_ms = 0;
                }
            }
        }
    }

    pub fn turn_off(&mut self) {
        self.is_active = false;
        self.keypad_is_active = false;
        self.current_level = 0;
        self.target_level = 0;
        self.fade_accumulator_ms = 0;
        self.apply_hardware();
    }

    pub fn set_keypad_mode(&mut self, mode: u8) {
        self.keypad_mode = mode;
        if self.mode != BacklightMode::Off {
            self.wake();
        }
    }

    pub fn set_levels(&mut self, max: u8, min: u8) {
        let max_clamped = max.clamp(1, 10);
        let min_clamped = min.clamp(0, 10);
        if self.backlight_max == max_clamped && self.backlight_min == min_clamped {
            return;
        }
        self.backlight_max = max_clamped;
        self.backlight_min = min_clamped;
        if self.mode == BacklightMode::Off {
            self.target_level = 0;
            self.current_level = 0;
        } else if self.is_active {
            self.target_level = self.backlight_max;
            self.current_level = self.backlight_max;
        } else {
            self.target_level = self.backlight_min;
            self.current_level = self.backlight_min;
        }
        self.apply_hardware();
    }

    /// Latch the backlight dark (headless). Releasing does not wake; the caller decides.
    pub fn hold_dark(&mut self, dark: bool) {
        self.held_dark = dark;
        if dark {
            self.turn_off();
        }
    }

    #[inline(always)]
    pub fn is_held_dark(&self) -> bool {
        self.held_dark
    }

    #[inline(always)]
    pub fn is_active(&self) -> bool {
        self.is_active
    }

    /// Trigger backlight wake-up on key press or system event.
    pub fn wake(&mut self) {
        if self.held_dark || self.mode == BacklightMode::Off {
            self.turn_off();
            return;
        }
        self.elapsed_ms = 0;
        self.is_active = true;
        self.keypad_elapsed_ms = 0;
        self.keypad_is_active = true;
        self.target_level = self.backlight_max;
        self.current_level = self.backlight_max;
        self.fade_accumulator_ms = 0;
        self.apply_hardware();
    }

    /// System tick handler called periodically with elapsed time. Ramps brightness smoothly toward target_level.
    pub fn tick(&mut self, delta_ms: u16) -> bool {
        if self.held_dark {
            return false;
        }
        match self.mode {
            BacklightMode::Off => {
                self.is_active = false;
                self.current_level = 0;
                self.target_level = 0;
                self.apply_hardware();
                return false;
            }
            BacklightMode::On => {
                self.is_active = true;
                self.target_level = self.backlight_max;
            }
            BacklightMode::Auto(timeout) => {
                if self.is_active {
                    self.elapsed_ms = self.elapsed_ms.saturating_add(delta_ms);
                    if self.elapsed_ms >= timeout {
                        self.is_active = false;
                        self.target_level = self.backlight_min;
                    }
                }
            }
        }

        // Smooth PWM Fading Logic (~50ms per step smooth ramp)
        if self.current_level != self.target_level {
            self.fade_accumulator_ms = self.fade_accumulator_ms.saturating_add(delta_ms);
            if self.fade_accumulator_ms >= 50 {
                self.fade_accumulator_ms = 0;
                if self.current_level < self.target_level {
                    self.current_level += 1;
                } else if self.current_level > self.target_level {
                    self.current_level -= 1;
                }
                self.apply_hardware();
            }
        } else {
            self.fade_accumulator_ms = 0;
        }

        self.is_active
    }

    fn apply_hardware(&mut self) {
        if self.held_dark || self.mode == BacklightMode::Off || self.current_level == 0 {
            BACKLIGHT_DUTY.store(0, Ordering::Relaxed);
            self.output.set_output(false, 0);
        } else {
            BACKLIGHT_DUTY.store(self.current_level.min(10), Ordering::Relaxed);
        }
    }
}

impl<O: BacklightOutput + Default> Default for BacklightController<O> {
    fn default() -> Self {
        Self::new(O::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct NullOutput;
    impl BacklightOutput for NullOutput {
        fn set_output(&mut self, _on: bool, _rgb_mask: u8) {}
    }

    #[test]
    fn held_dark_backlight_ignores_every_wake_source() {
        let mut bl = BacklightController::new(NullOutput);
        bl.hold_dark(true);
        bl.wake();
        bl.set_keypad_mode(5);
        bl.set_mode(BacklightMode::On);
        assert!(!bl.tick(50));
        assert!(!bl.is_active());
        assert_eq!(BACKLIGHT_DUTY.load(Ordering::Relaxed), 0);

        // Releasing the latch does not light the panel by itself; the next wake does.
        bl.hold_dark(false);
        assert!(!bl.is_active());
        bl.wake();
        assert!(bl.is_active());
    }

    #[cfg(feature = "rgb_backlight")]
    #[test]
    fn rgb_presets_and_custom_pwm_channels_drive_expected_ratios() {
        struct CountOut([u32; 3]);
        impl BacklightOutput for CountOut {
            fn set_output(&mut self, on: bool, rgb_mask: u8) {
                if on {
                    for ch in 0..3 {
                        if (rgb_mask & (1 << ch)) != 0 {
                            self.0[ch] += 1;
                        }
                    }
                }
            }
        }
        BACKLIGHT_DUTY.store(10, Ordering::Relaxed);
        // Preset 4 = Night Red (7, 0, 0): R=16/16, G=0/16, B=0/16
        set_rgb_color(4, [0, 0, 0]);
        assert_eq!(current_rgb_bytes(), [255, 0, 0]);
        assert!(!needs_software_pwm());
        let mut out = CountOut([0; 3]);
        for _ in 0..16 {
            systick_pwm_tick(&mut out);
        }
        assert_eq!(out.0, [16, 0, 0]);

        // Custom (theme=7) with (R=7, G=3, B=1) -> GAMMA_16 = [16, 4, 1] over 16 ticks
        set_rgb_color(7, [7, 3, 1]);
        assert_eq!(current_rgb_bytes(), [255, 109, 36]);
        assert!(needs_software_pwm());
        let mut out2 = CountOut([0; 3]);
        for _ in 0..16 {
            systick_pwm_tick(&mut out2);
        }
        assert_eq!(out2.0, [16, 4, 1]);
    }
}
