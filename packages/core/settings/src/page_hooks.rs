//! P1 v2 Block 11 (`PAGE_HOOKS`): Unbounded Streaming Extension Hook Window (`scope::HOOK`).
//!
//! Zero artificial hook limit: streams `/apps` into a tiny 4-slot viewport window on category
//! entry (and slides only when scrolling past 4 hooks), saving >500 B SRAM with 0 Home lag.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxHookEntry, hook_id, krx_entry, nth_packed_slice, scan_hooks_buf};
use shared::*;

const CAT_HOOK_IDS: [u16; 15] = [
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
];

#[inline(always)]
fn cat_hook_id(idx: u8) -> u16 {
    unsafe { *CAT_HOOK_IDS.get_unchecked((idx as usize).min(14)) }
}

#[inline(never)]
fn find_one(api: &KrxApiTable, hbuf: &mut [u8], want: u16, skip: usize, out: &mut KrxHookEntry) -> bool {
    scan_hooks_buf(api, want, skip, core::slice::from_mut(out), hbuf, true).0 > 0
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };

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
        let mut ok = false;
        let mut one_u = core::mem::MaybeUninit::<KrxHookEntry>::uninit();
        let one = unsafe { one_u.assume_init_mut() };
        if cmd == 2 {
            let cid = st.arg0.min(14);
            if find_one(api, &mut st.sheet_buf, cat_hook_id(cid), 0, one) {
                save_nav_frame(api, st);
                ok = one.invoke(api);
            } else if cid == CAT_LANGUAGE {
                return chain_page(PAGE_ASSETS, CMD_ASSET_OPEN, ASSET_LANG);
            }
        } else {
            let slot = st.sel_meta;
            save_nav_frame(api, st);
            let rel = slot.wrapping_sub(st.hook_win_base);
            if st.hook_win_cat == st.cat_idx && rel < HOOK_WIN as u8 {
                ok = unsafe { st.hook_win.get_unchecked(rel as usize) }.invoke(api);
            } else {
                ok = find_one(api, &mut st.sheet_buf, cat_hook_id(st.cat_idx), slot as usize, one)
                    && one.invoke(api);
            }
        }
        if !ok {
            api.show_toast(b"Not installed", 1200);
        }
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

    // cmd == 0: Populate/slide the 4-slot viewport window for `st.cat_idx` starting at `base = st.arg0`
    let base = st.arg0;
    let (_, total) = scan_hooks_buf(
        api,
        cat_hook_id(st.cat_idx),
        base as usize,
        &mut st.hook_win,
        &mut st.sheet_buf,
        false,
    );
    st.hook_count = total.min(255) as u8;
    st.hook_win_base = base;
    st.hook_win_cat = st.cat_idx;
    if st.view == VIEW_CATEGORY {
        let tot = st.slice_count.saturating_add(st.hook_count);
        if tot > 0 && st.sel >= tot {
            st.sel = tot - 1;
        }
        scroll_adjust(st, st.sel, tot, false);
    }
    0
}

krx_entry!(page_entry);
