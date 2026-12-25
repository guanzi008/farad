//! Block 9: Native `show_sheet` Option Pickers & Settings Result Handler for `spectrum.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, prop};
use shared::*;

#[inline(never)]
fn sheet(api: &KrxApiTable, tag: u8, title: &[u8], opts: &[u8], cur: u8) {
    api.show_sheet(tag, title, opts, cur, true);
}

fn handle_act(api: &KrxApiTable, st: &mut State, dir: u32) -> u32 {
    let dec = dir == 2;
    match st.set_sel {
        0 => sheet(api, MODAL_VIEW, b"Active View", VIEW_NAMES, st.cfg.view_mode.min(3)),
        1 => sheet(api, MODAL_SPAN, b"Frequency Span", SPAN_NAMES, st.cfg.span_idx.min(6)),
        2 => sheet(api, MODAL_SPLIT, b"Split Ratio", SPLIT_NAMES, st.cfg.split_ratio.min(4)),
        3 => sheet(api, MODAL_DITHER, b"Dither Engine", DITHER_NAMES, st.cfg.dither_mode.min(4)),
        4 => sheet(api, MODAL_STYLE, b"Trace Style", STYLE_NAMES, st.cfg.trace_style.min(3)),
        5 => sheet(api, MODAL_CURSOR, b"Cursor Style", CURSOR_NAMES, st.cfg.cursor_style.min(3)),
        6 => sheet(api, MODAL_SMOOTH, b"STN Smoothing", SMOOTH_NAMES, st.cfg.smooth_lvl.min(4)),
        7 => sheet(api, MODAL_PEAK, b"Peak Hold", PEAK_NAMES, st.cfg.peak_mode.min(3)),
        8 => sheet(api, MODAL_WF_SPD, b"Waterfall Speed", WF_SPD_NAMES, st.cfg.wf_div.min(3)),
        9 => {
            if dec {
                st.cfg.sql_dbm = if st.cfg.sql_dbm <= -122 { -128 } else { st.cfg.sql_dbm - 4 };
            } else {
                st.cfg.sql_dbm = if st.cfg.sql_dbm <= -128 {
                    -120
                } else if st.cfg.sql_dbm >= -56 {
                    -128
                } else {
                    st.cfg.sql_dbm + 4
                };
            }
            return 2;
        }
        10 => sheet(api, MODAL_LISTEN, b"Auto-Listen", LISTEN_NAMES, st.cfg.auto_listen.min(2)),
        11 => sheet(api, MODAL_FLOOR, b"Noise Floor", FLOOR_NAMES, st.cfg.floor_mode.min(4)),
        12 => sheet(api, MODAL_RANGE, b"Dynamic Range", RANGE_NAMES, st.cfg.range_idx.min(4)),
        13 => sheet(api, MODAL_MOD, b"Modulation", MOD_NAMES, st.cfg.mod_mode.min(2)),
        14 => { st.cfg.show_grid ^= 1; return 2; }
        15 => sheet(api, MODAL_FOOTER, b"Bottom Bar", FOOTER_NAMES, st.cfg.show_scale.min(2)),
        16 => sheet(api, MODAL_TBASE, b"Scope Timebase", TBASE_NAMES, st.cfg.scope_tbase.min(2)),
        17 => sheet(api, MODAL_TRIG, b"Scope Trigger", TRIG_NAMES, st.cfg.scope_trig.min(2)),
        18 => {
            st.spur_mask = 0;
            api.show_toast(b"Spurs Cleared", 800);
        }
        19 => {
            api.show_toast(b"Defaults Restored", 900);
            return 3;
        }
        _ => {}
    }
    0
}

fn handle_sheet(api: &KrxApiTable, st: &mut State, tag: u8, sel: u8) -> u32 {
    match tag {
        MODAL_VIEW => st.cfg.view_mode = sel.min(3),
        MODAL_SPAN => {
            st.cfg.span_idx = sel.min(6);
            st.sweep_pos = 0;
        }
        MODAL_SPLIT => st.cfg.split_ratio = sel.min(4),
        MODAL_DITHER => st.cfg.dither_mode = sel.min(4),
        MODAL_STYLE => st.cfg.trace_style = sel.min(3),
        MODAL_CURSOR => st.cfg.cursor_style = sel.min(3),
        MODAL_SMOOTH => st.cfg.smooth_lvl = sel.min(4),
        MODAL_PEAK => st.cfg.peak_mode = sel.min(3),
        MODAL_WF_SPD => st.cfg.wf_div = sel.min(3),
        MODAL_LISTEN => st.cfg.auto_listen = sel.min(2),
        MODAL_FLOOR => st.cfg.floor_mode = sel.min(4),
        MODAL_RANGE => st.cfg.range_idx = sel.min(4),
        MODAL_MOD => {
            st.cfg.mod_mode = sel.min(2);
            let _ = api.prop_set(prop::RF_MODULATION, st.cfg.mod_mode);
        }
        MODAL_TBASE => st.cfg.scope_tbase = sel.min(2),
        MODAL_TRIG => st.cfg.scope_trig = sel.min(2),
        MODAL_FOOTER => st.cfg.show_scale = sel.min(2),
        _ => return 0,
    }
    2
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SET_ACT => handle_act(api, st, cmd >> 8),
        CMD_SET_SHEET => handle_sheet(api, st, ((cmd >> 8) & 0xFF) as u8, ((cmd >> 16) & 0xFF) as u8),
        _ => 0,
    }
}

krx_entry!(block_entry);
