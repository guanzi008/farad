//! P1 v2 Block 1 (`page_tz`): Minimalist Equirectangular World-Map Timezone Picker (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    Op, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

/// Crisp 120x26 equirectangular world map (MSB-first, 15 B/row; UTC+00 at col 60, 1h = 5 px, Eq = row 15).
#[rustfmt::skip]
const WORLD_MAP: [u8; 390] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xFE, 0x00, 0x00, 0x00, 0x00, 0x0F, 0xE0, 0x00, 0x00,
    0x00, 0x00, 0x0F, 0xFF, 0xC0, 0x3F, 0xFE, 0x00, 0x38, 0x00, 0x3F, 0xFF, 0xFF, 0xF0, 0x00,
    0x07, 0xFF, 0xBF, 0xFF, 0xFC, 0x1F, 0xFC, 0x00, 0xFF, 0xE1, 0xFF, 0xFF, 0xFF, 0xFF, 0xFC,
    0x1F, 0xFF, 0x7F, 0xFC, 0x7F, 0x0F, 0xF7, 0x01, 0xFF, 0xE7, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
    0x01, 0xFE, 0x7F, 0xFC, 0x3F, 0x87, 0x80, 0x03, 0xF3, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xE0,
    0x00, 0x00, 0x7F, 0xFF, 0xFF, 0x00, 0x00, 0x3B, 0x8F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x80,
    0x00, 0x00, 0x3F, 0xFF, 0xFF, 0x00, 0x00, 0x3D, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFC, 0xC0,
    0x00, 0x00, 0x1F, 0xFF, 0xFE, 0x00, 0x00, 0x7F, 0xDF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE, 0x00,
    0x00, 0x00, 0x1F, 0xFF, 0xF8, 0x00, 0x00, 0x70, 0xDF, 0x8F, 0xFF, 0xFF, 0xFF, 0xFC, 0x00,
    0x00, 0x00, 0x0F, 0xFF, 0xE0, 0x00, 0x00, 0x3F, 0x9F, 0xFB, 0xFF, 0xFF, 0xFF, 0x98, 0x00,
    0x00, 0x00, 0x03, 0xDF, 0xC0, 0x00, 0x00, 0xFF, 0xFD, 0xFE, 0x3F, 0xFF, 0xFF, 0x00, 0x00,
    0x00, 0x00, 0x01, 0xFC, 0xE0, 0x00, 0x01, 0xFF, 0xFE, 0xFF, 0x1F, 0xFF, 0xFE, 0x80, 0x00,
    0x00, 0x00, 0x00, 0x7E, 0x00, 0x00, 0x03, 0xFF, 0xFF, 0x7E, 0x0F, 0x8F, 0xF3, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x01, 0xFF, 0xFF, 0xE0, 0x07, 0x07, 0xC3, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x03, 0xF8, 0x00, 0x00, 0xFF, 0xFF, 0xF8, 0x02, 0x03, 0x06, 0x00, 0x00,
    0x82, 0x08, 0x20, 0x82, 0x7F, 0xF8, 0x82, 0x09, 0xFF, 0xF2, 0x08, 0x23, 0xBA, 0x08, 0x20,
    0x00, 0x00, 0x00, 0x00, 0x7F, 0xFF, 0x80, 0x00, 0xFF, 0xC0, 0x00, 0x01, 0xDC, 0x7C, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x3F, 0xFF, 0xC0, 0x00, 0xFF, 0xC0, 0x00, 0x00, 0x7C, 0x3E, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x1F, 0xFF, 0xC0, 0x00, 0xFF, 0xC0, 0x00, 0x00, 0x03, 0xFC, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF, 0x80, 0x00, 0x7F, 0x98, 0x00, 0x00, 0x0F, 0xFE, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0xFF, 0x00, 0x00, 0x7F, 0x18, 0x00, 0x00, 0x3F, 0xFF, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0xFC, 0x00, 0x00, 0x3E, 0x10, 0x00, 0x00, 0x3F, 0xFF, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0xF0, 0x00, 0x00, 0x3E, 0x00, 0x00, 0x00, 0x3F, 0xFE, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0xC0, 0x00, 0x00, 0x1C, 0x00, 0x00, 0x00, 0x00, 0x7C, 0x03,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x06,
    0x00, 0x00, 0x00, 0x00, 0x0F, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x0C,
];

