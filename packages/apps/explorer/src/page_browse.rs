//! P1 Block 1: Kinetic Directory Browser Renderer for `explorer.krx`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, krx_entry,
};
use shared::*;

fn render_list(api: &KrxApiTable, st: &State) {
    if st.total_count == 0 {
        api.draw_text(64, 30, b"Folder is empty", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 39, b"Press EXIT to go up", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    } else {
        let mut wi = 0u8;
        while wi < st.win_len {
            let global_idx = st.win_start + wi as u16;
            let y = 10 + (global_idx as i32) * (ROW_STEP_Y as i32) - st.cur_y;
            if y >= 9 && y < 55 {
                let ent = unsafe { st.items.get_unchecked(wi as usize) };
                let name = cstr(&ent.name);
                let mut sbuf = [0u8; 10];
                let val = if ent.is_dir != 0 {
                    if st.cur_dir_len == 0 {
                        if ent.size == COUNT_PENDING {
                            b"..." as &[u8]
                        } else {
                            let p = push_u16_dec(&mut sbuf, 0, ent.size.min(9999) as u16, 1);
                            subslice(&sbuf, 0, p)
                        }
                    } else {
                        b"DIR" as &[u8]
                    }
                } else {
                    fmt_size(ent.size, &mut sbuf)
                };
                let flags = u8::from(global_idx == st.sel) | if ent.is_dir != 0 { 1 << 1 } else { 0 };
                let w = KrxWidget {
                    x: 2,
                    y: y as i16,
                    w: 120,
                    h: 11,
                    a: flags,
                    b: ent.icon_id,
                    extra: 0,
                    _pad: [0; 2],
                    p0: name.as_ptr(),
                    len0: name.len() as u16,
                    p1: val.as_ptr(),
                    len1: val.len() as u16,
                };
                let _ = api.call_op(
                    Op::UiWidget,
                    KRX_WIDGET_MENU_ITEM as usize,
                    (&w as *const KrxWidget) as usize,
                    0,
                );
            }
            wi += 1;
        }
    }

    // Clear top status strip & bottom action bar cleanly
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    if st.total_count as usize > WINDOW_ROWS {
        let total_px = (st.total_count as u32) * (ROW_STEP_Y as u32);
        if total_px <= 65535 {
            api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, total_px as u16, 44);
        } else {
            api.draw_scrollbar(125, 10, 44, st.top, st.total_count, WINDOW_ROWS as u16);
        }
    }

    if st.cur_dir_len == 0 {
        draw_key_badge(api, 2, 56, b"*", b"Rescan");
        draw_key_badge_right(api, 126, 56, b"M", b"Open");
    } else {
        draw_key_badge(api, 2, 56, b"*", b"Actions");
        let open_lbl = if st.entry_at(st.sel).map_or(false, |e| e.is_dir != 0) {
            b"Open" as &[u8]
        } else if st.pick_caller_len > 0 {
            b"Pick" as &[u8]
        } else {
            b"Inspect" as &[u8]
        };
        draw_key_badge_right(api, 126, 56, b"M", open_lbl);
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    render_list(api, unsafe { &*(param as *const State) });
    1
}

krx_entry!(page_entry);
