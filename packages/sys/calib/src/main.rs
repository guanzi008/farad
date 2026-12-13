//! `calib.mod` — Precision RF, Thermal, Audio & Hardware Calibration Workbench (`P1 v2`).
//!
//! Manages the 512 B factory `/sys/calib.dat` (atomic Ascon-128 MAC signed commits +
//! `/sys/calib.bak` rollback) alongside the 256 B extended `/pref/calib_ext.dat` (thermal
//! observer, 8-point XTAL temp LUT, FM deviation, subaudible/DTMF gains, VDDA/VOP trims)
//! and autonomous self-calibration routines (Auto-SQL, AFC XTAL Auto-Zero, Auto-VOX,
//! Room-Temp Thermal Self-Cal, 6-Pt Battery Curve Auto-Fit, and Safety Sanitizer).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED, Op, key, krx_entry,
    nth_packed_slice, prop,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<CalibState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn update_title(api: &KrxApiTable, view: u8) {
    let t = nth_packed_slice(
        b"Calibration\0Squelch & RSSI\0Frequency Trim\0TX Power (PA)\0Audio & Mic\0Thermal & VREF\0Battery Curve\0Save & Backup\0",
        view.min(7),
    );
    set_title(api, t);
}

#[inline(never)]
fn adjust_home_scroll(st: &mut CalibState, animate: bool) {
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
        clamp_i16(ty, 0, MAX_HOME_SCROLL)
    };
    st.target_y = target;
    if !animate {
        st.cur_y = target;
    }
}

#[inline(never)]
fn sample_live(api: &KrxApiTable, st: &mut CalibState) {
    st.rssi_dbm = api.prop_get32(prop::RF_RSSI) as i32 as i16;
    st.rssi_raw = rf_reg_read(api, 0x67) & 0x01FF;
    st.noise = api.prop_get(prop::RF_NOISE);
    st.glitch = api.prop_get(prop::RF_GLITCH);
    st.carrier = api.prop_get(prop::RF_CARRIER);
    st.afc_raw = (api.prop_get32(prop::RF_AFC) as u16) as i16;
    st.mic_lvl = api.prop_get32(prop::AUD_MIC_LEVEL) as u16;
    st.batt_adc = api.prop_get32(prop::BATT_ADC) as u16;
    st.batt_mv = api.prop_get32(prop::BATT_MV) as u16;
    st.freq_hz = api.prop_get32(prop::RF_FREQ);
    let t = api.prop_get32(prop::MCU_TEMP) as i16;
    st.temp_stable = u8::from((t - st.prev_temp_dc).unsigned_abs() <= 2);
    st.prev_temp_dc = st.temp_dc;
    st.temp_dc = t;
}

#[inline(never)]
fn tick_capture(api: &KrxApiTable, st: &mut CalibState) -> bool {
    if st.cap_mode == 1 {
        // Auto-SQL: 24 samples @ ~120ms cadence
        let idx = st.cap_cnt as usize;
        if idx < 24 {
            unsafe {
                *st.cap_rssi.get_unchecked_mut(idx) = st.rssi_raw;
                *st.cap_noise.get_unchecked_mut(idx) = st.noise;
                *st.cap_glitch.get_unchecked_mut(idx) = st.glitch;
            }
            st.cap_cnt += 1;
        }
        if st.cap_cnt >= 24 {
            st.cap_mode = 0;
            let _ = call_page(api, PAGE_AUTOSQL, st, 2);
        }
        return true;
    }
    if st.cap_mode == 2 {
        // AFC Auto-Zero: 12 samples
        let idx = st.cap_cnt as usize;
        if idx < 12 {
            unsafe { *st.cap_afc.get_unchecked_mut(idx) = st.afc_raw };
            st.cap_cnt += 1;
        }
        if st.cap_cnt >= 12 {
            st.cap_mode = 0;
            let _ = call_page(api, PAGE_XTAL, st, 2);
        }
        return true;
    }
    if st.cap_mode == 3 {
        // Auto-VOX: 16 mic ambient floor samples stored in cap_rssi[0..16]
        let idx = st.cap_cnt as usize;
        if idx < 16 {
            unsafe { *st.cap_rssi.get_unchecked_mut(idx) = st.mic_lvl };
            st.cap_cnt += 1;
        }
        if st.cap_cnt >= 16 {
            st.cap_mode = 0;
            let _ = call_page(api, PAGE_AUDIO, st, 2);
        }
        return true;
    }
    false
}

