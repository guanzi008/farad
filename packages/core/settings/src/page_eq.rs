//! P1 v2 Block 13 (`PAGE_EQ`): Visual Graphic Equalizer & Audio DSP Console (`<= 2,048 B`).
//!
//! Renders a live 10-band BK4829 frequency-response curve (`REG_54/55` 300 Hz pole,
//! `REG_75` 3 kHz pole, `REG_2B` AF filter emphasis, `REG_31<3>` compander, `REG_52` STE)
//! paired with an interactive 6-parameter DSP control deck and 0 B kernel Flash overhead.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice, prop,
    util::draw_key_badge_right,
};
use shared::*;

const PARAM_COUNT: u8 = 6;
const PARAMS: [(u8, u8); 6] = [
    (prop::AUDIO_PROFILE, 4),
    (prop::AUDIO_FILTER, 2),
    (prop::AUDIO_COMPANDER, 3),
    (prop::SQUELCH_TAIL, 3),
    (prop::BEEP_GAIN, 10),
    (prop::VOICE_PROMPT, 1),
];
const PARAM_NAMES: &[u8] = b"EQ Profile\0AF Filter\0Compander\0Squelch Tail\0Beep Volume\0Alert Tones\0";

/// 10-band visual response curves (`-7..=+7 px` around 0 dB center) mirroring BK4829 EQ presets.
const EQ_CURVES: [[i8; 10]; 5] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],         // 0: Flat
    [-4, -3, -2, -1, 0, 0, 0, -1, -2, -3],  // 1: Clean (tame rumble & hiss)
    [-5, -4, -1, 2, 4, 4, 3, 2, 1, 0],      // 2: Mid (comms voice presence)
    [3, 3, 2, 2, 2, 3, 4, 4, 3, 2],         // 3: Boost (loud rich speaker)
    [6, 6, 5, 4, 4, 5, 6, 7, 6, 5],         // 4: Max (weak-signal punch)
];

/// High-band delta added by `AF Filter` (`REG_2B`: Standard / Flat Data / Bright).
const FLT_DELTA: [[i8; 10]; 3] = [
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    [1, 1, 0, 0, 0, 0, 1, 2, 2, 3],
    [1, 0, 0, 0, 1, 2, 3, 4, 4, 3],
];

#[inline(never)]
fn draw_pill(api: &KrxApiTable, x: i16, y: i16, txt: &[u8], active: bool) {
    let w = (api.measure_text(txt, FONT_TOMTHUMB) + 4) as u8;
    if active {
        api.fill_rect(x, y, w, 7, COLOR_FILL);
        api.draw_text(x + 2, y + 5, txt, FONT_TOMTHUMB, COLOR_CLEAR, 128);
    } else {
        api.draw_rect(x, y, w, 7, COLOR_FILL);
        api.draw_text(x + 2, y + 5, txt, FONT_TOMTHUMB, COLOR_FILL, 128);
    }
}

