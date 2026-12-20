//! Farad Scripting Engine (`scripts.pkg`, `P1 v2` Demand-Paged App — `0 B` Resident Flash).
//!
//! Ultra-lean resident trampoline (~700 B code) giving `ScriptState` ~3.3 KiB of arena RAM
//! inside the exact same 4,096 B `root_max`: 1 KiB source, 640 B bytecode, 24 vars, 12 funcs,
//! 24 GFX cmds, 32-element dynamic array, 96-builtin Lua stdlib, and zero nested `call_paged`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, krx_entry,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<ScriptState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn run_pg(api: &KrxApiTable, st: &mut ScriptState, page: u8, cmd: u32) -> u32 {
    call_paged(api, page, st, cmd as u8)
}

#[inline(never)]
fn step_vm_loop(api: &KrxApiTable, st: &mut ScriptState) -> u32 {
    let mut dirty = 0u32;
    let mut guard = 128u16;
    while guard > 0 && st.vm_state == VM_RUNNING && st.wait_ms == 0 && st.wait_key == 0 {
        guard -= 1;
        let r = run_pg(api, st, PAGE_VM, 0);
        if r >= 2 {
            dirty = 1;
            let _ = run_pg(api, st, r as u8, 0);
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
        core::ptr::write_volatile(&mut st.line_map_len, 0);
        core::ptr::write_volatile(&mut st.arr_len, 0);
        core::ptr::write_volatile(&mut st.cmp_phase, CMP_STMT);
        core::ptr::write_volatile(&mut st.cmp_resume, RES_NONE);
        core::ptr::write_volatile(&mut st.cf_sp, 0);
    }

    let mut guard = 512u16;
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
                return 0;
            }
            let ev = unsafe { &*(param as *const KrxEvent) };
            st.ev_kind = ev.kind;
            st.ev_key = ev.key;
            st.ev_flags = ev.flags;
            st.ev_payload = ev.payload;
            let r = run_pg(
                api,
                st,
                if ev.kind == kern_sdk::KRX_EV_TICK { PAGE_DBG } else { PAGE_CTRL },
                u32::from(ev.kind == kern_sdk::KRX_EV_TICK),
            );
            if r == CTRL_START {
                start_script(api, st);
                return 1;
            }
            if r == CTRL_STEP_VM {
                return step_vm_loop(api, st);
            }
            if (r & CTRL_CHAIN_BIT) != 0 {
                let pg = ((r >> 4) & 0x1F) as u8;
                let cmd = r & 0x0F;
                let res = run_pg(api, st, pg, cmd);
                if (r & CTRL_ALSO_SYNC) != 0 {
                    let _ = run_pg(api, st, PAGE_CTRL, 1);
                }
                if (r & CTRL_ALSO_START) != 0 {
                    start_script(api, st);
                }
                return res | u32::from((r & (CTRL_ALSO_SYNC | CTRL_ALSO_START)) != 0);
            }
            r
        }
        KRX_OP_RENDER => {
            if st.view == VIEW_RUN && st.gfx_mode != 0 {
                let _ = run_pg(api, st, PAGE_GFX, 0);
            } else {
                api.clear();
                let pg = if st.view == VIEW_RUN {
                    if st.vm_state == VM_ERR { PAGE_ERR } else { PAGE_DBG }
                } else if st.view == VIEW_EDIT {
                    PAGE_CON_UI
                } else {
                    PAGE_UI
                };
                let _ = run_pg(api, st, pg, 0);
            }
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
