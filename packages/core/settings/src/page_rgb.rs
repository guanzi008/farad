//! P1 v2 Block 12 (`PAGE_RGB`): Unified Ham Radio RGB Presets & 7-Segment Custom Mixer (`<= 2,048 B`).
//!
//! Single demand-paged block: 0 page faults when switching between Presets and Custom Color.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry,
    nth_packed_slice, prop, sub,
};
use shared::*;

const PRESET_COUNT: u8 = 7;
const TOTAL_ROWS: u8 = 8; // 0..=6 presets + 7=Custom
const CH_PROPS: [u8; 3] = [prop::BACKLIGHT_R, prop::BACKLIGHT_G, prop::BACKLIGHT_B];
const CH_LABELS: [u8; 3] = [b'R', b'G', b'B'];

#[inline(never)]
fn rbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fill: bool) {
    if fill {
        api.fill_rect(x, y, w, h, COLOR_FILL);
    } else {
        api.draw_rect(x, y, w, h, COLOR_FILL);
    }
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn commit_color(api: &KrxApiTable, st: &mut SharedState, c: u8) {
    let _ = api.pref_set(prop::BACKLIGHT_COLOR, c);
    set_byte(st.raw_mut(), 160, c);
    st.dirty = 1;
}

#[inline(never)]
fn render_presets(api: &KrxApiTable, st: &mut SharedState) {
    let sy = st.cur_y;
    let sel = st.sel;
    let committed = byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT);

    let mut row = 0u8;
    while row < TOTAL_ROWS {
        let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
        if row == PRESET_COUNT && y >= 10 && y < 63 {
            let a0 = (sub::gfx_draw::DITHER as usize) | (8usize << 16);
            let a1 = (6u16 as usize) | (((y - 1) as u16 as usize) << 16);
            let a2 = (112u16 as usize) | (1usize << 16);
            let _ = api.call_op(Op::GfxDraw, a0, a1, a2);
        }
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = row == sel;
            let mut fl = u8::from(is_sel);
            if row == PRESET_COUNT {
                fl |= FLAG_CHEVRON;
            }
            let lbl = nth_packed_slice(prop::options::BACKLIGHT_COLOR.as_bytes(), row);
            draw_row(api, y, lbl, b"", (fl as u16) << 8, st.anim_tick);

            let col = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
            if row < PRESET_COUNT {
                draw_radio(api, 114, y + 3, row == committed, col);
            } else if committed == PRESET_COUNT {
                draw_radio(api, 108, y + 3, true, col);
            }
        }
        row += 1;
    }
}

#[inline(never)]
fn render_custom(api: &KrxApiTable, st: &SharedState) {
    let mut i = 0u8;
    while i < 3 {
        let y = 14 + (i as i16) * 14;
        let is_sel = i == st.sel;
        let is_edit = is_sel && st.editing != 0;
        let val = api.prop_get(unsafe { *CH_PROPS.get_unchecked(i as usize) }).min(7);
        let ch = [unsafe { *CH_LABELS.get_unchecked(i as usize) }];

        rbox(api, 4, y, 11, 9, is_sel);
        api.draw_text(8, y + 7, &ch, FONT_TOMTHUMB, if is_sel { COLOR_CLEAR } else { COLOR_FILL }, ALIGN_LEFT);

        let mut s = 0u8;
        while s < 7 {
            rbox(api, 21 + (s as i16) * 12, y + 1, 10, 7, s < val);
            s += 1;
        }

        let d = [b'0' + val];
        if is_edit {
            rbox(api, 111, y, 13, 9, true);
        }
        api.draw_text(120, y + 7, &d, FONT_TOMTHUMB, if is_edit { COLOR_CLEAR } else { COLOR_FILL }, ALIGN_RIGHT);
        i += 1;
    }

    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    kern_sdk::util::draw_key_badge(api, 2, 56, b"M", if st.editing != 0 { b"Done" } else { b"Adjust" });
    kern_sdk::util::draw_key_badge(api, 88, 56, b"EXIT", b"Back");
}

#[inline(never)]
fn enter_presets(api: &KrxApiTable, st: &mut SharedState, sel: u8, slide: i8) {
    st.sel = sel;
    st.editing = 0;
    scroll_adjust(st, sel, TOTAL_ROWS, false);
    enter_view(api, st, VIEW_RGB, b"Backlight Color", slide);
}

#[inline(never)]
fn return_to_display_effects(api: &KrxApiTable, st: &mut SharedState, ret_code: u8) -> u32 {
    st.slice_start = 3;
    st.slice_count = 5;
    st.sel = 0;
    st.top_row = 0;
    scroll_adjust(st, 0, 5, false);
    enter_view(api, st, VIEW_SUBMENU, b"Display Effects", -16);
    chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, ret_code)
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_RGB_OPEN => {
            let cur = api.prop_get(prop::BACKLIGHT_COLOR).min(PRESET_COUNT);
            set_byte(st.raw_mut(), 160, cur);
            enter_presets(api, st, cur, 16);
        }
        CMD_RGB_RENDER => render_presets(api, st),
        CMD_RGB_RENDER_CUSTOM => render_custom(api, st),
        CMD_RGB_PREVIEW => {
            let _ = api.pref_set(prop::BACKLIGHT_COLOR, st.sel.min(PRESET_COUNT));
        }
        CMD_RGB_CONFIRM => {
            if st.view == VIEW_RGB {
                if st.sel < PRESET_COUNT {
                    commit_color(api, st, st.sel);
                    return return_to_display_effects(api, st, 0);
                }
                let _ = api.pref_set(prop::BACKLIGHT_COLOR, PRESET_COUNT);
                st.sel = 0;
                st.editing = 0;
                st.cur_y = 0;
                st.target_y = 0;
                enter_view(api, st, VIEW_RGB_CUSTOM, b"Custom Color", 16);
            } else {
                st.editing ^= 1;
            }
        }
        CMD_RGB_ADJUST => {
            let pid = unsafe { *CH_PROPS.get_unchecked((st.sel as usize).min(2)) };
            let cur = api.prop_get(pid) as i16;
            let next = clamp_i16(cur + (st.arg0 as i8) as i16, 0, 7) as u8;
            if next != cur as u8 {
                let _ = api.pref_set(pid, next);
                commit_color(api, st, PRESET_COUNT);
                return 1;
            }
        }
        CMD_RGB_BACK => {
            if st.view == VIEW_RGB_CUSTOM {
                if st.editing != 0 {
                    st.editing = 0;
                } else {
                    commit_color(api, st, PRESET_COUNT);
                    enter_presets(api, st, PRESET_COUNT, -16);
                }
                return 1;
            }
            let _ = api.pref_set(prop::BACKLIGHT_COLOR, byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT));
            return return_to_display_effects(api, st, 1);
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
