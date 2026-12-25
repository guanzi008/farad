//! Block 14: Categorized Native Settings Renderer (Signal & Trigger, Audio Scope).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const SIG_TITLES: &[u8] = b"\
STN Smoothing\0Peak Hold\0Squelch Line\0Auto-Listen\0Auto-Log Hits\0Baseline Mode\0Noise Floor\0Dynamic Range\0Graticule Grid\0Clear Spurs\0";
const SCOPE_TITLES: &[u8] = b"Scope Mode\0Timebase\0Trigger Edge\0Vertical Gain\0";

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let sy = st.set_scroll_y;
    let cat = st.set_cat;
    let count = cat_item_count(cat);
    let mut vbuf = [0u8; 10];

    let mut idx = 0u8;
    while idx < count {
        let y = 10 + (idx as i16) * 13 - sy;
        if y >= 9 && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            let (title, val): (&[u8], &[u8]) = if cat == CAT_SIGNAL {
                if is_sel && idx != 2 && idx != 4 && idx != 8 {
                    flags |= FLAG_CHEVRON;
                }
                let v: &[u8] = match idx {
                    0 => nth_packed_slice(SMOOTH_NAMES, st.cfg.smooth_lvl.min(4)),
                    1 => nth_packed_slice(PEAK_NAMES, st.cfg.peak_mode.min(3)),
                    2 => {
                        if st.cfg.sql_dbm <= -128 {
                            b"Off"
                        } else {
                            let p = push_i16(&mut vbuf, 0, st.cfg.sql_dbm as i16);
                            let p = copy_bytes(&mut vbuf, p, b" dBm");
                            &vbuf[..p]
                        }
                    }
                    3 => nth_packed_slice(LISTEN_NAMES, st.cfg.auto_listen.min(2)),
                    4 => {
                        flags |= FLAG_TOGGLE
                            | if st.cfg.auto_log != 0 {
                                FLAG_TOGGLE_ON
                            } else {
                                0
                            };
                        b""
                    }
                    5 => nth_packed_slice(REF_NAMES, st.cfg.ref_mode.min(2)),
                    6 => nth_packed_slice(FLOOR_NAMES, st.cfg.floor_mode.min(4)),
                    7 => nth_packed_slice(RANGE_NAMES, st.cfg.range_idx.min(4)),
                    8 => {
                        flags |= FLAG_TOGGLE
                            | if st.cfg.show_grid != 0 {
                                FLAG_TOGGLE_ON
                            } else {
                                0
                            };
                        b""
                    }
                    _ => {
                        if st.spur_mask != 0 {
                            b"Active"
                        } else {
                            b"None"
                        }
                    }
                };
                (nth_packed_slice(SIG_TITLES, idx), v)
            } else {
                if is_sel && idx != 0 {
                    flags |= FLAG_CHEVRON;
                }
                let v: &[u8] = match idx {
                    0 => {
                        if st.cfg.scope_fft != 0 {
                            b"Audio FFT"
                        } else {
                            b"Waveform"
                        }
                    }
                    1 => nth_packed_slice(TBASE_NAMES, st.cfg.scope_tbase.min(2)),
                    2 => nth_packed_slice(TRIG_NAMES, st.cfg.scope_trig.min(2)),
                    _ => nth_packed_slice(GAIN_NAMES, st.cfg.scope_gain.min(3)),
                };
                (nth_packed_slice(SCOPE_TITLES, idx), v)
            };
            api.draw_menu_item(y, title, val, 0xFF, flags);
        }
        idx += 1;
    }
    if count > 4 {
        let scroll_row = api.udivmod(sy.max(0) as u32, 13) as u16;
        api.draw_scrollbar(126, 9, 53, scroll_row, count as u16, 4);
    }
    0
}

krx_entry!(block_entry);
