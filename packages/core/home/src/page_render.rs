//! Block 1: Dual-mode Grid (`3x2` `16x16` icons) + List (`KRX_WIDGET_MENU_ITEM`) renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, FONT_TOMTHUMB, KrxApiTable,
    icon, krx_entry, prop,
};
use shared::*;

const ICON_16_RADIO: [u8; 32] = [
    0x30, 0x00, 0x30, 0x00, 0x30, 0x30, 0x30, 0x78, 0x7F, 0xFE, 0xFF, 0xFF, 0xC0, 0x03, 0xCF, 0xF3,
    0xC0, 0x03, 0xFF, 0xFF, 0xEC, 0x37, 0xFF, 0xFF, 0xEC, 0x37, 0xFF, 0xFF, 0x7F, 0xFE, 0x00, 0x00,
];
const ICON_16_SETTINGS: [u8; 32] = [
    0x00, 0x00, 0x03, 0xC0, 0x33, 0xCC, 0x7F, 0xFE, 0x3C, 0x3C, 0xF3, 0xCF, 0xF4, 0x2F, 0xF4, 0x2F,
    0xF3, 0xCF, 0x3C, 0x3C, 0x7F, 0xFE, 0x33, 0xCC, 0x03, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];
const ICON_16_TORCH: [u8; 32] = [
    0x00, 0x00, 0x31, 0x8C, 0x11, 0x88, 0x00, 0x00, 0x7F, 0xFE, 0xC0, 0x03, 0xFF, 0xFF, 0x7F, 0xFE,
    0x1F, 0xF8, 0x07, 0xE0, 0x06, 0x60, 0x07, 0xE0, 0x07, 0xE0, 0x07, 0xE0, 0x03, 0xC0, 0x00, 0x00,
];
const ICON_16_APPS: [u8; 32] = [
    0x00, 0x00, 0x07, 0x80, 0x0F, 0xC0, 0x7F, 0xFC, 0x7F, 0xFC, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF,
    0x7F, 0xFF, 0x7F, 0xFC, 0x78, 0x7C, 0x70, 0x3C, 0x78, 0x7C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

fn item_title<'a>(st: &'a State, idx: u16) -> &'a [u8] {
    let total = total_len(st);
    if idx == 0 {
        b"Radio"
    } else if idx == 1 {
        b"Settings"
    } else if idx + 1 == total {
        b"Torch"
    } else {
        let app_i = idx - 2;
        if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
            cstr(&st.items[(app_i - st.win_start) as usize].title)
        } else {
            b"App"
        }
    }
}

fn item_icon_16<'a>(st: &'a State, idx: u16) -> &'a [u8; 32] {
    let total = total_len(st);
    if idx == 0 {
        &ICON_16_RADIO
    } else if idx == 1 {
        &ICON_16_SETTINGS
    } else if idx + 1 == total {
        &ICON_16_TORCH
    } else {
        let app_i = idx - 2;
        if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
            let it = &st.items[(app_i - st.win_start) as usize];
            if it.has_i16 != 0 {
                return &it.icon_16;
            }
        }
        &ICON_16_APPS
    }
}

