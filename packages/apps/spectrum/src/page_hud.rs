//! Block 2: Customizable Gliding Cursor Styles, M1 Delta Marker, Floating HUD Pill & Scale.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn xor_px(fb: *mut u8, x: i32, y: i32, lo: i32, hi: i32) {
    if x >= 0 && x < 128 && y >= lo && y <= hi {
        unsafe { fb_xor(fb, x as usize, y as usize) };
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return 0;
    }
    let spec_top = 9usize;
    let split_y = ((st.split_y_q4 >> 4).clamp(22, 50)) as usize;
    let scale_bot = if st.cfg.show_scale != 0 { 54usize } else { 62usize };
    let spec_bot = if st.active_view == VIEW_SPLIT {
        split_y.saturating_sub(1)
    } else {
        scale_bot
    };
    let cx = ((st.cur_x_q4 >> 4) as i16).clamp(0, 127) as usize;

    // Marker M1 vertical dotted line + flag
    if st.marker_on != 0 {
        let mx = ((st.marker_bin as usize) << 1) + 1;
        let mut y = spec_top;
        while y <= scale_bot {
            if (y & 3) == 0 {
                unsafe { fb_xor(fb, mx, y) };
            }
            y += 1;
        }
        api.draw_text(
            (mx as i16).clamp(4, 118),
            (spec_top + 6) as i16,
            b"M1",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }

    // Customizable Gliding Cursor (Crosshair / Vertical Line / Diamond / Bracket)
    let cv = st.raw[st.cur_bin as usize];
    let h = spec_bot.saturating_sub(spec_top).max(1);
    let rng = st.dyn_rng.max(24) as u32;
    let rel = cv.saturating_sub(st.nf_val).min(rng as u8) as u32;
    let dy = api.udivmod(rel * (h as u32), rng) as usize;
    let cy = spec_bot.saturating_sub(dy).clamp(spec_top, spec_bot);

    let mut y = spec_top;
    while y <= scale_bot {
        if (y & 1) == 0 {
            unsafe { fb_xor(fb, cx, y) };
        }
        y += 1;
    }
    let (cxi, cyi, lo, hi) = (cx as i32, cy as i32, spec_top as i32, spec_bot as i32);
    match st.cfg.cursor_style {
        CUR_LINE => {}
        CUR_DIAMOND => {
            xor_px(fb, cxi - 2, cyi, lo, hi);
            xor_px(fb, cxi + 2, cyi, lo, hi);
            xor_px(fb, cxi - 1, cyi - 1, lo, hi);
            xor_px(fb, cxi + 1, cyi - 1, lo, hi);
            xor_px(fb, cxi - 1, cyi + 1, lo, hi);
            xor_px(fb, cxi + 1, cyi + 1, lo, hi);
            xor_px(fb, cxi, cyi - 2, lo, hi);
            xor_px(fb, cxi, cyi + 2, lo, hi);
        }
        CUR_BRACKET => {
            let mut dy = -2i32;
            while dy <= 2 {
                xor_px(fb, cxi - 3, cyi + dy, lo, hi);
                xor_px(fb, cxi + 3, cyi + dy, lo, hi);
                dy += 1;
            }
        }
        _ => {
            xor_px(fb, cxi - 2, cyi, lo, hi);
            xor_px(fb, cxi - 1, cyi, lo, hi);
            xor_px(fb, cxi + 1, cyi, lo, hi);
            xor_px(fb, cxi + 2, cyi, lo, hi);
            xor_px(fb, cxi, cyi - 1, lo, hi);
            xor_px(fb, cxi, cyi + 1, lo, hi);
        }
    }

    // Auto-flipping floating dBm / Delta readout pill
    let mut pbuf = [0u8; 18];
    let mut p = push_i16(&mut pbuf, 0, val_to_dbm(cv));
    p = copy_bytes(&mut pbuf, p, b" dBm");
    if st.marker_on != 0 {
        let ddb = val_to_dbm(cv) - val_to_dbm(st.marker_val);
        p = copy_bytes(&mut pbuf, p, b" ");
        if ddb >= 0 && p < pbuf.len() {
            pbuf[p] = b'+';
            p += 1;
        }
        p = push_i16(&mut pbuf, p, ddb);
    }
    let pw = ((p as u8) * 4 + 4).min(68);
    let px = if cx > 64 {
        (cx as i16) - (pw as i16) - 3
    } else {
        (cx as i16) + 3
    }
    .clamp(1, 127 - pw as i16);
    api.fill_rect(px, 10, pw, 7, COLOR_FILL);
    api.draw_text(px + 2, 16, &pbuf[..p], FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    0
}

krx_entry!(block_entry);
