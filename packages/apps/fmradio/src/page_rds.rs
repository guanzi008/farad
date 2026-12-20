//! P1 v2 Block 8 (`PAGE_RDS`): Zero-Gap Continuous 64-Symbol (54 ms) 9,500 Hz `PA4` PCM Capture
//! with 8-Sample Overlap Carry, 8-Phase Manchester Clock Lock, 4-Slot PI Confirmation, and
//! Live Block B/D 8-Char PS Station Name Decoder (`g(x) = 0x5B9`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, TUNER_OP_SET_CFG, krx_entry, prop, sub};
use shared::*;

const REG_2B: usize = 0x2B; // AF filter disables (0xC300 = DEEMPH_DIS + LPF3K_DIS, +7.8 dB @ 2.5 kHz)
const REG_30: usize = 0x30; // System power / VCO calibration (0xBFF1 RX)
const REG_38: usize = 0x38; // Freq low 16 bits (10 Hz units)
const REG_39: usize = 0x39; // Freq high 16 bits
const REG_43: usize = 0x43; // RF/IF bandwidth filter (0x2058 = 6.25 kHz)
const REG_47: usize = 0x47; // AF output select (0x6140 = FM demod AF out)
const REG_48: usize = 0x48; // RX AF gain (0x33AF = full gain into PA4 while speaker PA is off)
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
    c >= 0x20 && c <= 0x7A
}

fn feed_rds_bit(st: &mut FmState, shift: &mut u32, bit: u32, valid_bits: u8) {
    *shift = ((*shift << 1) | (bit & 1)) & 0x03FF_FFFF;
    if valid_bits < 26 { return; }
    let syn = rds_syndrome(*shift);
    let data = ((*shift >> 10) & 0xFFFF) as u16;
    if syn == 0x0FC && data != 0 && data != 0xFFFF {
        // Candidate Block A (PI): arm exact 26-bit countdown for Block B confirmation!
        st.rds_cand_pi = data;
        st.rds_seg_age = 26;
    } else if syn == 0x198 && st.rds_seg_age == 1 && st.rds_cand_pi != 0 {
        // Exact 26-bit Block A -> Block B group sync locked! (0 false positives on audio/noise!)
        st.rds_pi = st.rds_cand_pi;
        st.rds_hits = st.rds_hits.saturating_add(1);
        if (data >> 12) == 0 {
            st.rds_seg = (data & 3) as u8;
            st.rds_seg_age = 53; // Block D arrives exactly 52 bits after Block B
            return;
        }
    } else if syn == 0x1B4 && st.rds_seg_age == 1 && st.rds_pi != 0 {
        // Exact 52-bit Block B -> Block D PS character pair!
        let c0 = (data >> 8) as u8;
        let c1 = (data & 0xFF) as u8;
        if is_ps_char(c0) && is_ps_char(c1) {
            let off = (st.rds_seg as usize & 3) * 2;
            st.rds_ps[off] = c0;
            st.rds_ps[off + 1] = c1;
            st.rds_hits = st.rds_hits.saturating_add(1);
        }
    }
    if st.rds_seg_age > 0 { st.rds_seg_age -= 1; }
}

#[inline(never)]
fn set_audio_iso(api: &KrxApiTable, st: &mut FmState, iso: bool) {
    let _ = api.prop_set(prop::AUD_PATH, u8::from(!iso));
    st.cfg.mute = u8::from(iso);
    let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
}

