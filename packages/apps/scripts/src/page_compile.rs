//! P1 v2 Block 1 (`PAGE_COMPILE`): Non-Recursive Lua Statement & Control-Flow Compiler.
//!
//! Zero nested `call_paged`: yields back to `main.rs` with `CMP_EXPR` whenever an expression
//! needs parsing in `PAGE_EXPR`, then resumes via `cmp_resume` + explicit `cf_*` stack.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(always)]
fn is_alnum(c: u8) -> bool {
    (c | 32).wrapping_sub(b'a') < 26 || c.wrapping_sub(b'0') < 10 || c == b'_'
}

#[inline(never)]
fn hash_id(src: &[u8], s: usize, e: usize) -> u16 {
    let mut h: u16 = 5381;
    let mut i = s;
    while i < e {
        h = h.wrapping_mul(33).wrapping_add(byte_at(src, i) as u16);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

#[inline(always)]
fn peek(st: &ScriptState) -> u8 {
    let p = st.cmp_pos as usize;
    if p < st.src_len as usize { byte_at(&st.src, p) } else { 0 }
}

#[inline(always)]
fn peek2(st: &ScriptState) -> u8 {
    let p = (st.cmp_pos as usize) + 1;
    if p < st.src_len as usize { byte_at(&st.src, p) } else { 0 }
}

#[inline(never)]
fn skip_ws(st: &mut ScriptState, nl: bool) {
    while (st.cmp_pos as usize) < st.src_len as usize {
        let c = peek(st);
        if (c <= b' ' && (nl || c != b'\n')) || (nl && c == b';') {
            st.cmp_pos += 1;
        } else if c == b'-' && peek2(st) == b'-' {
            while (st.cmp_pos as usize) < st.src_len as usize && peek(st) != b'\n' {
                st.cmp_pos += 1;
            }
        } else {
            break;
        }
    }
}





#[inline(never)]
fn emit_jmp0(st: &mut ScriptState, op: u8) -> u16 {
    let at = st.code_len + 1;
    emit_op16(st, op, 0);
    at
}



#[inline(never)]
fn eat_ch(st: &mut ScriptState, ch: u8) -> bool {
    skip_ws(st, false);
    if peek(st) == ch {
        st.cmp_pos += 1;
        true
    } else {
        false
    }
}

#[inline(never)]
fn read_id(st: &mut ScriptState) -> (usize, usize) {
    skip_ws(st, false);
    let s = st.cmp_pos as usize;
    while (st.cmp_pos as usize) < st.src_len as usize && is_alnum(peek(st)) {
        st.cmp_pos += 1;
    }
    (s, st.cmp_pos as usize)
}

#[inline(never)]
fn read_hash(st: &mut ScriptState) -> u16 {
    let (s, e) = read_id(st);
    if e == s { 0 } else { hash_id(&st.src, s, e) }
}

#[inline(never)]
fn skip_kw(st: &mut ScriptState, want_hash: u16) {
    let save = st.cmp_pos;
    if read_hash(st) != want_hash {
        st.cmp_pos = save;
    }
}

#[inline(never)]
fn lookup_var(st: &mut ScriptState, h: u16) -> u8 {
    let vc = st.var_count as usize;
    let mut i = 0usize;
    while i < vc {
        if unsafe { *st.var_hashes.get_unchecked(i) } == h {
            return i as u8;
        }
        i += 1;
    }
    if vc < MAX_VARS {
        unsafe {
            *st.var_hashes.get_unchecked_mut(vc) = h;
            *st.vars.get_unchecked_mut(vc) = 0;
        }
        st.var_count = (vc + 1) as u8;
        return vc as u8;
    }
    fail(st, 2);
    0
}

#[inline(never)]
fn read_var(st: &mut ScriptState) -> u8 {
    let h = read_hash(st);
    lookup_var(st, h)
}




#[inline(never)]
fn step_compile(st: &mut ScriptState) -> u32 {
    // 1) Finish pending action from PAGE_EXPR return
    let res = st.cmp_resume;
    st.cmp_resume = RES_NONE;
    match res {
        RES_STORE => emit2(st, OP_STORE, st.cmp_slot),
        RES_COMPOUND => {
            emit(st, st.cmp_aux as u8);
            emit2(st, OP_STORE, st.cmp_slot);
        }
        RES_RET => emit(st, OP_RET),
        RES_POP => emit(st, OP_POP),
        RES_IF => {
            skip_kw(st, 0x7354); // then
            let jz_at = emit_jmp0(st, OP_JZ);
            cf_push(st, CF_IF, jz_at, st.cmp_aux, 0);
        }
        RES_WHILE => {
            skip_kw(st, 0x7798); // do
            let jz_at = emit_jmp0(st, OP_JZ);
            cf_push(st, CF_WHILE, st.cmp_aux, jz_at, 0);
        }
        RES_UNTIL => {
            st.cmp_resume = RES_UNTIL;
            st.cmp_phase = CMP_BLOCK;
            return 1;
        }
        RES_FOR_START => {
            emit2(st, OP_STORE, st.cmp_slot);
            let _ = eat_ch(st, b',');
            return need_expr(st, RES_FOR_LIM);
        }
        RES_FOR_LIM => {
            let ivar = st.cmp_slot;
            let lim = lookup_var(st, 0xF000 | (ivar as u16));
            emit2(st, OP_STORE, lim);
            if eat_ch(st, b',') {
                st.cmp_aux = lim as u16;
                return need_expr(st, RES_FOR_STEP);
            }
            skip_kw(st, 0x7798); // do
            let top = st.code_len;
            emit2(st, OP_LOAD, ivar);
            emit2(st, OP_LOAD, lim);
            emit(st, OP_LE);
            let jz_at = emit_jmp0(st, OP_JZ);
            cf_push(st, CF_FOR, top, jz_at, ivar & 0x0F);
        }
        RES_FOR_STEP => {
            let ivar = st.cmp_slot;
            let lim = st.cmp_aux as u8;
            let step_v = lookup_var(st, 0xE000 | (ivar as u16));
            emit2(st, OP_STORE, step_v);
            skip_kw(st, 0x7798); // do
            let top = st.code_len;
            emit2(st, OP_LOAD, ivar);
            emit2(st, OP_LOAD, lim);
            emit(st, OP_LE);
            let jz_at = emit_jmp0(st, OP_JZ);
            cf_push(st, CF_FOR, top, jz_at, (ivar & 0x0F) | (step_v << 4));
        }
        _ => {}
    }

    // 2) Parse statements until EOF or expression needed
    while st.cmp_err == 0 {
        skip_ws(st, true);
        if (st.cmp_pos as usize) >= st.src_len as usize {
            if st.cf_sp != 0 {
                fail(st, ERR_UNCLOSED);
                return 0;
            }
            emit(st, OP_HALT);
            st.cmp_phase = CMP_DONE;
            st.vm_state = VM_RUNNING;
            return 1;
        }
        let save = st.cmp_pos;
        if st.code_len == 0 {
            st.line_map_len = 0;
        }
        let n = st.line_map_len as usize;
        if n < MAX_LINE_MAP && (n == 0 || (unsafe { *st.line_pcs.get_unchecked(n - 1) } as u16) != st.code_len) {
            unsafe {
                *st.line_pcs.get_unchecked_mut(n) = st.code_len as u8;
                *st.line_nums.get_unchecked_mut(n) = line_at_pos(st, save);
            }
            st.line_map_len = (n + 1) as u8;
        }
        let h = read_hash(st);
        if h == 0 {
            fail(st, ERR_SYNTAX);
            return 0;
        }
        match h {
            0x6F1C | 0x4C6E | 0x2DDD | 0x8031 | 0x9F4A => {
                // end / else / elseif / until / break -> PAGE_BLOCK
                st.cmp_aux = h;
                st.cmp_phase = CMP_BLOCK;
                return 1;
            }
            0xE6B0 => {
                // local x [= expr]
                st.cmp_slot = read_var(st);
                if eat_ch(st, b'=') {
                    return need_expr(st, RES_STORE);
                }
                emit(st, OP_PUSH_0);
                emit2(st, OP_STORE, st.cmp_slot);
            }
            0x6425 => {
                // return
                skip_ws(st, false);
                if peek(st) == b'\n' || peek(st) == 0 {
                    emit(st, OP_PUSH_0);
                    emit(st, OP_RET);
                } else {
                    return need_expr(st, RES_RET);
                }
            }
            0x7834 => {
                // if
                st.cmp_aux = 0;
                return need_expr(st, RES_IF);
            }
            0x387E => {
                // while
                st.cmp_aux = st.code_len;
                return need_expr(st, RES_WHILE);
            }
            0xEC66 => {
                // repeat
                cf_push(st, CF_REPEAT, st.code_len, 0, 0);
            }
            0x738C => {
                // for i = start, stop [, step] do
                st.cmp_slot = read_var(st);
                let _ = eat_ch(st, b'=');
                return need_expr(st, RES_FOR_START);
            }
            0x384B => {
                // function f(a, b) ... end
                let fh = read_hash(st);
                let fi = st.func_count as usize;
                if fi >= MAX_FUNCS {
                    fail(st, 7);
                    return 0;
                }
                st.func_count = (fi + 1) as u8;
                unsafe { *st.func_hashes.get_unchecked_mut(fi) = fh };
                let skip_at = emit_jmp0(st, OP_JMP);
                unsafe { *st.func_pcs.get_unchecked_mut(fi) = st.code_len };
                let pbase = st.var_count;
                let mut pcnt = 0u8;
                if eat_ch(st, b'(') {
                    while (st.cmp_pos as usize) < st.src_len as usize && !eat_ch(st, b')') {
                        let _ = read_var(st);
                        pcnt += 1;
                        if !eat_ch(st, b',') {
                            let _ = eat_ch(st, b')');
                            break;
                        }
                    }
                }
                unsafe {
                    *st.func_param_base.get_unchecked_mut(fi) = pbase;
                    *st.func_param_cnt.get_unchecked_mut(fi) = pcnt;
                }
                cf_push(st, CF_FUNC, skip_at, 0, 0);
            }
            _ => {
                skip_ws(st, false);
                let c1 = peek(st);
                let c2 = peek2(st);
                if c1 == b'=' && c2 != b'=' {
                    st.cmp_slot = lookup_var(st, h);
                    let _ = eat_ch(st, b'=');
                    return need_expr(st, RES_STORE);
                }
                if c2 == b'=' && (c1 == b'+' || c1 == b'-' || c1 == b'*') {
                    let slot = lookup_var(st, h);
                    emit2(st, OP_LOAD, slot);
                    st.cmp_pos += 2;
                    st.cmp_slot = slot;
                    st.cmp_aux = if c1 == b'+' {
                        OP_ADD as u16
                    } else if c1 == b'-' {
                        OP_SUB as u16
                    } else {
                        OP_MUL as u16
                    };
                    return need_expr(st, RES_COMPOUND);
                }
                st.cmp_pos = save;
                return need_expr(st, RES_POP);
            }
        }
    }
    0
}

fn page_entry(_cmd: u32, _api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    step_compile(st)
}

krx_entry!(page_entry);
