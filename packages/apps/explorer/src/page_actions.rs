//! P1 Block 4: File Action Sheet, Copy-to-/user/ & Protected Delete for `explorer.krx`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

fn build_selected_path(st: &mut State, ent: &FileEntry) {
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
}

#[inline(never)]
fn toast(api: &KrxApiTable, s: &[u8]) {
    api.show_toast(s, 1100);
}

fn open_sheet(api: &KrxApiTable, st: &mut State) {
    let path = subslice(&st.cur_path, 0, st.cur_path_len as usize);
    let is_app = ends_with_ci(path, b".krx") || ends_with_ci(path, b".mod");
    let tlen = copy_bytes(&mut st.sheet_buf, 0, b"File Actions");
    let head: &[u8] = if is_app {
        b"Launch App\0Inspect File\0"
    } else {
        b"Inspect File\0Open HexView\0"
    };
    let p = copy_bytes(&mut st.sheet_buf, 16, head);
    let oend = copy_bytes(&mut st.sheet_buf, p, b"Copy to /user/\0Delete File\0Refresh\0");
    api.show_sheet(
        MODAL_ACTIONS,
        subslice(&st.sheet_buf, 0, tlen),
        subslice(&st.sheet_buf, 16, oend),
        0,
        false,
    );
}

fn copy_to_user(api: &KrxApiTable, st: &mut State, ent: &FileEntry) {
    if st.detail_size > 128 {
        toast(api, b"Quick copy max 128 B");
        return;
    }
    let mut dst_path = [0u8; 32];
    let p = copy_bytes(&mut dst_path, 0, b"/user/");
    let end = copy_bytes(&mut dst_path, p, cstr(&ent.name));
    let src = subslice(&st.cur_path, 0, st.cur_path_len as usize);
    let dst = subslice(&dst_path, 0, end);
    let n = api.read_file_at(src, 0, &mut st.sheet_buf);
    if n < 0 {
        toast(api, b"Read failed");
        return;
    }
    let ok = api.write_file(dst, subslice(&st.sheet_buf, 0, (n as usize).min(128)));
    toast(api, if ok { b"Copied to /user/" } else { b"Copy failed" });
}

fn prompt_delete(api: &KrxApiTable, st: &mut State) {
    let path = subslice(&st.cur_path, 0, st.cur_path_len as usize);
    if is_sys_path(path) {
        toast(api, b"System files are protected");
        return;
    }
    let tlen = copy_bytes(&mut st.sheet_buf, 0, b"Delete File?");
    let mut bp = copy_bytes(&mut st.sheet_buf, 16, b"Permanently deletes:\n");
    bp = copy_bytes(&mut st.sheet_buf, bp, path);
    let oend = copy_bytes(&mut st.sheet_buf, 96, b"Hold");
    let cend = copy_bytes(&mut st.sheet_buf, 108, b"Cancel");
    api.show_confirm(
        MODAL_DEL,
        subslice(&st.sheet_buf, 0, tlen),
        subslice(&st.sheet_buf, 16, bp),
        subslice(&st.sheet_buf, 96, oend),
        subslice(&st.sheet_buf, 108, cend),
        1000,
    );
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    let Some(ent_ref) = st.entry_at(st.sel) else {
        return 0;
    };
    let ent = *ent_ref;
    build_selected_path(st, &ent);
    if cmd == CMD_OPEN_SHEET {
        open_sheet(api, st);
    } else if cmd == CMD_COPY_USER {
        copy_to_user(api, st, &ent);
    } else if cmd == CMD_PROMPT_DEL {
        prompt_delete(api, st);
    }
    1
}

krx_entry!(page_entry);
