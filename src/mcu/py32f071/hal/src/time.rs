//! Microsecond timestamp and spin-wait helpers backed by SysTick.
//!
//! Deriving microseconds from SysTick (`MILLIS * 1000 + sub_us`) keeps `TIM2` free
//! for hardware PWM (`PA15` / `TIM2_CH1` green backlight on UV-K10 Pro) with zero extra hardware timers.

/// Read the current monotonic microsecond counter (wraps at ~71.6 minutes for `u32`).
#[inline(always)]
pub fn now_us() -> u32 {
    crate::delay::micros()
}

/// Spin-wait for exactly `us` microseconds using the SysTick countdown timer.
#[inline(always)]
pub fn spin_us(us: u32) {
    crate::delay::delay_us(us);
}
