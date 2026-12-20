//! P1 v2 Block 0 (`PAGE_RENDER`): Airy, Borderless Text Input Canvas & Keycap Badges.
//!
//! Zero boxes around text, zero unnecessary separator lines — matches and elevates the
//! resident `TextPromptView` aesthetic with multiline scroll, inverted selection, live
//! T9 cycle strip, dictionary completion pill, and crisp rounded keycap badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::textinput::FLAG_DIGITS_ONLY;
use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn draw_text_body(api: &KrxApiTable, st: &TextState) {
    let (sel_lo, sel_hi) = if st.sel_anchor != 0xFF {
        let a = st.sel_anchor;
        let b = st.cursor;
        if a <= b { (a, b) } else { (b, a) }
    } else {
        (0xFF, 0xFF)
    };
    let is_cycling = st.tap_key > 0 && st.cursor > 0;
    let cyc_idx = if is_cycling { st.cursor - 1 } else { 0xFF };
    let max_vis: i16 = if st.show_grid != 0 || st.multiline == 0 { 1 } else { 3 };
    let base_y: i16 = if st.show_grid != 0 {
        20
    } else if st.multiline == 0 {
        27
    } else {
        20
    };

    // Single-line horizontal scroll vs multiline vertical scroll
    let mut cur_row = 0i16;
    let mut tot_rows = 1i16;
    let mut h_scroll = 0i16;
    if st.multiline == 0 {
        let cur = st.cursor as i16;
        if cur >= 19 {
            h_scroll = cur - 18;
        }
    } else {
        let mut c = 0i16;
        let mut r = 0i16;
        let mut idx = 0u8;
        while idx <= st.len {
            if idx == st.cursor {
                cur_row = r;
            }
            if idx < st.len {
                if byte_at(&st.buf, idx as usize) == b'\n' {
                    c = 0;
                    r += 1;
                } else {
                    c += 1;
                    if c >= 20 {
                        c = 0;
                        r += 1;
                    }
                }
            }
            idx += 1;
        }
        tot_rows = (r + 1).max(1);
    }
    let scroll_row = if cur_row >= max_vis { cur_row - (max_vis - 1) } else { 0 };

    let mut col = 0i16;
    let mut row = 0i16;
    let mut i = 0u8;
    while i <= st.len {
        let is_cur = i == st.cursor;
        let vrow = row - scroll_row;
        let vcol = if st.multiline == 0 { col - h_scroll } else { col };
        let x = 5 + vcol * 6;
        let y = base_y + vrow * 10;

        if i < st.len {
            let ch = byte_at(&st.buf, i as usize);
            if ch == b'\n' && st.multiline != 0 {
                if is_cur && !is_cycling && vrow >= 0 && vrow < max_vis && (st.blink_ticks & 4) == 0 {
                    api.fill_rect(x, y, 1, 9, COLOR_FILL);
                }
                col = 0;
                row += 1;
                i += 1;
                continue;
            }
            if vrow >= 0 && vrow < max_vis && vcol >= 0 && vcol < 20 {
                let in_sel = sel_lo != 0xFF && i >= sel_lo && i < sel_hi;
                let inv = in_sel || i == cyc_idx;
                if inv {
                    api.fill_rect(x - 1, y, 7, 9, COLOR_FILL);
                }
                let ch_arr = [ch];
                api.draw_text(
                    x,
                    y + 7,
                    &ch_arr,
                    FONT_MUMATRIX,
                    if inv { COLOR_CLEAR } else { COLOR_FILL },
                    ALIGN_LEFT,
                );
                if is_cur && !is_cycling && (st.blink_ticks & 4) == 0 {
                    api.fill_rect(x - 1, y, 1, 9, if inv { COLOR_CLEAR } else { COLOR_FILL });
                }
            }
            col += 1;
            if st.multiline != 0 && col >= 20 {
                col = 0;
                row += 1;
            }
        } else if is_cur && !is_cycling && vrow >= 0 && vrow < max_vis && vcol >= 0 && vcol <= 20 && (st.blink_ticks & 4) == 0 {
            api.fill_rect(x, y, 1, 9, COLOR_FILL);
        }
        i += 1;
    }

    if st.multiline != 0 && tot_rows > max_vis {
        api.draw_scrollbar(125, base_y, 29, scroll_row as u16, tot_rows as u16, max_vis as u16);
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const TextState) };

    draw_text_body(api, st);

    // Bottom key badges (y = 55, 7px tall, exact standard Farad UI badge geometry)
    let by = if st.show_grid != 0 { 56i16 } else { 55i16 };
    if (st.req_flags & FLAG_DIGITS_ONLY) == 0 {
        let star_hint = nth_packed_slice(b"123\0123\0123\0Sym\0Abc\0", st.mode.min(4));
        let case_hint = nth_packed_slice(b"ABC\0abc\0Abc\0Abc\0Abc\0", st.mode.min(4));
        draw_key_badge(api, 2, by, b"*", star_hint);
        draw_key_badge(api, 46, by, b"#", case_hint);
    }
    let exit_lbl = nth_packed_slice(
        b"Back\0Del\0Clr\0",
        if st.sel_anchor != 0xFF { 2 } else if st.len > 0 { 1 } else { 0 },
    );
    draw_key_badge_right(api, 126, by, b"EXIT", exit_lbl);
    0
}

krx_entry!(page_entry);
