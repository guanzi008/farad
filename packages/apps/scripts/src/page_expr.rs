//! P1 v2 Block 5 (`PAGE_EXPR`): Real Lua Expression Compiler (`or`/`and`, comparisons, math, calls).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(always)]
fn is_alpha(c: u8) -> bool {
    (c >= b'a' && c <= b'z') || (c >= b'A' && c <= b'Z') || c == b'_'
}

#[inline(always)]
fn is_alnum(c: u8) -> bool {
    is_alpha(c) || (c >= b'0' && c <= b'9')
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
fn skip_hws(st: &mut ScriptState) {
    while (st.cmp_pos as usize) < st.src_len as usize {
        let c = peek(st);
        if c <= b' ' && c != b'\n' {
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
fn emit_u16(st: &mut ScriptState, v: u16) {
    emit2(st, (v & 0xFF) as u8, (v >> 8) as u8);
}

#[inline(never)]
fn read_id(st: &mut ScriptState) -> (usize, usize) {
    skip_hws(st);
    let s = st.cmp_pos as usize;
    while (st.cmp_pos as usize) < st.src_len as usize && is_alnum(peek(st)) {
        st.cmp_pos += 1;
    }
    (s, st.cmp_pos as usize)
}

#[inline(never)]
fn eq_s(st: &ScriptState, s: usize, e: usize, kw: &[u8]) -> bool {
    if e - s != kw.len() {
        return false;
    }
    let mut i = 0usize;
    while i < kw.len() {
        if byte_at(&st.src, s + i) != byte_at(kw, i) {
            return false;
        }
        i += 1;
    }
    true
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
fn lookup_builtin(st: &ScriptState, s: usize, e: usize) -> u8 {
    const BUILTINS: &[u8] =
        b"print\0cls\0clear\0pixel\0rect\0fill\0line\0text\0key\0wait\0beep\0torch\0prop\0batt\0tick\0rand\0prop_set\0launch\0handoff\0mv\0rssi\0tune\0abs\0waitkey\0keys\0pin_r\0pin_w\0";
    let mut id = 0u8;
    let mut p = 0usize;
    while p < BUILTINS.len() {
        let mut q = p;
        while q < BUILTINS.len() && byte_at(BUILTINS, q) != 0 {
            q += 1;
        }
        if eq_s(st, s, e, subslice(BUILTINS, p, q)) {
            return id;
        }
        p = q + 1;
        id += 1;
    }
    0xFF
}

fn parse_primary(st: &mut ScriptState) {
    skip_hws(st);
    let c = peek(st);
    if c == b'"' || c == b'\'' {
        st.cmp_pos += 1;
        let off = st.str_len as usize;
        let mut n = 0usize;
        while (st.cmp_pos as usize) < st.src_len as usize && peek(st) != c && peek(st) != b'\n' {
            if off + n < MAX_STRS {
                let ch = peek(st);
                set_byte(&mut st.str_pool, off + n, ch);
                n += 1;
            }
            st.cmp_pos += 1;
        }
        if peek(st) == c {
            st.cmp_pos += 1;
        } else {
            fail(st, ERR_UNCLOSED_STR);
            return;
        }
        st.str_len = (off + n) as u16;
        emit(st, OP_PUSH_STR);
        emit2(st, off as u8, n as u8);
        return;
    }
    if c == b'(' {
        st.cmp_pos += 1;
        parse_expr(st);
        skip_hws(st);
        if peek(st) == b')' {
            st.cmp_pos += 1;
        } else {
            fail(st, ERR_EXPECT_RPAREN);
        }
        return;
    }
    if c == b'-' {
        st.cmp_pos += 1;
        parse_primary(st);
        emit(st, OP_NEG);
        return;
    }
    if c >= b'0' && c <= b'9' {
        let mut v = 0i32;
        while (st.cmp_pos as usize) < st.src_len as usize {
            let d = peek(st);
            if d >= b'0' && d <= b'9' {
                v = v.wrapping_mul(10).wrapping_add((d - b'0') as i32);
                st.cmp_pos += 1;
            } else {
                break;
            }
        }
        if v >= -32768 && v <= 32767 {
            emit(st, OP_PUSH_I16);
            emit_u16(st, v as i16 as u16);
        } else {
            emit(st, OP_PUSH_I32);
            emit_u16(st, (v & 0xFFFF) as u16);
            emit_u16(st, ((v as u32) >> 16) as u16);
        }
        return;
    }
    if is_alpha(c) {
        let (mut s, mut e) = read_id(st);
        if eq_s(st, s, e, b"not") {
            parse_primary(st);
            emit(st, OP_NOT);
            return;
        }
        if eq_s(st, s, e, b"true") {
            emit(st, OP_PUSH_I16);
            emit_u16(st, 1);
            return;
        }
        if eq_s(st, s, e, b"false") || eq_s(st, s, e, b"nil") {
            emit(st, OP_PUSH_I16);
            emit_u16(st, 0);
            return;
        }
        if peek(st) == b'.' {
            st.cmp_pos += 1;
            (s, e) = read_id(st);
        }
        skip_hws(st);
        if peek(st) == b'(' {
            let bi = lookup_builtin(st, s, e);
            let mut ufn = 0xFFu8;
            if bi == 0xFF {
                let h = hash_id(&st.src, s, e);
                let mut fi = 0usize;
                while fi < st.func_count as usize {
                    if unsafe { *st.func_hashes.get_unchecked(fi) } == h {
                        ufn = fi as u8;
                        break;
                    }
                    fi += 1;
                }
            }
            if bi == 0xFF && ufn == 0xFF {
                fail(st, 3);
                return;
            }
            st.cmp_pos += 1;
            let mut argc = 0u8;
            skip_hws(st);
            if peek(st) != b')' {
                loop {
                    parse_expr(st);
                    argc = argc.wrapping_add(1);
                    skip_hws(st);
                    if peek(st) == b',' {
                        st.cmp_pos += 1;
                    } else {
                        break;
                    }
                }
            }
            if peek(st) == b')' {
                st.cmp_pos += 1;
            } else {
                fail(st, ERR_EXPECT_RPAREN);
                return;
            }
            emit(st, if bi != 0xFF { OP_CALL } else { OP_UCALL });
            emit2(st, if bi != 0xFF { bi } else { ufn }, argc);
        } else {
            let h = hash_id(&st.src, s, e);
            let slot = lookup_var(st, h);
            emit2(st, OP_LOAD, slot);
        }
        return;
    }
    fail(st, 4);
}

fn parse_mul(st: &mut ScriptState) {
    parse_primary(st);
    while st.cmp_err == 0 {
        skip_hws(st);
        let op = match peek(st) {
            b'*' => OP_MUL,
            b'/' => OP_DIV,
            b'%' => OP_MOD,
            _ => return,
        };
        st.cmp_pos += 1;
        parse_primary(st);
        emit(st, op);
    }
}

fn parse_add(st: &mut ScriptState) {
    parse_mul(st);
    while st.cmp_err == 0 {
        skip_hws(st);
        let c = peek(st);
        if c == b'-' && peek2(st) == b'-' {
            return;
        }
        let op = if c == b'+' { OP_ADD } else if c == b'-' { OP_SUB } else { return };
        st.cmp_pos += 1;
        parse_mul(st);
        emit(st, op);
    }
}

fn parse_cmp(st: &mut ScriptState) {
    parse_add(st);
    skip_hws(st);
    let (c0, c1) = (peek(st), peek2(st));
    let op = if (c0 == b'=' || c0 == b'~' || c0 == b'!') && c1 == b'=' {
        if c0 == b'=' { OP_EQ } else { OP_NE }
    } else if c0 == b'<' {
        if c1 == b'=' { OP_LE } else { OP_LT }
    } else if c0 == b'>' {
        if c1 == b'=' { OP_GE } else { OP_GT }
    } else {
        return;
    };
    st.cmp_pos += if op == OP_LT || op == OP_GT { 1 } else { 2 };
    parse_add(st);
    emit(st, op);
}

fn parse_expr(st: &mut ScriptState) {
    parse_cmp(st);
    while st.cmp_err == 0 {
        skip_hws(st);
        let save = st.cmp_pos;
        let (s, e) = read_id(st);
        if eq_s(st, s, e, b"and") {
            parse_cmp(st);
            emit(st, OP_AND);
        } else if eq_s(st, s, e, b"or") {
            parse_cmp(st);
            emit(st, OP_OR);
        } else {
            st.cmp_pos = save;
            break;
        }
    }
}

fn page_entry(_cmd: u32, _api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    parse_expr(st);
    if st.cmp_err == 0 {
        st.cmp_phase = CMP_STMT;
        1
    } else {
        st.cmp_phase = CMP_DONE;
        0
    }
}

krx_entry!(page_entry);
