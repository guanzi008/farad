//! Farad Fox Hunt — Advanced ARDF / RDF Field Instrument (`/apps/foxhunt.pkg`, P1 v2 Paged).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_SHEET_SELECTED, Op, key,
    krx_entry, nth_packed_slice, prop, sub,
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

fn ease_fast(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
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
            if st.editing != 0 && st.set_sel == 0 {
                // Pinpoint ±1 kHz fine-tuning step for close-in ARDF tracking
                let next = (st.freq_hz as i32 + d * 1_000).clamp(18_000_000, 1_300_000_000) as u32;
                let _ = api.call_op(Op::RfTune, next as usize, 0, 12_500);
                st.freq_hz = next;
            } else if st.editing != 0 && st.set_sel == 5 {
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

#[inline(never)]
fn open_freq_picker(api: &KrxApiTable, st: &State) {
    let _ = call_block(api, BLK_ENGINE, 6, st as *const State);
}

fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    let now_ms = api.ticks_ms();
    match ev.kind {
        KRX_EV_MODAL => {
            if ev.flags != MODAL_RESULT_SHEET_SELECTED {
                return 0;
            }
            let sel = (ev.payload & 0xFF) as u8;
            match ev.key {
                MODAL_FREQ => {
                    let prev_sel = st.set_sel;
                    st.set_sel = sel;
                    let rc = call_block(api, BLK_ENGINE, 7, st as *const State);
                    st.set_sel = prev_sel;
                    if rc == 2 {
                        open_view(api, st, VIEW_SETTINGS);
                        st.set_sel = 0;
                        st.editing = 1;
                    }
                    1
                }
                MODAL_AUDIO | MODAL_TONE | MODAL_SMOOTH => {
                    if ev.key == MODAL_AUDIO {
                        st.cfg.audio_mode = sel.min(2);
                        let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                    } else if ev.key == MODAL_TONE {
                        st.cfg.tone_mode = sel.min(3);
                    } else {
                        st.cfg.smooth_mode = sel.min(2);
                    }
                    let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                    1
                }
                _ => 0,
            }
        }
        KRX_EV_TICK => {
            let mut redraw = false;
            if ease_fast(&mut st.cur_y, st.target_y) {
                redraw = true;
            }
            if ease_fast(&mut st.bar_cur, st.bar_tgt) {
                redraw = true;
            }
            if st.held_key != 0 {
                if st.repeat_ms > 20 {
                    st.repeat_ms -= 20;
                } else {
                    let hk = st.held_key - 1;
                    st.repeat_ms = 60;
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
            // High-speed 25 ms (40 Hz) live RF polling for instant meter & Geiger response
            if now_ms.wrapping_sub(st.last_50ms) >= 25 {
                st.last_50ms = if now_ms.wrapping_sub(st.last_50ms) >= 100 {
                    now_ms
                } else {
                    st.last_50ms.wrapping_add(25)
                };
                let _ = call_block(api, BLK_ENGINE, ENG_TICK_50MS, st as *const State);
                let _ = call_block(api, BLK_ADV, ADV_TICK_DUTY, st as *const State);
                redraw = true;
            }
            // Keep system tick scheduler at 40 Hz even when backlight sleeps during Geiger hunt
            u32::from(redraw || st.cfg.audio_mode == 0)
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
                        open_freq_picker(api, st);
                        return 1;
                    }
                    if k == key::KEY0 {
                        let _ = call_block(api, BLK_ENGINE, ENG_RESET_HUNT, st as *const State);
                        api.show_toast(b"Hunt Reset", 900);
                        return 1;
                    }
                    if k == key::KEY1 {
                        st.cfg.audio_mode = if st.cfg.audio_mode >= 2 { 0 } else { st.cfg.audio_mode + 1 };
                        let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        api.show_toast(kern_sdk::nth_packed_slice(AUDIO_NAMES, st.cfg.audio_mode), 800);
                        return 1;
                    }
                    if k == key::KEY2 {
                        let _ = call_block(api, BLK_ADV, ADV_HOP_NEXT, st as *const State);
                        let _ = call_block(api, BLK_ENGINE, ENG_RESET_HUNT, st as *const State);
                        return 1;
                    }
                    if k == key::KEY3 {
                        st.cfg.agc_lock = if st.cfg.agc_lock >= 5 { 0 } else { st.cfg.agc_lock + 1 };
                        let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        api.show_toast(
                            nth_packed_slice(b"AGC Auto\0ATT 0dB\0ATT -15dB\0ATT -27dB\0ATT -36dB\0ATT -70dB\0", st.cfg.agc_lock),
                            800,
                        );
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
                    if k == key::F || k == key::HASH {
                        st.cfg.auto_sweep ^= 1;
                        let _ = call_block(api, BLK_STORAGE, STO_SAVE_CFG, st as *const State);
                        api.show_toast(
                            if st.cfg.auto_sweep != 0 { b"Auto Scan On" } else { b"Manual Heading" },
                            800,
                        );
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
                                open_freq_picker(api, st);
                                return 1;
                            }
                            1..=3 => {
                                let _ = call_block(api, BLK_SETTINGS, 1, st as *const State);
                                return 1;
                            }
                            4 => {
                                st.cfg.agc_lock = if st.cfg.agc_lock >= 5 { 0 } else { st.cfg.agc_lock + 1 };
                                let _ = call_block(api, BLK_ENGINE, 4, st as *const State);
                            }
                            5 => {
                                st.editing ^= 1;
                                return 1;
                            }
                            6 => st.cfg.unit_dbm ^= 1,
                            7 => st.cfg.peak_decay ^= 1,
                            8 => st.cfg.auto_sweep ^= 1,
                            9 => st.cfg.ant_type = if st.cfg.ant_type >= 4 { 0 } else { st.cfg.ant_type + 1 },
                            10 => st.cfg.ant_offset_idx = (st.cfg.ant_offset_idx + 1) & 3,
                            11 => return 1,
                            12 => {
                                st.cfg.rgb_grad ^= 1;
                                if st.cfg.rgb_grad == 0 {
                                    let _ = call_block(api, BLK_ADV, ADV_RESTORE_BL, st as *const State);
                                }
                            }
                            13 => st.cfg.wake_close ^= 1,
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
            let _ = call_block(api, BLK_ADV, ADV_INIT_BL, st as *const State);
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
            // Restore original RGB backlight theme, clear silent RF profile, and restore RX defaults
            let _ = call_block(api, BLK_ADV, ADV_RESTORE_BL, st as *const State);
            let _ = api.call_op(Op::RfTune, sub::rf_tune::PROFILE as usize, 0, 0);
            let _ = api.prop_set(prop::RF_AGC, 1);
            let _ = api.prop_set(prop::RF_MONITOR, 0);
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
