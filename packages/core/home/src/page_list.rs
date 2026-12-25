//! Block 2: Animated Kinetic List View renderer (`view_mode == VIEW_LIST`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, KrxApiTable, icon, krx_entry, prop};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let start = st.top;
    let end = (start + 4).min(total);

    let pill_y = st.sel_y_q4 >> 4;
    let target_y = 9 + (st.sel.saturating_sub(st.top).min(3) as i16) * 13;
    let gliding = pill_y != target_y;
    if gliding {
        api.fill_rect(2, pill_y, 122, 12, COLOR_FILL);
        api.clear_corners(2, pill_y, 122, 12);
    }

    let mut i = start;
    while i < end {
        let y = 9 + ((i - start) as i16) * 13;
        let is_sel = i == st.sel;
        let title = item_title(st, i);
        let val: &[u8] = if i + 1 == total && torch_on {
            b"ON"
        } else if i == 0 && st.rf_active != 0 {
            b"RX"
        } else {
            b""
        };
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
        let mut flags = if is_sel && !gliding { 0x03u8 } else { 0u8 };
        if is_sel && st.pressed != 0 {
            flags |= 0x04;
        }
        api.draw_menu_item(y, title, val, ic, flags);
        if i >= 2 && i + 1 < total {
            let app_i = i - 2;
            if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
                let it = &st.items[(app_i - st.win_start) as usize];
                if it.has_i8 != 0 {
                    let filled = is_sel && !gliding && st.pressed == 0;
                    api.fill_rect(
                        5,
                        y + 2,
                        8,
                        8,
                        if filled { COLOR_FILL } else { COLOR_CLEAR },
                    );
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
        api.draw_scrollbar(126, 9, 52, start, total, 4);
    }

    if st.intro_prog < 12 {
        let cover = 16u8.saturating_sub(st.intro_prog);
        api.fill_rect_dither(0, 8, 128, 56, cover << 4);
    }
    0
}

krx_entry!(block_entry);
