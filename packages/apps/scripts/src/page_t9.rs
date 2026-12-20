//! P1 v2 Block 8 (`PAGE_T9`): Native Inline T9 Typing, Hold-Digit, Snippets & Sliding HUD.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry, nth_packed_slice, prop};
use shared::*;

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
fn key_to_digit(k: u8) -> u8 {
    match k {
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
    }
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
        let clen = chars.len().clamp(1, 7);
        let _ = copy_bytes(&mut st.scratch, 0, subslice(chars, 0, clen));
        set_byte(&mut st.scratch, 7, clen as u8);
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
fn open_edit_sheet(api: &KrxApiTable) {
    api.show_sheet(
        MODAL_EDIT_ACT,
        b"Editor",
        b"Insert Line\0Delete Line\0Save & Run\0Duplicate\0Save\0",
        0,
        false,
    );
}

#[inline(never)]
fn open_snip_sheet(api: &KrxApiTable, st: &mut ScriptState) {
    // Clear toolbox submenu state (high nibble of edit_t9_mode) and open root folder sheet.
    st.edit_t9_mode &= 3;
    api.show_sheet(
        MODAL_EDIT_SNIP,
        b"Toolbox",
        b"Flow & Loops\0Radio & RF\0Graphics & UI\0System & IO\0Math & Bits\0Files (/data/)\0Templates\0",
        0,
        false,
    );
}

#[inline(never)]
fn restore_undo_line(st: &mut ScriptState) {
    let (s, e) = line_bounds(st);
    let len = st.src_len as usize;
    let old_w = e - s;
    let new_w = (st.undo_len as usize).min(MAX_UNDO).min(MAX_SRC - (len - old_w));
    let tail = len - e;
    if new_w > old_w {
        let mut k = tail;
        while k > 0 {
            k -= 1;
            let b = byte_at(&st.src, e + k);
            set_byte(&mut st.src, s + new_w + k, b);
        }
    } else if new_w < old_w {
        let mut k = 0usize;
        while k < tail {
            let b = byte_at(&st.src, e + k);
            set_byte(&mut st.src, s + new_w + k, b);
            k += 1;
        }
    }
    let mut i = 0usize;
    while i < new_w {
        set_byte(&mut st.src, s + i, byte_at(&st.code, i));
        i += 1;
    }
    st.src_len = (len - old_w + new_w) as u16;
    st.src_dirty = st.undo_dirty;
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    match cmd {
        // Hold digit 0..9 in Type Mode -> insert literal digit immediately (textinput.mod parity)
        5 => {
            if st.edit_key == key::EXIT {
                // Hold EXIT: cancel line edit (restore pre-edit snapshot); MENU confirms.
                restore_undo_line(st);
                st.edit_sub = 0;
                st.tap_key = 0;
                st.tap_ms = 0;
                st.exit_eaten = 1;
                api.show_toast(b"Canceled", 600);
                return 1;
            }
            let d = key_to_digit(st.edit_key);
            if d > 9 {
                return 0;
            }
            let (s, e) = line_bounds(st);
            let col = (st.edit_col as usize).min(e - s);
            if st.tap_key == d + 1 && col > 0 {
                set_byte(&mut st.src, s + col - 1, b'0' + d);
            } else {
                insert_at(st, s + col, b'0' + d);
                st.edit_col = (col + 1).min(60) as u8;
            }
            st.tap_key = 0;
            st.tap_ms = 0;
            st.src_dirty = 1;
            1
        }
        // Short EXIT in Type Mode: commit active T9 tap -> Backspace -> exit Type Mode if col == 0
        6 => {
            if st.tap_key != 0 {
                st.tap_key = 0;
                st.tap_ms = 0;
                return 1;
            }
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
            } else {
                st.edit_sub = 0;
                st.hud_timer = 90;
            }
            1
        }
        8 => {
            let k = st.edit_key;
            st.hud_target = 0;
            st.hud_timer = 90;
            let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
            if st.edit_sub != 0 {
                if k == key::STAR {
                    st.tap_key = 0;
                    st.tap_ms = 0;
                    st.edit_t9_mode = (st.edit_t9_mode + 1) & 3;
                    return 1;
                }
                if k == key::F {
                    st.tap_key = 0;
                    st.tap_ms = 0;
                    open_snip_sheet(api, st);
                    return 1;
                }
                if k == key::MENU {
                    st.tap_key = 0;
                    st.tap_ms = 0;
                    st.edit_sub = 0;
                    return 1;
                }
                if k == key::UP || k == key::DOWN {
                    let (s, e) = line_bounds(st);
                    let max_c = (e - s).min(60) as i16;
                    let cd: i16 = if (k == key::UP) ^ flip { -1 } else { 1 };
                    st.edit_col = (st.edit_col as i16 + cd).clamp(0, max_c) as u8;
                    st.tap_key = 0;
                    st.tap_ms = 0;
                    return 1;
                }
                let dig = key_to_digit(k);
                if dig <= 9 {
                    handle_t9_digit(st, dig);
                    return 1;
                }
                return u32::from(k == key::EXIT);
            }
            // Browse Mode: intuitive line selection, M = Edit line, * = Menu, F = Snippets
            if k == key::MENU || k == key::KEY5 {
                let (s, e) = line_bounds(st);
                let ulen = (e - s).min(MAX_UNDO);
                let mut i = 0usize;
                while i < ulen {
                    set_byte(&mut st.code, i, byte_at(&st.src, s + i));
                    i += 1;
                }
                st.undo_len = ulen as u8;
                st.undo_dirty = st.src_dirty;
                st.edit_sub = 1;
                st.edit_col = (e - s).min(60) as u8;
                st.tap_key = 0;
                st.tap_ms = 0;
                return 1;
            }
            if k == key::STAR {
                open_edit_sheet(api);
                return 1;
            }
            if k == key::F {
                open_snip_sheet(api, st);
                return 1;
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
            u32::from(k == key::EXIT)
        }
        9 => {
            let mut dirty = 0u32;
            if st.tap_ms > 0 {
                st.tap_ms = st.tap_ms.saturating_sub(20);
                if st.tap_ms == 0 {
                    st.tap_key = 0;
                    dirty = 1;
                }
            }
            if st.edit_sub == 0 && st.hud_timer > 0 {
                st.hud_timer -= 1;
                if st.hud_timer == 0 {
                    st.hud_target = 12;
                }
            }
            if st.edit_sub != 0 {
                st.hud_target = 0;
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
