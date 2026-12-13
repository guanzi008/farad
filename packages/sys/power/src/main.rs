//! `power.mod` — Full Battery Hub, Settings, Diagnostics & Calibration (`P1 v2`).
//!
//! Replaces the legacy Settings -> Battery submenu with a cohesive single-scroll hub:
//! scrollable Battery Progress Bar hero (%, V, mA, mAh, runtime), direct Battery settings
//! & threshold tweaks, and full-screen Lab subviews (Live Graph, Load-Sag, Stats, Calib).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_SHEET_SELECTED, key,
    krx_entry, nth_packed_slice, prop,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<PowerState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn update_title(api: &KrxApiTable, view: u8) {
    let t = nth_packed_slice(
        b"Battery\0Live Graph\0Load-Sag Test\0Cell Stats\0Auto Calibrate\0",
        view.min(4),
    );
    set_title(api, t);
}

#[inline(never)]
fn adjust_scroll(st: &mut PowerState, animate: bool) {
    let target = if st.home_sel == 0 {
        0
    } else {
        let row_y = ROW_START_Y + (st.home_sel as i16) * ROW_STEP_Y;
        let mut ty = st.target_y;
        if row_y - ty < 11 {
            ty = row_y - 11;
        } else if row_y + ROW_STEP_Y - ty > 62 {
            ty = row_y + ROW_STEP_Y - 62;
        }
        clamp_i16(ty, 0, MAX_SCROLL_Y)
    };
    st.target_y = target;
    if !animate {
        st.cur_y = target;
    }
}

#[inline(never)]
fn sample_now(api: &KrxApiTable, st: &mut PowerState) {
    let v = api.prop_get32(prop::BATT_MV) as u16;
    let i_ma = api.prop_get32(prop::BATT_MA) as u16;
    let pct = api.prop_get(prop::BATT_PCT);
    let adc = api.prop_get32(prop::BATT_ADC) as u16;
    let temp = api.prop_get32(prop::MCU_TEMP) as i16;

    if st.v_mv > 0 {
        let diff = if v >= st.v_mv { v - st.v_mv } else { st.v_mv - v };
        st.v_ripple_mv = ((st.v_ripple_mv as u32 * 3 + diff as u32) >> 2) as u16;
    }

    st.v_mv = v;
    st.i_ma = i_ma;
    st.pct = pct;
    st.adc_raw = adc;
    st.temp_dc = temp;
    st.mah_uamp_s = st.mah_uamp_s.saturating_add(i_ma as u32);

    if v > 0 {
        if v < st.v_min { st.v_min = v; }
        if v > st.v_max { st.v_max = v; }
    }

    let head = st.ring_head as usize;
    unsafe {
        *st.v_ring.get_unchecked_mut(head) = v;
        *st.i_ring.get_unchecked_mut(head) = i_ma;
    }
    st.ring_head = ((head + 1) & (RING_CAP - 1)) as u8;
    if (st.ring_len as usize) < RING_CAP {
        st.ring_len += 1;
    }

    if st.ring_len >= 4 {
        let span = (st.ring_len as usize).min(30);
        let oldest_idx = (st.ring_head as usize + RING_CAP - span) & (RING_CAP - 1);
        let v_old = unsafe { *st.v_ring.get_unchecked(oldest_idx) } as i32;
        let dv = (v as i32) - v_old;
        let abs_dv = if dv < 0 { (-dv) as u32 } else { dv as u32 };
        let scaled = udiv32(api, abs_dv.saturating_mul(120), span as u32).min(9999) as i16;
        st.dv_dt_mv_min = if dv < 0 { -scaled } else { scaled };
    }
}

#[inline(never)]
fn tick_sag_test(api: &KrxApiTable, st: &mut PowerState) {
    if st.sag_active == 0 {
        return;
    }
    st.sag_ticks = st.sag_ticks.saturating_add(1);
    if st.sag_ticks >= 4 {
        let v1 = api.prop_get32(prop::BATT_MV) as u16;
        let i1 = api.prop_get32(prop::BATT_MA) as u16;
        if st.load_mode != 0 {
            let _ = api.prop_set(prop::RF_TX, 0);
        } else {
            let _ = api.prop_set(prop::FLASHLIGHT, st.sag_saved_torch);
        }
        st.sag_v1 = v1;
        st.sag_i1 = i1;
        st.sag_active = 0;
        let dv = st.sag_v0.saturating_sub(v1) as u32;
        let di = i1.saturating_sub(st.sag_i0).max(10) as u32;
        st.sag_r_mohm = udiv32(api, dv.saturating_mul(1000), di).min(9999) as u16;
        st.sag_load_mw = udiv32(api, (v1 as u32).saturating_mul(di), 1000).min(65535) as u16;
        api.show_toast(b"Cell Test Done", 1000);
    }
}

