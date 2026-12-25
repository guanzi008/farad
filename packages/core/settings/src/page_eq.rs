//! P1 v2 Block 13 (`PAGE_EQ`): Native Equalizer Presets & 4-Band Custom Graphic EQ (`<= 2,048 B`).
//!
//! Mirrors `PAGE_RGB` 1:1:
//! - `VIEW_EQ` ("Equalizer"): 5 calibrated presets (`Flat`, `Clean`, `Mid`, `Boost`, `Max`)
//!   with live hardware preview + radio selection, dotted separator, and `Custom` chevron row.
//! - `VIEW_EQ_CUSTOM` ("Custom EQ"): Frameless 4-band fader editor (`RX Lo`, `RX Hi`, `TX Lo`,
//!   `TX Hi`, `-4..=+4 dB`) seeded from the active preset and applied live to BK4829 DSP.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KrxApiTable, krx_entry, nth_packed_slice, prop,
};
use shared::*;

const PRESET_COUNT: u8 = 5;
const TOTAL_ROWS: u8 = 6; // 0..=4 presets + 5=Custom
const BAND_PROPS: [u8; 4] = [
    prop::EQ_RX_LO,
    prop::EQ_RX_HI,
    prop::EQ_TX_LO,
    prop::EQ_TX_HI,
];
const BAND_LABELS: &[u8] = b"RX Lo\0RX Hi\0TX Lo\0TX Hi\0";

/// Preset seed values (`0..=8` where `4 = 0 dB`) matching `Bk4829::set_audio_profile`.
const PRESET_BANDS: [[u8; 4]; 5] = [
    [4, 4, 4, 4], // 0: Flat
    [2, 3, 2, 4], // 1: Clean
    [1, 6, 2, 6], // 2: Mid
    [6, 7, 5, 6], // 3: Boost
    [8, 8, 7, 8], // 4: Max
];

#[inline(never)]
fn commit_eq(api: &KrxApiTable, st: &mut SharedState, prof: u8) {
    let _ = api.pref_set(prop::AUDIO_PROFILE, prof);
    set_byte(st.raw_mut(), 160, prof);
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
            api.draw_dotted_h(6, 117, y - 1, 2, 1);
        }
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = row == sel;
            let mut fl = u8::from(is_sel);
            if row == PRESET_COUNT {
                fl |= FLAG_CHEVRON;
            }
            let lbl = nth_packed_slice(prop::options::AUDIO_PROFILE.as_bytes(), row);
            draw_row(api, y, lbl, b"", (fl as u16) << 8, st.anim_tick);

            let col = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
            if row < PRESET_COUNT {
                draw_radio(api, 113, y + 2, row == committed, col);
            } else if committed == PRESET_COUNT {
                draw_radio(api, 107, y + 2, true, col);
            }
        }
        row += 1;
    }
}

const DB_LABELS: &[u8] = b"-4\0-3\0-2\0-1\00\0+1\0+2\0+3\0+4\0";

#[inline(never)]
fn render_faders(api: &KrxApiTable, st: &mut SharedState) {
    let sel = st.sel.min(3);
    let editing = st.editing != 0;

    // Subtle full-width 0 dB reference rule (`y = 35`)
    api.draw_dotted_h(6, 121, 35, 3, 1);

    let mut i = 0u8;
    while i < 4 {
        let cx = 16 + (i as i16) * 32;
        let is_sel = i == sel;
        let raw = api
            .prop_get(unsafe { *BAND_PROPS.get_unchecked(i as usize) })
            .min(8);

        // 1. Top readable dB readout (`y = 11..20`, inverted pill when selected)
        let txt = nth_packed_slice(DB_LABELS, raw);
        let tw: i16 = if raw == 4 { 4 } else { 10 };
        if is_sel {
            if editing {
                api.draw_rect(cx - 11, 11, 22, 10, COLOR_FILL);
            } else {
                api.fill_rect(cx - 11, 11, 22, 10, COLOR_FILL);
            }
            api.clear_corners(cx - 11, 11, 22, 10);
        }
        let col = if is_sel && !editing { COLOR_CLEAR } else { COLOR_FILL };
        api.draw_text(cx - (tw >> 1), 19, txt, FONT_MUMATRIX, col, 24);

        // 2. Clean vertical fader track (`y = 23..47`, 24 px travel = 3 px per dB step)
        api.fill_rect(cx - 1, 23, 2, 25, COLOR_FILL);
        let ty = 47 - (raw as i16) * 3;
        let h = ty.abs_diff(35) as u8;
        if h != 0 {
            api.fill_rect(cx - 2, ty.min(35), 4, h, COLOR_FILL);
        }
        api.fill_rect(cx - 6, ty - 2, 12, 5, COLOR_FILL);
        api.clear_corners(cx - 6, ty - 2, 12, 5);
        if is_sel && editing {
            api.fill_rect(cx - 4, ty - 1, 8, 3, COLOR_CLEAR);
        }

        // 3. Bottom readable band label (`y = 53..62`) in native `FONT_MUMATRIX`
        let lbl = nth_packed_slice(BAND_LABELS, i);
        api.draw_text(cx - 12, 61, lbl, FONT_MUMATRIX, COLOR_FILL, 32);

        i += 1;
    }
}

