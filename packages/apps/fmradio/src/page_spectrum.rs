//! P1 v2 Block 7 (`PAGE_SPECTRUM`): Dedicated 64-Bin Band Spectrum Analyzer
//! with framed viewport, quarter-band ticks, dotted hairline cursor, and native Farad key badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10_u16, icon, krx_entry,
    util::{copy_bytes, draw_key_badge, draw_key_badge_right, push_u16_dec, subslice, udiv32},
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], c: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, c, align);
}

fn render(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let (bmin, bmax) = band_lim(st.cfg.band);
    let mut b = [0u8; 20];

    // Header: frequency on left, live RSSI or Sweep 7px Farad tag on right
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.';
    b[p + 1] = b'0' + d1;
    b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz");
    api.draw_icon(2, 10, icon::MONITOR, COLOR_FILL);
    txt(api, 12, 16, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);

    if st.spec_scanning != 0 {
        rect(api, 99, 10, 27, 7, COLOR_FILL);
        txt(api, 124, 15, b"Sweep", COLOR_CLEAR, ALIGN_RIGHT);
    } else {
        let q = push_u16_dec(&mut b, 0, st.st.rssi as u16, 2);
        let q = copy_bytes(&mut b, q, b" dB");
        rect(api, 101, 10, 25, 7, COLOR_FILL);
        txt(api, 124, 15, subslice(&b, 0, q), COLOR_CLEAR, ALIGN_RIGHT);
    }

    // Framed spectrum viewport (X=2..126, Y=20..47) + quarter-band ticks
    rect(api, 2, 47, 124, 1, COLOR_FILL);
    let mut t = 0i16;
    while t <= 4 {
        rect(api, 2 + t * 31, 48, 1, 2, COLOR_FILL);
        t += 1;
    }
    let mut i = 0usize;
    while i < SPEC_BINS {
        let h = ((st.spec[i] as u16 * 24) >> 6).min(24) as u8;
        if h > 0 {
            let bx = 2 + ((i as i16 * 123) >> 6);
            rect(api, bx, 47 - h as i16, 1, h, COLOR_FILL);
        }
        i += 1;
    }

    // Crisp inverted triangle pointer + dotted hairline at tuned frequency
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let cx = 2 + udiv32(api, (st.freq_10khz.saturating_sub(bmin) as u32) * 123, span).min(123) as i16;
    rect(api, (cx - 1).max(2), 19, 3, 1, COLOR_FILL);
    rect(api, cx, 20, 1, 2, COLOR_FILL);
    let mut dy = 24i16;
    while dy < 47 {
        rect(api, cx, dy, 1, 2, COLOR_FILL);
        dy += 4;
    }

    // Band range ticks directly under axis corners (Y=54)
    let l1 = push_u16_dec(&mut b, 0, udiv32(api, bmin as u32, 100) as u16, 1);
    txt(api, 2, 54, subslice(&b, 0, l1), COLOR_FILL, ALIGN_LEFT);
    let l2 = push_u16_dec(&mut b, 0, udiv32(api, bmax as u32, 100) as u16, 1);
    txt(api, 126, 54, subslice(&b, 0, l2), COLOR_FILL, ALIGN_RIGHT);

    // Native Farad 7px keycap badges (exact y=56 baseline & padding)
    draw_key_badge(api, 2, 56, b"M", b"Scan");
    draw_key_badge(api, 34, 56, b"*#", b"Peak");
    draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
}

fn peak_jump(api: &KrxApiTable, st: &mut FmState, up: bool) {
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let cur_bin = udiv32(api, (st.freq_10khz.saturating_sub(bmin) as u32) << 6, span).min(63) as usize;
    let mut step = 1usize;
    while step < SPEC_BINS {
        let idx = if up { (cur_bin + step) & 63 } else { (cur_bin + 64 - step) & 63 };
        let v = st.spec[idx];
        if v >= 16 && v >= st.spec[idx.saturating_sub(1)] && v >= st.spec[(idx + 1).min(63)] {
            st.freq_10khz = bmin + ((span * (idx as u32)) >> 6) as u16;
            st.need_tune = 1;
            return;
        }
        step += 1;
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    if op as u8 == 1 {
        peak_jump(api, st, st.op_arg != 0);
    } else {
        render(api, st);
    }
    1
}

krx_entry!(entry);
