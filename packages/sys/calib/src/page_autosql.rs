//! P1 v2 Block 1 (`PAGE_AUTOSQL`): Live RF Noise-Floor Meters & Autonomous Auto-SQL Self-Calibration.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

fn run_auto_sql(api: &KrxApiTable, st: &mut CalibState) {
    sort_u16(&mut st.cap_rssi);

    // Interquartile stability gate: rejects active carriers, QRM bursts, or fading signals
    let p25 = st.cap_rssi[6];
    let p75 = st.cap_rssi[18];
    let floor_r = st.cap_rssi[11];
    if p75.saturating_sub(p25) > 28 || floor_r > 185 {
        api.show_toast(b"Signal! Clear", 1200);
        return;
    }
    let (mut sn, mut sg) = (0u32, 0u32);
    let mut k = 0usize;
    while k < 24 {
        sn += unsafe { *st.cap_noise.get_unchecked(k) } as u32;
        sg += unsafe { *st.cap_glitch.get_unchecked(k) } as u32;
        k += 1;
    }
    let floor_n = clamp_i16(((sn * 11) >> 8) as i16 + 3, 14, 112) as u8;
    let floor_g = clamp_i16(((sg * 11) >> 8) as i16 + 2, 6, 118) as u8;

    let is_uhf = st.band_idx != 0;
    let base: usize = if is_uhf { 0x000 } else { 0x060 };
    let def0: u8 = if is_uhf { 0x0A } else { 0x32 };

    // Level 0 = monitor/open squelch
    set_byte(&mut st.raw, base, def0);
    set_byte(&mut st.raw, base + 16, def0.saturating_sub(5));
    set_byte(&mut st.raw, base + 32, 95);
    set_byte(&mut st.raw, base + 48, 105);
    set_byte(&mut st.raw, base + 64, 105);
    set_byte(&mut st.raw, base + 80, 95);

    // Progressive S-curve RSSI offsets (+2 dB DX at SQL1 -> +24 dB local at SQL9)
    // with adaptive hysteresis to prevent weak-signal flutter & tail crashes.
    let br = floor_r.min(200) as u8;
    let mut lvl = 1usize;
    while lvl <= 9 {
        let l = lvl as u8;
        let hyst = 3u8 + (l >> 2);
        let or = br.saturating_add(2u8 + (l << 2)).min(245);
        set_byte(&mut st.raw, base + lvl, or);
        set_byte(&mut st.raw, base + 16 + lvl, or.saturating_sub(hyst));

        let on = floor_n.saturating_sub(l * 3).max(8);
        set_byte(&mut st.raw, base + 32 + lvl, on);
        set_byte(&mut st.raw, base + 48 + lvl, on.saturating_add(hyst + 1).min(125));

        let og = floor_g.saturating_sub(l * 2).max(2);
        set_byte(&mut st.raw, base + 80 + lvl, og);
        set_byte(&mut st.raw, base + 64 + lvl, og.saturating_add(hyst).min(125));
        lvl += 1;
    }

    // Calibrate 4-bar S-meter thresholds (+4, +12, +24, +40 dB above measured floor)
    let rbase: usize = if is_uhf { 0x0C0 } else { 0x0C8 };
    const OFFSETS: [u16; 4] = [8, 24, 48, 80];
    let mut i = 0usize;
    while i < 4 {
        wr_u16(&mut st.raw, rbase + i * 2, floor_r.saturating_add(unsafe { *OFFSETS.get_unchecked(i) }));
        i += 1;
    }

    st.dirty_fac = 1;
    st.dirty_ext = 1;
    st.ext.self_cal_flags |= if is_uhf { SC_SQL_UHF } else { SC_SQL_VHF };
    api.show_toast(b"Auto-SQL OK", 1100);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn fast_bar(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fw: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    if fw > 0 {
        api.fill_rect(x + 1, y + 1, fw, h - 2, COLOR_FILL);
    }
}

#[inline(never)]
fn draw_dbm(api: &KrxApiTable, buf: &mut [u8; 32], x: i16, y: i16, pfx: &[u8], dbm: i16, align: i16) {
    let p = copy_bytes(buf, 0, pfx);
    let p = push_signed_i16(buf, p, dbm);
    let p = copy_bytes(buf, p, b"dBm");
    txt(api, x, y, subslice(buf, 0, p), align);
}

#[inline(never)]
fn draw_mini_meter(
    api: &KrxApiTable,
    buf: &mut [u8; 32],
    x: i16,
    lbl: &[u8],
    val: u16,
    thresh: u16,
) {
    let mut p = copy_bytes(buf, 0, lbl);
    p = push_u16_dec(buf, p, val, 1);
    set_byte(buf, p, b'/');
    p = push_u16_dec(buf, p + 1, thresh, 1);
    txt(api, x, 45, subslice(buf, 0, p), ALIGN_LEFT);
    fast_bar(api, x, 48, 56, 4, ((val.min(127) as u32 * 54) >> 7) as u8);
}

fn render(api: &KrxApiTable, st: &mut CalibState) {
    let is_uhf = st.band_idx != 0;
    let base: usize = if is_uhf { 0x000 } else { 0x060 };
    let lvl = clamp_i16(st.sql_lvl as i16, 1, 9) as usize;

    // Top row: Band + SQL level on left, live calibrated dBm on right
    let mut h = copy_bytes(&mut st.fmt_buf, 0, if is_uhf { b"UHF SQL " } else { b"VHF SQL " });
    h = push_u16_dec(&mut st.fmt_buf, h, lvl as u16, 1);
    txt(api, 4, 15, subslice(&st.fmt_buf, 0, h), ALIGN_LEFT);

    let r_dbm = st.rssi_dbm + st.ext.rssi_offset_db as i16;
    draw_dbm(api, &mut st.fmt_buf, 124, 15, b"", r_dbm, ALIGN_RIGHT);

    if st.cap_mode == 1 {
        txt(api, 4, 29, b"Sampling noise floor...", ALIGN_LEFT);
        fast_bar(api, 4, 34, 120, 8, (st.cap_cnt.min(24) * 5).min(118));
    } else {
        let open_r = byte_at(&st.raw, base + lvl) as u16;
        let close_r = byte_at(&st.raw, base + 16 + lvl) as u16;
        let open_n = byte_at(&st.raw, base + 32 + lvl) as u16;
        let open_g = byte_at(&st.raw, base + 80 + lvl) as u16;

        // Visual RSSI Gate Bar (120x8) with live Open & Close threshold markers
        fast_bar(api, 4, 20, 120, 8, (((st.rssi_raw.min(260) as u32) * 116) >> 8) as u8);
        let ox = 5 + (((open_r.min(260) as u32) * 116) >> 8) as i16;
        let cx = 5 + (((close_r.min(260) as u32) * 116) >> 8) as i16;
        api.fill_rect(ox, 18, 1, 12, COLOR_FILL);
        api.fill_rect(cx, 19, 1, 10, COLOR_FILL);

        // Explicit calibrated Open / Close dBm readouts
        let off = st.ext.rssi_offset_db as i16 - 160;
        draw_dbm(api, &mut st.fmt_buf, 4, 36, b"Open ", (open_r >> 1) as i16 + off, ALIGN_LEFT);
        draw_dbm(api, &mut st.fmt_buf, 124, 36, b"Cls ", (close_r >> 1) as i16 + off, ALIGN_RIGHT);

        // Side-by-side Noise & Glitch mini meters (zero wasted vertical space)
        draw_mini_meter(api, &mut st.fmt_buf, 4, b"Noise ", st.noise as u16, open_n);
        draw_mini_meter(api, &mut st.fmt_buf, 68, b"Glit ", st.glitch as u16, open_g);
    }

    draw_key_badge(api, 2, 56, b"*", if is_uhf { b"VHF" } else { b"UHF" });
    draw_key_badge(api, 40, 56, b"<>", b"Trim");
    draw_key_badge(api, 95, 56, b"M", b"Auto");
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 2 {
        run_auto_sql(api, st);
    } else if cmd == 3 {
        let base: usize = if st.band_idx != 0 { 0x000 } else { 0x060 };
        let lvl = clamp_i16(st.sql_lvl as i16, 1, 9) as usize;
        let cur = byte_at(&st.raw, base + lvl) as i16;
        let next = clamp_i16(cur + st.adj_dir as i16 * 2, 10, 245) as u8;
        set_byte(&mut st.raw, base + lvl, next);
        set_byte(&mut st.raw, base + 16 + lvl, next.saturating_sub(3));
        st.dirty_fac = 1;
    } else {
        render(api, st);
    }
    0
}

krx_entry!(page_entry);
