//! Block 3: Farad Hero Carousel View (`view_mode == VIEW_CARDS`).
//!
//! Features a centered rounded hero card with elevation shadow, smooth horizontal slide
//! physics, peeking left/right neighbor cards, live tag badge, pagination dots, and a
//! native Farad key-badge soft bar (`draw_key_badge`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, prop,
};
use shared::*;

fn wrap_idx(idx: i32, total: u16) -> u16 {
    let t = total as i32;
    let mut r = idx;
    while r < 0 {
        r += t;
    }
    while r >= t {
        r -= t;
    }
    r as u16
}

fn draw_side_card(api: &KrxApiTable, st: &State, idx: u16, x: i16) {
    let y = 16i16;
    api.draw_rect(x, y, 22, 28, COLOR_FILL);
    api.clear_corners(x, y, 22, 28);
    api.draw_bitmap_color(x + 3, y + 6, 16, 16, item_icon_16(st, idx), COLOR_FILL);
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    if total == 0 {
        return 0;
    }
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let slide_x = st.page_slide_q4 >> 4;
    let anim = effective_anim(st);
    let bob = i16::from(
        anim != 0 && st.cfg.icon_bob != 0 && st.pressed == 0 && ((st.tick >> 3) & 1) == 1,
    );

    // 1. Peeking neighbor cards with crisp spacing
    if total > 1 {
        let prev = wrap_idx(st.sel as i32 - 1, total);
        let next = wrap_idx(st.sel as i32 + 1, total);
        draw_side_card(api, st, prev, -2 + slide_x);
        draw_side_card(api, st, next, 108 + slide_x);
    }

    // 2. Center Hero Card (76 x 38) with subtle offset shadow
    let hx = 26 + slide_x;
    let hy = 11i16;
    api.fill_rect(hx + 2, hy + 2, 76, 38, COLOR_FILL);
    api.clear_corners(hx + 2, hy + 2, 76, 38);
    if st.pressed != 0 {
        api.fill_rect(hx, hy, 76, 38, COLOR_FILL);
        api.clear_corners(hx, hy, 76, 38);
    } else {
        api.fill_rect(hx, hy, 76, 38, COLOR_CLEAR);
        api.draw_rect(hx, hy, 76, 38, COLOR_FILL);
        api.clear_corners(hx, hy, 76, 38);
    }

    let fg = if st.pressed != 0 {
        COLOR_CLEAR
    } else {
        COLOR_FILL
    };

    // 3. Subtle top-right status/type badge
    let is_torch = st.sel + 1 == total;
    let badge: &[u8] = if is_torch {
        if torch_on { b"ON" } else { b"OFF" }
    } else if st.sel == 0 {
        if st.rf_active != 0 { b"RX" } else { b"RF" }
    } else if st.sel == 1 {
        b"OS"
    } else {
        b"APP"
    };
    api.draw_text(hx + 72, hy + 8, badge, FONT_TOMTHUMB, fg, ALIGN_RIGHT);

    // 4. Centered 16x16 icon + bold full-weight title
    api.draw_bitmap_color(hx + 30, hy + 5 - bob, 16, 16, item_icon_16(st, st.sel), fg);
    api.draw_text(
        hx + 38,
        hy + 33,
        item_title(st, st.sel),
        FONT_MUMATRIX,
        fg,
        ALIGN_CENTER,
    );

    // 5. Compact pagination dots above soft bar
    if total > 1 {
        let vis = total.min(9);
        let first = st.sel.saturating_sub(4).min(total - vis);
        let mut dx = 64i16 - (((vis as i16 - 1) * 5 + 6) >> 1);
        let mut i = 0u16;
        while i < vis {
            let w: u8 = if first + i == st.sel { 6 } else { 2 };
            api.fill_rect(dx, 52, w, 2, COLOR_FILL);
            dx += (w as i16) + 3;
            i += 1;
        }
    }

    // 6. Native Farad Key-Badge Soft Bar (y = 56..63)
    api.draw_key_badge(2, 56, b"OK", b"Open");
    api.draw_key_badge(48, 56, b"*", b"View");
    api.draw_key_badge(86, 56, b"#", b"Quick");

    if st.intro_prog < 12 && st.cfg.page_trans != 2 {
        api.fill_rect_dither(0, 8, 128, 56, (16u8.saturating_sub(st.intro_prog)) << 4);
    }
    0
}

krx_entry!(block_entry);
