//! P1 v2 Block 1 (`PAGE_RENDER`): Capacity Overview, Stacked Dithered Bar, Accurate Health & Chrome.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn draw_num_sfx(api: &KrxApiTable, st: &mut StorageState, x: i16, y: i16, val: u16, sfx: &[u8], align: i16) {
    let p = push_u16_dec(&mut st.fmt_buf, 0, val, 1);
    let p = copy_bytes(&mut st.fmt_buf, p, sfx);
    api.draw_text(x, y, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], l: &[u8]) {
    draw_key_badge(api, x, y, k, l);
}

fn vis(y: i16) -> bool {
    y >= 10 && y <= 55
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut StorageState) };
    if st.ok == 0 {
        let msg: &[u8] = if st.scanned == 0 { b"Scanning..." } else { b"Storage unavailable" };
        api.draw_text(64, 34, msg, FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
        return 0;
    }

    let sy = st.cur_y;
    let total_kb = (st.total_sec as u32) << 2;
    let file_kb = (st.total_file_bytes + 512) >> 10;
    let used_kb = if st.scanned >= 10 && file_kb > 0 {
        file_kb.min(total_kb)
    } else {
        ((st.used_sec as u32) << 2).max(file_kb).min(total_kb)
    };
    let avail_kb = total_kb.saturating_sub(used_kb);
    let pct10 = if total_kb > 0 {
        udiv32(api, used_kb.saturating_mul(1000), total_kb).min(1000) as u16
    } else {
        0
    };

    // ── Section 1: Borderless Capacity Hero & Stacked Capacity Bar ──────────
    let y0 = 16 - sy;
    if vis(y0) {
        let mut p = push_u16_dec(&mut st.fmt_buf, 0, used_kb as u16, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b"K / ");
        if total_kb >= 1024 && (total_kb & 1023) == 0 {
            p = push_u16_dec(&mut st.fmt_buf, p, (total_kb >> 10) as u16, 1);
            p = copy_bytes(&mut st.fmt_buf, p, b" MB");
        } else {
            p = push_u16_dec(&mut st.fmt_buf, p, total_kb as u16, 1);
            p = copy_bytes(&mut st.fmt_buf, p, b" KB");
        }
        api.draw_text(4, y0, subslice(&st.fmt_buf, 0, p), FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

        let mut pp = 0usize;
        if pct10 < 100 {
            let whole = udiv32(api, pct10 as u32, 10) as u16;
            let frac = pct10 - whole * 10;
            pp = push_u16_dec(&mut st.fmt_buf, pp, whole, 1);
            set_byte(&mut st.fmt_buf, pp, b'.');
            pp = push_u16_dec(&mut st.fmt_buf, pp + 1, frac, 1);
        } else {
            let whole = udiv32(api, pct10 as u32, 10) as u16;
            pp = push_u16_dec(&mut st.fmt_buf, pp, whole, 1);
        }
        pp = copy_bytes(&mut st.fmt_buf, pp, b"%");
        api.draw_text(120, y0, subslice(&st.fmt_buf, 0, pp), FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);
    }

    // Sleek borderless 6 px bar: 25% dither track, solid=Used
    let ybar = 20 - sy;
    if ybar >= 8 && ybar <= 48 {
        dither_rect(api, 4, ybar, 116, 6, 4);
        if total_kb > 0 {
            let mut u_px = udiv32(api, used_kb * 116, total_kb).min(116) as i16;
            if used_kb > 0 && u_px < 2 {
                u_px = 2;
            }
            if u_px > 0 {
                api.fill_rect(4, ybar, u_px as u8, 6, COLOR_FILL);
            }
        }
    }

    // Clean legend: Used vs Free
    let yleg = 34 - sy;
    if vis(yleg) {
        api.fill_rect(4, yleg - 4, 4, 4, COLOR_FILL);
        draw_num_sfx(api, st, 10, yleg, used_kb as u16, b"K used", ALIGN_LEFT);
        draw_num_sfx(api, st, 120, yleg, avail_kb as u16, b"K free", ALIGN_RIGHT);
    }

    // Clear status bar band + fixed bottom action bar with 50% dithered top divider & 3px padding
    api.fill_rect(0, 0, 128, 8, COLOR_CLEAR);
    api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
    dither_rect(api, 0, 53, 128, 1, 8);
    badge(api, 3, 55, b"*", b"Rescan");
    draw_key_badge_right(api, 125, 55, b"M", b"Manage");
    api.draw_scrollbar(124, 9, 43, st.cur_y.max(0) as u16, CONTENT_H as u16, VIEW_H as u16);
    0
}

krx_entry!(page_entry);
