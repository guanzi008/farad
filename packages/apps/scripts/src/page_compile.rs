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
fn fail(st: &mut ScriptState, code: u8) {
    if st.cmp_err == 0 {
        st.cmp_err = code;
        st.cmp_phase = CMP_DONE;
        st.vm_state = VM_ERR;
    }
}

#[inline(never)]
fn emit(st: &mut ScriptState, b: u8) {
    let cl = st.code_len as usize;
    if cl < MAX_CODE {
        set_byte(&mut st.code, cl, b);
        st.code_len = (cl + 1) as u16;
    } else {
        fail(st, 1);
    }
}

#[inline(never)]
fn emit2(st: &mut ScriptState, a: u8, b: u8) {
    emit(st, a);
    emit(st, b);
}

#[inline(never)]
fn emit_op16(st: &mut ScriptState, op: u8, v: u16) {
    emit(st, op);
    emit2(st, (v & 0xFF) as u8, (v >> 8) as u8);
}

#[inline(never)]
fn emit_jmp0(st: &mut ScriptState, op: u8) -> u16 {
    let at = st.code_len + 1;
    emit_op16(st, op, 0);
    at
}

#[inline(never)]
fn patch_here(st: &mut ScriptState, at: u16) {
    let a = at as usize;
    let v = st.code_len;
    if a + 1 < MAX_CODE {
        set_byte(&mut st.code, a, (v & 0xFF) as u8);
        set_byte(&mut st.code, a + 1, (v >> 8) as u8);
    }
}

#[inline(never)]
fn patch_chain(st: &mut ScriptState, mut ch: u16) {
    while ch != 0 {
        let a = ch as usize;
        let next = (byte_at(&st.code, a) as u16) | ((byte_at(&st.code, a + 1) as u16) << 8);
        patch_here(st, ch);
        ch = next;
    }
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
fn cf_push(st: &mut ScriptState, kind: u8, a: u16, b: u16, c: u8) {
    let sp = st.cf_sp as usize;
    if sp < MAX_CF {
        unsafe {
            *st.cf_kind.get_unchecked_mut(sp) = kind;
            *st.cf_a.get_unchecked_mut(sp) = a;
            *st.cf_b.get_unchecked_mut(sp) = b;
            *st.cf_c.get_unchecked_mut(sp) = c;
        }
        st.cf_sp = (sp + 1) as u8;
    } else {
        fail(st, 8);
    }
}

#[inline(never)]
fn cf_pop(st: &mut ScriptState) -> usize {
    if st.cf_sp == 0 {
        fail(st, 4);
        return MAX_CF;
    }
    st.cf_sp -= 1;
    st.cf_sp as usize
}

#[inline(never)]
fn need_expr(st: &mut ScriptState, resume: u8) -> u32 {
    st.cmp_resume = resume;
    st.cmp_phase = CMP_EXPR;
    1
}

#[inline(never)]
fn step_compile(st: &mut ScriptState) -> u32 {
    // 1) Finish pending action from PAGE_EXPR return
    let res = st.cmp_resume;
    st.cmp_resume = RES_NONE;
    match res {
        RES_STORE => emit2(st, OP_STORE, st.cmp_slot),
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
        RES_UNTIL => emit_op16(st, OP_JZ, st.cmp_aux),
        RES_FOR_START => {
            emit2(st, OP_STORE, st.cmp_slot);
            let _ = eat_ch(st, b',');
            return need_expr(st, RES_FOR_LIM);
        }
        RES_FOR_LIM => {
            let ivar = st.cmp_slot;
            let lim = lookup_var(st, 0xF000 | (ivar as u16));
            emit2(st, OP_STORE, lim);
            skip_kw(st, 0x7798); // do
            let top = st.code_len;
            emit2(st, OP_LOAD, ivar);
            emit2(st, OP_LOAD, lim);
            emit(st, OP_LE);
            let jz_at = emit_jmp0(st, OP_JZ);
            cf_push(st, CF_FOR, top, jz_at, ivar);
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
        let h = read_hash(st);
        if h == 0 {
            fail(st, ERR_SYNTAX);
            return 0;
        }
        match h {
            0x6F1C => {
                // end
                let sp = cf_pop(st);
                if sp >= MAX_CF {
                    return 0;
                }
                let k = unsafe { *st.cf_kind.get_unchecked(sp) };
                let a = unsafe { *st.cf_a.get_unchecked(sp) };
                let b = unsafe { *st.cf_b.get_unchecked(sp) };
                let c = unsafe { *st.cf_c.get_unchecked(sp) };
                if k == CF_IF {
                    if a != 0 {
                        patch_here(st, a);
                    }
                    patch_chain(st, b);
                } else if k == CF_WHILE || k == CF_FOR {
                    if k == CF_FOR {
                        emit2(st, OP_LOAD, c);
                        emit_op16(st, OP_PUSH_I16, 1);
                        emit(st, OP_ADD);
                        emit2(st, OP_STORE, c);
                    }
                    emit_op16(st, OP_JMP, a);
                    patch_here(st, b);
                } else if k == CF_FUNC {
                    emit_op16(st, OP_PUSH_I16, 0);
                    emit(st, OP_RET);
                    patch_here(st, a);
                }
            }
            0x4C6E | 0x2DDD => {
                // else / elseif
                let sp = cf_pop(st);
                if sp >= MAX_CF {
                    return 0;
                }
                let jz_at = unsafe { *st.cf_a.get_unchecked(sp) };
                let old_ch = unsafe { *st.cf_b.get_unchecked(sp) };
                let at = st.code_len + 1;
                emit_op16(st, OP_JMP, old_ch);
                patch_here(st, jz_at);
                if h == 0x4C6E {
                    cf_push(st, CF_IF, 0, at, 0);
                } else {
                    st.cmp_aux = at;
                    return need_expr(st, RES_IF);
                }
            }
            0x8031 => {
                // until
                let sp = cf_pop(st);
                if sp >= MAX_CF {
                    return 0;
                }
                st.cmp_aux = unsafe { *st.cf_a.get_unchecked(sp) };
                return need_expr(st, RES_UNTIL);
            }
            0xE6B0 => {
                // local x [= expr]
                st.cmp_slot = read_var(st);
                if eat_ch(st, b'=') {
                    return need_expr(st, RES_STORE);
                }
                emit_op16(st, OP_PUSH_I16, 0);
                emit2(st, OP_STORE, st.cmp_slot);
            }
            0x6425 => {
                // return
                skip_ws(st, false);
                if peek(st) == b'\n' || peek(st) == 0 {
                    emit_op16(st, OP_PUSH_I16, 0);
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
                if peek(st) == b'=' && peek2(st) != b'=' {
                    st.cmp_slot = lookup_var(st, h);
                    let _ = eat_ch(st, b'=');
                    return need_expr(st, RES_STORE);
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
