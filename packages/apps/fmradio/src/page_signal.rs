//! P1 v2 Block 5 (`PAGE_SIGNAL`): Live BK1080 Signal Lab, AFC Discriminator Scope,
//! and ±57 kHz Sideband RDS Sniffer Display with Native Farad Key Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_STEREO, div_rem_10_u16, icon, krx_entry,
    nth_packed_slice,
    util::{copy_bytes, draw_key_badge, draw_key_badge_right, push_u16_dec, subslice},
};
use shared::*;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], c: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, c, align);
}

#[inline(never)]
fn meter(api: &KrxApiTable, y: i16, lbl: &[u8], val: u8, w: u8) {
    let mut b = [0u8; 10];
    let p = copy_bytes(&mut b, 0, lbl);
    let p = push_u16_dec(&mut b, p, val as u16, 2);
    txt(api, 3, y + 5, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    rect(api, 44, y + 4, 80, 1, COLOR_FILL);
    if w > 0 { rect(api, 44, y, w, 4, COLOR_FILL); }
}

fn entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const FmState) };
    api.clear();
    let mut b = [0u8; 24];
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.'; b[p + 1] = b'0' + d1; b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz");
    api.draw_icon(2, 10, icon::MONITOR, COLOR_FILL);
    txt(api, 12, 16, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);

    let fl = st.st.flags;
    let ti = if (fl & TUNER_ST_AFC_RAIL) != 0 { 0 }
        else if (fl & TUNER_ST_STEREO) != 0 { 1 }
        else if (fl & TUNER_ST_PILOT) != 0 { 2 }
        else { 3 };
    let st_lbl = nth_packed_slice(b"Rail\0Stereo\0Pilot\0Mono\0", ti);
    let pw = (st_lbl.len() as u8) * 4 + 4;
    rect(api, 126 - pw as i16, 10, pw, 7, COLOR_FILL);
    txt(api, 124, 15, st_lbl, COLOR_CLEAR, ALIGN_RIGHT);

    let rssi = st.st.rssi.min(75);
    meter(api, 20, b"RSSI ", rssi, (((rssi as u32) * 273) >> 8).min(80) as u8);
    let snr = st.st.snr.min(15);
    meter(api, 28, b"SNR  ", snr, ((snr as u16) * 5 + (snr as u16 >> 2)).min(80) as u8);

    let raw = st.st.dev_raw & 0x0FFF;
    let signed = if (raw & 0x0800) != 0 { (raw as i16) - 4096 } else { raw as i16 };
    let off_px = (signed >> 3).clamp(-40, 40);
    txt(api, 3, 41, b"AFC", COLOR_FILL, ALIGN_LEFT);
    rect(api, 44, 39, 81, 1, COLOR_FILL);
    rect(api, 84, 36, 1, 7, COLOR_FILL);
    rect(api, 83 + off_px, 37, 3, 5, COLOR_FILL);

    if st.rds_on != 0 {
        let mut p = copy_bytes(&mut b, 0, if st.rds_on == 1 { b"+57 " } else { b"-57 " });
        let mut has_ps = false;
        let mut k = 0usize;
        while k < 8 { if st.rds_ps[k] != 0 { has_ps = true; break; } k += 1; }
        if st.rds_pi != 0 || has_ps {
            if st.rds_pi != 0 {
                p = copy_bytes(&mut b, p, b"PI:");
                b[p] = HEX[((st.rds_pi >> 12) & 0xF) as usize];
                b[p + 1] = HEX[((st.rds_pi >> 8) & 0xF) as usize];
                b[p + 2] = HEX[((st.rds_pi >> 4) & 0xF) as usize];
                b[p + 3] = HEX[(st.rds_pi & 0xF) as usize];
                p += 4;
                b[p] = b' '; p += 1;
            }
            if has_ps {
                let mut k = 0usize;
                while k < 8 {
                    b[p] = if st.rds_ps[k] != 0 { st.rds_ps[k] } else { b'.' };
                    p += 1;
                    k += 1;
                }
            } else {
                p = copy_bytes(&mut b, p, b"H");
                p = push_u16_dec(&mut b, p, st.rds_hits as u16, 1);
            }
        } else {
            b[p] = b'S'; p += 1;
            p = push_u16_dec(&mut b, p, st.rds_syms.min(999), 1);
            b[p] = b' '; b[p + 1] = b'H'; p += 2;
            p = push_u16_dec(&mut b, p, st.rds_hits as u16, 1);
            b[p] = b' '; b[p + 1] = b'P'; p += 2;
            p = push_u16_dec(&mut b, p, st.rds_last_v as u16, 1);
        }
        draw_key_badge(api, 2, 46, b"RDS", subslice(&b, 0, p));
    } else {
        draw_key_badge(api, 2, 46, b"RDS", b"Idle (+/-57k)");
    }

    // Native Farad 7px keycap badges (exact y=56 baseline & padding)
    draw_key_badge(api, 2, 56, b"M", if st.rds_on != 0 { b"Stop" } else { b"Sniff" });
    draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
    1
}

krx_entry!(entry);