/// Packed `(region << 5) | map_row` (`y = 12 + row`) for each of the 42 IANA world capitals.
/// Regions: `0=Pacific/`, `1=America/`, `2=Atlantic/`, `3=Europe/`, `4=Africa/`, `5=Asia/`, `6=Australia/`.
#[rustfmt::skip]
const TZ_META: [u8; TZ_COUNT] = [
    (0<<5)|15, (0<<5)|18, (0<<5)|11, (1<<5)|3,  (1<<5)|8,  (1<<5)|7,  (1<<5)|7,  (1<<5)|11, // Baker..Mexico City
    (1<<5)|7,  (1<<5)|6,  (1<<5)|6,  (1<<5)|20, (1<<5)|22, (2<<5)|16, (2<<5)|8,             // NY..Azores
    (3<<5)|5,  (3<<5)|8,  (3<<5)|6,  (3<<5)|5,  (3<<5)|8,  (3<<5)|7,  (3<<5)|8,  (4<<5)|9,  // London..Cairo
    (3<<5)|4,  (5<<5)|10, (5<<5)|8,  (5<<5)|10, (5<<5)|9,  (5<<5)|10, (5<<5)|12, (5<<5)|10, // Moscow..Kathmandu
    (5<<5)|11, (5<<5)|12, (5<<5)|13, (5<<5)|15, (5<<5)|8,  (5<<5)|8,  (5<<5)|8,             // Dhaka..Seoul
    (6<<5)|22, (6<<5)|22, (0<<5)|20, (0<<5)|23,                                              // Adelaide..Auckland
];

const TZ_REGIONS: &[u8] = b"Pacific/\0America/\0Atlantic/\0Europe/\0Africa/\0Asia/\0Australia/\0";

const TZ_CITIES: &[u8] = b"\
Baker\0Pago\0Honolulu\0Anchorage\0LosAngeles\0Denver\0Chicago\0MexicoCity\0\
NewYork\0Halifax\0St_Johns\0SaoPaulo\0BuenosAires\0SouthGeo\0Azores\0\
London\0Lisbon\0Paris\0Berlin\0Madrid\0Rome\0Athens\0Cairo\0\
Moscow\0Riyadh\0Tehran\0Dubai\0Kabul\0Karachi\0Kolkata\0Kathmandu\0\
Dhaka\0Yangon\0Bangkok\0Singapore\0Beijing\0Tokyo\0Seoul\0\
Adelaide\0Sydney\0Noumea\0Auckland\0";

#[inline(never)]
fn fill_px(api: &KrxApiTable, x: i16, y: i16, wh_c: u32) {
    api.fill_rect(x, y, (wh_c & 0xFF) as u8, ((wh_c >> 8) & 0xFF) as u8, (wh_c >> 16) as u8);
}

#[inline(always)]
const fn whc(w: u8, h: u8, c: u8) -> u32 {
    (w as u32) | ((h as u32) << 8) | ((c as u32) << 16)
}

