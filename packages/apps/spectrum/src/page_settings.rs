//! Block 6: Full-Screen Native `Spectrum Settings` Renderer (`KRX_WIDGET_MENU_ITEM`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const TITLES: &[u8] = b"\
Active View\0Frequency Span\0Split Ratio\0Dither Engine\0Trace Style\0Cursor Style\0STN Smoothing\0Peak Hold\0Waterfall Speed\0Squelch Line\0Auto-Listen\0Noise Floor\0Dynamic Range\0Modulation\0Graticule Grid\0Bottom Bar\0Scope Timebase\0Scope Trigger\0Clear Spurs\0Reset Defaults\0";

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let sy = st.set_scroll_y;
    let mut vbuf = [0u8; 10];
    let mut idx = 0u8;
    while idx < SETTINGS_ITEMS {
        let y = 10 + (idx as i16) * 13 - sy;
        if y >= 9 && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            if is_sel && idx != 9 && idx != 14 {
                flags |= FLAG_CHEVRON;
            }
            let val: &[u8] = match idx {
                0 => nth_packed_slice(VIEW_NAMES, st.cfg.view_mode.min(3)),
                1 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx.min(6)),
                2 => nth_packed_slice(SPLIT_NAMES, st.cfg.split_ratio.min(4)),
                3 => nth_packed_slice(DITHER_NAMES, st.cfg.dither_mode.min(4)),
                4 => nth_packed_slice(STYLE_NAMES, st.cfg.trace_style.min(3)),
                5 => nth_packed_slice(CURSOR_NAMES, st.cfg.cursor_style.min(3)),
                6 => nth_packed_slice(SMOOTH_NAMES, st.cfg.smooth_lvl.min(4)),
                7 => nth_packed_slice(PEAK_NAMES, st.cfg.peak_mode.min(3)),
                8 => nth_packed_slice(WF_SPD_NAMES, st.cfg.wf_div.min(3)),
                9 => {
                    if st.cfg.sql_dbm <= -128 {
                        b"Off"
                    } else {
                        let p = push_i16(&mut vbuf, 0, st.cfg.sql_dbm as i16);
                        let p = copy_bytes(&mut vbuf, p, b" dBm");
                        &vbuf[..p]
                    }
                }
                10 => nth_packed_slice(LISTEN_NAMES, st.cfg.auto_listen.min(2)),
                11 => nth_packed_slice(FLOOR_NAMES, st.cfg.floor_mode.min(4)),
                12 => nth_packed_slice(RANGE_NAMES, st.cfg.range_idx.min(4)),
                13 => nth_packed_slice(MOD_NAMES, st.cfg.mod_mode.min(2)),
                14 => { flags |= FLAG_TOGGLE | if st.cfg.show_grid != 0 { FLAG_TOGGLE_ON } else { 0 }; b"" }
                15 => nth_packed_slice(FOOTER_NAMES, st.cfg.show_scale.min(2)),
                16 => nth_packed_slice(TBASE_NAMES, st.cfg.scope_tbase.min(2)),
                17 => nth_packed_slice(TRIG_NAMES, st.cfg.scope_trig.min(2)),
                18 => if st.spur_mask != 0 { b"Active" } else { b"None" },
                _ => b"",
            };
            api.draw_menu_item(y, nth_packed_slice(TITLES, idx), val, 0xFF, flags);
        }
        idx += 1;
    }
    let scroll_row = api.udivmod(sy.max(0) as u32, 13) as u16;
    api.draw_scrollbar(126, 9, 53, scroll_row, SETTINGS_ITEMS as u16, 4);
    0
}

krx_entry!(block_entry);