#[inline(never)]
fn render_eq(api: &KrxApiTable, st: &mut SharedState) {
    let eq = api.prop_get(prop::AUDIO_PROFILE).min(4) as usize;
    let flt = api.prop_get(prop::AUDIO_FILTER).min(2) as usize;
    let comp = api.prop_get(prop::AUDIO_COMPANDER).min(3);
    let ste = api.prop_get(prop::SQUELCH_TAIL).min(3);

    // 1. DSP Scope Frame (`y = 10..40`) with rounded corners
    api.draw_rect(2, 10, 124, 30, COLOR_FILL);
    api.clear_corners(2, 10, 124, 30);

    // Top DSP status telemetry strip inside scope (`y = 12..18`)
    let eq_lbl = nth_packed_slice(prop::options::AUDIO_PROFILE.as_bytes(), eq as u8);
    api.draw_text(6, 17, eq_lbl, FONT_TOMTHUMB, COLOR_FILL, 64);
    let flt_tag: &[u8] = match flt {
        1 => b"DATA",
        2 => b"BRIT",
        _ => b"STD",
    };
    draw_pill(api, 72, 12, flt_tag, flt != 0);
    draw_pill(api, 94, 12, b"CMP", comp != 0);
    draw_pill(api, 111, 12, b"STE", ste != 0);

    // Dotted 0 dB reference line (`y = 29`) + 10-band graphic EQ bars
    api.draw_dotted_h(5, 122, 29, 2, 1);
    let curve = unsafe { &*EQ_CURVES.get_unchecked(eq) };
    let fdelt = unsafe { &*FLT_DELTA.get_unchecked(flt) };
    let mut i = 0usize;
    while i < 10 {
        let v = (unsafe { *curve.get_unchecked(i) } + unsafe { *fdelt.get_unchecked(i) }).clamp(-7, 8);
        let x = 9 + (i as i16) * 11;
        if v > 0 {
            let h = v as u8;
            api.fill_rect(x, 29 - (h as i16), 8, h, COLOR_FILL);
        } else if v < 0 {
            let h = (-v) as u8;
            api.fill_rect(x, 30, 8, h, COLOR_FILL);
        } else {
            api.fill_rect(x, 28, 8, 2, COLOR_FILL);
        }
        i += 1;
    }

    // 2. Active DSP Parameter Control Bar (`y = 42..53`) using native Farad row widget
    let sel = st.sel.min(PARAM_COUNT - 1);
    let (pid, max_v) = unsafe { *PARAMS.get_unchecked(sel as usize) };
    let val = api.prop_get(pid).min(max_v);
    let vstr: &[u8] = match sel {
        0 => nth_packed_slice(prop::options::AUDIO_PROFILE.as_bytes(), val),
        1 => nth_packed_slice(prop::options::AUDIO_FILTER.as_bytes(), val),
        2 => nth_packed_slice(prop::options::AUDIO_COMPANDER.as_bytes(), val),
        3 => nth_packed_slice(prop::options::SQUELCH_TAIL.as_bytes(), val),
        4 => {
            let n = push_u16_dec(&mut st.fmt_buf, 0, val as u16, 0);
            subslice(&st.fmt_buf, 0, n)
        }
        _ => if val != 0 { b"On" } else { b"Off" },
    };

    let mut fl: u8 = 1; // Selected
    if st.editing != 0 {
        fl |= FLAG_OUTLINE;
        if val > 0 {
            fl |= FLAG_ARROW_LEFT;
        }
        if val < max_v {
            fl |= FLAG_ARROW_RIGHT;
        }
    }
    draw_row(
        api,
        42,
        nth_packed_slice(PARAM_NAMES, sel),
        vstr,
        (fl as u16) << 8,
        st.anim_tick,
    );

    // 3. Footer (`y = 55..63`): 6 pagination dots + native keycap action badge
    let mut d = 0u8;
    while d < PARAM_COUNT {
        let dx = 5 + (d as i16) * 7;
        if d == sel {
            api.fill_rect(dx, 57, 4, 4, COLOR_FILL);
        } else {
            api.draw_rect(dx, 57, 4, 4, COLOR_FILL);
        }
        d += 1;
    }
    let badge_lbl: &[u8] = if st.editing != 0 { b"Done" } else { b"Edit" };
    draw_key_badge_right(api, 125, 55, b"M", badge_lbl);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_EQ_OPEN => {
            st.sel = 0;
            st.top_row = 0;
            st.cur_y = 0;
            st.target_y = 0;
            st.editing = 0;
            enter_view(api, st, VIEW_EQ, b"Equalizer & DSP", 16);
        }
        CMD_EQ_RENDER => render_eq(api, st),
        CMD_EQ_CONFIRM => {
            let idx = (st.sel as usize).min((PARAM_COUNT - 1) as usize);
            let (pid, max_v) = unsafe { *PARAMS.get_unchecked(idx) };
            if pid == prop::VOICE_PROMPT {
                let next = u8::from(api.prop_get(pid) == 0);
                if api.pref_set(pid, next) {
                    st.dirty = 1;
                }
            } else {
                st.sel_prop = pid;
                st.sel_lo = 0;
                st.sel_hi = max_v;
                st.sel_step = 1;
                st.editing ^= 1;
            }
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
