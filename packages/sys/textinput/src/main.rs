//! `textinput.mod` — Full-Featured Standalone P1 Text Input Module (`hook = "os.textinput"`).
//!
//! Features: Multiline editing, cursor movement, text selection, T9 multi-tap with live
//! character strip, live amateur-radio dictionary suggestions, and quick presets — at 0 B
//! resident MCU Flash cost.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::textinput::{FLAG_DIGITS_ONLY, HANDOFF_RES};
use kern_sdk::{
    KRX_EV_CHAR, KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_SHEET_SELECTED, key,
    krx_entry, prop,
};
use shared::*;

static mut STATE: TextState = TextState::new();

fn key_to_digit(k: u8) -> Option<u8> {
    match k {
        key::KEY0 => Some(0),
        key::KEY1 => Some(1),
        key::KEY2 => Some(2),
        key::KEY3 => Some(3),
        key::KEY4 => Some(4),
        key::KEY5 => Some(5),
        key::KEY6 => Some(6),
        key::KEY7 => Some(7),
        key::KEY8 => Some(8),
        key::KEY9 => Some(9),
        _ => None,
    }
}

fn commit_tap(st: &mut TextState) {
    st.tap_key = 0;
    st.tap_idx = 0;
    st.tap_ms = 0;
}

fn delete_selection(st: &mut TextState) -> bool {
    if st.sel_anchor == 0xFF {
        return false;
    }
    let a = st.sel_anchor.min(st.cursor) as usize;
    let b = st.sel_anchor.max(st.cursor) as usize;
    st.sel_anchor = 0xFF;
    if b <= a || b > st.len as usize {
        return false;
    }
    let shift = b - a;
    let mut i = a;
    while i + shift < st.len as usize {
        let v = byte_at(&st.buf, i + shift);
        set_byte(&mut st.buf, i, v);
        i += 1;
    }
    st.len -= shift as u8;
    st.cursor = a as u8;
    true
}

#[inline(never)]
fn insert_char(st: &mut TextState, ch: u8) {
    let _ = delete_selection(st);
    if (st.len as usize) >= (st.max_len as usize) || (st.len as usize) >= MAX_TEXT {
        return;
    }
    let pos = (st.cursor as usize).min(st.len as usize);
    let mut i = st.len as usize;
    while i > pos {
        let prev = byte_at(&st.buf, i - 1);
        set_byte(&mut st.buf, i, prev);
        i -= 1;
    }
    set_byte(&mut st.buf, pos, ch);
    st.len += 1;
    st.cursor = (pos + 1) as u8;
}

fn insert_cp_utf8(st: &mut TextState, cp: u32) {
    let n = if cp < 0x80 { 1 } else if cp < 0x800 { 2 } else if cp < 0x10000 { 3 } else { return };
    if (st.len as usize) + n > (st.max_len as usize).min(MAX_TEXT) {
        return;
    }
    if n == 1 {
        insert_char(st, cp as u8);
    } else if n == 2 {
        insert_char(st, 0xC0 | ((cp >> 6) as u8));
        insert_char(st, 0x80 | ((cp & 0x3F) as u8));
    } else {
        insert_char(st, 0xE0 | ((cp >> 12) as u8));
        insert_char(st, 0x80 | (((cp >> 6) & 0x3F) as u8));
        insert_char(st, 0x80 | ((cp & 0x3F) as u8));
    }
}

fn backspace(st: &mut TextState) {
    commit_tap(st);
    if delete_selection(st) {
        return;
    }
    if st.cursor == 0 || st.len == 0 {
        return;
    }
    let mut start = (st.cursor as usize) - 1;
    while start > 0 && (byte_at(&st.buf, start) & 0xC0) == 0x80 {
        start -= 1;
    }
    let shift = (st.cursor as usize) - start;
    let mut i = start;
    while i + shift < st.len as usize {
        let next = byte_at(&st.buf, i + shift);
        set_byte(&mut st.buf, i, next);
        i += 1;
    }
    st.len -= shift as u8;
    st.cursor = start as u8;
}

