//! P1 v2 Block 7 (`page_hero`): Bespoke Vertical Glass Thermometer & Matoz 11x12 Room Instrument.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

#[inline(never)]
fn dt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn draw_s(api: &KrxApiTable, st: &mut State, x: i16, y: i16, a: i16, lbl: &[u8], c_x10: i32) {
    let v = disp_temp(api, st, c_x10) as i16;
    let q = copy_bytes(&mut st.fmt_buf, 0, lbl);
    let q = push_signed_fixed1(&mut st.fmt_buf, q, v, false);
    dt(api, x, y, subslice(&st.fmt_buf, 0, q), a);
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.fill_rect(x, y, w, h, COLOR_FILL);
}

#[inline(never)]
fn draw_glass_thermometer(api: &KrxApiTable, bar_cur: i16) {
    // Tube rails, cap, and rounded bulb via compact table
    const PARTS: [[u8; 4]; 5] = [
        [8, 12, 5, 1],
        [7, 13, 1, 27],
        [13, 13, 1, 27],
        [5, 40, 11, 8],
        [6, 39, 9, 10],
    ];
    let mut i = 0usize;
    while i < 5 {
        let p = unsafe { PARTS.get_unchecked(i) };
        rect(api, p[0] as i16, p[1] as i16, p[2], p[3]);
        i += 1;
    }
    let mut ty = 16i16;
    while ty <= 36 {
        rect(api, 14, ty, if ty == 26 { 3 } else { 2 }, 1);
        ty += 5;
    }
    let col_h = ((bar_cur.max(0) as u32 * 24) >> 10).clamp(2, 24) as u8;
    rect(api, 9, 40 - col_h as i16, 3, col_h);
    api.fill_rect(7, 42, 2, 2, COLOR_CLEAR);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let cur_c = st.sm_x10 + st.cfg.ofs_x10 as i32;

    // Animated mercury level scaled to alarm range, session range, or 0..40 C
    let (lo, hi) = if st.cfg.hi_alarm_c > 0
        && st.cfg.lo_alarm_c != -128
        && st.cfg.hi_alarm_c > st.cfg.lo_alarm_c
    {
        ((st.cfg.lo_alarm_c as i32) * 10, (st.cfg.hi_alarm_c as i32) * 10)
    } else if st.max_x10 - st.min_x10 >= 20 {
        (st.min_x10 + st.cfg.ofs_x10 as i32, st.max_x10 + st.cfg.ofs_x10 as i32)
    } else {
        (0, 400)
    };
    let span = (hi - lo).max(1);
    st.bar_tgt = sdiv_trunc(api, (cur_c - lo).clamp(0, span) * 1000, span).clamp(0, 1000) as i16;
    draw_glass_thermometer(api, st.bar_cur);

    // Right column (x = 22..124): Matoz 11x12 hero reading centered cleanly
    let eased_c = (st.disp_x16 + 8) >> 4;
    let shown = disp_temp(api, st, eased_c);
    draw_matoz_temp(api, st.font_off, 73, 14, shown, st.cfg.fahr != 0);

    // Human comfort / status label (left) and trend rate (right)
    let stat: &[u8] = if st.alarm_state == 1 {
        b"Too Hot!"
    } else if st.alarm_state == 2 {
        b"Too Cold!"
    } else if st.is_tx != 0 {
        b"TX Heat"
    } else if st.is_charging != 0 {
        b"Charging"
    } else if st.base_set != 0 {
        let diff = disp_delta(api, st, st.sm_x10 - st.base_x10 as i32) as i16;
        let q = copy_bytes(&mut st.fmt_buf, 0, b"Diff ");
        let q = push_signed_fixed1(&mut st.fmt_buf, q, diff, true);
        set_byte(&mut st.fmt_buf, q, if st.cfg.fahr != 0 { b'F' } else { b'C' });
        subslice(&st.fmt_buf, 0, q + 1)
    } else {
        let up_m = udiv32(api, st.uptime_s, 60);
        if up_m < 10 {
            let q = copy_bytes(&mut st.fmt_buf, 0, b"Settling ");
            set_byte(&mut st.fmt_buf, q, b'0' + up_m as u8);
            set_byte(&mut st.fmt_buf, q + 1, b'm');
            subslice(&st.fmt_buf, 0, q + 2)
        } else {
            let r = (st.resid_x10 as i32 * st.ex) >> 16;
            if r >= 10 { b"Warm Start" } else if r <= -10 { b"Cold Start" } else { comfort_name(cur_c) }
        }
    };
    dt(api, 23, 36, stat, ALIGN_LEFT);

    let tr = sdiv_round(api, st.ta - st.tb, 437);
    if tr > -3 && tr < 3 {
        dt(api, 124, 36, b"Steady", ALIGN_RIGHT);
    } else {
        let dv = disp_delta(api, st, tr).clamp(-99, 99) as i16;
        let q = push_signed_fixed1(&mut st.fmt_buf, 0, dv, true);
        let q = copy_bytes(&mut st.fmt_buf, q, b"/hr");
        dt(api, 124, 36, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
    }

    // Hairline divider & clean Min / Avg / Max strip
    rect(api, 23, 39, 101, 1);
    let avg_x10 = if st.avg_cnt > 0 {
        sdiv_round(api, st.avg_sum, st.avg_cnt as i32)
    } else {
        st.sm_x10
    };
    draw_s(api, st, 23, 47, ALIGN_LEFT, b"Min ", st.min_x10);
    draw_s(api, st, 74, 47, ALIGN_CENTER, b"Avg ", avg_x10);
    draw_s(api, st, 124, 47, ALIGN_RIGHT, b"Max ", st.max_x10);
    0
}

krx_entry!(page_entry);
