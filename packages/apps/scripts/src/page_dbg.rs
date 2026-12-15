//! P1 v2 Block 9 (`PAGE_DBG`): Console Renderer & Native Lua Error/Debug Dialog (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::util::draw_key_badge;
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry,
    nth_packed_slice,
};
use shared::*;

const ERR_MSGS: &[u8] = b"\
Script error\0Bytecode full\0Too many vars\0Unknown func\0Syntax error\0\
Unclosed block\0Expected ')'\0Too many funcs\0Max nesting\0\
Stack overflow\0Divide by zero\0Perm denied\0Call depth max\0Unclosed str\0";

#[inline(never)]
fn push_dec(api: &KrxApiTable, dst: &mut [u8], pos: usize, mut u: u32) -> usize {
    let mut tmp = [0u8; 8];
    let mut p = 8usize;
    loop {
        p -= 1;
        let q = api.call_op(Op::SysDiv, u as usize, 10, 0) as u32;
        let r = u.wrapping_sub(q.wrapping_mul(10));
        set_byte(&mut tmp, p, b'0' + (r as u8));
        u = q;
        if u == 0 || p == 0 {
            break;
        }
    }
    copy_bytes(dst, pos, subslice(&tmp, p, 8))
}

#[inline(never)]
fn render_err_dialog(api: &KrxApiTable, st: &mut ScriptState) {
    if st.cmp_err != 0 && (st.cmp_err <= 8 || st.cmp_err == ERR_UNCLOSED_STR) {
        st.err_line = line_at_pos(st, st.cmp_pos);
    } else {
        st.err_line = 0;
    }

    // Rounded error dialog frame (x=4..124, y=11..51) with inverted title bar
    api.draw_rect(4, 11, 120, 40, COLOR_FILL);
    api.fill_rect(4, 11, 120, 9, COLOR_FILL);
    api.clear_corners(4, 11, 120, 40);

    let mut hdr = [0u8; 20];
    let is_cmp = st.err_line > 0;
    let p = copy_bytes(&mut hdr, 0, if is_cmp { b"ERR  Ln " } else { b"ERR  PC:" });
    let p = push_dec(api, &mut hdr, p, if is_cmp { st.err_line as u32 } else { st.pc as u32 });
    api.draw_text(8, 18, subslice(&hdr, 0, p), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);

    let msg = nth_packed_slice(ERR_MSGS, st.cmp_err.min(13));
    api.draw_text(8, 29, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    // Show offending source line snippet (compile error) or VM stack/var state (runtime error)
    if is_cmp {
        let target = st.err_line - 1;
        let mut cur = 0u8;
        let mut s = 0usize;
        let slen = st.src_len as usize;
        while s < slen && cur < target {
            if byte_at(&st.src, s) == b'\n' {
                cur += 1;
            }
            s += 1;
        }
        let mut e = s;
        while e < slen && byte_at(&st.src, e) != b'\n' {
            e += 1;
        }
        api.draw_text(
            8,
            40,
            subslice(&st.src, s, (s + 24).min(e)),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    } else {
        let mut dbg = [0u8; 20];
        let dp = copy_bytes(&mut dbg, 0, b"SP:");
        let dp = push_dec(api, &mut dbg, dp, st.sp as u32);
        let dp = copy_bytes(&mut dbg, dp, b"  VARS:");
        let dp = push_dec(api, &mut dbg, dp, st.var_count as u32);
        api.draw_text(8, 40, subslice(&dbg, 0, dp), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    const VM_STATES: &[u8] = b"Ready\0Running\0Done\0Error\0";
    if st.vm_state == VM_ERR {
        render_err_dialog(api, st);
    } else if st.con_count == 0 {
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
    if st.vm_state == VM_ERR && st.err_line > 0 {
        draw_key_badge(api, 2, 56, b"M", b"Fix");
    } else {
        api.draw_text(
            3,
            61,
            nth_packed_slice(VM_STATES, st.vm_state.min(3)),
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_LEFT,
        );
    }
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
