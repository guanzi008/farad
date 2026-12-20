//! P1 v2 Block 8 (`PAGE_RDS`): Architectural Microkernel-ABI ±57 kHz Sideband RDS Sniffer.
//!
//! Uses only canonical Farad microkernel services (`Op::RfTune`, `prop::RF_MONITOR`,
//! `prop::RF_AF_MODE`, `prop::RF_NOISE`, `prop::AUD_PATH`, `Op::Aud::CAP_*`).
//!
//! Demodulator: zero-gap 12-chunk (768-sample) `PA4` PCM stream with 16-sample overlap carry,
//! unified transition detector (`|x[p] - x[p-1]|`), adaptive midpoint-tracking Manchester PLL
//! (`6.75..9.25` samples/symbol — immune to ADC sample-rate drift), exact EN 50067 CRC-10
//! (`g(x) = 0x5B9`, offsets `A=0x0FC`, `B=0x198`, `D=0x1B4`), and strict 26-bit
//! `Block A -> Block B -> Block D` group sync for PI + 8-char PS station name decoding.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, TUNER_OP_SET_CFG, krx_entry, prop, sub};
use shared::*;

const BW_NARROW_6K25: usize = 2; // Bandwidth::Narrow6k25 in Op::RfTune
const AF_MODE_BASEBAND1: u8 = 4; // AfType::Baseband1 (unfiltered discriminator)

#[inline(never)]
fn delay_us(api: &KrxApiTable, us: usize) {
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_US as usize, us, 0);
}

#[inline(never)]
fn rf_tune_hz(api: &KrxApiTable, freq_hz: u32, bw_idx: usize) {
    let _ = api.call_op(Op::RfTune, freq_hz as usize, bw_idx, 1000);
}

/// Exact EN 50067 RDS CRC-10 remainder (`word26 mod g(x)`, `g(x) = 0x5B9`).
/// Matches raw offset words directly: A=0x0FC, B=0x198, C=0x168, D=0x1B4.
#[inline(never)]
fn rds_syndrome(word26: u32) -> u16 {
    let mut reg = 0u16;
    let mut i = 26u8;
    while i > 0 {
        i -= 1;
        let bit = ((word26 >> i) & 1) as u16;
        let fb = (reg >> 9) & 1;
        reg = ((reg << 1) | bit) & 0x3FF;
        if fb != 0 {
            reg ^= 0x1B9;
        }
    }
    reg
}

/// Match syndrome with exact 0-error or 1-bit error correction (for Block B / D once locked).
#[inline(never)]
fn rds_check_1bit(word26: u32, target_syn: u16) -> Option<u16> {
    let diff = rds_syndrome(word26) ^ target_syn;
    if diff == 0 {
        return Some(((word26 >> 10) & 0xFFFF) as u16);
    }
    // Check if `diff` equals the syndrome of a single bit error at bit `k` (0..26).
    let mut syn_k = 1u16;
    let mut k = 0u8;
    while k < 26 {
        if syn_k == diff {
            let fixed = word26 ^ (1u32 << k);
            return Some(((fixed >> 10) & 0xFFFF) as u16);
        }
        let fb = (syn_k >> 9) & 1;
        syn_k = (syn_k << 1) & 0x3FF;
        if fb != 0 {
            syn_k ^= 0x1B9;
        }
        k += 1;
    }
    None
}

#[inline(always)]
fn is_ps_char(c: u8) -> bool {
    c >= 0x20 && c <= 0x7A
}

