//! Shared state, native Farad Settings row helpers & zero-desync Gregorian utilities for `rtc.mod`.
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, fill_bytes, push_u16_dec, set_byte, subslice, udiv32,
};
use kern_sdk::{
    COLOR_CLEAR, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE,
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxStatusBar, KrxWidget, Op, prop, sub,
};

pub const VIEW_MAIN: u8 = 0;
pub const VIEW_TIME: u8 = 1;
pub const VIEW_DATE: u8 = 2;
pub const VIEW_TZ: u8 = 3;

pub const TZ_COUNT: usize = 42;
/// 42 world capitals & standard UTC offsets encoded as `(offset_min / 15) + 48`.
#[rustfmt::skip]
pub const TZ_QUARTERS: [u8; TZ_COUNT] = [
    0,  4,  8, 12, 16, 20, 24, 24, 28, 32, 34, 36, 36, 40, 44, // -12..-1
    48, 48, 52, 52, 52, 52, 56, 56, 60, 60, 62, 64, 66, 68, 70, 71, 72, // 0..+6
    74, 76, 80, 80, 84, 84, 86, 88, 92, 96, // +6:30..+12
];
/// Index of `Europe/London` (`UTC+00:00`) for `0`-key quick-jump.
pub const TZ_IDX_UTC0: u8 = 15;

/// Map a `TZ_QUARTER` (`0..=104`) to its nearest index in `TZ_QUARTERS` (`0..34`).
pub fn tz_index_of(q: u8) -> u8 {
    let mut best = 13u8; // UTC+00:00
    let mut best_d = 255u8;
    let mut i = 0usize;
    while i < TZ_COUNT {
        let v = unsafe { *TZ_QUARTERS.get_unchecked(i) };
        let d = v.abs_diff(q);
        if d < best_d {
            best_d = d;
            best = i as u8;
        }
        i += 1;
    }
    best
}

/// Map `TZ_QUARTER` (`0..=104`) to equirectangular world-map stripe center X (`4..=123`).
/// `q = 0 (-12h) -> x = 4`, `q = 48 (0h) -> x = 64`, `q = 96 (+12h) -> x = 123` (`+13/+14` wraps west).
pub fn tz_stripe_x(q: u8) -> i16 {
    let q_wrap = if q > 96 { q - 96 } else { q }; // +13h/+14h wrap onto western Pacific
    4 + (((q_wrap as i16) * 5) >> 2)
}

pub const VISIBLE_ROWS: u8 = 4;
pub const ROW_START_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;

pub const MONTHS: &[u8] = b"Jan\0Feb\0Mar\0Apr\0May\0Jun\0Jul\0Aug\0Sep\0Oct\0Nov\0Dec\0";

#[repr(C, align(4))]
pub struct RtcState {
    pub cur_y: i16,
    pub target_y: i16,
    pub anim_tick: u16,
    pub repeat_ms: u16,
    pub ed_year: u16,
    pub ed_mon: u8,
    pub ed_day: u8,
    pub ed_hr: u8,
    pub ed_min: u8,
    pub ed_sec: u8,
    pub sec_touched: u8,
    pub view: u8,
    pub sel: u8,
    pub top_row: u8,
    pub editing: u8,
    pub dirty: u8,
    pub has_gnss: u8,
    pub has_vbat: u8,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub tick_ctr: u8,
    pub slide_x: i8,
    pub tz_idx: u8,
    pub tz_cur_x: i16,
    pub tz_tgt_x: i16,
    pub fmt_buf: [u8; 24],
}

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

pub fn days_in_mon(api: &KrxApiTable, y: u16, m: u8) -> u8 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (y & 3) != 0 {
                return 28;
            }
            let y100 = udiv32(api, y as u32, 100);
            if y100 * 100 != y as u32 {
                return 29;
            }
            let y400 = udiv32(api, y as u32, 400);
            if y400 * 400 == y as u32 { 29 } else { 28 }
        }
        _ => 30,
    }
}

pub fn rtc_read(api: &KrxApiTable) -> [u8; 7] {
    let mut rtc = [0u8; 7];
    let _ = api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_GET as usize,
        rtc.as_mut_ptr() as usize,
        0,
    );
    rtc
}

pub fn rtc_write(api: &KrxApiTable, yr: u16, mon: u8, day: u8, hr: u8, min: u8, sec: u8) {
    let rtc = [
        (yr & 0xFF) as u8,
        (yr >> 8) as u8,
        mon,
        day,
        hr,
        min,
        sec,
    ];
    let _ = api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_SET as usize,
        rtc.as_ptr() as usize,
        0,
    );
}

#[inline(never)]
pub fn push_2d(api: &KrxApiTable, dst: &mut [u8], off: usize, v: u8) -> usize {
    let tens = udiv32(api, v as u32, 10) as u8;
    let ones = v - tens * 10;
    set_byte(dst, off, b'0' + tens);
    set_byte(dst, off + 1, b'0' + ones);
    off + 2
}

pub fn set_status_title(api: &KrxApiTable, title: &[u8]) {
    let mut sb: KrxStatusBar = unsafe { core::mem::zeroed() };
    sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_CUSTOM_TITLE | KRX_STATUS_DIVIDER;
    let _ = copy_bytes(&mut sb.title, 0, title);
    api.set_status_bar(&sb);
}

pub fn scroll_adjust(st: &mut RtcState, sel: u8, total: u8, animate: bool) {
    let mut top = st.top_row;
    if sel < top {
        top = sel;
    } else if sel >= top + VISIBLE_ROWS {
        top = sel - (VISIBLE_ROWS - 1);
    }
    st.top_row = top.min(total.saturating_sub(VISIBLE_ROWS));
    let y = (st.top_row as i16) * ROW_STEP_Y;
    st.target_y = y;
    if !animate {
        st.cur_y = y;
    }
}

pub fn enter_view(api: &KrxApiTable, st: &mut RtcState, view: u8, title: &[u8], slide: i8) {
    st.view = view;
    st.editing = 0;
    st.held_key = 0;
    st.slide_x = if api.prop_get(prop::UI_ANIMATIONS) != 0 { slide } else { 0 };
    set_status_title(api, title);
}

#[inline(never)]
pub fn draw_row(api: &KrxApiTable, y: i16, label: &[u8], value: &[u8], flags: u8, anim_tick: u16) {
    if y <= -ROW_STEP_Y || y >= 64 {
        return;
    }
    let desc = KrxWidget {
        p0: label.as_ptr(),
        p1: value.as_ptr(),
        x: 2,
        y,
        len0: label.len() as u16,
        len1: value.len() as u16,
        extra: anim_tick,
        w: 120,
        h: 13,
        a: flags,
        b: 0,
        _pad: [0; 2],
    };
    let _ = api.call_op(
        Op::UiWidget,
        KRX_WIDGET_MENU_ITEM as usize,
        &raw const desc as usize,
        0,
    );
}

#[inline(never)]
pub fn finish_list_frame(api: &KrxApiTable, cur_y: i16, total: u8) {
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    if total > VISIBLE_ROWS {
        api.draw_scrollbar(
            125,
            10,
            52,
            cur_y.max(0) as u16,
            (total as u16) * (ROW_STEP_Y as u16),
            (VISIBLE_ROWS as u16) * (ROW_STEP_Y as u16),
        );
    }
}
