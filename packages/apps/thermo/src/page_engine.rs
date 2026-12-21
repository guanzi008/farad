//! P1 v2 Block 5 (`page_engine`): Thermal Physics, Median-3 Filter, Warm-Start Fit & Multi-Metric Graph Engine.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, prop, sub};
use shared::*;

fn median3(a: i16, b: i16, c: i16) -> i16 {
    if a <= b {
        if b <= c { b } else if a <= c { c } else { a }
    } else if a <= c {
        a
    } else if b <= c {
        c
    } else {
        b
    }
}

fn sample_sensor(api: &KrxApiTable, st: &mut State) {
    let raw = api.mcu_temp_deci_c().clamp(-400, 1250);
    st.is_charging = u8::from(api.is_charging());
    st.is_usb = u8::from(api.prop_get32(prop::USB_CONNECTED) == 1);
    st.is_tx = u8::from(api.prop_get32(prop::RF_TX) == 1);
    if st.is_charging != 0 || st.is_tx != 0 {
        st.quiet_s = 0;
    }

    let idx = if st.med_idx < 3 { st.med_idx as usize } else { 0 };
    unsafe { *st.med_buf.get_unchecked_mut(idx) = raw };
    st.med_idx = if idx >= 2 { 0 } else { (idx + 1) as u8 };
    if st.med_fill < 3 {
        st.med_fill += 1;
        st.chip_x10 = raw as i32;
    } else {
        st.chip_x10 = median3(st.med_buf[0], st.med_buf[1], st.med_buf[2]) as i32;
    }
}

#[inline(never)]
fn heat_step(st: &mut State) {
    let (a1, a2, k1) = model_params(active_model(st));
    st.h1 += ((a1 - st.h1) * k1) >> 12;
    st.h2 += (((a2 - st.h2) >> 2) * K2_Q18) >> 16;
    st.ex -= (st.ex * K2_Q18) >> 18;
}

#[inline(never)]
fn update_ambient(api: &KrxApiTable, st: &mut State) {
    st.heat_x10 = sdiv_round(api, st.h1 + st.h2, 100_000);
    st.amb_x10 = st.chip_x10 - st.heat_x10;
}

#[inline(never)]
fn apply_resid(api: &KrxApiTable, st: &mut State, resid: i32) {
    let a2 = model_a2_x10(active_model(st));
    st.resid_x10 = resid as i16;
    st.h2 = a2 * 100_000 + (((resid - a2) * (st.ex >> 6) * 3125) >> 5);
    update_ambient(api, st);
}

fn ema_sync(st: &mut State) {
    st.ema = st.amb_x10 * 256;
    st.sm_x10 = st.amb_x10;
    st.disp_x16 = st.amb_x10 << 4;
    st.ta = st.amb_x10 * 4096;
    st.tb = st.amb_x10 * 4096;
}

#[inline(never)]
fn reset_stats(st: &mut State) {
    st.min_x10 = st.sm_x10;
    st.max_x10 = st.sm_x10;
    st.avg_sum = st.sm_x10;
    st.avg_cnt = 1;
}

#[inline(never)]
fn graph_reset(st: &mut State) {
    st.graph_n = 1;
    st.graph_sec = 0;
    st.acc = 0;
    st.die_acc = 0;
    st.acc_n = 0;
    st.graph_k = 0;
    st.graph_base = (st.amb_x10 * 2) as i16;
    st.graph[0] = 0;
    let die_rel = ((st.chip_x10 - st.amb_x10 - 80) >> 1).clamp(-127, 127) as i8;
    st.die_graph[0] = die_rel;
    st.scrub_on = 0;
    st.scrub_idx = 0;
}

