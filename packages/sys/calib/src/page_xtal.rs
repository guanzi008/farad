//! P1 v2 Block 2 (`PAGE_XTAL`): Live XTAL Standard, Bipolar AFC Meter, Auto-Zero & 8-Pt Temp LUT.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

fn apply_xtal_live(api: &KrxApiTable, trim: i16) {
    let reg = (22656i32 + trim as i32).clamp(16000, 30000) as u16;
    rf_reg_write(api, 0x3B, reg);
}

fn log_temp_lut(api: &KrxApiTable, st: &mut CalibState) {
    let td = st.temp_dc + st.ext.temp_offset_dc;
    let tr = rd_u16(&st.raw, 0x188) as i16;
    let cnt = (st.ext.lut_count as usize).min(8);
    // Update existing point within 1.5 C, else append / replace oldest
    let mut slot = cnt;
    let mut i = 0usize;
    while i < cnt {
        let dt = (unsafe { *st.ext.xtal_lut_temp.get_unchecked(i) } - td).unsigned_abs();
        if dt <= 15 {
            slot = i;
            break;
        }
        i += 1;
    }
    if slot >= 8 {
        slot = 7;
    } else if slot == cnt && cnt < 8 {
        st.ext.lut_count = (cnt + 1) as u8;
    }
    unsafe {
        *st.ext.xtal_lut_temp.get_unchecked_mut(slot) = td;
        *st.ext.xtal_lut_trim.get_unchecked_mut(slot) = tr;
    }
    st.ext.self_cal_flags |= SC_AFC_XTAL;
    st.dirty_ext = 1;
    api.show_toast(b"XTAL LUT Logged", 1000);
}

fn finish_afc_zero(api: &KrxApiTable, st: &mut CalibState) {
    if st.carrier == 0 && st.rssi_dbm <= -110 {
        api.show_toast(b"Tune carrier first!", 1200);
        return;
    }
    // Insertion-sort 12 signed AFC readings and reject top 2 + bottom 2 outliers
    let mut i = 1usize;
    while i < 12 {
        let key = unsafe { *st.cap_afc.get_unchecked(i) };
        let mut j = i;
        while j > 0 && unsafe { *st.cap_afc.get_unchecked(j - 1) } > key {
            unsafe { *st.cap_afc.get_unchecked_mut(j) = *st.cap_afc.get_unchecked(j - 1) };
            j -= 1;
        }
        unsafe { *st.cap_afc.get_unchecked_mut(j) = key };
        i += 1;
    }
    // Stability check across middle 8 samples (indices 2..10)
    let lo = st.cap_afc[2] as i32;
    let hi = st.cap_afc[9] as i32;
    if hi - lo > 120 {
        api.show_toast(b"Unstable carrier!", 1200);
        return;
    }
    let mut sum = 0i32;
    let mut k = 2usize;
    while k < 10 {
        sum += unsafe { *st.cap_afc.get_unchecked(k) } as i32;
        k += 1;
    }
    let avg = sum >> 3;
    let cur = rd_u16(&st.raw, 0x188) as i16 as i32;
    // Damped proportional step converges accurately without overshoot
    let step = clamp_i32(-(avg >> 2), -45, 45);
    let next = clamp_i32(cur + step, -200, 200) as i16;
    wr_u16(&mut st.raw, 0x188, next as u16);
    apply_xtal_live(api, next);
    st.dirty_fac = 1;
    st.dirty_ext = 1;
    st.ext.self_cal_flags |= SC_AFC_XTAL;
    if avg.abs() <= 6 {
        log_temp_lut(api, st);
        api.show_toast(b"XTAL Locked & LUT!", 1100);
    } else {
        api.show_toast(b"AFC Trim Applied", 1000);
    }
}

fn render(api: &KrxApiTable, st: &mut CalibState) {
    let trim = rd_u16(&st.raw, 0x188) as i16;

    // Top telemetry: tuned MHz on left, die temp & LUT count on right
    let mhz100 = udiv32(api, st.freq_hz, 10_000) as u16;
    let p = push_fixed2(&mut st.fmt_buf, 0, mhz100);
    let p = copy_bytes(&mut st.fmt_buf, p, b"MHz");
    api.draw_text(4, 15, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let mut t = push_signed_fixed1(&mut st.fmt_buf, 0, st.temp_dc, false);
    t = copy_bytes(&mut st.fmt_buf, t, b"C LUT:");
    t = push_u16_dec(&mut st.fmt_buf, t, st.ext.lut_count as u16, 1);
    api.draw_text(124, 15, subslice(&st.fmt_buf, 0, t), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    // Centered bold XTAL trim readout
    let mut n = copy_bytes(&mut st.fmt_buf, 0, b"< ");
    n = push_signed_i16(&mut st.fmt_buf, n, trim);
    n = copy_bytes(&mut st.fmt_buf, n, b" >");
    api.draw_text(64, 28, subslice(&st.fmt_buf, 0, n), FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);

    // Bipolar AFC Center-Zero Deviation Bar (-64 .. 0 .. +64)
    api.draw_rect(14, 33, 100, 8, COLOR_FILL);
    api.draw_line(64, 31, 64, 42, COLOR_FILL);
    let afc_clamped = clamp_i16(st.afc_raw >> 2, -48, 48);
    if afc_clamped > 0 {
        api.fill_rect(64, 35, afc_clamped as u8, 4, COLOR_FILL);
    } else if afc_clamped < 0 {
        let w = (-afc_clamped) as u8;
        api.fill_rect(64 - w as i16, 35, w, 4, COLOR_FILL);
    }

    let mut a = copy_bytes(&mut st.fmt_buf, 0, b"AFC ");
    a = push_signed_i16(&mut st.fmt_buf, a, st.afc_raw);
    a = copy_bytes(&mut st.fmt_buf, a, if st.carrier != 0 { b"  LOCK" } else { b"  NO SIG" });
    api.draw_text(64, 50, subslice(&st.fmt_buf, 0, a), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    draw_key_badge(api, 2, 56, b"*", b"AutoZero");
    draw_key_badge_right(api, 126, 56, b"M", b"LogLUT");
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 1 {
        let cur = rd_u16(&st.raw, 0x188) as i16;
        let next = clamp_i16(cur + st.adj_dir as i16, -200, 200);
        wr_u16(&mut st.raw, 0x188, next as u16);
        apply_xtal_live(api, next);
        st.dirty_fac = 1;
    } else if cmd == 2 {
        finish_afc_zero(api, st);
    } else if cmd == 3 {
        log_temp_lut(api, st);
    } else {
        render(api, st);
    }
    0
}

krx_entry!(page_entry);
