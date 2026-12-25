//! Block 5: Slide-In Quick Action Drawer (`#`/`F`/Hold `MENU`) + `spectrum.plugin` Hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

const LABELS: &[u8] = b"\
View\0Set Freq\0Band Preset\0Span\0Split Size\0Dither\0Trace\0Cursor\0Mask Spur\0Send to Radio\0All Settings\0";

fn dim_left(fb: *mut u8, max_x: usize) {
    let lim = max_x.min(128);
    let mut p = 1usize;
    while p < 8 {
        let row = unsafe { fb.add(p << 7) };
        let mut x = 0usize;
        while x < lim {
            let mask = if (x & 1) == 0 { 0x55u8 } else { 0xAAu8 };
            unsafe {
                let ptr = row.add(x);
                *ptr &= mask;
            }
            x += 1;
        }
        p += 1;
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let x = (st.menu_x_q4 >> 4).clamp(44, 128);
    if x >= 127 {
        return 0;
    }
    let fb = api.framebuffer_ptr();
    if !fb.is_null() {
        dim_left(fb, x as usize);
    }
    let w = (128 - x).min(84) as u8;
    api.fill_rect(x - 1, 9, 1, 55, COLOR_FILL);
    api.fill_rect(x, 8, w, 56, COLOR_CLEAR);
    api.draw_rect(x, 8, w, 56, COLOR_FILL);
    api.clear_corners(x, 8, w, 56);

    let py = 11 + (st.menu_pill_q4 >> 4).clamp(0, 36);
    api.fill_rect(x + 2, py, w.saturating_sub(6), 9, COLOR_FILL);
    api.clear_corners(x + 2, py, w.saturating_sub(6), 9);

    let total = BASE_MENU_ITEMS + st.plugin_cnt;
    let mut row = 0u8;
    while row < 5 {
        let idx = st.menu_top + row;
        if idx >= total {
            break;
        }
        let ry = 11 + (row as i16) * 9;
        let col = if idx == st.menu_sel { COLOR_CLEAR } else { COLOR_FILL };
        let lbl: &[u8] = if idx < BASE_MENU_ITEMS {
            nth_packed_slice(LABELS, idx)
        } else {
            cstr(&st.plugins[(idx - BASE_MENU_ITEMS) as usize].label)
        };
        api.draw_text(x + 4, ry + 7, lbl, FONT_TOMTHUMB, col, ALIGN_LEFT);

        let val: &[u8] = match idx {
            0 => nth_packed_slice(b"Split\0Spec\0Wfall\0Scope\0", st.cfg.view_mode.min(3)),
            1 | 2 => b">",
            3 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx),
            4 => nth_packed_slice(SPLIT_NAMES, st.cfg.split_ratio.min(4)),
            5 => nth_packed_slice(b"Bayer\0FRC\0STN\0Dots\0Crisp\0", st.cfg.dither_mode.min(4)),
            6 => nth_packed_slice(b"Fill\0Ridge\0Bars\0Phos\0", st.cfg.trace_style.min(3)),
            7 => nth_packed_slice(b"Cross\0Line\0Diam\0Brkt\0", st.cfg.cursor_style.min(3)),
            8 => if ((st.spur_mask >> st.cur_bin) & 1) != 0 { b"On" } else { b"Off" },
            _ => b">",
        };
        api.draw_text(124, ry + 7, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
        row += 1;
    }

    api.draw_scrollbar(125, 11, 48, st.menu_top as u16, total as u16, 5);
    0
}

krx_entry!(block_entry);
