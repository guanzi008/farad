//! Farad High-Refresh Spectrum Analyzer, Dithered Waterfall & Baseband Scope (`spectrum.pkg`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_NUMBER_DONE,
    MODAL_RESULT_SHEET_SELECTED, Op, key, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *mut State) -> u32 {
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
fn update_status_bar(api: &KrxApiTable, st: *mut State) {
    call_block(api, BLK_STATUS, CMD_STATUS_BAR, st);
}

fn set_view(api: &KrxApiTable, st: &mut State, next_view: u8) {
    let prev = st.active_view;
    st.active_view = next_view.min(VIEW_SETTINGS);
    if st.active_view < VIEW_SETTINGS {
        st.cfg.view_mode = st.active_view;
        st.prev_view = st.active_view;
    }
    if prev == VIEW_SCOPE && st.active_view != VIEW_SCOPE {
        call_block(api, BLK_SCOPE, CMD_SCOPE_STOP, st);
    } else if prev != VIEW_SCOPE && st.active_view == VIEW_SCOPE {
        if st.monitoring != 0 {
            call_block(api, BLK_SWEEP, CMD_SET_MONITOR, st);
        }
        call_block(api, BLK_SCOPE, CMD_SCOPE_START, st);
    }
    st.view_wipe = if st.ui_anim != 0 && st.active_view < VIEW_SETTINGS { 0 } else { 16 };
}

fn step_cursor(st: &mut State, delta: i16) {
    let next = (st.cur_bin as i16 + delta).clamp(0, (NUM_BINS - 1) as i16) as u8;
    st.cur_bin = next;
    if st.ui_anim == 0 {
        st.cur_x_q4 = ((next as i16) * 2 + 1) << 4;
    }
}

fn on_key(api: &KrxApiTable, st: &mut State, k: u8, state: u32) -> u32 {
    if state == key::STATE_HELD && (k == key::MENU || k == key::KEY5) && st.active_view != VIEW_SETTINGS {
        st.menu_open = u8::from(st.menu_open == 0);
        st.exit_arm = 0;
        if st.ui_anim == 0 {
            st.menu_x_q4 = if st.menu_open != 0 { 44 << 4 } else { 128 << 4 };
        }
        return 1;
    }
    // Always consume EXIT release so backing out of menus/modals never leaks an EXIT to the OS
    if state != key::STATE_PRESSED {
        return u32::from(k == key::EXIT);
    }
    if k != key::EXIT {
        st.exit_arm = 0;
    }

    // Full-screen native Settings View
    if st.active_view == VIEW_SETTINGS {
        match k {
            key::EXIT => {
                if st.launched_from_hook != 0 {
                    return 0;
                }
                set_view(api, st, st.prev_view.min(VIEW_SCOPE));
            }
            key::UP | key::KEY2 => { call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (2 << 8), st); }
            key::DOWN | key::KEY8 => { call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (1 << 8), st); }
            key::MENU | key::KEY5 | key::KEY6 | key::KEY4 => {
                let dir: u32 = if k == key::KEY4 { 2 } else { 1 };
                let rc = call_block(api, BLK_SHEETS, CMD_SET_ACT | (dir << 8), st);
                if rc == 2 {
                    call_block(api, BLK_IO, CMD_MENU_SAVE, st);
                } else if rc == 3 {
                    call_block(api, BLK_IO, CMD_SET_RESET, st);
                }
            }
            _ => return 0,
        }
        update_status_bar(api, st);
        return 1;
    }

    // Slide-In Quick Action Menu
    if st.menu_open != 0 {
        match k {
            key::EXIT | key::F | key::HASH => st.menu_open = 0,
            key::UP | key::KEY2 => { call_block(api, BLK_CFG, CMD_STEP_MENU | (2 << 8), st); }
            key::DOWN | key::KEY8 => { call_block(api, BLK_CFG, CMD_STEP_MENU | (1 << 8), st); }
            key::MENU | key::KEY5 | key::KEY6 | key::KEY4 => {
                let dir: u32 = if k == key::KEY4 { 2 } else { 1 };
                let prev_view = st.active_view;
                let rc = call_block(api, BLK_CFG, CMD_MENU_ACT | (dir << 8), st);
                if rc == 3 {
                    st.menu_open = 0;
                    st.menu_x_q4 = 128 << 4;
                    set_view(api, st, VIEW_SETTINGS);
                } else if st.cfg.view_mode != prev_view {
                    set_view(api, st, st.cfg.view_mode);
                }
            }
            _ => return 0,
        }
        update_status_bar(api, st);
        return 1;
    }

    match k {
        key::KEY4 => step_cursor(st, -1),
        key::KEY6 => step_cursor(st, 1),
        key::UP | key::KEY2 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = (st.cfg.scope_tbase + 1) % 3;
            } else {
                call_block(api, BLK_CFG, CMD_SHIFT_CENTER | (1 << 8), st);
            }
        }
        key::DOWN | key::KEY8 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = if st.cfg.scope_tbase == 0 { 2 } else { st.cfg.scope_tbase - 1 };
            } else {
                call_block(api, BLK_CFG, CMD_SHIFT_CENTER | (2 << 8), st);
            }
        }
        key::MENU | key::KEY5 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_fft ^= 1;
            } else {
                call_block(api, BLK_SWEEP, CMD_SET_MONITOR | (1 << 8), st);
            }
        }
        key::STAR => set_view(api, st, (st.active_view + 1) & 3),
        key::F | key::HASH => {
            st.menu_open = 1;
            if st.ui_anim == 0 {
                st.menu_x_q4 = 44 << 4;
            }
        }
        key::KEY1 => {
            st.cfg.span_idx = (st.cfg.span_idx + 1) % (SPANS_HZ.len() as u8);
            st.sweep_pos = 0;
        }
        key::KEY3 => {
            st.cfg.dither_mode = (st.cfg.dither_mode + 1) % 5;
        }
        key::KEY7 => {
            if st.marker_on != 0 && st.marker_bin == st.cur_bin {
                st.marker_on = 0;
            } else {
                st.marker_on = 1;
                st.marker_bin = st.cur_bin;
                st.marker_val = st.raw[st.cur_bin as usize];
            }
        }
        key::KEY9 => {
            st.cur_bin = st.peak_bin;
            if st.ui_anim == 0 {
                st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
            }
        }
        key::KEY0 => st.frozen ^= 1,
        key::EXIT => {
            if st.monitoring != 0 {
                call_block(api, BLK_SWEEP, CMD_SET_MONITOR, st);
            } else if st.frozen != 0 {
                st.frozen = 0;
            } else if st.marker_on != 0 {
                st.marker_on = 0;
            } else if st.exit_arm > 0 {
                return 0; // Deliberate second tap exits app cleanly
            } else {
                st.exit_arm = 45; // ~1.2s double-tap window prevents accidental exit
                api.show_toast(b"Press EXIT again", 900);
            }
        }
        _ => return 0,
    }
    update_status_bar(api, st);
    1
}

