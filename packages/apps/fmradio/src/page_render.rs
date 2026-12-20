//! P1 v2 Block 0 (`PAGE_RENDER`): 3-View Flagship FM Radio UI:
//! - View 0: 8x13 Big Digital Frequency, Preset Name / Sleep Badge, 14-seg Log VU + SNR/RSSI,
//!           and Smooth Spring-Animated Vernier Dial with Favorite/Preset Pips.
//! - View 1: 64-Bin Silent-Swept Band Spectrum Analyzer with Live Tuning Cursor.
//! - View 2: Scrollable Preset Station Manager List (`CH01..CH20` with Favorite & RSSI).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10_u16, krx_entry, nth_packed_slice,
    util::{copy_bytes, push_u16_dec, subslice},
};
use shared::*;

/// Compact 8x13 bold 7-segment-style digits (130 B total, 1 byte/row, MSB-first).
#[rustfmt::skip]
static DIGITS_8X13: [[u8; 13]; 10] = [
    [0x3C,0x7E,0x66,0x66,0x66,0x66,0x66,0x66,0x66,0x66,0x66,0x7E,0x3C], // 0
    [0x18,0x38,0x78,0x18,0x18,0x18,0x18,0x18,0x18,0x18,0x18,0x7E,0x7E], // 1
    [0x3C,0x7E,0x66,0x06,0x06,0x0C,0x18,0x30,0x60,0x60,0x60,0x7E,0x7E], // 2
    [0x3C,0x7E,0x66,0x06,0x06,0x1C,0x1C,0x06,0x06,0x06,0x66,0x7E,0x3C], // 3
    [0x0C,0x1C,0x3C,0x6C,0x6C,0x6C,0x7E,0x7E,0x0C,0x0C,0x0C,0x0C,0x0C], // 4
    [0x7E,0x7E,0x60,0x60,0x60,0x7C,0x7E,0x06,0x06,0x06,0x66,0x7E,0x3C], // 5
    [0x3C,0x7E,0x60,0x60,0x60,0x7C,0x7E,0x66,0x66,0x66,0x66,0x7E,0x3C], // 6
    [0x7E,0x7E,0x06,0x06,0x0C,0x0C,0x18,0x18,0x18,0x30,0x30,0x30,0x30], // 7
    [0x3C,0x7E,0x66,0x66,0x66,0x3C,0x3C,0x66,0x66,0x66,0x66,0x7E,0x3C], // 8
    [0x3C,0x7E,0x66,0x66,0x66,0x66,0x7E,0x3E,0x06,0x06,0x06,0x7E,0x3C], // 9
];

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

fn draw_big_freq(api: &KrxApiTable, st: &FmState) {
    let y = 11i16;
    if st.input_len > 0 {
        let mut buf = [b'_'; 6];
        let mut i = 0usize;
        while i < st.input_len as usize {
            buf[i] = b'0' + st.input_digits[i];
            i += 1;
        }
        txt(api, 64, 21, subslice(&buf, 0, i + 1), ALIGN_CENTER);
        return;
    }
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (q2, d1) = div_rem_10_u16(q1);
    let (q3, d2) = div_rem_10_u16(q2);
    let (d4, d3) = div_rem_10_u16(q3);
    let digs = [d4 as u8, d3, d2, d1, d0];
    let start_i = usize::from(d4 == 0);
    let total_w = ((5 - start_i) as i16) * 10 + 20;
    let mut x = (128 - total_w) >> 1;
    let mut idx = start_i;
    while idx < 5 {
        if idx == 3 {
            rect(api, x, y + 11, 2, 2, COLOR_FILL);
            x += 4;
        }
        api.draw_bitmap(x, y, 8, 13, &DIGITS_8X13[digs[idx] as usize]);
        x += 10;
        idx += 1;
    }
    txt(api, x + 1, y + 12, b"MHz", ALIGN_LEFT);
}

