//! P1 v2 Block 0 (`PAGE_RENDER`): Flagship FM Radio Vernier Tuner & Band-Scaled Auto-Scan UI.
//! Uses exact Terminus `gFontBigDigitsCompact` (`10x14` from Olafi/F4HWN/DeltaFW), clean
//! dual-meter telemetry strip, balanced Vernier dial, and animated band-width auto-scan card.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10_u16, krx_entry, nth_packed_slice,
    util::{push_u16_dec, subslice},
};
use shared::*;

/// Exact Terminus `gFontBigDigitsCompact[0]` (`10 cols x 2 pages`, column-major, 200 B).
/// Source: `inspo/uvk10pro-Olafi-firmware/App/font.c:414-423`.
#[rustfmt::skip]
static DIGITS_TERM: [[u8; 20]; 10] = [
    [0xFC,0xFE,0xFE,0x06,0x06,0x06,0x06,0xFE,0xFE,0xFC, 0x3F,0x7F,0x7F,0x60,0x60,0x60,0x60,0x7F,0x7F,0x3F],
    [0x00,0x00,0x18,0x1C,0xFE,0xFE,0xFE,0x00,0x00,0x00, 0x00,0x00,0x60,0x60,0x7F,0x7F,0x7F,0x60,0x60,0x00],
    [0x1C,0x1E,0x1E,0x06,0x06,0x06,0x86,0xFE,0xFE,0x7C, 0x60,0x70,0x78,0x7C,0x6E,0x67,0x63,0x61,0x60,0x60],
    [0x0C,0x0E,0x0E,0x86,0x86,0x86,0x86,0xFE,0xFE,0x7C, 0x30,0x70,0x70,0x61,0x61,0x61,0x61,0x7F,0x7F,0x3E],
    [0x80,0xC0,0xE0,0x70,0x38,0x1C,0x0E,0xFE,0xFE,0xFE, 0x0F,0x0F,0x0F,0x0C,0x0C,0x0C,0x0C,0x7F,0x7F,0x7F],
    [0xFE,0xFE,0xFE,0xC6,0xC6,0xC6,0xC6,0xC6,0xC6,0x86, 0x30,0x70,0x70,0x60,0x60,0x60,0x60,0x7F,0x7F,0x3F],
    [0xF8,0xFC,0xFE,0xC6,0xC6,0xC6,0xC6,0xC6,0xC6,0x80, 0x3F,0x7F,0x7F,0x60,0x60,0x60,0x60,0x7F,0x7F,0x3F],
    [0x0E,0x0E,0x0E,0x06,0x06,0x86,0xE6,0xFE,0x7E,0x1E, 0x00,0x00,0x00,0x00,0x7C,0x7F,0x7F,0x03,0x00,0x00],
    [0x7C,0xFE,0xFE,0x86,0x86,0x86,0x86,0xFE,0xFE,0x7C, 0x3F,0x7F,0x7F,0x61,0x61,0x61,0x61,0x7F,0x7F,0x3F],
    [0xFC,0xFE,0xFE,0x06,0x06,0x06,0x06,0xFE,0xFE,0xFC, 0x01,0x63,0x63,0x63,0x63,0x63,0x63,0x7F,0x3F,0x1F],
];

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

/// Draw one 10x14 Terminus digit from column-major 2-page data using vertical run-length fills.
fn draw_term_digit(api: &KrxApiTable, x0: i16, y0: i16, g: &[u8; 20]) {
    let mut cx = 0usize;
    while cx < 10 {
        let mut bits = (((g[cx] as u16) | ((g[10 + cx] as u16) << 8)) >> 1) & 0x3FFF;
        let mut r = 0u8;
        while bits != 0 {
            if (bits & 1) != 0 {
                let start = r;
                while (bits & 1) != 0 { bits >>= 1; r += 1; }
                rect(api, x0 + cx as i16, y0 + start as i16, 1, r - start, COLOR_FILL);
            } else {
                bits >>= 1;
                r += 1;
            }
        }
        cx += 1;
    }
}

