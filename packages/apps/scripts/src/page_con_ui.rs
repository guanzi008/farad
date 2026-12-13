//! P1 v2 Block 6 (`PAGE_CON_UI`): Native Inline Code Editor Renderer with Blinking Cursor & Sliding HUD.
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
fn is_comment(src: &[u8], s: usize, e: usize) -> bool {
    let mut p = s;
    while p < e && byte_at(src, p) == b' ' {
        p += 1;
    }
    p + 1 < e && byte_at(src, p) == b'-' && byte_at(src, p + 1) == b'-'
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
            let num = line_idx.saturating_add(1);
            let mut lbuf = [0u8; 2];
            let llen = if num >= 10 {
                let mut t = 0u8;
                let mut r = num;
                while r >= 10 {
                    r -= 10;
                    t += 1;
                }
                if t >= 10 {
                    t -= 10;
                }
                set_byte(&mut lbuf, 0, b'0' + t);
                set_byte(&mut lbuf, 1, b'0' + r);
                2
            } else {
                set_byte(&mut lbuf, 0, b'0' + num);
                1
            };
            txt(api, 11, y + 6, subslice(&lbuf, 0, llen), COLOR_FILL, ALIGN_RIGHT);

            let line_s = subslice(&st.src, s, e.min(s + 24));
            if is_sel {
                if st.edit_sub != 0 {
                    api.draw_rect(14, y, code_w, 8, COLOR_FILL);
                } else {
                    api.fill_rect(14, y, code_w, 8, COLOR_FILL);
                }
                api.clear_corners(14, y, code_w, 8);
            } else if is_comment(&st.src, s, e) {
                api.fill_rect(14, y + 2, 1, 4, COLOR_FILL);
            }
            let fg = if is_sel && st.edit_sub == 0 { COLOR_CLEAR } else { COLOR_FILL };
            txt(api, 16, y + 6, line_s, fg, ALIGN_LEFT);

            if is_sel && st.edit_sub != 0 && (st.tick_ctr & 16) == 0 {
                let col = (st.edit_col as usize).min(line_s.len());
                let cx = 16 + api.measure_text(subslice(line_s, 0, col), FONT_TOMTHUMB);
                api.fill_rect(cx.min(120), y + 1, 2, 6, COLOR_FILL);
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
        if st.edit_sub != 0 {
            draw_key_badge(api, 2, fy + 2, b"F", nth_packed_slice(T9_MODES, st.edit_t9_mode & 3));
            draw_key_badge_right(api, 126, fy + 2, b"*", b"Done");
        } else {
            draw_key_badge(api, 2, fy + 2, b"*", b"Type");
            draw_key_badge_right(api, 126, fy + 2, b"M", b"Menu");
        }
    }
    1
}

krx_entry!(page_entry);
