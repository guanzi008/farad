//! LCD & Keypad Backlight Controller for KERN
//! Provides SysTick-driven 1000 Hz 10-step software PWM with zero extra hardware interrupts.

use core::sync::atomic::{AtomicU8, Ordering};
pub use kern_platform_traits::display::BacklightOutput;

pub static BACKLIGHT_DUTY: AtomicU8 = AtomicU8::new(0);
#[cfg(not(feature = "rgb_backlight"))]
static BACKLIGHT_ACC: AtomicU8 = AtomicU8::new(0);
/// Active RGB channel levels (`0..=15` per channel: R, G, B) on RGB-capable targets.
#[cfg(feature = "rgb_backlight")]
pub static RGB_LEVELS: [AtomicU8; 3] = [AtomicU8::new(15), AtomicU8::new(15), AtomicU8::new(15)];
#[cfg(feature = "rgb_backlight")]
static RGB_ACC: [AtomicU8; 3] = [AtomicU8::new(0), AtomicU8::new(0), AtomicU8::new(0)];

/// Scientifically curated 4-bit `(R, G, B)` presets optimized for 128x64 monochrome ham radio LCDs.
#[cfg(feature = "rgb_backlight")]
pub const RGB_PRESETS: [[u8; 3]; 8] = [
    [15, 15, 15], // 0: Daylight (max daytime/shack contrast)
    [15, 6, 0],   // 1: Warm Amber (classic avionics / ham amber, zero blue glare)
    [15, 0, 0],   // 2: Night Red (scotopic dark-adapted night vision)
    [0, 14, 15],  // 3: Ice Cyan (high-acuity FSTN peak)
    [0, 15, 2],   // 4: Tactical Green (peak 555 nm brightness per mA)
    [15, 12, 6],  // 5: Paper Warm (soft low-fatigue reading)
    [2, 8, 15],   // 6: Arctic Blue (clean cool blue)
    [10, 2, 15],  // 7: Ultraviolet (low-glare violet)
];

/// Apply a display backlight color preset (`0..=7`) or custom 4-bit RGB triplet (`theme == 8`)
/// to the 3-channel RGB Delta-Sigma PWM controller. Zero-cost no-op on monochrome targets.
#[inline(always)]
pub fn set_rgb_color(theme: u8, custom: [u8; 3]) {
    #[cfg(feature = "rgb_backlight")]
    {
        let rgb = if (theme as usize) < RGB_PRESETS.len() {
            RGB_PRESETS[theme as usize]
        } else {
            [custom[0].min(15), custom[1].min(15), custom[2].min(15)]
        };
        RGB_LEVELS[0].store(rgb[0], Ordering::Relaxed);
        RGB_LEVELS[1].store(rgb[1], Ordering::Relaxed);
        RGB_LEVELS[2].store(rgb[2], Ordering::Relaxed);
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
        [
            RGB_LEVELS[0].load(Ordering::Relaxed).min(15) * 17,
            RGB_LEVELS[1].load(Ordering::Relaxed).min(15) * 17,
            RGB_LEVELS[2].load(Ordering::Relaxed).min(15) * 17,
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
        let r = RGB_LEVELS[0].load(Ordering::Relaxed);
        let g = RGB_LEVELS[1].load(Ordering::Relaxed);
        let b = RGB_LEVELS[2].load(Ordering::Relaxed);
        (r > 0 && r < 15) || (g > 0 && g < 15) || (b > 0 && b < 15)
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

/// SysTick 20 kHz Delta-Sigma Rate Multiplier Software PWM Tick (called inside 50 µs SysTick interrupt handler)
#[inline(always)]
pub fn systick_pwm_tick<O: BacklightOutput>(out: &mut O) {
    let duty = BACKLIGHT_DUTY.load(Ordering::Relaxed);
    if duty == 0 {
        out.set_output(false, 0);
        return;
    }

    #[cfg(feature = "rgb_backlight")]
    {
        let d = duty.min(10);
        let mut mask = 0u8;
        let mut ch = 0usize;
        while ch < 3 {
            let lvl = RGB_LEVELS[ch].load(Ordering::Relaxed).min(15);
            let eff = (d * lvl + 1) >> 1; // 0..=75
            if eff >= 75 {
                mask |= 1u8 << ch;
            } else if eff > 0 {
                let acc = RGB_ACC[ch].load(Ordering::Relaxed);
                let next = acc + eff;
                if next >= 75 {
                    RGB_ACC[ch].store(next - 75, Ordering::Relaxed);
                    mask |= 1u8 << ch;
                } else {
                    RGB_ACC[ch].store(next, Ordering::Relaxed);
                }
            }
            ch += 1;
        }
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
}
