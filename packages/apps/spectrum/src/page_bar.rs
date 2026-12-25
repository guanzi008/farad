//! Block 10: Live Monitor HUD, Native Key-Badge Soft Bar, Frequency Scale & View Wipe.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };

    if st.monitoring != 0 {
        api.fill_rect(2, 48, 124, 15, COLOR_CLEAR);
        api.draw_rect(2, 48, 124, 15, COLOR_FILL);
        api.clear_corners(2, 48, 124, 15);
        let dbm = st.mon_rssi;
        let s_unit = api.udivmod((dbm + 127).max(0) as u32, 6).min(9) as u8;
        let mut mbuf = [0u8; 20];
        let mut mp = copy_bytes(&mut mbuf, 0, b"S");
        mbuf[mp] = b'0' + s_unit;
        mp += 1;
        mp = copy_bytes(&mut mbuf, mp, b" ");
        mp = push_i16(&mut mbuf, mp, dbm);
        mp = copy_bytes(&mut mbuf, mp, b"dB N");
        mp = push_i16(&mut mbuf, mp, st.mon_noise as i16);
        api.draw_text(6, 58, &mbuf[..mp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        api.draw_key_badge(82, 52, b"EX", b"Scan");
    } else if st.cfg.show_scale == 2 {
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 55, 128, 1, COLOR_FILL);
        api.draw_key_badge(2, 57, b"OK", b"Hear");
        api.draw_key_badge(45, 57, b"*", b"View");
        api.draw_key_badge(85, 57, b"#", b"Menu");
    } else if st.cfg.show_scale == 1 {
        api.fill_rect(0, 55, 128, 1, COLOR_FILL);
        let mut sbuf = [0u8; 12];
        let l1 = fmt_freq_mhz(api, start_hz(st), &mut sbuf);
        api.draw_text(1, 63, &sbuf[..l1], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        let l2 = fmt_freq_mhz(api, start_hz(st) + span_hz(st), &mut sbuf);
        api.draw_text(127, 63, &sbuf[..l2], FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }

    if st.view_wipe < 12 {
        api.fill_rect_dither(0, 8, 128, 56, (16 - st.view_wipe) << 4);
    }
    0
}

krx_entry!(block_entry);