#[inline(never)]
fn step_sub_list(st: &mut CalibState, count: u8, vis: u8, dir: i8) {
    st.sub_sel = if dir < 0 {
        if st.sub_sel == 0 { count - 1 } else { st.sub_sel - 1 }
    } else if st.sub_sel + 1 >= count {
        0
    } else {
        st.sub_sel + 1
    };
    if st.sub_sel < st.sub_top {
        st.sub_top = st.sub_sel;
    } else if st.sub_sel >= st.sub_top + vis {
        st.sub_top = st.sub_sel - (vis - 1);
    }
}

#[inline(never)]
fn handle_nav(api: &KrxApiTable, st: &mut CalibState, dir: i8) {
    st.adj_dir = dir;
    if st.view == VIEW_HOME {
        st.home_sel = if dir < 0 {
            if st.home_sel == 0 { HOME_ITEMS - 1 } else { st.home_sel - 1 }
        } else if st.home_sel + 1 >= HOME_ITEMS {
            0
        } else {
            st.home_sel + 1
        };
        adjust_home_scroll(st, api.prop_get(prop::UI_ANIMATIONS) != 0);
    } else if st.view == VIEW_AUTOSQL {
        if st.editing != 0 {
            let _ = call_page(api, PAGE_AUTOSQL, st, 3);
        } else {
            st.sql_lvl = clamp_i16(st.sql_lvl as i16 + dir as i16, 1, 9) as u8;
        }
    } else if st.view == VIEW_XTAL {
        let _ = call_page(api, PAGE_XTAL, st, 1);
    } else if st.view == VIEW_TXPA {
        if st.editing != 0 {
            let _ = call_page(api, PAGE_TXPA, st, 1);
        } else {
            st.sub_sel = if dir < 0 {
                if st.sub_sel == 0 { 2 } else { st.sub_sel - 1 }
            } else if st.sub_sel >= 2 {
                0
            } else {
                st.sub_sel + 1
            };
        }
    } else if st.view == VIEW_AUDIO {
        if st.editing != 0 {
            let _ = call_page(api, PAGE_AUDIO, st, 1);
        } else {
            step_sub_list(st, 15, 3, dir);
        }
    } else if st.view == VIEW_THERMAL {
        if st.editing != 0 {
            let _ = call_page(api, PAGE_THERMAL, st, 1);
        } else {
            step_sub_list(st, 6, 3, dir);
        }
    } else if st.view == VIEW_BATTERY {
        if st.editing != 0 {
            let _ = call_page(api, PAGE_BATTERY, st, 1);
        } else {
            step_sub_list(st, 7, 3, dir);
        }
    } else if st.view == VIEW_AUDIT {
        step_sub_list(st, 5, 4, dir);
    }
}

