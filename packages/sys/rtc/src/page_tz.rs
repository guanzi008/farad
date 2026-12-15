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

/// Map Y coordinate (`12 + row`) for each of the 34 representative timezone cities.
#[rustfmt::skip]
const TZ_CITY_Y: [u8; TZ_COUNT] = [
    27, 30, 23, 15, 20, 19, 19, 19, 18, 18, 32, 28, 20, 17, 18,
    21, 16, 20, 22, 21, 22, 24, 22, 23, 24, 25, 27, 20, 34, 34,
    32, 35, 30, 27,
];

const TZ_ABBR: &[u8] = b"\
IDLW\0SST\0HST\0AKST\0PST\0MST\0CST\0EST\0\
AST\0NST\0BRT\0GST\0AZOT\0GMT\0CET\0\
EET\0MSK\0IRST\0GST\0AFT\0PKT\0IST\0\
NPT\0BST\0MMT\0ICT\0SGT\0JST\0ACST\0AEST\0\
SBT\0NZST\0TOT\0LINT\0";

const TZ_CITIES: &[u8] = b"\
Baker Is.\0Pago Pago\0Honolulu\0Anchorage\0Los Angeles\0Denver\0Chicago\0New York\0\
Halifax\0St. John's\0Sao Paulo\0S. Georgia\0Azores\0London GMT\0Paris\0\
Cairo\0Moscow\0Tehran\0Dubai\0Kabul\0Karachi\0Mumbai\0\
Kathmandu\0Dhaka\0Yangon\0Bangkok\0Singapore\0Tokyo\0Adelaide\0Sydney\0\
Noumea\0Auckland\0Apia\0Kiritimati\0";

#[inline(never)]
fn fill_px(api: &KrxApiTable, x: i16, y: i16, wh_c: u32) {
    api.fill_rect(x, y, (wh_c & 0xFF) as u8, ((wh_c >> 8) & 0xFF) as u8, (wh_c >> 16) as u8);
}

#[inline(always)]
const fn whc(w: u8, h: u8, c: u8) -> u32 {
    (w as u32) | ((h as u32) << 8) | ((c as u32) << 16)
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut RtcState) };
    let idx = (st.tz_idx as usize).min(TZ_COUNT - 1);
    let q = unsafe { *TZ_QUARTERS.get_unchecked(idx) };

    // 1. World Map Silhouette (x = 4..124, y = 12..38; subtle dotted Equator baked into row 15)
    api.draw_bitmap(4, 12, 120, 26, &WORLD_MAP);

    // 2. Smoothly gliding translucent Bayer-dithered timezone stripe + crisp edge hairlines
    let cx = st.tz_cur_x.clamp(6, 121);
    let sx = cx - 2;
    let a0 = (sub::gfx_draw::DITHER as usize) | (6usize << 16);
    let a1 = (sx as u16 as usize) | (10usize << 16);
    let a2 = 5usize | (31usize << 16);
    let _ = api.call_op(Op::GfxDraw, a0, a1, a2);
    fill_px(api, sx, 10, whc(1, 31, COLOR_FILL));
    fill_px(api, sx + 4, 10, whc(1, 31, COLOR_FILL));

    // 2b. Precision pulsing city reticle pin at `(cx, cy)` (legible over both land & ocean)
    let cy = unsafe { *TZ_CITY_Y.get_unchecked(idx) } as i16;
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
    api.draw_text(63, 53, nth_packed_slice(TZ_ABBR, idx as u8), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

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

    // Representative city on bottom-left + subtle day-crossing or Saved tag on bottom-right
    api.draw_text(4, 62, nth_packed_slice(TZ_CITIES, idx as u8), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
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
