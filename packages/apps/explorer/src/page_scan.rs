//! P1 Block 0: Instant + Gradual Batched Directory Scanner for `explorer.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, icon, krx_entry, nth_packed_slice};
use shared::*;

const BATCH: usize = 4;

fn empty_entry() -> KrxDirEntry {
    KrxDirEntry {
        name: [0; 24],
        size: 0,
        is_dir: 0,
        _pad: 0,
        ino: 0,
    }
}

/// Counts entries in a root folder in a single unbounded kernel syscall.
fn count_dir_fast(api: &KrxApiTable, dir_name: &[u8]) -> u32 {
    let mut path = [0u8; 16];
    set_byte(&mut path, 0, b'/');
    let end = copy_bytes(&mut path, 1, dir_name);
    api.count_dir(subslice(&path, 0, end)) as u32
}

/// Appends one 4-entry batch from `cur_dir` at `win_start + win_len` into `st.items`.
fn scan_sub_batch(api: &KrxApiTable, st: &mut State) {
    if st.scan_pos == SCAN_DONE || (st.win_len as usize) >= WINDOW_CAP {
        st.scan_pos = SCAN_DONE;
        return;
    }
    let dir = subslice(&st.cur_dir, 0, st.cur_dir_len as usize);
    let offset = (st.win_start as u32) + (st.win_len as u32);
    let mut batch = [empty_entry(); BATCH];
    let got = api.list_dir_page(dir, offset, &mut batch);
    let mut bi = 0usize;
    while bi < got && (st.win_len as usize) < WINDOW_CAP {
        let ent = unsafe { batch.get_unchecked(bi) };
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
        if !short.is_empty() {
            let idx = st.win_len as usize;
            let dst = unsafe { st.items.get_unchecked_mut(idx) };
            fill_bytes(&mut dst.name, 0);
            let _ = copy_bytes(&mut dst.name, 0, short);
            dst.size = ent.size;
            dst.is_dir = ent.is_dir;
            dst.icon_id = icon_for_entry(short, ent.is_dir != 0);
            st.win_len += 1;
        }
        bi += 1;
    }
    let end_idx = st.win_start.saturating_add(st.win_len as u16);
    if got < BATCH {
        if end_idx < st.total_count {
            st.total_count = end_idx;
        }
        st.scan_pos = SCAN_DONE;
    } else if (st.win_len as usize) >= WINDOW_CAP || end_idx >= st.total_count {
        st.scan_pos = SCAN_DONE;
    } else {
        st.scan_pos = st.win_len;
    }
}

fn scan_start(api: &KrxApiTable, st: &mut State) {
    st.total_count = 0;
    st.win_start = 0;
    st.win_len = 0;
    st.sel = 0;
    st.top = 0;
    st.cur_y = 0;
    st.target_y = 0;

    if st.cur_dir_len == 0 {
        // Instant 0-I/O root populate; counts stream in gradually (1 folder/tick)
        let mut i = 0u8;
        while i < ROOT_DIR_COUNT {
            let nm = nth_packed_slice(ROOT_DIRS, i);
            let dst = unsafe { st.items.get_unchecked_mut(i as usize) };
            fill_bytes(&mut dst.name, 0);
            let _ = copy_bytes(&mut dst.name, 0, nm);
            dst.size = COUNT_PENDING;
            dst.is_dir = 1;
            dst.icon_id = icon::FILE_FOLDER;
            i += 1;
        }
        st.total_count = ROOT_DIR_COUNT as u16;
        st.win_len = ROOT_DIR_COUNT;
        st.scan_pos = 0;
    } else {
        // 1-syscall unbounded count + instant first 4 rows; rest of 16-row window streams on ticks
        let dir = subslice(&st.cur_dir, 0, st.cur_dir_len as usize);
        st.total_count = api.count_dir(dir).min(u16::MAX as usize) as u16;
        st.scan_pos = if st.total_count == 0 { SCAN_DONE } else { 0 };
        if st.total_count > 0 {
            scan_sub_batch(api, st);
        }
    }
}

fn rewindow(api: &KrxApiTable, st: &mut State) {
    if st.cur_dir_len == 0 || st.total_count == 0 {
        return;
    }
    // Scrolling down aligns window directly to `top` (1 single 4-entry SPI Flash walk);
    // scrolling up keeps 4 rows of upward headroom. Rest of 16-row window streams on idle ticks.
    st.win_start = if st.top < st.win_start {
        st.top.saturating_sub(4)
    } else {
        st.top
    };
    st.win_len = 0;
    st.scan_pos = 0;
    let vis_end = st.top.saturating_add(WINDOW_ROWS as u16).min(st.total_count);
    while st.scan_pos != SCAN_DONE
        && st.win_start.saturating_add(st.win_len as u16) < vis_end
    {
        scan_sub_batch(api, st);
    }
}

fn scan_step(api: &KrxApiTable, st: &mut State) {
    if st.scan_pos == SCAN_DONE {
        return;
    }
    if st.cur_dir_len == 0 {
        let i = st.scan_pos;
        if i < ROOT_DIR_COUNT {
            let nm = nth_packed_slice(ROOT_DIRS, i);
            let cnt = count_dir_fast(api, nm);
            unsafe {
                st.items.get_unchecked_mut(i as usize).size = cnt;
            }
            st.scan_pos = if i + 1 < ROOT_DIR_COUNT { i + 1 } else { SCAN_DONE };
        } else {
            st.scan_pos = SCAN_DONE;
        }
    } else {
        scan_sub_batch(api, st);
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if cmd == CMD_SCAN_STEP {
        scan_step(api, st);
    } else if cmd == CMD_REWINDOW {
        rewindow(api, st);
    } else {
        scan_start(api, st);
    }
    1
}

krx_entry!(page_entry);
