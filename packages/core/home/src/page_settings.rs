//! Block 5: Full-Screen Native `Home Settings` Renderer & Sheet Actions.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, prop};
use shared::*;

const TITLES: &[u8] = b"\
Home Layout\0Grid Size\0Animation Style\0Page Transition\0Show Numbers\0Show Labels\0Live Badges\0Icon Breathing\0Reset Defaults\0";

fn handle_act(api: &KrxApiTable, st: &mut State) -> u32 {
    match st.set_sel {
        0 => api.show_sheet(
            MODAL_VIEW,
            b"Home Layout",
            VIEW_NAMES,
            st.cfg.view_mode.min(2),
            true,
        ),
        1 => api.show_sheet(
            MODAL_DENSITY,
            b"Grid Size",
            DENSITY_NAMES,
            st.cfg.grid_density.min(2),
            true,
        ),
        2 => api.show_sheet(
            MODAL_ANIM,
            b"Animation Style",
            ANIM_NAMES,
            st.cfg.anim_style.min(3),
            true,
        ),
        3 => api.show_sheet(
            MODAL_TRANS,
            b"Page Transition",
            TRANS_NAMES,
            st.cfg.page_trans.min(2),
            true,
        ),
        4 => {
            let v = u8::from(api.prop_get(prop::SHOW_NUMBERS) == 0);
            let _ = api.pref_set(prop::SHOW_NUMBERS, v);
        }
        5 => {
            let v = u8::from(api.prop_get(prop::SHOW_LABELS) == 0);
            let _ = api.pref_set(prop::SHOW_LABELS, v);
        }
        6 => {
            st.cfg.live_badges ^= 1;
            return 2;
        }
        7 => {
            st.cfg.icon_bob ^= 1;
            return 2;
        }
        8 => {
            api.show_toast(b"Defaults Restored", 900);
            return 3;
        }
        _ => {}
    }
    0
}

fn handle_sheet(api: &KrxApiTable, st: &mut State, tag: u8, sel: u8) -> u32 {
    match tag {
        MODAL_VIEW => {
            st.cfg.view_mode = sel.min(2);
            let _ = api.pref_set(prop::LAUNCHER_STYLE, st.cfg.view_mode);
        }
        MODAL_DENSITY => st.cfg.grid_density = sel.min(2),
        MODAL_ANIM => st.cfg.anim_style = sel.min(3),
        MODAL_TRANS => st.cfg.page_trans = sel.min(2),
        _ => return 0,
    }
    2
}

fn render_settings(api: &KrxApiTable, st: &State) {
    let sy = st.set_scroll_y;
    let show_nums = api.prop_get(prop::SHOW_NUMBERS) != 0;
    let show_labels = api.prop_get(prop::SHOW_LABELS) != 0;

    let mut idx = 0u8;
    while idx < SETTINGS_ITEMS {
        let y = 10 + (idx as i16) * 13 - sy;
        if y >= 9 && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            let val: &[u8] = match idx {
                0 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    nth_packed_slice(VIEW_NAMES, st.cfg.view_mode.min(2))
                }
                1 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    nth_packed_slice(DENSITY_NAMES, st.cfg.grid_density.min(2))
                }
                2 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    nth_packed_slice(ANIM_NAMES, st.cfg.anim_style.min(3))
                }
                3 => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    nth_packed_slice(TRANS_NAMES, st.cfg.page_trans.min(2))
                }
                4 => {
                    flags |= FLAG_TOGGLE | if show_nums { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                5 => {
                    flags |= FLAG_TOGGLE | if show_labels { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                6 => {
                    flags |= FLAG_TOGGLE
                        | if st.cfg.live_badges != 0 {
                            FLAG_TOGGLE_ON
                        } else {
                            0
                        };
                    b""
                }
                7 => {
                    flags |= FLAG_TOGGLE
                        | if st.cfg.icon_bob != 0 {
                            FLAG_TOGGLE_ON
                        } else {
                            0
                        };
                    b""
                }
                _ => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    b""
                }
            };
            api.draw_menu_item(y, nth_packed_slice(TITLES, idx), val, 0xFF, flags);
        }
        idx += 1;
    }
    let scroll_row = api.udivmod(sy.max(0) as u32, 13) as u16;
    api.draw_scrollbar(126, 9, 53, scroll_row, SETTINGS_ITEMS as u16, 4);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SET_ACT => handle_act(api, st),
        CMD_SET_SHEET => handle_sheet(
            api,
            st,
            ((cmd >> 8) & 0xFF) as u8,
            ((cmd >> 16) & 0xFF) as u8,
        ),
        CMD_SET_RENDER => {
            render_settings(api, st);
            0
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
