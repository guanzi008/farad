//! P1 v2 Block 0 (`PAGE_SCAN`): Multi-Dir Media + Boot Splash Scanner (Zero Decoder Bloat).
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry};
use shared::*;

#[inline(never)]
fn scan_one_dir(api: &KrxApiTable, st: &mut GalleryState, dir: &[u8], dir_id: u8) {
    let mut ent_u = MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    let mut off = 0u32;
    while (st.count as usize) < MAX_IMAGES
        && api.list_dir_page(dir, off, core::slice::from_mut(ent)) > 0
    {
        off += 1;
        if ent.is_dir != 0 {
            continue;
        }
        let fmt = detect_ext(&ent.name);
        if fmt == 0xFF {
            continue;
        }
        let idx = st.count as usize;
        let dst = unsafe { st.names.get_unchecked_mut(idx) };
        fill_bytes(dst, 0);
        let mut start = 0usize;
        let mut len = 0usize;
        while len < 16 && byte_at(&ent.name, len) != 0 {
            if byte_at(&ent.name, len) == b'/' {
                start = len + 1;
            }
            len += 1;
        }
        let short = subslice(&ent.name, start, len);
        let _ = copy_bytes(dst, 0, subslice(short, 0, short.len().min(15)));
        unsafe {
            *st.fmts.get_unchecked_mut(idx) = fmt;
            *st.dirs.get_unchecked_mut(idx) = dir_id;
            *st.thumb_ready.get_unchecked_mut(idx) = 0;
        }
        st.count += 1;
    }
}

fn tile_coords(idx: u8, count: u8, layout: u8) -> (i16, i16) {
    if layout == LAYOUT_LIST {
        (2, 10 + (idx as i16) * 13)
    } else if layout == LAYOUT_LARGE {
        let x0: i16 = if count > 2 { 5 } else { 7 };
        (x0 + ((idx & 1) as i16) * 60, 13 + ((idx >> 1) as i16) * 40)
    } else {
        let x0: i16 = if count > 6 { 5 } else { 7 };
        let (col, row): (i16, i16) = if idx < 3 {
            (idx as i16, 0)
        } else if idx < 6 {
            ((idx - 3) as i16, 1)
        } else {
            ((idx - 6) as i16, 2)
        };
        (x0 + col * 40, 10 + row * 22)
    }
}

fn sync_scroll(api: &KrxApiTable, st: &mut GalleryState, anim: bool) {
    let (tx, ty_raw) = tile_coords(st.sel, st.count, st.layout_mode);
    let (base_y, item_h, view_h): (i16, i16, i16) = if st.layout_mode == LAYOUT_LIST {
        (10, 13, 42)
    } else if st.layout_mode == LAYOUT_LARGE {
        (13, 40, 40)
    } else {
        (10, 22, 44)
    };
    // Center-biased look-ahead scrolling so upcoming rows/tiles are always visible ahead of focus
    let row_y = ty_raw - base_y;
    let ideal = row_y + (item_h >> 1) - (view_h >> 1);
    let last_y = tile_coords(st.count.saturating_sub(1), st.count, st.layout_mode).1 - base_y;
    let max_scroll = (last_y + item_h - view_h).max(0);
    st.target_y = ideal.clamp(0, max_scroll);
    st.target_sx = tx;
    st.target_sy = ty_raw;
    if !anim || api.prop_get(kern_sdk::prop::UI_ANIMATIONS) == 0 {
        st.cur_y = st.target_y;
        st.sel_x = tx;
        st.sel_y = ty_raw;
    }
}

fn ease(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut GalleryState) };
    if cmd == 250 {
        let n = api.ipc_handoff_take(HANDOFF_GALLERY_PATH, &mut st.path_buf);
        if n >= 5 {
            let fmt = detect_ext(subslice(&st.path_buf, 0, n));
            if fmt != 0xFF {
                st.from_intent = 1;
                st.intent_len = n as u8;
                st.intent_fmt = fmt;
                st.count = 1;
                return 1;
            }
        }
        return 0;
    }
    if cmd == 0 {
        st.count = 0;
        st.thumb_cursor = 0;
        scan_one_dir(api, st, b"/user/media", 0);
        scan_one_dir(api, st, b"/user/splash", 1);
        if st.sel >= st.count {
            st.sel = st.count.saturating_sub(1);
        }
        sync_scroll(api, st, false);
        return 1;
    }
    if cmd == 1 {
        sync_scroll(api, st, true);
        return 1;
    }
    if cmd == 2 {
        let mut dirty = ease(&mut st.cur_y, st.target_y);
        if st.count > 0 {
            let (tx, ty) = tile_coords(st.sel, st.count, st.layout_mode);
            if ease(&mut st.sel_x, tx) | ease(&mut st.sel_y, ty) {
                dirty = true;
            }
        }
        return u32::from(dirty);
    }
    if cmd == 20 {
        let tlen = copy_bytes(&mut st.io_buf, 0, b"Options");
        let opts: &[u8] = if st.sel_mask != 0 {
            b"Delete Selected\0Select All\0Clear Selection\0Switch View\0Refresh\0"
        } else {
            b"Select\0Delete\0Switch View\0Refresh\0"
        };
        let oend = copy_bytes(&mut st.io_buf, 12, opts);
        api.show_sheet(
            MODAL_GRID_OPTS,
            subslice(&st.io_buf, 0, tlen),
            subslice(&st.io_buf, 12, oend),
            0,
            false,
        );
        return 1;
    }
    if cmd == 21 {
        let msg: &[u8] = if st.sel_mask != 0 {
            b"Delete selected items?"
        } else {
            b"Delete this image?"
        };
        api.show_confirm(MODAL_DELETE, b"Delete", msg, b"Delete", b"Cancel", 0);
        return 1;
    }
    if cmd == 22 {
        if st.count > 0 {
            let idx = (st.sel as usize).min(MAX_IMAGES - 1);
            let plen = build_entry_path(st, idx);
            let _ = api.ipc_handoff_put(HANDOFF_GALLERY_PATH, subslice(&st.path_buf, 0, plen));
        }
        return 1;
    }
    // cmd 10..14: MODAL_GRID_OPTS pick handler (returns 1 if caller should open delete confirm)
    if cmd >= 10 {
        let pick = cmd - 10;
        if st.sel_mask != 0 {
            match pick {
                0 => return 1, // Delete Selected
                1 => st.sel_mask = (1u8 << st.count.min(8)).wrapping_sub(1),
                2 => st.sel_mask = 0,
                3 => {
                    st.layout_mode = if st.layout_mode >= 2 { 0 } else { st.layout_mode + 1 };
                    sync_scroll(api, st, true);
                }
                4 => {
                    st.sel_mask = 0;
                    st.scanned = 1;
                    st.thumb_cursor = 0;
                }
                _ => {}
            }
        } else {
            match pick {
                0 => {
                    if st.count > 0 {
                        st.sel_mask = 1u8 << (st.sel & 7);
                    }
                }
                1 => return u32::from(st.count > 0), // Delete
                2 => {
                    st.layout_mode = if st.layout_mode >= 2 { 0 } else { st.layout_mode + 1 };
                    sync_scroll(api, st, true);
                }
                3 => {
                    st.scanned = 1;
                    st.thumb_cursor = 0;
                }
                _ => {}
            }
        }
    }
    0
}

krx_entry!(page_entry);
