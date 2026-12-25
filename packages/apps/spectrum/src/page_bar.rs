//! Block 10: Graphical S-Meter Live Monitor HUD (S1..S9 + CTCSS + Log), Soft Bar & Scale.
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
        api.fill_rect(1, 43, 126, 20, COLOR_CLEAR);
        api.draw_rect(1, 43, 126, 20, COLOR_FILL);
        api.clear_corners(1, 43, 126, 20);
        let dbm = st.mon_rssi;
        let s_unit = api.udivmod((dbm + 127).max(0) as u32, 6).min(9) as u8;

        // Top row: S-unit + dBm + CTCSS/Noise on left, graphical 9-segment S-Meter bar on right
        let mut mbuf = [0u8; 22];
        let mut mp = copy_bytes(&mut mbuf, 0, b"S");
        mbuf[mp] = b'0' + s_unit;
        mp += 1;
        mp = copy_bytes(&mut mbuf, mp, b" ");
        mp = push_i16(&mut mbuf, mp, dbm);
        if st.mon_ctcss >= 600 {
            let (q, r) = kern_sdk::div_rem_10_u16(st.mon_ctcss);
            mp = copy_bytes(&mut mbuf, mp, b" CT");
            mp = push_i16(&mut mbuf, mp, q as i16);
            if mp + 2 < mbuf.len() {
                mbuf[mp] = b'.';
                mbuf[mp + 1] = b'0' + r;
                mp += 2;
            }
        } else {
            mp = copy_bytes(&mut mbuf, mp, b"dB");
        }
        api.draw_text(5, 51, &mbuf[..mp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

        // 9-segment graphical S-Meter bar (x = 85..121, y = 46..51)
        let mut seg = 0u8;
        while seg < 9 {
            let sx = 86 + (seg as i16) * 4;
            let sh = 2 + (seg >> 2);
            let sy = 51 - (sh as i16);
            if seg < s_unit {
                api.fill_rect(sx, sy, 3, sh, COLOR_FILL);
            } else {
                api.fill_rect(sx, 50, 3, 1, COLOR_FILL);
            }
            seg += 1;
        }

        // Bottom row: crisp native soft-key badges
        api.draw_key_badge(5, 54, b"1", b"Log");
        api.draw_key_badge(44, 54, b"9", b"Peak");
        api.draw_key_badge(86, 54, b"EX", b"Scan");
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
