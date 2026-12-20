//! Farad Flagship Broadcast FM Radio App (`/apps/fmradio.pkg`).
//!
//! P1 v2 Paged Architecture (`root <= 2048 B` + 1-way `2048 B` P1 cache + 3 blocks):
//! - Coexists cleanly with Zone A `bk1080.drv` (`1,918 B`) inside `6,144 B` `TRANSIENT_ARENA`.
//! - `PAGE_RENDER` stays 100% cache-pinned during tuning & dial animation (0 flash stalls).
//! - `PAGE_OPS` handles `/user/fm_radio.fm` persistence, silent auto-scan, silent 64-bin spectrum,
//!   preset sorting, status bar, step tuning, and direct keypad frequency entry.
//! - `PAGE_MENU` handles categorized native Farad sub-menus & station rename.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, KrxTunerStatus,
    MODAL_RESULT_TEXT_DONE, TUNER_OP_CLOSE, TUNER_OP_GET_STATUS,
    TUNER_OP_SET_CFG, TUNER_OP_TUNE, key, krx_entry, prop, util::call_paged,
};
use shared::*;

/// Zero-initialized in `.bss` (0 bytes in `.pkg` `.data` image; defaults seeded in `PAGE_CTRL`).
static mut STATE: FmState = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st_mut() -> &'static mut FmState {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

#[inline(never)]
fn poll_status(api: &KrxApiTable, st: &mut FmState) {
    if st.has_drv == 0 { return; }
    let _ = TUNER.call(api, TUNER_OP_GET_STATUS, &mut st.st as *mut KrxTunerStatus as *const ());
    let _ = call_paged(api, PAGE_VIEWS, st, VIEWS_UPDATE_SB);
}

#[inline(never)]
fn finish_deferred(api: &KrxApiTable, st: &mut FmState) {
    if st.need_sort != 0 {
        st.need_sort = 0;
        let _ = call_paged(api, PAGE_OPS, st, OPS_SORT_PRESETS);
    } else if st.need_save != 0 {
        st.need_save = 0;
        let _ = call_paged(api, PAGE_OPS, st, OPS_SAVE_PRESETS);
    }
    if st.need_cfg != 0 {
        st.need_cfg = 0;
        let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
    }
    if st.need_tune != 0 {
        st.need_tune = 0;
        let _ = TUNER.call(api, TUNER_OP_TUNE, st.freq_10khz as usize as *const ());
    }
    poll_status(api, st);
}

#[inline(never)]
fn run_page(api: &KrxApiTable, st: &mut FmState, page: u8, op: u8, arg: u8) {
    st.op_arg = arg;
    let _ = call_paged(api, page, st, op);
    finish_deferred(api, st);
}

#[inline(never)]
fn step_dir(api: &KrxApiTable, st: &mut FmState, up: bool) {
    if st.view_mode == VIEW_SETTINGS {
        run_page(api, st, PAGE_MENU, MENU_STEP, u8::from(!up));
    } else {
        st.input_len = 0;
        run_page(api, st, PAGE_OPS, OPS_TUNE_STEP, u8::from(up));
    }
}

