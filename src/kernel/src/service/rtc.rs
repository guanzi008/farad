//! Microkernel Real-Time Clock, Gregorian Calendar & Multi-Source Time Sync Service.
//!
//! Hardware-agnostic, zero-allocation timekeeping designed to span both:
//! - **VBAT-backed targets** (e.g. Quansheng UV-K10 Pro with `32.768 kHz` LSE crystal +
//!   backup cell + `ATGM336H` GNSS), where hardware RTC persists across power-off; and
//! - **Power-cut targets** (e.g. Quansheng UV-K1 / UV-K5v3 whose rotary power switch
//!   disconnects VDD/VBAT), where time runs cleanly from monotonic `uptime_ms` and can
//!   be synced at runtime via RigWire, GNSS, or manual entry.

/// Minimum plausible Unix timestamp (`2025-01-01 00:00:00 UTC`) used to distinguish a
/// valid VBAT-retained hardware RTC from a freshly reset counter (`0`).
pub const MIN_VALID_UNIX: u32 = 1_735_689_600;

/// Default session fallback epoch (`2026-01-01 00:00:00 UTC`) when no time source has synced.
pub const DEFAULT_FALLBACK_UNIX: u32 = 1_767_225_600;

/// Authoritative source that last synchronized [`KernelClock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum TimeSource {
    /// No external/manual sync yet; clock advances from boot uptime relative to fallback epoch.
    Unsynced = 0,
    /// Manually set by the user in the Clock app or Settings.
    Manual = 1,
    /// Seeded from VBAT-retained hardware RTC (`32.768 kHz` LSE on UV-K10 Pro).
    HardwareRtc = 2,
    /// Synchronized from a connected host via RigWire (`OP_CORE_TIME_SYNC`).
    RigWire = 3,
    /// Synchronized from GNSS NMEA/UBX (`$GPRMC`/`$GNRMC` UTC fix).
    Gnss = 4,
}

/// Compact 8-byte Gregorian civil date/time (local or UTC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CivilDateTime {
    pub year: u16,
    pub month: u8,   // 1..=12
    pub day: u8,     // 1..=31
    pub hour: u8,    // 0..=23
    pub min: u8,     // 0..=59
    pub sec: u8,     // 0..=59
    pub weekday: u8, // 0 = Sun .. 6 = Sat
}

impl CivilDateTime {
    /// Packs the 7-byte wire format used by `Op::SysQuery(RTC_GET)`:
    /// `[year_lo, year_hi, month, day, hour, min, sec]`.
    #[inline]
    pub const fn to_abi_bytes(&self) -> [u8; 7] {
        [
            (self.year & 0xFF) as u8,
            (self.year >> 8) as u8,
            self.month,
            self.day,
            self.hour,
            self.min,
            self.sec,
        ]
    }
}

/// Exact Gregorian leap-year rule (`year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)`).
#[inline]
pub const fn is_leap_year(year: u16) -> bool {
    (year % 4 == 0) && ((year % 100 != 0) || (year % 400 == 0))
}

static MONTH_DAYS: [u8; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

/// Number of calendar days in `month` (`1..=12`) of `year`.
#[inline]
pub const fn days_in_month(year: u16, month: u8) -> u8 {
    if month < 1 || month > 12 {
        return 30;
    }
    let base = MONTH_DAYS[(month - 1) as usize];
    if month == 2 && is_leap_year(year) {
        base + 1
    } else {
        base
    }
}

#[inline(always)]
const fn is_unix_leap(year: u16) -> bool {
    (year & 3) == 0 && year != 2100
}

#[inline(always)]
const fn unix_dim(year: u16, month: u8) -> u8 {
    let base = MONTH_DAYS[(month - 1) as usize];
    if month == 2 && is_unix_leap(year) {
        29
    } else {
        base
    }
}

/// Converts a Gregorian `(year, month, day)` to signed days since `1970-01-01`
/// (Howard Hinnant's O(1) civil-to-days algorithm).
pub const fn days_from_civil(year: i32, month: u8, day: u8) -> i32 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let m = month as u32;
    let d = day as u32;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i32) - 719_468
}

