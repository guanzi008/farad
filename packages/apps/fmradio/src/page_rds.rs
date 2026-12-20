//! P1 v2 Block 8 (`PAGE_RDS`): Cross-Chip FMFB (`BK1080 REG_07 -> BK4829 LO`) +
//! BK4829 Hardware FSK Modem @ `2375 bps` (`REG_58`/`REG_72`/`REG_5F`) RDS Harvester.
//!
//! Zero MCU Flash overhead, zero stack overflow (`Op::IoBus::RF_RD/WR`), and zero SPI
//! envelope-smoothing lag: the BK4829 internal DSP slices 2375 Hz Manchester half-bits
//! directly into its 8-word hardware RX FIFO while FMFB tracks `BK1080 FREQD` deviation.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, sub};
use shared::*;

const REG_02: usize = 0x02; // Interrupt flags (bit 13 = FSK_RX_DONE, bit 1 = FSK_RX_SYNC)
const REG_0B: usize = 0x0B; // FSK status (bit 2 = RX_FIFO_NOT_EMPTY, bits 7:6 = sync polarity)
const REG_0C: usize = 0x0C; // Interrupt status (bit 0 = IRQ pending)
const REG_30: usize = 0x30; // System power / VCO calibration (0xBFF1 RX)
const REG_38: usize = 0x38; // Freq low 16 bits (10 Hz units)
const REG_39: usize = 0x39; // Freq high 16 bits
const REG_3F: usize = 0x3F; // Interrupt enables (0x3002 = FSK RX sync/fifo/done)
const REG_43: usize = 0x43; // RF/IF bandwidth filter (0x2058 = 6.25 kHz)
const REG_58: usize = 0x58; // FSK mode (0x00C9 = NRZ RX, 2400bps LPF, sync=11, EN=1)
const REG_59: usize = 0x59; // FSK ctrl (0x4000=RX_FIFO_CLR, 0x1000=RX_EN, 2-byte sync)
const REG_5A: usize = 0x5A; // FSK sync bytes 0-1 (0xAAAA = Manchester 0000 run)
const REG_5C: usize = 0x5C; // FSK packet options (0x0000 = raw, no header, no CRC)
const REG_5D: usize = 0x5D; // FSK packet length (0x0F00 = 16 bytes = 8 FIFO words)
const REG_5E: usize = 0x5E; // FSK FIFO thresholds (0x3044)
const REG_5F: usize = 0x5F; // FSK FIFO data port
const REG_65: usize = 0x65; // Ex-noise indicator
const REG_72: usize = 0x72; // FSK rate word (2375 * 10.32444 = 0x5FC9)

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

#[inline(never)]
fn arm_fsk_rx(api: &KrxApiTable) {
    rf_wr(api, REG_59, 0x4000); // clear RX FIFO
    rf_wr(api, REG_02, 0x0000); // clear pending IRQs
    rf_wr(api, REG_59, 0x1000); // arm 2-byte sync RX (SYNC_LEN=0, no scramble)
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
            rf_wr(api, REG_3F, 0x0000);
            rf_wr(api, REG_59, 0x0000);
            rf_wr(api, REG_58, 0x0000);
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
    let mut i = 0usize;
    while i < 8 { st.rds_ps[i] = 0; i += 1; }

    // 6.25 kHz narrowband IF filter + full VCO re-cal down to 88-108 MHz
    rf_wr(api, REG_43, 0x2058);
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

    // Configure BK4829 Hardware FSK Slicer @ exact 2375 bps (2x 1187.5 bps Manchester half-bits)
    rf_wr(api, REG_3F, 0x3002); // Enable FSK RX sync, FIFO high, and RX done IRQs!
    rf_wr(api, REG_72, 0x5FC9); // 2375.0 * 10.32444
    rf_wr(api, REG_5A, 0xAAAA); // 2-byte alternating Manchester sync trigger
    rf_wr(api, REG_5C, 0x0000); // Raw payload: no header, no CRC
    rf_wr(api, REG_5D, 0x0F00); // 16 bytes (8 FIFO words = 128 half-bits = 64 RDS bits)
    rf_wr(api, REG_5E, 0x3044); // Default FIFO threshold
    rf_wr(api, REG_58, 0x00C9); // NRZ RX (000), sync=11, 2400bps LPF (100), FSK_ENABLE=1
    arm_fsk_rx(api);
}

/// Cross-Chip FMFB (`BK1080 REG_07 -> BK4829 REG_38/39` without VCO recal) +
/// Hardware FSK 2375 bps FIFO drain and dual-phase Manchester + CRC-10 RDS decoder.
fn poll_fsk_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }

    // 1. Cross-Chip FMFB: steer BK4829 LO by BK1080 FREQD (148 Hz/LSB -> ~15 * 10 Hz)
    let raw_d = st.st.dev_raw & 0x0FFF;
    let signed_d = if (raw_d & 0x0800) != 0 { (raw_d as i32) - 4096 } else { raw_d as i32 };
    let base_10hz = (st.freq_10khz as i32) * 1000 + if st.rds_on == 1 { 5700 } else { -5700 };
    let fmfb_10hz = (base_10hz + (signed_d * 15).clamp(-7500, 7500)).max(6000_000) as u32;
    tune_bk4829_10hz(api, fmfb_10hz, false);

    // 2. Service BK4829 Hardware FSK RX FIFO (check both IRQ and REG_0B RX_FIFO_NOT_EMPTY)
    let mut ready = (rf_rd(api, REG_0B) & 0x0004) != 0;
    if (rf_rd(api, REG_0C) & 1) != 0 {
        rf_wr(api, REG_02, 0x0000);
        if (rf_rd(api, REG_02) & 0x3000) != 0 {
            ready = true;
        }
    }
    if !ready { return; }

    let mut words = [0u16; 8];
    let mut i = 0usize;
    while i < 8 {
        words[i] = rf_rd(api, REG_5F);
        i += 1;
    }
    arm_fsk_rx(api);
    st.rds_syms = st.rds_syms.wrapping_add(1);
    st.rds_last_v = (words[0] & 0xFF) as u8;

    // 3. Decode differential Manchester across both half-bit alignments (phase 0 & phase 1)
    let mut phase = 0usize;
    while phase < 2 {
        let mut shift = 0u32;
        let mut prev_sym = 0u32;
        let mut bit_idx = phase;
        while bit_idx + 1 < 128 {
            let b0 = (words[bit_idx >> 4] >> (15 - (bit_idx & 15))) & 1;
            let b1 = (words[(bit_idx + 1) >> 4] >> (15 - ((bit_idx + 1) & 15))) & 1;
            let sym = (b0 ^ b1) as u32;
            let diff_bit = sym ^ prev_sym;
            prev_sym = sym;
            feed_rds_bit(st, &mut shift, diff_bit);
            bit_idx += 2;
        }
        phase += 1;
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => toggle_rds(api, st, false),
        2 => poll_fsk_rds(api, st),
        _ => toggle_rds(api, st, true),
    }
    1
}

krx_entry!(entry);
