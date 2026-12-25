//! Block 1: Resizable Animated Icon Grid (`3x2` Standard / `4x2` Compact / `2x2` Large).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, prop,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let d = st.cfg.grid_density;
    let cols = grid_cols(d);
    let per_page = cols << 1;
    let total_pages = grid_page_of(total + per_page - 1, d).max(1);
    let page = grid_page_of(st.sel, d);
    let start_idx = page * per_page;
    let end_idx = (start_idx + per_page).min(total);
    let single = u8::from(total_pages == 1);
    let tile_h = 25 + single;
    let anim = effective_anim(st);
    let hop = i16::from(
        anim != 0 && st.cfg.icon_bob != 0 && st.pressed == 0 && ((st.tick >> 3) & 1) == 1,
    );
    let slide_x = st.page_slide_q4 >> 4;

    // 1. Smoothly gliding & width-morphing selection capsule
    let cx = (st.sel_x_q4 >> 4) + slide_x;
    let cy = st.sel_y_q4 >> 4;
    let cw = (st.sel_w_q4 >> 4).clamp(24, 64) as u8;
    if st.pressed != 0 {
        api.draw_rect(cx, cy, cw, tile_h, COLOR_FILL);
        api.clear_corners(cx, cy, cw, tile_h);
    } else {
        api.fill_rect(cx, cy, cw, tile_h, COLOR_FILL);
        api.clear_corners(cx, cy, cw, tile_h);
    }

    // 2. Render tiles for current grid density
    let mut idx = start_idx;
    while idx < end_idx {
        let rel = idx - start_idx;
        let stagger = if st.intro_prog < 16 && anim != 0 {
            let need = (rel as u8) * 2;
            let rem = (16u8.saturating_sub(st.intro_prog)).saturating_sub(need);
            (rem as i16) >> 1
        } else {
            0
        };
        let (gx, gy, gw) = grid_tile_rect(st, idx);
        let tx = gx + slide_x;
        let ty = gy + stagger;
        let is_sel = idx == st.sel;
        let is_torch = idx + 1 == total;
        let is_radio = idx == 0;
        let fg = if is_sel && st.pressed == 0 {
            COLOR_CLEAR
        } else {
            COLOR_FILL
        };

        if st.show_nums != 0 {
            let n = [b'1' + rel as u8];
            api.draw_text(tx + 3, ty + 6, &n, FONT_TOMTHUMB, fg, ALIGN_LEFT);
        }
        if st.cfg.live_badges != 0 {
            if is_torch && torch_on {
                let pulse = (st.tick >> 2) & 1;
                api.fill_rect(tx + gw - 6, ty + 2, 3, 3, fg);
                if pulse != 0 {
                    api.fill_rect(tx + gw - 8, ty + 3, 1, 1, fg);
                    api.fill_rect(tx + gw - 5, ty + 6, 1, 1, fg);
                }
            }
            if is_radio && st.rf_active != 0 {
                let w = 2 + ((st.tick >> 2) & 1);
                api.fill_rect(tx + gw - 5, ty + 3, 2, 2, fg);
                api.fill_rect(tx + gw - 7, ty + 2, 1, w, fg);
            }
        }

        let icon_x = if d == GRID_2X2 {
            tx + 4
        } else {
            tx + ((gw - 16) >> 1)
        };
        let icon_y = if d == GRID_2X2 {
            ty + 4 - if is_sel { hop } else { 0 }
        } else {
            ty + if st.show_labels != 0 { 2 } else { 5 } - if is_sel { hop } else { 0 }
        };
        api.draw_bitmap_color(icon_x, icon_y, 16, 16, item_icon_16(st, idx), fg);

        if st.show_labels != 0 {
            let raw_lbl = if is_torch && torch_on {
                b"Torch*"
            } else {
                item_title(st, idx)
            };
            if d == GRID_2X2 {
                // Spacious 2x2 Large layout: auto-fit font so long titles never overflow tile
                let font = if raw_lbl.len() <= 6 {
                    FONT_MUMATRIX
                } else {
                    FONT_TOMTHUMB
                };
                api.draw_text(
                    tx + 23,
                    ty + 15,
                    subslice(raw_lbl, 0, 9),
                    font,
                    fg,
                    ALIGN_LEFT,
                );
            } else {
                let max_ch = if d == GRID_4X2 { 7 } else { 9 };
                api.draw_text(
                    tx + (gw >> 1),
                    ty + (tile_h as i16) - 2,
                    subslice(raw_lbl, 0, max_ch),
                    FONT_TOMTHUMB,
                    fg,
                    ALIGN_CENTER,
                );
            }
        }
        idx += 1;
    }

    // 3. Page indicator pills
    if total_pages > 1 {
        let vis = total_pages.min(9);
        let first = page.saturating_sub(4).min(total_pages - vis);
        let mut x = 64i16 - (((vis as i16 - 1) * 5 + 8) >> 1);
        let mut i = 0u16;
        while i < vis {
            let p = first + i;
            let w: u8 = if p == page { 8 } else { 2 };
            api.fill_rect(x, 61, w, 2, COLOR_FILL);
            x += (w as i16) + 3;
            i += 1;
        }
    }

    if st.intro_prog < 12 && st.cfg.page_trans != 2 {
        api.fill_rect_dither(0, 8, 128, 56, (16u8.saturating_sub(st.intro_prog)) << 4);
    }
    0
}

krx_entry!(block_entry);
