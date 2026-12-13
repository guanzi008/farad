//! P1 v2 Block 1 (`PAGE_GRID`): Smooth Pixel-Scrolled Grid/Large/List Views & Clean Footer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
};
use shared::*;

#[inline(never)]
fn box_draw(api: &KrxApiTable, x: i16, y: i16, wh_cf: u32) {
    let w = (wh_cf & 0xFF) as u8;
    let h = ((wh_cf >> 8) & 0xFF) as u8;
    let c = ((wh_cf >> 16) & 1) as u8;
    if (wh_cf & (1 << 24)) != 0 {
        api.fill_rect(x, y, w, h, c);
    } else {
        api.draw_rect(x, y, w, h, c);
    }
}

#[inline(always)]
const fn box_arg(w: u8, h: u8, c: u8, fill: bool) -> u32 {
    (w as u32) | ((h as u32) << 8) | ((c as u32) << 16) | ((fill as u32) << 24)
}

#[inline(never)]
fn txt_tt(api: &KrxApiTable, xy: u32, s: &[u8], flags: u8) {
    api.draw_text(
        (xy & 0xFFFF) as i16,
        (xy >> 16) as i16,
        s,
        FONT_TOMTHUMB,
        flags & 1,
        if (flags & 2) != 0 { ALIGN_CENTER } else { ALIGN_LEFT },
    );
}

#[inline(always)]
const fn xy_arg(x: i16, y: i16) -> u32 {
    (x as u16 as u32) | ((y as u16 as u32) << 16)
}

#[inline(never)]
fn draw_thumb_cell(api: &KrxApiTable, st: &GalleryState, i: u8, bxy: u32) {
    let bx = (bxy & 0xFFFF) as i16;
    let by = (bxy >> 16) as i16;
    let ready = unsafe { *st.thumb_ready.get_unchecked(i as usize) };
    if ready == 1 {
        let bmp = unsafe { st.thumbs.get_unchecked(i as usize) };
        api.draw_bitmap(bx, by, THUMB_W as u8, THUMB_H as u8, bmp);
        if unsafe { *st.fmts.get_unchecked(i as usize) } == FMT_ANIM {
            // Crisp bordered/inverted 7x7 Play (▶) badge on animated thumbnail
            const PLAY_7: [u8; 7] = [0x7C, 0xFE, 0xDE, 0xC6, 0xDE, 0xFE, 0x7C];
            let px = bx + 12;
            let py = by + 4;
            box_draw(api, px - 1, py - 1, box_arg(9, 9, COLOR_CLEAR, true));
            api.draw_bitmap(px, py, 7, 7, &PLAY_7);
        }
    } else {
        let tag: &[u8] = if ready == 2 { b"!" } else { b"..." };
        txt_tt(api, xy_arg(bx + 16, by + 10), tag, COLOR_FILL | 2);
    }
}

#[inline(never)]
fn draw_cursor_frame(api: &KrxApiTable, sx: i16, sy: i16, wh: u16) {
    let w = (wh & 0xFF) as u8;
    let h = (wh >> 8) as u8;
    if sy + (h as i16) > 8 && sy < 53 {
        box_draw(api, sx - 2, sy - 2, box_arg(w + 4, h + 4, COLOR_FILL, true));
        box_draw(api, sx + 1, sy + 1, box_arg(w - 2, h - 2, COLOR_CLEAR, true));
    }
}

#[inline(never)]
fn draw_card_border(api: &KrxApiTable, x: i16, y: i16, wh_fl: u32) {
    let w = (wh_fl & 0xFF) as u8;
    let h = ((wh_fl >> 8) & 0xFF) as u8;
    let is_sel = (wh_fl & (1 << 16)) != 0;
    let checked = (wh_fl & (1 << 17)) != 0;
    if !is_sel {
        box_draw(api, x, y, box_arg(w, h, COLOR_FILL, false));
        if checked {
            box_draw(api, x - 1, y - 1, box_arg(w + 2, h + 2, COLOR_FILL, false));
        }
    }
    if checked {
        const CHK_7: [u8; 7] = [0xFE, 0xFE, 0xF6, 0xCA, 0xDC, 0xFE, 0xFE];
        api.draw_bitmap(x + (w as i16) - 8, y + 1, 7, 7, &CHK_7);
    }
}

