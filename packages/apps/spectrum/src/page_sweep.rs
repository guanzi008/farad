//! Block 0: High-Speed Chunked RF Sweep Engine, Configurable STN Ghosting Physics & Monitor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxSweepReq, Op, krx_entry, prop, sub};
use shared::*;

const SLICE_BINS: usize = 16;

fn update_monitor(api: &KrxApiTable, st: &mut State, enable: bool) {
    if enable {
        let freq = bin_freq_hz(st, st.cur_bin);
        let _ = api.prop_set(prop::RF_MODULATION, st.cfg.mod_mode);
        let _ = api.call_op(Op::RfTune, freq as usize, 1, 12_500);
        let _ = api.prop_set(prop::RF_MONITOR, 1);
        st.monitoring = 1;
    } else {
        let _ = api.prop_set(prop::RF_MONITOR, 0);
        st.monitoring = 0;
    }
}

fn tick_monitor(api: &KrxApiTable, st: &mut State) {
    let rssi = api.prop_get32(prop::RF_RSSI) as i32 as i16;
    st.mon_rssi = rssi;
    st.mon_noise = api.prop_get(prop::RF_NOISE);
    st.mon_glitch = api.prop_get(prop::RF_GLITCH);

    let v = dbm_to_val(rssi);
    let idx = st.cur_bin as usize;
    st.raw[idx] = v;
    st.smooth_q4[idx] = (v as u16) << 4;
    if v > st.peak[idx] {
        st.peak[idx] = v;
    }

    if st.cfg.auto_listen != 0 && st.cfg.sql_dbm > -128 && rssi < (st.cfg.sql_dbm as i16) - 3 {
        update_monitor(api, st, false);
    }
}

fn push_waterfall_row(api: &KrxApiTable, st: &mut State) {
    let mask = (1u8 << st.cfg.wf_div.min(3)) - 1;
    st.sweep_cnt = st.sweep_cnt.wrapping_add(1);
    if (st.sweep_cnt & mask) != 0 {
        return;
    }
    let head = if st.wf_head == 0 {
        (WF_ROWS - 1) as u8
    } else {
        st.wf_head - 1
    };
    st.wf_head = head;
    let nf = st.nf_val as i16;
    let rng = (st.dyn_rng as i16).max(24) as u32;
    let mut b = 0usize;
    while b < NUM_BINS {
        let v = (st.smooth_q4[b] >> 4) as i16;
        let rel = (v - nf).clamp(0, rng as i16) as u32;
        let lvl = api.udivmod(rel * 15, rng) as u8;
        wf_set_nibble(st, head as usize, b, lvl);
        b += 1;
    }
}

fn sweep_slice(api: &KrxApiTable, st: &mut State) {
    let pos = (st.sweep_pos as usize).min(NUM_BINS - SLICE_BINS);
    let mut rssi_buf = [-130i16; SLICE_BINS];
    let step = bin_step_hz(st);
    let req = KrxSweepReq {
        start_hz: start_hz(st).saturating_add((pos as u32) * step),
        step_hz: step,
        count: SLICE_BINS as u16,
        _pad: 0,
        out_rssi: rssi_buf.as_mut_ptr(),
    };
    let got = api.call_op(
        Op::RfBulk,
        sub::rf_bulk::SWEEP as usize,
        &req as *const KrxSweepReq as usize,
        0,
    );

    let sm = st.cfg.smooth_lvl.min(4);
    let mut i = 0usize;
    while i < SLICE_BINS {
        let bin = pos + i;
        let dbm = if i < got { rssi_buf[i] } else { -135 };
        let v = dbm_to_val(dbm);
        st.raw[bin] = v;

        let tgt = (v as u16) << 4;
        let cur = st.smooth_q4[bin];
        st.smooth_q4[bin] = if cur == 0 || sm == 0 {
            tgt
        } else if tgt >= cur {
            let atk = if sm >= 4 { 2 } else { 1 };
            cur + ((tgt - cur + ((1 << atk) - 1)) >> atk)
        } else {
            let rel = match sm {
                1 => 1,
                2 => 2,
                3 => 3,
                _ => 4,
            };
            cur - ((cur - tgt + ((1 << rel) - 1)) >> rel)
        };

        match st.cfg.peak_mode {
            PEAK_MAX => {
                if v > st.peak[bin] { st.peak[bin] = v; }
            }
            PEAK_FAST => {
                if v >= st.peak[bin] {
                    st.peak[bin] = v;
                } else if (st.frame & 1) == 0 && st.peak[bin] > 0 {
                    st.peak[bin] -= 1;
                }
            }
            PEAK_SLOW => {
                if v >= st.peak[bin] {
                    st.peak[bin] = v;
                } else if (st.frame & 7) == 0 && st.peak[bin] > 0 {
                    st.peak[bin] -= 1;
                }
            }
            _ => st.peak[bin] = v,
        }
        i += 1;
    }

    let next_pos = pos + SLICE_BINS;
    if next_pos < NUM_BINS {
        st.sweep_pos = next_pos as u8;
        return;
    }
    st.sweep_pos = 0;

    let mut sum = 0u32;
    let mut min_v = 255u8;
    let mut pk_v = 0u8;
    let mut pk_b = 0u8;
    let mut b = 0usize;
    while b < NUM_BINS {
        let v = st.raw[b];
        sum += v as u32;
        if v < min_v { min_v = v; }
        let masked = ((st.spur_mask >> b) & 1) != 0;
        if !masked && v > pk_v { pk_v = v; pk_b = b as u8; }
        b += 1;
    }
    st.peak_bin = pk_b;
    st.peak_val = pk_v;

    let fm = (st.cfg.floor_mode as usize).min(FLOOR_VALS.len() - 1);
    if fm == 0 {
        let avg = (sum >> 6) as u8;
        let target_nf = ((min_v as u16 * 3 + avg as u16) >> 2) as u8;
        if target_nf > st.nf_val {
            st.nf_val = st.nf_val.saturating_add(1);
        } else if target_nf < st.nf_val {
            st.nf_val = st.nf_val.saturating_sub(1);
        }
    } else {
        st.nf_val = FLOOR_VALS[fm];
    }
    st.dyn_rng = RANGE_TABLE[(st.cfg.range_idx as usize).min(RANGE_TABLE.len() - 1)];

    push_waterfall_row(api, st);

    if st.cfg.auto_listen != 0 && st.cfg.sql_dbm > -128 {
        let chk_bin = if st.cfg.auto_listen == 1 { st.peak_bin } else { st.cur_bin };
        if val_to_dbm(st.raw[chk_bin as usize]) >= st.cfg.sql_dbm as i16 {
            st.cur_bin = chk_bin;
            update_monitor(api, st, true);
        }
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SWEEP_SLICE => sweep_slice(api, st),
        CMD_MONITOR_TICK => tick_monitor(api, st),
        CMD_SET_MONITOR => {
            let toggle = (cmd >> 8) != 0;
            update_monitor(api, st, if toggle { st.monitoring == 0 } else { false });
        }
        _ => {}
    }
    0
}

krx_entry!(block_entry);