#[inline(never)]
fn feed_rds_bit(st: &mut FmState, shift: &mut u32, bit: u32, valid_bits: u8) {
    *shift = ((*shift << 1) | (bit & 1)) & 0x03FF_FFFF;
    if valid_bits < 26 {
        return;
    }
    let w = *shift;
    let syn = rds_syndrome(w);
    let data = ((w >> 10) & 0xFFFF) as u16;
    if syn == 0x0FC && data != 0 && data != 0xFFFF {
        // Exact 0-error Block A (PI): arm 26-bit countdown to Block B (no decrement on this bit).
        st.rds_cand_pi = data;
        st.rds_seg_age = 26;
        return;
    }
    if st.rds_seg_age == 1 {
        if st.rds_cand_pi != 0 {
            if let Some(b_data) = rds_check_1bit(w, 0x198) {
                st.rds_pi = st.rds_cand_pi;
                st.rds_cand_pi = 0;
                st.rds_hits = st.rds_hits.saturating_add(1);
                if (b_data >> 12) == 0 {
                    st.rds_seg = (b_data & 3) as u8;
                    st.rds_seg_age = 52; // Exact 52 bits from Block B to Block D
                    return;
                }
                st.rds_seg_age = 0;
                return;
            }
        } else if st.rds_pi != 0 {
            if let Some(d_data) = rds_check_1bit(w, 0x1B4) {
                let c0 = (d_data >> 8) as u8;
                let c1 = (d_data & 0xFF) as u8;
                if is_ps_char(c0) && is_ps_char(c1) {
                    let off = (st.rds_seg as usize & 3) * 2;
                    st.rds_ps[off] = c0;
                    st.rds_ps[off + 1] = c1;
                    st.rds_hits = st.rds_hits.saturating_add(1);
                }
                st.rds_seg_age = 0;
                return;
            }
        }
    }
    if st.rds_seg_age > 0 {
        st.rds_seg_age -= 1;
    }
}

#[inline(never)]
fn set_audio_iso(api: &KrxApiTable, st: &mut FmState, iso: bool) {
    st.cfg.mute = u8::from(iso);
    let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
    let _ = api.prop_set(prop::AUD_PATH, u8::from(!iso));
}

