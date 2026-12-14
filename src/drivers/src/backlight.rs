//! LCD & Keypad Backlight Controller for KERN
//! Provides SysTick-driven 1000 Hz 10-step software PWM with zero extra hardware interrupts.

use core::sync::atomic::{AtomicU8, Ordering};
#[cfg(feature = "rgb_backlight")]
use core::sync::atomic::AtomicU16;
pub use kern_platform_traits::display::BacklightOutput;

pub static BACKLIGHT_DUTY: AtomicU8 = AtomicU8::new(0);
static BACKLIGHT_ACC: AtomicU8 = AtomicU8::new(0);
/// Packed 3x3-bit raw RGB levels (`r | (g << 3) | (b << 6)`, `0..=7`) for RigWire telemetry.
#[cfg(feature = "rgb_backlight")]
pub static RGB_LEVELS: AtomicU16 = AtomicU16::new(7 | (4 << 3));
/// Packed 3x5-bit luminance-normalized channel duties (`0..=16` each: `r | (g << 5) | (b << 10)`).
/// Precomputed in `set_rgb_color()` so the 1 kHz ISR does zero multiply/divide/table lookup.
#[cfg(feature = "rgb_backlight")]
static RGB_DUTY: AtomicU16 = AtomicU16::new(12 | (4 << 5));
/// Packed 3x4-bit Stage-2 color Delta-Sigma accumulators (`a0 | (a1 << 4) | (a2 << 8)`).
#[cfg(feature = "rgb_backlight")]
static RGB_ACC: AtomicU16 = AtomicU16::new(0);

/// 8 eye-calibrated gamma-2.2 steps (`0..=7`) over denominator `16`.
#[cfg(feature = "rgb_backlight")]
const GAMMA_16: [u8; 8] = [0, 1, 2, 4, 6, 9, 12, 16];

/// 7 visually distinct ham-radio 128x64 LCD presets ordered most-to-least common (`r | (g << 3) | (b << 6)`).
#[cfg(feature = "rgb_backlight")]
const RGB_PRESETS: [u16; 7] = [
    7 | (4 << 3),            // 0: Amber      — classic Kenwood/avionics orange-amber
    (5 << 3) | (7 << 6),     // 1: Ice Cyan   — crisp modern aqua FSTN peak
    7 << 3,                  // 2: Emerald    — classic green LCD
    7 << 6,                  // 3: Cobalt     — deep royal blue
    7,                       // 4: Night Red  — pure 630nm dark-adapted night vision
    7 | (6 << 3) | (2 << 6), // 5: Warm Gold  — soft warm incandescent reading light
    6 | (7 << 6),            // 6: Violet     — low-glare magenta-purple
];

/// Apply a display backlight color preset (`0..=6`) or custom perceptual RGB triplet (`theme == 7`),
/// normalizing total luminous flux to `16` so changing colors never alters backlight brightness.
/// Zero-cost no-op on monochrome targets.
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
        let raw = [
            GAMMA_16[(packed & 7) as usize] as u16,
            GAMMA_16[((packed >> 3) & 7) as usize] as u16,
            GAMMA_16[((packed >> 6) & 7) as usize] as u16,
        ];
        let sum = raw[0] + raw[1] + raw[2];
        let norm = if sum == 0 {
            [0u16; 3]
        } else {
            let mut out = [0u16; 3];
            let mut i = 0usize;
            while i < 3 {
                if raw[i] > 0 {
                    // Constant luminous flux (sum ~ 16): preserves hue while decoupling brightness.
                    out[i] = ((raw[i] * 16 + (sum >> 1)) / sum).clamp(1, 16);
                }
                i += 1;
            }
            out
        };
        let duty_packed = norm[0] | (norm[1] << 5) | (norm[2] << 10);
        RGB_LEVELS.store(packed, Ordering::Relaxed);
        RGB_DUTY.store(duty_packed, Ordering::Relaxed);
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
        let d = RGB_DUTY.load(Ordering::Relaxed);
        let r = d & 0x1F;
        let g = (d >> 5) & 0x1F;
        let b = (d >> 10) & 0x1F;
        (r > 0 && r < 16) || (g > 0 && g < 16) || (b > 0 && b < 16)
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