/// Converts days since `1970-01-01` to Gregorian `(year, month, day)`.
pub const fn civil_from_days(z: i32) -> (u16, u8, u8) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i32) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = y + if m <= 2 { 1 } else { 0 };
    (yr as u16, m as u8, d as u8)
}

/// Day of week (`0 = Sun .. 6 = Sat`) for any Gregorian date.
#[inline]
pub const fn weekday_of(year: u16, month: u8, day: u8) -> u8 {
    // 1970-01-01 was a Thursday (4).
    let d = days_from_civil(year as i32, month, day);
    ((d + 4).rem_euclid(7)) as u8
}

/// Converts a 32-bit Unix UTC timestamp (`1970..2106`) plus timezone offset in minutes
/// (`-720..=840`) into a [`CivilDateTime`].
pub const fn unix_to_civil(unix_secs: u32, tz_offset_min: i16) -> CivilDateTime {
    let tz_secs = (tz_offset_min as i32) * 60;
    let local = if tz_secs >= 0 {
        unix_secs.saturating_add(tz_secs as u32)
    } else {
        unix_secs.saturating_sub((-tz_secs) as u32)
    };
    let days = local / 86_400;
    let rem = local % 86_400;
    let hour = (rem / 3600) as u8;
    let rem_m = rem % 3600;
    let min = (rem_m / 60) as u8;
    let sec = (rem_m % 60) as u8;
    let weekday = ((days + 4) % 7) as u8;

    let mut year = 1970u16;
    let mut d = days;
    loop {
        let diy = 365 + is_unix_leap(year) as u32;
        if d < diy {
            break;
        }
        d -= diy;
        year += 1;
    }
    let mut month = 1u8;
    loop {
        let dim = unix_dim(year, month) as u32;
        if d < dim {
            break;
        }
        d -= dim;
        month += 1;
    }
    CivilDateTime {
        year,
        month,
        day: (d as u8) + 1,
        hour,
        min,
        sec,
        weekday,
    }
}

/// Converts a local [`CivilDateTime`] and timezone offset in minutes into a Unix UTC timestamp.
pub const fn civil_to_unix(dt: &CivilDateTime, tz_offset_min: i16) -> Option<u32> {
    if dt.year < 1970
        || dt.year > 2105
        || dt.month < 1
        || dt.month > 12
        || dt.day < 1
        || dt.day > unix_dim(dt.year, dt.month)
        || dt.hour > 23
        || dt.min > 59
        || dt.sec > 59
    {
        return None;
    }
    let mut days = 0u32;
    let mut y = 1970u16;
    while y < dt.year {
        days += 365 + is_unix_leap(y) as u32;
        y += 1;
    }
    let mut m = 1u8;
    while m < dt.month {
        days += unix_dim(dt.year, m) as u32;
        m += 1;
    }
    days += (dt.day - 1) as u32;
    let local_secs =
        days * 86_400 + (dt.hour as u32) * 3600 + (dt.min as u32) * 60 + (dt.sec as u32);
    let tz_secs = (tz_offset_min as i32) * 60;
    if tz_secs >= 0 {
        local_secs.checked_sub(tz_secs as u32)
    } else {
        local_secs.checked_add((-tz_secs) as u32)
    }
}

/// Parses two ASCII digits (`b'0'..=b'9'`) into `0..=99`.
#[inline]
const fn parse_2d(b: &[u8], off: usize) -> Option<u8> {
    if off + 2 > b.len() {
        return None;
    }
    let a = b[off];
    let c = b[off + 1];
    if a < b'0' || a > b'9' || c < b'0' || c > b'9' {
        return None;
    }
    Some((a - b'0') * 10 + (c - b'0'))
}

