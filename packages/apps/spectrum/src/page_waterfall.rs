//! Block 2: Full-Screen Deep Dithered Waterfall Renderer (`VIEW_WF`).
//!
//! Combines a compact 7px live intensity sparkline at the top (`y = 9..16`) with a
//! deep 38-row multi-level dithered waterfall, gliding cursor crosshair, M1 delta marker,
//! and frequency scale footer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return 0;
    }
    let dmode = st.cfg.dither_mode;
    let frame = st.frame;
    let nf = st.nf_val;
    let rng = st.dyn_rng.max(24) as usize;

    // 1. Live 7px mini-spectrum sparkline bar at top (y = 9..16)
    let mut b = 0usize;
    while b < NUM_BINS {
        let v = (st.smooth_q4[b] >> 4) as u8;
        let rel = v.saturating_sub(nf).min(rng as u8) as u32;
        let h = api.udivmod(rel * 6, rng as u32) as usize;
        let x0 = b << 1;
        let mut dy = 0usize;
        while dy <= h {
            unsafe {
                fb_set(fb, x0, 15 - dy);
                fb_set(fb, x0 + 1, 15 - dy);
            }
            dy += 1;
        }
        b += 1;
    }
    api.fill_rect(0, 16, 128, 1, COLOR_FILL);

    // 2. Deep 38-row Waterfall (32 ring rows mapped cleanly across y = 17..55)
    let mut dy = 0usize;
    while dy < 38 {
        let y = 17 + dy;
        let r_off = api.udivmod((dy * WF_ROWS) as u32, 38) as usize;
        let ring_r = (st.wf_head as usize) + r_off;
        let mut bin = 0usize;
        while bin < NUM_BINS {
            let lvl = wf_get_nibble(st, ring_r, bin);
            if lvl > 0 {
                let x0 = bin << 1;
                if dither_on(lvl, x0, y, dmode, frame) {
                    unsafe { fb_set(fb, x0, y) };
                }
                if dither_on(lvl, x0 + 1, y, dmode, frame) {
                    unsafe { fb_set(fb, x0 + 1, y) };
                }
            }
            bin += 1;
        }
        dy += 1;
    }

    // 3. Gliding cursor tracking hairline + Marker M1
    let cx = ((st.cur_x_q4 >> 4) as i16).clamp(0, 127) as usize;
    let mut y = 9usize;
    while y < 55 {
        if (y & 1) == 0 {
            unsafe { fb_xor(fb, cx, y) };
        }
        y += 1;
    }
    if st.marker_on != 0 {
        let mx = ((st.marker_bin as usize) << 1) + 1;
        let mut my = 17usize;
        while my < 55 {
            if (my & 3) == 0 {
                unsafe { fb_xor(fb, mx, my) };
            }
            my += 1;
        }
    }

    // 4. Auto-flipping floating dBm + Dither badge
    let cv = st.raw[st.cur_bin as usize];
    let mut pbuf = [0u8; 14];
    let mut p = push_i16(&mut pbuf, 0, val_to_dbm(cv));
    p = copy_bytes(&mut pbuf, p, b"dBm");
    let pw = ((p as u8) * 4 + 4).min(48);
    let px = if cx > 72 {
        (cx as i16) - (pw as i16) - 3
    } else {
        (cx as i16) + 3
    }
    .clamp(1, 127 - pw as i16);
    api.fill_rect(px, 18, pw, 7, COLOR_FILL);
    api.draw_text(px + 2, 24, &pbuf[..p], FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);

    // 5. Bottom frequency scale & dither mode indicator
    api.fill_rect(0, 55, 128, 1, COLOR_FILL);
    let mut sbuf = [0u8; 12];
    let l1 = fmt_freq_mhz(api, start_hz(st), &mut sbuf);
    api.draw_text(1, 63, &sbuf[..l1], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(
        64,
        63,
        nth_packed_slice(DITHER_NAMES, dmode),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    let l2 = fmt_freq_mhz(api, start_hz(st) + span_hz(st), &mut sbuf);
    api.draw_text(127, 63, &sbuf[..l2], FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    if st.view_wipe < 12 {
        api.fill_rect_dither(0, 8, 128, 56, (16 - st.view_wipe) << 4);
    }
    0
}

krx_entry!(block_entry);
