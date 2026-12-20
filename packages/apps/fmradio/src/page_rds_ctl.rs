//! P1 v2 Block 9 (`PAGE_RDS_CTL`): RDS Sideband Control & Lifecycle Manager.
//!
//! Uses only canonical Farad microkernel services (`Op::RfTune`, `prop::RF_MONITOR`,
//! `prop::RF_AF_MODE`, `prop::RF_NOISE`, `prop::AUD_PATH`, `Op::Aud::CAP_*`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxRfProfile, Op, TUNER_OP_SET_CFG, TUNER_OP_TUNE, krx_entry, prop, sub};
use shared::*;

const BW_NARROW_12K5: usize = 0; // Bandwidth::Narrow12k5 (±5.5 kHz passband fits ±2.4 kHz RDS)

fn delay_us(api: &KrxApiTable, us: usize) {
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_US as usize, us, 0);
}

#[inline(never)]
fn rf_tune_hz(api: &KrxApiTable, freq_hz: u32, bw_idx: usize) {
    let _ = api.call_op(Op::RfTune, freq_hz as usize, bw_idx, 1000);
}

#[inline(never)]
fn set_audio_iso(api: &KrxApiTable, st: &mut FmState, iso: bool) {
    st.cfg.mute = u8::from(iso);
    let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
    let _ = api.prop_set(prop::AUD_PATH, u8::from(!iso));
}

fn toggle_rds(api: &KrxApiTable, st: &mut FmState, mode: u8) {
    if st.rds_on != 0 || mode >= 3 {
        if st.rds_on != 0 {
            let _ = api.call_op(Op::Aud, sub::aud::CAP_STOP as usize, 0, 0);
            let _ = api.call_op(Op::RfTune, sub::rf_tune::PROFILE as usize, 0, 0);
            let _ = api.prop_set(prop::RF_MONITOR, 0);
            let _ = api.prop_set(prop::RF_AF_MODE, 0);
            if mode != 4 {
                set_audio_iso(api, st, false);
                let _ = TUNER.call(api, TUNER_OP_TUNE, st.freq_10khz as usize as *const ());
                let _ = api.prop_set(prop::AUD_PATH, 1);
            }
        }
        if mode == 4 {
            let saved_hz = (st.rds_saved_r38 as u32) | ((st.rds_saved_r39 as u32) << 16);
            if saved_hz != 0 {
                rf_tune_hz(api, saved_hz, st.rds_saved_r43 as usize);
                st.rds_saved_r38 = 0;
                st.rds_saved_r39 = 0;
            }
        }
        st.rds_on = 0;
        return;
    }

    let saved_hz = api.call_op(Op::SysProp, prop::RF_FREQ as usize, 0, 0) as u32;
    let saved_bw_hz = api.call_op(Op::SysProp, prop::RF_BANDWIDTH as usize, 0, 0);
    st.rds_saved_r38 = (saved_hz & 0xFFFF) as u16;
    st.rds_saved_r39 = (saved_hz >> 16) as u16;
    st.rds_saved_r43 = u16::from(saved_bw_hz >= 25_000);

    st.rds_pi = 0;
    st.rds_cand_pi = 0;
    st.rds_seg_age = 0;
    st.rds_syms = 0;
    st.rds_hits = 0;
    st.rds_last_v = 0;
    st.rds_prev_s = 128; // Initial symbol period Q4 = 8.0 samples/symbol
    let mut i = 0usize;
    while i < 8 {
        st.rds_ps[i] = 0;
        i += 1;
    }
    let mut k = 0usize;
    while k < 52 {
        st.spec[k] = 0x88; // 4-bit biased neutral (8 = 0)
        k += 1;
    }
    st.spec[52] = 0;

    set_audio_iso(api, st, true);

    let fc_hz = (st.freq_10khz as u32) * 10_000;
    rf_tune_hz(api, fc_hz + 57_000, BW_NARROW_12K5);
    delay_us(api, 3000);
    let n_hi = api.prop_get(prop::RF_NOISE) as u16;

    rf_tune_hz(api, fc_hz.saturating_sub(57_000), BW_NARROW_12K5);
    delay_us(api, 2000);
    let n_lo = api.prop_get(prop::RF_NOISE) as u16;

    if n_hi <= n_lo {
        rf_tune_hz(api, fc_hz + 57_000, BW_NARROW_12K5);
        delay_us(api, 1500);
        st.rds_on = 1;
    } else {
        st.rds_on = 2;
    }

    // Apply orthogonal declarative RF profile: 12.5 kHz flat raw discriminator, AFC off,
    // squelch forced open, and speaker PA kept silent for clean PA4 ADC capture.
    let prof = KrxRfProfile::SILENT_CAPTURE;
    let _ = api.call_op(
        Op::RfTune,
        sub::rf_tune::PROFILE as usize,
        (&prof as *const KrxRfProfile) as usize,
        0,
    );
    let _ = api.call_op(Op::Aud, sub::aud::CAP_START as usize, 10500, 0);
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    toggle_rds(api, st, op as u8);
    1
}

krx_entry!(entry);
