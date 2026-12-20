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
    const BUILTIN_HASHES: [u16; BI_COUNT as usize] = [
        0x0912, //  0: print
        0x6667, //  1: cls
        0x6D8C, //  2: clear
        0x5847, //  3: pixel
        0x4D93, //  4: rect
        0xCB2C, //  5: fill
        0x15AD, //  6: line
        0x690A, //  7: text
        0x878E, //  8: key
        0xFB3A, //  9: wait
        0x87C1, // 10: beep
        0xEAC5, // 11: torch
        0x6DA6, // 12: prop
        0x78B0, // 13: batt
        0x7750, // 14: tick
        0x3DEA, // 15: rand
        0xDF51, // 16: prop_set
        0x7B00, // 17: launch
        0xF3DB, // 18: handoff
        0x78C8, // 19: mv
        0x8B26, // 20: rssi
        0xABC1, // 21: tune
        0x5C9B, // 22: abs
        0xBDA3, // 23: waitkey
        0x79C1, // 24: keys
        0x2CFD, // 25: pin_r
        0x2D02, // 26: pin_w
        0x9089, // 27: min
        0x8F8B, // 28: max
        0x5E12, // 29: clamp
        0xF093, // 30: freq
        0xAB15, // 31: sql
        0x923B, // 32: tone
        0xE150, // 33: dtmf
        0x4D41, // 34: read
        0xB550, // 35: write
        0x60BA, // 36: bar
        0xFE97, // 37: circle
        0x572E, // 38: icon
        0xA7BD, // 39: invert
        0xFE49, // 40: sweep
        0x61BE, // 41: bin
        0x9EBD, // 42: ptt
        0xA490, // 43: toast
        0xAA27, // 44: title
        0x7894, // 45: time
        0xFB6D, // 46: wake
        0x48DD, // 47: append
        0x1525, // 48: exists
        0x69BA, // 49: del
        0x77DA, // 50: band
        0x6288, // 51: bor
        0xD9E0, // 52: bxor
        0xA9EC, // 53: shl
        0xA9F2, // 54: shr
        0xA106, // 55: bt_tx
        0xA0C4, // 56: bt_rx
        0x0EEF, // 57: sqrt
        0xAA0F, // 58: sin
        0x66CA, // 59: cos
        0x8F83, // 60: map
        0x9E1B, // 61: pow
        0xEB76, // 62: sign
        0xAF58, // 63: bnot
        0xBA67, // 64: btest
        0xC353, // 65: bset
        0x8028, // 66: bclr
        0x8BC4, // 67: len
        0xDEB9, // 68: byte
        0x6685, // 69: cmp
        0xB670, // 70: vfo
        0x679B, // 71: temp
        0xAAB8, // 72: snr
        0x3383, // 73: noise
        0x4260, // 74: glitch
        0xBA4A, // 75: mode
        0x775E, // 76: bw
        0x44FA, // 77: squelch
        0x914F, // 78: mon
        0xCA65, // 79: ctcss
        0xD9AD, // 80: af_hz
        0xF049, // 81: af_amp
        0xE228, // 82: charging
        0xB3CF, // 83: usb
        0xE6B7, // 84: locked
        0xAF71, // 85: bl_color
        0xDD78, // 86: bl_max
        0xB796, // 87: vol
        0x907E, // 88: mic
        0x048C, // 89: caps
    ];
    let h = hash_id(&st.src, s, e);
    let mut i = 0usize;
    while i < BUILTIN_HASHES.len() {
        if unsafe { *BUILTIN_HASHES.get_unchecked(i) } == h {
            return i as u8;
        }
        i += 1;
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
        let u = v as u32;
        if u <= 1 {
            emit(st, OP_PUSH_0 + v as u8);
        } else if u <= 255 {
            emit2(st, OP_PUSH_U8, v as u8);
        } else if u <= 32767 {
            emit(st, OP_PUSH_I16);
            emit_u16(st, v as u16);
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
            emit(st, OP_PUSH_1);
            return;
        }
        if eq_s(st, s, e, b"false") || eq_s(st, s, e, b"nil") {
            emit(st, OP_PUSH_0);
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
