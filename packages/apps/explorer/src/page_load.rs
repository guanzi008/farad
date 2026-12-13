//! P1 Block 3: File Path Builder & Preview Loader for `explorer.krx`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if _cmd == CMD_INIT_PICKER {
        st.pick_caller_len = api.ipc_handoff_take(5, &mut st.pick_caller) as u8;
        return 1;
    }
    let idx = (st.sel as usize).min(MAX_ITEMS - 1);
    let ent = unsafe { *st.items.get_unchecked(idx) };
    fill_bytes(&mut st.cur_path, 0);
    let mut p = 0usize;
    if st.cur_dir_len > 0 {
        p = copy_bytes(&mut st.cur_path, 0, subslice(&st.cur_dir, 0, st.cur_dir_len as usize));
    }
    set_byte(&mut st.cur_path, p, b'/');
    let end = copy_bytes(&mut st.cur_path, p + 1, cstr(&ent.name));
    st.cur_path_len = end as u8;
    st.detail_size = ent.size;
    st.is_dir_sel = ent.is_dir;

    fill_bytes(&mut st.preview, 0);
    st.preview_len = 0;
    if st.is_dir_sel == 0 {
        let path = subslice(&st.cur_path, 0, end);
        if _cmd == CMD_OPEN_HEX || (_cmd == CMD_LOAD_DETAIL && st.pick_caller_len > 0) {
            let sz = st.detail_size;
            set_byte(&mut st.sheet_buf, 0, (sz & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 1, ((sz >> 8) & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 2, ((sz >> 16) & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 3, ((sz >> 24) & 0xFF) as u8);
            let hend = copy_bytes(&mut st.sheet_buf, 4, path);
            let _ = api.ipc_handoff_put(4, subslice(&st.sheet_buf, 0, hend));
            let target = if _cmd == CMD_OPEN_HEX {
                b"/apps/hexview.krx" as &[u8]
            } else {
                subslice(&st.pick_caller, 0, st.pick_caller_len as usize)
            };
            if api.launch_pkg(target) {
                st.preview_mode = 255;
            } else {
                api.show_toast(b"App not installed", 1100);
            }
            return 1;
        }
        // Image & animation viewing intent: open supported formats directly in Gallery
        if _cmd == CMD_LOAD_DETAIL
            && st.preview_off == 0
            && (ends_with_ci(path, b".anm")
                || ends_with_ci(path, b".gif")
                || ends_with_ci(path, b".rle")
                || ends_with_ci(path, b".bmp")
                || ends_with_ci(path, b".pbm")
                || ends_with_ci(path, b".raw")
                || ends_with_ci(path, b".fb")
                || ends_with_ci(path, b".spl")
                || ends_with_ci(path, b".kbm")
                || ends_with_ci(path, b".img"))
        {
            let _ = api.ipc_handoff_put(7, path);
            if api.launch_pkg(b"/apps/gallery.krx") {
                st.preview_mode = 255;
                return 1;
            }
        }
        // Default binary/file inspection intent: delegate directly to HexView if installed
        if _cmd == CMD_LOAD_DETAIL && st.preview_off == 0 {
            let sz = st.detail_size;
            set_byte(&mut st.sheet_buf, 0, (sz & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 1, ((sz >> 8) & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 2, ((sz >> 16) & 0xFF) as u8);
            set_byte(&mut st.sheet_buf, 3, ((sz >> 24) & 0xFF) as u8);
            let hend = copy_bytes(&mut st.sheet_buf, 4, path);
            let _ = api.ipc_handoff_put(4, subslice(&st.sheet_buf, 0, hend));
            if api.launch_pkg(b"/apps/hexview.krx") {
                st.preview_mode = 255;
                return 1;
            }
        }
        let n = api.read_file_at(path, st.preview_off, &mut st.preview);
        if n > 0 {
            st.preview_len = (n as usize).min(160) as u8;
        }
    }
    1
}

krx_entry!(page_entry);