#[inline(never)]
fn toggle_rds(api: &KrxApiTable, st: &mut FmState, mode: u8) {
    // mode: 1 = toggle, 3 = stop inside FM Radio (preserve VHF LNA!), 4 = app exit (restore VFO)
    let force_off = mode >= 3;
    if st.rds_on != 0 || force_off {
        if st.rds_on != 0 {
            let _ = api.call_op(Op::Aud, sub::aud::CAP_STOP as usize, 0, 0);
            let _ = api.prop_set(prop::RF_MONITOR, 0);
            let _ = api.prop_set(prop::RF_AF_MODE, 0);
            if mode != 4 {
                set_audio_iso(api, st, false);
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
    st.rds_saved_r43 = if saved_bw_hz >= 25_000 { 1 } else if saved_bw_hz <= 6_250 { 2 } else { 0 };

    st.rds_pi = 0;
    st.rds_cand_pi = 0;
    st.rds_shift = 0;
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

    set_audio_iso(api, st, true);

    let fc_hz = (st.freq_10khz as u32) * 10_000;
    rf_tune_hz(api, fc_hz + 57_000, BW_NARROW_6K25);
    delay_us(api, 3000);
    let n_hi = api.prop_get(prop::RF_NOISE) as u16;

    rf_tune_hz(api, fc_hz.saturating_sub(57_000), BW_NARROW_6K25);
    delay_us(api, 2000);
    let n_lo = api.prop_get(prop::RF_NOISE) as u16;

    if n_hi <= n_lo {
        rf_tune_hz(api, fc_hz + 57_000, BW_NARROW_6K25);
        delay_us(api, 1500);
        st.rds_on = 1;
    } else {
        st.rds_on = 2;
    }

    let _ = api.prop_set(prop::RF_MONITOR, 1);
    let _ = api.prop_set(prop::RF_AF_MODE, AF_MODE_BASEBAND1);
    let _ = api.prop_set(prop::AUD_PATH, 0);
    // Request 10,500 Hz nominal so period_us + ADC conversion lands right near ~9,500 Hz (8 sps).
    let _ = api.call_op(Op::Aud, sub::aud::CAP_START as usize, 10500, 0);
}

#[inline(always)]
fn edge(buf: &[i16; 80], p: usize) -> i32 {
    if p < 1 || p >= 80 {
        0
    } else {
        ((buf[p] as i32) - (buf[p - 1] as i32)).abs()
    }
}

#[inline(always)]
fn peak3(buf: &[i16; 80], p: usize) -> (i32, i32, i32, i32) {
    let l = edge(buf, p.saturating_sub(1));
    let c = edge(buf, p);
    let r = edge(buf, p + 1);
    let m = if l >= c && l >= r { l } else if r >= c { r } else { c };
    (l, c, r, m)
}

#[inline(never)]
fn poll_pcm_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 {
        return;
    }

    let _ = api.prop_set(prop::RF_AF_MODE, AF_MODE_BASEBAND1);
    let _ = api.prop_set(prop::AUD_PATH, 0);

    let mut buf = [0i16; 80]; // 16-sample overlap carry + 64 new samples
    let mut period_q4 = (st.rds_prev_s as i32).clamp(108, 148);
    let mut pos_q4 = 0i32;
    let mut best_p2p = 0i32;
    let mut shift = 0u32;
    let mut valid_bits = 0u8;

    let mut chunk = 0u8;
    while chunk < 12 {
        if chunk > 0 {
            let mut k = 0usize;
            while k < 16 {
                buf[k] = buf[64 + k];
                k += 1;
            }
            pos_q4 -= 64 << 4;
            if pos_q4 < (2 << 4) {
                pos_q4 = 2 << 4;
            }
        }
        let n = api.call_op(
            Op::Aud,
            sub::aud::CAP_READ as usize,
            buf[16..80].as_mut_ptr() as usize,
            64,
        );
        if n < 64 {
            break;
        }

        if chunk == 0 {
            let mut i = 17usize;
            while i < 80 {
                let a = edge(&buf, i);
                if a > best_p2p {
                    best_p2p = a;
                }
                i += 1;
            }
            // Coarse midpoint lock over chunk 0: midpoint transitions occur on 100% of symbols.
            let mut best_sc = -1i32;
            let mut best_ph = 18usize;
            let sps = (period_q4 >> 4) as usize;
            let mut ph = 0usize;
            while ph < sps {
                let mut mn = 0x7FFF_FFFFi32;
                let mut tot = 0i32;
                let mut s = 0usize;
                while s < 7 {
                    let m = 16 + ((((ph << 4) as i32) + (s as i32) * period_q4) >> 4) as usize;
                    let (_, _, _, em) = peak3(&buf, m);
                    if em < mn {
                        mn = em;
                    }
                    tot += em;
                    s += 1;
                }
                let sc = (mn << 2) + (tot >> 3);
                if sc > best_sc {
                    best_sc = sc;
                    best_ph = 16 + ph;
                }
                ph += 1;
            }
            pos_q4 = (best_ph as i32) << 4;
        }

        // Advance adaptive midpoint-tracking Manchester PLL across the chunk.
        while (pos_q4 >> 4) + 12 < 80 {
            let m = (pos_q4 >> 4) as usize;
            let b = m + (((period_q4 + 16) >> 5) as usize);
            let (el, ec, er, em) = peak3(&buf, m);
            let (_, _, _, eb) = peak3(&buf, b);
            if el > ec && el >= er {
                pos_q4 -= 6;
                if period_q4 > 108 {
                    period_q4 -= 1;
                }
            } else if er > ec && er > el {
                pos_q4 += 6;
                if period_q4 < 148 {
                    period_q4 += 1;
                }
            }
            let bit = u32::from(eb < (em >> 1));
            st.rds_syms = st.rds_syms.wrapping_add(1);
            valid_bits = valid_bits.saturating_add(1);
            feed_rds_bit(st, &mut shift, bit, valid_bits);
            pos_q4 += period_q4;
        }
        chunk += 1;
    }

    st.rds_prev_s = period_q4 as u16;
    st.rds_last_v = (best_p2p >> 5).clamp(0, 255) as u8;
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => toggle_rds(api, st, 1),
        2 => poll_pcm_rds(api, st),
        4 => toggle_rds(api, st, 4),
        _ => toggle_rds(api, st, 3),
    }
    1
}

krx_entry!(entry);
