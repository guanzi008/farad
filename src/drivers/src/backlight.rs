//! LCD & Keypad Backlight Controller for Farad.
//!
//! Hardware-PWM-native backlight control with zero SysTick ISR modulation overhead,
//! smooth 60 Hz fade-from-0 easing, and perceptually luminance-normalized RGB presets.

#[cfg(feature = "rgb_backlight")]
use core::sync::atomic::AtomicU16;
use core::sync::atomic::{AtomicU8, Ordering};
pub use kern_platform_traits::display::BacklightOutput;

/// Full-on master brightness duty (`0..=64`, power-of-two).
pub const DUTY_MAX: u8 = 64;

/// Per-channel full-scale RGB duty (`0..=256`, power-of-two so `level * ch >> 14` needs no divide).
pub const RGB_SCALE: u16 = 256;

/// Perceptual gamma-2.2 mapping from user brightness `0..=10` to smooth 64-step PWM duty `0..=64`.
const LEVEL_TO_64: [u8; 11] = [0, 2, 4, 8, 12, 18, 25, 34, 44, 54, 64];

pub static BACKLIGHT_DUTY: AtomicU8 = AtomicU8::new(0);

/// Current effective backlight brightness scaled back to `0..=10` for telemetry & RigWire.
#[inline(always)]
pub fn current_level_10() -> u8 {
    (((BACKLIGHT_DUTY.load(Ordering::Relaxed).min(DUTY_MAX) as u16) * 10 + 32) >> 6) as u8
}

/// Packed 3x3-bit raw RGB levels (`r | (g << 3) | (b << 6)`, `0..=7`) for RigWire telemetry.
#[cfg(feature = "rgb_backlight")]
pub static RGB_LEVELS: AtomicU16 = AtomicU16::new(7 | (4 << 3));

/// Active perceptual luminance-normalized channel duties (`0..=256` each) for hardware PWM.
#[cfg(feature = "rgb_backlight")]
static RGB_DUTY_R: AtomicU16 = AtomicU16::new(256);
#[cfg(feature = "rgb_backlight")]
static RGB_DUTY_G: AtomicU16 = AtomicU16::new(72);
#[cfg(feature = "rgb_backlight")]
static RGB_DUTY_B: AtomicU16 = AtomicU16::new(0);

/// 8 eye-calibrated gamma-2.2 steps (`0..=7`) over `0..=256`.
#[cfg(feature = "rgb_backlight")]
const GAMMA_256: [u16; 8] = [0, 8, 22, 46, 82, 128, 186, 256];

/// Perceptual photopic LED luminance weights (`Wr=30, Wg=58, Wb=12`, sum=100).
/// Target effective luminance `Y_TARGET = 115 * 100 = 11_500` keeps all mixed presets and custom
/// hues at uniform perceived brightness while letting pure Red/Blue reach full LED output.
#[cfg(feature = "rgb_backlight")]
const LUM_W: [u32; 3] = [30, 58, 12];
#[cfg(feature = "rgb_backlight")]
const LUM_TARGET: u32 = 11_500;

/// 7 maximally distinct ham-radio 128x64 LCD presets:
/// `(packed 3x3 telemetry RGB, luminance-normalized hardware PWM duties [R, G, B] in 0..=256)`.
#[cfg(feature = "rgb_backlight")]
const RGB_PRESETS: [(u16, [u16; 3]); 7] = [
    // 0: Amber     — classic Kenwood/avionics warm orange-amber (Y ≈ 119)
    (7 | (4 << 3), [256, 72, 0]),
    // 1: Ice Cyan  — crisp cool glacier aqua (Y ≈ 112)
    ((5 << 3) | (7 << 6), [0, 140, 256]),
    // 2: Emerald   — classic balanced green LCD (Y ≈ 117)
    ((7 << 3) | (1 << 6), [0, 196, 24]),
    // 3: Cobalt    — vivid deep royal blue with subtle FSTN contrast lift (Y ≈ 63, B at max)
    (1 | (2 << 3) | (7 << 6), [16, 48, 256]),
    // 4: Night Red — pure 630 nm dark-adapted night vision (Y ≈ 77, R at max)
    (7, [256, 0, 0]),
    // 5: Daylight  — crisp neutral-warm paper white (Y ≈ 118)
    (7 | (6 << 3) | (6 << 6), [160, 96, 120]),
    // 6: Violet    — rich low-glare magenta-purple (Y ≈ 107)
    (6 | (1 << 3) | (7 << 6), [224, 16, 256]),
];

