//! P1 v2 Block 8 (`PAGE_RDS`): Zero-Stack-Overflow BK4829 ±57 kHz Sideband RDS Sniffer.
//!
//! Uses direct low-stack `Op::IoBus::RF_RD`/`RF_WR` SPI register access (never calls heavy
//! `hw.radio.set_frequency()` on the MSP stack!) and exact `421 us` half-symbol timing
//! (`2 x 1187.5 bps`, `Op::SysCtl::DELAY_US`) to harvest RDS Block A (PI), Block B (Group 0A/0B
//! segment), and Block D (8-char PS station name) via 26-bit CRC-10 syndrome `g(x) = 0x5B9`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, sub};
use shared::*;

const REG_30: usize = 0x30; // System power / VCO calibration (0xBFF1 RX)
const REG_38: usize = 0x38; // Freq low 16 bits (10 Hz units)
const REG_39: usize = 0x39; // Freq high 16 bits
const REG_43: usize = 0x43; // RF/IF bandwidth filter (0x2058 = 6.25 kHz)
const REG_63: usize = 0x63; // Glitch indicator
const REG_64: usize = 0x64; // Voice amplitude out (post-demod baseband)
const REG_65: usize = 0x65; // Ex-noise indicator
const REG_67: usize = 0x67; // Calibrated RSSI (0.5 dB/step)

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
        // Full VCO tank re-calibration required when jumping from VHF/UHF down to 88-108 MHz
        rf_wr(api, REG_30, 0x0000);
    }
    rf_wr(api, REG_30, 0xBFF1);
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

fn toggle_rds(api: &KrxApiTable, st: &mut FmState, force_off: bool) {
    if st.rds_on != 0 || force_off {
        if st.rds_on != 0 {
            rf_wr(api, REG_43, st.rds_saved_r43);
            rf_wr(api, REG_38, st.rds_saved_r38);
            rf_wr(api, REG_39, st.rds_saved_r39);
            rf_wr(api, REG_30, st.rds_saved_r30 & !0x8000);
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
    let mut i = 0usize;
    while i < 8 { st.rds_ps[i] = 0; i += 1; }

    // Exact BK4829 6.25 kHz narrow IF filter (from drivers/src/bk4829.rs BW_REGS[2])
    rf_wr(api, REG_43, 0x2058);
    let fc_10hz = (st.freq_10khz as u32) * 1000;

    // Full VCO re-cal down to FM band + probe +57 kHz vs -57 kHz sideband noise floor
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
    st.rds_prev_s = rf_rd(api, REG_64);
}

/// Timed 1187.5 bps (`421 us` half-symbol) quiet-window RDS sideband harvester with
/// ex-noise erasure gating and live debug telemetry (`rds_syms`, `rds_hits`, `rds_last_v`).
fn sniff_burst(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }
    let dev = st.st.dev_raw & 0x0FFF;
    let dev_abs = if (dev & 0x800) != 0 { 4096 - dev } else { dev };
    if dev_abs > 180 { return; }

    let noise_lim = st.rds_noise_hi.min(st.rds_noise_lo).saturating_add(18);
    let mut shift = st.rds_shift;
    let mut prev = st.rds_prev_s;
    let mut sym = 0u8;
    while sym < 16 {
        delay_us(api, 400);
        let v0 = rf_rd(api, REG_64);
        let s0 = v0 ^ (rf_rd(api, REG_63) << 4);
        delay_us(api, 400);
        let v1 = rf_rd(api, REG_64);
        let s1 = v1 ^ (rf_rd(api, REG_63) << 4);
        let n_now = (rf_rd(api, REG_65) & 0x007F) as u8;

        let d0 = s0.abs_diff(prev);
        let d1 = s1.abs_diff(s0);
        prev = s1;
        // Report raw BK4829 REG_64 delta or RSSI low byte if voice amp is flat
        let rssi_lo = (rf_rd(api, REG_67) & 0x01FF) >> 1;
        st.rds_last_v = d0.max(d1).max(rssi_lo).min(255) as u8;
        sym += 1;

        // Erasure gate: skip shifting when main-carrier audio bursts spike REG_65
        if n_now > noise_lim {
            continue;
        }
        st.rds_syms = st.rds_syms.wrapping_add(1);

        let bit = u32::from(d1 > d0);
        shift = ((shift << 1) | bit) & 0x03FF_FFFF;

        let syn = rds_syndrome(shift);
        let data = ((shift >> 10) & 0xFFFF) as u16;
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
    st.rds_shift = shift;
    st.rds_prev_s = prev;
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => toggle_rds(api, st, false),
        2 => sniff_burst(api, st),
        _ => toggle_rds(api, st, true),
    }
    1
}

krx_entry!(entry);
