//! P1 v2 Block 0 (`page_hunt`): Flagship ARDF Hunt Instrument.
//! Hero Matoz 11x12 readout, Peak/Null hybrid bar, live sparkline, trend & audio badge.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_KEY_BADGE,
    KrxApiTable, KrxWidget, Op, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn fr(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.fill_rect(x, y, w, h, COLOR_FILL);
}

#[inline(never)]
fn bar_x(dbm: i16) -> i16 {
    5 + (((dbm as i32 - DBM_FLOOR).clamp(0, DBM_SPAN) * 1361) >> 10) as i16
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top bar (y = 10..14): left-justified freq with unit (x = 4), proximity + pulsing dot (right)
    let mhz = udiv32(api, st.freq_hz, 1_000_000);
    let khz = udiv32(api, st.freq_hz - mhz * 1_000_000, 1_000);
    let p = push_u16_dec(&mut st.fmt_buf, 0, mhz as u16, 1);
    set_byte(&mut st.fmt_buf, p, b'.');
    let p = push_u16_dec(&mut st.fmt_buf, p + 1, khz as u16, 3);
    let p = copy_bytes(&mut st.fmt_buf, p, b" MHz");
    txt(api, 4, 14, subslice(&st.fmt_buf, 0, p), ALIGN_LEFT);
    // Reliable proximity band + crisp inverted keycap `3` cue when front-end saturates
    let gate = st.cfg.gate_dbm as i32;
    let dbm = st.cur_dbm as i32;
    let sat = dbm >= -62;
    if sat && st.cfg.agc_lock < 5 {
        fr(api, 86, 9, 7, 7);
        api.draw_text(88, 14, b"3", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        txt(api, 118, 14, b"Atten", ALIGN_RIGHT);
    } else {
        let p_idx: u8 = if dbm < gate {
            0
        } else {
            (((dbm + 124).max(0) * 64) >> 10).clamp(1, 4) as u8
        };
        txt(api, 118, 14, nth_packed_slice(b"Quiet\0Far\0Warm\0Close\0Target\0", p_idx), ALIGN_RIGHT);
    }
    let dot = if st.pulse_ttl >= 2 { 4u8 } else if st.pulse_ttl != 0 || st.carrier != 0 { 2u8 } else { 0u8 };
    if dot > 0 {
        let off = (dot >> 1) as i16;
        fr(api, 122 - off, 12 - off, dot, dot);
    }

    // Hero Matoz 11x12 live signal readout (y = 16..27, centered, zero side collisions)
    let (hval, prefix_s, suf): (i16, bool, &[u8]) = if st.cfg.unit_dbm != 0 {
        (st.cur_dbm, false, b"dBm")
    } else if dbm < -93 {
        let s = if dbm <= -141 { 0 } else { ((dbm + 146) * 171 >> 10).clamp(1, 9) as i16 };
        (s, true, b"")
    } else {
        let idx = (((dbm + 93).max(0) * 103) >> 10).min(4) as u8;
        (9, true, nth_packed_slice(b"\0+10\0+20\0+30\0+40\0", idx))
    };
    draw_matoz_num(api, st.font_off, 64, 16, hval, prefix_s, suf);

    // Left: live Noise floor when saturated (still tracks close-in nulls!), else trend/SNR
    let q = if !sat && st.trend_delta != 0 {
        let pos = if st.trend_delta > 0 { set_byte(&mut st.fmt_buf, 0, b'+'); 1 } else { 0 };
        let q = push_i16(&mut st.fmt_buf, pos, st.trend_delta);
        copy_bytes(&mut st.fmt_buf, q, b"dB")
    } else {
        let (lbl, v): (&[u8], u16) = if sat { (b"Nse ", st.noise as u16) } else { (b"SNR ", st.snr as u16) };
        let q = copy_bytes(&mut st.fmt_buf, 0, lbl);
        push_u16_dec(&mut st.fmt_buf, q, v, 1)
    };
    txt(api, 4, 34, subslice(&st.fmt_buf, 0, q), ALIGN_LEFT);

    // Right: Peak Lock cue when right on max, else live Peak dBm
    if dbm >= gate && st.cur_dbm >= st.peak_dbm - 1 {
        txt(api, 124, 34, b"On Peak!", ALIGN_RIGHT);
    } else {
        let q = copy_bytes(&mut st.fmt_buf, 0, b"Pk ");
        let q = push_i16(&mut st.fmt_buf, q, st.peak_dbm);
        txt(api, 124, 34, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);
    }

    // Crisp 5 px bar with subtle 1 px rounded corners (x = 4..123, y = 38..42)
    fr(api, 5, 38, 118, 1);
    fr(api, 5, 42, 118, 1);
    fr(api, 4, 39, 1, 3);
    fr(api, 123, 39, 1, 3);

    // Flush inner fill from x = 5..122 (zero gap at left edge), solid center + animated dither
    let fill_w = ((st.bar_cur.max(0) as u32 * 118) >> 10).min(118) as i16;
    if fill_w > 0 {
        fr(api, 5, 40, fill_w as u8, 1);
        let phase = st.anim_phase as i16;
        let mut dx = 0i16;
        while dx < fill_w {
            let x = 5 + dx;
            if ((dx - phase) & 3) != 0 {
                fr(api, x, 39, 1, 1);
            }
            if ((dx - phase + 2) & 3) != 0 {
                fr(api, x, 41, 1, 1);
            }
            dx += 1;
        }
    }

    // Subtle hairline Peak Hold tick (y = 36..37, clear of y=34 labels) + Null dot (y = 43)
    fr(api, bar_x(st.peak_dbm), 36, 1, 2);
    fr(api, bar_x(st.min_dbm), 43, 1, 1);

    // Auto-ranged sparkline of the last 60 samples (y = 46..53, 2 px clear below null dot)
    let n = (st.hist_n as usize).min(60);
    let start = st.hist_n as usize - n;
    let slo = (st.min_dbm as i32).max(DBM_FLOOR);
    let sspan = ((st.peak_dbm as i32) - slo).max(12);
    let mut i = 0usize;
    while i < n {
        let v = DBM_FLOOR + (unsafe { *st.hist_dbm.get_unchecked(start + i) }) as i32;
        let h = udiv32(api, ((v - slo).max(0) as u32) * 7, sspan as u32).clamp(1, 7) as u8;
        fr(api, 4 + (i as i16) * 2, 53 - h as i16, 1, h);
        i += 1;
    }

    // Crisp inverted keycap badges matching OS KRX_WIDGET_KEY_BADGE (y = 55..62)
    let mut b = 0u8;
    while b < 2 {
        let kb = [if b == 0 { b'F' } else { b'M' }];
        let lbl = if b == 0 { b"Freq" } else { b"Save" };
        let w = KrxWidget {
            p0: kb.as_ptr(),
            p1: lbl.as_ptr(),
            x: if b == 0 { 2 } else { 126 },
            y: 55,
            len0: 1,
            len1: 4,
            extra: 0,
            w: 0,
            h: 0,
            a: b,
            b: 0,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_KEY_BADGE as usize, &raw const w as usize, 0);
        b += 1;
    }
    0
}

krx_entry!(page_entry);
