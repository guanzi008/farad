//! P1 Block 0 (`page_clock`): Spacious 13x21 Big-Digit Clock, Animated Sub-Sec Bar & Set UI.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    api.clear();
    let sx = st.slide_x;

    // Hero 8x15 geometric sans-serif big digits: HH : MM (centered left of :SS)
    draw_big_pair(api, 22 + sx, 14, st.cur_hr);
    if st.edit_mode != 0 || st.cur_ms < 620 {
        api.fill_rect(43 + sx, 18, 2, 2, COLOR_FILL);
        api.fill_rect(43 + sx, 24, 2, 2, COLOR_FILL);
    }
    draw_big_pair(api, 48 + sx, 14, st.cur_min);

    if st.edit_mode != 0 && st.edit_field <= 1 {
        let ux = if st.edit_field == 0 { 22 } else { 48 };
        api.fill_rect(ux + sx, 31, 18, 2, COLOR_FILL);
    }

    let tag_idx = if st.edit_mode != 0 {
        st.edit_field.min(4)
    } else if st.time_src != 0 {
        5
    } else if st.has_vbat_rtc != 0 {
        6
    } else {
        7
    };
    let tag = nth_packed_slice(b"HOUR\0MIN\0YEAR\0MON\0DAY\0SET\0VBAT\0RTC\0", tag_idx);
    let tw = (tag.len() as u8) * 4 + 3;
    api.fill_rect(74 + sx, 14, tw, 7, COLOR_FILL);
    api.clear_corners(74 + sx, 14, tw, 7);
    api.draw_text(76 + sx, 19, tag, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);

    let mut buf = [0u8; 24];
    set_byte(&mut buf, 0, b':');
    let p = push_2d(api, &mut buf, 1, st.cur_sec);
    api.draw_text(
        74 + sx,
        29 + st.sec_anim as i16,
        subslice(&buf, 0, p),
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_LEFT,
    );

    // Smooth animated sub-second sweep bar (y = 38..41)
    api.draw_rect(12 + sx, 38, 104, 3, COLOR_FILL);
    let sw = (((st.cur_ms as u32) * 105) >> 10).min(102) as u8;
    if sw > 0 {
        api.fill_rect(13 + sx, 39, sw, 1, COLOR_FILL);
    }

    // Spacious date line: `Mon  Dec 07, 2026`
    let p = copy_bytes(&mut buf, 0, nth_packed_slice(WEEKDAYS, st.cur_wday.min(6)));
    let p = copy_bytes(&mut buf, p, b"  ");
    let p = copy_bytes(&mut buf, p, nth_packed_slice(MONTHS, st.cur_mon.saturating_sub(1).min(11)));
    set_byte(&mut buf, p, b' ');
    let p = push_2d(api, &mut buf, p + 1, st.cur_day);
    let p = copy_bytes(&mut buf, p, b", ");
    let p = push_u16_dec(&mut buf, p, st.cur_year, 4);
    api.draw_text(64 + sx, 50, subslice(&buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    // Clean top clip & auto-hiding footer with animated 4-dot tab indicator
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.hud_y < 10 {
        let by = 54 + st.hud_y;
        api.draw_line(0, by, 127, by, COLOR_FILL);
        draw_key_badge(api, 2, by + 2, b"*", b"Tab");
        if st.hud_y == 0 {
            draw_tab_dots(api, st);
        }
        draw_key_badge_right(
            api,
            126,
            by + 2,
            b"M",
            if st.edit_mode != 0 { b"Next" } else { b"Set" },
        );
    }
    1
}

krx_entry!(page_entry);
