//! P1 Block 1: `/ext/fw` & `/ext/peer` Browser for `buddy.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxDirEntry, KrxWidget, Op, icon, krx_entry,
};
use shared::*;

fn scan_dir(api: &KrxApiTable, st: &mut BuddyState) {
    let dir: &[u8] = if st.mode == MODE_FLASH_FW {
        b"/ext/fw"
    } else {
        b"/ext/peer"
    };
    let mut ent = KrxDirEntry {
        name: [0; 24],
        size: 0,
        is_dir: 0,
        _pad: 0,
        ino: 0,
    };
    st.file_count = 0;
    let mut off = 0u32;
    while (st.file_count as usize) < MAX_FILES
        && api.list_dir_page(dir, off, core::slice::from_mut(&mut ent)) > 0
    {
        off += 1;
        if ent.is_dir != 0 {
            continue;
        }
        let nm = cstr(&ent.name);
        let mut start = 0usize;
        let mut i = 0usize;
        while i < nm.len() {
            if byte_at(nm, i) == b'/' {
                start = i + 1;
            }
            i += 1;
        }
        let dst = unsafe { st.files.get_unchecked_mut(st.file_count as usize) };
        fill_bytes(&mut dst.name, 0);
        let _ = copy_bytes(&mut dst.name, 0, subslice(nm, start, nm.len()));
        dst.size = ent.size;
        st.file_count += 1;
    }
    st.file_sel = 0;
    st.file_top = 0;
    st.cur_y = 0;
    st.target_y = 0;
}

fn render_files(api: &KrxApiTable, st: &BuddyState) {
    if st.file_count == 0 {
        let msg: &[u8] = if st.mode == MODE_FLASH_FW {
            b"No images in /ext/fw"
        } else {
            b"No backups in /ext/peer"
        };
        api.draw_text(64, 34, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        return;
    }
    let ic = if st.mode == MODE_FLASH_FW {
        icon::FILE_FW
    } else {
        icon::FILE_CALIB
    };
    let mut i = 0u8;
    while i < st.file_count {
        let y = 10 + (i as i16) * ROW_STEP_Y - st.cur_y;
        if y > -12 && y < 64 {
            let row = unsafe { st.files.get_unchecked(i as usize) };
            let name = cstr(&row.name);
            let mut sbuf = [0u8; 10];
            let sz = fmt_kb(row.size, &mut sbuf);
            let w = KrxWidget {
                x: 2,
                y,
                w: 120,
                h: 13,
                a: u8::from(i == st.file_sel),
                b: ic,
                extra: 0,
                _pad: [0; 2],
                p0: name.as_ptr(),
                len0: name.len() as u16,
                p1: sz.as_ptr(),
                len1: sz.len() as u16,
            };
            let _ = api.call_op(
                Op::UiWidget,
                KRX_WIDGET_MENU_ITEM as usize,
                (&w as *const KrxWidget) as usize,
                0,
            );
        }
        i += 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.file_count > 4 {
        api.draw_scrollbar(
            125,
            10,
            52,
            st.cur_y.max(0) as u16,
            (st.file_count as u16) * (ROW_STEP_Y as u16),
            52,
        );
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    if cmd == CMD_SCAN {
        scan_dir(api, unsafe { &mut *(param as *mut BuddyState) });
    } else {
        render_files(api, unsafe { &*(param as *const BuddyState) });
    }
    1
}

krx_entry!(page_entry);
