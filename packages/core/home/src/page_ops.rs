//! Block 6: Key, Encoder, Launch & Status Bar Operations for Home Shell.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry, prop};
use shared::*;

fn step(st: &mut State, delta: i16) -> u32 {
    let total = total_len(st) as i16;
    if total == 0 {
        return 1;
    }
    let d = st.cfg.grid_density;
    let old_page = grid_page_of(st.sel, d);
    let mut next = (st.sel as i16) + delta;
    while next < 0 {
        next += total;
    }
    while next >= total {
        next -= total;
    }
    st.sel = next as u16;
    let new_page = grid_page_of(st.sel, d);
    let anim = effective_anim(st);
    let mut flags = 1u32;
    if anim != 0 {
        if st.active_view == VIEW_GRID && new_page != old_page {
            if st.cfg.page_trans == 0 {
                st.page_slide_q4 = if delta > 0 { 96 << 4 } else { -(96 << 4) };
            } else if st.cfg.page_trans == 1 {
                st.intro_prog = 0;
            }
            let (gx, gy, gw) = grid_tile_rect(st, st.sel);
            st.sel_x_q4 = gx << 4;
            st.sel_y_q4 = gy << 4;
            st.sel_w_q4 = gw << 4;
        } else if st.active_view == VIEW_CARDS {
            st.page_slide_q4 = if delta > 0 { 64 << 4 } else { -(64 << 4) };
        }
    } else {
        flags |= 8;
    }
    st.last_page = new_page;
    flags
}

fn step_drawer(st: &mut State, delta: i8) {
    let n = (BASE_DRAWER_ITEMS + st.quick_hook_cnt) as i8;
    let mut next = (st.drawer_sel as i8) + delta;
    if next < 0 {
        next = n - 1;
    } else if next >= n {
        next = 0;
    }
    st.drawer_sel = next as u8;
    if st.drawer_sel < st.drawer_top {
        st.drawer_top = st.drawer_sel;
    } else if st.drawer_sel >= st.drawer_top + 4 {
        st.drawer_top = st.drawer_sel - 3;
    }
}

fn step_settings(st: &mut State, delta: i8) {
    let n = SETTINGS_ITEMS as i8;
    let mut next = (st.set_sel as i8) + delta;
    if next < 0 {
        next = n - 1;
    } else if next >= n {
        next = 0;
    }
    st.set_sel = next as u8;
    let row_y = 10 + (st.set_sel as i16) * 13;
    if row_y - st.set_target_y < 10 {
        st.set_target_y = row_y - 10;
    } else if row_y + 13 - st.set_target_y > 62 {
        st.set_target_y = row_y + 13 - 62;
    }
    let max_y = (SETTINGS_ITEMS as i16 * 13 - 52).max(0);
    st.set_target_y = st.set_target_y.clamp(0, max_y);
    if effective_anim(st) == 0 {
        st.set_scroll_y = st.set_target_y;
    }
}

fn launch_selected(api: &KrxApiTable, st: &State, idx: u16) {
    let total = total_len(st);
    if idx == 0 {
        api.launch_pkg(b"/apps/vfo.pkg");
    } else if idx == 1 {
        api.launch_pkg(b"/apps/settings.pkg");
    } else if idx + 1 == total {
        let _ = api.prop_set(prop::FLASHLIGHT, 2);
    } else {
        let app_i = idx - 2;
        if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
            let fnm = cstr(&st.items[(app_i - st.win_start) as usize].file);
            let mut pbuf = [0u8; 32];
            let p = copy_bytes(&mut pbuf, 0, b"/apps/");
            let end = copy_bytes(&mut pbuf, p, fnm);
            api.launch_pkg(subslice(&pbuf, 0, end));
        }
    }
}

