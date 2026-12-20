//! P1 v2 Block 6 (`PAGE_CON_UI`): Inline Code Editor Renderer with Live T9 Strip & Horizontal Pan.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice, util::draw_key_badge,
};
use shared::*;

const T9_MODES: &[u8] = b"abc\0ABC\0123\0sym\0";

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], fg: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, fg, align);
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], l: &[u8]) {
    draw_key_badge(api, x, y, k, l);
}

#[inline(never)]
fn is_comment(src: &[u8], s: usize, e: usize) -> bool {
    let mut p = s;
    while p < e && byte_at(src, p) == b' ' {
        p += 1;
    }
    p + 1 < e && byte_at(src, p) == b'-' && byte_at(src, p + 1) == b'-'
}

#[inline(never)]
fn draw_t9_strip(api: &KrxApiTable, st: &ScriptState, fy: i16) {
    let mode = st.edit_t9_mode & 3;
    let mstr = nth_packed_slice(T9_MODES, mode);
    api.fill_rect(2, fy + 2, 16, 7, COLOR_FILL);
    api.clear_corners(2, fy + 2, 16, 7);
    txt(api, 4, fy + 7, mstr, COLOR_CLEAR, ALIGN_LEFT);

    let clen = (byte_at(&st.scratch, 7) as usize).min(7);
    let mut x = 22i16;
    let mut i = 0usize;
    while i < clen && x < 120 {
        let mut ch = byte_at(&st.scratch, i);
        if mode == 1 && ch >= b'a' && ch <= b'z' {
            ch -= 32;
        }
        let active = i == (st.tap_idx as usize);
        if active {
            api.fill_rect(x - 1, fy + 2, 7, 7, COLOR_FILL);
            api.clear_corners(x - 1, fy + 2, 7, 7);
        }
        let b = [if ch == b' ' { b'_' } else { ch }];
        txt(api, x + 1, fy + 7, &b, if active { COLOR_CLEAR } else { COLOR_FILL }, ALIGN_LEFT);
        x += 9;
        i += 1;
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const ScriptState) };
    let max_vis: i16 = if st.hud_y >= 8 { 6 } else { 5 };
    let top = st.edit_line.saturating_sub(2);
    let len = st.src_len as usize;
    let has_sb = (st.edit_lines_total as i16) > max_vis;
    let code_w: u8 = if has_sb { 109 } else { 112 };

    // Gutter separator rule
    let bot_line = if st.hud_y >= 8 { 63 } else { 53 + st.hud_y as i16 };
    api.draw_line(13, 10, 13, bot_line, COLOR_FILL);

    let mut line_idx = 0u8;
    let mut pos = 0usize;
    let mut drawn = 0i16;
    while pos <= len && drawn < max_vis {
        let s = pos;
        while pos < len && byte_at(&st.src, pos) != b'\n' {
            pos += 1;
        }
        let e = pos;
        if pos < len {
            pos += 1;
        }
        if line_idx >= top {
            let y = 10 + drawn * 9;
            let is_sel = line_idx == st.edit_line;
            let mut lbuf = [0u8; 3];
            let llen = push_u16_dec(&mut lbuf, 0, line_idx.saturating_add(1) as u16, 1);
            txt(api, 11, y + 6, subslice(&lbuf, 0, llen), COLOR_FILL, ALIGN_RIGHT);

            let h_off = if is_sel && st.edit_sub != 0 && st.edit_col > 20 {
                (st.edit_col as usize) - 20
            } else {
                0
            };
            let vis_s = (s + h_off).min(e);
            let line_s = subslice(&st.src, vis_s, e.min(vis_s + 24));
            if is_sel {
                if st.edit_sub != 0 {
                    api.draw_rect(15, y, code_w - 1, 8, COLOR_FILL);
                } else {
                    api.fill_rect(15, y, code_w - 1, 8, COLOR_FILL);
                }
                api.clear_corners(15, y, code_w - 1, 8);
            } else if is_comment(&st.src, s, e) {
                api.fill_rect(15, y + 2, 1, 4, COLOR_FILL);
            }
            let fg = if is_sel && st.edit_sub == 0 { COLOR_CLEAR } else { COLOR_FILL };
            txt(api, 17, y + 6, line_s, fg, ALIGN_LEFT);

            if is_sel && st.edit_sub != 0 && (st.tick_ctr & 16) == 0 {
                let rel_col = (st.edit_col as usize).saturating_sub(h_off).min(line_s.len());
                let cx = 17 + (rel_col as i16) * 4;
                api.fill_rect(cx.min(121), y + 1, 2, 6, COLOR_FILL);
            }
            drawn += 1;
        }
        line_idx = line_idx.saturating_add(1);
        if pos >= len && e == len {
            break;
        }
    }

    if has_sb {
        api.draw_scrollbar(125, 10, 43, (top as u16) * 9, (st.edit_lines_total as u16) * 9, 45);
    }

    let fy = 54 + st.hud_y as i16;
    if fy < 64 {
        api.fill_rect(0, fy, 128, (64 - fy) as u8, COLOR_CLEAR);
        api.draw_line(0, fy, 127, fy, COLOR_FILL);
        if st.edit_sub != 0 && st.tap_key != 0 && st.tap_ms > 0 {
            draw_t9_strip(api, st, fy);
        } else if st.edit_sub != 0 {
            badge(api, 2, fy + 2, b"*", nth_packed_slice(T9_MODES, st.edit_t9_mode & 3));
            badge(api, 34, fy + 2, b"F", b"Snip");
            badge(api, 68, fy + 2, b"M", b"Ok");
            badge(api, 94, fy + 2, b"X~", b"Can");
        } else {
            badge(api, 2, fy + 2, b"*", b"Menu");
            badge(api, 46, fy + 2, b"F", b"Snip");
            badge(api, 92, fy + 2, b"M", b"Edit");
        }
    }
    1
}

krx_entry!(page_entry);
