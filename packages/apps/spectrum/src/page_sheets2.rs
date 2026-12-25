//! Block 15: Signal/Scope Settings Actions & Unified Sheet Result Handler.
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
    if st.set_cat == CAT_SIGNAL {
        match st.set_sel {
            0 => sheet(
                api,
                MODAL_SMOOTH,
                b"STN Smoothing",
                SMOOTH_NAMES,
                st.cfg.smooth_lvl.min(4),
            ),
            1 => sheet(
                api,
                MODAL_PEAK,
                b"Peak Hold",
                PEAK_NAMES,
                st.cfg.peak_mode.min(3),
            ),
            2 => {
                if dec {
                    st.cfg.sql_dbm = if st.cfg.sql_dbm <= -122 {
                        -128
                    } else {
                        st.cfg.sql_dbm - 4
                    };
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
            3 => sheet(
                api,
                MODAL_LISTEN,
                b"Auto-Listen",
                LISTEN_NAMES,
                st.cfg.auto_listen.min(2),
            ),
            4 => {
                st.cfg.auto_log ^= 1;
                return 2;
            }
            5 => sheet(
                api,
                MODAL_REF_MODE,
                b"Baseline Mode",
                REF_NAMES,
                st.cfg.ref_mode.min(2),
            ),
            6 => sheet(
                api,
                MODAL_FLOOR,
                b"Noise Floor",
                FLOOR_NAMES,
                st.cfg.floor_mode.min(4),
            ),
            7 => sheet(
                api,
                MODAL_RANGE,
                b"Dynamic Range",
                RANGE_NAMES,
                st.cfg.range_idx.min(4),
            ),
            8 => {
                st.cfg.show_grid ^= 1;
                return 2;
            }
            _ => {
                st.spur_mask = 0;
                api.show_toast(b"Spurs Cleared", 800);
            }
        }
    } else {
        match st.set_sel {
            0 => {
                st.cfg.scope_fft ^= 1;
                return 2;
            }
            1 => sheet(
                api,
                MODAL_TBASE,
                b"Scope Timebase",
                TBASE_NAMES,
                st.cfg.scope_tbase.min(2),
            ),
            2 => sheet(
                api,
                MODAL_TRIG,
                b"Scope Trigger",
                TRIG_NAMES,
                st.cfg.scope_trig.min(2),
            ),
            _ => sheet(
                api,
                MODAL_SCOPE_GAIN,
                b"Vertical Gain",
                GAIN_NAMES,
                st.cfg.scope_gain.min(3),
            ),
        }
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
        MODAL_BW => st.cfg.bw_idx = sel.min(3),
        MODAL_SPLIT => st.cfg.split_ratio = sel.min(4),
        MODAL_REFRESH => st.cfg.lcd_refresh = sel.min(3),
        MODAL_SWEEP_SPD => {
            st.cfg.sweep_spd = sel.min(3);
            st.sweep_pos = 0;
        }
        MODAL_DITHER => st.cfg.dither_mode = sel.min(4),
        MODAL_STYLE => st.cfg.trace_style = sel.min(3),
        MODAL_CURSOR => st.cfg.cursor_style = sel.min(3),
        MODAL_WF_GAMMA => st.cfg.wf_gamma = sel.min(3),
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
        MODAL_SCOPE_GAIN => st.cfg.scope_gain = sel.min(3),
        MODAL_FOOTER => st.cfg.show_scale = sel.min(2),
        MODAL_REF_MODE => st.cfg.ref_mode = sel.min(2),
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
        CMD_SET_SHEET => handle_sheet(
            api,
            st,
            ((cmd >> 8) & 0xFF) as u8,
            ((cmd >> 16) & 0xFF) as u8,
        ),
        _ => 0,
    }
}

krx_entry!(block_entry);
