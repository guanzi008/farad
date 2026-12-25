//! Farad High-Refresh SDR Spectrum Analyzer, Dithered Waterfall & Baseband Scope (`spectrum.pkg`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_NUMBER_DONE,
    MODAL_RESULT_SHEET_SELECTED, Op, krx_entry, prop, sub,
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

#[inline(never)]
fn apply_refresh_override(api: &KrxApiTable, st: &State) {
    // Caller-scoped live override: boosts LCD refresh up to 83 Hz for silky FRC ghosting
    // without touching user prefs or slowing down other apps (auto-reverted on exit!).
    if st.cfg.lcd_refresh > 0 {
        let _ = api.prop_set(prop::REFRESH_RATE, st.cfg.lcd_refresh.min(3));
    }
}

fn set_view(api: &KrxApiTable, st: &mut State, next_view: u8) {
    let prev = st.active_view;
    st.active_view = next_view.min(VIEW_HITS);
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
    st.view_wipe = if st.ui_anim != 0 && st.active_view < VIEW_SETTINGS {
        0
    } else {
        16
    };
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
    let tgt_mx = if st.menu_open != 0 { 40 << 4 } else { 128 << 4 };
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
                core::ptr::write_bytes(
                    st as *mut State as *mut u8,
                    0,
                    core::mem::size_of::<State>(),
                );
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
            apply_refresh_override(api, st);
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
                KRX_EV_KEY => {
                    let cmd = CMD_INPUT_KEY | ((ev.key as u32) << 8) | ((ev.payload & 0xFF) << 16);
                    let rc = call_block(api, BLK_INPUT, cmd, st);
                    let action = rc >> 8;
                    match action {
                        1 => {
                            set_view(api, st, (st.active_view + 1) & 3);
                        }
                        2 => {
                            set_view(api, st, st.prev_view.min(VIEW_SCOPE));
                        }
                        3 => {
                            set_view(api, st, VIEW_SETTINGS);
                        }
                        4 => {
                            call_block(api, BLK_SWEEP, CMD_SET_MONITOR | (1 << 8), st);
                        }
                        5 => {
                            call_block(api, BLK_SWEEP, CMD_SET_MONITOR, st);
                        }
                        6 => {
                            call_block(api, BLK_CFG, CMD_SHIFT_CENTER | (1 << 8), st);
                        }
                        7 => {
                            call_block(api, BLK_CFG, CMD_SHIFT_CENTER | (2 << 8), st);
                        }
                        8 => {
                            call_block(api, BLK_INPUT, CMD_PEAK_NEXT, st);
                        }
                        9 => {
                            call_block(api, BLK_STATUS, CMD_LOG_HIT, st);
                        }
                        10 => {
                            call_block(api, BLK_CFG, CMD_STEP_MENU | (2 << 8), st);
                        }
                        11 => {
                            call_block(api, BLK_CFG, CMD_STEP_MENU | (1 << 8), st);
                        }
                        12 => {
                            call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (2 << 8), st);
                        }
                        13 => {
                            call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (1 << 8), st);
                        }
                        14 | 15 => {
                            let dir = if action == 15 { 2u32 } else { 1u32 };
                            let prev_v = st.active_view;
                            let mr = call_block(api, BLK_CFG, CMD_MENU_ACT | (dir << 8), st);
                            if mr == 3 {
                                st.menu_open = 0;
                                st.menu_x_q4 = 128 << 4;
                                st.set_cat = CAT_HUB;
                                st.set_sel = 0;
                                st.set_scroll_y = 0;
                                st.set_target_y = 0;
                                set_view(api, st, VIEW_SETTINGS);
                            } else if mr == 4 {
                                call_block(api, BLK_STATUS, CMD_LOG_HIT, st);
                            } else if mr == 5 {
                                call_block(api, BLK_CFG, CMD_REF_CAPTURE, st);
                            } else if mr == 6 {
                                st.menu_open = 0;
                                st.menu_x_q4 = 128 << 4;
                                set_view(api, st, VIEW_HITS);
                            } else if st.cfg.view_mode != prev_v {
                                set_view(api, st, st.cfg.view_mode);
                            }
                            apply_refresh_override(api, st);
                        }
                        16 | 17 => {
                            let dir = if action == 17 { 2u32 } else { 1u32 };
                            let b = if st.set_cat >= CAT_SIGNAL {
                                BLK_SHEETS2
                            } else {
                                BLK_SHEETS
                            };
                            let sr = call_block(api, b, CMD_SET_ACT | (dir << 8), st);
                            if sr == 2 {
                                call_block(api, BLK_IO, CMD_MENU_SAVE, st);
                                apply_refresh_override(api, st);
                            } else if sr == 3 {
                                call_block(api, BLK_IO, CMD_SET_RESET, st);
                                apply_refresh_override(api, st);
                            }
                        }
                        18 => {
                            call_block(api, BLK_HITS, CMD_HITS_ACT | (2 << 8), st);
                        }
                        19 => {
                            call_block(api, BLK_HITS, CMD_HITS_ACT | (1 << 8), st);
                        }
                        20 => {
                            if call_block(api, BLK_HITS, CMD_HITS_ACT | (3 << 8), st) == 2 {
                                set_view(api, st, st.prev_view.min(VIEW_WF));
                                call_block(api, BLK_SWEEP, CMD_SET_MONITOR | (1 << 8), st);
                            }
                        }
                        21 => {
                            call_block(api, BLK_HITS, CMD_HITS_ACT | (4 << 8), st);
                        }
                        _ => {}
                    }
                    if (rc & 1) != 0 {
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_ENCODER => {
                    let d = (ev.payload as i32).clamp(-8, 8) as i16;
                    if d != 0 {
                        if st.active_view == VIEW_HITS {
                            let dir = if d > 0 { 1u32 } else { 2u32 };
                            call_block(api, BLK_HITS, CMD_HITS_ACT | (dir << 8), st);
                        } else if st.active_view == VIEW_SETTINGS {
                            let dir = if d > 0 { 1u32 } else { 2u32 };
                            call_block(api, BLK_CFG, CMD_STEP_SETTINGS | (dir << 8), st);
                        } else if st.menu_open != 0 {
                            let dir = if d > 0 { 1u32 } else { 2u32 };
                            call_block(api, BLK_CFG, CMD_STEP_MENU | (dir << 8), st);
                        } else {
                            let next =
                                (st.cur_bin as i16 + d).clamp(0, (NUM_BINS - 1) as i16) as u8;
                            st.cur_bin = next;
                            if st.ui_anim == 0 {
                                st.cur_x_q4 = ((next as i16) * 2 + 1) << 4;
                            }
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
                        st.center_hz = khz.saturating_mul(1_000).clamp(18_000_000, 1_299_000_000);
                        st.sweep_pos = 0;
                    } else if res == MODAL_RESULT_SHEET_SELECTED {
                        let sel = ((ev.payload >> 8) & 0xFF) as u32;
                        if tag == MODAL_BAND {
                            call_block(api, BLK_CFG, CMD_MENU_BAND | (sel << 8), st);
                        } else {
                            let packed = ((tag as u32) << 8) | (sel << 16);
                            if call_block(api, BLK_SHEETS2, CMD_SET_SHEET | packed, st) == 2 {
                                call_block(api, BLK_IO, CMD_MENU_SAVE, st);
                                apply_refresh_override(api, st);
                            }
                            if st.active_view != VIEW_SETTINGS && st.cfg.view_mode != st.active_view
                            {
                                set_view(api, st, st.cfg.view_mode);
                            }
                        }
                    }
                    update_status_bar(api, st);
                    1
                }
                KRX_EV_TICK => on_tick(api, st),
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            match st.active_view {
                VIEW_HITS => {
                    call_block(api, BLK_HITS, CMD_RENDER, st);
                }
                VIEW_SETTINGS => {
                    let b = if st.set_cat >= CAT_SIGNAL {
                        BLK_SETTINGS2
                    } else {
                        BLK_SETTINGS
                    };
                    call_block(api, b, CMD_SET_RENDER, st);
                }
                VIEW_WF => {
                    call_block(api, BLK_WATERFALL, CMD_RENDER, st);
                    call_block(api, BLK_BAR, CMD_RENDER, st);
                }
                VIEW_SCOPE => {
                    if st.cfg.scope_fft != 0 {
                        call_block(api, BLK_FFT, CMD_RENDER, st);
                    } else {
                        call_block(api, BLK_SCOPE, CMD_RENDER, st);
                    }
                }
                _ => {
                    call_block(api, BLK_SPEC, CMD_RENDER, st);
                    call_block(api, BLK_HUD, CMD_RENDER, st);
                    call_block(api, BLK_BAR, CMD_RENDER, st);
                }
            }
            if st.active_view < VIEW_SETTINGS && (st.menu_open != 0 || (st.menu_x_q4 >> 4) < 127) {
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