/// Current luminance-normalized hardware RGB duties (`0..=256` per channel).
#[inline(always)]
pub fn current_rgb_duties() -> [u16; 3] {
    #[cfg(feature = "rgb_backlight")]
    {
        [
            RGB_DUTY_R.load(Ordering::Relaxed),
            RGB_DUTY_G.load(Ordering::Relaxed),
            RGB_DUTY_B.load(Ordering::Relaxed),
        ]
    }
    #[cfg(not(feature = "rgb_backlight"))]
    {
        [RGB_SCALE, RGB_SCALE, RGB_SCALE]
    }
}

/// Apply a display backlight color preset (`0..=6`) or custom perceptual RGB triplet (`theme == 7`),
/// normalizing perceptual luminance so changing colors keeps apparent brightness consistent.
/// Zero-cost no-op on monochrome targets.
#[inline(always)]
pub fn set_rgb_color(theme: u8, custom: [u8; 3]) {
    #[cfg(feature = "rgb_backlight")]
    {
        let (packed, norm) = if (theme as usize) < RGB_PRESETS.len() {
            RGB_PRESETS[theme as usize]
        } else {
            let r = custom[0].min(7);
            let g = custom[1].min(7);
            let b = custom[2].min(7);
            let packed = (r as u16) | ((g as u16) << 3) | ((b as u16) << 6);
            let raw = [
                GAMMA_256[r as usize] as u32,
                GAMMA_256[g as usize] as u32,
                GAMMA_256[b as usize] as u32,
            ];
            let lum = raw[0] * LUM_W[0] + raw[1] * LUM_W[1] + raw[2] * LUM_W[2];
            let max_c = raw[0].max(raw[1]).max(raw[2]);
            let out = if lum == 0 || max_c == 0 {
                [0u16; 3]
            } else {
                // Scale hue to match LUM_TARGET without clipping any channel past RGB_SCALE (256).
                // Effective scale in Q8: min(LUM_TARGET * 256 / lum, 256 * 256 / max_c).
                let s_lum = (LUM_TARGET << 8) / lum;
                let s_cap = ((RGB_SCALE as u32) << 8) / max_c;
                let s = s_lum.min(s_cap);
                [
                    ((raw[0] * s + 128) >> 8).min(RGB_SCALE as u32) as u16,
                    ((raw[1] * s + 128) >> 8).min(RGB_SCALE as u32) as u16,
                    ((raw[2] * s + 128) >> 8).min(RGB_SCALE as u32) as u16,
                ]
            };
            (packed, out)
        };
        RGB_LEVELS.store(packed, Ordering::Relaxed);
        RGB_DUTY_R.store(norm[0], Ordering::Relaxed);
        RGB_DUTY_G.store(norm[1], Ordering::Relaxed);
        RGB_DUTY_B.store(norm[2], Ordering::Relaxed);
    }
    #[cfg(not(feature = "rgb_backlight"))]
    {
        let _ = (theme, custom);
    }
}