/// Zero-allocation NMEA `$GPRMC`/`$GNRMC` UTC time (`hhmmss[.sss]`) + date (`ddmmyy`) parser.
///
/// Maps two-digit NMEA years `00..=99` to `2000..=2099` and returns Unix UTC seconds.
pub const fn parse_nmea_rmc_utc(hhmmss: &[u8], ddmmyy: &[u8]) -> Option<u32> {
    let (Some(hour), Some(min), Some(sec)) = (
        parse_2d(hhmmss, 0),
        parse_2d(hhmmss, 2),
        parse_2d(hhmmss, 4),
    ) else {
        return None;
    };
    let (Some(day), Some(month), Some(yy)) = (
        parse_2d(ddmmyy, 0),
        parse_2d(ddmmyy, 2),
        parse_2d(ddmmyy, 4),
    ) else {
        return None;
    };
    let dt = CivilDateTime {
        year: 2000 + yy as u16,
        month,
        day,
        hour,
        min,
        sec,
        weekday: 0,
    };
    civil_to_unix(&dt, 0)
}

/// Compact 20-byte microkernel wall-clock state anchored to monotonic `uptime_ms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KernelClock {
    base_unix: u32,
    base_uptime_ms: u32,
    tz_offset_min: i16,
    source: TimeSource,
    vbat_backed: bool,
}

impl KernelClock {
    /// Creates an unsynced clock anchored to [`DEFAULT_FALLBACK_UNIX`].
    pub const fn new(vbat_backed: bool) -> Self {
        Self {
            base_unix: DEFAULT_FALLBACK_UNIX,
            base_uptime_ms: 0,
            tz_offset_min: 0,
            source: TimeSource::Unsynced,
            vbat_backed,
        }
    }

    /// Seeds the clock at boot from a VBAT-backed hardware RTC counter (Unix UTC seconds).
    /// Returns `true` if the counter held a plausible timestamp (`>= MIN_VALID_UNIX`).
    pub fn seed_from_vbat_rtc(&mut self, hw_unix_secs: u32, uptime_ms: u32) -> bool {
        if !self.vbat_backed || hw_unix_secs < MIN_VALID_UNIX {
            return false;
        }
        self.base_unix = hw_unix_secs;
        self.base_uptime_ms = uptime_ms;
        self.source = TimeSource::HardwareRtc;
        true
    }

    /// Synchronizes the clock from `source`.
    ///
    /// Returns `true` when accepted AND the board has a VBAT-backed hardware RTC that
    /// should be updated with `unix_secs`.
    pub fn sync(&mut self, unix_secs: u32, uptime_ms: u32, source: TimeSource) -> bool {
        if source == TimeSource::Unsynced {
            return false;
        }
        // Manual override is always honored; automatic sources require equal or higher authority.
        if source != TimeSource::Manual && source < self.source {
            return false;
        }
        self.base_unix = unix_secs;
        self.base_uptime_ms = uptime_ms;
        self.source = source;
        self.vbat_backed
    }

    /// Sets local timezone offset in minutes (clamped to UTC-12:00 .. UTC+14:00).
    #[inline]
    pub fn set_tz_offset_min(&mut self, offset_min: i16) {
        self.tz_offset_min = offset_min.clamp(-720, 840);
    }

    #[inline]
    pub const fn tz_offset_min(&self) -> i16 {
        self.tz_offset_min
    }

    #[inline]
    pub const fn source(&self) -> TimeSource {
        self.source
    }

    #[inline]
    pub const fn is_vbat_backed(&self) -> bool {
        self.vbat_backed
    }

    /// Current Unix UTC seconds derived from monotonic `uptime_ms`.
    #[inline]
    pub const fn now_unix(&self, uptime_ms: u32) -> u32 {
        let elapsed_s = uptime_ms.wrapping_sub(self.base_uptime_ms) / 1000;
        self.base_unix.wrapping_add(elapsed_s)
    }

    /// Current sub-second milliseconds (`0..=999`).
    #[inline]
    pub const fn subsec_ms(&self, uptime_ms: u32) -> u16 {
        (uptime_ms.wrapping_sub(self.base_uptime_ms) % 1000) as u16
    }