fn draw_big_freq(api: &KrxApiTable, st: &FmState) {
    let y = 12i16;
    if st.input_len > 0 {
        let mut buf = [b'_'; 6];
        let mut i = 0usize;
        while i < st.input_len as usize {
            buf[i] = b'0' + st.input_digits[i];
            i += 1;
        }
        txt(api, 64, 22, subslice(&buf, 0, i + 1), ALIGN_CENTER);
        return;
    }
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (q2, d1) = div_rem_10_u16(q1);
    let (q3, d2) = div_rem_10_u16(q2);
    let (d4, d3) = div_rem_10_u16(q3);
    let digs = [d4 as u8, d3, d2, d1, d0];
    let start_i = usize::from(d4 == 0);
    let total_w = ((5 - start_i) as i16) * 11 + 19;
    let mut x = (128 - total_w) >> 1;
    let mut idx = start_i;
    while idx < 5 {
        if idx == 3 {
            rect(api, x, y + 12, 2, 2, COLOR_FILL);
            x += 4;
        }
        draw_term_digit(api, x, y, &DIGITS_TERM[digs[idx] as usize]);
        x += 11;
        idx += 1;
    }
    txt(api, x + 1, y + 14, b"MHz", ALIGN_LEFT);
}

fn draw_metrics(api: &KrxApiTable, st: &mut FmState) {
    let mut lb = unsafe { core::mem::MaybeUninit::<[u8; 12]>::uninit().assume_init() };
    let mut p = 0usize;
    if st.mr_mode != 0 && (st.mr_idx as usize) < st.preset_count as usize && st.preset_names[st.mr_idx as usize][0] != 0 {
        let name = &st.preset_names[st.mr_idx as usize];
        while p < 8 && name[p] != 0 { lb[p] = name[p]; p += 1; }
    } else {
        let (rq, rr) = div_rem_10_u16(st.st.rssi as u16);
        let (sq, sr) = div_rem_10_u16(st.st.snr as u16);
        lb[0] = b'0' + rq as u8;
        lb[1] = b'0' + rr;
        lb[2] = b' ';
        lb[3] = b'0' + sq as u8;
        lb[4] = b'0' + sr;
        p = 5;
    }
    txt(api, 3, 33, subslice(&lb, 0, p), ALIGN_LEFT);

    if st.cfg.mute != 0 {
        txt(api, 125, 33, b"MUTE", ALIGN_RIGHT);
    } else {
        let (vq, vr) = div_rem_10_u16(st.cfg.volume as u16);
        lb[0] = b'V'; lb[1] = b'0' + vq as u8; lb[2] = b'0' + vr;
        txt(api, 125, 33, subslice(&lb, 0, 3), ALIGN_RIGHT);
    }
    if st.sleep_min > 0 {
        let (zq, zr) = div_rem_10_u16(st.sleep_min as u16);
        lb[0] = b'Z'; lb[1] = b'0' + zq as u8; lb[2] = b'0' + zr;
        txt(api, 125, 17, subslice(&lb, 0, 3), ALIGN_RIGHT);
    }

    // Left: 12-seg uniform modulation VU bar (X=3..73, Y=36..41)
    static TH4: [u8; 12] = [2, 5, 10, 17, 26, 38, 52, 70, 94, 125, 165, 220];
    let dev_abs = if (st.st.dev_raw & 0x800) != 0 {
        4096u16.saturating_sub(st.st.dev_raw)
    } else {
        st.st.dev_raw
    };
    let khz4 = ((dev_abs as u32 * 151) >> 12).min(255) as u8;
    let mut segs = 0u8;
    while (segs as usize) < 12 && khz4 >= TH4[segs as usize] { segs += 1; }
    if segs > st.vu_peak { st.vu_peak = segs; st.vu_hold = 10; }
    else if st.vu_hold > 0 { st.vu_hold -= 1; }
    else if st.vu_peak > 0 { st.vu_peak -= 1; }

    let mut i = 0u8;
    while i < 12 {
        let lit = i < segs || i + 1 == st.vu_peak;
        rect(api, 3 + (i as i16) * 6, if lit { 36 } else { 40 }, 4, if lit { 5 } else { 1 }, COLOR_FILL);
        i += 1;
    }

    // Right: paired compact SNR (top) & RSSI (bottom) micro-bars (X=81..125)
    let snr_w = ((st.st.snr as u8).min(15) * 3).min(44);
    let rssi_w = (((st.st.rssi as u32).min(64) * 44) >> 6) as u8;
    rect(api, 125 - snr_w as i16, 36, snr_w, 2, COLOR_FILL);
    rect(api, 125 - rssi_w as i16, 39, rssi_w, 2, COLOR_FILL);
}

