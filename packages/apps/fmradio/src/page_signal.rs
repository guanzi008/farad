//! P1 v2 Block 5 (`PAGE_SIGNAL`): Live BK1080 Signal Lab & AFC Discriminator Scope.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_STEREO, div_rem_10_u16, icon, krx_entry,
    nth_packed_slice,
    util::{copy_bytes, push_u16_dec, subslice},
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

fn entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const FmState) };
    api.clear();
    let mut b = [0u8; 20];
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.';
    b[p + 1] = b'0' + d1;
    b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz");
    api.draw_icon(2, 11, icon::EYE, COLOR_FILL);
    txt(api, 12, 17, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);

    let fl = st.st.flags;
    let ti = if (fl & TUNER_ST_AFC_RAIL) != 0 { 0 }
        else if (fl & TUNER_ST_STEREO) != 0 { 1 }
        else if (fl & TUNER_ST_PILOT) != 0 { 2 }
        else { 3 };
    rect(api, 95, 11, 30, 7, COLOR_FILL);
    txt(api, 123, 17, nth_packed_slice(b"Rail\0Stereo\0Pilot\0Mono\0", ti), COLOR_CLEAR, ALIGN_RIGHT);

    let rssi = st.st.rssi.min(75);
    let p = copy_bytes(&mut b, 0, b"RSSI ");
    let p = push_u16_dec(&mut b, p, rssi as u16, 2);
    txt(api, 3, 27, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    let rw = (((rssi as u32) * 273) >> 8).min(80) as u8;
    rect(api, 44, 26, 80, 1, COLOR_FILL);
    if rw > 0 { rect(api, 44, 22, rw, 4, COLOR_FILL); }

    let snr = st.st.snr.min(15);
    let p = copy_bytes(&mut b, 0, b"SNR  ");
    let p = push_u16_dec(&mut b, p, snr as u16, 2);
    txt(api, 3, 37, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    let sw = ((snr as u16) * 5 + (snr as u16 >> 2)).min(80) as u8;
    rect(api, 44, 36, 80, 1, COLOR_FILL);
    if sw > 0 { rect(api, 44, 32, sw, 4, COLOR_FILL); }

    // Carrier Centering Discriminator (FREQD[11:0] signed 12-bit, 148 Hz/LSB)
    let raw = st.st.dev_raw & 0x0FFF;
    let signed = if (raw & 0x0800) != 0 { (raw as i16) - 4096 } else { raw as i16 };
    let off_px = (signed >> 3).clamp(-40, 40);
    txt(api, 3, 48, b"Center", COLOR_FILL, ALIGN_LEFT);
    rect(api, 44, 46, 81, 1, COLOR_FILL);
    rect(api, 84, 42, 1, 9, COLOR_FILL);
    rect(api, 83 + off_px, 43, 3, 7, COLOR_FILL);

    txt(api, 64, 61, b"F: Next View   EXIT: Back", COLOR_FILL, ALIGN_CENTER);
    1
}

krx_entry!(entry);
