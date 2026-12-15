//! Shared state, 10x16 geometric sans-serif big-digit font & Gregorian helpers for `clock.pkg`.
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice,
};
use kern_sdk::{COLOR_CLEAR, COLOR_FILL, KrxApiTable, Op};

pub const TAB_CLOCK: u8 = 0;
pub const TAB_WATCH: u8 = 1;
pub const TAB_TIMER: u8 = 2;
pub const TAB_CAL: u8 = 3;

pub const TAB_TITLES: &[u8] = b"Clock\0Stopwatch\0Timer\0Calendar\0";
pub const WEEKDAYS: &[u8] = b"Sun\0Mon\0Tue\0Wed\0Thu\0Fri\0Sat\0";
pub const MONTHS: &[u8] = b"Jan\0Feb\0Mar\0Apr\0May\0Jun\0Jul\0Aug\0Sep\0Oct\0Nov\0Dec\0";

/// Crisp 8x15 geometric rounded sans-serif digits `0..=9` (MSB = leftmost pixel, 8 bits/row).
#[rustfmt::skip]
const BIG_DIGITS: [[u8; 15]; 10] = [
    // 0
    [0x3C, 0x7E, 0xE7, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xC3, 0xE7, 0x7E, 0x3C],
    // 1
    [0x18, 0x38, 0x78, 0xF8, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x18, 0x7E, 0x7E],
    // 2
    [0x3C, 0x7E, 0xE7, 0xC3, 0x03, 0x07, 0x0E, 0x1C, 0x38, 0x70, 0xE0, 0xC0, 0xC0, 0xFF, 0xFF],
    // 3
    [0x3C, 0x7E, 0xE7, 0xC3, 0x03, 0x07, 0x3E, 0x3E, 0x07, 0x03, 0x03, 0xC3, 0xE7, 0x7E, 0x3C],
    // 4
    [0x0E, 0x1E, 0x1E, 0x3E, 0x76, 0x66, 0xE6, 0xC6, 0xFF, 0xFF, 0x06, 0x06, 0x06, 0x06, 0x06],
    // 5
    [0xFF, 0xFF, 0xC0, 0xC0, 0xC0, 0xFC, 0xFE, 0x07, 0x03, 0x03, 0x03, 0xC3, 0xE7, 0x7E, 0x3C],
    // 6
    [0x3C, 0x7E, 0xE7, 0xC0, 0xC0, 0xFC, 0xFE, 0xE7, 0xC3, 0xC3, 0xC3, 0xC3, 0xE7, 0x7E, 0x3C],
    // 7
    [0xFF, 0xFF, 0x03, 0x07, 0x0E, 0x0E, 0x1C, 0x1C, 0x38, 0x38, 0x30, 0x30, 0x30, 0x30, 0x30],
    // 8
    [0x3C, 0x7E, 0xE7, 0xC3, 0xC3, 0xE7, 0x7E, 0x7E, 0xE7, 0xC3, 0xC3, 0xC3, 0xE7, 0x7E, 0x3C],
    // 9
    [0x3C, 0x7E, 0xE7, 0xC3, 0xC3, 0xC3, 0xE7, 0x7F, 0x3F, 0x03, 0x03, 0xC3, 0xE7, 0x7E, 0x3C],
];

#[repr(C, align(4))]
pub struct State {
    // Wall-clock anchor
    pub base_ticks_ms: u32,
    pub base_day_secs: u32,
    pub base_year: u16,
    pub base_mon: u8,
    pub base_day: u8,

    // Live computed wall-clock
    pub cur_year: u16,
    pub cur_mon: u8,
    pub cur_day: u8,
    pub cur_hr: u8,
    pub cur_min: u8,
    pub cur_sec: u8,
    pub cur_wday: u8,
    pub cur_ms: u16,
    pub time_src: u8,     // 0=RTC, 1=Manual
    pub has_vbat_rtc: u8, // 1=VBAT-backed persistent RTC (e.g. K10 Pro)
    pub edit_mode: u8,    // 0=View, 1=Editing
    pub edit_field: u8, // 0=Hr, 1=Min, 2=Yr, 3=Mon, 4=Day

    // Stopwatch
    pub sw_running: u8,
    pub sw_lap_cnt: u8,
    pub tm_running: u8,
    pub sw_start_ms: u32,
    pub sw_accum_ms: u32,
    pub sw_laps: [u32; 3],