fn draw_vernier_dial(api: &KrxApiTable, st: &FmState) {
    const Y_RAIL: i16 = 49;
    let (bmin, bmax) = band_lim(st.cfg.band);
    let (min_100k, _) = div_rem_10_u16(bmin);
    let (max_100k, _) = div_rem_10_u16(bmax);

    let z_sh = u8::from(st.cfg.step_10khz <= 10) + u8::from(st.cfg.step_10khz <= 5);
    let cur_10k_x16 = st.disp_freq_x16;
    let (cur_100k_u, _) = div_rem_10_u16((cur_10k_x16 >> 4).max(0) as u16);
    let cur_100k = cur_100k_u as i32;
    let frac_px = (((cur_10k_x16 - cur_100k * 160) << z_sh) * 410) >> 16;

    rect(api, 2, Y_RAIL, 124, 1, COLOR_FILL);

    // Preset pips above rail (favorites stand 1px taller)
    let mut pi = 0usize;
    while pi < st.preset_count as usize {
        let d16 = ((st.presets[pi] as i32) << 4) - cur_10k_x16;
        let px = 64 + (((d16 << z_sh) * 410) >> 16);
        if px >= 4 && px <= 123 {
            let h = 2 + ((st.preset_flags[pi] >> 1) & 1);
            rect(api, px as i16 - 1, Y_RAIL - 1 - h as i16, 3, h, COLOR_FILL);
        }
        pi += 1;
    }

    let half = (62i32 >> z_sh) + 2;
    let mut f = (cur_100k - half).max(min_100k as i32);
    let end_f = (cur_100k + half).min(max_100k as i32);
    let mut mb = unsafe { core::mem::MaybeUninit::<[u8; 4]>::uninit().assume_init() };
    while f <= end_f {
        let x = 64 + ((f - cur_100k) << z_sh) - frac_px;
        if x >= 2 && x <= 125 {
            let (mhz, rem10) = div_rem_10_u16(f as u16);
            if rem10 == 0 {
                rect(api, x as i16, Y_RAIL, 1, 6, COLOR_FILL);
                if z_sh < 2 || (mhz & 1) == 0 {
                    let ml = push_u16_dec(&mut mb, 0, mhz, 1);
                    let w = (ml as i16) << 2;
                    let lx = (x as i16 - (w >> 1)).clamp(2, 125 - w);
                    rect(api, lx - 1, Y_RAIL + 7, (w + 2) as u8, 6, COLOR_CLEAR);
                    txt(api, lx, Y_RAIL + 13, subslice(&mb, 0, ml), ALIGN_LEFT);
                }
            } else if rem10 == 5 && z_sh >= 1 {
                rect(api, x as i16, Y_RAIL, 1, 4, COLOR_FILL);
            } else if z_sh >= 1 || (rem10 & 1) == 0 {
                rect(api, x as i16, Y_RAIL, 1, 2, COLOR_FILL);
            }
        }
        f += 1;
    }

    rect(api, 63, Y_RAIL - 4, 3, 2, COLOR_FILL);
    rect(api, 64, Y_RAIL - 2, 1, 16, COLOR_FILL);
}

fn entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    api.clear();
    if st.has_drv == 0 {
        txt(api, 64, 30, nth_packed_slice(b"No BK1080\0Loading FM...\0", u8::from(st.drv_wait > 0)), ALIGN_CENTER);
    } else {
        draw_big_freq(api, st);
        draw_metrics(api, st);
        draw_vernier_dial(api, st);
    }
    1
}

krx_entry!(entry);
