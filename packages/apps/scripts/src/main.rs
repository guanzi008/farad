//! `scripts.pkg` — Sandboxed Bytecode Script Runner, Compiler, Console & Editor (`P1 v2`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_SHEET_SELECTED, key, krx_entry, prop,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<ScriptState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn run_pg(api: &KrxApiTable, st: &mut ScriptState, pg: u8, cmd: u8) -> u32 {
    call_paged(api, pg, st, cmd)
}

#[inline(never)]
fn ease(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

#[inline(never)]
fn sync_scroll(api: &KrxApiTable, st: &mut ScriptState) {
    let step: i16 = if st.layout_mode != 0 { 22 } else { 11 };
    let idx = if st.layout_mode != 0 { (st.sel >> 1) as i16 } else { st.sel as i16 };
    let rows = if st.layout_mode != 0 { ((st.count + 1) >> 1) as i16 } else { st.count as i16 };
    let ideal = idx * step + (step >> 1) - 22;
    let max_s = (rows * step - 44).max(0);
    st.target_y = ideal.clamp(0, max_s);
    if api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.cur_y = st.target_y;
    }
}

#[inline(never)]
fn step_vm_loop(api: &KrxApiTable, st: &mut ScriptState) -> u32 {
    let mut guard = 64u8;
    let mut dirty = 0u32;
    while guard > 0 {
        guard -= 1;
        let r = run_pg(api, st, PAGE_VM, 0);
        if r >= 2 {
            dirty = 1;
            let _ = run_pg(api, st, if r == 2 { PAGE_BI } else { PAGE_BI2 }, 0);
        } else {
            return dirty | r;
        }
    }
    1
}

#[inline(never)]
fn start_script(api: &KrxApiTable, st: &mut ScriptState) {
    if run_pg(api, st, PAGE_SCAN, 1) == 0 {
        return;
    }
    unsafe {
        core::ptr::write_volatile(&mut st.view, VIEW_RUN);
        core::ptr::write_volatile(&mut st.last_key, 0);
        core::ptr::write_volatile(&mut st.var_count, 0);
        core::ptr::write_volatile(&mut st.func_count, 0);
        core::ptr::write_volatile(&mut st.call_depth, 0);
        core::ptr::write_volatile(&mut st.pc, 0);
        core::ptr::write_volatile(&mut st.sp, 0);
        core::ptr::write_volatile(&mut st.wait_ms, 0);
        core::ptr::write_volatile(&mut st.wait_key, 0);
        core::ptr::write_volatile(&mut st.gfx_mode, 0);
        core::ptr::write_volatile(&mut st.gfx_cnt, 0);
        core::ptr::write_volatile(&mut st.con_count, 0);
        core::ptr::write_volatile(&mut st.con_top, 0);
        core::ptr::write_volatile(&mut st.code_len, 0);
        core::ptr::write_volatile(&mut st.str_len, 0);
        core::ptr::write_volatile(&mut st.cmp_pos, 0);
        core::ptr::write_volatile(&mut st.cmp_err, 0);
        core::ptr::write_volatile(&mut st.err_line, 0);
        core::ptr::write_volatile(&mut st.cmp_phase, CMP_STMT);
        core::ptr::write_volatile(&mut st.cmp_resume, RES_NONE);
        core::ptr::write_volatile(&mut st.cf_sp, 0);
    }
    let mut guard = 256u16;
    while st.cmp_err == 0 && st.cmp_phase != CMP_DONE && guard > 0 {
        guard -= 1;
        let pg = match st.cmp_phase {
            CMP_STMT => PAGE_COMPILE,
            CMP_BLOCK => PAGE_BLOCK,
            _ => PAGE_EXPR,
        };
        let _ = run_pg(api, st, pg, 0);
    }
    let idx = win_slot(st, st.sel);
    let nm = unsafe { st.names.get_unchecked(idx) };
    set_title(api, subslice(nm, 0, cstr_len(nm).min(15)));
    if st.vm_state == VM_RUNNING {
        let _ = step_vm_loop(api, st);
    }
}