#[inline(never)]
fn bind_driver(api: &KrxApiTable, st: &mut FmState) {
    let _ = call_paged(api, PAGE_CTRL, st, CTRL_BIND);
    if st.need_tune != 0 {
        finish_deferred(api, st);
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => {
            let _ = call_paged(api, PAGE_OPS, st, OPS_LOAD_PRESETS);
            st.op_arg = (param as usize) as u8;
            if TUNER.available(api) {
                bind_driver(api, st);
            } else {
                st.drv_wait = 40;
                let _ = api.launch_pkg_arg(b"/apps/bk1080.drv", 0);
                let _ = call_paged(api, PAGE_VIEWS, st, VIEWS_UPDATE_SB);
            }
            1
        }
        KRX_OP_RENDER => {
            const VIEW_PAGES: [u8; 5] = [PAGE_RENDER, PAGE_SPECTRUM, PAGE_VIEWS, PAGE_SIGNAL, PAGE_MENU];
            let (p, cmd) = if st.has_drv == 0 {
                (PAGE_RENDER, 0)
            } else if st.scanning != 0 {
                (PAGE_CTRL, CTRL_RENDER_SCAN)
            } else {
                (VIEW_PAGES[(st.view_mode as usize).min(4)], 0)
            };
            call_paged(api, p, st, cmd)
        }
        KRX_OP_EXIT => {
            if st.has_drv != 0 {
                if st.ducked != 0 { st.cfg.mute = 0; }
                let _ = call_paged(api, PAGE_OPS, st, OPS_SAVE_PRESETS);
                if st.bg_listen == 0 {
                    let _ = call_paged(api, PAGE_RDS_CTL, st, 4);
                    let _ = TUNER.call(api, TUNER_OP_CLOSE, core::ptr::null());
                }
            }
            0
        }
        KRX_OP_EVENT if !param.is_null() => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                let mut dirty = false;
                if st.has_drv == 0 && st.drv_wait > 0 {
                    st.drv_wait -= 1;
                    if TUNER.available(api) || st.drv_wait == 0 {
                        bind_driver(api, st);
                        return 1;
                    }
                }
                st.tick_div = st.tick_div.wrapping_add(1);
                if st.input_len > 0 && (st.tick_div & 3) == 0 {
                    dirty = true;
                }
                if st.hold_dir != 0 && st.scanning == 0 && st.spec_scanning == 0 {
                    if st.hold_dwell > 0 {
                        st.hold_dwell -= 1;
                    } else if (st.tick_div & 1) == 0 {
                        step_dir(api, st, st.hold_dir == 1);
                        if st.view_mode == VIEW_VERNIER && st.st.rssi >= 16 && st.st.snr >= 4 {
                            st.hold_dwell = 6;
                        }
                    }
                    dirty = true;
                }
                if st.view_mode == VIEW_SETTINGS {
                    return u32::from(dirty);
                }
                if st.scanning != 0 || st.spec_scanning != 0 {
                    run_page(api, st, PAGE_OPS, if st.scanning != 0 { OPS_SCAN_STEP } else { OPS_SPEC_STEP }, 0);
                    dirty = true;
                }
                let diff = ((st.freq_10khz as i32) << 4) - st.disp_freq_x16;
                if diff != 0 {
                    st.disp_freq_x16 += if diff.abs() <= 4 { diff } else { diff >> 2 };
                    dirty = true;
                }
                if st.sleep_min > 0 && call_paged(api, PAGE_CTRL, st, CTRL_SLEEP_TICK) != 0 {
                    finish_deferred(api, st);
                    dirty = true;
                }
                if st.has_drv != 0 && st.standby_en != 0 && st.scanning == 0 && st.spec_scanning == 0 && (st.tick_div & 3) == 0 {
                    if call_paged(api, PAGE_VIEWS, st, VIEWS_STANDBY_TICK) != 0 {
                        finish_deferred(api, st);
                        dirty = true;
                    }
                }
                if st.has_drv != 0 && st.scanning == 0 && st.spec_scanning == 0 && (st.poll_mode != 0 || st.view_mode == VIEW_SIGNAL) {
                    if (st.tick_div & 7) == 0 {
                        poll_status(api, st);
                        dirty = true;
                    }
                    if st.rds_on != 0 && (st.tick_div & 3) == 0 {
                        let _ = call_paged(api, PAGE_RDS, st, 2);
                        dirty = true;
                    }
                }
                return u32::from(dirty);
            }
            if ev.kind == KRX_EV_MODAL {
                if ev.key == MODAL_RENAME && ev.flags == MODAL_RESULT_TEXT_DONE {
                    run_page(api, st, PAGE_ACTIONS, 2, 0);
                    return 1;
                }
                return 0;
            }
            if st.has_drv == 0 { return 0; }
            if ev.kind == KRX_EV_ENCODER {
                st.scanning = 0; st.spec_scanning = 0;
                step_dir(api, st, (ev.payload as i32) >= 0);
                return 1;
            }
            if ev.kind == KRX_EV_KEY {
                let busy = st.scanning != 0 || st.spec_scanning != 0;
                if ev.payload == 1 {
                    if ev.key == key::UP || ev.key == key::DOWN {
                        st.hold_dir = 0;
                        return 1;
                    }
                    let consumed = ev.key == key::EXIT && st.op_arg2 != 0;
                    if consumed { st.op_arg2 = 0; }
                    return u32::from(consumed);
                }
                if busy {
                    st.scanning = 0; st.spec_scanning = 0;
                    st.need_tune = 1;
                    finish_deferred(api, st);
                    if ev.key == key::EXIT { st.op_arg2 = 1; }
                    return 1;
                }
                match ev.key {
                    key::UP | key::DOWN => {
                        let nav = api.prop_get(prop::NAV_LAYOUT) != 0;
                        // Match Farad NAV_LAYOUT convention (settings/main.rs):
                        //   nav == 0 (UV-K1 Left/Right): UP(◀)=-1 (tune down), DOWN(▶)=+1 (tune up)
                        //   nav == 1 (UV-K5 Up/Down):    UP(▲)=+1 (tune up),   DOWN(▼)=-1 (tune down)
                        //   In VIEW_SETTINGS:            UP=-1 (prev row),     DOWN=+1 (next row)
                        let up = if st.view_mode == VIEW_SETTINGS {
                            ev.key == key::UP
                        } else {
                            (ev.key == key::UP) == nav
                        };
                        if ev.payload == 2 {
                            st.hold_dir = if up { 1 } else { 2 };
                        } else {
                            step_dir(api, st, up);
                        }
                        return 1;
                    }
                    key::MENU if ev.payload == 0 || (ev.payload == 2 && st.view_mode == VIEW_VERNIER) => {
                        if st.input_len > 0 {
                            run_page(api, st, PAGE_OPS, OPS_DIGIT, 10);
                        } else if ev.payload == 2 {
                            run_page(api, st, PAGE_ACTIONS, 0, 6);
                        } else if st.view_mode == VIEW_SIGNAL {
                            let _ = call_paged(api, PAGE_RDS_CTL, st, 1);
                        } else {
                            run_page(api, st, PAGE_ACTIONS, 1, 0);
                        }
                        return 1;
                    }
                    key::EXIT if ev.payload == 0 && (st.view_mode != VIEW_VERNIER || st.input_len > 0) => {
                        if st.input_len > 0 {
                            st.input_len = 0;
                        } else {
                            if st.rds_on != 0 { let _ = call_paged(api, PAGE_RDS_CTL, st, 3); }
                            st.hold_dir = 0;
                            st.view_mode = VIEW_VERNIER;
                        }
                        st.op_arg2 = 1;
                        return 1;
                    }
                    _ if st.view_mode == VIEW_SETTINGS => {}
                    key::SIDE1 | key::SIDE2 => {
                        run_page(api, st, PAGE_ACTIONS, 0, if ev.key == key::SIDE1 { 9 } else { 10 });
                        return 1;
                    }
                    key::STAR | key::HASH => {
                        let is_h = ev.key == key::HASH;
                        if st.view_mode == VIEW_SPECTRUM {
                            run_page(api, st, PAGE_SPECTRUM, 1, u8::from(is_h));
                        } else {
                            let act = if st.view_mode == VIEW_LIST {
                                u8::from(is_h)
                            } else if ev.payload == 2 {
                                3 + u8::from(is_h)
                            } else {
                                7 + u8::from(is_h)
                            };
                            run_page(api, st, PAGE_ACTIONS, 0, act);
                        }
                        return 1;
                    }
                    key::KEY0 if ev.payload == 2 => {
                        run_page(api, st, PAGE_ACTIONS, 0, 11);
                        return 1;
                    }
                    k @ key::KEY0..=key::KEY9 if ev.payload == 0 => {
                        run_page(api, st, PAGE_OPS, OPS_DIGIT, k - key::KEY0);
                        return 1;
                    }
                    _ => {}
                }
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