#[inline(never)]
fn on_confirm(api: &KrxApiTable, st: &mut CalibState) {
    if st.view == VIEW_HOME {
        st.view = st.home_sel + 1;
        st.sub_sel = 0;
        st.sub_top = 0;
        st.editing = 0;
        if st.view == VIEW_AUTOSQL && st.sql_lvl == 0 {
            st.sql_lvl = 3;
        }
        if st.view == VIEW_AUDIO {
            // Enable BK4829 mic ADC + VOX detector so REG_64 mic level updates live
            let r30 = rf_reg_read(api, 0x30);
            rf_reg_write(api, 0x30, r30 | 0x0800);
            let r46 = rf_reg_read(api, 0x46);
            rf_reg_write(api, 0x46, r46 | 0x8000);
        }
        update_title(api, st.view);
    } else if st.view == VIEW_AUTOSQL {
        if st.cap_mode == 0 {
            st.cap_mode = 1;
            st.cap_cnt = 0;
            api.show_toast(b"Sampling noise...", 1200);
        }
    } else if st.view == VIEW_XTAL {
        let _ = call_page(api, PAGE_XTAL, st, 3); // Log (T_die, xtal) to LUT
    } else if st.view == VIEW_TXPA {
        st.editing = u8::from(st.editing == 0);
    } else if st.view == VIEW_AUDIO || st.view == VIEW_THERMAL || st.view == VIEW_BATTERY {
        st.editing = u8::from(st.editing == 0);
    } else if st.view == VIEW_AUDIT {
        if call_page(api, PAGE_AUDIT, st, 1) != 0 {
            let _ = call_page(api, PAGE_OPS, st, 2);
        }
    }
}

