//! P1 v2 Block 13 (`PAGE_HSCAN`): Gradual Extension-Hook Discovery for the active category.
//!
//! One `/apps` directory page (3 entries) per UI tick: rows stream into the 4-slot hook window as
//! they are found, so opening System/Apps/USB never blocks a frame (0 extra RAM, ~0 flash).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, scan_hooks_step};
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

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    if st.hook_scan_cat != st.cat_idx {
        st.hook_scan_cat = st.cat_idx;
        st.hook_scan_off = 0;
        st.hook_count = 0;
    }
    let filled = (st.hook_count as usize).min(st.hook_win.len());
    let (_, total, next, done) = scan_hooks_step(
        api,
        unsafe { *CAT_HOOK_IDS.get_unchecked((st.cat_idx as usize).min(14)) },
        0,
        unsafe {
            core::slice::from_raw_parts_mut(
                st.hook_win.as_mut_ptr().add(filled),
                st.hook_win.len() - filled,
            )
        },
        &mut st.sheet_buf,
        false,
        st.hook_scan_off as u32,
        1,
    );
    st.hook_count = st.hook_count.saturating_add(total.min(255) as u8);
    st.hook_scan_off = next.min(255) as u8;
    if done {
        st.hook_scan_cat = 0xFF;
        st.hook_win_base = 0;
        st.hook_win_cat = st.cat_idx;
    }
    0
}

krx_entry!(page_entry);