fn apply_case(st: &TextState, ch: u8, pos: usize) -> u8 {
    if ch < b'a' || ch > b'z' {
        return ch;
    }
    let want_upper = match st.mode {
        MODE_UPPER => true,
        MODE_ABC_TITLE => pos == 0 || matches!(byte_at(&st.buf, pos - 1), b' ' | b'\n'),
        _ => false,
    };
    if want_upper { ch - 32 } else { ch }
}

fn finish_session(api: &KrxApiTable, st: &mut TextState, confirmed: bool) -> u32 {
    commit_tap(st);
    set_byte(&mut st.io_scratch, 0, st.req_tag);
    set_byte(&mut st.io_scratch, 1, u8::from(confirmed));
    let n = if confirmed { st.len as usize } else { 0 };
    set_byte(&mut st.io_scratch, 2, n as u8);
    if n > 0 {
        let _ = copy_bytes(&mut st.io_scratch, 3, subslice(&st.buf, 0, n));
    }
    let _ = api.ipc_handoff_put(HANDOFF_RES, subslice(&st.io_scratch, 0, 3 + n));
    if confirmed && st.ret_len == 0 {
        api.show_toast(b"Saved Text", 900);
    }
    // Always pop via kernel KRX_RETURN_STACK (returns to exact caller & NavFrame, or Home if standalone)
    let _ = api.launch_pkg(b"");
    1
}

fn handle_digit(api: &KrxApiTable, st: &mut TextState, d: u8) {
    let chars = key_chars(d, st.mode);
    if chars.is_empty() {
        return;
    }
    let tk = d + 1;
    if st.tap_key == tk && st.cursor > 0 && chars.len() > 1 {
        let mut next = st.tap_idx + 1;
        if (next as usize) >= chars.len() {
            next = 0;
        }
        // Skip newline in single-line fields
        if st.multiline == 0 && byte_at(chars, next as usize) == b'\n' {
            next = if ((next + 1) as usize) >= chars.len() { 0 } else { next + 1 };
        }
        st.tap_idx = next;
        let pos = (st.cursor as usize) - 1;
        let ch = apply_case(st, byte_at(chars, st.tap_idx as usize), pos);
        set_byte(&mut st.buf, pos, ch);
        st.tap_ms = 650;
    } else {
        commit_tap(st);
        let pos = st.cursor as usize;
        let ch = apply_case(st, byte_at(chars, 0), pos);
        insert_char(st, ch);
        if chars.len() > 1 {
            st.tap_key = tk;
            st.tap_idx = 0;
            st.tap_ms = 650;
        }
    }
    let _ = call_paged(api, PAGE_DICT, st, 0);
}

fn accept_suggestion(st: &mut TextState) {
    if st.sug_len == 0 {
        return;
    }
    commit_tap(st);
    let start = st.sug_word_start as usize;
    let cur = st.cursor as usize;
    // Remove typed partial prefix
    if cur > start {
        st.sel_anchor = start as u8;
        let _ = delete_selection(st);
    }
    let mut i = 0usize;
    while i < st.sug_len as usize {
        insert_char(st, byte_at(&st.sug_buf, i));
        i += 1;
    }
    insert_char(st, b' ');
    st.sug_len = 0;
}

