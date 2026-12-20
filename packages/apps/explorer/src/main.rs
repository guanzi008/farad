//! Farad File Explorer (`/apps/explorer.pkg`, P1 v2 Paged).
//!
//! Full hierarchical KernFS browser starting at `/`: enter folders with `M`, go up
//! with `EXIT`, inspect any file with a built-in scrollable Hex & Text/ASCII viewer,
//! launch `.pkg`/`.mod` packages, copy small files to `/user/`, and safely delete files.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_SHEET_SELECTED, Op, key, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        let _ = f(cmd, api, st as *const ());
    }
}

fn update_dir_title(api: &KrxApiTable, st: &State) {
    if st.cur_dir_len == 0 {
        set_title(api, b"Files /");
    } else {
        set_title(api, subslice(&st.cur_dir, 0, st.cur_dir_len as usize));
    }
}

fn ensure_window(api: &KrxApiTable, st: &mut State) {
    if st.cur_dir_len == 0 || st.total_count == 0 {
        return;
    }
    let vis_end = st.top.saturating_add(WINDOW_ROWS as u16).min(st.total_count);
    let win_end = st.win_start.saturating_add(st.win_len as u16);
    if st.top < st.win_start || vis_end > win_end {
        call_block(api, 0, CMD_REWINDOW, st as *const State);
    }
}

fn sync_scroll(api: &KrxApiTable, st: &mut State, anim: bool) {
    if st.total_count == 0 {
        st.sel = 0;
        st.top = 0;
        st.cur_y = 0;
        st.target_y = 0;
        return;
    }
    if st.sel >= st.total_count {
        st.sel = st.total_count - 1;
    }
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + WINDOW_ROWS as u16 {
        st.top = st.sel - (WINDOW_ROWS as u16 - 1);
    }
    ensure_window(api, st);
    st.target_y = (st.top as i32) * (ROW_STEP_Y as i32);
    let jump = (st.target_y - st.cur_y).abs();
    if !anim || jump > 64 || api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.cur_y = st.target_y;
    }
}

fn step_list(api: &KrxApiTable, st: &mut State, dir: i8) {
    if st.total_count == 0 {
        return;
    }
    st.sel = if dir < 0 {
        if st.sel == 0 { st.total_count - 1 } else { st.sel - 1 }
    } else if st.sel + 1 >= st.total_count {
        0
    } else {
        st.sel + 1
    };
    sync_scroll(api, st, true);
}

fn step_preview(api: &KrxApiTable, st: &mut State, dir: i8) {
    let step: u32 = if st.preview_mode == 0 { 30 } else { 140 };
    if dir < 0 {
        st.preview_off = st.preview_off.saturating_sub(step);
    } else if st.preview_off + step < st.detail_size {
        st.preview_off += step;
    }
    call_block(api, 3, CMD_LOAD_DETAIL, st as *const State);
}

fn nav_dir(k: u8, flip: bool) -> i8 {
    if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else if k == key::KEY2 {
        -1
    } else if k == key::KEY8 {
        1
    } else {
        0
    }
}

#[inline(never)]
fn scan_current_dir(api: &KrxApiTable, st: &mut State) {
    call_block(api, 0, CMD_SCAN_DIR, st as *const State);
    update_dir_title(api, st);
}

#[inline(never)]
fn enter_dir(api: &KrxApiTable, st: &mut State, name: &[u8]) {
    let mut p = st.cur_dir_len as usize;
    if p + 1 + name.len() <= st.cur_dir.len() {
        set_byte(&mut st.cur_dir, p, b'/');
        p = copy_bytes(&mut st.cur_dir, p + 1, name);
        st.cur_dir_len = p as u8;
        scan_current_dir(api, st);
    }
}

#[inline(never)]
fn go_up_dir(api: &KrxApiTable, st: &mut State) -> bool {
    if st.cur_dir_len == 0 {
        return false;
    }
    let mut i = (st.cur_dir_len as usize).saturating_sub(1);
    while i > 0 && byte_at(&st.cur_dir, i) != b'/' {
        i -= 1;
    }
    st.cur_dir_len = i as u8;
    scan_current_dir(api, st);
    true
}

#[inline(never)]
fn open_selected(api: &KrxApiTable, st: &mut State) {
    if st.total_count == 0 {
        return;
    }
    ensure_window(api, st);
    let Some(ent_ref) = st.entry_at(st.sel) else {
        return;
    };
    let ent = *ent_ref;
    if ent.is_dir != 0 {
        enter_dir(api, st, cstr(&ent.name));
        return;
    }
    st.preview_off = 0;
    st.preview_mode = 0;
    call_block(api, 3, CMD_LOAD_DETAIL, st as *const State);
    if st.preview_mode == 255 {
        return;
    }
    st.view = 1;
    set_title(api, cstr(&ent.name));
}

#[inline(never)]
fn toast(api: &KrxApiTable, s: &[u8]) {
    api.show_toast(s, 900);
}

