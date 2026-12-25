//! Block 9: Categorized Settings Actions (Hub, Radio & Tuning, Display & Ghosting).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn sheet(api: &KrxApiTable, tag: u8, title: &[u8], opts: &[u8], cur: u8) {
    api.show_sheet(tag, title, opts, cur, true);
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match st.set_cat {
        CAT_HUB => match st.set_sel {
            0..=3 => {
                st.set_cat = st.set_sel + 1;
                st.set_sel = 0;
                st.set_scroll_y = 0;
                st.set_target_y = 0;
            }
            4 => {
                api.show_toast(b"Settings Saved", 800);
                return 2;
            }
            _ => {
                api.show_toast(b"Defaults Restored", 900);
                return 3;
            }
        },
        CAT_RADIO => match st.set_sel {
            0 => sheet(
                api,
                MODAL_SPAN,
                b"Frequency Span",
                SPAN_NAMES,
                st.cfg.span_idx.min(6),
            ),
            1 => sheet(
                api,
                MODAL_BW,
                b"Channel Bandwidth",
                BW_NAMES,
                st.cfg.bw_idx.min(3),
            ),
            2 => sheet(
                api,
                MODAL_MOD,
                b"Modulation",
                MOD_NAMES,
                st.cfg.mod_mode.min(2),
            ),
            3 => {
                st.cfg.agc_on ^= 1;
                return 2;
            }
            4 => sheet(
                api,
                MODAL_SWEEP_SPD,
                b"Sweep Speed",
                SWEEP_SPD_NAMES,
                st.cfg.sweep_spd.min(3),
            ),
            5 => sheet(api, MODAL_BAND, b"Band Preset", BAND_NAMES, 0),
            6 => {
                let khz = api.udivmod(st.center_hz, 1_000) as i32;
                api.prompt_number(
                    MODAL_FREQ,
                    b"Center Freq",
                    b"kHz",
                    khz,
                    18_000,
                    1_299_000,
                    25,
                    0,
                );
            }
            _ => {
                api.show_toast(b"Use Key 1 in RX", 900);
            }
        },
        _ => match st.set_sel {
            0 => sheet(
                api,
                MODAL_VIEW,
                b"Active View",
                VIEW_NAMES,
                st.cfg.view_mode.min(3),
            ),
            1 => sheet(
                api,
                MODAL_SPLIT,
                b"Split Ratio",
                SPLIT_NAMES,
                st.cfg.split_ratio.min(4),
            ),
            2 => sheet(
                api,
                MODAL_REFRESH,
                b"LCD Refresh",
                REFRESH_NAMES,
                st.cfg.lcd_refresh.min(3),
            ),
            3 => sheet(
                api,
                MODAL_DITHER,
                b"Dither Engine",
                DITHER_NAMES,
                st.cfg.dither_mode.min(4),
            ),
            4 => sheet(
                api,
                MODAL_STYLE,
                b"Trace Style",
                STYLE_NAMES,
                st.cfg.trace_style.min(3),
            ),
            5 => sheet(
                api,
                MODAL_CURSOR,
                b"Cursor Style",
                CURSOR_NAMES,
                st.cfg.cursor_style.min(3),
            ),
            6 => sheet(
                api,
                MODAL_WF_GAMMA,
                b"Waterfall Gamma",
                WF_GAMMA_NAMES,
                st.cfg.wf_gamma.min(3),
            ),
            7 => sheet(
                api,
                MODAL_WF_SPD,
                b"Waterfall Speed",
                WF_SPD_NAMES,
                st.cfg.wf_div.min(3),
            ),
            8 => {
                st.cfg.wf_up ^= 1;
                return 2;
            }
            _ => sheet(
                api,
                MODAL_FOOTER,
                b"Bottom Bar",
                FOOTER_NAMES,
                st.cfg.show_scale.min(2),
            ),
        },
    }
    0
}

krx_entry!(block_entry);
