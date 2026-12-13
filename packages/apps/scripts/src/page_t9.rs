//! P1 v2 Block 8 (`PAGE_T9`): Native Inline T9 Typing, Blinking Cursor & Sliding Soft-Key HUD.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry, nth_packed_slice, prop};
use shared::*;

const T9_LOWER: &[u8] = b" 0\0._-()1\0abc2\0def3\0ghi4\0jkl5\0mno6\0pqrs7\0tuv8\0wxyz9\0";
const T9_SYM: &[u8] = b" \0.,=()\"\0+-*/%\0<>~:\0[]{}#\0!@&|^\0;'$?\\\00123\04567\089\0";

#[inline(never)]
fn line_bounds(st: &ScriptState) -> (usize, usize) {
    let mut line = 0u8;
    let mut s = 0usize;
    let len = st.src_len as usize;
    while s < len && line < st.edit_line {
        if byte_at(&st.src, s) == b'\n' {
            line += 1;
        }
        s += 1;
    }
    let mut e = s;
    while e < len && byte_at(&st.src, e) != b'\n' {
        e += 1;
    }
    (s, e)
}

#[inline(never)]
fn insert_at(st: &mut ScriptState, pos: usize, ch: u8) {
    let len = st.src_len as usize;
    if len + 1 >= MAX_SRC {
        return;
    }
    let mut k = len;
    while k > pos {
        k -= 1;
        let b = byte_at(&st.src, k);
        set_byte(&mut st.src, k + 1, b);
    }
    set_byte(&mut st.src, pos, ch);
    st.src_len = (len + 1) as u16;
    st.src_dirty = 1;
}

#[inline(never)]
fn handle_t9_digit(st: &mut ScriptState, d: u8) {
    let (s, e) = line_bounds(st);
    let col = (st.edit_col as usize).min(e - s);
    let mode = st.edit_t9_mode & 3;
    let mut ch = b'0' + d.min(9);
    if mode != 2 {
        let tbl = if mode == 3 { T9_SYM } else { T9_LOWER };
        let chars = nth_packed_slice(tbl, d.min(9));
        let clen = chars.len().max(1);
        let tk = d + 1;
        if st.tap_key == tk && st.tap_ms > 0 && col > 0 {
            let mut nxt = (st.tap_idx as usize) + 1;
            if nxt >= clen {
                nxt = 0;
            }
            st.tap_idx = nxt as u8;
            ch = byte_at(chars, nxt);
            if mode == 1 && ch >= b'a' && ch <= b'z' {
                ch -= 32;
            }
            set_byte(&mut st.src, s + col - 1, ch);
            st.tap_ms = 650;
            st.src_dirty = 1;
            return;
        }
        st.tap_key = tk;
        st.tap_idx = 0;
        st.tap_ms = 650;
        ch = byte_at(chars, 0);
        if mode == 1 && ch >= b'a' && ch <= b'z' {
            ch -= 32;
        }
    } else {
        st.tap_key = 0;
        st.tap_ms = 0;
    }
    insert_at(st, s + col, ch);
    st.edit_col = (col + 1).min(60) as u8;
}

#[inline(never)]
fn open_edit_sheet(api: &KrxApiTable, st: &mut ScriptState) {
    let n = copy_bytes(&mut st.scratch, 0, b"Insert Line\0Delete Line\0Save & Run\0Save\0");
    api.show_sheet(MODAL_EDIT_ACT, b"Editor", subslice(&st.scratch, 0, n), 0, false);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    match cmd {
        6 => {
            let (s, e) = line_bounds(st);
            let col = (st.edit_col as usize).min(e - s);
            if col > 0 {
                let pos = s + col - 1;
                let len = st.src_len as usize;
                let mut k = pos;
                while k + 1 < len {
                    let b = byte_at(&st.src, k + 1);
                    set_byte(&mut st.src, k, b);
                    k += 1;
                }
                st.src_len = len.saturating_sub(1) as u16;
                st.edit_col = (col - 1) as u8;
                st.src_dirty = 1;
            }
            st.tap_key = 0;
            st.tap_ms = 0;
            1
        }
        8 => {
            let k = st.edit_key;
            st.hud_target = 0;
            st.hud_timer = 90;
            if k == key::STAR {
                st.edit_sub ^= 1;
                st.tap_key = 0;
                return 1;
            }
            let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
            if st.edit_sub != 0 {
                if k == key::F {
                    st.edit_t9_mode = (st.edit_t9_mode + 1) & 3;
                    return 1;
                }
                if k == key::UP || k == key::DOWN {
                    let cd: i16 = if (k == key::UP) ^ flip { -1 } else { 1 };
                    st.edit_col = (st.edit_col as i16 + cd).clamp(0, 60) as u8;
                    st.tap_key = 0;
                    return 1;
                }
                let dig = match k {
                    key::KEY0 => 0,
                    key::KEY1 => 1,
                    key::KEY2 => 2,
                    key::KEY3 => 3,
                    key::KEY4 => 4,
                    key::KEY5 => 5,
                    key::KEY6 => 6,
                    key::KEY7 => 7,
                    key::KEY8 => 8,
                    key::KEY9 => 9,
                    _ => 255,
                };
                if dig <= 9 {
                    handle_t9_digit(st, dig);
                    return 1;
                }
                if k == key::MENU {
                    open_edit_sheet(api, st);
                    return 1;
                }
                return u32::from(k == key::EXIT);
            }
            let d: i16 = match k {
                key::UP => if flip { 1 } else { -1 },
                key::DOWN => if flip { -1 } else { 1 },
                key::KEY2 => -1,
                key::KEY8 => 1,
                _ => 0,
            };
            if d != 0 {
                let tot = st.edit_lines_total.max(1) as i16;
                let mut nxt = st.edit_line as i16 + d;
                if nxt < 0 {
                    nxt = tot - 1;
                } else if nxt >= tot {
                    nxt = 0;
                }
                st.edit_line = nxt as u8;
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                open_edit_sheet(api, st);
                return 1;
            }
            u32::from(k == key::EXIT)
        }
        9 => {
            let mut dirty = 0u32;
            if st.tap_ms > 0 {
                st.tap_ms = st.tap_ms.saturating_sub(20);
                if st.tap_ms == 0 {
                    st.tap_key = 0;
                }
            }
            if st.hud_timer > 0 {
                st.hud_timer -= 1;
                if st.hud_timer == 0 {
                    st.hud_target = 12;
                }
            }
            if st.hud_y != st.hud_target {
                st.hud_y += if st.hud_y < st.hud_target { 2 } else { -2 };
                dirty = 1;
            }
            if st.edit_sub != 0 && (st.tick_ctr & 15) == 0 {
                dirty = 1;
            }
            dirty
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
