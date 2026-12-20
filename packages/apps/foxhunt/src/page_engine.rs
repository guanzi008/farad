//! P1 v2 Block 5 (`page_engine`): RF RSSI Sampling, Multipath Smoothing, Peak/Null & Geiger Audio.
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

fn read_rf(api: &KrxApiTable, st: &mut State) {
    let f = api.prop_get32(prop::RF_FREQ);
    if f > 0 {
        st.freq_hz = f;
    }
    let raw = (api.prop_get32(prop::RF_RSSI) as i32).clamp(-150, 0) as i16;
    st.raw_dbm = raw;
    st.snr = (api.prop_get32(prop::RF_SNR) & 0xFF) as u8;
    st.noise = (api.prop_get32(prop::RF_NOISE) & 0xFF) as u8;
    st.carrier = u8::from(api.prop_get32(prop::RF_CARRIER) == 1);

    // 3-sample median pre-filter kills multipath spike glitches
    let idx = if st.med_idx < 3 { st.med_idx as usize } else { 0 };
    unsafe { *st.med_buf.get_unchecked_mut(idx) = raw };
    st.med_idx = if idx >= 2 { 0 } else { (idx + 1) as u8 };
    let med = if st.med_fill < 3 {
        st.med_fill += 1;
        raw
    } else {
        median3(st.med_buf[0], st.med_buf[1], st.med_buf[2])
    };

    // Selectable EMA multipath damping: Fast (>>1), Balanced (>>2), Heavy (>>3)
    let shift = (st.cfg.smooth_mode.min(2) as i32) + 1;
    let target = (med as i32) << 4;
    if st.ema_x16 == 0 {
        st.ema_x16 = target;
    } else {
        st.ema_x16 += (target - st.ema_x16) >> shift;
    }
    st.cur_dbm = ((st.ema_x16 + 8) >> 4) as i16;
}

#[inline(never)]
fn apply_rf_mode(api: &KrxApiTable, st: &State) {
    // AGC off gives monotonic RSSI scaling when approaching a strong fox
    let _ = api.prop_set(prop::RF_AGC, if st.cfg.agc_lock != 0 { 0 } else { 1 });
    // Monitor on only in Station audio mode
    let _ = api.prop_set(prop::RF_MONITOR, u8::from(st.cfg.audio_mode == 1));
}

#[inline(never)]
fn reset_hunt(api: &KrxApiTable, st: &mut State) {
    read_rf(api, st);
    st.peak_dbm = st.cur_dbm;
    st.min_dbm = st.cur_dbm;
    st.trend_ref = st.cur_dbm;
    st.trend_delta = 0;
    st.trend_tick = 0;
    st.bar_tgt = dbm_to_permille(api, st.cur_dbm as i32);
    st.bar_cur = st.bar_tgt;
    st.hist_n = 0;
    st.hist_tick = 0;
    st.polar_has_data = 0;
    st.polar_peak_sec = 0;
    st.polar_null_sec = 6;
    let mut i = 0usize;
    while i < POLAR_SECTORS {
        unsafe { *st.polar.get_unchecked_mut(i) = DBM_FLOOR as i16 };
        i += 1;
    }
}

#[inline(never)]
fn update_polar(st: &mut State) {
    let sec = udiv32_local(st.heading_deg as u32, 30) as usize % POLAR_SECTORS;
    let cur = st.cur_dbm;
    if unsafe { *st.polar.get_unchecked(sec) } < cur {
        unsafe { *st.polar.get_unchecked_mut(sec) = cur };
    }
    st.polar_has_data = 1;
    let mut p_sec = 0usize;
    let mut n_sec = 0usize;
    let mut p_val = -200i16;
    let mut n_val = 0i16;
    let mut i = 0usize;
    while i < POLAR_SECTORS {
        let v = unsafe { *st.polar.get_unchecked(i) };
        if v > DBM_FLOOR as i16 {
            if v > p_val {
                p_val = v;
                p_sec = i;
            }
            if v < n_val {
                n_val = v;
                n_sec = i;
            }
        }
        i += 1;
    }
    st.polar_peak_sec = p_sec as u8;
    st.polar_null_sec = n_sec as u8;
}