#[inline(never)]
fn step_nav(api: &KrxApiTable, st: &mut PowerState, dir: i8) {
    match st.view {
        VIEW_HOME => {
            if st.editing != 0 {
                let d = dir as i16;
                match st.home_sel {
                    5 => st.cal_tweak_mv = clamp_i16(st.cal_tweak_mv + d * 10, -500, 500),
                    6 => {
                        let lo = (st.shut_mv as i16 + 200).max(6000);
                        st.warn_mv = clamp_i16(st.warn_mv as i16 + d * 50, lo, 7600) as u16;
                    }
                    7 => {
                        let hi = (st.warn_mv as i16 - 200).min(7000);
                        st.shut_mv = clamp_i16(st.shut_mv as i16 + d * 50, 5800, hi) as u16;
                    }
                    _ => {}
                }
                return;
            }
            st.home_sel = if dir < 0 {
                if st.home_sel == 0 { HOME_ITEMS - 1 } else { st.home_sel - 1 }
            } else if st.home_sel + 1 >= HOME_ITEMS {
                0
            } else {
                st.home_sel + 1
            };
            adjust_scroll(st, api.prop_get(prop::UI_ANIMATIONS) != 0);
        }
        VIEW_GRAPH => {
            st.graph_span = if dir < 0 {
                if st.graph_span == 0 { 2 } else { st.graph_span - 1 }
            } else if st.graph_span >= 2 {
                0
            } else {
                st.graph_span + 1
            };
        }
        VIEW_CALIB => {
            if st.cal_mode != 0 {
                let next = (st.cal_ref_mv as i32) + (dir as i32) * 10;
                st.cal_ref_mv = next.clamp(6000, 8600) as u16;
            }
        }
        _ => {}
    }
}

#[inline(never)]
fn on_confirm_home(api: &KrxApiTable, st: &mut PowerState) {
    if st.editing != 0 {
        st.editing = 0;
        let _ = call_page(api, PAGE_PREFS, st, 3);
        return;
    }
    if st.home_sel <= 3 {
        let _ = call_page(api, PAGE_PREFS, st, 1);
    } else if st.home_sel == 4 {
        let next = u8::from(api.prop_get(prop::CHARGE_DETECT) == 0);
        if api.pref_set(prop::CHARGE_DETECT, next) {
            st.dirty = 1;
        }
    } else if st.home_sel <= 7 {
        st.editing = 1;
    } else if st.home_sel < HOME_ITEMS {
        st.view = st.home_sel - 7; // 1=Graph, 2=Test, 3=Stats, 4=Calib
        if st.view == VIEW_CALIB && st.v_mv >= 6000 {
            st.cal_ref_mv = (st.v_mv / 10) * 10;
        }
        update_title(api, st.view);
    }
}

