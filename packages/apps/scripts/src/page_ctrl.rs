//! P1 v2 Block 16 (`PAGE_CTRL`): Event Controller & Navigation (`<= 2,048 B`).
//!
//! Moved out of resident `main.rs` so `ScriptState` gets ~1.8 KiB more RAM inside the same
//! 4,096 B `root_max` window (4x source, 3x bytecode, 24 vars, 12 funcs, 24 gfx cmds, 32-item array).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KrxApiTable, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_SHEET_SELECTED, key, krx_entry, prop,
};
use shared::*;

#[inline(never)]
fn sync_scroll(api: &KrxApiTable, st: &mut ScriptState) {
    let tgt = if st.view == VIEW_LIST {
        let top = visible_top_idx(st);
        if st.layout_mode != 0 {
            ((top >> 1) as i16) * 22
        } else {
            (top as i16) * 11
        }
    } else {
        (st.perm_sel.saturating_sub(1).min(PERM_COUNT.saturating_sub(4)) as i16) * 11
    };
    st.target_y = tgt;
    if api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.cur_y = tgt;
    }
}

#[inline(always)]
fn wrap_step(cur: u8, d: i8, count: u8) -> u8 {
    if count <= 1 {
        return 0;
    }
    let mut next = (cur as i16) + (d as i16);
    if next < 0 {
        next += count as i16;
    } else if next >= count as i16 {
        next -= count as i16;
    }
    next as u8
}

#[inline(never)]
fn step_nav(api: &KrxApiTable, st: &mut ScriptState, d: i8) -> u32 {
    match st.view {
        VIEW_LIST => {
            if st.count == 0 {
                return 0;
            }
            st.sel = wrap_step(st.sel, d, st.count);
            let want_base = visible_top_idx(st);
            if want_base != st.win_base {
                st.win_base = want_base;
                st.sel_mask = 0;
                return ctrl_chain(PAGE_SCAN, 0, CTRL_ALSO_SYNC);
            }
            sync_scroll(api, st);
        }
        VIEW_EDIT => {
            st.edit_line = wrap_step(st.edit_line, d, st.edit_lines_total.max(1));
        }
        VIEW_PERMS => {
            st.perm_sel = wrap_step(st.perm_sel, d, PERM_COUNT);
            sync_scroll(api, st);
        }
        VIEW_RUN if st.gfx_mode == 0 => {
            let max_top = st.con_count.saturating_sub(6);
            st.con_top = ((st.con_top as i16) + (d as i16)).clamp(0, max_top as i16) as u8;
        }
        _ => {}
    }
    1
}

