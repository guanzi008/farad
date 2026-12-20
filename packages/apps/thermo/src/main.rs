//! Farad Thermo — Vertical Glass Thermometer, Graph, Logs, Details & Settings (`/apps/thermo.pkg`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, Op, key, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

#[inline(never)]
fn update_title(api: &KrxApiTable, view: u8) {
    let t = nth_packed_slice(
        b"Thermo\0Live Graph\0History Logs\0Sensor Details\0Settings\0Calibrate\0",
        view.min(5),
    );
    set_title(api, t);
}

#[inline(never)]
fn adjust_scroll(st: &mut State, animate: bool) {
    let row_y = ROW_START_Y + (st.home_sel as i16) * ROW_STEP_Y;
    let mut ty = st.target_y;
    if row_y - ty < 10 {
        ty = row_y - 10;
    } else if row_y + ROW_STEP_Y - ty > 62 {
        ty = row_y + ROW_STEP_Y - 62;
    }
    let target = ty.clamp(0, MAX_SCROLL_Y);
    st.target_y = target;
    if !animate {
        st.cur_y = target;
    }
}

fn ease_i16(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

fn ease_i32(cur: &mut i32, target: i32) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

fn nav_delta(api: &KrxApiTable, k: u8) -> i32 {
    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
    if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else if k == key::KEY2 || k == key::KEY4 {
        -1
    } else if k == key::KEY8 || k == key::KEY6 {
        1
    } else {
        0
    }
}

fn open_view(api: &KrxApiTable, st: &mut State, v: u8) {
    st.view = v;
    st.editing = 0;
    st.scrub_on = 0;
    if v == VIEW_CALIB {
        st.cal_target_x10 = (st.sm_x10 + st.cfg.ofs_x10 as i32) as i16;
    }
    update_title(api, v);
}

#[inline(never)]
fn cycle_page(api: &KrxApiTable, st: &mut State, d: i32) {
    let mut v = st.view as i32 + d;
    if v < 0 {
        v = 4;
    } else if v > 4 {
        v = 0;
    }
    open_view(api, st, v as u8);
}

#[inline(never)]
fn step_edit(api: &KrxApiTable, st: &mut State, d: i32) {
    match st.home_sel {
        2 => {
            st.cfg.ofs_x10 = (st.cfg.ofs_x10 as i32 + d).clamp(-50, 50) as i8;
        }
        4 => {
            if st.cfg.hi_alarm_c == 0 {
                st.cfg.hi_alarm_c = if d > 0 { 30 } else { 60 };
            } else {
                let n = st.cfg.hi_alarm_c as i32 + d;
                st.cfg.hi_alarm_c = if !(5..=60).contains(&n) { 0 } else { n as i8 };
            }
        }
        5 => {
            if st.cfg.lo_alarm_c == -128 {
                st.cfg.lo_alarm_c = if d > 0 { 10 } else { 40 };
            } else {
                let n = st.cfg.lo_alarm_c as i32 + d;
                st.cfg.lo_alarm_c = if !(-20..=40).contains(&n) { -128 } else { n as i8 };
            }
        }
        _ => return,
    }
    let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
}

#[inline(never)]
fn step_nav(api: &KrxApiTable, st: &mut State, d: i32) {
    match st.view {
        VIEW_SETTINGS => {
            if st.editing != 0 {
                step_edit(api, st, d);
            } else {
                let next = (st.home_sel as i32 + d).clamp(0, (SETTINGS_ITEMS - 1) as i32) as u8;
                st.home_sel = next;
                adjust_scroll(st, api.prop_get(prop::UI_ANIMATIONS) != 0);
            }
        }
        VIEW_GRAPH if st.scrub_on != 0 => {
            let max_i = st.graph_n.saturating_sub(1) as i32;
            st.scrub_idx = (st.scrub_idx as i32 + d).clamp(0, max_i) as u8;
        }
        VIEW_LOGS if st.ring_cnt > 4 => {
            let max_s = (st.ring_cnt - 4) as i32;
            st.log_scroll = (st.log_scroll as i32 + d).clamp(0, max_s) as u8;
        }
        VIEW_CALIB => {
            let lo = (st.sm_x10 - 50).max(-300);
            let hi = (st.sm_x10 + 50).min(800);
            st.cal_target_x10 = (st.cal_target_x10 as i32 + d).clamp(lo, hi) as i16;
        }
        _ => {
            cycle_page(api, st, d);
        }
    }
}

fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    let now_ms = api.ticks_ms();
    match ev.kind {
        KRX_EV_TICK => {
            let mut redraw = false;
            if ease_i16(&mut st.cur_y, st.target_y) {
                redraw = true;
            }
            if ease_i32(&mut st.disp_x16, st.sm_x10 << 4) {
                redraw = true;
            }
            if ease_i16(&mut st.bar_cur, st.bar_tgt) {
                redraw = true;
            }
            if st.held_key != 0 {
                if st.repeat_ms > 20 {
                    st.repeat_ms -= 20;
                } else {
                    let hk = st.held_key - 1;
                    st.repeat_ms = 55;
                    st.quiet_s = 0;
                    let d = nav_delta(api, hk);
                    if d != 0
                        && (st.view == VIEW_SETTINGS
                            || st.view == VIEW_CALIB
                            || (st.view == VIEW_GRAPH && st.scrub_on != 0))
                    {
                        step_nav(api, st, d);
                        redraw = true;
                    }
                }
            }
            if now_ms.wrapping_sub(st.last_sec_ms) >= 1000 {
                st.last_sec_ms = if now_ms.wrapping_sub(st.last_sec_ms) >= 2000 {
                    now_ms
                } else {
                    st.last_sec_ms.wrapping_add(1000)
                };
                let flags = call_block(api, BLK_ENGINE, ENG_TICK_1S, st as *const State);
                if (flags & 1) != 0 {
                    let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                }
                if (flags & 2) != 0 {
                    let _ = call_block(api, BLK_STORAGE, STO_LOG_BASE + TAG_AUTO as u32, st as *const State);
                }
                if (flags & 4) != 0 {
                    let _ = call_block(api, BLK_STORAGE, STO_LOG_BASE + TAG_HI as u32, st as *const State);
                }
                if (flags & 8) != 0 {
                    let _ = call_block(api, BLK_STORAGE, STO_LOG_BASE + TAG_LO as u32, st as *const State);
                }
                redraw = true;
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            st.quiet_s = 0;
            let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
            step_nav(api, st, d);
            1
        }
        KRX_EV_KEY => {
            // Consume EXIT immediately when stepping back from edit/inspect/subview,
            // and swallow any trailing Held/Released so it never leaks to the Launcher.
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT && st.exit_consumed != 0 {
                    st.exit_consumed = 0;
                    return 1;
                }
                return 0;
            }
            if ev.payload == key::STATE_HELD {
                if ev.key == key::EXIT && st.exit_consumed != 0 {
                    return 1;
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            st.quiet_s = 0;
            let k = ev.key;

            if k == key::EXIT {
                st.held_key = 0;
                if st.editing != 0 {
                    st.editing = 0;
                    st.exit_consumed = 1;
                    return 1;
                }
                if st.scrub_on != 0 {
                    st.scrub_on = 0;
                    st.exit_consumed = 1;
                    return 1;
                }
                if st.view == VIEW_CALIB {
                    open_view(api, st, VIEW_SETTINGS);
                    st.exit_consumed = 1;
                    return 1;
                }
                if st.view != VIEW_ROOM {
                    open_view(api, st, VIEW_ROOM);
                    st.exit_consumed = 1;
                    return 1;
                }
                st.exit_consumed = 0;
                return 0;
            }

            if k == key::STAR && st.view != VIEW_CALIB {
                cycle_page(api, st, 1);
                return 1;
            }

            let d = nav_delta(api, k);
            if d != 0 {
                step_nav(api, st, d);
                st.held_key = k.wrapping_add(1);
                st.repeat_ms = 240;
                return 1;
            }

            match st.view {
                VIEW_ROOM => {
                    if k == key::MENU || k == key::KEY5 {
                        let _ = call_block(api, BLK_STORAGE, STO_LOG_BASE + TAG_MAN as u32, st as *const State);
                        api.show_toast(b"Snapshot Saved", 900);
                        return 1;
                    }
                    if k == key::F || k == key::HASH {
                        st.cfg.fahr ^= 1;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                    if k == key::KEY0 {
                        if st.base_set == 0 {
                            st.base_x10 = st.sm_x10 as i16;
                            st.base_set = 1;
                            api.show_toast(b"Baseline Pinned", 900);
                        } else {
                            st.base_set = 0;
                            api.show_toast(b"Baseline Cleared", 900);
                        }
                        return 1;
                    }
                }
                VIEW_GRAPH => {
                    if k == key::MENU || k == key::KEY5 {
                        st.scrub_on ^= 1;
                        if st.scrub_on != 0 {
                            st.scrub_idx = st.graph_n.saturating_sub(1);
                        }
                        return 1;
                    }
                    if k == key::F || k == key::HASH {
                        let _ = call_block(api, BLK_STORAGE, STO_GRAPH_RESCALE, st as *const State);
                        return 1;
                    }
                    if k == key::KEY1 {
                        st.graph_metric = if st.graph_metric >= 2 { 0 } else { st.graph_metric + 1 };
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_GRAPH_RESET, st as *const State);
                        api.show_toast(b"Graph Cleared", 900);
                        return 1;
                    }
                }
                VIEW_LOGS => {
                    if k == key::MENU || k == key::KEY5 {
                        let _ = call_block(api, BLK_STORAGE, STO_LOG_BASE + TAG_MAN as u32, st as *const State);
                        api.show_toast(b"Snapshot Saved", 900);
                        return 1;
                    }
                    if k == key::F || k == key::HASH {
                        st.cfg.autolog_idx = (st.cfg.autolog_idx + 1) & 3;
                        st.autolog_sec = 0;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_STORAGE, STO_CLEAR_LOGS, st as *const State);
                        api.show_toast(b"Logs Cleared", 900);
                        return 1;
                    }
                }
                VIEW_DIAG => {
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_MODEL_INIT, st as *const State);
                        api.show_toast(b"Model Reset", 900);
                        return 1;
                    }
                }
                VIEW_SETTINGS => {
                    if k == key::MENU || k == key::KEY5 {
                        match st.home_sel {
                            0 => open_view(api, st, VIEW_CALIB),
                            1 => {
                                st.cfg.fahr ^= 1;
                                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                            }
                            2 | 4 | 5 => st.editing ^= 1,
                            3 => {
                                st.cfg.model = (st.cfg.model + 1) & 3;
                                let _ = call_block(api, BLK_ENGINE, ENG_MODEL_INIT, st as *const State);
                                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                            }
                            6 => {
                                st.cfg.alarm_sound ^= 1;
                                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                            }
                            7 => {
                                st.cfg.autolog_idx = (st.cfg.autolog_idx + 1) & 3;
                                st.autolog_sec = 0;
                                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                            }
                            8 => {
                                st.cfg.graph_fill ^= 1;
                                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                            }
                            _ => {
                                st.base_set = 0;
                                let _ = call_block(api, BLK_ENGINE, ENG_RESET_STATS, st as *const State);
                                api.show_toast(b"Session Reset", 900);
                            }
                        }
                        return 1;
                    }
                }
                VIEW_CALIB => {
                    if k == key::MENU || k == key::KEY5 {
                        st.cfg.ofs_x10 = (st.cal_target_x10 as i32 - st.sm_x10).clamp(-50, 50) as i8;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        api.show_toast(b"Calibrated!", 1000);
                        open_view(api, st, VIEW_SETTINGS);
                        return 1;
                    }
                    if k == key::KEY0 {
                        st.cfg.ofs_x10 = 0;
                        st.cal_target_x10 = st.sm_x10 as i16;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        api.show_toast(b"Offset Zeroed", 900);
                        return 1;
                    }
                }
                _ => {}
            }
            0
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            fill_bytes(
                unsafe {
                    core::slice::from_raw_parts_mut(
                        st as *mut State as *mut u8,
                        core::mem::size_of::<State>(),
                    )
                },
                0,
            );
            let _ = call_block(api, BLK_STORAGE, STO_LOAD_AND_DETECT, st as *const State);
            let _ = call_block(api, BLK_ENGINE, ENG_MODEL_INIT, st as *const State);
            st.last_sec_ms = api.ticks_ms();
            update_title(api, VIEW_ROOM);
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
            let blk = match st.view {
                VIEW_ROOM => BLK_ROOM,
                VIEW_GRAPH => BLK_GRAPH,
                VIEW_LOGS => BLK_LOGS,
                VIEW_DIAG => BLK_DIAG,
                VIEW_SETTINGS => BLK_SETTINGS,
                _ => BLK_CALIB,
            };
            let _ = call_block(api, blk, 0, st as *const State);
            if st.view == VIEW_ROOM {
                draw_key_badge(api, 2, 55, b"*", b"Page");
                let mut di = 0i16;
                while di < 5 {
                    if di == 0 {
                        api.fill_rect(51 + di * 6, 57, 4, 4, kern_sdk::COLOR_FILL);
                    } else {
                        api.draw_rect(52 + di * 6, 58, 2, 2, kern_sdk::COLOR_FILL);
                    }
                    di += 1;
                }
                draw_key_badge_right(api, 126, 55, b"M", b"Save");
            }
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
