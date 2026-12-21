//! P1 v2 Block 3 (`page_radar`): 360° 12-Sector Polar Signal Lobe Radar.
//! Spin in place while stepping your compass heading to paint the signal lobe, peak & null.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_KEY_BADGE,
    KrxApiTable, KrxWidget, Op, krx_entry,
};
use shared::*;

/// Unit vector `(dx, dy)` in Q7 (`127 = 1.0`) for each 30° sector starting at North (0° = up).
const SIN_Q7: [i8; 12] = [0, 64, 110, 127, 110, 64, 0, -64, -110, -127, -110, -64];
const COS_Q7: [i8; 12] = [-127, -110, -64, 0, 64, 110, 127, 110, 64, 0, -64, -110];

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn sq(api: &KrxApiTable, x: i16, y: i16, sz: u8) {
    let o = (sz >> 1) as i16;
    api.fill_rect(x - o, y - o, sz, sz, COLOR_FILL);
}

#[inline(never)]
fn ln(api: &KrxApiTable, a: (i16, i16), b: (i16, i16)) {
    api.draw_line(a.0, a.1, b.0, b.1, COLOR_FILL);
}

#[inline(never)]
fn draw_kv(api: &KrxApiTable, st: &mut State, y: i16, lbl: &[u8], val: i16) {
    let q = copy_bytes(&mut st.fmt_buf, 0, lbl);
    let q = push_i16(&mut st.fmt_buf, q, val);
    txt(api, 125, y, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
}

/// Physical ST7565 pixels on UV-K1/K5 are ~1.22x taller than wide, so RX = 25, RY = 20
/// renders as a visually true circle on the glass panel.
const CX: i16 = 31;
const CY: i16 = 33;
const RX: i16 = 25;
const RY: i16 = 20;

#[inline(never)]
fn sector_pt(cx: i16, cy: i16, sec: usize, r_pct: i16) -> (i16, i16) {
    let s = if sec >= 12 { sec - 12 } else { sec };
    // r_pct in 0..=20 scales both RX (25) and RY (20) proportionally
    let rx = (RX as i32 * r_pct as i32 * 51) >> 10; // / 20
    let ry = r_pct as i32;
    let dx = (unsafe { *SIN_Q7.get_unchecked(s) } as i32 * rx) >> 7;
    let dy = (unsafe { *COS_Q7.get_unchecked(s) } as i32 * ry) >> 7;
    (cx + dx as i16, cy + dy as i16)
}

#[inline(never)]
fn draw_circle(api: &KrxApiTable, cx: i16, cy: i16, r: i16) {
    let mut x = r;
    let mut y = 0i16;
    let mut err = 1 - r;
    while x >= y {
        let mut s = 0u8;
        while s < 4 {
            let ox = if (s & 1) != 0 { -x } else { x };
            let oy = if (s & 2) != 0 { -y } else { y };
            let ox2 = if (s & 1) != 0 { -y } else { y };
            let oy2 = if (s & 2) != 0 { -x } else { x };
            // Stretch horizontal radius by 5/4 (1.25x) to match physical ST7565 pixel aspect ratio
            sq(api, cx + ox + (ox >> 2), cy + oy, 1);
            sq(api, cx + ox2 + (ox2 >> 2), cy + oy2, 1);
            s += 1;
        }
        y += 1;
        err += (y << 1) + 1;
        if err >= 0 {
            x -= 1;
            err -= x << 1;
        }
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // True aspect-compensated circle on ST7565 glass (RX = 25 px, RY = 20 px)
    draw_circle(api, CX, CY, RY);

    // Reuse engine-tracked Peak/Null sectors for instant auto-ranging (>= 12 dB span)
    let lo = unsafe { *st.polar.get_unchecked(st.polar_null_sec as usize) };
    let hi = unsafe { *st.polar.get_unchecked(st.polar_peak_sec as usize) };
    let span = (hi - lo).max(12);

    // Draw inner 50% range dots, radial signal spokes & clean contour (only between scanned sectors)
    let mut prev = (0i16, 0i16);
    let mut have_prev = false;
    let mut first = (0i16, 0i16);
    let mut have_first = false;
    let mut sec = 0usize;
    while sec < POLAR_SECTORS {
        let m = sector_pt(CX, CY, sec, RY >> 1);
        sq(api, m.0, m.1, 1);

        let v = unsafe { *st.polar.get_unchecked(sec) };
        if v > DBM_FLOOR as i16 {
            let mut acc = (v - lo).max(0) * 16;
            let mut q = 3i16;
            while acc >= span {
                acc -= span;
                q += 1;
            }
            let p = sector_pt(CX, CY, sec, q);
            ln(api, (CX, CY), p);
            sq(api, p.0, p.1, if sec == st.polar_peak_sec as usize { 5 } else { 3 });
            if have_prev {
                ln(api, prev, p);
            }
            if !have_first {
                first = p;
                have_first = true;
            }
            prev = p;
            have_prev = true;
        } else {
            have_prev = false;
        }
        sec += 1;
    }
    if have_first && have_prev {
        ln(api, prev, first);
    }

    // Hub dot + "N" label cleanly positioned top-left outside the scope
    sq(api, CX, CY, 3);
    txt(api, 3, 14, b"N", ALIGN_LEFT);

    // Current heading radial line + animated sweep beacon dot
    let cur_sec = (((st.heading_deg as u32) * 2185) >> 16) as usize;
    ln(api, (CX, CY), sector_pt(CX, CY, cur_sec, RY - 1));
    let sp = sector_pt(CX, CY, st.anim_phase as usize, RY - 1);
    sq(api, sp.0, sp.1, 3);

    // Inverted hero Heading badge at top-right (human-readable "Heading XXX")
    let q = copy_bytes(&mut st.fmt_buf, 0, b"Heading ");
    let q = push_i16(&mut st.fmt_buf, q, st.heading_deg as i16);
    api.fill_rect(68, 11, 58, 8, COLOR_FILL);
    api.draw_text(124, 17, subslice(&st.fmt_buf, 0, q), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);

    // Tactical right-column readouts with clear human labels
    draw_kv(api, st, 27, b"Live ", st.cur_dbm);
    if st.polar_has_data != 0 {
        draw_kv(api, st, 36, b"Peak ", (st.polar_peak_sec as i16) * 30);
        draw_kv(api, st, 45, b"Null ", (st.polar_null_sec as i16) * 30);
        draw_kv(api, st, 53, b"Drop ", st.cur_dbm - hi);
    }

    let mut b = 0u8;
    while b < 2 {
        let kb = [if b == 0 { b'F' } else { b'M' }];
        let lbl: &[u8] = if b == 0 {
            if st.cfg.auto_sweep != 0 { b"Man " } else { b"Auto" }
        } else {
            b"Save"
        };
        let w = KrxWidget {
            p0: kb.as_ptr(),
            p1: lbl.as_ptr(),
            x: if b == 0 { 2 } else { 126 },
            y: 55,
            len0: 1,
            len1: 4,
            extra: 0,
            w: 0,
            h: 0,
            a: b,
            b: 0,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_KEY_BADGE as usize, &raw const w as usize, 0);
        b += 1;
    }
    0
}

krx_entry!(page_entry);