fn udiv32_local(mut n: u32, d: u32) -> u32 {
    let mut q = 0u32;
    while n >= d {
        n -= d;
        q += 1;
    }
    q
}

fn tick_geiger(api: &KrxApiTable, st: &mut State) {
    if st.cfg.audio_mode != 0 {
        st.audio_tick = 0;
        return;
    }
    if (st.cur_dbm as i32) < (st.cfg.gate_dbm as i32) {
        st.audio_tick = 0;
        return;
    }
    // Map [gate_dbm .. DBM_CEIL] to period [18 .. 2] ticks and pitch [450 .. 2200 Hz]
    let span = (DBM_CEIL - st.cfg.gate_dbm as i32).max(1);
    let rel = (st.cur_dbm as i32 - st.cfg.gate_dbm as i32).clamp(0, span);
    let frac_permille = udiv32(api, (rel as u32) * 1000, span as u32) as i32;

    let period = if st.cfg.tone_mode == 2 {
        8u8 // Pitch-only: steady cadence
    } else {
        (18 - ((frac_permille * 16) >> 10)).clamp(2, 18) as u8
    };
    st.audio_period = period;
    st.audio_tick = st.audio_tick.saturating_add(1);
    if st.audio_tick >= period {
        st.audio_tick = 0;
        let freq = if st.cfg.tone_mode == 1 {
            1000u32 // Rate-only: constant pitch
        } else {
            (450 + ((frac_permille * 1750) >> 10)).clamp(450, 2200) as u32
        };
        let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, freq as usize, 32);
    }
}

fn tick_50ms(api: &KrxApiTable, st: &mut State) {
    read_rf(api, st);
    if st.cur_dbm > st.peak_dbm {
        st.peak_dbm = st.cur_dbm;
    }
    if st.cur_dbm < st.min_dbm {
        st.min_dbm = st.cur_dbm;
    }
    st.bar_tgt = dbm_to_permille(api, st.cur_dbm as i32);

    // 1-second trend delta (20 * 50ms)
    st.trend_tick = st.trend_tick.saturating_add(1);
    if st.trend_tick >= 20 {
        st.trend_tick = 0;
        st.trend_delta = st.cur_dbm - st.trend_ref;
        st.trend_ref = st.cur_dbm;
    }

    // Update polar radar sector automatically when on Radar page
    if st.view == VIEW_RADAR {
        update_polar(st);
    }

    // Push sample into Sweep history ring
    let decim = unsafe { *SPAN_TICKS.get_unchecked((st.cfg.span_idx & 3) as usize) };
    st.hist_tick = st.hist_tick.saturating_add(1);
    if st.hist_tick >= decim {
        st.hist_tick = 0;
        if (st.hist_n as usize) >= HIST_MAX {
            let mut i = 1usize;
            while i < HIST_MAX {
                unsafe {
                    *st.hist_dbm.get_unchecked_mut(i - 1) = *st.hist_dbm.get_unchecked(i);
                    *st.hist_snr.get_unchecked_mut(i - 1) = *st.hist_snr.get_unchecked(i);
                    *st.hist_noise.get_unchecked_mut(i - 1) = *st.hist_noise.get_unchecked(i);
                }
                i += 1;
            }
            st.hist_n = (HIST_MAX - 1) as u8;
        }
        let n = st.hist_n as usize;
        if n < HIST_MAX {
            unsafe {
                *st.hist_dbm.get_unchecked_mut(n) = st.cur_dbm.clamp(-127, 0) as i8;
                *st.hist_snr.get_unchecked_mut(n) = st.snr;
                *st.hist_noise.get_unchecked_mut(n) = st.noise;
            }
            st.hist_n += 1;
        }
    }

    tick_geiger(api, st);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    match cmd {
        ENG_INIT => {
            apply_rf_mode(api, st);
            reset_hunt(api, st);
            1
        }
        ENG_TICK_50MS => {
            tick_50ms(api, st);
            1
        }
        ENG_RESET_HUNT => {
            reset_hunt(api, st);
            1
        }
        ENG_SWEEP_RESET => {
            st.hist_n = 0;
            st.hist_tick = 0;
            st.scrub_on = 0;
            st.scrub_idx = 0;
            1
        }
        4 => {
            apply_rf_mode(api, st);
            1
        }
        5 => {
            update_polar(st);
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
