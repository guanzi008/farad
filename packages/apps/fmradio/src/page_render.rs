//! P1 v2 Block 0 (`PAGE_RENDER`): Icon-First Flagship FM Radio Vernier Tuner Home Screen.
//! Streams exact DeltaFW Matoz `11x12` big digits directly from KRX `SEC_ASSETS` (0 B font data
//! in code window, 0 B persistent RAM), with true visual centering, crisp Farad 8x8 icons,
//! human-readable labels, peak-hold VU + signal bars, and spring-animated Vernier dial.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_ST_STEREO, div_rem_10_u16, icon, krx_entry, nth_packed_slice,
    util::subslice,
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn bmp8(api: &KrxApiTable, x: i16, y: i16, b: &[u8; 8]) {
    api.draw_bitmap(x, y, 8, 8, b);
}

fn draw_big_freq(api: &KrxApiTable, st: &FmState) {
    let y = 12i16;
    let entering = st.input_len > 0;
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (q2, d1) = div_rem_10_u16(q1);
    let (q3, d2) = div_rem_10_u16(q2);
    let (d4, d3) = div_rem_10_u16(q3);
    let digs = [d4 as u8, d3, d2, d1, d0];
    let start_i = usize::from(if entering { st.input_digits[0] } else { digs[0] } == 0);

    // Exact visual centering of the DeltaFW Matoz 11x12 hero digits (4 digs = 51px, 5 digs = 63px)
    let dig_w = ((5 - start_i) as i16) * 12 + 3;
    let mut x = (128 - dig_w) >> 1;
    let mut glyph = [0u8; 24];
    let mut idx = start_i;
    while idx < 5 {
        if idx == 3 {
            rect(api, x, y + 10, 2, 2, COLOR_FILL);
            x += 4;
        }
        if !entering || idx < st.input_len as usize {
            let d = if entering { st.input_digits[idx] } else { digs[idx] };
            if st.font_off != 0
                && api.read_file_at(PKG_PATH, st.font_off as u32 + (d as u32) * 24, &mut glyph) == 24
            {
                api.draw_bitmap(x, y, 11, 12, &glyph);
            }
        } else if idx == st.input_len as usize && (st.tick_div & 4) == 0 {
            rect(api, x + 1, y + 10, 9, 2, COLOR_FILL);
        }
        x += 12;
        idx += 1;
    }
    txt(api, x + 2, y + 12, b"MHz", ALIGN_LEFT);

    // Left: interlocking Stereo OO rings ONLY when Stereo locked (zero duplicate speaker!)
    if (st.st.flags & TUNER_ST_STEREO) != 0 {
        bmp8(api, 3, 14, &STEREO_8X8);
    }
    // Right: single Speaker / Muted indicator
    api.draw_icon(117, 14, if st.cfg.mute != 0 { icon::NO_LISTEN } else { icon::SPEAKER }, COLOR_FILL);
}

/// Crisp 8x8 filled 5-point star (favorite), hollow outline star (saved), and interlocking stereo rings.
static STAR_FULL_8X8: [u8; 8] = [0x18, 0x18, 0xFF, 0x7E, 0x3C, 0x66, 0x42, 0x00];
static STAR_OUTLINE_8X8: [u8; 8] = [0x18, 0x24, 0xE7, 0x42, 0x24, 0x5A, 0x42, 0x00];
static STEREO_8X8: [u8; 8] = [0x00, 0x66, 0x99, 0x99, 0x99, 0x66, 0x00, 0x00];

fn draw_metrics(api: &KrxApiTable, st: &mut FmState) {
    let mut lb = unsafe { core::mem::MaybeUninit::<[u8; 12]>::uninit().assume_init() };
    let mut p = 0usize;
    let mut saved = false;
    let mut fav = false;
    let mut pi = 0usize;
    while pi < st.preset_count as usize {
        if st.presets[pi] == st.freq_10khz {
            saved = true;
            fav = (st.preset_flags[pi] & PF_FAVORITE) != 0;
            let name = &st.preset_names[pi];
            while p < 8 && name[p] != 0 { lb[p] = name[p]; p += 1; }
            break;
        }
        pi += 1;
    }
    let tx = if saved {
        bmp8(api, 2, 26, if fav { &STAR_FULL_8X8 } else { &STAR_OUTLINE_8X8 });
        12
    } else {
        3
    };
    if p == 0 {
        let (rq, rr) = div_rem_10_u16(st.st.rssi as u16);
        lb[0] = b'0' + rq as u8;
        lb[1] = b'0' + rr;
        lb[2] = b' ';
        lb[3] = b'd';
        lb[4] = b'B';
        p = 5;
    }
    txt(api, tx, 33, subslice(&lb, 0, p), ALIGN_LEFT);

    // Right status: Sleep timer with ROM moon icon, Muted, Stereo, or Mono
    if st.sleep_min > 0 {
        let (zq, zr) = div_rem_10_u16(st.sleep_min as u16);
        lb[0] = b'0' + zq as u8; lb[1] = b'0' + zr; lb[2] = b'm';
        api.draw_icon(102, 26, icon::MOON, COLOR_FILL);
        txt(api, 125, 33, subslice(&lb, 0, 3), ALIGN_RIGHT);
    } else {
        let idx = if st.cfg.mute != 0 { 0 }
            else if (st.st.flags & TUNER_ST_STEREO) != 0 { 1 }
            else { 2 };
        txt(api, 125, 33, nth_packed_slice(b"Muted\0Stereo\0Mono\0", idx), ALIGN_RIGHT);
    }

    // Left: 12-seg animated peak-hold modulation VU meter (X=3..73, Y=36..41)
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

    // Right: paired compact SNR (top) & RSSI (bottom) bars (X=81..125)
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
        txt(api, 64, 30, b"Loading FM...", ALIGN_CENTER);
    } else {
        draw_big_freq(api, st);
        draw_metrics(api, st);
        draw_vernier_dial(api, st);
    }
    1
}

krx_entry!(entry);
