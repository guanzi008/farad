//! P1 v2 Block 5 (`PAGE_SIGNAL`): Live BK1080 Signal Lab, AFC Discriminator Scope,
//! and ±57 kHz Sideband RDS Sniffer Display with Native Rounded Farad Pills & Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op,
    TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_STEREO, div_rem_10_u16, icon, krx_entry,
    nth_packed_slice, sub,
    util::{copy_bytes, push_u16_dec, subslice},
};
use shared::*;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn pill_bg(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    rect(api, x, y, w, h, COLOR_FILL);
    let a1 = ((x as u16) as usize) | (((y as u16) as usize) << 16);
    let a2 = (w as usize) | ((h as usize) << 16);
    let _ = api.call_op(Op::GfxDraw, sub::gfx_draw::CLR_CORNER as usize, a1, a2);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], c: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, c, align);
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, key: &[u8], lbl: &[u8]) {
    let kw = (key.len() as u8) * 4 + 5;
    pill_bg(api, x, y, kw, 9);
    txt(api, x + 3, y + 7, key, COLOR_CLEAR, ALIGN_LEFT);
    txt(api, x + kw as i16 + 3, y + 7, lbl, COLOR_FILL, ALIGN_LEFT);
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
    let pw = (st_lbl.len() as u8) * 4 + 5;
    pill_bg(api, 126 - pw as i16, 9, pw, 9);
    txt(api, 123, 16, st_lbl, COLOR_CLEAR, ALIGN_RIGHT);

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
        let mut p = copy_bytes(&mut b, 0, if st.rds_on == 1 { b"+57k " } else { b"-57k " });
        if st.rds_pi != 0 {
            p = copy_bytes(&mut b, p, b"PI:");
            b[p] = HEX[((st.rds_pi >> 12) & 0xF) as usize];
            b[p + 1] = HEX[((st.rds_pi >> 8) & 0xF) as usize];
            b[p + 2] = HEX[((st.rds_pi >> 4) & 0xF) as usize];
            b[p + 3] = HEX[(st.rds_pi & 0xF) as usize];
            p += 4;
            if st.rds_ps[0] != 0 {
                b[p] = b' ';
                p += 1;
                let mut k = 0usize;
                while k < 8 && st.rds_ps[k] != 0 { b[p] = st.rds_ps[k]; p += 1; k += 1; }
            }
        } else {
            p = copy_bytes(&mut b, p, if signed.abs() <= 180 { b"Quiet" } else { b"Audio" });
        }
        badge(api, 3, 44, b"RDS", subslice(&b, 0, p));
    } else {
        badge(api, 3, 44, b"RDS", b"Idle (+/-57k)");
    }

    badge(api, 3, 54, b"M", if st.rds_on != 0 { b"Stop" } else { b"Sniff" });
    badge(api, 72, 54, b"EXIT", b"Back");
    1
}

krx_entry!(entry);