#[inline(never)]
fn handle_action_pick(api: &KrxApiTable, st: &mut State, pick: u8) {
    let path = subslice(&st.cur_path, 0, st.cur_path_len as usize);
    let is_app = ends_with_ci(path, b".pkg") || ends_with_ci(path, b".mod");
    match pick {
        0 => {
            if is_app {
                if !api.launch_pkg(path) {
                    toast(api, b"Launch failed");
                }
            } else {
                open_selected(api, st);
            }
        }
        1 => {
            if is_app {
                open_selected(api, st);
            } else {
                call_block(api, 3, CMD_OPEN_HEX, st as *const State);
            }
        }
        2 => {
            call_block(api, 4, CMD_COPY_USER, st as *const State);
        }
        3 => {
            call_block(api, 4, CMD_PROMPT_DEL, st as *const State);
        }
        4 => {
            st.view = 0;
            scan_current_dir(api, st);
            toast(api, b"Refreshed");
        }
        _ => {}
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        let mut redraw = false;
        let d = st.target_y - st.cur_y;
        if d != 0 {
            st.cur_y += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
            redraw = true;
        } else if st.view == 0 && st.scan_pos != SCAN_DONE {
            call_block(api, 0, CMD_SCAN_STEP, st as *const State);
            redraw = true;
        }
        if st.held_key != 0 && st.view == 0 {
            let dt = (ev.payload as u16).max(16);
            if st.repeat_ms > dt {
                st.repeat_ms -= dt;
            } else {
                let dir = nav_dir(st.held_key - 1, api.prop_get(prop::NAV_LAYOUT) != 0);
                if dir != 0 {
                    step_list(api, st, dir);
                    redraw = true;
                }
                let ms = 30u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 28;
                st.repeat_steps = st.repeat_steps.saturating_add(1);
                st.repeat_ms = if st.repeat_steps >= 4 {
                    (ms >> 1).max(20)
                } else {
                    ms
                };
            }
        }
        return u32::from(redraw);
    }
    if ev.kind == KRX_EV_ENCODER {
        let dir = if (ev.payload as i32) < 0 { -1 } else { 1 };
        if st.view == 0 {
            step_list(api, st, dir);
        } else {
            step_preview(api, st, dir);
        }
        return 1;
    }
    if ev.kind == KRX_EV_MODAL {
        if ev.key == MODAL_ACTIONS && ev.flags == MODAL_RESULT_SHEET_SELECTED {
            handle_action_pick(api, st, ev.payload as u8);
            return 1;
        }
        if ev.key == MODAL_DEL && ev.flags == MODAL_RESULT_CONFIRMED {
            let path = subslice(&st.cur_path, 0, st.cur_path_len as usize);
            let ok = api.remove_file(path);
            st.view = 0;
            scan_current_dir(api, st);
            toast(api, if ok { b"File deleted" } else { b"Delete failed" });
            return 1;
        }
        return 0;
    }
    if ev.kind == KRX_EV_KEY {
        if ev.payload == key::STATE_RELEASED {
            st.held_key = 0;
            if ev.key == key::EXIT {
                if st.view == 1 {
                    st.view = 0;
                    update_dir_title(api, st);
                    return 1;
                }
                if go_up_dir(api, st) {
                    return 1;
                }
                return 0;
            }
            return 0;
        }
        if ev.payload != key::STATE_PRESSED {
            return 0;
        }
        let k = ev.key;
        let dir = nav_dir(k, api.prop_get(prop::NAV_LAYOUT) != 0);
        if st.view == 0 {
            if dir != 0 {
                st.held_key = k.wrapping_add(1);
                st.repeat_steps = 0;
                st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
                step_list(api, st, dir);
                return 1;
            }
            if k == key::STAR {
                if st.cur_dir_len == 0 {
                    scan_current_dir(api, st);
                    toast(api, b"Folders rescanned");
                } else if st.total_count > 0 {
                    ensure_window(api, st);
                    let is_dir = st.entry_at(st.sel).map_or(0, |e| e.is_dir);
                    if is_dir != 0 {
                        open_selected(api, st);
                    } else {
                        call_block(api, 4, CMD_OPEN_SHEET, st as *const State);
                    }
                }
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                open_selected(api, st);
                return 1;
            }
        } else {
            if dir != 0 {
                step_preview(api, st, dir);
                return 1;
            }
            if k == key::STAR {
                st.preview_mode ^= 1;
                st.preview_off = 0;
                call_block(api, 3, CMD_LOAD_DETAIL, st as *const State);
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                call_block(api, 4, CMD_OPEN_SHEET, st as *const State);
                return 1;
            }
        }
    }
    0
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    if op == KRX_OP_START {
        fill_bytes(
            unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut State as *mut u8,
                    core::mem::size_of::<State>(),
                )
            },
            0,
        );
        call_block(api, 3, CMD_INIT_PICKER, st as *const State);
        scan_current_dir(api, st);
        return 1;
    }
    if op == KRX_OP_EVENT {
        return if param.is_null() {
            0
        } else {
            on_event(api, st, unsafe { &*(param as *const KrxEvent) })
        };
    }
    if op == KRX_OP_RENDER {
        api.clear();
        if st.view == 0 {
            call_block(api, 1, CMD_RENDER_LIST, st as *const State);
        } else {
            call_block(api, 2, CMD_RENDER_DETAIL, st as *const State);
        }
        return 1;
    }
    if op == KRX_OP_EXIT {
        return 1;
    }
    0
}

krx_entry!(app_entry);
