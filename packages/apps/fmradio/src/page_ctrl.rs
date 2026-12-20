//! P1 v2 Block 4 (`PAGE_CTRL`): Driver bind + KRX `SEC_ASSETS` Matoz font locator,
//! sleep timer tick, animated live-waterfall Automatic Scanner, and BK1080 Signal Lab.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_OP_OPEN, TUNER_OP_SET_CFG, div_rem_10_u16, icon, krx_entry, nth_packed_slice,
    util::{copy_bytes, push_u16_dec, subslice, udiv32},
};
use shared::*;

fn locate_font_asset(api: &KrxApiTable, st: &mut FmState) {
    let mut buf = [0u8; 64];
    let mut base = 0u32;
    while base < 768 {
        let n = api.read_file_at(PKG_PATH, base, &mut buf);
        if n < 4 { break; }
        let mut i = 0usize;
        while i + 3 < n {
            if buf[i] == 16 && buf[i + 1] == 11 && buf[i + 2] == 12 && buf[i + 3] == 240 {
                st.font_off = (base as usize + i + 4) as u16;
                return;
            }
            i += 1;
        }
        base += 60;
    }
}

fn bind_driver(api: &KrxApiTable, st: &mut FmState) {
    st.drv_wait = 0;
    if st.freq_10khz == 0 {
        st.freq_10khz = 9800;
        st.standby_en = 1;
        st.cfg.volume = 15;
        st.cfg.step_10khz = 10;
        st.cfg.deemph_us = 50;
        st.cfg.soft_mute_rate = 1;
        st.cfg.soft_mute_atten = 2;
        st.cfg.seek_rssi_th = 10;
        st.cfg.seek_snr_th = 2;
    }
    locate_font_asset(api, st);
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
    if st.sleep_min == 0 { return 0; }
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

/// Animated live-waterfall Automatic Scanner: builds real-time band spectrum as beam sweeps,
/// drops lock markers above discovered stations, and shows live count + last locked station.
fn draw_autoscan(api: &KrxApiTable, st: &mut FmState) {
    api.clear();
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let mut b = [0u8; 20];

    // Animated radar/search icon + header
    let bob = ((st.tick_div >> 2) & 1) as i16;
    api.draw_icon(3, 11 + bob, icon::SEARCH, COLOR_FILL);
    txt(api, 13, 18, b"Scanning", COLOR_FILL, ALIGN_LEFT);
    let p = fmt_freq(&mut b, st.scan_cur);
    txt(api, 125, 18, subslice(&b, 0, p), COLOR_FILL, ALIGN_RIGHT);

    // Live band spectrum baseline (X=4..124, Y=24..46)
    rect(api, 4, 46, 120, 1, COLOR_FILL);
    let cur_bin = udiv32(api, (st.scan_cur.saturating_sub(bmin) as u32) << 6, span).min(63) as usize;
    st.spec[cur_bin] = st.st.rssi;
    let mut bi = 0usize;
    while bi <= cur_bin && bi < SPEC_BINS {
        let h = ((st.spec[bi] as u16 * 20) >> 6).min(20) as u8;
        if h > 0 {
            let bx = 4 + ((bi as i16 * 120) >> 6);
            rect(api, bx, 46 - h as i16, 1, h, COLOR_FILL);
        }
        bi += 1;
    }

    // Sweeping vertical radar beam with subtle wake
    let beam_x = 4 + udiv32(api, (st.scan_cur.saturating_sub(bmin) as u32) * 119, span).min(119) as i16;
    rect(api, beam_x, 24, 2, 22, COLOR_FILL);
    if beam_x > 6 {
        rect(api, beam_x - 2, 26 + ((st.tick_div & 1) as i16), 1, 18, COLOR_FILL);
    }

    // Locked station diamond markers along top of band
    let mut i = 0usize;
    while i < st.preset_count as usize {
        let px = 4 + udiv32(api, (st.presets[i].saturating_sub(bmin) as u32) * 119, span).min(118) as i16;
        rect(api, px, 21, 3, 1, COLOR_FILL);
        rect(api, px + 1, 20, 1, 3, COLOR_FILL);
        i += 1;
    }

    // Band limits & centered Found badge
    let (mn, _) = div_rem_10_u16(bmin);
    let (mn_m, _) = div_rem_10_u16(mn);
    let (mx, _) = div_rem_10_u16(bmax);
    let (mx_m, _) = div_rem_10_u16(mx);
    let l1 = push_u16_dec(&mut b, 0, mn_m, 1);
    txt(api, 4, 54, subslice(&b, 0, l1), COLOR_FILL, ALIGN_LEFT);
    let l2 = push_u16_dec(&mut b, 0, mx_m, 1);
    txt(api, 124, 54, subslice(&b, 0, l2), COLOR_FILL, ALIGN_RIGHT);

    let p = push_u16_dec(&mut b, 0, st.preset_count as u16, 1);
    let p = copy_bytes(&mut b, p, b" Found");
    txt(api, 64, 54, subslice(&b, 0, p), COLOR_FILL, ALIGN_CENTER);

    // Bottom ticker: last locked station or stop hint
    if st.preset_count > 0 {
        let p = copy_bytes(&mut b, 0, b"Last ");
        let p = p + fmt_freq(&mut b[p..], st.presets[st.preset_count as usize - 1]);
        txt(api, 64, 62, subslice(&b, 0, p), COLOR_FILL, ALIGN_CENTER);
    } else {
        txt(api, 64, 62, b"Press EXIT to Stop", COLOR_FILL, ALIGN_CENTER);
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        CTRL_BIND => { bind_driver(api, st); 1 }
        CTRL_SLEEP_TICK => sleep_tick(st),
        CTRL_RENDER_SCAN => { draw_autoscan(api, st); 1 }
        _ => 0,
    }
}

krx_entry!(entry);
