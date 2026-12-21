//! P1 v2 Block 1 (`page_sweep`): Full-Screen Signal Sweep Chart (Signal / SNR / Noise + Inspect).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn sample_val(st: &State, i: usize) -> i32 {
    match st.sweep_src {
        1 => (unsafe { *st.hist_snr.get_unchecked(i) }) as i32,
        2 => (unsafe { *st.hist_noise.get_unchecked(i) }) as i32,
        _ => DBM_FLOOR + (unsafe { *st.hist_dbm.get_unchecked(i) }) as i32,
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let n = (st.hist_n as usize).clamp(0, HIST_MAX);
    let src = st.sweep_src.min(2);

    // Top-left: Source + live value
    let q = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(b"Signal \0SNR \0Noise \0", src));
    let q = if src == 0 {
        let p = push_i16(&mut st.fmt_buf, q, st.cur_dbm);
        copy_bytes(&mut st.fmt_buf, p, b"dBm")
    } else if src == 1 {
        push_u16_dec(&mut st.fmt_buf, q, st.snr as u16, 1)
    } else {
        push_u16_dec(&mut st.fmt_buf, q, st.noise as u16, 1)
    };
    txt(api, 2, 15, subslice(&st.fmt_buf, 0, q), ALIGN_LEFT);

    // Top-right: Inspect pill or Span label
    if st.scrub_on != 0 && n > 0 {
        let sidx = (st.scrub_idx as usize).min(n - 1);
        let sv = sample_val(st, sidx) as i16;
        let q = push_i16(&mut st.fmt_buf, 0, sv);
        let q = if src == 0 {
            copy_bytes(&mut st.fmt_buf, q, b"dBm")
        } else {
            q
        };
        let w = ((q as u8) * 4) + 4;
        api.fill_rect(126 - w as i16, 9, w, 7, COLOR_FILL);
        api.draw_text(124, 14, subslice(&st.fmt_buf, 0, q), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
    } else {
        txt(api, 125, 15, nth_packed_slice(SPAN_LABELS, st.cfg.span_idx & 3), ALIGN_RIGHT);
    }

    // L-axis frame (x = 24..120, y = 19..50)
    api.fill_rect(GRAPH_X, GRAPH_TOP, 1, (GRAPH_H + 1) as u8, COLOR_FILL);
    api.fill_rect(GRAPH_X, GRAPH_TOP + GRAPH_H, (HIST_MAX as u8) + 1, 1, COLOR_FILL);

    // Dotted horizontal midline
    let mut gx = GRAPH_X + 3;
    while gx < GRAPH_X + (HIST_MAX as i16) - 1 {
        api.fill_rect(gx, GRAPH_TOP + (GRAPH_H >> 1), 1, 1, COLOR_FILL);
        gx += 5;
    }

    if n > 0 {
        let (mut lo, mut hi) = if src == 0 {
            (DBM_FLOOR, DBM_CEIL)
        } else {
            (0i32, 255i32)
        };
        if src == 0 {
            let mut dlo = 0i32;
            let mut dhi = -200i32;
            let mut i = 0usize;
            while i < n {
                let v = sample_val(st, i);
                if v < dlo { dlo = v; }
                if v > dhi { dhi = v; }
                i += 1;
            }
            lo = (dlo - 4).max(DBM_FLOOR);
            hi = (dhi + 4).min(DBM_CEIL);
            if hi - lo < 16 {
                lo -= 8;
                hi += 8;
            }
        }
        let span = (hi - lo).max(1);

        let q = push_i16(&mut st.fmt_buf, 0, hi as i16);
        txt(api, 22, GRAPH_TOP + 5, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
        let q = push_i16(&mut st.fmt_buf, 0, lo as i16);
        txt(api, 22, GRAPH_TOP + GRAPH_H, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

        // On Signal view, draw dashed horizontal line for the live Geiger Silence Floor
        if src == 0 {
            let g = st.cfg.gate_dbm as i32;
            if g >= lo && g <= hi {
                let gy = GRAPH_TOP + GRAPH_H
                    - udiv32(api, ((g - lo) as u32) * (GRAPH_H as u32), span as u32) as i16;
                let mut sx = GRAPH_X + 2;
                while sx < GRAPH_X + (HIST_MAX as i16) {
                    api.fill_rect(sx, gy, 2, 1, COLOR_FILL);
                    sx += 6;
                }
            }
        }

        let mut ly = GRAPH_TOP + GRAPH_H;
        let mut pk_x = GRAPH_X + 1;
        let mut pk_y = GRAPH_TOP + GRAPH_H;
        let mut pk_v = -200i32;
        let mut i = 0usize;
        while i < n {
            let v = sample_val(st, i);
            let x = GRAPH_X + 1 + i as i16;
            let y = GRAPH_TOP + GRAPH_H
                - udiv32(api, ((v - lo).clamp(0, span) as u32) * (GRAPH_H as u32), span as u32) as i16;
            if v > pk_v {
                pk_v = v;
                pk_x = x;
                pk_y = y;
            }
            if i == 0 {
                api.fill_rect(x, y, 1, 1, COLOR_FILL);
            } else {
                let y0 = ly.min(y);
                api.fill_rect(x, y0, 1, (ly.max(y) - y0 + 1) as u8, COLOR_FILL);
            }
            // Calm, artifact-free 50% spatial dither fill under the live curve (zero RigWire shimmer)
            let mut fy = y + 2;
            while fy < GRAPH_TOP + GRAPH_H {
                if ((x + fy) & 1) == 0 {
                    api.fill_rect(x, fy, 1, 1, COLOR_FILL);
                }
                fy += 2;
            }
            ly = y;
            i += 1;
        }
        // Highlight strongest peak point in the visible sweep window with a crisp marker
        if n > 2 {
            api.fill_rect(pk_x - 1, (pk_y - 3).max(GRAPH_TOP), 3, 1, COLOR_FILL);
            api.fill_rect(pk_x, (pk_y - 2).max(GRAPH_TOP), 1, 2, COLOR_FILL);
        }
        // Show visible dynamic range cleanly in top header (never overlapping the curve)
        if st.scrub_on == 0 {
            let q = copy_bytes(&mut st.fmt_buf, 0, b"Rng ");
            let q = push_i16(&mut st.fmt_buf, q, (hi - lo) as i16);
            txt(api, 108, 15, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
        }
        // Pulsing live endpoint dot
        if st.scrub_on == 0 {
            let ex = GRAPH_X + n as i16;
            let r = if st.pulse_ttl > 0 { 4 } else { 3 };
            api.fill_rect(ex - (r >> 1) as i16, ly - (r >> 1) as i16, r, r, COLOR_FILL);
        }

        if st.scrub_on != 0 {
            let sidx = (st.scrub_idx as usize).min(n - 1);
            let cx = GRAPH_X + 1 + sidx as i16;
            let sv = sample_val(st, sidx);
            let cy = GRAPH_TOP + GRAPH_H
                - udiv32(api, ((sv - lo).clamp(0, span) as u32) * (GRAPH_H as u32), span as u32) as i16;
            let mut yy = GRAPH_TOP;
            while yy < GRAPH_TOP + GRAPH_H {
                api.fill_rect(cx, yy, 1, 1, COLOR_FILL);
                yy += 2;
            }
            // Crisp 3×3 locked crosshair dot right on the inspected curve point
            api.fill_rect(cx - 1, cy - 1, 3, 3, COLOR_FILL);
        }
    }

    draw_key_badge(api, 2, 55, b"F", b"Span");
    draw_key_badge_right(api, 126, 55, b"M", if st.scrub_on != 0 { b"Live" } else { b"Inspect" });
    0
}

krx_entry!(page_entry);
