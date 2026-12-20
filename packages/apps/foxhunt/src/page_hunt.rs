//! P1 v2 Block 0 (`page_hunt`): Flagship ARDF Hunt Instrument.
//! Hero Matoz 11x12 readout, Peak/Null hybrid bar, live sparkline, trend & audio badge.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top bar: RX frequency (left) + Audio mode (right)
    let mhz = udiv32(api, st.freq_hz, 1_000_000);
    let khz = udiv32(api, st.freq_hz - mhz * 1_000_000, 1_000);
    let mut p = push_u16_dec(&mut st.fmt_buf, 0, mhz as u16, 1);
    set_byte(&mut st.fmt_buf, p, b'.');
    p = push_u16_dec(&mut st.fmt_buf, p + 1, khz as u16, 3);
    p = copy_bytes(&mut st.fmt_buf, p, b" MHz");
    txt(api, 3, 15, subslice(&st.fmt_buf, 0, p), ALIGN_LEFT);
    txt(api, 125, 15, nth_packed_slice(AUDIO_NAMES, st.cfg.audio_mode & 3), ALIGN_RIGHT);

    // Hero Matoz 11x12 live signal readout (S-unit or dBm)
    let dbm = st.cur_dbm as i32;
    let (hval, prefix_s, suf): (i16, bool, &[u8]) = if st.cfg.unit_dbm != 0 {
        (st.cur_dbm, false, b"dBm")
    } else if dbm < -93 {
        let mut s = 1i16;
        let mut th = -135i32;
        while s < 9 && dbm >= th { s += 1; th += 6; }
        (if dbm <= -141 { 0 } else { s }, true, b"")
    } else {
        let over = dbm + 93;
        let idx = if over >= 40 { 4u8 } else if over >= 30 { 3 } else if over >= 20 { 2 } else if over >= 10 { 1 } else { 0 };
        (9, true, nth_packed_slice(b"\0+10\0+20\0+30\0+40\0", idx))
    };
    draw_matoz_num(api, st.font_off, 64, 17, hval, prefix_s, suf);

    // Left trend indicator & right Peak readout
    let td = st.trend_delta;
    if td == 0 {
        txt(api, 3, 28, b"Steady", ALIGN_LEFT);
    } else {
        let pos = if td > 0 { set_byte(&mut st.fmt_buf, 0, b'+'); 1 } else { 0 };
        let q = push_i16(&mut st.fmt_buf, pos, td);
        let q = copy_bytes(&mut st.fmt_buf, q, b"dB");
        txt(api, 3, 28, subslice(&st.fmt_buf, 0, q), ALIGN_LEFT);
    }
    let q = copy_bytes(&mut st.fmt_buf, 0, b"Peak ");
    let q = push_i16(&mut st.fmt_buf, q, st.peak_dbm);
    txt(api, 125, 28, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

    // Hybrid signal bar (x = 4..123, y = 32..38) with Null (split tick) + Peak Hold (tall tick)
    api.draw_rect(4, 32, 120, 7, COLOR_FILL);
    let fill_w = ((st.bar_cur.max(0) as u32 * 116) >> 10).min(116) as u8;
    if fill_w > 0 { api.fill_rect(6, 34, fill_w, 3, COLOR_FILL); }
    let pk_x = 6 + ((dbm_to_permille(api, st.peak_dbm as i32).max(0) as u32 * 115) >> 10).min(115) as i16;
    api.fill_rect(pk_x, 31, 2, 9, COLOR_FILL);
    let mn_x = 6 + ((dbm_to_permille(api, st.min_dbm as i32).max(0) as u32 * 115) >> 10).min(115) as i16;
    api.fill_rect(mn_x, 31, 1, 2, COLOR_FILL);
    api.fill_rect(mn_x, 38, 1, 2, COLOR_FILL);

    // Integrated live sparkline of the last 60 samples (y = 42..53)
    let n = (st.hist_n as usize).min(60);
    let start = st.hist_n as usize - n;
    let mut i = 0usize;
    while i < n {
        let v = unsafe { *st.hist_dbm.get_unchecked(start + i) } as i32;
        let h = ((dbm_to_permille(api, v).max(0) as u32 * 11) >> 10).clamp(1, 11) as u8;
        api.fill_rect(4 + (i as i16) * 2, 53 - h as i16, 1, h, COLOR_FILL);
        i += 1;
    }

    txt(api, 3, 61, b"* Page", ALIGN_LEFT);
    txt(api, 125, 61, b"M Save", ALIGN_RIGHT);
    0
}

krx_entry!(page_entry);
