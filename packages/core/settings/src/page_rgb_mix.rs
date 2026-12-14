//! P1 v2 Block 13 (`PAGE_RGB_MIX`): Live Custom RGB 3-Channel Slider Mixer UI (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, prop,
};
use shared::*;

const PCT_LUT: [u8; 16] = [0, 7, 13, 20, 27, 33, 40, 47, 53, 60, 67, 73, 80, 87, 93, 100];
const FILL_W: [u8; 16] = [0, 5, 10, 15, 20, 25, 30, 35, 41, 46, 51, 56, 61, 66, 71, 76];
const CH_LABELS: [u8; 3] = [b'R', b'G', b'B'];

#[inline]
fn hex_char(v: u8) -> u8 {
    let n = v & 0x0F;
    if n < 10 { b'0' + n } else { b'A' + (n - 10) }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let r = api.prop_get(prop::BACKLIGHT_R).min(15);
    let g = api.prop_get(prop::BACKLIGHT_G).min(15);
    let b = api.prop_get(prop::BACKLIGHT_B).min(15);
    let vals = [r, g, b];

    // Top live swatch strip (y = 10..19): `#RGB` hex + `R15 G06 B00` + `LIVE` pill
    set_byte(&mut st.fmt_buf, 0, b'#');
    set_byte(&mut st.fmt_buf, 1, hex_char(r));
    set_byte(&mut st.fmt_buf, 2, hex_char(g));
    set_byte(&mut st.fmt_buf, 3, hex_char(b));
    api.draw_text(4, 17, subslice(&st.fmt_buf, 0, 4), FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

    let mut pos = 0usize;
    let mut c = 0usize;
    while c < 3 {
        let lbl = unsafe { *CH_LABELS.get_unchecked(c) };
        let v = unsafe { *vals.get_unchecked(c) };
        set_byte(&mut st.fmt_buf, pos, lbl);
        pos = push_u16_dec(&mut st.fmt_buf, pos + 1, v as u16, 2);
        if c < 2 {
            set_byte(&mut st.fmt_buf, pos, b' ');
            pos += 1;
        }
        c += 1;
    }
    api.draw_text(34, 17, subslice(&st.fmt_buf, 0, pos), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    api.fill_rect(103, 11, 21, 7, COLOR_FILL);
    api.clear_corners(103, 11, 21, 7);
    api.draw_text(106, 16, b"LIVE", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);

    api.draw_line(4, 20, 123, 20, COLOR_FILL);

    // 3 tactile horizontal channel sliders (R, G, B at y = 23, 33, 43)
    let mut i = 0u8;
    while i < 3 {
        let y = 23 + (i as i16) * 10;
        let is_sel = i == st.sel;
        let is_edit = is_sel && st.editing != 0;
        let v = unsafe { *vals.get_unchecked(i as usize) };
        let ch = [unsafe { *CH_LABELS.get_unchecked(i as usize) }];

        // Left channel badge (10x8 rounded)
        if is_sel {
            api.fill_rect(4, y, 10, 8, COLOR_FILL);
            api.clear_corners(4, y, 10, 8);
            api.draw_text(7, y + 6, &ch, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        } else {
            api.draw_rect(4, y, 10, 8, COLOR_FILL);
            api.clear_corners(4, y, 10, 8);
            api.draw_text(7, y + 6, &ch, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }

        // Precision slider track (x = 17..97, w = 80, h = 8) with 50% center ticks
        api.draw_rect(17, y, 80, 8, COLOR_FILL);
        api.clear_corners(17, y, 80, 8);
        api.fill_rect(57, y + 1, 1, 1, COLOR_FILL);
        api.fill_rect(57, y + 6, 1, 1, COLOR_FILL);

        let fill_w = unsafe { *FILL_W.get_unchecked(v as usize) };
        if fill_w > 0 {
            api.fill_rect(19, y + 2, fill_w, 4, COLOR_FILL);
        }
        if is_edit {
            let tx = 18 + fill_w.min(75) as i16;
            api.fill_rect(tx, y + 1, 3, 6, COLOR_FILL);
        }

        // Right-aligned percentage value (inverted pill when actively adjusting)
        let pct = unsafe { *PCT_LUT.get_unchecked(v as usize) };
        let p = push_u16_dec(&mut st.fmt_buf, 0, pct as u16, 1);
        set_byte(&mut st.fmt_buf, p, b'%');
        let pstr = subslice(&st.fmt_buf, 0, p + 1);
        if is_edit {
            api.fill_rect(100, y, 24, 8, COLOR_FILL);
            api.clear_corners(100, y, 24, 8);
            api.draw_text(122, y + 6, pstr, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
        } else {
            api.draw_text(122, y + 6, pstr, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        i += 1;
    }

    // Clean top clip & footer with Kern key badges
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    kern_sdk::util::draw_key_badge(
        api,
        2,
        56,
        b"M",
        if st.editing != 0 { b"Done" } else { b"Adjust" },
    );
    kern_sdk::util::draw_key_badge_right(api, 126, 56, b"EXIT", b"Save");
    0
}

krx_entry!(page_entry);