#[inline(never)]
fn key_step(k: u8, view: u8, editing: bool, nav: u8) -> i8 {
    let is_adj = view == VIEW_CALIB || (view == VIEW_HOME && editing);
    let mut d: i8 = if k == key::UP || k == key::KEY2 || k == key::KEY4 || k == key::SIDE1 {
        -1
    } else if k == key::DOWN || k == key::KEY8 || k == key::KEY6 || k == key::SIDE2 {
        1
    } else {
        0
    };
    if ((k == key::UP || k == key::DOWN) && nav != 0 && !is_adj)
        || ((k == key::KEY2 || k == key::KEY8) && is_adj)
    {
        d = -d;
    }
    if view == VIEW_CALIB && (k == key::KEY4 || k == key::SIDE1 || k == key::KEY6 || k == key::SIDE2) {
        d * 10
    } else {
        d
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut PowerState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            let mut redraw = false;
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 1) >> 1 } else { (diff - 1) >> 1 };
                redraw = true;
            }
            let dt = (ev.payload as u32).max(16);
            if st.held_key != 0 {
                let dtu = dt as u16;
                if st.repeat_ms > dtu {
                    st.repeat_ms -= dtu;
                } else {
                    let step = key_step(st.held_key - 1, st.view, st.editing != 0, api.prop_get(prop::NAV_LAYOUT));
                    if step != 0 {
                        step_nav(api, st, step);
                        redraw = true;
                    }
                    let mut ms = 30u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 25;
                    if api.prop_get(prop::FAST_SCROLL) != 0 && st.repeat_steps >= 4 {
                        ms = (ms >> 1).max(20);
                    }
                    st.repeat_steps = st.repeat_steps.saturating_add(1);
                    st.repeat_ms = ms;
                }
            }
            st.sample_ms = st.sample_ms.saturating_add(dt);
            if st.sample_ms >= 500 {
                st.sample_ms -= 500;
                st.uptime_s = st.uptime_s.saturating_add(1);
                sample_now(api, st);
                tick_sag_test(api, st);
                redraw = true;
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            step_nav(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
            1
        }
        KRX_EV_MODAL => {
            if ev.flags == MODAL_RESULT_SHEET_SELECTED {
                st.modal_tag = ev.key;
                st.modal_pick = ev.payload as u8;
                let _ = call_page(api, PAGE_PREFS, st, 2);
            }
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT {
                    if st.editing != 0 {
                        st.editing = 0;
                        let _ = call_page(api, PAGE_PREFS, st, 3);
                        return 1;
                    }
                    if st.view != VIEW_HOME {
                        st.view = VIEW_HOME;
                        update_title(api, VIEW_HOME);
                        return 1;
                    }
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            let step = key_step(ev.key, st.view, st.editing != 0, api.prop_get(prop::NAV_LAYOUT));
            if step != 0 {
                st.held_key = ev.key.wrapping_add(1);
                st.repeat_steps = 0;
                st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
                step_nav(api, st, step);
                return 1;
            }
            match ev.key {
                key::EXIT => {
                    st.held_key = 0;
                    u32::from(st.editing != 0 || st.view != VIEW_HOME)
                }
                key::STAR => {
                    match st.view {
                        VIEW_GRAPH => step_nav(api, st, 1),
                        VIEW_TEST => st.load_mode = u8::from(st.load_mode == 0),
                        VIEW_CALIB => {
                            st.cal_mode = u8::from(st.cal_mode == 0);
                            if st.cal_mode != 0 && st.v_mv >= 6000 {
                                st.cal_ref_mv = (st.v_mv / 10) * 10;
                            }
                        }
                        _ => {}
                    }
                    1
                }
                key::MENU | key::KEY5 => {
                    match st.view {
                        VIEW_HOME => on_confirm_home(api, st),
                        VIEW_GRAPH => {
                            st.graph_metric = if st.graph_metric >= 2 { 0 } else { st.graph_metric + 1 };
                        }
                        VIEW_TEST => { let _ = call_page(api, PAGE_LAB, st, 1); }
                        VIEW_STATS => { let _ = call_page(api, PAGE_LAB, st, 3); }
                        VIEW_CALIB => {
                            let cmd = if st.cal_mode == 0 { 2 } else { 1 };
                            let _ = call_page(api, PAGE_CALIB, st, cmd);
                        }
                        _ => {}
                    }
                    1
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut PowerState as *mut u8,
                    core::mem::size_of::<PowerState>(),
                )
            };
            kern_sdk::util::fill_bytes(raw, 0);
            st.v_min = 0xFFFF;
            st.cal_ref_mv = 7800;
            st.warn_mv = 6800;
            st.shut_mv = 6300;
            st.is_k1 = 1;
            let _ = call_page(api, PAGE_PREFS, st, 0);
            update_title(api, VIEW_HOME);
            sample_now(api, st);
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) }
        }
        KRX_OP_RENDER => {
            api.clear();
            let pg = match st.view {
                VIEW_HOME => PAGE_LIVE,
                VIEW_GRAPH => PAGE_GRAPH,
                VIEW_TEST => PAGE_LAB,
                VIEW_STATS => PAGE_STATS,
                _ => PAGE_CALIB,
            };
            let _ = call_page(api, pg, st, 0);
            api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
            1
        }
        KRX_OP_EXIT => {
            if st.sag_active != 0 {
                if st.load_mode != 0 {
                    let _ = api.prop_set(prop::RF_TX, 0);
                } else {
                    let _ = api.prop_set(prop::FLASHLIGHT, st.sag_saved_torch);
                }
                st.sag_active = 0;
            }
            if st.dirty != 0 {
                let _ = api.flush();
            }
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