    /// Current local Gregorian civil date/time.
    #[inline]
    pub const fn now_civil(&self, uptime_ms: u32) -> CivilDateTime {
        unix_to_civil(self.now_unix(uptime_ms), self.tz_offset_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leap_year_and_month_lengths() {
        assert!(is_leap_year(2000));
        assert!(is_leap_year(2024));
        assert!(!is_leap_year(2026));
        assert!(!is_leap_year(2100));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn unix_civil_roundtrip_and_weekday() {
        // 2026-12-07 01:30:45 UTC = Monday (1)
        let dt = CivilDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 1,
            min: 30,
            sec: 45,
            weekday: 1,
        };
        let ts = civil_to_unix(&dt, 0).unwrap();
        let back = unix_to_civil(ts, 0);
        assert_eq!(back, dt);
        assert_eq!(weekday_of(2026, 12, 7), 1);

        // Leap day 2024-02-29 23:59:59 UTC = Thursday (4)
        let leap = CivilDateTime {
            year: 2024,
            month: 2,
            day: 29,
            hour: 23,
            min: 59,
            sec: 59,
            weekday: 4,
        };
        let lts = civil_to_unix(&leap, 0).unwrap();
        assert_eq!(unix_to_civil(lts, 0), leap);
        let next = unix_to_civil(lts + 1, 0);
        assert_eq!(
            (next.year, next.month, next.day, next.weekday),
            (2024, 3, 1, 5)
        );
    }

    #[test]
    fn timezone_offsets_shift_date_cleanly() {
        // 2026-12-07 23:30:00 UTC -> UTC+1 is 2026-12-08 00:30:00 (Tuesday)
        let utc = CivilDateTime {
            year: 2026,
            month: 12,
            day: 7,
            hour: 23,
            min: 30,
            sec: 0,
            weekday: 1,
        };
        let ts = civil_to_unix(&utc, 0).unwrap();
        let cet = unix_to_civil(ts, 60);
        assert_eq!(
            (cet.year, cet.month, cet.day, cet.hour, cet.min, cet.weekday),
            (2026, 12, 8, 0, 30, 2)
        );
        // Round-trip back from CET
        assert_eq!(civil_to_unix(&cet, 60), Some(ts));
    }

    #[test]
    fn nmea_rmc_parser_decodes_gnss_utc() {
        let ts = parse_nmea_rmc_utc(b"123519.00", b"071226").unwrap();
        let dt = unix_to_civil(ts, 0);
        assert_eq!(
            (dt.year, dt.month, dt.day, dt.hour, dt.min, dt.sec),
            (2026, 12, 7, 12, 35, 19)
        );
        assert!(parse_nmea_rmc_utc(b"999999", b"071226").is_none());
    }

    #[test]
    fn vbat_vs_non_vbat_clock_lifecycle() {
        // Non-VBAT (UV-K1 / K5v3): ignores stale/empty hardware seed, syncs via RigWire/Manual
        let mut k1 = KernelClock::new(false);
        assert!(!k1.seed_from_vbat_rtc(1_796_601_600, 100));
        assert_eq!(k1.source(), TimeSource::Unsynced);
        assert!(!k1.sync(1_796_601_600, 5_000, TimeSource::RigWire));
        assert_eq!(k1.source(), TimeSource::RigWire);
        assert_eq!(k1.now_unix(10_500), 1_796_601_605);
        assert_eq!(k1.subsec_ms(10_500), 500);

        // VBAT-backed (UV-K10 Pro): rejects 0 counter, accepts retained epoch, requests HW write on GNSS sync
        let mut k10 = KernelClock::new(true);
        assert!(!k10.seed_from_vbat_rtc(0, 0));
        assert!(k10.seed_from_vbat_rtc(1_796_601_600, 100));
        assert_eq!(k10.source(), TimeSource::HardwareRtc);
        // GNSS outranks HardwareRtc and signals caller to persist to VBAT RTC
        assert!(k10.sync(1_796_601_700, 2_000, TimeSource::Gnss));
        assert_eq!(k10.source(), TimeSource::Gnss);
        // RigWire cannot downgrade GNSS automatically
        assert!(!k10.sync(1_796_601_650, 3_000, TimeSource::RigWire));
        assert_eq!(k10.source(), TimeSource::Gnss);
        // Manual user override is always honored
        assert!(k10.sync(1_796_601_800, 4_000, TimeSource::Manual));
        assert_eq!(k10.source(), TimeSource::Manual);
    }
}