fn render_grid(api: &KrxApiTable, st: &mut GalleryState) {
    if st.count == 0 {
        let msg: &[u8] = if st.scanned == 0 { b"Loading..." } else { b"No images yet" };
        txt_tt(api, xy_arg(64, 30), msg, COLOR_FILL | 2);
        if st.scanned != 0 {
            txt_tt(api, xy_arg(64, 40), b"Capture via Buttons", COLOR_FILL | 2);
        }
        draw_key_badge_right(api, 125, 55, b"E", b"Back");
        return;
    }

    let layout = st.layout_mode;
    let multi = st.sel_mask != 0;
    let (content_h, view_h): (u16, u16) = if layout == LAYOUT_LIST {
        ((st.count as u16) * 13, 42)
    } else if layout == LAYOUT_LARGE {
        ((((st.count as u16) + 1) >> 1) * 40, 40)
    } else if st.count > 6 {
        (66, 44)
    } else {
        (44, 44)
    };
    let has_sb = content_h > view_h;
    let list_w: u8 = if has_sb { 120 } else { 124 };
    let grid_x0: i16 = if has_sb { 5 } else { 7 };

    // 1. Gliding high-contrast cursor frame (3 px boldest border)
    let sx = st.sel_x;
    let sy = st.sel_y - st.cur_y;
    if layout == LAYOUT_LIST {
        if sy + 12 > 8 && sy < 53 {
            box_draw(api, 2, sy - 1, box_arg(list_w, 12, COLOR_FILL, true));
            api.clear_corners(2, sy - 1, list_w, 12);
        }
    } else if layout == LAYOUT_LARGE {
        draw_cursor_frame(api, sx, sy, 54 | (35 << 8));
    } else {
        draw_cursor_frame(api, sx, sy, 34 | (18 << 8));
    }

    // 2. Render items with true pixel-level scrolling (masked cleanly at y=0..8 and y=53..64)
    let mut i = 0u8;
    while i < st.count {
        let checked = (st.sel_mask & (1u8 << (i & 7))) != 0;
        let is_sel = i == st.sel;
        let card_fl = ((is_sel as u32) << 16) | ((checked as u32) << 17);
        if layout == LAYOUT_LIST {
            let ty = 10 + (i as i16) * 13 - st.cur_y;
            if ty + 12 > 8 && ty < 53 {
                if checked && !is_sel {
                    box_draw(api, 2, ty - 1, box_arg(list_w, 12, COLOR_FILL, false));
                }
                let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
                let name = unsafe { st.names.get_unchecked(i as usize) };
                let nlen = cstr_len(name);
                let tx_lbl = if multi {
                    box_draw(api, 5, ty + 2, box_arg(5, 5, fg, checked));
                    13
                } else {
                    box_draw(api, 5, ty + 1, box_arg(8, 7, fg, false));
                    box_draw(api, 7, ty + 5, box_arg(4, 2, fg, true));
                    16
                };
                txt_tt(api, xy_arg(tx_lbl, ty + 7), subslice(name, 0, nlen), fg);
            }
        } else if layout == LAYOUT_LARGE {
            let col = (i & 1) as i16;
            let row = (i >> 1) as i16;
            let tx = grid_x0 + col * 60;
            let ty = 13 + row * 40 - st.cur_y;
            if ty + 35 > 8 && ty < 53 {
                box_draw(api, tx + 10, ty + 3, box_arg(34, 18, COLOR_FILL, false));
                draw_thumb_cell(api, st, i, xy_arg(tx + 11, ty + 4));
                let name = unsafe { st.names.get_unchecked(i as usize) };
                txt_tt(
                    api,
                    xy_arg(tx + 27, ty + 31),
                    subslice(name, 0, cstr_len(name).min(12)),
                    COLOR_FILL | 2,
                );
                draw_card_border(api, tx, ty, 54 | (35 << 8) | card_fl);
            }
        } else {
            const GR_RC: [u8; 8] = [0x00, 0x01, 0x02, 0x10, 0x11, 0x12, 0x20, 0x21];
            let rc = unsafe { *GR_RC.get_unchecked((i as usize) & 7) };
            let tx = grid_x0 + ((rc & 3) as i16) * 40;
            let ty = 10 + ((rc >> 4) as i16) * 22 - st.cur_y;
            if ty + 18 > 8 && ty < 53 {
                draw_thumb_cell(api, st, i, xy_arg(tx + 1, ty + 1));
                draw_card_border(api, tx, ty, 34 | (18 << 8) | card_fl);
            }
        }
        i += 1;
    }

    // Clean top mask & proportional scrollbar (zero division!)
    box_draw(api, 0, 0, box_arg(128, 8, COLOR_CLEAR, true));
    if has_sb {
        api.draw_scrollbar(125, 9, 43, st.cur_y.max(0) as u16, content_h, view_h);
    }

    // Clean, clutter-free footer: filename or "N selected" on left, single M badge on right
    box_draw(api, 0, 53, box_arg(128, 11, COLOR_CLEAR, true));
    box_draw(api, 0, 53, box_arg(128, 1, COLOR_FILL, true));
    if multi {
        set_byte(&mut st.fmt_buf, 0, b'0' + (st.sel_mask.count_ones() as u8));
        let p = copy_bytes(&mut st.fmt_buf, 1, b" selected");
        txt_tt(api, xy_arg(3, 61), subslice(&st.fmt_buf, 0, p), COLOR_FILL);
    } else {
        let sel_name = unsafe { st.names.get_unchecked(st.sel as usize) };
        txt_tt(api, xy_arg(3, 61), subslice(sel_name, 0, cstr_len(sel_name)), COLOR_FILL);
    }
    let right_lbl: &[u8] = if st.pick_mode != 0 {
        b"Pick"
    } else if multi {
        b"Mark"
    } else {
        b"View"
    };
    draw_key_badge_right(api, 125, 55, b"M", right_lbl);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut GalleryState) };
    render_grid(api, st);
    1
}

krx_entry!(page_entry);