fn on_key(api: &KrxApiTable, st: &mut State, k: u8, state: u32) -> u32 {
    if st.active_view == VIEW_SETTINGS {
        if state != key::STATE_PRESSED {
            return u32::from(k == key::EXIT);
        }
        return match k {
            key::EXIT => {
                if st.launched_from_hook != 0 {
                    0
                } else {
                    st.active_view = st.prev_view.min(VIEW_CARDS);
                    1 | 8
                }
            }
            key::UP | key::KEY2 => {
                step_settings(st, -1);
                1
            }
            key::DOWN | key::KEY8 => {
                step_settings(st, 1);
                1
            }
            key::MENU | key::KEY5 | key::KEY6 | key::KEY4 => 1 | 2,
            _ => 0,
        };
    }

    if st.drawer_open != 0 {
        if state != key::STATE_PRESSED {
            return u32::from(k == key::EXIT);
        }
        return match k {
            key::EXIT | key::HASH | key::F => {
                st.drawer_open = 0;
                1
            }
            key::UP | key::KEY2 => {
                step_drawer(st, -1);
                1
            }
            key::DOWN | key::KEY8 => {
                step_drawer(st, 1);
                1
            }
            key::MENU | key::KEY5 | key::KEY6 | key::KEY4 => {
                let dir: u32 = if k == key::KEY4 { 2 } else { 1 };
                1 | 4 | (dir << 8)
            }
            _ => 0,
        };
    }

    if state == key::STATE_RELEASED {
        if st.pressed != 0 && (k == key::MENU || k == key::KEY5) {
            st.pressed = 0;
            launch_selected(api, st, st.sel);
            return 1;
        }
        return u32::from(k == key::EXIT);
    }
    if state == key::STATE_HELD && (k == key::MENU || k == key::KEY5) {
        st.pressed = 0;
        let total = total_len(st);
        let dir_off = if st.sel == 0 {
            st.vfo_dir_off
        } else if st.sel == 1 {
            st.settings_dir_off
        } else if st.sel + 1 < total {
            let app_i = st.sel - 2;
            if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
                st.items[(app_i - st.win_start) as usize].dir_off
            } else {
                u16::MAX
            }
        } else {
            u16::MAX
        };
        if dir_off != u16::MAX {
            api.launch_pkg_arg(b"/apps/pkgman.mod", (dir_off as usize) | 0x8000_0000);
        } else {
            api.show_toast(b"Built-in OS App", 1200);
        }
        return 1;
    }
    if state != key::STATE_PRESSED {
        return u32::from(k == key::EXIT);
    }
    st.pressed = 0;
    let cols = grid_cols(st.cfg.grid_density) as i16;
    let per = cols << 1;
    match k {
        key::UP => step(
            st,
            if st.active_view == VIEW_GRID && st.nav_layout != 0 {
                -cols
            } else {
                -1
            },
        ),
        key::DOWN => step(
            st,
            if st.active_view == VIEW_GRID && st.nav_layout != 0 {
                cols
            } else {
                1
            },
        ),
        key::KEY2 => step(
            st,
            if st.active_view == VIEW_GRID {
                -cols
            } else {
                -1
            },
        ),
        key::KEY8 => step(st, if st.active_view == VIEW_GRID { cols } else { 1 }),
        key::KEY4 => step(st, -1),
        key::KEY6 => step(st, 1),
        key::KEY7 => step(
            st,
            if st.active_view == VIEW_GRID {
                -per
            } else {
                -4
            },
        ),
        key::KEY9 => step(st, if st.active_view == VIEW_GRID { per } else { 4 }),
        key::EXIT => {
            if st.sel != 0 {
                st.sel = 0;
                if effective_anim(st) == 0 { 1 | 8 } else { 1 }
            } else {
                // Consume EXIT at Home root so we never fall back to the lean failsafe shell
                1
            }
        }
        key::MENU | key::KEY5 => {
            st.pressed = 1;
            1
        }
        key::STAR => {
            st.active_view = if st.active_view >= VIEW_CARDS {
                VIEW_GRID
            } else {
                st.active_view + 1
            };
            st.cfg.view_mode = st.active_view;
            let _ = api.pref_set(prop::LAUNCHER_STYLE, st.active_view);
            st.intro_prog = if effective_anim(st) != 0 { 0 } else { 16 };
            1 | 8
        }
        key::HASH | key::F => {
            st.drawer_open = 1;
            if effective_anim(st) == 0 {
                st.drawer_y_q4 = DRAWER_OPEN_Y;
            }
            1
        }
        key::KEY0 => {
            let _ = api.prop_set(prop::FLASHLIGHT, 2);
            1
        }
        _ => 0,
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_OPS_KEY => on_key(api, st, ((cmd >> 8) & 0xFF) as u8, (cmd >> 16) & 0xFF),
        CMD_OPS_ENC => {
            let raw = ((cmd >> 8) & 0xFF) as u8 as i8 as i16;
            if st.active_view == VIEW_SETTINGS {
                step_settings(st, if raw > 0 { 1 } else { -1 });
            } else if st.drawer_open != 0 {
                step_drawer(st, if raw > 0 { 1 } else { -1 });
            } else {
                let dt = st.tick.wrapping_sub(st.enc_last_tick);
                st.enc_last_tick = st.tick;
                st.enc_streak = if dt <= 4 {
                    st.enc_streak.saturating_add(1).min(6)
                } else {
                    0
                };
                let mul = if st.enc_streak >= 4 && st.active_view != VIEW_CARDS {
                    2
                } else {
                    1
                };
                let _ = step(st, (raw * mul).clamp(-6, 6));
            }
            1
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