/// Pre-baked Bayer 4x4 (5/16 density) 5x28 meridian column: one BITMAP syscall, no fill loop.
const MERIDIAN: [u8; 28] = [0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8, 0x00, 0xA8, 0x40, 0xA8];

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut RtcState) };
    let idx = (st.tz_idx as usize).min(TZ_COUNT - 1);
    let q = unsafe { *TZ_QUARTERS.get_unchecked(idx) };
    let meta = unsafe { *TZ_META.get_unchecked(idx) };
    let region = meta >> 5;
    let cy = 12 + (meta & 0x1F) as i16;

    // 1. World Map Silhouette (x = 4..124, y = 12..38; subtle dotted Equator baked into row 15)
    api.draw_bitmap(4, 12, 120, 26, &WORLD_MAP);

    // 2. Sleek translucent Bayer-dithered meridian column + crisp top/bottom framing caps (no heavy walls)
    let cx = st.tz_cur_x.clamp(6, 121);
    let sx = cx - 2;
    api.draw_bitmap(sx, 11, 5, 28, &MERIDIAN);
    fill_px(api, sx, 10, whc(5, 1, COLOR_FILL));
    fill_px(api, sx, 39, whc(5, 1, COLOR_FILL));

    // 2b. Precision pulsing city reticle pin at `(cx, cy)` (legible over both land & ocean)
    fill_px(api, cx - 1, cy - 1, whc(3, 3, COLOR_CLEAR));
    fill_px(api, cx - 2, cy, whc(1, 1, COLOR_FILL));
    fill_px(api, cx + 2, cy, whc(1, 1, COLOR_FILL));
    fill_px(api, cx, cy - 2, whc(1, 1, COLOR_FILL));
    fill_px(api, cx, cy + 2, whc(1, 1, COLOR_FILL));
    if (st.tick_ctr & 16) == 0 {
        fill_px(api, cx, cy, whc(1, 1, COLOR_FILL));
    }

    // 3. Longitude ruler (y = 41..43) with Prime Meridian accent & upward pointer triangle
    fill_px(api, 4, 43, whc(120, 1, COLOR_FILL));
    let mut tx = 4i16;
    while tx <= 124 {
        fill_px(api, tx, 42, whc(1, 1, COLOR_FILL));
        tx += 15; // every 3 hours
    }
    fill_px(api, 64, 41, whc(1, 2, COLOR_FILL)); // UTC+00 Prime Meridian
    fill_px(api, cx, 41, whc(1, 2, COLOR_FILL));
    fill_px(api, cx - 1, 42, whc(3, 1, COLOR_FILL));

    // 4. Minimalist Info Strip (y = 45..62): UTC offset + zone abbr + live preview local clock
    let aq = q.abs_diff(48);
    set_byte(&mut st.fmt_buf, 0, b'U');
    set_byte(&mut st.fmt_buf, 1, b'T');
    set_byte(&mut st.fmt_buf, 2, b'C');
    set_byte(&mut st.fmt_buf, 3, if q < 48 { b'-' } else { b'+' });
    let p = push_2d(api, &mut st.fmt_buf, 4, aq >> 2);
    set_byte(&mut st.fmt_buf, p, b':');
    let p = push_2d(api, &mut st.fmt_buf, p + 1, (aq & 3) * 15);
    api.draw_text(4, 53, subslice(&st.fmt_buf, 0, p), FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

    // Live local time preview = live_local - current_tz + preview_tz
    let live = rtc_read(api);
    let saved_q = api.prop_get(prop::TZ_QUARTER).min(104);
    let mut prev_local = (byte_at(&live, 4).min(23) as i16) * 60
        + (byte_at(&live, 5).min(59) as i16)
        + ((q as i16) - (saved_q as i16)) * 15;
    let mut day_delta = 0i8;
    if prev_local < 0 {
        prev_local += 1440;
        day_delta -= 1;
        if prev_local < 0 {
            prev_local += 1440;
            day_delta -= 1;
        }
    } else if prev_local >= 1440 {
        prev_local -= 1440;
        day_delta += 1;
        if prev_local >= 1440 {
            prev_local -= 1440;
            day_delta += 1;
        }
    }
    let phr = udiv32(api, prev_local as u32, 60) as u8;
    let pmn = (prev_local as u32 - (phr as u32) * 60) as u8;
    let p = push_2d(api, &mut st.fmt_buf, 0, phr);
    set_byte(&mut st.fmt_buf, p, if (st.tick_ctr & 16) == 0 { b':' } else { b' ' });
    let p = push_2d(api, &mut st.fmt_buf, p + 1, pmn);
    api.draw_text(124, 53, subslice(&st.fmt_buf, 0, p), FONT_MUMATRIX, COLOR_FILL, ALIGN_RIGHT);

    // Full IANA `Region/City` on bottom-left + subtle day-crossing or Saved tag on bottom-right
    let lp = copy_bytes(&mut st.fmt_buf, 0, nth_packed_slice(TZ_REGIONS, region));
    let lp = copy_bytes(&mut st.fmt_buf, lp, nth_packed_slice(TZ_CITIES, idx as u8));
    api.draw_text(4, 62, subslice(&st.fmt_buf, 0, lp), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    let rtag: &[u8] = if day_delta > 0 {
        b"+1d"
    } else if day_delta < 0 {
        b"-1d"
    } else if q == saved_q {
        b"Saved"
    } else {
        b""
    };
    if !rtag.is_empty() {
        api.draw_text(124, 62, rtag, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }

    fill_px(api, 0, 0, whc(128, 9, COLOR_CLEAR));
    0
}

krx_entry!(page_entry);
