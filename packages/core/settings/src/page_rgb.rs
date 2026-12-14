//! P1 v2 Block 12 (`PAGE_RGB`): Curated Ham Radio RGB Presets & Clean PWM Controller (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, KrxApiTable, Op, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

const PRESET_COUNT: u8 = 7;
const TOTAL_ROWS: u8 = 8; // 0..=6 presets + 7=Custom
const CH_PROPS: [u8; 3] = [prop::BACKLIGHT_R, prop::BACKLIGHT_G, prop::BACKLIGHT_B];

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
fn return_to_display_effects(api: &KrxApiTable, st: &mut SharedState, ret_code: u8) -> u32 {
    st.slice_start = 3;
    st.slice_count = 5;
    st.sel = 0;
    st.top_row = 0;
    scroll_adjust(st, 0, 5, false);
    enter_view(api, st, VIEW_SUBMENU, nth_packed_slice(SUB_TITLES, 1), -16);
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
            st.sel = cur;
            st.editing = 0;
            scroll_adjust(st, cur, TOTAL_ROWS, false);
            enter_view(api, st, VIEW_RGB, b"Backlight Color", 16);
            0
        }
        CMD_RGB_RENDER => {
            render_presets(api, st);
            0
        }
        CMD_RGB_PREVIEW => {
            let _ = api.pref_set(prop::BACKLIGHT_COLOR, st.sel.min(PRESET_COUNT));
            0
        }
        CMD_RGB_CONFIRM => {
            if st.view == VIEW_RGB {
                if st.sel < PRESET_COUNT {
                    let c = st.sel;
                    let _ = api.pref_set(prop::BACKLIGHT_COLOR, c);
                    set_byte(st.raw_mut(), 160, c);
                    st.dirty = 1;
                    return return_to_display_effects(api, st, 0);
                }
                let _ = api.pref_set(prop::BACKLIGHT_COLOR, PRESET_COUNT);
                st.sel = 0;
                st.editing = 0;
                st.cur_y = 0;
                st.target_y = 0;
                enter_view(api, st, VIEW_RGB_CUSTOM, b"Custom Color", 16);
            } else {
                st.editing = u8::from(st.editing == 0);
            }
            0
        }
        CMD_RGB_ADJUST => {
            let dir = (st.arg0 as i8) as i16;
            let pid = unsafe { *CH_PROPS.get_unchecked((st.sel as usize).min(2)) };
            let cur = api.prop_get(pid) as i16;
            let next = clamp_i16(cur + dir, 0, 7) as u8;
            if next != cur as u8 {
                let _ = api.pref_set(pid, next);
                let _ = api.pref_set(prop::BACKLIGHT_COLOR, PRESET_COUNT);
                set_byte(st.raw_mut(), 160, PRESET_COUNT);
                st.dirty = 1;
                return 1;
            }
            0
        }
        CMD_RGB_BACK => {
            if st.view == VIEW_RGB_CUSTOM {
                if st.editing != 0 {
                    st.editing = 0;
                    return 1;
                }
                let _ = api.pref_set(prop::BACKLIGHT_COLOR, PRESET_COUNT);
                set_byte(st.raw_mut(), 160, PRESET_COUNT);
                st.dirty = 1;
                st.sel = PRESET_COUNT;
                scroll_adjust(st, PRESET_COUNT, TOTAL_ROWS, false);
                enter_view(api, st, VIEW_RGB, b"Backlight Color", -16);
                return 1;
            }
            let saved = byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT);
            let _ = api.pref_set(prop::BACKLIGHT_COLOR, saved);
            return_to_display_effects(api, st, 1)
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
