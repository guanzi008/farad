//! P1 v2 Block 3 (`page_radar`): 360° 12-Sector Polar Signal Lobe Radar.
//! Spin in place while stepping your compass heading to paint the signal lobe, peak & null.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

/// Unit vector `(dx, dy)` in Q7 (`127 = 1.0`) for each 30° sector starting at North (0° = up).
const SIN_Q7: [i8; 12] = [0, 64, 110, 127, 110, 64, 0, -64, -110, -127, -110, -64];
const COS_Q7: [i8; 12] = [-127, -110, -64, 0, 64, 110, 127, 110, 64, 0, -64, -110];

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn draw_kv(api: &KrxApiTable, st: &mut State, y: i16, lbl: &[u8], val: u16, suf: &[u8]) {
    let q = copy_bytes(&mut st.fmt_buf, 0, lbl);
    let q = push_u16_dec(&mut st.fmt_buf, q, val, 1);
    let q = copy_bytes(&mut st.fmt_buf, q, suf);
    txt(api, 125, y, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
}

#[inline(never)]
fn sector_pt(cx: i16, cy: i16, sec: usize, r: i16) -> (i16, i16) {
    let s = sec % 12;
    let dx = (SIN_Q7[s] as i32 * r as i32) >> 7;
    let dy = (COS_Q7[s] as i32 * r as i32) >> 7;
    (cx + dx as i16, cy + dy as i16)
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    const CX: i16 = 34;
    const CY: i16 = 32;
    const R_OUT: i16 = 20;

    // Draw outer 12-gon compass ring + measured signal lobe in one pass
    let mut prev_o = sector_pt(CX, CY, 0, R_OUT);
    let mut prev = (CX, CY);
    let mut first = (CX, CY);
    let mut sec = 0usize;
    while sec < POLAR_SECTORS {
        let next_o = sector_pt(CX, CY, sec + 1, R_OUT);
        api.draw_line(prev_o.0, prev_o.1, next_o.0, next_o.1, COLOR_FILL);
        prev_o = next_o;

        let v = unsafe { *st.polar.get_unchecked(sec) };
        let r = if v <= DBM_FLOOR as i16 {
            2i16
        } else {
            // Map -141..-53 dBm -> 2..20 px (88 dB span: (d * 18 * 19) >> 10 ≈ d * 18 / 88)
            let d = (v as i32 - DBM_FLOOR).clamp(0, DBM_SPAN);
            (2 + ((d * 209) >> 10)) as i16
        };
        let pt = sector_pt(CX, CY, sec, r);
        if sec == 0 {
            first = pt;
        } else {
            api.draw_line(prev.0, prev.1, pt.0, pt.1, COLOR_FILL);
        }
        if v > DBM_FLOOR as i16 {
            api.fill_rect(pt.0 - 1, pt.1 - 1, 3, 3, COLOR_FILL);
        }
        prev = pt;
        sec += 1;
    }
    api.draw_line(prev.0, prev.1, first.0, first.1, COLOR_FILL);
    api.fill_rect(CX - 1, CY - 1, 3, 3, COLOR_FILL);
    txt(api, CX - 1, 13, b"N", ALIGN_LEFT);

    // Current heading radial line (avoid udiv32 call)
    let mut cur_sec = 0usize;
    let mut rem = st.heading_deg;
    while rem >= 30 && cur_sec < 11 {
        rem -= 30;
        cur_sec += 1;
    }
    let (hx, hy) = sector_pt(CX, CY, cur_sec, R_OUT - 2);
    api.draw_line(CX, CY, hx, hy, COLOR_FILL);

    // Right column: Heading, Live dBm, Peak dir, Null dir
    draw_kv(api, st, 18, b"Heading ", st.heading_deg, b"");

    let mut q = 0usize;
    q = copy_bytes(&mut st.fmt_buf, q, b"Live ");
    q = push_i16(&mut st.fmt_buf, q, st.cur_dbm);
    txt(api, 125, 27, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

    if st.polar_has_data != 0 {
        draw_kv(api, st, 36, b"Peak ", (st.polar_peak_sec as u16) * 30, b" deg");
        draw_kv(api, st, 45, b"Null ", (st.polar_null_sec as u16) * 30, b" deg");
    } else {
        txt(api, 125, 38, b"Turn & sample", ALIGN_RIGHT);
    }

    txt(api, 3, 61, b"0 Reset", ALIGN_LEFT);
    txt(api, 125, 61, b"M Save", ALIGN_RIGHT);
    0
}

krx_entry!(page_entry);