/// SysTick 1 kHz Two-Stage Decoupled Delta-Sigma Software PWM Tick.
///
/// Stage 1 modulates master brightness (`duty` in `0..=10`). On RGB targets, Stage 2 advances
/// the luminance-normalized color mix (`0..=16` per channel) **only on Stage-1 ON ticks**,
/// guaranteeing zero color shift at every brightness level with zero ISR multiplication.
#[inline(always)]
pub fn systick_pwm_tick<O: BacklightOutput>(out: &mut O) {
    let duty = BACKLIGHT_DUTY.load(Ordering::Relaxed);
    if duty == 0 {
        out.set_output(false, 0);
        return;
    }

    // Stage 1: Master brightness Delta-Sigma (10-step, 0..=10)
    if duty < 10 {
        let acc = BACKLIGHT_ACC.load(Ordering::Relaxed);
        let next = acc + duty;
        if next >= 10 {
            BACKLIGHT_ACC.store(next - 10, Ordering::Relaxed);
        } else {
            BACKLIGHT_ACC.store(next, Ordering::Relaxed);
            out.set_output(false, 0);
            return;
        }
    }

    #[cfg(feature = "rgb_backlight")]
    {
        // Stage 2: Luminance-normalized color mix (only clocked when Stage 1 is ON -> zero hue drift!)
        let duties = RGB_DUTY.load(Ordering::Relaxed);
        let acc_in = RGB_ACC.load(Ordering::Relaxed);
        let mut acc_out = 0u16;
        let mut mask = 0u8;
        let mut ch = 0u32;
        while ch < 3 {
            let eff = ((duties >> (ch * 5)) & 0x1F) as u8;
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
    }

    #[cfg(not(feature = "rgb_backlight"))]
    {
        out.set_output(true, 0b111);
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

        // Custom (theme=7) with (R=7, G=3, B=1) -> raw [16, 4, 1], sum=21 -> normalized [12, 3, 1] (sum=16)
        set_rgb_color(7, [7, 3, 1]);
        assert_eq!(current_rgb_bytes(), [255, 109, 36]);
        assert!(needs_software_pwm());
        let mut out2 = CountOut([0; 3]);
        for _ in 0..16 {
            systick_pwm_tick(&mut out2);
        }
        assert_eq!(out2.0, [12, 3, 1]);
        assert_eq!(out2.0[0] + out2.0[1] + out2.0[2], 16);

        // Dimming to duty=5 (50%) must preserve the EXACT 12:3:1 color ratio over 32 ticks (16 ON ticks)
        BACKLIGHT_DUTY.store(5, Ordering::Relaxed);
        BACKLIGHT_ACC.store(0, Ordering::Relaxed);
        RGB_ACC.store(0, Ordering::Relaxed);
        let mut out_dim = CountOut([0; 3]);
        for _ in 0..32 {
            systick_pwm_tick(&mut out_dim);
        }
        assert_eq!(out_dim.0, [12, 3, 1]);

        // Every preset 0..=6 and Custom (7,7,7) must stay luminance-normalized (sum in 15..=17)
        BACKLIGHT_DUTY.store(10, Ordering::Relaxed);
        for theme in 0..=6 {
            set_rgb_color(theme, [0, 0, 0]);
            let mut o = CountOut([0; 3]);
            for _ in 0..16 {
                systick_pwm_tick(&mut o);
            }
            let total = o.0[0] + o.0[1] + o.0[2];
            assert!((15..=17).contains(&total), "theme {theme} sum={total}");
        }
        set_rgb_color(7, [7, 7, 7]);
        let mut ow = CountOut([0; 3]);
        for _ in 0..16 {
            systick_pwm_tick(&mut ow);
        }
        assert_eq!(ow.0, [5, 5, 5]);
    }
}
