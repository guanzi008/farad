//! P1 Block 1 (`page_picker`): Full-Height 4-Row File Picker Renderer for `hexview.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, icon,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    api.clear();
    let next_dir = nth_packed_slice(DIRS, if st.dir_idx >= 4 { 0 } else { st.dir_idx + 1 });
    if st.file_count == 0 {
        api.draw_text(64, 30, b"Empty Folder", FONT_TOMTHUMB, COLOR_FILL, 1);
        draw_key_badge(api, 2, 56, b"*", next_dir);
        return 1;
    }
    let mut i = 0u8;
    while i < st.file_count {
        let y = 10 + (i as i16) * 11 - st.cur_y;
        if y >= 9 && y < 55 {
            let slot = i.saturating_sub(st.win_base) as usize;
            let (lbl, sz_b): (&[u8], u32) = if i >= st.win_base && slot < WIN_FILES {
                (cstr(unsafe { st.files.get_unchecked(slot) }), unsafe { *st.sizes.get_unchecked(slot) })
            } else {
                (b"...", 0)
            };
            let mut sz = [0u8; 8];
            let p = if sz_b >= 1024 {
                let p = push_u16_dec(&mut sz, 0, ((sz_b + 511) >> 10) as u16, 1);
                set_byte(&mut sz, p, b'K');
                p + 1
            } else {
                let p = push_u16_dec(&mut sz, 0, sz_b as u16, 1);
                set_byte(&mut sz, p, b'B');
                p + 1
            };
            let is_sel = i == st.sel;
            let w = KrxWidget {
                p0: lbl.as_ptr(),
                p1: sz.as_ptr(),
                x: 2,
                y,
                len0: lbl.len() as u16,
                len1: p as u16,
                extra: 0,
                w: 120,
                h: 11,
                a: if is_sel { 1 | 2 } else { 0 },
                b: icon::FILE_BIN,
                _pad: [0; 2],
            };
            let _ = api.call_op(
                Op::UiWidget,
                KRX_WIDGET_MENU_ITEM as usize,
                &raw const w as usize,
                0,
            );
        }
        i += 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    if st.file_count > 4 {
        api.draw_scrollbar(
            125,
            10,
            44,
            st.cur_y.max(0) as u16,
            (st.file_count as u16) * 11,
            44,
        );
    }
    draw_key_badge(api, 2, 56, b"*", next_dir);
    draw_key_badge_right(api, 126, 56, b"M", b"Open");
    1
}

krx_entry!(page_entry);