fn on_event(api: &KrxApiTable, st: &mut TextState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            st.blink_ticks = st.blink_ticks.wrapping_add(1);
            let mut redraw = (st.blink_ticks & 3) == 0;
            let dt = (ev.payload as u16).max(16);
            if st.tap_key != 0 {
                if st.tap_ms > dt {
                    st.tap_ms -= dt;
                } else {
                    commit_tap(st);
                    redraw = true;
                }
            }
            if st.cur_dir != 0 {
                if st.cur_rep_ms > dt {
                    st.cur_rep_ms -= dt;
                } else {
                    let next = (st.cursor as i16 + st.cur_dir as i16).clamp(0, st.len as i16) as u8;
                    if next != st.cursor {
                        st.cursor = next;
                        let _ = call_paged(api, PAGE_DICT, st, 0);
                        redraw = true;
                    }
                    st.cur_rep_ms = if api.prop_get(prop::FAST_SCROLL) != 0 { 45 } else { 95 };
                }
            }
            if st.exit_pressed != 0 {
                st.exit_hold_ms = st.exit_hold_ms.saturating_add(dt);
                let hd = api.prop_get(prop::HOLD_DELAY).min(3) as usize;
                let thresh = ((unsafe { *prop::options::HOLD_DELAY_CS.get_unchecked(hd) } as u16) * 10).max(400);
                if st.exit_hold_ms >= thresh {
                    st.exit_pressed = 0;
                    st.exit_hold_ms = 0;
                    return finish_session(api, st, false);
                }
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            let dir = if (ev.payload as i32) < 0 { -1i8 } else { 1i8 };
            commit_tap(st);
            let next = (st.cursor as i16 + dir as i16).clamp(0, st.len as i16) as u8;
            st.cursor = next;
            let _ = call_paged(api, PAGE_DICT, st, 0);
            1
        }
        KRX_EV_MODAL => {
            st.exit_pressed = 0;
            st.exit_hold_ms = 0;
            if ev.flags != MODAL_RESULT_SHEET_SELECTED {
                return 1;
            }
            let pick = ev.payload as u8;
            if ev.key == MODAL_PRESETS {
                st.pick_idx = pick;
                let _ = call_paged(api, PAGE_DICT, st, 1);
            } else if ev.key == MODAL_TOOLS {
                match pick {
                    0 => { let _ = call_paged(api, PAGE_DICT, st, 4); }
                    1 => st.show_grid = u8::from(st.show_grid == 0),
                    2 => st.sel_anchor = if st.sel_anchor == 0xFF { st.cursor } else { 0xFF },
                    3 if st.multiline != 0 => insert_char(st, b'\n'),
                    _ => {
                        st.len = 0;
                        st.cursor = 0;
                        st.sel_anchor = 0xFF;
                        st.sug_len = 0;
                    }
                }
            }
            1
        }
        KRX_EV_CHAR => {
            let digits_only = (st.req_flags & FLAG_DIGITS_ONLY) != 0;
            let cp = ev.payload;
            commit_tap(st);
            match cp {
                0x08 | 0x7F => {
                    backspace(st);
                    let _ = call_paged(api, PAGE_DICT, st, 0);
                    1
                }
                0x0D | 0x0A => {
                    if st.multiline != 0 && !digits_only && cp == 0x0A {
                        insert_char(st, b'\n');
                        st.sug_len = 0;
                        1
                    } else {
                        finish_session(api, st, true)
                    }
                }
                0x1B => finish_session(api, st, false),
                c if c >= 0x20 => {
                    if !digits_only || (b'0' as u32..=b'9' as u32).contains(&c) {
                        insert_cp_utf8(st, c);
                        let _ = call_paged(api, PAGE_DICT, st, 0);
                    }
                    1
                }
                _ => 0,
            }
        }
        KRX_EV_KEY => {
            let digits_only = (st.req_flags & FLAG_DIGITS_ONLY) != 0;
            if ev.payload == key::STATE_HELD {
                match ev.key {
                    key::EXIT => {
                        if st.exit_pressed != 0 && st.exit_hold_ms >= 200 {
                            st.exit_pressed = 0;
                            st.exit_hold_ms = 0;
                            return finish_session(api, st, false);
                        }
                        return 0;
                    }
                    key::SIDE1 if !digits_only => {
                        commit_tap(st);
                        st.show_grid = u8::from(st.show_grid == 0);
                        return 1;
                    }
                    _ => {
                        // Hold any digit 0..9 in text mode -> instant digit entry (resident behavior!)
                        if let Some(d) = key_to_digit(ev.key)
                            && !digits_only
                            && st.mode != MODE_DIGITS
                        {
                            if st.tap_key == d + 1 && st.cursor > 0 {
                                backspace(st);
                            } else {
                                commit_tap(st);
                            }
                            insert_char(st, b'0' + d);
                            st.sug_len = 0;
                            return 1;
                        }
                    }
                }
                return 0;
            }
            if ev.payload == key::STATE_RELEASED {
                st.cur_dir = 0;
                if ev.key == key::EXIT && st.exit_pressed != 0 {
                    st.exit_pressed = 0;
                    // Short EXIT while cycling T9 -> confirm active char immediately!
                    if st.tap_key > 0 {
                        commit_tap(st);
                        return 1;
                    }
                    if st.len > 0 && (st.cursor > 0 || st.sel_anchor != 0xFF) {
                        backspace(st);
                        let _ = call_paged(api, PAGE_DICT, st, 0);
                        return 1;
                    }
                    return finish_session(api, st, false);
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
            let k = ev.key;

            if k == key::EXIT {
                st.exit_pressed = 1;
                st.exit_hold_ms = 0;
                return 1;
            }
            st.exit_pressed = 0;
            st.exit_hold_ms = 0;

            if let Some(d) = key_to_digit(k) {
                handle_digit(api, st, d);
                return 1;
            }
            match k {
                // '*' cycles charset group: Letters -> 123 -> Sym -> Abc (exact resident behavior)
                key::STAR if !digits_only => {
                    commit_tap(st);
                    st.mode = match st.mode {
                        MODE_ABC_TITLE | MODE_UPPER | MODE_LOWER => MODE_DIGITS,
                        MODE_DIGITS => MODE_SYM,
                        _ => MODE_ABC_TITLE,
                    };
                    1
                }
                // '#' / 'F' cycles letter case: Abc -> ABC -> abc (exact resident behavior)
                key::HASH if !digits_only => {
                    commit_tap(st);
                    st.mode = match st.mode {
                        MODE_ABC_TITLE => MODE_UPPER,
                        MODE_UPPER => MODE_LOWER,
                        _ => MODE_ABC_TITLE,
                    };
                    1
                }
                key::UP | key::DOWN => {
                    commit_tap(st);
                    let mut d = if k == key::UP { -1i8 } else { 1i8 };
                    if flip {
                        d = -d;
                    }
                    st.cur_dir = d;
                    st.cur_rep_ms = 240;
                    st.cursor = (st.cursor as i16 + d as i16).clamp(0, st.len as i16) as u8;
                    let _ = call_paged(api, PAGE_DICT, st, 0);
                    1
                }
                key::SIDE1 if !digits_only => {
                    commit_tap(st);
                    let _ = call_paged(api, PAGE_DICT, st, 3);
                    1
                }
                key::SIDE2 => {
                    if st.sug_len > 0 {
                        accept_suggestion(st);
                    } else if st.sel_anchor == 0xFF {
                        st.sel_anchor = st.cursor;
                    } else {
                        st.sel_anchor = 0xFF;
                    }
                    1
                }
                key::MENU => finish_session(api, st, true),
                _ => 0,
            }
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *core::ptr::addr_of_mut!(STATE) };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut TextState as *mut u8,
                    core::mem::size_of::<TextState>(),
                )
            };
            fill_bytes(raw, 0);
            st.max_len = 120;
            st.sel_anchor = 0xFF;
            st.multiline = 1;
            let _ = call_paged(api, PAGE_DICT, st, 2);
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
            api.clear();
            let _ = call_paged(api, PAGE_RENDER, st, 0);
            let _ = call_paged(api, PAGE_GUIDE, st, 1);
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