fn model_init(api: &KrxApiTable, st: &mut State) {
    sample_sensor(api, st);
    let mut s = udiv32(api, api.ticks_ms(), 1000);
    st.uptime_s = s;
    if s > HEAT_MAX_S {
        s = HEAT_MAX_S;
    }
    st.h1 = 0;
    st.h2 = 0;
    st.ex = 65_536;
    while s > 0 {
        heat_step(st);
        s -= 1;
    }
    st.fs = [[0; 3]; 2];
    st.fit_done = 0;
    st.fit_status = 0;
    st.resid_x10 = 0;
    update_ambient(api, st);

    if st.cfg.rflag == RFLAG_VALID && st.uptime_s >= 600 {
        let h2_saved = st.h2;
        apply_resid(api, st, st.cfg.resid_x10 as i32);
        let corr = st.amb_x10 - st.cfg.ramb_x10 as i32;
        if (-15..=15).contains(&corr) {
            st.fit_done = 1;
            st.fit_status = 2; // reused
        } else {
            st.h2 = h2_saved;
            st.resid_x10 = 0;
            update_ambient(api, st);
        }
    }
    ema_sync(st);
    reset_stats(st);
    graph_reset(st);
}

fn second_tick(api: &KrxApiTable, st: &mut State) -> u32 {
    let mut flags = 0u32;
    st.uptime_s = udiv32(api, api.ticks_ms(), 1000);
    if st.quiet_s < 255 {
        st.quiet_s += 1;
    }
    sample_sensor(api, st);
    heat_step(st);
    update_ambient(api, st);

    // Warm/cold-start two-half exponential fit (3..10 min uptime)
    let up = st.uptime_s;
    if st.fit_done == 0 && up >= 180 {
        if up < 600 {
            if st.quiet_s >= 60 && st.is_charging == 0 && st.is_usb == 0 && st.is_tx == 0 {
                let half = usize::from(up >= 390);
                st.fs[half][0] += st.chip_x10 - sdiv_round(api, st.h1, 100_000);
                st.fs[half][1] += st.ex >> 6;
                st.fs[half][2] += 1;
            }
        } else {
            st.fit_done = 1;
            if st.fs[0][2] >= 60 && st.fs[1][2] >= 60 {
                let y1 = sdiv_trunc(api, st.fs[0][0] * 16, st.fs[0][2]);
                let y2 = sdiv_trunc(api, st.fs[1][0] * 16, st.fs[1][2]);
                let x1 = sdiv_trunc(api, st.fs[0][1], st.fs[0][2]);
                let x2 = sdiv_trunc(api, st.fs[1][1], st.fs[1][2]);
                if x1 - x2 >= 20 {
                    let resid = (model_a2_x10(active_model(st))
                        + sdiv_round(api, (y2 - y1) * 64, x2 - x1))
                    .clamp(-150, 150);
                    apply_resid(api, st, resid);
                    ema_sync(st);
                    if resid >= 10 || resid <= -10 {
                        reset_stats(st);
                        graph_reset(st);
                    }
                    st.cfg.rflag = RFLAG_VALID;
                    st.cfg.resid_x10 = resid as i16;
                    st.cfg.ramb_x10 = st.amb_x10 as i16;
                    st.fit_status = 1; // fitted
                    flags |= 1;
                } else {
                    st.fit_status = 3; // skipped
                }
            } else {
                st.fit_status = 3;
            }
        }
    }

    // ~8 s smoothing EMA + session stats + 128s/512s trend EMAs
    st.ema += (st.amb_x10 * 256 - st.ema) >> 3;
    st.sm_x10 = (st.ema + 128) >> 8;
    if st.sm_x10 < st.min_x10 { st.min_x10 = st.sm_x10; }
    if st.sm_x10 > st.max_x10 { st.max_x10 = st.sm_x10; }
    st.avg_sum += st.sm_x10;
    st.avg_cnt = st.avg_cnt.saturating_add(1);
    st.ta += (st.amb_x10 * 4096 - st.ta) >> 7;
    st.tb += (st.amb_x10 * 4096 - st.tb) >> 9;

    // Graph bucket accumulation (ambient + die)
    st.acc += st.amb_x10;
    st.die_acc += st.chip_x10;
    st.acc_n += 1;
    st.graph_sec += 1;
    let iv = unsafe { *IV_SECS.get_unchecked((st.cfg.iv_idx & 3) as usize) };
    if st.graph_sec >= iv {
        if (st.graph_n as usize) >= GRAPH_MAX {
            let mut i = 1usize;
            while i < GRAPH_MAX {
                unsafe {
                    *st.graph.get_unchecked_mut(i - 1) = *st.graph.get_unchecked(i);
                    *st.die_graph.get_unchecked_mut(i - 1) = *st.die_graph.get_unchecked(i);
                }
                i += 1;
            }
            st.graph_n = (GRAPH_MAX - 1) as u8;
        }
        let d = sdiv_round(api, st.acc * 2, st.acc_n as i32) - st.graph_base as i32;
        while (((d >> st.graph_k) + 127) as u32) > 254 && st.graph_k < 3 {
            st.graph_k += 1;
            let mut i = 0usize;
            while i < st.graph_n as usize {
                unsafe {
                    let v = *st.graph.get_unchecked(i);
                    *st.graph.get_unchecked_mut(i) = v >> 1;
                }
                i += 1;
            }
        }
        let die_avg = sdiv_round(api, st.die_acc, st.acc_n as i32);
        let die_rel = ((die_avg - ((st.graph_base as i32 + 1) >> 1) - 80) >> 1).clamp(-127, 127) as i8;
        let idx = st.graph_n as usize;
        if idx < GRAPH_MAX {
            unsafe {
                *st.graph.get_unchecked_mut(idx) = (d >> st.graph_k).clamp(-127, 127) as i8;
                *st.die_graph.get_unchecked_mut(idx) = die_rel;
            }
            st.graph_n += 1;
        }
        st.acc = 0;
        st.die_acc = 0;
        st.acc_n = 0;
        st.graph_sec = 0;
    }

    // Auto-log timer
    let auto_s = unsafe { *AUTOLOG_SECS.get_unchecked((st.cfg.autolog_idx & 3) as usize) };
    if auto_s > 0 {
        st.autolog_sec += 1;
        if st.autolog_sec >= auto_s {
            st.autolog_sec = 0;
            flags |= 2;
        }
    } else {
        st.autolog_sec = 0;
    }

    // Threshold alarms with 0.5 C hysteresis
    let cur_x10 = st.sm_x10 + st.cfg.ofs_x10 as i32;
    let prev = st.alarm_state;
    let hi_on = st.cfg.hi_alarm_c > 0 && cur_x10 >= (st.cfg.hi_alarm_c as i32) * 10;
    let hi_keep =
        prev == 1 && st.cfg.hi_alarm_c > 0 && cur_x10 >= (st.cfg.hi_alarm_c as i32) * 10 - 5;
    let lo_on = st.cfg.lo_alarm_c != -128 && cur_x10 <= (st.cfg.lo_alarm_c as i32) * 10;
    let lo_keep =
        prev == 2 && st.cfg.lo_alarm_c != -128 && cur_x10 <= (st.cfg.lo_alarm_c as i32) * 10 + 5;

    let next = if hi_on || hi_keep { 1 } else if lo_on || lo_keep { 2 } else { 0 };
    st.alarm_state = next;
    if next != 0 && next != prev {
        flags |= if next == 1 { 4 } else { 8 };
        if st.cfg.alarm_sound != 0 {
            let freq = if next == 1 { 1600usize } else { 880usize };
            let a0 = (sub::aud::TONE as usize) | (freq << 8);
            let _ = api.call_op(Op::Aud, a0, 140, 0);
        }
    }
    flags
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd {
        ENG_MODEL_INIT => { model_init(api, st); 1 }
        ENG_TICK_1S => second_tick(api, st),
        ENG_RESET_STATS => { reset_stats(st); graph_reset(st); 1 }
        ENG_GRAPH_RESET => { graph_reset(st); 1 }
        _ => 0,
    }
}

krx_entry!(page_entry);
