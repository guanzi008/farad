//! P1 Block 0 (`page_scan`): Directory Scanner & File Opener for `hexview.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry, nth_packed_slice};
use shared::*;

fn scan_dir(api: &KrxApiTable, st: &mut State, reset: bool) {
    let dir = nth_packed_slice(DIRS, st.dir_idx);
    let mut ents = core::mem::MaybeUninit::<[KrxDirEntry; 4]>::uninit();
    let ents = unsafe { ents.assume_init_mut() };
    if reset {
        st.win_base = 0;
        st.sel = 0;
        st.top = 0;
        st.cur_y = 0;
        st.target_y = 0;
    }
    let skip = st.win_base as usize;
    let mut total = 0usize;
    let mut filled = 0usize;
    let mut off = 0u32;
    loop {
        let got = api.list_dir_page(dir, off, ents);
        if got == 0 {
            break;
        }
        off += got as u32;
        let mut ei = 0usize;
        while ei < got {
            let ent = unsafe { ents.get_unchecked(ei) };
            ei += 1;
            if ent.is_dir != 0 {
                continue;
            }
            if total >= skip && filled < WIN_FILES {
                let nm = cstr(&ent.name);
                let mut start = 0usize;
                let mut i = 0usize;
                while i < nm.len() {
                    if byte_at(nm, i) == b'/' {
                        start = i + 1;
                    }
                    i += 1;
                }
                let short = subslice(nm, start, nm.len());
                let dst = unsafe { st.files.get_unchecked_mut(filled) };
                fill_bytes(dst, 0);
                let _ = copy_bytes(dst, 0, short);
                unsafe {
                    *st.sizes.get_unchecked_mut(filled) = ent.size;
                }
                filled += 1;
            }
            total += 1;
        }
    }
    st.file_count = total.min(255) as u8;
    if reset {
        set_title(api, dir);
    }
}

fn open_selected(api: &KrxApiTable, st: &mut State) {
    if st.file_count == 0 {
        return;
    }
    let idx = (st.sel.saturating_sub(st.win_base) as usize).min(WIN_FILES - 1);
    let dir = nth_packed_slice(DIRS, st.dir_idx);
    let mut fbuf = [0u8; 20];
    let flen = copy_bytes(&mut fbuf, 0, cstr(unsafe { st.files.get_unchecked(idx) }));
    let fname = subslice(&fbuf, 0, flen);
    fill_bytes(&mut st.cur_path, 0);
    let p = copy_bytes(&mut st.cur_path, 0, dir);
    set_byte(&mut st.cur_path, p, b'/');
    let end = copy_bytes(&mut st.cur_path, p + 1, fname);
    st.cur_path_len = end as u8;
    st.file_size = unsafe { *st.sizes.get_unchecked(idx) };
    st.cursor = 0;
    st.mark_active = 0;
    st.view = 1;
    st.page_base = 0;
    fill_bytes(&mut st.page, 0);
    let path = subslice(&st.cur_path, 0, end);
    let _ = api.read_file_at(path, 0, &mut st.page);
    set_title(api, fname);
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if cmd == CMD_SCAN_DIR {
        scan_dir(api, st, true);
    } else if cmd == CMD_SLIDE_WIN {
        scan_dir(api, st, false);
    } else if cmd == CMD_OPEN_SEL {
        open_selected(api, st);
    }
    1
}

krx_entry!(page_entry);
