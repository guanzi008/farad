//! P1 v2 Block 11 (`PAGE_HOOKS`): Unbounded Streaming Extension Hook Window (`scope::HOOK`).
//!
//! Zero artificial hook limit: one resumable scanner (`scan_hooks_step`) serves every hook query.
//! `CMD_HOOK_SCAN` discovers a category's hooks gradually (3 `/apps` entries per UI tick, headers
//! read by inode — no path resolution), cmd 0 slides the 4-slot viewport past 4 hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxHookEntry, hook_id, krx_entry, nth_packed_slice, scan_hooks_step};
use shared::*;

const CAT_HOOK_IDS: [u16; 16] = [
    hook_id(b"settings.display"),
    hook_id(b"settings.audio"),
    hook_id(b"settings.buttons"),
    hook_id(b"settings.battery"),
    hook_id(b"settings.storage"),
    hook_id(b"settings.device"),
    hook_id(b"settings.apps"),
    hook_id(b"settings.language"),
    hook_id(b"settings.calibration"),
    hook_id(b"settings.system"),
    hook_id(b"settings.security"),
    hook_id(b"settings.info"),
    hook_id(b"settings.usb"),
    hook_id(b"settings.time"),
    hook_id(b"settings.bluetooth"),
    hook_id(b"settings.radio"),
];

#[inline(always)]
fn cat_hook_id(idx: u8) -> u16 {
    unsafe { *CAT_HOOK_IDS.get_unchecked((idx & 15) as usize) }
}

#[inline(never)]
fn find_one(api: &KrxApiTable, hbuf: &mut [u8], want: u16, skip: usize, out: &mut KrxHookEntry) -> bool {
    scan_hooks_step(api, want, skip, core::slice::from_mut(out), hbuf, true, 0, 255).0 > 0
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let mut one_u = core::mem::MaybeUninit::<KrxHookEntry>::uninit();
    let one = unsafe { one_u.assume_init_mut() };

    if cmd == 4 {
        // Resolve `os.textinput` hook into `st.hook_win[0]` (shared scanner; keeps `page_device` tiny!)
        st.hook_win_cat = 0xFF;
        return u32::from(find_one(
            api,
            &mut st.sheet_buf,
            hook_id(kern_sdk::textinput::HOOK_POINT),
            0,
            &mut st.hook_win[0],
        ));
    }

    if cmd == 2 || cmd == 3 {
        // 2: open category `arg0`'s first hook; 3: invoke hook row `sel_meta` of `cat_idx`.
        let (cid, slot) = if cmd == 2 { (st.arg0 & 15, 0) } else { (st.cat_idx, st.sel_meta) };
        let rel = slot.wrapping_sub(st.hook_win_base);
        let hit = if cmd == 3 && st.hook_win_cat == cid && rel < HOOK_WIN as u8 {
            Some(unsafe { &*st.hook_win.as_ptr().add(rel as usize) })
        } else if find_one(api, &mut st.sheet_buf, cat_hook_id(cid), slot as usize, one) {
            Some(&*one)
        } else {
            None
        };
        if let Some(h) = hit {
            save_nav_frame(api, st);
            if h.invoke(api) {
                return 0;
            }
        } else if cid == CAT_LANGUAGE {
            return chain_page(PAGE_ASSETS, CMD_ASSET_OPEN, ASSET_LANG);
        }
        api.show_toast(b"Not installed", 1200);
        return 0;
    }

    if cmd == 1 {
        // Boot finalize: restore 10-byte NavFrame if returning from child, set title, 0 scan on Home!
        let nav_dst = unsafe { core::slice::from_raw_parts_mut(&mut st.view as *mut u8, 10) };
        let restored = api.ipc_handoff_take(HANDOFF_NAV, nav_dst) >= 10;
        st.hook_win_cat = 0xFF;
        let mut title = b"Settings" as &[u8];
        if restored {
            if st.view == VIEW_CATEGORY {
                title = nth_packed_slice(CAT_NAMES, st.cat_idx);
            } else if st.view == VIEW_SUBMENU {
                let mut si = 0usize;
                while si < SUB_SLICES.len() {
                    let (a, b) = unsafe { *SUB_SLICES.get_unchecked(si) };
                    if a == st.slice_start && b == st.slice_count {
                        title = nth_packed_slice(SUB_TITLES, si as u8);
                        break;
                    }
                    si += 1;
                }
            }
        }
        set_status_title(api, st, title);
        if st.view == VIEW_HOME {
            return 0;
        }
        return chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 0);
    }

    // CMD_HOOK_SCAN: gradual discovery, one 3-entry `/apps` step per tick appending to the window.
    // cmd 0: slide the 4-slot viewport for `st.cat_idx` to `base = st.arg0` (full pass).
    let gradual = cmd == CMD_HOOK_SCAN as u32;
    if gradual && st.hook_scan_cat != st.cat_idx {
        st.hook_scan_cat = st.cat_idx;
        st.hook_scan_off = 0;
        st.hook_count = 0;
    }
    let (skip, filled, start, pages) = if gradual {
        (0, (st.hook_count as usize).min(HOOK_WIN), st.hook_scan_off, 1)
    } else {
        st.hook_count = 0;
        (st.arg0 as usize, 0, 0, 255)
    };
    let (_, total, next, done) = scan_hooks_step(
        api,
        cat_hook_id(st.cat_idx),
        skip,
        unsafe { st.hook_win.get_unchecked_mut(filled..) },
        &mut st.sheet_buf,
        false,
        start as u32,
        pages,
    );
    st.hook_count = st.hook_count.saturating_add(total as u8);
    st.hook_scan_off = next as u8;
    if done {
        st.hook_scan_cat = 0xFF;
        st.hook_win_base = skip as u8;
        st.hook_win_cat = st.cat_idx;
        if gradual && st.cat_idx < 2 {
            let has = find_one(api, &mut st.sheet_buf, hook_id(b"settings.splash"), 0, one);
            st.slice_count = (if st.cat_idx == 1 { 10 } else { 5 }) + u8::from(has);
            st.sel = st.sel.min(st.slice_count + st.hook_count - 1);
        }
    }
    u32::from(total != 0 || done)
}

krx_entry!(page_entry);