fn handle_event(api: &KrxApiTable, st: &mut ScriptState) -> u32 {
    let kind = st.ev_kind;
    let k = st.ev_key;
    let flags = st.ev_flags;
    let payload = st.ev_payload;

    if kind == KRX_EV_ENCODER {
        let d = if (payload as i32) < 0 { -1 } else { 1 };
        if st.view == VIEW_RUN && st.gfx_mode != 0 {
            st.last_key = if d < 0 { key::UP } else { key::DOWN };
            return 1;
        }
        return step_nav(api, st, d);
    }

    if kind == KRX_EV_MODAL {
        if k == MODAL_OPTS && flags == MODAL_RESULT_SHEET_SELECTED {
            return match payload as u8 {
                0 => CTRL_START,
                1 => {
                    st.view = VIEW_EDIT;
                    st.edit_sub = 0;
                    st.edit_col = 0;
                    st.hud_y = 0;
                    st.hud_target = 0;
                    st.hud_timer = 90;
                    set_title(api, b"Edit Script");
                    ctrl_chain(PAGE_SCAN, 1, 0)
                }
                2 => {
                    st.view = VIEW_PERMS;
                    st.perm_sel = 0;
                    set_title(api, b"Permissions");
                    ctrl_chain(PAGE_SCAN, 1, 0)
                }
                3 => ctrl_chain(PAGE_SCAN, 8, CTRL_ALSO_SYNC),
                4 => ctrl_chain(PAGE_SCAN, 5, 0),
                _ => 1,
            };
        }
        if (k == MODAL_EDIT_ACT || k == MODAL_EDIT_SNIP) && flags == MODAL_RESULT_SHEET_SELECTED {
            let pick = payload as u8;
            st.edit_key = pick;
            let pg = if k == MODAL_EDIT_SNIP { PAGE_TOOLBOX } else { PAGE_EDIT };
            let extra = if k == MODAL_EDIT_ACT && pick == 2 { CTRL_ALSO_START } else { 0 };
            return ctrl_chain(pg, 7, extra);
        }
        if k == MODAL_DEL && flags == MODAL_RESULT_CONFIRMED {
            return ctrl_chain(PAGE_SCAN, 4, CTRL_ALSO_SYNC);
        }
        return 0;
    }

    if kind != KRX_EV_KEY {
        return 0;
    }
    if payload == key::STATE_HELD {
        if (k == key::MENU || k == key::KEY5) && st.view == VIEW_LIST && st.m_down != 0 {
            st.m_down = 0;
            return ctrl_chain(PAGE_SCAN, 3, 0);
        }
        if st.view == VIEW_EDIT && st.edit_sub != 0 {
            st.edit_key = k;
            return ctrl_chain(PAGE_T9, 5, 0);
        }
        return 0;
    }
    if payload == key::STATE_RELEASED {
        st.held_dir = 0;
        if (k == key::MENU || k == key::KEY5) && st.m_down != 0 {
            st.m_down = 0;
            if st.view == VIEW_LIST {
                if st.count == 0 {
                    return ctrl_chain(PAGE_SCAN, 8, CTRL_ALSO_SYNC);
                } else if st.sel_mask != 0 {
                    st.sel_mask ^= 1u8 << (win_slot(st, st.sel) as u8);
                    return 1;
                }
                return CTRL_START;
            }
        }
        if k == key::EXIT {
            if st.exit_eaten != 0 {
                st.exit_eaten = 0;
                return 1;
            }
            if st.view == VIEW_EDIT && st.edit_sub != 0 {
                return ctrl_chain(PAGE_T9, 6, 0);
            }
            if st.view != VIEW_LIST {
                let save = st.view == VIEW_EDIT && st.src_dirty != 0;
                st.vm_state = VM_IDLE;
                st.gfx_mode = 0;
                st.gfx_cnt = 0;
                st.view = VIEW_LIST;
                set_title(api, b"Scripts");
                return if save { ctrl_chain(PAGE_EDIT, 0, 0) } else { 1 };
            }
            if st.sel_mask != 0 {
                st.sel_mask = 0;
                return 1;
            }
            return 0;
        }
        return 0;
    }
    if payload != key::STATE_PRESSED {
        return 0;
    }
    st.exit_eaten = 0;
    if st.view == VIEW_EDIT {
        st.edit_key = k;
        return ctrl_chain(PAGE_T9, 8, 0);
    }
    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
    let d: i8 = match k {
        key::UP => if flip { 1 } else { -1 },
        key::DOWN => if flip { -1 } else { 1 },
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => 0,
    };
    if st.view == VIEW_RUN {
        if st.vm_state == VM_ERR && st.err_line > 0 && k == key::MENU {
            st.edit_line = st.err_line - 1;
            st.view = VIEW_EDIT;
            set_title(api, b"Edit");
            return 1;
        }
        if st.wait_key != 0 && k != key::EXIT {
            st.wait_key = 0;
            let sp = st.sp as usize;
            if sp < MAX_STACK {
                unsafe { *st.stack.get_unchecked_mut(sp) = k as i32 };
                st.sp = (sp + 1) as u8;
            }
            return CTRL_STEP_VM;
        }
        if st.gfx_mode == 0 && d != 0 {
            st.held_dir = d;
            st.repeat_ms = 230;
            return step_nav(api, st, d);
        }
        if k != key::EXIT {
            st.last_key = k;
            return 1;
        }
        return 0;
    }
    if d != 0 {
        st.held_dir = d;
        st.repeat_ms = 230;
        return step_nav(api, st, d);
    }
    if st.view == VIEW_LIST {
        if k == key::STAR {
            st.layout_mode ^= 1;
            let want_base = visible_top_idx(st);
            if want_base != st.win_base {
                st.win_base = want_base;
                st.sel_mask = 0;
                return ctrl_chain(PAGE_SCAN, 0, CTRL_ALSO_SYNC);
            }
            sync_scroll(api, st);
            return 1;
        }
        if k == key::KEY0 && st.count > 0 {
            st.sel_mask ^= 1u8 << (win_slot(st, st.sel) as u8);
            return 1;
        }
        if k == key::MENU || k == key::KEY5 {
            st.m_down = 1;
            return 1;
        }
    }
    if st.view == VIEW_PERMS && (k == key::MENU || k == key::KEY5) {
        return ctrl_chain(PAGE_EDIT, 1, 0);
    }
    0
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    if cmd == 1 {
        sync_scroll(api, st);
        return 1;
    }
    if cmd == 2 {
        return step_nav(api, st, st.held_dir);
    }
    handle_event(api, st)
}

krx_entry!(page_entry);
