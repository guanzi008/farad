//! Firmware Real-Time Clock service backed by `kernel::service::rtc::KernelClock`
//! and `py32_hal::rtc::RealTimeClock` (`32.768 kHz` LSE on UV-K10 Pro VBAT domain,
//! LSI fallback on power-cut boards).

use kernel::service::rtc::{CivilDateTime, KernelClock, TimeSource, civil_to_unix};

static mut CLOCK: KernelClock = KernelClock::new(cfg!(feature = "target_k10pro"));

#[inline(always)]
fn clock() -> &'static KernelClock {
    unsafe { &*core::ptr::addr_of!(CLOCK) }
}

#[inline(always)]
fn clock_mut() -> &'static mut KernelClock {
    unsafe { &mut *core::ptr::addr_of_mut!(CLOCK) }
}

/// Initializes hardware RTC (`32.768 kHz` LSE on UV-K10 Pro VBAT domain)
/// and seeds [`KernelClock`] when VBAT retained a valid Unix timestamp.
/// Zero Flash cost on power-cut targets (`UV-K1` / `UV-K5v3`) without VBAT retention.
#[cfg(all(not(test), feature = "target_k10pro"))]
pub fn init_clock(uptime_ms: u32) {
    let _src = py32_hal::rtc::RealTimeClock::init_with_source(true);
    let hw_secs = py32_hal::rtc::RealTimeClock::get_seconds();
    clock_mut().seed_from_vbat_rtc(hw_secs, uptime_ms);
}

#[cfg(any(test, not(feature = "target_k10pro")))]
#[inline(always)]
pub fn init_clock(_uptime_ms: u32) {}

/// Re-anchors [`KernelClock`] against the continuously running VBAT/LSE hardware RTC after
/// waking from `PWR Stop` (where `SysTick` `uptime_ms` was halted).
#[cfg(all(not(test), feature = "target_k10pro"))]
pub fn resync_from_hw(uptime_ms: u32) {
    let hw_secs = py32_hal::rtc::RealTimeClock::get_seconds();
    clock_mut().seed_from_vbat_rtc(hw_secs, uptime_ms);
}

#[cfg(any(test, not(feature = "target_k10pro")))]
#[inline(always)]
pub fn resync_from_hw(_uptime_ms: u32) {}

/// Synchronizes the OS clock from `source` (`Manual`, `RigWire`, `Gnss`, `HardwareRtc`).
/// Writes through to the VBAT-backed hardware RTC counter on targets that support it.
#[inline(never)]
pub fn sync_clock(unix_secs: u32, uptime_ms: u32, source: TimeSource) -> bool {
    let flags = crate::master_config_ref().system.rtc_sync_flags;
    if (source == TimeSource::RigWire && (flags & 0x01) == 0)
        || (source == TimeSource::Gnss && (flags & 0x02) == 0)
    {
        return false;
    }
    let prev = clock().source();
    let persist_hw = clock_mut().sync(unix_secs, uptime_ms, source);
    let accepted = persist_hw
        || (source != TimeSource::Unsynced && (source == TimeSource::Manual || source >= prev));
    #[cfg(all(not(test), feature = "target_k10pro"))]
    if persist_hw {
        py32_hal::rtc::RealTimeClock::set_seconds(unix_secs);
    }
    accepted
}

/// Sets the OS wall clock from a local [`CivilDateTime`] (manual user entry).
#[inline(never)]
pub fn set_civil_time(dt: &CivilDateTime, uptime_ms: u32) -> bool {
    let Some(unix_secs) = civil_to_unix(dt, clock().tz_offset_min()) else {
        return false;
    };
    sync_clock(unix_secs, uptime_ms, TimeSource::Manual)
}

/// Current local Gregorian civil date/time.
#[inline(never)]
pub fn now_civil(uptime_ms: u32) -> CivilDateTime {
    clock().now_civil(uptime_ms)
}

/// Current local civil date/time sampled at the live uptime clock (apps never read HAL ticks).
#[inline]
pub fn now_civil_live() -> CivilDateTime {
    #[cfg(target_arch = "arm")]
    let now_ms = py32_hal::delay::millis();
    #[cfg(not(target_arch = "arm"))]
    let now_ms = 0u32;
    now_civil(now_ms)
}

/// Current Unix UTC timestamp in seconds.
#[inline]
pub fn now_unix(uptime_ms: u32) -> u32 {
    clock().now_unix(uptime_ms)
}

/// Active synchronization source (`Unsynced`, `Manual`, `HardwareRtc`, `RigWire`, `Gnss`).
#[inline]
pub fn source() -> TimeSource {
    clock().source()
}

/// Sets local timezone offset in minutes (`-720..=840`).
#[inline]
pub fn set_tz_offset_min(offset_min: i16) {
    clock_mut().set_tz_offset_min(offset_min);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_set_civil_time_roundtrips_through_now_civil() {
        set_tz_offset_min(0);
        let dt = CivilDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 14,
            min: 45,
            sec: 30,
            weekday: 0,
        };
        assert!(set_civil_time(&dt, 10_000));
        let got = now_civil(15_000);
        assert_eq!(
            (got.year, got.month, got.day, got.hour, got.min, got.sec),
            (2026, 12, 7, 14, 45, 35)
        );
        assert_eq!(source(), TimeSource::Manual);

        // Verify rtc_sync_flags gates RigWire (bit 0) and Gnss (bit 1) independently
        crate::master_config().system.rtc_sync_flags = 0;
        assert!(!sync_clock(1_796_654_730, 20_000, TimeSource::RigWire));
        assert!(!sync_clock(1_796_654_730, 20_000, TimeSource::Gnss));
        crate::master_config().system.rtc_sync_flags = 0b01;
        assert!(sync_clock(1_796_654_730, 20_000, TimeSource::RigWire));
        assert!(!sync_clock(1_796_654_740, 20_000, TimeSource::Gnss));
        crate::master_config().system.rtc_sync_flags = 0b11;
        assert!(sync_clock(1_796_654_740, 20_000, TimeSource::Gnss));
    }
}