/// Active RGB backlight channels `(R, G, B)` (`0..=255`) for RigWire telemetry (`[0, 0, 0]` on monochrome targets).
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
    current_level: u8, // current PWM level 0..64
    target_level: u8,  // target PWM level 0..64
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

    /// Re-apply current brightness and RGB duties to the hardware PWM output (e.g. after a live color preview).
    pub fn refresh_hardware(&mut self) {
        self.apply_hardware();
    }

    pub fn set_mode(&mut self, mode: BacklightMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        match mode {
            BacklightMode::Off => {
                if self.held_dark {
                    self.turn_off();
                } else {
                    self.start_fade_off();
                }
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

    /// Initiate a smooth animated fade-out to level `0` (e.g. sleep or `BacklightMode::Off`).
    pub fn start_fade_off(&mut self) {
        self.is_active = false;
        self.keypad_is_active = false;
        self.target_level = 0;
        self.fade_accumulator_ms = 0;
        if self.held_dark {
            self.current_level = 0;
            self.apply_hardware();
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
        let min_clamped = min.min(max_clamped);
        if self.backlight_max == max_clamped && self.backlight_min == min_clamped {
            return;
        }
        self.backlight_max = max_clamped;
        self.backlight_min = min_clamped;
        if self.mode == BacklightMode::Off {
            self.target_level = 0;
            self.current_level = 0;
            self.apply_hardware();
        } else if self.is_active {
            self.target_level = LEVEL_TO_64[self.backlight_max as usize];
        } else {
            self.target_level = LEVEL_TO_64[self.backlight_min as usize];
        }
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
        self.is_active || self.current_level != self.target_level
    }

    /// True while the PWM duty is actively easing toward `target_level`.
    #[inline(always)]
    pub fn is_fading(&self) -> bool {
        !self.held_dark && self.current_level != self.target_level
    }

    /// True when Auto-mode backlight has timed out (asleep or fading down to idle).
    /// Returns `false` in `BacklightMode::Off` so keys are never swallowed when backlight is disabled.
    #[inline(always)]
    pub fn is_asleep(&self) -> bool {
        matches!(self.mode, BacklightMode::Auto(_)) && !self.is_active
    }

    /// Trigger smooth backlight wake-up on key press or system event.
    /// Fades smoothly from `current_level` (0 on cold boot) with no abrupt step-jump.
    pub fn wake(&mut self) {
        if self.held_dark || self.mode == BacklightMode::Off {
            self.turn_off();
            return;
        }
        self.elapsed_ms = 0;
        self.is_active = true;
        self.keypad_elapsed_ms = 0;
        self.keypad_is_active = true;
        self.target_level = LEVEL_TO_64[self.backlight_max as usize];
        self.fade_accumulator_ms = 0;
    }

    /// System tick handler called periodically with elapsed time.
    /// Applies smooth ~60 Hz asymmetric exponential easing (fast ~150 ms wake-up, gentle ~450 ms idle dim).
    pub fn tick(&mut self, delta_ms: u16) -> bool {
        if self.held_dark {
            return false;
        }
        match self.mode {
            BacklightMode::Off => {
                self.is_active = false;
                self.target_level = 0;
            }
            BacklightMode::On => {
                self.is_active = true;
                self.target_level = LEVEL_TO_64[self.backlight_max as usize];
            }
            BacklightMode::Auto(timeout) => {
                if self.is_active {
                    self.elapsed_ms = self.elapsed_ms.saturating_add(delta_ms);
                    if self.elapsed_ms >= timeout {
                        self.is_active = false;
                        self.target_level = LEVEL_TO_64[self.backlight_min as usize];
                    }
                }
            }
        }

        // Smooth 60 Hz (~16 ms) asymmetric exponential easing across 64 perceptual duty steps
        if self.current_level != self.target_level {
            self.fade_accumulator_ms = self.fade_accumulator_ms.saturating_add(delta_ms);
            while self.fade_accumulator_ms >= 16 && self.current_level != self.target_level {
                self.fade_accumulator_ms -= 16;
                if self.current_level < self.target_level {
                    let diff = self.target_level - self.current_level;
                    let step = ((diff + 2) >> 2).max(1); // snappy ~140 ms ease-out wake
                    self.current_level = (self.current_level + step).min(self.target_level);
                } else {
                    let diff = self.current_level - self.target_level;
                    let step = ((diff + 5) >> 3).max(1); // silky ~380 ms ease-out dim/off
                    self.current_level = self
                        .current_level
                        .saturating_sub(step)
                        .max(self.target_level);
                }
                self.apply_hardware();
            }
        } else {
            self.fade_accumulator_ms = 0;
        }

        self.is_active()
    }

    fn apply_hardware(&mut self) {
        let level = if self.held_dark {
            0
        } else {
            self.current_level.min(DUTY_MAX)
        };
        BACKLIGHT_DUTY.store(level, Ordering::Relaxed);
        self.output.set_pwm(level, current_rgb_duties());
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
    struct CaptureOutput {
        level: u8,
        rgb: [u16; 3],
    }
    impl BacklightOutput for CaptureOutput {
        fn set_pwm(&mut self, level: u8, rgb: [u16; 3]) {
            self.level = level;
            self.rgb = rgb;
        }
    }

    #[test]
    fn backlight_transitions_fade_from_zero_and_rgb_luminance() {
        // 1. Held-dark latch ignores every wake source until released
        let mut bl = BacklightController::new(CaptureOutput::default());
        bl.hold_dark(true);
        bl.wake();
        bl.set_keypad_mode(5);
        bl.set_mode(BacklightMode::On);
        assert!(!bl.tick(50));
        assert!(!bl.is_active());
        assert_eq!(BACKLIGHT_DUTY.load(Ordering::Relaxed), 0);
        assert_eq!(bl.output.level, 0);

        bl.hold_dark(false);
        assert!(!bl.is_active());
        bl.wake();
        assert!(bl.is_active());

        // 2. Smooth 60 Hz fade-from-0 wake-up, idle dim-down, and min <= max clamping
        let mut bl = BacklightController::new(CaptureOutput::default());
        bl.set_mode(BacklightMode::Auto(500));
        bl.set_levels(10, 0);

        bl.wake();
        assert_eq!(bl.current_level, 0);
        assert_eq!(bl.target_level, DUTY_MAX);
        bl.tick(32);
        assert!(bl.current_level > 0 && bl.current_level < DUTY_MAX);
        assert_eq!(bl.output.level, bl.current_level);
        for _ in 0..20 {
            bl.tick(16);
        }
        assert_eq!(bl.current_level, DUTY_MAX);
        assert_eq!(current_level_10(), 10);

        // Advance past 500 ms idle timeout in real 16 ms frames
        for _ in 0..14 {
            bl.tick(16);
        }
        assert_eq!(bl.target_level, 0);
        assert!(bl.is_active());
        assert!(bl.current_level > 0 && bl.current_level < DUTY_MAX);
        for _ in 0..40 {
            bl.tick(16);
        }
        assert_eq!(bl.current_level, 0);
        assert_eq!(bl.output.level, 0);
        assert!(!bl.is_active());

        // Min > Max is clamped to Max so idle never brightens
        bl.set_levels(4, 9);
        assert_eq!(bl.backlight_max, 4);
        assert_eq!(bl.backlight_min, 4);

        // Smooth animated fade-off on BacklightMode::Off (no abrupt snap)
        bl.set_mode(BacklightMode::On);
        for _ in 0..20 {
            bl.tick(16);
        }
        assert!(bl.current_level > 0);
        bl.set_mode(BacklightMode::Off);
        assert!(bl.is_fading());
        assert!(
            bl.current_level > 0,
            "Off transition should ease down smoothly"
        );
        for _ in 0..45 {
            bl.tick(16);
        }
        assert!(!bl.is_fading());
        assert_eq!(bl.current_level, 0);
        assert_eq!(bl.output.level, 0);

        // 3. Perceptual RGB preset distinctness and constant-luminance custom normalization
        #[cfg(feature = "rgb_backlight")]
        {
            // All 7 presets have distinct RGB duty triplets and stay within 0..=256
            for i in 0..RGB_PRESETS.len() {
                set_rgb_color(i as u8, [0, 0, 0]);
                let d = current_rgb_duties();
                assert!(d[0] <= RGB_SCALE && d[1] <= RGB_SCALE && d[2] <= RGB_SCALE);
                for j in (i + 1)..RGB_PRESETS.len() {
                    assert_ne!(d, RGB_PRESETS[j].1, "presets {i} and {j} must be distinct");
                }
            }
            // Night Red (4) is pure red at full LED output
            set_rgb_color(4, [0, 0, 0]);
            assert_eq!(current_rgb_duties(), [256, 0, 0]);
            assert_eq!(current_rgb_bytes(), [255, 0, 0]);

            // Custom white (7,7,7) is luminance-normalized to match mixed presets (~11500)
            set_rgb_color(7, [7, 7, 7]);
            let w = current_rgb_duties();
            let lum_w =
                (w[0] as u32) * LUM_W[0] + (w[1] as u32) * LUM_W[1] + (w[2] as u32) * LUM_W[2];
            assert!((11_000..=12_000).contains(&lum_w), "white lum={lum_w}");
            assert_eq!(w[0], w[1]);
            assert_eq!(w[1], w[2]);

            // Custom pure green (0,7,0) is tamed to match perceptual luminance (~11500), not blinding 256
            set_rgb_color(7, [0, 7, 0]);
            let g = current_rgb_duties();
            assert_eq!(g[0], 0);
            assert_eq!(g[2], 0);
            assert!((190..=205).contains(&g[1]), "green duty={}", g[1]);
        }
    }
}