#[inline(never)]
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
fn step_nav(api: &KrxApiTable, st: &mut ScriptState, d: i8) {
    match st.view {
        VIEW_LIST => {
            if st.count == 0 {
                return;
            }
            st.sel = wrap_step(st.sel, d, st.count);
            if st.sel.wrapping_sub(st.win_base) >= WIN_SCRIPTS as u8 {
                let _ = run_pg(api, st, PAGE_SCAN, 0);
            }
            sync_scroll(api, st);
        }
        VIEW_EDIT => {
            st.edit_line = wrap_step(st.edit_line, d, st.edit_lines_total.max(1));
        }
        VIEW_PERMS => {
            st.perm_sel = wrap_step(st.perm_sel, d, PERM_COUNT);
        }
        VIEW_RUN if st.gfx_mode == 0 => {
            let max_top = st.con_count.saturating_sub(6);
            st.con_top = ((st.con_top as i16) + (d as i16)).clamp(0, max_top as i16) as u8;
        }
        _ => {}
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut ScriptState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        st.tick_ctr = st.tick_ctr.wrapping_add(1);
        let dt = (ev.payload as u16).max(16);
        if st.held_dir != 0 && st.view != VIEW_RUN {
            let dt8 = (dt as u8).min(60);
            if st.repeat_ms > dt8 {
                st.repeat_ms -= dt8;
            } else {
                step_nav(api, st, st.held_dir);
                st.repeat_ms = if api.prop_get(prop::FAST_SCROLL) != 0 { 45 } else { 95 };
                return 1;
            }
        }
        if st.view == VIEW_LIST {
            if st.scanned < 2 {
                st.scanned += 1;
                if st.scanned == 2 {
                    let _ = run_pg(api, st, PAGE_SCAN, 0);
                    sync_scroll(api, st);
                    return 1;
                }
            }
            return u32::from(ease(&mut st.cur_y, st.target_y));
        }
        if st.view == VIEW_EDIT {
            return run_pg(api, st, PAGE_T9, 9);
        }
        if st.view == VIEW_RUN && st.vm_state == VM_RUNNING {
            if st.wait_key != 0 {
                return 0;
            }
            if st.wait_ms > dt {
                st.wait_ms -= dt;
                return 0;
            }
            st.wait_ms = 0;
            return step_vm_loop(api, st);
        }
        return 0;
    }
    if ev.kind == KRX_EV_ENCODER {
        let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
        if st.view == VIEW_RUN && st.gfx_mode != 0 {
            st.last_key = if d < 0 { key::UP } else { key::DOWN };
        } else {
            step_nav(api, st, d);
        }
        return 1;
    }
    if ev.kind == KRX_EV_MODAL {
        if ev.key == MODAL_OPTS && ev.flags == MODAL_RESULT_SHEET_SELECTED {
            match ev.payload as u8 {
                0 => start_script(api, st),
                1 => {
                    if run_pg(api, st, PAGE_SCAN, 1) != 0 {
                        st.view = VIEW_EDIT;
                        st.edit_sub = 0;
                        st.edit_col = 0;
                        st.hud_y = 0;
                        st.hud_target = 0;
                        st.hud_timer = 90;
                        set_title(api, b"Edit Script");
                    }
                }
                2 => {
                    if run_pg(api, st, PAGE_SCAN, 1) != 0 {
                        st.view = VIEW_PERMS;
                        st.perm_sel = 0;
                        set_title(api, b"Permissions");
                    }
                }
                3 => {
                    let _ = run_pg(api, st, PAGE_SCAN, 8);
                    sync_scroll(api, st);
                }
                4 => api.show_confirm(MODAL_DEL, b"Delete", b"Delete this script?", b"Delete", b"Cancel", 0),
                _ => {}
            }
            return 1;
        }
        if (ev.key == MODAL_EDIT_ACT || ev.key == MODAL_EDIT_SNIP)
            && ev.flags == MODAL_RESULT_SHEET_SELECTED
        {
            let pick = ev.payload as u8;
            st.edit_key = pick;
            let pg = if ev.key == MODAL_EDIT_SNIP { PAGE_TOOLBOX } else { PAGE_EDIT };
            let _ = run_pg(api, st, pg, 7);
            if ev.key == MODAL_EDIT_ACT && pick == 2 {
                start_script(api, st);
            }
            return 1;
        }
        if ev.key == MODAL_DEL && ev.flags == MODAL_RESULT_CONFIRMED {
            let _ = run_pg(api, st, PAGE_SCAN, 4);
            sync_scroll(api, st);
            return 1;
        }
        return 0;
    }
    if ev.kind != KRX_EV_KEY {
        return 0;
    }
    let k = ev.key;
    if ev.payload == key::STATE_HELD {
        if (k == key::MENU || k == key::KEY5) && st.view == VIEW_LIST && st.m_down != 0 {
            st.m_down = 0;
            let _ = run_pg(api, st, PAGE_SCAN, 3);
            return 1;
        }
        if st.view == VIEW_EDIT && st.edit_sub != 0 {
            // Held keys (incl. hold-EXIT to leave line-edit) are resolved by the T9 page.
            st.edit_key = k;
            return run_pg(api, st, PAGE_T9, 5);
        }
        return 0;
    }
    if ev.payload == key::STATE_RELEASED {
        st.held_dir = 0;
        if (k == key::MENU || k == key::KEY5) && st.m_down != 0 {
            st.m_down = 0;
            if st.view == VIEW_LIST {
                if st.count == 0 {
                    let _ = run_pg(api, st, PAGE_SCAN, 8);
                } else if st.sel_mask != 0 {
                    st.sel_mask ^= 1u8 << (win_slot(st, st.sel) as u8);
                } else {
                    start_script(api, st);
                }
                return 1;
            }
        }
        if k == key::EXIT {
            if st.exit_eaten != 0 {
                // Trailing release of the hold that already left line-edit mode.
                st.exit_eaten = 0;
                return 1;
            }
            if st.view == VIEW_EDIT && st.edit_sub != 0 {
                let _ = run_pg(api, st, PAGE_T9, 6);
                return 1;
            }
            if st.view != VIEW_LIST {
                if st.view == VIEW_EDIT && st.src_dirty != 0 {
                    let _ = run_pg(api, st, PAGE_EDIT, 0);
                }
                st.vm_state = VM_IDLE;
                st.gfx_mode = 0;
                st.gfx_cnt = 0;
                st.view = VIEW_LIST;
                set_title(api, b"Scripts");
                return 1;
            }
            if st.sel_mask != 0 {
                st.sel_mask = 0;
                return 1;
            }
            return 0;
        }
        return 0;
    }
    if ev.payload != key::STATE_PRESSED {
        return 0;
    }
    st.exit_eaten = 0;
    if st.view == VIEW_EDIT {
        st.edit_key = k;
        return run_pg(api, st, PAGE_T9, 8);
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
            return step_vm_loop(api, st);
        }
        if st.gfx_mode == 0 && d != 0 {
            st.held_dir = d;
            st.repeat_ms = 230;
            step_nav(api, st, d);
            return 1;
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
        step_nav(api, st, d);
        return 1;
    }
    if st.view == VIEW_LIST {
        if k == key::STAR {
            st.layout_mode ^= 1;
            sync_scroll(api, st);
            return 1;
        }
        if k == key::KEY0 && st.count > 0 {
            st.sel_mask ^= 1u8 << (st.sel & 7);
            return 1;
        }
        if k == key::MENU || k == key::KEY5 {
            st.m_down = 1;
            return 1;
        }
    }
    if st.view == VIEW_PERMS && (k == key::MENU || k == key::KEY5) {
        let _ = run_pg(api, st, PAGE_EDIT, 1);
        return 1;
    }
    0
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let p = st as *mut ScriptState as *mut u8;
            let mut zi = 0usize;
            while zi < core::mem::size_of::<ScriptState>() {
                unsafe { core::ptr::write_volatile(p.add(zi), 0) };
                zi += 1;
            }
            st.rng_state = 0x5A17_C0DE;
            set_title(api, b"Scripts");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                0
            } else {
                on_event(api, st, unsafe { &*(param as *const KrxEvent) })
            }
        }
        KRX_OP_RENDER => {
            if st.view == VIEW_RUN && st.gfx_mode != 0 {
                let _ = run_pg(api, st, PAGE_GFX, 0);
            } else {
                api.clear();
                let (pg, cmd) = if st.view == VIEW_RUN {
                    (PAGE_DBG, 0)
                } else if st.view == VIEW_EDIT {
                    (PAGE_CON_UI, 0)
                } else {
                    (PAGE_UI, 0)
                };
                let _ = run_pg(api, st, pg, cmd);
            }
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