    // Countdown Timer
    pub tm_total_ms: u32,
    pub tm_rem_ms: u32,
    pub tm_last_ms: u32,
    pub tm_done: u8,

    // Calendar browser (interactive day cursor!)
    pub cal_mon: u8,
    pub cal_day: u8,
    pub cal_year: u16,

    // Tabs, key-repeat & kinetic UI animations
    pub tab: u8,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub sec_anim: i8,
    pub repeat_ms: u16,
    pub dot_x: i16,
    pub dot_tx: i16,
    pub slide_x: i16,
    pub hud_y: i16,
    pub hud_ms: u16,
}

#[inline]
pub fn udiv(api: &KrxApiTable, n: u32, d: u32) -> u32 {
    api.call_op(Op::SysDiv, n as usize, d.max(1) as usize, 0) as u32
}

#[inline]
pub fn is_leap(api: &KrxApiTable, y: u16) -> bool {
    if (y & 3) != 0 {
        return false;
    }
    let y100 = udiv(api, y as u32, 100);
    if y100 * 100 != y as u32 {
        return true;
    }
    let y400 = udiv(api, y as u32, 400);
    y400 * 400 == y as u32
}

#[inline]
pub fn days_in_mon(api: &KrxApiTable, y: u16, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(api, y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// Sakamoto's weekday algorithm using hardware `Op::SysDiv` (`0 = Sun .. 6 = Sat`).
pub fn weekday_of(api: &KrxApiTable, y: u16, m: u8, d: u8) -> u8 {
    const T: [u8; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let yy = (if m < 3 { y.saturating_sub(1) } else { y }) as u32;
    let t = byte_at(&T, (m.saturating_sub(1) as usize).min(11)) as u32;
    let sum = yy + (yy >> 2) - udiv(api, yy, 100) + udiv(api, yy, 400) + t + d as u32;
    let q = udiv(api, sum, 7);
    (sum - q * 7) as u8
}

#[inline]
pub fn push_2d(api: &KrxApiTable, dst: &mut [u8], off: usize, v: u8) -> usize {
    let tens = udiv(api, v as u32, 10) as u8;
    let ones = v - tens * 10;
    set_byte(dst, off, b'0' + tens);
    set_byte(dst, off + 1, b'0' + ones);
    off + 2
}

/// Draws a crisp 8x15 geometric sans-serif bitmap digit using horizontal span blits.
#[inline(never)]
pub fn draw_big_digit(api: &KrxApiTable, x: i16, y: i16, d: u8) {
    let glyph = unsafe { BIG_DIGITS.get_unchecked((d as usize).min(9)) };
    let mut r = 0usize;
    while r < 15 {
        let bits = unsafe { *glyph.get_unchecked(r) };
        let mut c = 0u8;
        while c < 8 {
            if (bits & (0x80u8 >> c)) != 0 {
                let start = c;
                while c < 8 && (bits & (0x80u8 >> c)) != 0 {
                    c += 1;
                }
                api.fill_rect(x + start as i16, y + r as i16, c - start, 1, COLOR_FILL);
            } else {
                c += 1;
            }
        }
        r += 1;
    }
}

/// Draws a 2-digit big pair (`00..=99`, width `18 px`: 8 + 2 + 8).
#[inline(never)]
pub fn draw_big_pair(api: &KrxApiTable, x: i16, y: i16, v: u8) {
    let tens = udiv(api, v as u32, 10) as u8;
    let ones = v - tens * 10;
    draw_big_digit(api, x, y, tens);
    draw_big_digit(api, x + 10, y, ones);
}

/// Draws a crisp 2x16 pulsing colon between two big digit pairs.
#[inline(never)]
pub fn draw_big_colon(api: &KrxApiTable, x: i16, y: i16, on: bool) {
    if on {
        api.fill_rect(x, y + 4, 2, 2, COLOR_FILL);
        api.fill_rect(x, y + 10, 2, 2, COLOR_FILL);
    }
}

/// Draws the animated 4-dot gliding tab indicator centered in the footer (`x = 50..78, y = 58`).
#[inline(never)]
pub fn draw_tab_dots(api: &KrxApiTable, st: &State) {
    let mut i = 0i16;
    while i < 4 {
        api.draw_rect(51 + i * 7, 58, 3, 3, COLOR_FILL);
        i += 1;
    }
    api.fill_rect(st.dot_x, 57, 7, 5, COLOR_FILL);
    api.clear_corners(st.dot_x, 57, 7, 5);
}