fn render_grid(api: &KrxApiTable, st: &State) {
    let total = total_len(st);
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let total_pages = div6(total + 5).max(1);
    let page = div6(st.sel);
    let start_idx = page * 6;
    let end_idx = (start_idx + 6).min(total);
    let single = u8::from(total_pages == 1);
    let tile_h = 25 + single;
    let hop = i16::from(st.pressed == 0 && ((st.tick >> 3) & 1) == 1);

    let mut idx = start_idx;
    while idx < end_idx {
        let rel = idx - start_idx;
        let (col, row) = if rel >= 3 { (rel - 3, 1i16) } else { (rel, 0i16) };
        let tx = 2 + (col as i16) * 42;
        let ty = 8 + single as i16 + row * ((tile_h as i16) + 1);
        let is_sel = idx == st.sel;
        let is_torch = idx + 1 == total;
        let fg = if is_sel {
            if st.pressed != 0 {
                api.draw_rect(tx, ty, 40, tile_h, COLOR_FILL);
                api.clear_corners(tx, ty, 40, tile_h);
                COLOR_FILL
            } else {
                api.fill_rect(tx, ty, 40, tile_h, COLOR_FILL);
                api.clear_corners(tx, ty, 40, tile_h);
                COLOR_CLEAR
            }
        } else {
            COLOR_FILL
        };

        if st.show_nums != 0 {
            let d = [b'1' + rel as u8];
            api.draw_text(tx + 3, ty + 6, &d, FONT_TOMTHUMB, fg, ALIGN_LEFT);
        }
        if is_torch && torch_on {
            api.fill_rect(tx + 34, ty + 2, 3, 3, fg);
        }
        let iy = ty + if st.show_labels != 0 { 2 } else { 5 } - if is_sel { hop } else { 0 };
        api.draw_bitmap_color(tx + 12, iy, 16, 16, item_icon_16(st, idx), fg);
        if st.show_labels != 0 {
            let lbl = if is_torch && torch_on {
                b"Torch*"
            } else {
                item_title(st, idx)
            };
            api.draw_text(
                tx + 20,
                ty + (tile_h as i16) - 2,
                lbl,
                FONT_TOMTHUMB,
                fg,
                ALIGN_CENTER,
            );
        }
        idx += 1;
    }

    if total_pages > 1 {
        let vis = total_pages.min(9);
        let first = page.saturating_sub(4).min(total_pages - vis);
        let mut x = 64i16 - (((vis as i16 - 1) * 5 + 8) >> 1);
        let mut d = 0u16;
        while d < vis {
            let p = first + d;
            let w: u8 = if p == page { 8 } else { 2 };
            api.fill_rect(x, 61, w, 2, COLOR_FILL);
            x += (w as i16) + 3;
            d += 1;
        }
    }
}

fn render_list(api: &KrxApiTable, st: &State) {
    let total = total_len(st);
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let start = st.top;
    let end = (start + 4).min(total);
    let mut i = start;
    while i < end {
        let y = 9 + ((i - start) as i16) * 13;
        let is_sel = i == st.sel;
        let title = item_title(st, i);
        let val: &[u8] = if i + 1 == total && torch_on { b"ON" } else { b"" };
        let ic = if i == 0 {
            icon::APP_RADIO
        } else if i == 1 {
            icon::APP_SETTINGS
        } else if i + 1 == total {
            icon::APP_TORCH
        } else {
            let app_i = i - 2;
            if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
                st.items[(app_i - st.win_start) as usize].icon_id
            } else {
                icon::APPS
            }
        };
        let mut flags = if is_sel { 0x03u8 } else { 0u8 };
        if is_sel && st.pressed != 0 {
            flags |= 0x04;
        }
        api.draw_menu_item(y, title, val, ic, flags);
        if i >= 2 && i + 1 < total {
            let app_i = i - 2;
            if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
                let it = &st.items[(app_i - st.win_start) as usize];
                if it.has_i8 != 0 {
                    let filled = is_sel && st.pressed == 0;
                    api.fill_rect(5, y + 2, 8, 8, if filled { COLOR_FILL } else { COLOR_CLEAR });
                    api.draw_bitmap_color(
                        5,
                        y + 2,
                        8,
                        8,
                        &it.icon_8,
                        if filled { COLOR_INVERT } else { COLOR_FILL },
                    );
                }
            }
        }
        i += 1;
    }
    if total > 4 {
        let mut num = 52u16 * 4;
        let mut thumb_h = 0u16;
        while num >= total {
            num -= total;
            thumb_h += 1;
        }
        let th = thumb_h.clamp(6, 52);
        let travel = 52 - th;
        let max_top = total - 4;
        let mut pos = travel * start;
        let mut off = 0i16;
        while pos >= max_top {
            pos -= max_top;
            off += 1;
        }
        api.fill_rect(126, 9 + off, 2, th as u8, COLOR_FILL);
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    if st.is_list != 0 {
        render_list(api, st);
    } else {
        render_grid(api, st);
    }
    0
}

krx_entry!(block_entry);