#[inline(never)]
fn enter_presets(api: &KrxApiTable, st: &mut SharedState, sel: u8, slide: i8) {
    st.sel = sel;
    st.top_row = 0;
    st.editing = 0;
    scroll_adjust(st, sel, TOTAL_ROWS, false);
    enter_view(api, st, VIEW_EQ, b"Equalizer", slide);
}

#[inline(never)]
fn return_to_audio(api: &KrxApiTable, st: &mut SharedState, ret_code: u8) -> u32 {
    st.cat_idx = 1;
    st.slice_start = 6;
    st.slice_count = 11;
    st.sel = st.saved_cat_sel;
    st.top_row = st.saved_cat_top;
    scroll_adjust(st, st.sel, 11, false);
    enter_view(api, st, VIEW_CATEGORY, b"Audio", -16);
    chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, ret_code)
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_EQ_OPEN => {
            let cur = api.prop_get(prop::AUDIO_PROFILE).min(PRESET_COUNT);
            set_byte(st.raw_mut(), 160, cur);
            enter_presets(api, st, cur, 16);
        }
        CMD_EQ_RENDER => render_presets(api, st),
        CMD_EQ_RENDER_CUSTOM => render_faders(api, st),
        CMD_EQ_PREVIEW => {
            let _ = api.prop_set(prop::AUDIO_PROFILE, st.sel.min(PRESET_COUNT));
        }
        CMD_EQ_CONFIRM => {
            if st.view == VIEW_EQ {
                if st.sel < PRESET_COUNT {
                    commit_eq(api, st, st.sel);
                    return return_to_audio(api, st, 0);
                }
                let committed = byte_at(unsafe { &st.cache.raw }, 160);
                if committed < PRESET_COUNT {
                    let mut i = 0usize;
                    while i < 4 {
                        let v = unsafe {
                            *PRESET_BANDS
                                .get_unchecked(committed as usize)
                                .get_unchecked(i)
                        };
                        let _ = api.prop_set(unsafe { *BAND_PROPS.get_unchecked(i) }, v);
                        i += 1;
                    }
                }
                let _ = api.prop_set(prop::AUDIO_PROFILE, PRESET_COUNT);
                st.sel = 0;
                st.top_row = 0;
                st.cur_y = 0;
                st.target_y = 0;
                st.editing = 0;
                enter_view(api, st, VIEW_EQ_CUSTOM, b"Custom EQ", 16);
            } else {
                st.sel_prop = unsafe { *BAND_PROPS.get_unchecked((st.sel as usize).min(3)) };
                st.sel_lo = 0;
                st.sel_hi = 8;
                st.sel_step = 1;
                st.editing ^= 1;
            }
        }
        CMD_EQ_BACK => {
            if st.view == VIEW_EQ_CUSTOM {
                if st.editing != 0 {
                    st.editing = 0;
                } else {
                    let mut i = 0usize;
                    while i < 4 {
                        let p = unsafe { *BAND_PROPS.get_unchecked(i) };
                        let _ = api.pref_set(p, api.prop_get(p).min(8));
                        i += 1;
                    }
                    commit_eq(api, st, PRESET_COUNT);
                    enter_presets(api, st, PRESET_COUNT, -16);
                }
                return 1;
            }
            let _ = api.prop_set(
                prop::AUDIO_PROFILE,
                byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT),
            );
            return return_to_audio(api, st, 1);
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