fn draw_metrics(api: &KrxApiTable, st: &mut FmState) {
    let mut lb = unsafe { core::mem::MaybeUninit::<[u8; 22]>::uninit().assume_init() };
    let mut p = 0usize;
    if st.mr_mode != 0 && (st.mr_idx as usize) < st.preset_count as usize && st.preset_names[st.mr_idx as usize][0] != 0 {
        let name = &st.preset_names[st.mr_idx as usize];
        while p < 8 && name[p] != 0 { lb[p] = name[p]; p += 1; }
    } else {
        p = push_u16_dec(&mut lb, 0, st.st.rssi as u16, 2);
        p = copy_bytes(&mut lb, p, b"uV ");
        p = push_u16_dec(&mut lb, p, st.st.snr as u16, 2);
        p = copy_bytes(&mut lb, p, nth_packed_slice(b"dB Q\0dB L\0", u8::from(st.poll_mode != 0)));
    }
    txt(api, 2, 30, subslice(&lb, 0, p), ALIGN_LEFT);

    let rp = copy_bytes(&mut lb, 0, nth_packed_slice(b"50uV\075uV\0RAWV\0BASV\0", st.audio_prof));
    let rp = push_u16_dec(&mut lb, rp, st.cfg.volume as u16, 1);
    txt(api, 126, 30, subslice(&lb, 0, rp), ALIGN_RIGHT);
    if st.sleep_min > 0 {
        lb[0] = b'Z';
        let zp = push_u16_dec(&mut lb, 1, st.sleep_min as u16, 1);
        txt(api, 126, 16, subslice(&lb, 0, zp), ALIGN_RIGHT);
    }

    static WIDTHS: [u8; 14] = [7, 6, 5, 5, 4, 4, 4, 3, 3, 3, 3, 2, 2, 2];
    static TH4: [u8; 14] = [1, 3, 7, 11, 17, 24, 33, 43, 56, 73, 95, 125, 165, 220];
    let dev_abs = if (st.st.dev_raw & 0x800) != 0 {
        4096u16.saturating_sub(st.st.dev_raw)
    } else {
        st.st.dev_raw
    };
    let khz4 = ((dev_abs as u32 * 151) >> 12).min(255) as u8;
    let mut segs = 0u8;
    while (segs as usize) < 14 && khz4 >= TH4[segs as usize] { segs += 1; }
    if segs > st.vu_peak { st.vu_peak = segs; st.vu_hold = 10; }
    else if st.vu_hold > 0 { st.vu_hold -= 1; }
    else if st.vu_peak > 0 { st.vu_peak -= 1; }

    let mut x = 2i16;
    let mut i = 0u8;
    while i < 14 {
        let w = WIDTHS[i as usize];
        let lit = i < segs || i + 1 == st.vu_peak;
        rect(api, x, if lit { 33 } else { 37 }, w, if lit { 5 } else { 1 }, COLOR_FILL);
        x += w as i16 + 1;
        i += 1;
    }

    let snr_c = (st.st.snr as u32).min(15);
    let snr_w = ((snr_c * snr_c * 11_650) >> 16) as u8;
    rect(api, 126 - snr_w as i16, 33, snr_w, 2, COLOR_FILL);
    let rssi_c = (st.st.rssi as u32).min(64);
    let rssi_w = ((rssi_c * rssi_c * 40) >> 12) as u8;
    rect(api, 126 - rssi_w as i16, 36, rssi_w, 2, COLOR_FILL);
}

fn draw_vernier_dial(api: &KrxApiTable, st: &FmState) {
    const Y_RAIL: i16 = 45;
    let (bmin, bmax) = band_lim(st.cfg.band);
    let (min_100k, _) = div_rem_10_u16(bmin);
    let (max_100k, _) = div_rem_10_u16(bmax);

    let z_sh: u8 = if st.cfg.step_10khz >= 20 { 0 } else if st.cfg.step_10khz <= 5 { 2 } else { 1 };
    let cur_10k_x16 = st.disp_freq_x16;
    let (cur_100k_u, _) = div_rem_10_u16((cur_10k_x16 >> 4).max(0) as u16);
    let cur_100k = cur_100k_u as i32;
    let frac_px = (((cur_10k_x16 - cur_100k * 160) << z_sh) * 410) >> 16;

    rect(api, 0, Y_RAIL, 128, 1, COLOR_FILL);

    // Preset pips above rail (favorite stations stand 1px taller!)
    let mut pi = 0usize;
    while pi < st.preset_count as usize {
        let d16 = ((st.presets[pi] as i32) << 4) - cur_10k_x16;
        let px = 64 + (((d16 << z_sh) * 410) >> 16);
        if px >= 2 && px <= 125 {
            let h = 2 + ((st.preset_flags[pi] >> 1) & 1);
            rect(api, px as i16 - 1, Y_RAIL - 1 - h as i16, 3, h, COLOR_FILL);
        }
        pi += 1;
    }

    let half = (64i32 >> z_sh) + 2;
    let mut f = (cur_100k - half).max(min_100k as i32);
    let end_f = (cur_100k + half).min(max_100k as i32);
    let mut mb = unsafe { core::mem::MaybeUninit::<[u8; 4]>::uninit().assume_init() };
    while f <= end_f {
        let x = 64 + ((f - cur_100k) << z_sh) - frac_px;
        if x >= 0 && x <= 127 {
            let (mhz, rem10) = div_rem_10_u16(f as u16);
            if rem10 == 0 {
                rect(api, x as i16, Y_RAIL, 1, 6, COLOR_FILL);
                if z_sh < 2 || (mhz & 1) == 0 {
                    let ml = push_u16_dec(&mut mb, 0, mhz, 1);
                    let w = (ml as i16) << 2;
                    let lx = (x as i16 - (w >> 1)).clamp(0, 127 - w);
                    rect(api, lx - 1, Y_RAIL + 8, (w + 2) as u8, 7, COLOR_CLEAR);
                    txt(api, lx, Y_RAIL + 14, subslice(&mb, 0, ml), ALIGN_LEFT);
                }
            } else if rem10 == 5 && z_sh >= 1 {
                rect(api, x as i16, Y_RAIL, 1, 4, COLOR_FILL);
            } else if z_sh >= 1 || (rem10 & 1) == 0 {
                rect(api, x as i16, Y_RAIL, 1, 2, COLOR_FILL);
            }
        }
        f += 1;
    }

    rect(api, 62, Y_RAIL - 5, 5, 1, COLOR_FILL);
    rect(api, 63, Y_RAIL - 4, 3, 1, COLOR_FILL);
    rect(api, 64, Y_RAIL - 3, 1, 20, COLOR_FILL);
}

fn entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    api.clear();
    if st.has_drv == 0 {
        txt(api, 64, 28, b"No BK1080", ALIGN_CENTER);
    } else {
        draw_big_freq(api, st);
        draw_metrics(api, st);
        draw_vernier_dial(api, st);
    }
    1
}

krx_entry!(entry);
