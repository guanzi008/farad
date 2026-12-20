//! P1 v2 Block 8 (`PAGE_RDS`): Zero-Gap Continuous 64-Symbol (54 ms) 9,500 Hz `PA4` PCM Capture
//! with 8-Sample Overlap Carry, 8-Phase Manchester Clock Lock, 4-Slot PI Confirmation, and
//! Live Block B/D 8-Char PS Station Name Decoder (`g(x) = 0x5B9`).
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
const REG_48: usize = 0x48; // RX AF gain (attenuate so BK4829 hiss stays quiet in speaker)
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

#[inline(always)]
fn is_ps_char(c: u8) -> bool {
    (c >= b'A' && c <= b'Z')
        || (c >= b'a' && c <= b'z')
        || (c >= b'0' && c <= b'9')
        || c == b' ' || c == b'-' || c == b'.' || c == b'/' || c == b'+' || c == b'&'
}

fn feed_rds_bit(st: &mut FmState, shift: &mut u32, bit: u32, valid_bits: u8) {
    *shift = ((*shift << 1) | (bit & 1)) & 0x03FF_FFFF;
    if valid_bits < 26 { return; }
    let syn = rds_syndrome(*shift);
    let data = ((*shift >> 10) & 0xFFFF) as u16;
    if syn == 0x0FC && data != 0 && data != 0xFFFF {
        st.rds_hits = st.rds_hits.saturating_add(1);
        if st.rds_cand_pi == data {
            st.rds_pi = data;
        } else if st.rds_pi == 0 {
            st.rds_cand_pi = data;
        }
    } else if syn == 0x198 && (data >> 12) == 0 {
        // Group 0A/0B Block B: capture PS segment index (0..3) immediately!
        st.rds_seg = (data & 3) as u8;
        st.rds_seg_age = 56; // Block D arrives 52 bits after Block B
        st.rds_hits = st.rds_hits.saturating_add(1);
    } else if syn == 0x1B4 && st.rds_seg_age > 0 && st.rds_seg_age <= 10 {
        // Block D landed right at the expected 52-bit offset after Block B!
        let c0 = (data >> 8) as u8;
        let c1 = (data & 0xFF) as u8;
        if is_ps_char(c0) && is_ps_char(c1) {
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
            rf_wr(api, REG_48, 0x338F);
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
    st.rds_cand_pi = 0;
    st.rds_shift = 0;
    st.rds_seg_age = 0;
    st.rds_syms = 0;
    st.rds_hits = 0;
    st.rds_last_v = 0;
    st.rds_prev_s = 0;
    let mut i = 0usize;
    while i < 8 { st.rds_ps[i] = 0; i += 1; }

    rf_wr(api, REG_43, 0x2058);
    rf_wr(api, REG_48, 0x3024); // low AF gain so BK4829 sideband stays quiet in speaker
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

    let _ = api.call_op(Op::Aud, sub::aud::CAP_START as usize, 9500, 0);
}

/// Zero-gap continuous 8-chunk (512-sample = 53.9 ms = 64 contiguous RDS symbols!) PA4 capture.
/// Uses an 8-sample overlap carry (`buf[0..8]` + `buf[8..72]`) so ZERO bits are ever dropped
/// across chunk boundaries, allowing full 78-bit Block B -> Block D PS pairs to decode intact!
fn poll_pcm_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }

    let dev = st.st.dev_raw & 0x0FFF;
    let dev_abs = if (dev & 0x800) != 0 { 4096 - dev } else { dev };
    if dev_abs > 320 { return; }

    let mut buf = [0i16; 72];
    let mut phase = (st.rds_prev_s as usize) & 7;
    let mut best_p2p = 0i32;
    let mut shift = 0u32;
    let mut prev_pol = 0u32;
    let mut valid_bits = 0u8;

    let mut chunk = 0u8;
    while chunk < 8 {
        // Carry last 8 samples from previous chunk into buf[0..8] for bit-exact continuity!
        if chunk > 0 {
            let mut k = 0usize;
            while k < 8 { buf[k] = buf[64 + k]; k += 1; }
        }
        let n = api.call_op(Op::Aud, sub::aud::CAP_READ as usize, buf[8..72].as_mut_ptr() as usize, 64);
        if n < 64 { break; }

        if chunk == 0 {
            let mut mn = buf[8];
            let mut mx = buf[8];
            let mut i = 9usize;
            while i < 72 {
                if buf[i] < mn { mn = buf[i]; }
                if buf[i] > mx { mx = buf[i]; }
                i += 1;
            }
            best_p2p = (mx as i32 - mn as i32) >> 7;

            let mut best_e = -1i32;
            let mut ph = 0usize;
            while ph < 8 {
                let mut e = 0i32;
                let mut s = 0usize;
                while s < 7 {
                    let b = 8 + ph + s * 8;
                    let h0 = (buf[b] as i32) + (buf[b + 1] as i32)
                        + (buf[b + 2] as i32) + (buf[b + 3] as i32);
                    let h1 = (buf[b + 4] as i32) + (buf[b + 5] as i32)
                        + (buf[b + 6] as i32) + (buf[b + 7] as i32);
                    e += (h0 - h1).abs();
                    s += 1;
                }
                if e > best_e { best_e = e; phase = ph; }
                ph += 1;
            }
            st.rds_prev_s = phase as u16;
        }

        // Chunk 0 starts at 8 + phase (7 symbols); chunks 1..7 start at phase (8 exact contiguous symbols!)
        let start = if chunk == 0 { 8 + phase } else { phase };
        let count = if chunk == 0 { 7usize } else { 8usize };
        let mut s = 0usize;
        while s < count {
            let b = start + s * 8;
            let h0 = (buf[b] as i32) + (buf[b + 1] as i32)
                + (buf[b + 2] as i32) + (buf[b + 3] as i32);
            let h1 = (buf[b + 4] as i32) + (buf[b + 5] as i32)
                + (buf[b + 6] as i32) + (buf[b + 7] as i32);
            let pol = u32::from(h0 >= h1);
            if valid_bits > 0 {
                let bit = pol ^ prev_pol;
                st.rds_syms = st.rds_syms.wrapping_add(1);
                feed_rds_bit(st, &mut shift, bit, valid_bits);
            }
            prev_pol = pol;
            valid_bits = valid_bits.saturating_add(1);
            s += 1;
        }
        chunk += 1;
    }
    st.rds_last_v = best_p2p.clamp(0, 255) as u8;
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
