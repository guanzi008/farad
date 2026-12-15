//! P1 v2 Block 11 (`PAGE_HOOKS`): One-Time Cached Inter-App Extension Hook Discovery (`scope::HOOK`).
//!
//! Scans `/apps` ONCE per Settings session into `st.hooks[0..all_hook_count]`, then filters
//! per-category in SRAM in O(N) with zero SPI flash I/O on category/submenu transitions.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, nth_packed_slice, scan_hooks_matching};
use shared::*;

const CAT_HOOK_IDS: [u16; 12] = [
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
];

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    if cmd == 2 || cmd == 3 {
        if st.hooks_scanned == 0 {
            st.all_hook_count = scan_hooks_matching(api, &CAT_HOOK_IDS, &mut st.hooks) as u8;
            st.hooks_scanned = 1;
        }
        save_nav_frame(api, st);
        let h = if cmd == 2 {
            // Direct top-level category launch: first hook registered for this category id.
            let want = unsafe { *CAT_HOOK_IDS.get_unchecked((st.arg0 as usize).min(11)) };
            let all = (st.all_hook_count as usize).min(MAX_CAT_HOOKS);
            let mut i = 0usize;
            while i < all && unsafe { st.hooks.get_unchecked(i) }.hook_id != want {
                i += 1;
            }
            i
        } else {
            let slot = (st.sel_meta as usize) & (MAX_CAT_HOOKS - 1);
            (unsafe { *st.cat_hook_map.get_unchecked(slot) } as usize) & (MAX_CAT_HOOKS - 1)
        };
        let ok = h < (st.all_hook_count as usize).min(MAX_CAT_HOOKS)
            && unsafe { st.hooks.get_unchecked(h) }.invoke(api);
        if !ok {
            api.show_toast(b"Not installed", 1200);
        }
        return 0;
    }
    if cmd == 1 {
        // Boot finalize: restore 10-byte NavFrame if returning from child, set title, 0 flash scan on start!
        let nav_dst = unsafe { core::slice::from_raw_parts_mut(&mut st.view as *mut u8, 10) };
        let restored = api.ipc_handoff_take(HANDOFF_NAV, nav_dst) >= 10;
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
        if !restored || st.view == VIEW_HOME {
            return 0;
        }
        // Defer /apps/* scan to tick 1 for instant return; hydrate choices now if needed.
        return chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 0);
    }
    if st.hooks_scanned == 0 {
        st.all_hook_count = scan_hooks_matching(api, &CAT_HOOK_IDS, &mut st.hooks) as u8;
        st.hooks_scanned = 1;
    }
    if st.view == VIEW_HOME {
        return 0;
    }
    let target = unsafe { *CAT_HOOK_IDS.get_unchecked((st.cat_idx as usize).min(11)) };
    let all = (st.all_hook_count as usize).min(MAX_CAT_HOOKS);
    let mut matched = 0usize;
    let mut i = 0usize;
    while i < all {
        if unsafe { st.hooks.get_unchecked(i) }.hook_id == target {
            unsafe { *st.cat_hook_map.get_unchecked_mut(matched) = i as u8 };
            matched += 1;
        }
        i += 1;
    }
    st.hook_count = matched as u8;
    let total = st.slice_count + st.hook_count;
    scroll_adjust(st, st.sel.min(total.saturating_sub(1)), total, false);
    0
}

krx_entry!(page_entry);
