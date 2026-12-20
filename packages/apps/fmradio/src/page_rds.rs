//! P1 v2 Block 8 (`PAGE_RDS`): 9,500 Hz (8x Oversampled) `PA4` PCM Audio Capture
//! (`Op::Aud::CAP_START/READ/STOP`) + Matched-Filter Manchester Correlator +
//! `g(x) = 0x5B9` RDS CRC-10 Decoder on BK4829 `±57 kHz` Sideband.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, sub};
use shared::*;

const REG_30: usize = 0x30; // System power / VCO calibration (0xBFF1 RX)
const REG_38: usize = 0x38; // Freq low 16 bits (10 Hz units)
const REG_39: usize = 0x39; // Freq high 16 bits
const REG_43: usize = 0x43; // RF/IF bandwidth filter (0x2058 = 6.25 kHz)
const REG_47: usize = 0x47; // AF output select (0x6140 = FM demod AF out)
const REG_65: usize = 0x65; // Ex-noise indicator

#[inline(never)]
fn rf_rd(api: &KrxApiTable, reg: usize) -> u16 {
    api.call_op(Op::IoBus, sub::io_bus::RF_RD as usize, reg, 0) as u16
}

#[inline(never)]
fn rf_wr(api: &KrxApiTable, reg: usize, val: u16) {
    let _ = api.call_op(Op::IoBus, sub::io_bus::RF_WR as usize, reg, val as usize);
}

#[inline(never)]
fn delay_us(api: &KrxApiTable, us: usize) {
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_US as usize, us, 0);
}

#[inline(never)]
fn tune_bk4829_10hz(api: &KrxApiTable, f_10hz: u32, recal: bool) {
    rf_wr(api, REG_38, (f_10hz & 0xFFFF) as u16);
    rf_wr(api, REG_39, (f_10hz >> 16) as u16);
    if recal {
        rf_wr(api, REG_30, 0x0000);
        rf_wr(api, REG_30, 0xBFF1);
    }
}

/// Compute 10-bit RDS CRC syndrome (`g(x) = x^10 + x^8 + x^7 + x^5 + x^4 + x^3 + 1 = 0x5B9`).
fn rds_syndrome(word26: u32) -> u16 {
    let mut reg = 0u16;
    let mut i = 26u8;
    while i > 0 {
        i -= 1;
        let bit = ((word26 >> i) & 1) as u16;
        let fb = ((reg >> 9) & 1) ^ bit;
        reg = (reg << 1) & 0x3FF;
        if fb != 0 {
            reg ^= 0x1B9;
        }
    }
    reg
}

fn feed_rds_bit(st: &mut FmState, shift: &mut u32, bit: u32) {
    *shift = ((*shift << 1) | (bit & 1)) & 0x03FF_FFFF;
    let syn = rds_syndrome(*shift);
    let data = ((*shift >> 10) & 0xFFFF) as u16;
    if syn == 0x0FC && data != 0 && data != 0xFFFF {
        st.rds_pi = data;
        st.rds_hits = st.rds_hits.saturating_add(1);
    } else if syn == 0x198 && (data >> 12) == 0 {
        st.rds_seg = (data & 3) as u8;
        st.rds_seg_age = 60;
        st.rds_hits = st.rds_hits.saturating_add(1);
    } else if syn == 0x1B4 && st.rds_seg_age > 0 {
        let c0 = (data >> 8) as u8;
        let c1 = (data & 0xFF) as u8;
        if c0 >= 0x20 && c0 <= 0x7E && c1 >= 0x20 && c1 <= 0x7E {
            let off = (st.rds_seg as usize & 3) * 2;
            st.rds_ps[off] = c0;
            st.rds_ps[off + 1] = c1;
            st.rds_hits = st.rds_hits.saturating_add(1);
        }
        st.rds_seg_age = 0;
    }
    if st.rds_seg_age > 0 { st.rds_seg_age -= 1; }
}

