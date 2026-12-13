//! P1 Block 2 (`page_hex`): Animated Split Hex+ASCII & Dense Hex Grid with Key Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, ALIGN_LEFT);
}

#[inline(never)]
fn draw_sel_pill(api: &KrxApiTable, x: i16, y: i16, w: u8) {
    api.fill_rect(x, y, w, 6, COLOR_FILL);
    api.clear_corners(x, y, w, 6);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    api.clear();

    let mut line = [0u8; 8];
    let sx = st.slide_x;
    let col_shift: usize = if st.mode == 1 { 3 } else { 2 };
    let cols: usize = 1usize << col_shift;
    let max_rows: usize = 256 >> col_shift;
    let scroll_y = st.hex_cur_y;

    let hy = st.hud_y.clamp(0, 10);
    let bot_y = 54 + hy;

    // Subtle column dividers (Address | Hex | ASCII)
    api.draw_line(19 + sx, 9, 19 + sx, bot_y - 1, COLOR_FILL);
    if cols == 4 {
        api.draw_line(85 + sx, 9, 85 + sx, bot_y - 1, COLOR_FILL);
    }

    // Gliding rounded cursor pills (drawn before glyphs so motion is silky-smooth)
    let pill_y = st.cur_py - scroll_y;
    if pill_y >= 4 && pill_y <= bot_y {
        draw_sel_pill(api, st.cur_px + sx, pill_y, 10);
        if cols == 4 {
            draw_sel_pill(api, st.asc_px + sx, pill_y, 6);
        }
    }

    let mut row = 0usize;
    while row < max_rows {
        let y = 14 + (row as i16) * 7 - scroll_y;
        if y > bot_y + 4 {
            break;
        }
        if y >= 7 {
            let off_in_page = row << col_shift;
            let abs_off = st.page_base + off_in_page as u32;
            if abs_off >= st.file_size {
                break;
            }
            let p = push_hex16(&mut line, 0, abs_off as u16);
            txt(api, 2 + sx, y, subslice(&line, 0, p), COLOR_FILL);

            let mut c = 0usize;
            while c < cols && (abs_off + c as u32) < st.file_size && off_in_page + c < 256 {
                let b = byte_at(&st.page, off_in_page + c);
                let byte_off = abs_off + c as u32;
                let is_cur = byte_off == st.cursor;
                let is_mark = st.mark_active != 0
                    && byte_off >= st.mark_off.min(st.cursor)
                    && byte_off <= st.mark_off.max(st.cursor);
                let is_sel = is_cur || is_mark;
                let gap = if cols == 8 && c >= 4 { 2 } else { 0 };
                let hx = 22 + sx + (c as i16) * (if cols == 8 { 12 } else { 15 }) + gap;
                if is_mark && !is_cur {
                    draw_sel_pill(api, hx - 1, y - 5, 10);
                }
                let _ = push_hex8(&mut line, 0, b);
                txt(
                    api,
                    hx,
                    y,
                    subslice(&line, 0, 2),
                    if is_sel { COLOR_CLEAR } else { COLOR_FILL },
                );
                if cols == 4 {
                    let ch = if (0x20..=0x7E).contains(&b) { b } else { b'.' };
                    set_byte(&mut line, 0, ch);
                    let ax = 89 + sx + (c as i16) * 8;
                    if is_mark && !is_cur {
                        draw_sel_pill(api, ax - 1, y - 5, 6);
                    }
                    txt(
                        api,
                        ax,
                        y,
                        subslice(&line, 0, 1),
                        if is_sel { COLOR_CLEAR } else { COLOR_FILL },
                    );
                }
                c += 1;
            }
        }
        row += 1;
    }

    // Clean top/bottom clip bands
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if hy < 10 {
        api.fill_rect(0, bot_y, 128, (10 - hy) as u8, COLOR_CLEAR);
    }

    if st.file_size > 24 {
        api.draw_scrollbar(
            125,
            9,
            (bot_y - 10) as u8,
            (st.cursor >> 2).min(65535) as u16,
            ((st.file_size + 3) >> 2).min(65535) as u16,
            6,
        );
    }

    if hy < 10 {
        api.draw_line(0, bot_y, 127, bot_y, COLOR_FILL);
        let next_mode = nth_packed_slice(b"Dense\0Bits\0Split\0", st.mode.min(2));
        draw_key_badge(api, 2, bot_y + 2, b"*", next_mode);
        draw_key_badge_right(api, 126, bot_y + 2, b"M", b"Inspect");
    }
    1
}

krx_entry!(page_entry);
