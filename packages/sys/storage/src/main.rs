//! Farad Storage & Flash Health Manager (`storage.mod`, P1 Paged, Kinetic Scroll + Action Sheet).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_SHEET_SELECTED, key, krx_entry, prop,
};
use shared::*;

static mut STATE: StorageState = StorageState::new();

#[inline(never)]
fn scroll_by(st: &mut StorageState, delta: i16) {
    st.target_y = (st.target_y + delta).clamp(0, MAX_SCROLL);
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut StorageState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            let mut dirty = 0u32;
            if st.scanned < 10 {
                let step = st.scanned;
                st.scanned = step + 1;
                let _ = call_paged(api, PAGE_SCAN, st, step);
                dirty = 1;
            }
            if st.held_dir != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    scroll_by(st, (st.held_dir as i16) * 18);
                    st.repeat_ms = if api.prop_get(prop::FAST_SCROLL) != 0 { 45 } else { 95 };
                    dirty = 1;
                }
            }
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
                dirty = 1;
            }
            dirty
        }
        KRX_EV_ENCODER => {
            scroll_by(st, if (ev.payload as i32) < 0 { -16 } else { 16 });
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_dir = 0;
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
            match ev.key {
                key::EXIT => 0,
                key::UP | key::DOWN | key::KEY2 | key::KEY8 => {
                    let d: i8 = match ev.key {
                        key::UP => if flip { 1 } else { -1 },
                        key::DOWN => if flip { -1 } else { 1 },
                        key::KEY2 => -1,
                        _ => 1,
                    };
                    st.held_dir = d;
                    st.repeat_ms = 240;
                    scroll_by(st, (d as i16) * 18);
                    1
                }
                key::STAR => {
                    st.scanned = 0;
                    api.show_toast(b"Refreshing...", 700);
                    1
                }
                key::MENU | key::KEY5 => {
                    if st.ok != 0 {
                        let _ = call_paged(api, PAGE_ACTIONS, st, CMD_ACT_OPEN);
                    }
                    1
                }
                _ => 0,
            }
        }
        KRX_EV_MODAL => {
            if ev.key == MODAL_ACTIONS && ev.flags == MODAL_RESULT_SHEET_SELECTED {
                let rescan = call_paged(
                    api,
                    PAGE_ACTIONS,
                    st,
                    CMD_ACT_PICK_BASE.wrapping_add(ev.payload as u8),
                );
                if rescan != 0 {
                    st.scanned = 0;
                }
                return 1;
            }
            if ev.key == MODAL_FORMAT && ev.flags == MODAL_RESULT_CONFIRMED {
                let _ = call_paged(api, PAGE_ACTIONS, st, CMD_ACT_FORMAT);
                st.scanned = 0;
                return 1;
            }
            if ev.key == MODAL_CLEAN && ev.flags == MODAL_RESULT_CONFIRMED {
                let _ = call_paged(api, PAGE_ACTIONS, st, CMD_ACT_CLEAN);
                st.scanned = 0;
                return 1;
            }
            0
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *core::ptr::addr_of_mut!(STATE) };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut StorageState as *mut u8,
                    core::mem::size_of::<StorageState>(),
                )
            };
            fill_bytes(raw, 0);
            set_title(api, b"Storage");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                0
            } else {
                on_event(api, st, unsafe { &*(param as *const KrxEvent) })
            }
        }
        KRX_OP_RENDER => {
            api.clear();
            if st.ok != 0 {
                let _ = call_paged(api, PAGE_USAGE, st, 0);
            }
            let _ = call_paged(api, PAGE_RENDER, st, 0);
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
