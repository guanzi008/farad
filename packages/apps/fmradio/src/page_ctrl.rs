//! P1 v2 Block 4 (`PAGE_CTRL`): Driver bind with descriptive errors, sleep timer tick,
//! and band-scaled animated auto-scan card.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    TUNER_OP_OPEN, TUNER_OP_SET_CFG, div_rem_10_u16, krx_entry, nth_packed_slice,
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

fn draw_autoscan(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let mut b = [0u8; 18];
    let (q1, d0) = div_rem_10_u16(st.scan_cur);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.';
    b[p + 1] = b'0' + d1;
    b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz");
    api.draw_text(64, 21, subslice(&b, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    // Band-scaled sweep frame (X=6..122, Y=31..40)
    api.fill_rect(6, 31, 116, 1, COLOR_FILL);
    api.fill_rect(6, 40, 116, 1, COLOR_FILL);
    api.fill_rect(6, 31, 1, 10, COLOR_FILL);
    api.fill_rect(121, 31, 1, 10, COLOR_FILL);

    let prog = udiv32(api, (st.scan_cur.saturating_sub(bmin) as u32) * 114, span).min(114) as u8;
    if prog > 0 {
        api.fill_rect(7, 33, prog, 6, COLOR_FILL);
    }
    // Live hit pips along the swept band width
    let mut i = 0usize;
    while i < st.preset_count as usize {
        let px = udiv32(api, (st.presets[i].saturating_sub(bmin) as u32) * 114, span).min(113) as i16;
        api.fill_rect(7 + px, 27, 1, 3, COLOR_FILL);
        i += 1;
    }

    let (mn, _) = div_rem_10_u16(bmin);
    let (mn_m, _) = div_rem_10_u16(mn);
    let (mx, _) = div_rem_10_u16(bmax);
    let (mx_m, _) = div_rem_10_u16(mx);
    let l1 = push_u16_dec(&mut b, 0, mn_m, 1);
    api.draw_text(6, 50, subslice(&b, 0, l1), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    let l2 = push_u16_dec(&mut b, 0, mx_m, 1);
    api.draw_text(122, 50, subslice(&b, 0, l2), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    let p = copy_bytes(&mut b, 0, b"SCAN ");
    let p = push_u16_dec(&mut b, p, st.preset_count as u16, 1);
    let p = copy_bytes(&mut b, p, b"/20");
    api.draw_text(64, 50, subslice(&b, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    api.draw_text(64, 61, b"EXIT: Stop & Save", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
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
