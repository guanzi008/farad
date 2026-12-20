//! P1 v2 Block 9 (`PAGE_DBG`): Script Console Renderer (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    if cmd == 2 {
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
        let idx = win_slot(st, st.sel);
        let nm = unsafe { st.names.get_unchecked(idx) };
        set_title(api, subslice(nm, 0, cstr_len(nm).min(15)));
        return 1;
    }
    if cmd == 1 {
        st.tick_ctr = st.tick_ctr.wrapping_add(1);
        let dt = (st.ev_payload as u16).max(16);
        if st.held_dir != 0 && st.view != VIEW_RUN {
            let dt8 = (dt as u8).min(60);
            if st.repeat_ms > dt8 {
                st.repeat_ms -= dt8;
            } else {
                st.repeat_ms = if api.prop_get(kern_sdk::prop::FAST_SCROLL) != 0 { 45 } else { 95 };
                return ctrl_chain(PAGE_CTRL, 2, 0);
            }
        }
        if st.view == VIEW_LIST {
            if st.scanned < 2 {
                st.scanned += 1;
                if st.scanned == 2 {
                    set_title(api, b"Scripts");
                    return ctrl_chain(PAGE_SCAN, 0, CTRL_ALSO_SYNC);
                }
            }
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
                return 1;
            }
            return 0;
        }
        if st.view == VIEW_EDIT {
            return ctrl_chain(PAGE_T9, 9, 0);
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
            return CTRL_STEP_VM;
        }
        return 0;
    }
    const VM_STATES: &[u8] = b"Ready\0Running\0Done\0Error\0";
    if st.con_count == 0 {
        api.draw_text(
            64,
            32,
            if st.vm_state == VM_RUNNING { b"Running..." } else { b"(no output)" },
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
    } else {
        let top = (st.con_top as usize).min(st.con_count.saturating_sub(1) as usize);
        let vis = (st.con_count as usize).saturating_sub(top).min(6);
        let mut r = 0usize;
        while r < vis {
            let line = unsafe { st.con_lines.get_unchecked(top + r) };
            let len = cstr_len(line);
            api.draw_text(
                3,
                16 + (r as i16) * 7,
                subslice(line, 0, len.min(CON_COLS)),
                FONT_TOMTHUMB,
                COLOR_FILL,
                ALIGN_LEFT,
            );
            r += 1;
        }
        if st.con_count > 6 {
            api.draw_scrollbar(125, 10, 42, (top as u16) * 7, (st.con_count as u16) * 7, 42);
        }
    }
    api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    api.draw_text(
        3,
        61,
        nth_packed_slice(VM_STATES, st.vm_state.min(3)),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );
    draw_key_badge_right(
        api,
        126,
        56,
        b"EXIT",
        if st.vm_state == VM_RUNNING { b"Stop" } else { b"Back" },
    );
    1
}

krx_entry!(page_entry);
