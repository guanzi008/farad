//! P1 v2 Block 0 (`PAGE_RENDER`): Flagship FM Radio Vernier Tuner Home Screen.
//! Uses DeltaFW/F4HWN slashed-zero `10x14` digits (true visual centering), balanced flanking
//! mode/volume badges, live discriminator/preset strip, peak-hold VU + SNR/RSSI meters,
//! and smooth spring-animated Vernier dial.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_ST_STEREO, div_rem_10_u16, krx_entry, nth_packed_slice,
    util::subslice,
};
use shared::*;

/// Sleek DeltaFW/F4HWN slashed-zero `10x14` compact digits (`10 cols x 2 pages`, 200 B).
/// Source: `inspo/deltafw/src/ui/font.c:238-250`.
#[rustfmt::skip]
static DIGITS_DELTA: [[u8; 20]; 10] = [
    [0xF8,0xFC,0x06,0x86,0xC6,0xE6,0xF6,0x76,0xFC,0xF8, 0x1F,0x3F,0x77,0x67,0x63,0x61,0x60,0x70,0x3F,0x1F],
    [0x00,0x00,0x18,0x1C,0xFE,0xFE,0x00,0x00,0x00,0x00, 0x00,0x00,0x60,0x60,0x7F,0x7F,0x60,0x60,0x00,0x00],
    [0x18,0x1C,0x86,0x86,0x86,0x86,0x86,0xC6,0xFC,0x78, 0x7E,0x7F,0x63,0x61,0x61,0x61,0x61,0x61,0x60,0x60],
    [0x18,0x1C,0x06,0x06,0x86,0x86,0x86,0xC6,0xFC,0x78, 0x18,0x38,0x70,0x60,0x61,0x61,0x61,0x73,0x3F,0x1E],
    [0x80,0xC0,0xE0,0x70,0x38,0x1C,0xFE,0xFE,0x00,0x00, 0x07,0x07,0x06,0x06,0x06,0x06,0x7F,0x7F,0x06,0x06],
    [0x7E,0x7E,0x66,0x66,0x66,0x66,0x66,0xE6,0xC6,0x86, 0x18,0x38,0x70,0x60,0x60,0x60,0x60,0x70,0x3F,0x1F],
    [0xF8,0xFC,0x86,0x86,0x86,0x86,0x86,0x86,0x1C,0x18, 0x1F,0x3F,0x71,0x61,0x61,0x61,0x61,0x73,0x3F,0x1E],
    [0x06,0x06,0x06,0x06,0x06,0x86,0xC6,0xE6,0x7E,0x3E, 0x00,0x00,0x00,0x00,0x7F,0x7F,0x01,0x00,0x00,0x00],
    [0x78,0xFC,0xC6,0x86,0x86,0x86,0x86,0xC6,0xFC,0x78, 0x1E,0x3F,0x73,0x61,0x61,0x61,0x61,0x73,0x3F,0x1E],
    [0x78,0xFC,0xC6,0x86,0x86,0x86,0x86,0x86,0xFC,0xF8, 0x18,0x38,0x71,0x61,0x61,0x61,0x61,0x71,0x3F,0x1F],
];

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

/// Draw one 10x14 DeltaFW digit from column-major 2-page data using vertical run-length fills.
fn draw_digit(api: &KrxApiTable, x0: i16, y0: i16, g: &[u8; 20]) {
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
        let mut buf = unsafe { core::mem::MaybeUninit::<[u8; 6]>::uninit().assume_init() };
        let mut i = 0usize;
        while i < st.input_len as usize {
            buf[i] = b'0' + st.input_digits[i];
            i += 1;
        }
        buf[i] = b'_';
        txt(api, 64, 22, subslice(&buf, 0, i + 1), ALIGN_CENTER);
        return;
    }
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (q2, d1) = div_rem_10_u16(q1);
    let (q3, d2) = div_rem_10_u16(q2);
    let (d4, d3) = div_rem_10_u16(q3);
    let digs = [d4 as u8, d3, d2, d1, d0];
    let start_i = usize::from(d4 == 0);
    // True visual centering of the hero digits themselves (4 digs = 47px, 5 digs = 58px)!
    let dig_w = ((5 - start_i) as i16) * 11 + 3;
    let mut x = (128 - dig_w) >> 1;
    let mut idx = start_i;
    while idx < 5 {
        if idx == 3 {
            rect(api, x, y + 12, 2, 2, COLOR_FILL);
            x += 4;
        }
        draw_digit(api, x, y, &DIGITS_DELTA[digs[idx] as usize]);
        x += 11;
        idx += 1;
    }
    txt(api, x + 2, y + 14, b"MHz", ALIGN_LEFT);

    // Balanced flanking left badge: ST (underlined when stereo) or MO
    let is_st = (st.st.flags & TUNER_ST_STEREO) != 0;
    txt(api, 3, 18, nth_packed_slice(b"MO\0ST\0", u8::from(is_st)), ALIGN_LEFT);
    rect(api, 3, 19, u8::from(is_st) << 3, 1, COLOR_FILL);

    // Balanced flanking right badge: Sleep timer (Z##) or Volume (V##)
    let mut lb = unsafe { core::mem::MaybeUninit::<[u8; 4]>::uninit().assume_init() };
    let (tag, val) = if st.sleep_min > 0 {
        (b'Z', st.sleep_min as u16)
    } else {
        (b'V', if st.cfg.mute != 0 { 0 } else { st.cfg.volume as u16 })
    };
    let (vq, vr) = div_rem_10_u16(val);
    lb[0] = tag; lb[1] = b'0' + vq as u8; lb[2] = b'0' + vr;
    txt(api, 125, 18, subslice(&lb, 0, 3), ALIGN_RIGHT);
}

fn draw_metrics(api: &KrxApiTable, st: &mut FmState) {
    let mut lb = unsafe { core::mem::MaybeUninit::<[u8; 10]>::uninit().assume_init() };
    let mut p = 0usize;
    let mut pi = 0usize;
    while pi < st.preset_count as usize {
        if st.presets[pi] == st.freq_10khz && st.preset_names[pi][0] != 0 {
            let name = &st.preset_names[pi];
            while p < 8 && name[p] != 0 { lb[p] = name[p]; p += 1; }
            break;
        }
        pi += 1;
    }
    if p == 0 {
        let (rq, rr) = div_rem_10_u16(st.st.rssi as u16);
        let (sq, sr) = div_rem_10_u16(st.st.snr as u16);
        lb[0] = b'0' + rq as u8; lb[1] = b'0' + rr; lb[2] = b' ';
        lb[3] = b'0' + sq as u8; lb[4] = b'0' + sr;
        p = 5;
    }
    txt(api, 3, 33, subslice(&lb, 0, p), ALIGN_LEFT);

    txt(api, 125, 33, nth_packed_slice(b"50u\075u\0RAW\0MON\0", st.audio_prof & 3), ALIGN_RIGHT);

    // Left: 12-seg modulation VU bar (X=3..73, Y=36..41)
    let dev_abs = if (st.st.dev_raw & 0x800) != 0 {
        4096u16.saturating_sub(st.st.dev_raw)
    } else {
        st.st.dev_raw
    };
    let segs = ((dev_abs as u32 * 12) >> 9).min(12) as u8;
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
                    let (q1, d0) = div_rem_10_u16(mhz);
                    let (d2, d1) = div_rem_10_u16(q1);
                    let ml = if d2 > 0 { mb[0] = b'0' + d2 as u8; mb[1] = b'0' + d1; mb[2] = b'0' + d0; 3 }
                             else { mb[0] = b'0' + d1; mb[1] = b'0' + d0; 2 };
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
