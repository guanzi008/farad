//! P1 v2 Block 5 (`PAGE_SIGNAL`): Live BK1080 Signal Lab, AFC Discriminator Scope,
//! and Experimental BK4829+BK1080 ±57 kHz Sideband RDS Sniffer (26-bit CRC-10 `g(x)=0x5B9`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    Op, TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_STEREO, div_rem_10_u16, icon, krx_entry,
    nth_packed_slice, prop, sub,
    util::{copy_bytes, push_u16_dec, subslice},
};
use shared::*;

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[inline(never)]
fn set_rf_hz(api: &KrxApiTable, hz: u32) {
    let _ = api.call_op(
        Op::SysProp,
        (prop::RF_FREQ as usize) | ((sub::sys_prop::SET as usize) << 8),
        hz as usize,
        0,
    );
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

/// Toggle or stop experimental BK4829 ±57 kHz sideband RDS sniffing (dynamic USB/LSB pick).
fn toggle_rds(api: &KrxApiTable, st: &mut FmState, force_off: bool) {
    if st.rds_on != 0 || force_off {
        if st.rds_on != 0 && st.saved_vfo_hz != 0 {
            set_rf_hz(api, st.saved_vfo_hz);
        }
        st.rds_on = 0;
        return;
    }
    st.saved_vfo_hz = api.prop_get32(prop::RF_FREQ);
    st.rds_pi = 0;
    let fc_hz = (st.freq_10khz as u32) * 10_000;
    let _ = api.prop_set(prop::RF_BANDWIDTH, 3); // 6.25 kHz narrowband
    let _ = api.prop_set(prop::RF_MODULATION, 0); // FM discriminator
    set_rf_hz(api, fc_hz + 57_000);
    let n_hi = api.prop_get(prop::RF_NOISE);
    set_rf_hz(api, fc_hz.saturating_sub(57_000));
    let n_lo = api.prop_get(prop::RF_NOISE);
    if n_hi <= n_lo {
        set_rf_hz(api, fc_hz + 57_000);
        st.rds_on = 1; // +57 kHz cleaner
    } else {
        st.rds_on = 2; // -57 kHz cleaner
    }
}

/// Opportunistic quiet-window sideband burst sampler + 26-bit RDS Block A (PI) syndrome check.
fn sniff_burst(api: &KrxApiTable, st: &mut FmState) {
    if st.rds_on == 0 { return; }
    // Gate on quiet audio passages (low BK1080 deviation & low BK4829 main-carrier bleed)
    let dev = st.st.dev_raw & 0x0FFF;
    let dev_abs = if (dev & 0x800) != 0 { 4096 - dev } else { dev };
    if dev_abs > 160 { return; }

    let mut shift = 0u32;
    let mut prev_g = api.prop_get(prop::RF_GLITCH);
    let mut k = 0u8;
    while k < 32 {
        let g = api.prop_get(prop::RF_GLITCH);
        let bit = u32::from(g != prev_g);
        prev_g = g;
        shift = ((shift << 1) | bit) & 0x03FF_FFFF;
        if k >= 25 {
            let syn = rds_syndrome(shift);
            if syn == 0x0FC {
                let pi = ((shift >> 10) & 0xFFFF) as u16;
                if pi != 0 && pi != 0xFFFF {
                    st.rds_pi = pi;
                    break;
                }
            }
        }
        k += 1;
    }
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], c: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, c, align);
}

fn render(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let mut b = [0u8; 22];
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.'; b[p + 1] = b'0' + d1; b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz");
    api.draw_icon(2, 11, icon::EYE, COLOR_FILL);
    txt(api, 12, 17, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);

    let fl = st.st.flags;
    let ti = if (fl & TUNER_ST_AFC_RAIL) != 0 { 0 }
        else if (fl & TUNER_ST_STEREO) != 0 { 1 }
        else if (fl & TUNER_ST_PILOT) != 0 { 2 }
        else { 3 };
    rect(api, 95, 11, 30, 7, COLOR_FILL);
    txt(api, 123, 17, nth_packed_slice(b"Rail\0Stereo\0Pilot\0Mono\0", ti), COLOR_CLEAR, ALIGN_RIGHT);

    let rssi = st.st.rssi.min(75);
    let p = copy_bytes(&mut b, 0, b"RSSI ");
    let p = push_u16_dec(&mut b, p, rssi as u16, 2);
    txt(api, 3, 27, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    let rw = (((rssi as u32) * 273) >> 8).min(80) as u8;
    rect(api, 44, 26, 80, 1, COLOR_FILL);
    if rw > 0 { rect(api, 44, 22, rw, 4, COLOR_FILL); }

    let snr = st.st.snr.min(15);
    let p = copy_bytes(&mut b, 0, b"SNR  ");
    let p = push_u16_dec(&mut b, p, snr as u16, 2);
    txt(api, 3, 36, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    let sw = ((snr as u16) * 5 + (snr as u16 >> 2)).min(80) as u8;
    rect(api, 44, 35, 80, 1, COLOR_FILL);
    if sw > 0 { rect(api, 44, 31, sw, 4, COLOR_FILL); }

    let raw = st.st.dev_raw & 0x0FFF;
    let signed = if (raw & 0x0800) != 0 { (raw as i16) - 4096 } else { raw as i16 };
    let off_px = (signed >> 3).clamp(-40, 40);
    txt(api, 3, 46, b"Center", COLOR_FILL, ALIGN_LEFT);
    rect(api, 44, 44, 81, 1, COLOR_FILL);
    rect(api, 84, 41, 1, 7, COLOR_FILL);
    rect(api, 83 + off_px, 42, 3, 5, COLOR_FILL);

    // Sideband RDS Sniffer status row (Y=54)
    if st.rds_on != 0 {
        let mut p = copy_bytes(&mut b, 0, if st.rds_on == 1 { b"RDS +57k " } else { b"RDS -57k " });
        if st.rds_pi != 0 {
            p = copy_bytes(&mut b, p, b"PI:");
            b[p] = HEX[((st.rds_pi >> 12) & 0xF) as usize];
            b[p + 1] = HEX[((st.rds_pi >> 8) & 0xF) as usize];
            b[p + 2] = HEX[((st.rds_pi >> 4) & 0xF) as usize];
            b[p + 3] = HEX[(st.rds_pi & 0xF) as usize];
            p += 4;
        } else {
            p = copy_bytes(&mut b, p, b"Sniff...");
        }
        txt(api, 3, 55, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    } else {
        txt(api, 3, 55, b"MENU: Sniff RDS +/-57k", COLOR_FILL, ALIGN_LEFT);
    }
    txt(api, 64, 62, b"F: Next View  EXIT: Back", COLOR_FILL, ALIGN_CENTER);
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => toggle_rds(api, st, false),
        2 => sniff_burst(api, st),
        3 => toggle_rds(api, st, true),
        _ => render(api, st),
    }
    1
}

krx_entry!(entry);
