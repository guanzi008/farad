//! P1 v2 Block 1 (`page_graph`): Borderless L-Axis Instrument Chart (Ambient / Die / Heat + Scrub).
//! Matches `power.mod` (`PAGE_GRAPH`) visual grammar pixel-for-pixel.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn px(api: &KrxApiTable, x: i16, y: i16) {
    api.fill_rect(x, y, 1, 1, COLOR_FILL);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn sample_x10(st: &State, i: usize) -> i32 {
    let amb = graph_pt_x10(st, unsafe { *st.graph.get_unchecked(i) } as i32);
    let die = ((st.graph_base as i32 + 1) >> 1)
        + 80
        + (unsafe { *st.die_graph.get_unchecked(i) } as i32) * 2;
    match st.graph_metric {
        1 => die,
        2 => (die - amb).max(0),
        _ => amb,
    }
}

#[inline(never)]
fn disp_m(api: &KrxApiTable, st: &State, m: u8, v: i32) -> i16 {
    match m {
        1 => disp_raw(api, st, v) as i16,
        2 => disp_delta(api, st, v) as i16,
        _ => disp_temp(api, st, v) as i16,
    }
}

#[inline(never)]
fn y_of(api: &KrxApiTable, v: i32, lo: i32, span: i32) -> i16 {
    GRAPH_TOP + GRAPH_H - sdiv_trunc(api, (v - lo) * GRAPH_H as i32, span.max(1)) as i16
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let n = (st.graph_n as usize).clamp(1, GRAPH_MAX);
    let m = st.graph_metric.min(2);
    let iv = unsafe { *IV_SECS.get_unchecked((st.cfg.iv_idx & 3) as usize) } as u32;
    let unit = if st.cfg.fahr != 0 { b'F' } else { b'C' };

    // Compute data range
    let mut lo = sample_x10(st, 0);
    let mut hi = lo;
    let mut i = 1usize;
    while i < n {
        let v = sample_x10(st, i);
        if v < lo { lo = v; }
        if v > hi { hi = v; }
        i += 1;
    }
    let (dlo, dhi) = (lo, hi);
    let mut span = hi - lo;
    if span < 20 {
        lo -= (20 - span) >> 1;
        span = 20;
    }

    // Top-left: human metric + live value + interval (e.g. "Room 22.4C")
    let cur_raw = match m { 1 => st.chip_x10, 2 => st.heat_x10, _ => st.sm_x10 };
    let cur = disp_m(api, st, m, cur_raw);
    let q = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(b"Room \0Sensor \0Heat \0", m));
    let q = push_signed_fixed1(&mut st.fmt_buf, q, cur, false);
    set_byte(&mut st.fmt_buf, q, unit);
    txt(api, 2, 15, subslice(&st.fmt_buf, 0, q + 1), ALIGN_LEFT);

    // Top-right: inspect readout or interval/span summary
    if st.scrub_on != 0 {
        let sidx = (st.scrub_idx as usize).min(n - 1);
        let age_m = udiv32(api, ((n - 1 - sidx) as u32) * iv + 30, 60);
        let dv = disp_m(api, st, m, sample_x10(st, sidx));
        let q = push_u16_dec(&mut st.fmt_buf, 0, age_m as u16, 1);
        let q = copy_bytes(&mut st.fmt_buf, q, b"m ago ");
        let q = push_signed_fixed1(&mut st.fmt_buf, q, dv, false);
        let w = ((q as u8) * 4) + 4;
        api.fill_rect(126 - w as i16, 9, w, 7, COLOR_FILL);
        api.draw_text(
            124,
            14,
            subslice(&st.fmt_buf, 0, q),
            FONT_TOMTHUMB,
            COLOR_CLEAR,
            ALIGN_RIGHT,
        );
    } else {
        let span_m = udiv32(api, ((n - 1) as u32) * iv + 30, 60);
        let q = push_u16_dec(&mut st.fmt_buf, 0, iv as u16, 1);
        let q = copy_bytes(&mut st.fmt_buf, q, b"s / ");
        let q = push_u16_dec(&mut st.fmt_buf, q, span_m as u16, 1);
        let q = copy_bytes(&mut st.fmt_buf, q, b"m");
        txt(api, 125, 15, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
    }

    // Borderless L-axis (`power.mod` geometry: x = 24..124, y = 19..50)
    api.fill_rect(GRAPH_X, GRAPH_TOP, 1, (GRAPH_H + 1) as u8, COLOR_FILL);
    api.fill_rect(GRAPH_X, GRAPH_TOP + GRAPH_H, (GRAPH_MAX as u8) + 1, 1, COLOR_FILL);

    // Dotted horizontal midline
    let mut gx = GRAPH_X + 3;
    while gx < GRAPH_X + (GRAPH_MAX as i16) - 1 {
        px(api, gx, GRAPH_TOP + (GRAPH_H >> 1));
        gx += 5;
    }

    // Left Y-axis HI / LO numeric labels (`x = 22`, right-aligned)
    let y_hi = disp_m(api, st, m, dhi);
    let y_lo = disp_m(api, st, m, dlo);
    let q = push_signed_fixed1(&mut st.fmt_buf, 0, y_hi, false);
    txt(api, 22, GRAPH_TOP + 5, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
    let q = push_signed_fixed1(&mut st.fmt_buf, 0, y_lo, false);
    txt(api, 22, GRAPH_TOP + GRAPH_H, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

    // Plot curve (vertical span segments + optional dithered area fill)
    let mut ly = GRAPH_TOP + GRAPH_H;
    let mut idx = 0usize;
    while idx < n {
        let x = GRAPH_X + 1 + idx as i16;
        let y = y_of(api, sample_x10(st, idx), lo, span);
        if st.cfg.graph_fill != 0 {
            let mut fy = y + 1;
            while fy < GRAPH_TOP + GRAPH_H {
                if ((x + fy) & 1) == 0 {
                    px(api, x, fy);
                }
                fy += 1;
            }
        }
        if idx == 0 {
            px(api, x, y);
        } else {
            let y0 = ly.min(y);
            api.fill_rect(x, y0, 1, (ly.max(y) - y0 + 1) as u8, COLOR_FILL);
        }
        ly = y;
        idx += 1;
    }

    // Scrub cursor or live endpoint dot
    if st.scrub_on != 0 {
        let sidx = (st.scrub_idx as usize).min(n - 1);
        let cx = GRAPH_X + 1 + sidx as i16;
        let cy = y_of(api, sample_x10(st, sidx), lo, span);
        let mut yy = GRAPH_TOP;
        while yy < GRAPH_TOP + GRAPH_H {
            px(api, cx, yy);
            yy += 2;
        }
        api.fill_rect(cx - 2, cy - 2, 5, 5, COLOR_FILL);
        api.fill_rect(cx - 1, cy - 1, 3, 3, COLOR_CLEAR);
        px(api, cx, cy);
    } else {
        let ex = GRAPH_X + n as i16;
        api.fill_rect(ex - 1, ly - 1, 3, 3, COLOR_FILL);
    }

    // Clean human bottom hint bar
    draw_key_badge(api, 2, 55, b"F", b"Span");
    draw_key_badge(api, 38, 55, b"1", b"View");
    draw_key_badge_right(api, 126, 55, b"M", if st.scrub_on != 0 { b"Live" } else { b"Inspect" });
    0
}

krx_entry!(page_entry);
