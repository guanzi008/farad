//! P1 v2 Block 8 (`PAGE_RDS`): ±57 kHz Sideband RDS DSP Demodulator
//! with Gradual Modulo-104 Coherent Soft-Decision Bit Stacking + Independent Block Harvesting.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, prop, sub};
use shared::*;

const AF_MODE_FM: u8 = 1; // AfType::Fm (stable BK4829 FM discriminator; mode 4 is unstable on BK4829!)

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

/// Exact 0-error or 1-bit error-correcting syndrome check for Block D.
fn rds_check_1bit(word26: u32, target_syn: u16) -> Option<u16> {
    let diff = rds_syndrome(word26) ^ target_syn;
    if diff == 0 {
        return Some(((word26 >> 10) & 0xFFFF) as u16);
    }
    let mut syn_k = 1u16;
    let mut k = 0u8;
    while k < 26 {
        if syn_k == diff {
            return Some((((word26 ^ (1u32 << k)) >> 10) & 0xFFFF) as u16);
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

#[inline(never)]
fn mod104_get(st: &FmState, idx: usize) -> i32 {
    let b = st.spec[idx >> 1];
    (((if (idx & 1) == 0 { b } else { b >> 4 }) & 0x0F) as i32) - 8
}

#[inline(never)]
fn feed_rds_bit(st: &mut FmState, shift: &mut u32, bit: u32, soft: i32, valid_bits: u8) {
    // 1. Gradual Modulo-104 coherent soft-decision stacking across groups (packed 4-bit in spec[0..52]).
    let sl = st.spec[52] as usize;
    let cur = (mod104_get(st, sl) + soft).clamp(-8, 7) + 8;
    let b = &mut st.spec[sl >> 1];
    *b = if (sl & 1) == 0 {
        (*b & 0xF0) | (cur as u8)
    } else {
        (*b & 0x0F) | ((cur as u8) << 4)
    };
    st.spec[52] = if sl + 1 >= 104 { 0 } else { (sl + 1) as u8 };

    *shift = ((*shift << 1) | (bit & 1)) & 0x03FF_FFFF;
    if valid_bits < 26 {
        return;
    }
    let w = *shift;
    let syn = rds_syndrome(w);
    let data = ((w >> 10) & 0xFFFF) as u16;

    // 2. Real-time Block A (PI): require exact 26-bit Block B confirmation OR 104-bit identical repeat!
    if syn == 0x0FC && data != 0 && data != 0xFFFF {
        if st.rds_cand_pi == data && st.rds_seg_age == 0 {
            st.rds_pi = data;
            st.rds_hits = st.rds_hits.saturating_add(1);
        } else {
            st.rds_cand_pi = data;
        }
        st.rds_seg_age = 26;
        return;
    }
    // 3. Block B (Group 0A/0B): confirms Block A (1 in 1,048,576 false rate) & arms Block D PS harvest!
    if syn == 0x198 && (data >> 12) == 0 {
        if st.rds_seg_age == 1 && st.rds_cand_pi != 0 {
            st.rds_pi = st.rds_cand_pi;
            st.rds_hits = st.rds_hits.saturating_add(1);
            st.rds_seg = (data & 3) as u8;
            st.rds_seg_age = 52;
            return;
        } else if st.rds_pi != 0 {
            st.rds_seg = (data & 3) as u8;
            st.rds_seg_age = 52;
            return;
        }
    }
    // 4. Gradual 2-char PS harvesting on Block D (0-error or 1-bit FEC, 52 bits after Block B).
    if st.rds_seg_age == 1 {
        if let Some(d_data) = rds_check_1bit(w, 0x1B4) {
            let c0 = (d_data >> 8) as u8;
            let c1 = (d_data & 0xFF) as u8;
            if c0 >= 0x20 && c0 <= 0x7A && c1 >= 0x20 && c1 <= 0x7A {
                let off = (st.rds_seg as usize & 3) * 2;
                st.rds_ps[off] = c0;
                st.rds_ps[off + 1] = c1;
                st.rds_hits = st.rds_hits.saturating_add(1);
            }
            st.rds_seg_age = 0;
            return;
        }
    }
    if st.rds_seg_age > 0 {
        st.rds_seg_age -= 1;
    }
}

/// Scan the coherent Modulo-104 stack for a verified Block A (0x0FC) + Block B (0x198) pair!
/// Requiring both Block A AND Block B 26 bits later eliminates 1/1024 false PI codes (1 in 1M).
#[inline(never)]
fn harvest_mod104(st: &mut FmState) {
    if st.rds_pi != 0 {
        return;
    }
    let mut start = 0usize;
    while start < 104 {
        let mut wa = 0u32;
        let mut wb = 0u32;
        let mut k = 0usize;
        while k < 26 {
            let mut ia = start + k;
            if ia >= 104 { ia -= 104; }
            let mut ib = ia + 26;
            if ib >= 104 { ib -= 104; }
            wa = (wa << 1) | u32::from(mod104_get(st, ia) >= 0);
            wb = (wb << 1) | u32::from(mod104_get(st, ib) >= 0);
            k += 1;
        }
        if rds_syndrome(wa) == 0x0FC && rds_syndrome(wb) == 0x198 {
            let pi = ((wa >> 10) & 0xFFFF) as u16;
            if pi != 0 && pi != 0xFFFF {
                st.rds_pi = pi;
                st.rds_hits = st.rds_hits.saturating_add(1);
                return;
            }
        }
        start += 1;
    }
}

#[inline(always)]
fn edge(buf: &[i16; 60], p: usize) -> i32 {
    ((buf[p] as i32) - (buf[p - 1] as i32)).abs()
}

#[inline(never)]
fn peak3(buf: &[i16; 60], p: usize) -> (i32, i32, i32, i32) {
    let l = edge(buf, p - 1);
    let c = edge(buf, p);
    let r = edge(buf, p + 1);
    let m = if l >= c && l >= r { l } else if r >= c { r } else { c };
    (l, c, r, m)
}

fn poll_pcm_rds(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 {
        return;
    }

    let _ = api.prop_set(prop::RF_AF_MODE, AF_MODE_FM);
    let _ = api.prop_set(prop::AUD_PATH, 0);

    let mut buf = [0i16; 60]; // 12-sample overlap carry + 48 new samples (120 B stack)
    let mut period_q4 = (st.rds_prev_s as i32).clamp(108, 148);
    let mut pos_q4 = 0i32;
    let mut best_p2p = 0i32;
    let mut shift = 0u32;
    let mut valid_bits = 0u8;

    // Reset coherent Modulo-104 accumulator at the start of each uninterrupted 240 ms burst
    // (288 contiguous symbols = 2.75 full RDS groups with ZERO phase gap!).
    let mut k = 0usize;
    while k < 52 {
        st.spec[k] = 0x88;
        k += 1;
    }
    st.spec[52] = 0;

    let mut chunk = 0u8;
    while chunk < 48 {
        if chunk > 0 {
            let mut k = 0usize;
            while k < 12 {
                buf[k] = buf[48 + k];
                k += 1;
            }
            pos_q4 -= 48 << 4;
            if pos_q4 < (2 << 4) {
                pos_q4 = 2 << 4;
            }
        }
        let n = api.call_op(
            Op::Aud,
            sub::aud::CAP_READ as usize,
            buf[12..60].as_mut_ptr() as usize,
            48,
        );
        if n < 48 {
            break;
        }

        if chunk == 0 {
            let mut i = 13usize;
            while i < 60 {
                let a = edge(&buf, i);
                if a > best_p2p {
                    best_p2p = a;
                }
                i += 1;
            }
            let mut best_sc = -1i32;
            let mut best_ph = 14usize;
            let sps = (period_q4 >> 4) as usize;
            let mut ph = 0usize;
            while ph < sps {
                let mut mn = 0x7FFF_FFFFi32;
                let mut tot = 0i32;
                let mut s = 0usize;
                while s < 5 {
                    let m = 13 + ((((ph << 4) as i32) + (s as i32) * period_q4) >> 4) as usize;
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
                    best_ph = 13 + ph;
                }
                ph += 1;
            }
            pos_q4 = (best_ph as i32) << 4;
        }

        while (pos_q4 >> 4) + 10 < 60 {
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
            let diff = (em >> 1) - eb;
            let bit = u32::from(diff > 0);
            let soft = (diff >> 8).clamp(-2, 2);
            st.rds_syms = st.rds_syms.wrapping_add(1);
            valid_bits = valid_bits.saturating_add(1);
            feed_rds_bit(st, &mut shift, bit, soft, valid_bits);
            pos_q4 += period_q4;
        }
        chunk += 1;
    }

    harvest_mod104(st);
    st.rds_prev_s = period_q4 as u16;
    st.rds_last_v = (best_p2p >> 5).clamp(0, 255) as u8;
}

fn entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    poll_pcm_rds(api, st);
    1
}

krx_entry!(entry);