fn toggle_rds(api: &KrxApiTable, st: &mut FmState, force_off: bool) {
    if st.rds_on != 0 || force_off {
        if st.rds_on != 0 {
            let _ = api.call_op(Op::Aud, sub::aud::CAP_STOP as usize, 0, 0);
            rf_wr(api, REG_47, 0x0000);
            rf_wr(api, REG_43, st.rds_saved_r43);
            rf_wr(api, REG_38, st.rds_saved_r38);
            rf_wr(api, REG_39, st.rds_saved_r39);
            rf_wr(api, REG_30, 0x0000);
            rf_wr(api, REG_30, st.rds_saved_r30);
        }
        st.rds_on = 0;
        return;
    }
    st.rds_saved_r38 = rf_rd(api, REG_38);
    st.rds_saved_r39 = rf_rd(api, REG_39);
    st.rds_saved_r43 = rf_rd(api, REG_43);
    st.rds_saved_r30 = rf_rd(api, REG_30);
    st.rds_pi = 0;
    st.rds_shift = 0;
    st.rds_seg_age = 0;
    st.rds_syms = 0;
    st.rds_hits = 0;
    st.rds_last_v = 0;
    st.rds_prev_s = 0;
    let mut i = 0usize;
    while i < 8 { st.rds_ps[i] = 0; i += 1; }

    // 6.25 kHz narrowband IF filter + unmute BK4829 discriminator AF onto shared PA4 audio bus
    rf_wr(api, REG_43, 0x2058);
    rf_wr(api, REG_47, 0x6140);
    let fc_10hz = (st.freq_10khz as u32) * 1000;

    tune_bk4829_10hz(api, fc_10hz + 5700, true);
    delay_us(api, 3000);
    let n_hi = (rf_rd(api, REG_65) & 0x007F) as u8;
    st.rds_noise_hi = n_hi;

    tune_bk4829_10hz(api, fc_10hz.saturating_sub(5700), false);
    delay_us(api, 2000);
    let n_lo = (rf_rd(api, REG_65) & 0x007F) as u8;
    st.rds_noise_lo = n_lo;

    if n_hi <= n_lo {
        tune_bk4829_10hz(api, fc_10hz + 5700, false);
        delay_us(api, 1500);
        st.rds_on = 1;
    } else {
        st.rds_on = 2;
    }

    // Start 9,500 Hz (8x 1187.5 bps) hardware ADC1 CH4 (PA4) baseband PCM capture!
    let _ = api.call_op(Op::Aud, sub::aud::CAP_START as usize, 9500, 0);
}

/// Capture 64 signed 12-bit PCM samples @ 9,500 Hz (6.7 ms = 8 RDS symbols),
/// run matched-filter Manchester (+1,+1,+1,+1, -1,-1,-1,-1) correlation, and decode CRC-10.
fn poll_pcm_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }

    let mut pcm = [0i16; 64];
    let n = api.call_op(Op::Aud, sub::aud::CAP_READ as usize, pcm.as_mut_ptr() as usize, 64);
    if n < 64 { return; }

    // Measure live peak-to-peak PCM amplitude on PA4 for real-time Signal Lab diagnostics
    let mut mn = pcm[0];
    let mut mx = pcm[0];
    let mut i = 1usize;
    while i < 64 {
        if pcm[i] < mn { mn = pcm[i]; }
        if pcm[i] > mx { mx = pcm[i]; }
        i += 1;
    }
    let p2p = (mx as i32 - mn as i32) >> 7;
    st.rds_last_v = p2p.clamp(0, 255) as u8;

    // Gate out loud main-carrier sweeps
    let dev = st.st.dev_raw & 0x0FFF;
    let dev_abs = if (dev & 0x800) != 0 { 4096 - dev } else { dev };
    if dev_abs > 220 { return; }

    // Matched-filter Manchester symbol correlator (8 samples/symbol = 4 + 4 half-symbols)
    let mut shift = st.rds_shift;
    let mut prev_pol = (st.rds_prev_s & 1) as u32;
    let mut s = 0usize;
    while s < 8 {
        let base = s * 8;
        let h0 = (pcm[base] as i32) + (pcm[base + 1] as i32)
            + (pcm[base + 2] as i32) + (pcm[base + 3] as i32);
        let h1 = (pcm[base + 4] as i32) + (pcm[base + 5] as i32)
            + (pcm[base + 6] as i32) + (pcm[base + 7] as i32);
        let pol = u32::from(h0 >= h1);
        let bit = pol ^ prev_pol;
        prev_pol = pol;
        st.rds_syms = st.rds_syms.wrapping_add(1);
        feed_rds_bit(st, &mut shift, bit);
        s += 1;
    }
    st.rds_shift = shift;
    st.rds_prev_s = prev_pol as u16;
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => toggle_rds(api, st, false),
        2 => poll_pcm_rds(api, st),
        _ => toggle_rds(api, st, true),
    }
    1
}

krx_entry!(entry);
