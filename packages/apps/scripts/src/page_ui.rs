//! P1 v2 Block 3 (`PAGE_UI`): Kern-Standard Script List & Toggle-Switch Permissions Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, icon, krx_entry, nth_packed_slice,
    util::draw_key_badge,
};
use shared::*;

const PERM_NAMES: &[u8] = b"Console\0Graphics\0Keypad\0Audio & Torch\0System & IPC\0";

#[inline(never)]
fn draw_toggle_pill(api: &KrxApiTable, x: i16, y: i16, on: bool, fg: u8, bg: u8) {
    if on {
        api.fill_rect(x, y, 13, 7, fg);
        api.clear_corners(x, y, 13, 7);
        api.fill_rect(x + 8, y + 2, 3, 3, bg);
    } else {
        api.draw_rect(x, y, 13, 7, fg);
        api.clear_corners(x, y, 13, 7);
        api.fill_rect(x + 2, y + 2, 3, 3, fg);
    }
}

#[inline(never)]
fn render_list(api: &KrxApiTable, st: &ScriptState) {
    if st.count == 0 {
        api.draw_text(64, 28, b"No Scripts", FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 39, b"Create a Lua script", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
        api.draw_line(0, 54, 127, 54, COLOR_FILL);
        draw_key_badge_right(api, 126, 56, b"M", b"New");
        return;
    }
    let mut i = 0u8;
    while i < st.count {
        let y = 10 + (i as i16) * 11 - st.cur_y;
        if y >= 9 && y < 55 {
            let nm = unsafe { st.names.get_unchecked(i as usize) };
            let mut nlen = cstr_len(nm);
            if nlen > 4 && byte_at(nm, nlen - 4) == b'.' {
                nlen -= 4;
            }
            let pm = unsafe { *st.perms.get_unchecked(i as usize) };
            let sz_b = unsafe { *st.sizes.get_unchecked(i as usize) };
            let mut sbuf = [0u8; 8];
            let slen = if sz_b >= 1024 {
                let p = push_u16_dec(&mut sbuf, 0, (sz_b + 511) >> 10, 1);
                set_byte(&mut sbuf, p, b'K');
                p + 1
            } else {
                let p = push_u16_dec(&mut sbuf, 0, sz_b, 1);
                set_byte(&mut sbuf, p, b'B');
                p + 1
            };
            let w = KrxWidget {
                p0: nm.as_ptr(),
                p1: sbuf.as_ptr(),
                x: 2,
                y,
                len0: nlen.min(18) as u16,
                len1: slen as u16,
                extra: 0,
                w: 120,
                h: 11,
                a: if i == st.sel { 1 } else { 0 },
                b: if (pm & PERM_GFX) != 0 { icon::MONITOR } else { icon::FILE_LOG },
                _pad: [0; 2],
            };
            let _ = api.call_op(
                Op::UiWidget,
                KRX_WIDGET_MENU_ITEM as usize,
                (&w as *const KrxWidget) as usize,
                0,
            );
        }
        i += 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
    if st.count > 4 {
        api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, (st.count as u16) * 11, 44);
    }
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    draw_key_badge(api, 2, 56, b"*", b"Menu");
    draw_key_badge_right(api, 126, 56, b"M", b"Run");
}

#[inline(never)]
fn render_perms(api: &KrxApiTable, st: &ScriptState) {
    let mut i = 0u8;
    while i < 5 {
        let y = 10 + (i as i16) * 9;
        let is_sel = i == st.perm_sel;
        if is_sel {
            api.fill_rect(2, y - 1, 124, 9, COLOR_FILL);
            api.clear_corners(2, y - 1, 124, 9);
        }
        let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
        let bg = if is_sel { COLOR_FILL } else { COLOR_CLEAR };
        let on = (st.active_perms & (1u8 << i)) != 0;
        api.draw_text(6, y + 6, nth_packed_slice(PERM_NAMES, i), FONT_TOMTHUMB, fg, ALIGN_LEFT);
        draw_toggle_pill(api, 110, y, on, fg, bg);
        i += 1;
    }
    api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    draw_key_badge(api, 2, 56, b"EXIT", b"Back");
    draw_key_badge_right(api, 126, 56, b"M", b"Toggle");
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const ScriptState) };
    if st.view == VIEW_PERMS {
        render_perms(api, st);
    } else {
        render_list(api, st);
    }
    1
}

krx_entry!(page_entry);
