//! P1 v2 Block 1 (`PAGE_IO`): Full KernFS v2.1 Directory Scanner & Sector Write/Delete Committer.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry};
use shared::*;

const DIR_PATHS: &[u8] = b"/user/\0/pref/\0/apps/\0/sys/\0/user/media/\0/user/scripts/\0";

#[inline(never)]
fn nth_dir_path(idx: usize) -> &'static [u8] {
    let mut p = 0usize;
    let mut cur = 0usize;
    while p < DIR_PATHS.len() {
        let mut q = p;
        while q < DIR_PATHS.len() && byte_at(DIR_PATHS, q) != 0 {
            q += 1;
        }
        if cur == idx {
            return subslice(DIR_PATHS, p, q);
        }
        p = q + 1;
        cur += 1;
    }
    b"/user/"
}

#[inline(never)]
fn build_path(st: &mut MscState, idx: usize) -> usize {
    let dir_id = unsafe { *st.dirs.get_unchecked(idx) } as usize;
    let mut p = copy_bytes(&mut st.path_buf, 0, nth_dir_path(dir_id));
    let nm = unsafe { st.names.get_unchecked(idx) };
    let mut k = 0usize;
    while k < 13 && byte_at(nm, k) != 0 && p < st.path_buf.len() {
        set_byte(&mut st.path_buf, p, byte_at(nm, k));
        p += 1;
        k += 1;
    }
    p
}

#[inline(never)]
fn scan_all(api: &KrxApiTable, st: &mut MscState) {
    st.file_count = 0;
    let mut next_cl: u16 = FIRST_FILE_CLUST;
    let mut dir_id = 0u8;
    while (dir_id as usize) < NUM_DIRS {
        let dir = nth_dir_path(dir_id as usize);
        let mut off = 0u32;
        // `sec_buf` is idle during the scan (4-byte aligned): batch 16 entries per flash walk.
        let ents = unsafe {
            core::slice::from_raw_parts_mut(st.sec_buf.as_mut_ptr() as *mut KrxDirEntry, 16)
        };
        'dir: while (st.file_count as usize) < MAX_FILES {
            let got = api.list_dir_page(dir, off, ents);
            if got == 0 {
                break;
            }
            let mut gi = 0usize;
            while gi < got && (st.file_count as usize) < MAX_FILES {
            let ent = unsafe { &*(st.sec_buf.as_ptr() as *const KrxDirEntry).add(gi) };
            gi += 1;
            off += 1;
            if ent.is_dir != 0 || ent.size == 0 {
                continue;
            }
            let idx = st.file_count as usize;
            let dst = unsafe { st.names.get_unchecked_mut(idx) };
            fill_bytes(dst, 0);
            let mut s = 0usize;
            let mut len = 0usize;
            while len < 20 && byte_at(&ent.name, len) != 0 {
                if byte_at(&ent.name, len) == b'/' {
                    s = len + 1;
                }
                len += 1;
            }
            let short = subslice(&ent.name, s, len);
            let _ = copy_bytes(dst, 0, subslice(short, 0, short.len().min(12)));
            unsafe {
                *st.dirs.get_unchecked_mut(idx) = dir_id;
                *st.sizes.get_unchecked_mut(idx) = ent.size;
                *st.start_clust.get_unchecked_mut(idx) = next_cl;
            }
            next_cl = next_cl.saturating_add(((ent.size + 2047) >> 11).max(1) as u16);
            st.file_count += 1;
            }
            if got < 16 {
                break 'dir;
            }
        }
        dir_id += 1;
    }
    st.scanned = 1;
}

#[inline(never)]
fn commit_sector(api: &KrxApiTable, st: &mut MscState, lba: u32) {
    if lba < DATA_START_LBA {
        return;
    }
    let rel = lba - DATA_START_LBA;
    let clust = (rel >> 2) as u16 + 2;
    if clust >= FIRST_DIR_CLUST && clust < STATUS_CLUST {
        let dir_id = (clust - FIRST_DIR_CLUST) as u8;
        let sub_sec = (rel & 3) as usize;
        let mut idx_in_dir = 0usize;
        let mut f = 0usize;
        while f < st.file_count as usize {
            if unsafe { *st.dirs.get_unchecked(f) } == dir_id {
                let entry_abs = idx_in_dir + 2;
                if (entry_abs >> 4) == sub_sec && byte_at(&st.sec_buf, (entry_abs & 15) << 5) == 0xE5 {
                    let p = build_path(st, f);
                    let _ = api.remove_file(subslice(&st.path_buf, 0, p));
                }
                idx_in_dir += 1;
            }
            f += 1;
        }
        return;
    }
    let mut f = 0usize;
    while f < st.file_count as usize {
        let sc = unsafe { *st.start_clust.get_unchecked(f) };
        let sz = unsafe { *st.sizes.get_unchecked(f) };
        let ncl = ((sz + 2047) >> 11).max(1) as u16;
        if clust >= sc && clust < sc + ncl {
            if clust == sc && (rel & 3) == 0 {
                let p = build_path(st, f);
                let _ = api.write_file(
                    subslice(&st.path_buf, 0, p),
                    subslice(&st.sec_buf, 0, (sz as usize).min(512)),
                );
            }
            return;
        }
        f += 1;
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut MscState) };
    if cmd == 0 {
        scan_all(api, st);
        1
    } else if cmd == 2 {
        commit_sector(api, st, st.cur_lba);
        1
    } else {
        0
    }
}

krx_entry!(page_entry);
