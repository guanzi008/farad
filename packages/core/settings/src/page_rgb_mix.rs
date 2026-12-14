//! P1 v2 Block 13 (`PAGE_RGB_MIX`): Clean 7-Step Perceptual Custom RGB Mixer (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, prop,
};
use shared::*;

const CH_PROPS: [u8; 3] = [prop::BACKLIGHT_R, prop::BACKLIGHT_G, prop::BACKLIGHT_B];
const CH_LABELS: [u8; 3] = [b'R', b'G', b'B'];

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };

    // 3 generously spaced rows (y = 14, 28, 42; 14 px pitch) matching 0..=7 hardware gamma steps
    let mut i = 0u8;
    while i < 3 {
        let y = 14 + (i as i16) * 14;
        let is_sel = i == st.sel;
        let is_edit = is_sel && st.editing != 0;
        let pid = unsafe { *CH_PROPS.get_unchecked(i as usize) };
        let val = api.prop_get(pid).min(7);
        let ch = [unsafe { *CH_LABELS.get_unchecked(i as usize) }];

        // Left channel badge (11x9 rounded)
        if is_sel {
            api.fill_rect(4, y, 11, 9, COLOR_FILL);
            api.clear_corners(4, y, 11, 9);
            api.draw_text(8, y + 7, &ch, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        } else {
            api.draw_rect(4, y, 11, 9, COLOR_FILL);
            api.clear_corners(4, y, 11, 9);
            api.draw_text(8, y + 7, &ch, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }

        // 7 discrete tactile LED segments (x = 21..103, each 10x7 with 2px gap)
        let mut s = 0u8;
        while s < 7 {
            let sx = 21 + (s as i16) * 12;
            if s < val {
                api.fill_rect(sx, y + 1, 10, 7, COLOR_FILL);
                api.clear_corners(sx, y + 1, 10, 7);
            } else {
                api.draw_rect(sx, y + 1, 10, 7, COLOR_FILL);
                api.clear_corners(sx, y + 1, 10, 7);
            }
            s += 1;
        }

        // Right step readout (0..7; inverted rounded pill when actively adjusting)
        let d = [b'0' + val];
        if is_edit {
            api.fill_rect(111, y, 13, 9, COLOR_FILL);
            api.clear_corners(111, y, 13, 9);
            api.draw_text(120, y + 7, &d, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
        } else {
            api.draw_text(120, y + 7, &d, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        i += 1;
    }

    // Clean top clip & native Kern key badge footer
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    kern_sdk::util::draw_key_badge(
        api,
        2,
        56,
        b"M",
        if st.editing != 0 { b"Done" } else { b"Adjust" },
    );
    kern_sdk::util::draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
    0
}

krx_entry!(page_entry);
