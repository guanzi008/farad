//! P1 v2 Block 4 (`PAGE_CTRL`): Driver bind with descriptive errors, sleep timer tick,
//! band-scaled animated auto-scan card, and live BK1080 Signal Lab / Discriminator Scope.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_STEREO, TUNER_OP_OPEN, TUNER_OP_SET_CFG,
    div_rem_10_u16, krx_entry, nth_packed_slice,
    util::{copy_bytes, push_u16_dec, subslice, udiv32},
};
use shared::*;

fn bind_driver(api: &KrxApiTable, st: &mut FmState) {
    st.drv_wait = 0;
    let err: u8 = if !TUNER.available(api) {
        0
    } else {
        let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
        match TUNER.call(api, TUNER_OP_OPEN, core::ptr::null()) {
            Some(0) => {
                st.has_drv = 1;
                st.disp_freq_x16 = (st.freq_10khz as i32) << 4;
                st.need_tune = 1;
                return;
            }
            Some(1) => 1,
            _ => 2,
        }
    };
    api.show_toast(
        nth_packed_slice(b"No BK1080 Drv\0BK1080 No ACK\0FM Open Err\0", err),
        2000,
    );
    let _ = api.launch_pkg_arg(b"", 0);
}

fn sleep_tick(st: &mut FmState) -> u32 {
    if st.sleep_min == 0 {
        return 0;
    }
    st.sleep_sub += 1;
    if st.sleep_sub >= 1200 {
        st.sleep_sub = 0;
        st.sleep_min -= 1;
        if st.sleep_min == 0 {
            st.cfg.mute = 1;
            st.need_cfg = 1;
        }
        return 1;
    }
    0
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], c: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, c, align);
}

#[inline(never)]
fn fmt_freq(b: &mut [u8], f: u16) -> usize {
    let (q1, d0) = div_rem_10_u16(f);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(b, 0, mhz, 1);
    b[p] = b'.';
    b[p + 1] = b'0' + d1;
    b[p + 2] = b'0' + d0;
    copy_bytes(b, p + 3, b" MHz")
}

fn draw_autoscan(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let mut b = [0u8; 18];
    let p = fmt_freq(&mut b, st.scan_cur);
    txt(api, 64, 21, subslice(&b, 0, p), COLOR_FILL, ALIGN_CENTER);

    rect(api, 6, 31, 116, 1, COLOR_FILL);
    rect(api, 6, 40, 116, 1, COLOR_FILL);
    rect(api, 6, 31, 1, 10, COLOR_FILL);
    rect(api, 121, 31, 1, 10, COLOR_FILL);

    let prog = udiv32(api, (st.scan_cur.saturating_sub(bmin) as u32) * 114, span).min(114) as u8;
    if prog > 0 {
        rect(api, 7, 33, prog, 6, COLOR_FILL);
    }
    let mut i = 0usize;
    while i < st.preset_count as usize {
        let px = udiv32(api, (st.presets[i].saturating_sub(bmin) as u32) * 114, span).min(113) as i16;
        rect(api, 7 + px, 27, 1, 3, COLOR_FILL);
        i += 1;
    }

    let (mn, _) = div_rem_10_u16(bmin);
    let (mn_m, _) = div_rem_10_u16(mn);
    let (mx, _) = div_rem_10_u16(bmax);
    let (mx_m, _) = div_rem_10_u16(mx);
    let l1 = push_u16_dec(&mut b, 0, mn_m, 1);
    txt(api, 6, 50, subslice(&b, 0, l1), COLOR_FILL, ALIGN_LEFT);
    let l2 = push_u16_dec(&mut b, 0, mx_m, 1);
    txt(api, 122, 50, subslice(&b, 0, l2), COLOR_FILL, ALIGN_RIGHT);

    let p = copy_bytes(&mut b, 0, b"SCAN ");
    let p = push_u16_dec(&mut b, p, st.preset_count as u16, 1);
    let p = copy_bytes(&mut b, p, b"/20");
    txt(api, 64, 50, subslice(&b, 0, p), COLOR_FILL, ALIGN_CENTER);
    txt(api, 64, 61, b"EXIT: Stop & Save", COLOR_FILL, ALIGN_CENTER);
}

/// Live BK1080 Signal Lab: RSSI bar, SNR bar, Carrier Discriminator (`FREQD`), Pilot/Stereo/AFC.
fn draw_signal_lab(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let mut b = [0u8; 20];
    let p = fmt_freq(&mut b, st.freq_10khz);
    txt(api, 3, 17, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);

    let fl = st.st.flags;
    let ti = if (fl & TUNER_ST_AFC_RAIL) != 0 { 0 }
        else if (fl & TUNER_ST_STEREO) != 0 { 1 }
        else if (fl & TUNER_ST_PILOT) != 0 { 2 }
        else { 3 };
    rect(api, 97, 11, 28, 7, COLOR_FILL);
    txt(api, 124, 17, nth_packed_slice(b"RAIL\0STEREO\0PILOT\0MONO\0", ti), COLOR_CLEAR, ALIGN_RIGHT);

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

    let raw = st.st.dev_raw & 0x0FFF;
    let signed = if (raw & 0x0800) != 0 { (raw as i16) - 4096 } else { raw as i16 };
    let off_px = (signed >> 3).clamp(-40, 40);
    txt(api, 3, 48, b"AFC", COLOR_FILL, ALIGN_LEFT);
    rect(api, 44, 46, 81, 1, COLOR_FILL);
    rect(api, 84, 42, 1, 9, COLOR_FILL);
    rect(api, 83 + off_px, 43, 3, 7, COLOR_FILL);

    txt(api, 64, 61, b"F:View  EXIT:Back", COLOR_FILL, ALIGN_CENTER);
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        CTRL_BIND => { bind_driver(api, st); 1 }
        CTRL_SLEEP_TICK => sleep_tick(st),
        CTRL_RENDER_SCAN => { draw_autoscan(api, st); 1 }
        CTRL_RENDER_SIGNAL => { draw_signal_lab(api, st); 1 }
        _ => 0,
    }
}

krx_entry!(entry);