fn on_tick(api: &KrxApiTable, st: &mut State) -> u32 {
    st.tick = st.tick.wrapping_add(1);
    st.frame = st.frame.wrapping_add(1);
    if st.exit_arm > 0 {
        st.exit_arm -= 1;
    }

    if st.active_view == VIEW_SETTINGS {
        let d = st.set_target_y - st.set_scroll_y;
        if d != 0 {
            st.set_scroll_y += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
            return 1;
        }
        return 0;
    }

    // Smooth Q4 cursor, live split-ratio resize, menu drawer & wipe animations
    let tgt_cx = ((st.cur_bin as i16) * 2 + 1) << 4;
    st.cur_x_q4 = ease_q4(st.cur_x_q4, tgt_cx, st.ui_anim);
    let tgt_sy = split_target_y(st) << 4;
    st.split_y_q4 = ease_q4(st.split_y_q4, tgt_sy, st.ui_anim);
    let tgt_mx = if st.menu_open != 0 { 44 << 4 } else { 128 << 4 };
    st.menu_x_q4 = ease_q4(st.menu_x_q4, tgt_mx, st.ui_anim);
    let tgt_mp = ((st.menu_sel.saturating_sub(st.menu_top) as i16) * 9) << 4;
    st.menu_pill_q4 = ease_q4(st.menu_pill_q4, tgt_mp, st.ui_anim);
    if st.view_wipe < 16 {
        st.view_wipe = st.view_wipe.saturating_add(3).min(16);
    }

    if st.frozen == 0 {
        if st.active_view == VIEW_SCOPE {
            call_block(api, BLK_SCOPE, CMD_SCOPE_TICK, st);
        } else if st.monitoring != 0 {
            call_block(api, BLK_SWEEP, CMD_MONITOR_TICK, st);
        } else {
            call_block(api, BLK_SWEEP, CMD_SWEEP_SLICE, st);
        }
    }

    if (st.tick & 3) == 0 {
        update_status_bar(api, st);
    }
    1
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            unsafe {
                core::ptr::write_bytes(st as *mut State as *mut u8, 0, core::mem::size_of::<State>());
            }
            st.saved_freq_hz = api.prop_get32(prop::RF_FREQ).max(145_500_000);
            st.saved_mod = api.prop_get(prop::RF_MODULATION);
            st.center_hz = st.saved_freq_hz;
            st.ui_anim = api.prop_get(prop::UI_ANIMATIONS);
            st.cur_bin = (NUM_BINS / 2) as u8;
            st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
            st.menu_x_q4 = 128 << 4;
            st.nf_val = 40;
            st.dyn_rng = 56;
            st.view_wipe = 16;
            call_block(api, BLK_IO, CMD_MENU_LOAD, st);
            st.split_y_q4 = split_target_y(st) << 4;
            if ((param as usize) & 0xFF) == 1 {
                st.launched_from_hook = 1;
                st.active_view = VIEW_SETTINGS;
                st.prev_view = st.cfg.view_mode.min(VIEW_SCOPE);
            } else {
                st.launched_from_hook = 0;
                st.active_view = st.cfg.view_mode.min(VIEW_SCOPE);
                st.prev_view = st.active_view;
                if st.active_view == VIEW_SCOPE {
                    call_block(api, BLK_SCOPE, CMD_SCOPE_START, st);
                }
            }
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => on_key(api, st, ev.key, ev.payload),
                KRX_EV_ENCODER => {
                    let d = (ev.payload as i32).clamp(-8, 8) as i16;
                    if d != 0 {
                        if st.active_view == VIEW_SETTINGS {
                            let dir = if d > 0 { 1u32 } else { 2u32 };
                            call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (dir << 8), st);
                        } else if st.menu_open != 0 {
                            let dir = if d > 0 { 1u32 } else { 2u32 };
                            call_block(api, BLK_CFG, CMD_STEP_MENU | (dir << 8), st);
                        } else {
                            step_cursor(st, d);
                        }
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_MODAL => {
                    let res = (ev.payload & 0xFF) as u8;
                    let tag = ev.key;
                    if tag == MODAL_FREQ && res == MODAL_RESULT_NUMBER_DONE {
                        let khz = (ev.payload >> 8) as u32;
                        let hz = khz.saturating_mul(1_000).clamp(18_000_000, 1_299_000_000);
                        st.center_hz = hz;
                        st.sweep_pos = 0;
                        update_status_bar(api, st);
                        1
                    } else if res == MODAL_RESULT_SHEET_SELECTED {
                        let sel = ((ev.payload >> 8) & 0xFF) as u32;
                        if tag == MODAL_BAND {
                            call_block(api, BLK_CFG, CMD_MENU_BAND | (sel << 8), st);
                        } else {
                            let packed = ((tag as u32) << 8) | (sel << 16);
                            if call_block(api, BLK_SHEETS, CMD_SET_SHEET | packed, st) == 2 {
                                call_block(api, BLK_IO, CMD_MENU_SAVE, st);
                            }
                            if st.active_view != VIEW_SETTINGS && st.cfg.view_mode != st.active_view {
                                set_view(api, st, st.cfg.view_mode);
                            }
                        }
                        update_status_bar(api, st);
                        1
                    } else {
                        // Consume canceled modal cleanly so EXIT never cascades to quitting app
                        1
                    }
                }
                KRX_EV_TICK => on_tick(api, st),
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            match st.active_view {
                VIEW_SETTINGS => {
                    call_block(api, BLK_SETTINGS, CMD_SET_RENDER, st);
                }
                VIEW_WF => {
                    call_block(api, BLK_WATERFALL, CMD_RENDER, st);
                }
                VIEW_SCOPE => {
                    call_block(api, BLK_SCOPE, CMD_RENDER, st);
                }
                _ => {
                    call_block(api, BLK_SPEC, CMD_RENDER, st);
                    call_block(api, BLK_HUD, CMD_RENDER, st);
                    call_block(api, BLK_BAR, CMD_RENDER, st);
                }
            }
            if st.active_view != VIEW_SETTINGS && (st.menu_open != 0 || (st.menu_x_q4 >> 4) < 127) {
                call_block(api, BLK_MENU, CMD_RENDER, st);
            }
            0
        }
        KRX_OP_EXIT => {
            if st.dma_active != 0 {
                call_block(api, BLK_SCOPE, CMD_SCOPE_STOP, st);
            }
            if st.monitoring != 0 {
                let _ = api.prop_set(prop::RF_MONITOR, 0);
            }
            let _ = api.prop_set(prop::RF_MODULATION, st.saved_mod);
            let _ = api.call_op(Op::RfTune, st.saved_freq_hz as usize, 1, 12_500);
            0
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
