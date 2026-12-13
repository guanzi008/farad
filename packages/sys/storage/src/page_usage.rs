//! P1 v2 Block 2 (`PAGE_USAGE`): Partition Usage Bars, Top 3 Largest Files & Flash Health Guide.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn draw_num_sfx(api: &KrxApiTable, st: &mut StorageState, x: i16, y: i16, val: u16, sfx: &[u8], align: i16) {
    let p = push_u16_dec(&mut st.fmt_buf, 0, val, 1);
    let p = copy_bytes(&mut st.fmt_buf, p, sfx);
    api.draw_text(x, y, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn txt_l(api: &KrxApiTable, y: i16, s: &[u8]) {
    if vis(y) {
        api.draw_text(4, y, s, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }
}

#[inline(never)]
fn sec_hdr(api: &KrxApiTable, y: i16, title: &[u8]) {
    if y >= 8 && y <= 52 {
        api.draw_text(4, y, title, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        api.draw_line(4, y + 2, 120, y + 2, COLOR_FILL);
    }
}

fn vis(y: i16) -> bool {
    y >= 10 && y <= 55
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut StorageState) };
    let sy = st.cur_y;

    // ── Section 2: STORAGE USAGE Horizontal Bar Chart (y = 46..118) ─────────
    let yhdr1 = 46 - sy;
    sec_hdr(api, yhdr1, b"STORAGE USAGE");
    if yhdr1 >= 8 && yhdr1 <= 52 {
        let fc = st.scanned_files.max(st.active_files);
        draw_num_sfx(api, st, 120, yhdr1, fc, b" files", ALIGN_RIGHT);
    }

    const BNAMES: &[u8] = b"Apps\0User\0Prefs\0System\0Other\0";
    let denom = st.total_file_bytes.max(1);
    let mut b = 0u8;
    while b < BUCKET_COUNT as u8 {
        let yrow = 58 + (b as i16) * 12 - sy;
        let bytes = unsafe { *st.dir_bytes.get_unchecked(b as usize) };
        let files = unsafe { *st.dir_files.get_unchecked(b as usize) };
        if vis(yrow) {
            let mut p = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(BNAMES, b));
            p = copy_bytes(&mut st.fmt_buf, p, b" (");
            p = push_u16_dec(&mut st.fmt_buf, p, files, 1);
            set_byte(&mut st.fmt_buf, p, b')');
            txt_l(api, yrow, subslice(&st.fmt_buf, 0, p + 1));

            let sn = fmt_size(api, &mut st.fmt_buf, bytes);
            api.draw_text(120, yrow, subslice(&st.fmt_buf, 0, sn), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        let ymb = yrow + 2;
        if ymb >= 9 && ymb <= 51 {
            dither_rect(api, 4, ymb, 116, 3, 4);
            if bytes > 0 {
                let fw = udiv32(api, bytes.saturating_mul(116), denom).clamp(2, 116) as u8;
                api.fill_rect(4, ymb, fw, 3, COLOR_FILL);
            }
        }
        b += 1;
    }

    // ── Section 3: Flash Health & Endurance (y = 124..166) ──────────────────
    let yhl = 124 - sy;
    let avg_cyc = if st.total_sec > 0 {
        udiv32(api, st.wear, st.total_sec as u32)
    } else {
        0
    };
    let wear_pct = udiv32(api, avg_cyc, 1000).min(100) as u8;
    let health = 100u8.saturating_sub(wear_pct);
    sec_hdr(api, yhl, b"FLASH HEALTH");
    if yhl >= 8 && yhl <= 52 {
        let gi = if health >= 90 { 3 } else if health >= 70 { 2 } else if health >= 40 { 1 } else { 0 };
        let mut p = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(b"Worn \0Fair \0Good \0Great \0", gi));
        p = push_u16_dec(&mut st.fmt_buf, p, health as u16, 1);
        set_byte(&mut st.fmt_buf, p, b'%');
        api.draw_text(120, yhl, subslice(&st.fmt_buf, 0, p + 1), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }

    let yw1 = 135 - sy;
    if vis(yw1) {
        draw_num_sfx(api, st, 4, yw1, avg_cyc.min(65535) as u16, b" avg cycles", ALIGN_LEFT);
        draw_num_sfx(api, st, 120, yw1, st.wear.min(65535) as u16, b" erases", ALIGN_RIGHT);
    }
    let yw2 = 144 - sy;
    if vis(yw2) {
        let mfr = ((st.jedec >> 16) & 0xFF) as u8;
        let mb = ((st.total_sec as u32) >> 8).max(1) as u16;
        let idx = if mfr == 0x85 { 0 } else if mfr == 0xEF { 1 } else if mfr == 0xC8 { 2 } else { 3 };
        let mut p = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(b"PY25Q\0W25Q\0GD25Q\0SPI \0", idx));
        if idx < 3 {
            p = push_u16_dec(&mut st.fmt_buf, p, mb << 3, 1);
            set_byte(&mut st.fmt_buf, p, b' ');
            p += 1;
        }
        p = push_u16_dec(&mut st.fmt_buf, p, mb, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b"MB NOR Flash");
        txt_l(api, yw2, subslice(&st.fmt_buf, 0, p));
    }
    let yw3 = 153 - sy;
    if vis(yw3) {
        let recl_kb = ((st.recl_sec as u32) << 2).min(65535) as u16;
        draw_num_sfx(api, st, 4, yw3, recl_kb, b"K reclaimable", ALIGN_LEFT);
    }
    0
}

krx_entry!(page_entry);