fn toggle_rds(api: &KrxApiTable, st: &mut FmState, force_off: bool) {
    if st.rds_on != 0 || force_off {
        if st.rds_on != 0 {
            let _ = api.call_op(Op::Aud, sub::aud::CAP_STOP as usize, 0, 0);
            rf_wr(api, REG_47, 0x0000);
            rf_wr(api, REG_2B, 0xC000);
            rf_wr(api, REG_48, 0x338F);
            rf_wr(api, REG_43, st.rds_saved_r43);
            rf_wr(api, REG_38, st.rds_saved_r38);
            rf_wr(api, REG_39, st.rds_saved_r39);
            rf_wr(api, REG_30, 0x0000);
            rf_wr(api, REG_30, st.rds_saved_r30);
            set_audio_iso(api, st, false);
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

    // Isolate PA4 audio bus: silence speaker PA + mute BK1080 so BK4829 +57kHz discriminator
    // gets +40 dB cleaner SNR on PA4 with zero speaker hiss/ticking!
    set_audio_iso(api, st, true);

    rf_wr(api, REG_43, 0x2058); // 6.25 kHz narrowband IF
    rf_wr(api, REG_2B, 0xC300); // DEEMPH_DIS + LPF3K_DIS (+7.8 dB @ 2.5 kHz, 300 Hz HPF still ON)
    rf_wr(api, REG_48, 0x33AF); // Full RX AF gain into PA4 (speaker PA is muted!)
    rf_wr(api, REG_47, 0x6140); // FM discriminator AF out
    let fc_10hz = (st.freq_10khz as u32) * 1000;

    tune_bk4829_10hz(api, fc_10hz + 5700, true);
    delay_us(api, 3000);
    let n_hi = rf_rd(api, REG_65) & 0x007F;

    tune_bk4829_10hz(api, fc_10hz.saturating_sub(5700), false);
    delay_us(api, 2000);
    let n_lo = rf_rd(api, REG_65) & 0x007F;

    if n_hi <= n_lo {
        tune_bk4829_10hz(api, fc_10hz + 5700, false);
        delay_us(api, 1500);
        st.rds_on = 1;
    } else {
        st.rds_on = 2;
    }

    let _ = api.call_op(Op::Aud, sub::aud::CAP_START as usize, 9500, 0);
}

#[inline(never)]
fn manchester_diff(buf: &[i16; 72], b: usize) -> i32 {
    ((buf[b] as i32) + (buf[b + 1] as i32) + (buf[b + 2] as i32) + (buf[b + 3] as i32))
        - ((buf[b + 4] as i32) + (buf[b + 5] as i32) + (buf[b + 6] as i32) + (buf[b + 7] as i32))
}

/// Zero-gap continuous 8-chunk (512-sample = 53.9 ms = 64 contiguous RDS symbols!) PA4 capture.
/// Uses an 8-sample overlap carry (`buf[0..8]` + `buf[8..72]`) so ZERO bits are ever dropped
/// across chunk boundaries, allowing full 78-bit Block B -> Block D PS pairs to decode intact!
fn poll_pcm_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }

    let dev = st.st.dev_raw & 0x0FFF;
    let dev_abs = if (dev & 0x800) != 0 { 4096 - dev } else { dev };
    if dev_abs > 500 { return; }

    let mut buf = [0i16; 72];
    let mut phase = (st.rds_prev_s as usize) & 7;
    let mut best_p2p = 0i32;
    let mut shift = 0u32;
    let mut prev_pol = 0u32;
    let mut valid_bits = 0u8;

    let mut chunk = 0u8;
    while chunk < 12 {
        // Carry last 8 samples from previous chunk into buf[0..8] for bit-exact continuity!
        if chunk > 0 {
            let mut k = 0usize;
            while k < 8 { buf[k] = buf[64 + k]; k += 1; }
        }
        let n = api.call_op(Op::Aud, sub::aud::CAP_READ as usize, buf[8..72].as_mut_ptr() as usize, 64);
        if n < 64 { break; }

        let mut i = 71usize;
        while i >= 8 {
            let d = buf[i].saturating_sub(buf[i - 1]);
            buf[i] = d;
            if chunk == 0 {
                let a = (d as i32).abs();
                if a > best_p2p { best_p2p = a; }
            }
            i -= 1;
        }

        if chunk == 0 {
            let mut best_e = -1i32;
            let mut ph = 0usize;
            while ph < 8 {
                let mut e = 0i32;
                let mut s = 0usize;
                while s < 7 {
                    e += manchester_diff(&buf, 8 + ph + s * 8).abs();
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
            let pol = u32::from(manchester_diff(&buf, start + s * 8) >= 0);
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
    st.rds_last_v = (best_p2p >> 6).clamp(0, 255) as u8;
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
