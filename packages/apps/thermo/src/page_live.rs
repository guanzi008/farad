//! P1 v2 Block 0 (`page_live`): Clean Scrollable Settings List (View 4 only).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, icon, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn fmt_val_u(buf: &mut [u8; 28], v: i16, plus: bool, unit: u8) -> &[u8] {
    let q = push_signed_fixed1(buf, 0, v, plus);
    if unit != 0 {
        set_byte(buf, q, unit);
        subslice(buf, 0, q + 1)
    } else {
        subslice(buf, 0, q)
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let sy = st.cur_y;
    let unit = if st.cfg.fahr != 0 { b'F' } else { b'C' };

    const TITLES: &[u8] = b"\
Calibrate\0Fahrenheit\0Offset\0Radio Model\0High Alert\0\
Low Alert\0Alert Sound\0Auto Log\0Area Fill\0Reset Stats\0";

    let mut idx = 0u8;
    while idx < SETTINGS_ITEMS {
        let y = ROW_START_Y + (idx as i16) * ROW_STEP_Y - sy;
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = idx == st.home_sel;
            let mut flags = u8::from(is_sel);
            let mut ic = 0u8;

            let val: &[u8] = match idx {
                0 => {
                    ic = icon::BATTERY;
                    if is_sel { flags |= FLAG_CHEVRON; }
                    let v = disp_delta(api, st, st.cfg.ofs_x10 as i32) as i16;
                    fmt_val_u(&mut st.fmt_buf, v, true, unit)
                }
                1 => {
                    flags |= FLAG_TOGGLE | if st.cfg.fahr != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                2 => {
                    if is_sel && st.editing != 0 {
                        flags |= FLAG_OUTLINE;
                        if st.cfg.ofs_x10 > -50 { flags |= FLAG_ARROW_LEFT; }
                        if st.cfg.ofs_x10 < 50 { flags |= FLAG_ARROW_RIGHT; }
                    }
                    let v = disp_delta(api, st, st.cfg.ofs_x10 as i32) as i16;
                    fmt_val_u(&mut st.fmt_buf, v, true, unit)
                }
                3 => nth_packed_slice(MODEL_NAMES, st.cfg.model & 3),
                4 => {
                    if is_sel && st.editing != 0 {
                        flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
                    }
                    if st.cfg.hi_alarm_c == 0 {
                        b"Off"
                    } else {
                        let v = disp_raw(api, st, (st.cfg.hi_alarm_c as i32) * 10) as i16;
                        fmt_val_u(&mut st.fmt_buf, v, false, unit)
                    }
                }
                5 => {
                    if is_sel && st.editing != 0 {
                        flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
                    }
                    if st.cfg.lo_alarm_c == -128 {
                        b"Off"
                    } else {
                        let v = disp_raw(api, st, (st.cfg.lo_alarm_c as i32) * 10) as i16;
                        fmt_val_u(&mut st.fmt_buf, v, false, unit)
                    }
                }
                6 => {
                    flags |= FLAG_TOGGLE | if st.cfg.alarm_sound != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                7 => nth_packed_slice(AUTOLOG_NAMES, st.cfg.autolog_idx & 3),
                8 => {
                    flags |= FLAG_TOGGLE | if st.cfg.graph_fill != 0 { FLAG_TOGGLE_ON } else { 0 };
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
                b: ic,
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
