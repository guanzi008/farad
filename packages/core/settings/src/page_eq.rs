//! P1 v2 Block 13 (`PAGE_EQ`): Frameless 4-Band Graphic Equalizer Fader Editor (`<= 2,048 B`).
//!
//! Clean native Farad fader columns for the 4 independent BK4829 hardware EQ bands
//! (`RX 300Hz`, `RX 3kHz`, `TX 300Hz`, `TX 3kHz`, each `-4..=+4 dB`), seeded from the
//! active preset and applied live to `REG_54/55/75/44/45/74`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KrxApiTable, krx_entry, nth_packed_slice, prop,
};
use shared::*;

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
fn fmt_db<'a>(raw: u8, buf: &'a mut [u8; 20]) -> &'a [u8] {
    let db = (raw.min(8) as i8) - 4;
    if db == 0 {
        set_byte(buf, 0, b'0');
        subslice(buf, 0, 1)
    } else if db > 0 {
        set_byte(buf, 0, b'+');
        set_byte(buf, 1, b'0' + (db as u8));
        subslice(buf, 0, 2)
    } else {
        set_byte(buf, 0, b'-');
        set_byte(buf, 1, b'0' + ((-db) as u8));
        subslice(buf, 0, 2)
    }
}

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
        let txt = fmt_db(raw, &mut st.fmt_buf);
        let tw = api.measure_text(txt, FONT_MUMATRIX);
        if is_sel {
            if editing {
                api.draw_rect(cx - 11, 11, 22, 10, COLOR_FILL);
                api.clear_corners(cx - 11, 11, 22, 10);
                api.draw_text(cx - (tw >> 1), 19, txt, FONT_MUMATRIX, COLOR_FILL, 24);
            } else {
                api.fill_rect(cx - 11, 11, 22, 10, COLOR_FILL);
                api.clear_corners(cx - 11, 11, 22, 10);
                api.draw_text(cx - (tw >> 1), 19, txt, FONT_MUMATRIX, COLOR_CLEAR, 24);
            }
        } else {
            api.draw_text(cx - (tw >> 1), 19, txt, FONT_MUMATRIX, COLOR_FILL, 24);
        }

        // 2. Clean vertical fader track (`y = 23..47`, 24 px travel = 3 px per dB step)
        api.fill_rect(cx - 1, 23, 2, 25, COLOR_FILL);
        // Active fill bar from 0 dB center (`y = 35`) toward thumb
        let ty = 47 - (raw as i16) * 3;
        if ty < 35 {
            api.fill_rect(cx - 2, ty, 4, (35 - ty) as u8, COLOR_FILL);
        } else if ty > 35 {
            api.fill_rect(cx - 2, 35, 4, (ty - 35) as u8, COLOR_FILL);
        }
        // Crisp rounded fader thumb (`12 × 5`) centered at `(cx, ty)`
        api.fill_rect(cx - 6, ty - 2, 12, 5, COLOR_FILL);
        api.clear_corners(cx - 6, ty - 2, 12, 5);
        if is_sel && editing {
            api.fill_rect(cx - 4, ty - 1, 8, 3, COLOR_CLEAR);
        }

        // 3. Bottom readable band label (`y = 53..62`) in native `FONT_MUMATRIX`
        let lbl = nth_packed_slice(BAND_LABELS, i);
        let lw = api.measure_text(lbl, FONT_MUMATRIX);
        api.draw_text(cx - (lw >> 1), 61, lbl, FONT_MUMATRIX, COLOR_FILL, 32);

        i += 1;
    }
}

#[inline(never)]
fn return_to_equalizer(api: &KrxApiTable, st: &mut SharedState) -> u32 {
    st.slice_start = 8;
    st.slice_count = 7;
    st.sel = 1;
    st.top_row = 0;
    scroll_adjust(st, 1, 7, false);
    enter_view(api, st, VIEW_SUBMENU, b"Equalizer", -16);
    chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 1)
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_EQ_OPEN => {
            // If a preset (0..=4) is active, seed the 4 custom faders from it so tweaking starts there.
            let prof = api.prop_get(prop::AUDIO_PROFILE);
            if prof < 5 {
                let mut i = 0usize;
                while i < 4 {
                    let v = unsafe { *PRESET_BANDS.get_unchecked(prof as usize).get_unchecked(i) };
                    let _ = api.prop_set(unsafe { *BAND_PROPS.get_unchecked(i) }, v);
                    i += 1;
                }
            }
            st.sel = 0;
            st.top_row = 0;
            st.cur_y = 0;
            st.target_y = 0;
            st.editing = 0;
            enter_view(api, st, VIEW_EQ, b"Custom EQ", 16);
        }
        CMD_EQ_RENDER => render_faders(api, st),
        CMD_EQ_CONFIRM => {
            st.sel_prop = unsafe { *BAND_PROPS.get_unchecked((st.sel as usize).min(3)) };
            st.sel_lo = 0;
            st.sel_hi = 8;
            st.sel_step = 1;
            st.editing ^= 1;
            if st.editing != 0 {
                let _ = api.pref_set(prop::AUDIO_PROFILE, 5);
                st.dirty = 1;
            }
        }
        CMD_EQ_BACK => return return_to_equalizer(api, st),
        _ => {}
    }
    0
}

krx_entry!(page_entry);