#[inline(never)]
fn on_star(api: &KrxApiTable, st: &mut CalibState) {
    if st.view == VIEW_AUTOSQL {
        if st.cap_mode == 0 {
            st.band_idx = u8::from(st.band_idx == 0);
            let f = if st.band_idx == 0 { 145_500_000 } else { 435_000_000 };
            let _ = api.call_op(Op::RfTune, f as usize, 0, 12_500);
        }
    } else if st.view == VIEW_XTAL {
        if st.cap_mode == 0 {
            st.cap_mode = 2;
            st.cap_cnt = 0;
            api.show_toast(b"AFC Auto-Zero...", 1000);
        }
    } else if st.view == VIEW_TXPA {
        st.editing = 0;
        st.pwr_idx = if st.pwr_idx >= 2 { 0 } else { st.pwr_idx + 1 };
    } else if st.view == VIEW_AUDIO {
        if st.cap_mode == 0 {
            st.cap_mode = 3;
            st.cap_cnt = 0;
            api.show_toast(b"Quiet room VOX...", 1200);
        }
    } else if st.view == VIEW_THERMAL {
        let _ = call_page(api, PAGE_THERMAL, st, 2); // Self-cal Room Temp
    } else if st.view == VIEW_BATTERY {
        let _ = call_page(api, PAGE_BATTERY, st, 2); // Auto-Fit 6-Pt Curve
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut CalibState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        let mut redraw = false;
        let diff = st.target_y - st.cur_y;
        if diff != 0 {
            st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
            redraw = true;
        }
        let dt = (ev.payload as u16).max(16);
        st.sample_ms = st.sample_ms.saturating_add(dt);
        let period = if st.cap_mode != 0 { 100 } else { 250 };
        if st.sample_ms >= period {
            st.sample_ms = 0;
            sample_live(api, st);
            if tick_capture(api, st) || st.view != VIEW_HOME {
                redraw = true;
            }
        }
        return u32::from(redraw);
    }
    if ev.kind == KRX_EV_MODAL {
        if ev.key == MODAL_CALIB_ACT && ev.flags == MODAL_RESULT_CONFIRMED {
            let _ = call_page(api, PAGE_OPS, st, 2);
            return 1;
        }
        return 0;
    }
    if ev.kind == KRX_EV_ENCODER {
        handle_nav(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
        return 1;
    }
    if ev.kind == KRX_EV_KEY {
        if ev.payload == key::STATE_RELEASED {
            if ev.key == key::EXIT {
                if st.cap_mode != 0 {
                    st.cap_mode = 0;
                    return 1;
                }
                if st.editing != 0 {
                    st.editing = 0;
                    return 1;
                }
                if st.view != VIEW_HOME {
                    st.view = VIEW_HOME;
                    update_title(api, VIEW_HOME);
                    return 1;
                }
                return 0;
            }
            return 0;
        }
        let is_repeat = ev.payload == 2;
        if ev.payload != key::STATE_PRESSED && !is_repeat {
            return 0;
        }
        let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
        let is_adj = st.editing != 0 || st.view == VIEW_XTAL;
        let k = ev.key;
        if k == key::EXIT {
            return u32::from(!is_repeat && (st.cap_mode != 0 || st.editing != 0 || st.view != VIEW_HOME));
        }
        if k == key::UP {
            handle_nav(api, st, if is_adj ^ flip { 1 } else { -1 });
            return 1;
        }
        if k == key::DOWN {
            handle_nav(api, st, if is_adj ^ flip { -1 } else { 1 });
            return 1;
        }
        if k == key::KEY2 {
            handle_nav(api, st, if is_adj { 1 } else { -1 });
            return 1;
        }
        if k == key::KEY8 {
            handle_nav(api, st, if is_adj { -1 } else { 1 });
            return 1;
        }
        if k == key::KEY4 || k == key::SIDE1 {
            if st.view == VIEW_TXPA && st.editing == 0 {
                st.band_idx = if st.band_idx == 0 { 6 } else { st.band_idx - 1 };
            } else if st.view == VIEW_AUTOSQL && st.editing == 0 {
                st.editing = 1;
                handle_nav(api, st, -1);
                st.editing = 0;
            } else {
                handle_nav(api, st, if is_adj { -5 } else { -1 });
            }
            return 1;
        }
        if k == key::KEY6 || k == key::SIDE2 {
            if st.view == VIEW_TXPA && st.editing == 0 {
                st.band_idx = if st.band_idx >= 6 { 0 } else { st.band_idx + 1 };
            } else if st.view == VIEW_AUTOSQL && st.editing == 0 {
                st.editing = 1;
                handle_nav(api, st, 1);
                st.editing = 0;
            } else {
                handle_nav(api, st, if is_adj { 5 } else { 1 });
            }
            return 1;
        }
        if is_repeat {
            return 0;
        }
        if k == key::STAR {
            on_star(api, st);
            return 1;
        }
        if k == key::MENU || k == key::KEY5 {
            on_confirm(api, st);
            return 1;
        }
    }
    0
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    if op == KRX_OP_START {
        let raw = unsafe {
            core::slice::from_raw_parts_mut(
                st as *mut CalibState as *mut u8,
                core::mem::size_of::<CalibState>(),
            )
        };
        fill_bytes(raw, 0);
        st.sql_lvl = 3;
        st.band_idx = 2; // VHF 137-174 default for TX PA
        let _ = call_page(api, PAGE_OPS, st, 0);
        sample_live(api, st);
        update_title(api, VIEW_HOME);
        return 1;
    }
    if op == KRX_OP_EVENT {
        return if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) };
    }
    if op == KRX_OP_RENDER {
        api.clear();
        let (pg, cmd) = if st.view == VIEW_HOME {
            (PAGE_HOME, 0)
        } else if st.view == VIEW_AUTOSQL {
            (PAGE_AUTOSQL, 0)
        } else if st.view == VIEW_XTAL {
            (PAGE_XTAL, 0)
        } else if st.view == VIEW_TXPA {
            (PAGE_TXPA, 0)
        } else if st.view == VIEW_AUDIO {
            (PAGE_AUDIO, 0)
        } else if st.view == VIEW_THERMAL {
            (PAGE_THERMAL, 0)
        } else if st.view == VIEW_BATTERY {
            (PAGE_BATTERY, 0)
        } else {
            (PAGE_AUDIT, 0)
        };
        let _ = call_page(api, pg, st, cmd);
        return 1;
    }
    if op == KRX_OP_EXIT {
        return 1;
    }
    0
}

krx_entry!(app_entry);
