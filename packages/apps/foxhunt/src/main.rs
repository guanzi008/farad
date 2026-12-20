//! Farad Fox Hunt — Advanced ARDF / RDF Field Instrument (`/apps/foxhunt.pkg`, P1 v2 Paged).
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
        b"Fox Hunt\0Signal Sweep\0Bearings\0Polar Radar\0Settings\0",
        view.min(4),
    );
    set_title(api, t);
}

#[inline(never)]
fn adjust_scroll(st: &mut State, animate: bool) {
    let row_y = 10 + (st.set_sel as i16) * ROW_STEP_Y;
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
    update_title(api, v);
}

#[inline(never)]
fn cycle_page(api: &KrxApiTable, st: &mut State, d: i32) {
    let mut v = st.view as i32 + d;
    if v < 0 { v = 4; } else if v > 4 { v = 0; }
    open_view(api, st, v as u8);
}

fn wrap_deg(cur: u16, delta: i32) -> u16 {
    let mut v = cur as i32 + delta;
    while v < 0 { v += 360; }
    while v >= 360 { v -= 360; }
    v as u16
}

#[inline(never)]
fn step_nav(api: &KrxApiTable, st: &mut State, d: i32) {
    match st.view {
        VIEW_RADAR => {
            st.heading_deg = wrap_deg(st.heading_deg, d * 30);
            let _ = call_block(api, BLK_ENGINE, 5, st as *const State);
        }
        VIEW_SWEEP if st.scrub_on != 0 => {
            let max_i = st.hist_n.saturating_sub(1) as i32;
            st.scrub_idx = (st.scrub_idx as i32 + d).clamp(0, max_i) as u8;
        }
        VIEW_BEARINGS if st.log_cnt > 4 => {
            let max_s = (st.log_cnt - 4) as i32;
            st.log_scroll = (st.log_scroll as i32 + d).clamp(0, max_s) as u8;
        }
        VIEW_SETTINGS => {
            if st.editing != 0 && st.set_sel == 4 {
                st.cfg.gate_dbm = (st.cfg.gate_dbm as i32 + d * 5).clamp(-125, -65) as i8;
                let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
            } else {
                let next = (st.set_sel as i32 + d).clamp(0, (SETTINGS_ITEMS - 1) as i32) as u8;
                st.set_sel = next;
                adjust_scroll(st, api.prop_get(prop::UI_ANIMATIONS) != 0);
            }
        }
        _ => cycle_page(api, st, d),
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
            if ease_i16(&mut st.bar_cur, st.bar_tgt) {
                redraw = true;
            }
            if st.held_key != 0 {
                if st.repeat_ms > 20 {
                    st.repeat_ms -= 20;
                } else {
                    let hk = st.held_key - 1;
                    st.repeat_ms = 75;
                    let d = nav_delta(api, hk);
                    if d != 0
                        && (st.view == VIEW_SETTINGS
                            || st.view == VIEW_RADAR
                            || (st.view == VIEW_SWEEP && st.scrub_on != 0))
                    {
                        step_nav(api, st, d);
                        redraw = true;
                    }
                }
            }
            if now_ms.wrapping_sub(st.last_50ms) >= 50 {
                st.last_50ms = if now_ms.wrapping_sub(st.last_50ms) >= 200 {
                    now_ms
                } else {
                    st.last_50ms.wrapping_add(50)
                };
                let _ = call_block(api, BLK_ENGINE, ENG_TICK_50MS, st as *const State);
                redraw = true;
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
            step_nav(api, st, d);
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT && st.exit_consumed != 0 {
                    st.exit_consumed = 0;
                    return 1;
                }
                return 0;
            }
            if ev.payload == key::STATE_HELD {
                return u32::from(ev.key == key::EXIT && st.exit_consumed != 0);
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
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
                if st.view != VIEW_HUNT {
                    open_view(api, st, VIEW_HUNT);
                    st.exit_consumed = 1;
                    return 1;
                }
                st.exit_consumed = 0;
                return 0;
            }

            if k == key::STAR {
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
                VIEW_HUNT => {
                    if k == key::MENU || k == key::KEY5 {
                        let _ = call_block(api, BLK_STORAGE, STO_LOG_BEARING, st as *const State);
                        api.show_toast(b"Bearing Saved", 900);
                        return 1;
                    }
                    if k == key::F || k == key::HASH {
                        st.cfg.audio_mode = if st.cfg.audio_mode >= 2 { 0 } else { st.cfg.audio_mode + 1 };
                        let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_RESET_HUNT, st as *const State);
                        api.show_toast(b"Hunt Reset", 900);
                        return 1;
                    }
                    if k == key::KEY1 {
                        st.cfg.unit_dbm ^= 1;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                }
                VIEW_SWEEP => {
                    if k == key::MENU || k == key::KEY5 {
                        st.scrub_on ^= 1;
                        if st.scrub_on != 0 {
                            st.scrub_idx = st.hist_n.saturating_sub(1);
                        }
                        return 1;
                    }
                    if k == key::F || k == key::HASH {
                        st.cfg.span_idx = (st.cfg.span_idx + 1) & 3;
                        let _ = call_block(api, BLK_ENGINE, ENG_SWEEP_RESET, st as *const State);
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                    if k == key::KEY1 {
                        st.sweep_src = if st.sweep_src >= 2 { 0 } else { st.sweep_src + 1 };
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_SWEEP_RESET, st as *const State);
                        api.show_toast(b"Sweep Cleared", 900);
                        return 1;
                    }
                }
                VIEW_BEARINGS => {
                    if k == key::MENU || k == key::KEY5 {
                        let _ = call_block(api, BLK_STORAGE, STO_LOG_BEARING, st as *const State);
                        api.show_toast(b"Bearing Saved", 900);
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_STORAGE, STO_CLEAR_LOGS, st as *const State);
                        api.show_toast(b"Log Cleared", 900);
                        return 1;
                    }
                }
                VIEW_RADAR => {
                    if k == key::MENU || k == key::KEY5 {
                        let _ = call_block(api, BLK_STORAGE, STO_LOG_BEARING, st as *const State);
                        api.show_toast(b"Sector Saved", 900);
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_RESET_HUNT, st as *const State);
                        api.show_toast(b"Radar Reset", 900);
                        return 1;
                    }
                }
                _ => {
                    // VIEW_SETTINGS
                    if k == key::MENU || k == key::KEY5 {
                        match st.set_sel {
                            0 => {
                                st.cfg.audio_mode = if st.cfg.audio_mode >= 2 { 0 } else { st.cfg.audio_mode + 1 };
                                let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                            }
                            1 => st.cfg.tone_mode = if st.cfg.tone_mode >= 2 { 0 } else { st.cfg.tone_mode + 1 },
                            2 => st.cfg.smooth_mode = if st.cfg.smooth_mode >= 2 { 0 } else { st.cfg.smooth_mode + 1 },
                            3 => {
                                st.cfg.agc_lock ^= 1;
                                let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                            }
                            4 => {
                                st.editing ^= 1;
                                return 1;
                            }
                            5 => st.cfg.unit_dbm ^= 1,
                            _ => {
                                let _ = call_block(api, BLK_ENGINE, ENG_RESET_HUNT, st as *const State);
                                api.show_toast(b"Hunt Reset", 900);
                                return 1;
                            }
                        }
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        return 1;
                    }
                }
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
            let _ = call_block(api, BLK_STORAGE, STO_LOAD, st as *const State);
            let _ = call_block(api, BLK_ENGINE, ENG_INIT, st as *const State);
            st.last_50ms = api.ticks_ms();
            update_title(api, VIEW_HUNT);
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
                VIEW_HUNT => BLK_HUNT,
                VIEW_SWEEP => BLK_SWEEP,
                VIEW_BEARINGS => BLK_BEARINGS,
                VIEW_RADAR => BLK_RADAR,
                _ => BLK_SETTINGS,
            };
            let _ = call_block(api, blk, 0, st as *const State);
            if st.view != VIEW_SETTINGS {
                draw_page_dots(api, st.view);
            }
            1
        }
        KRX_OP_EXIT => {
            // Always restore normal RX AGC & turn off forced monitor on exit
            let _ = api.prop_set(prop::RF_AGC, 1);
            let _ = api.prop_set(prop::RF_MONITOR, 0);
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
