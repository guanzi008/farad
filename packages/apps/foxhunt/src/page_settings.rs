//! P1 v2 Block 4 (`page_settings`): Clean Scrollable Fox Hunt Settings Menu.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, krx_entry, nth_packed_slice};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let sy = st.cur_y;

    const TITLES: &[u8] = b"\
Audio Mode\0Geiger Tone\0Smoothing\0Lock Gain (AGC Off)\0Silence Floor\0Show dBm\0Reset Hunt\0";

    let mut idx = 0u8;
    while idx < SETTINGS_ITEMS {
        let y = 10 + (idx as i16) * ROW_STEP_Y - sy;
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            let val: &[u8] = match idx {
                0 => nth_packed_slice(AUDIO_NAMES, st.cfg.audio_mode & 3),
                1 => nth_packed_slice(TONE_NAMES, st.cfg.tone_mode & 3),
                2 => nth_packed_slice(SMOOTH_NAMES, st.cfg.smooth_mode & 3),
                3 => {
                    flags |= FLAG_TOGGLE | if st.cfg.agc_lock != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                4 => {
                    if is_sel && st.editing != 0 {
                        flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
                    }
                    let q = push_i16(&mut st.fmt_buf, 0, st.cfg.gate_dbm as i16);
                    let q = copy_bytes(&mut st.fmt_buf, q, b" dBm");
                    subslice(&st.fmt_buf, 0, q)
                }
                5 => {
                    flags |= FLAG_TOGGLE | if st.cfg.unit_dbm != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                _ => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    b""
                }
            };

            let lbl = nth_packed_slice(TITLES, idx);
            let w = KrxWidget {
                p0: lbl.as_ptr(),
                p1: val.as_ptr(),
                x: 2,
                y,
                len0: lbl.len() as u16,
                len1: val.len() as u16,
                extra: 1,
                w: 120,
                h: 13,
                a: flags,
                b: 0,
                _pad: [0; 2],
            };
            let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const w as usize, 0);
        }
        idx += 1;
    }

    let total_px = (SETTINGS_ITEMS as i16 * ROW_STEP_Y) as u16;
    api.draw_scrollbar(124, 10, 52, sy.max(0) as u16, total_px, 52);
    0
}

krx_entry!(page_entry);
