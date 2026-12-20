//! P1 v2 Block 15 (`PAGE_ERR`): Dedicated Standard Lua Error & Diagnostics Screen (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::util::draw_key_badge;
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

/// Standard Lua 5.x / Luau descriptive error messages (word-wrapped across 2 lines).
const ERR_MSGS: &[u8] = b"\
runtime error\0\
bytecode limit (640B)\0\
too many locals (>24)\0\
attempt to call a nil value\0\
unexpected symbol near token\0\
'end' expected to close block\0\
')' expected to close call\0\
too many functions (>12)\0\
block nesting limit exceeded\0\
stack overflow (max 32)\0\
attempt to divide by zero\0\
sandbox permission denied\0\
call stack overflow (max 12)\0\
unfinished string literal\0";

const ERR_TAGS: &[u8] = b"SYNTAX\0LIMIT\0SANDBOX\0RUNTIME\0";
/// Category tag index per error code (`0..=13`): 0=SYNTAX, 1=LIMIT, 2=SANDBOX, 3=RUNTIME.
const TAG_MAP: [u8; 14] = [3, 1, 1, 3, 0, 0, 0, 1, 1, 3, 3, 2, 3, 0];

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], fg: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, fg, align);
}

#[inline(never)]
fn draw_wrapped_msg(api: &KrxApiTable, msg: &[u8]) {
    let n = msg.len();
    if n <= 30 {
        txt(api, 3, 27, msg, COLOR_FILL, ALIGN_LEFT);
        return;
    }
    let mut split = 30usize;
    let mut i = 30usize;
    while i > 12 {
        i -= 1;
        if byte_at(msg, i) == b' ' {
            split = i;
            break;
        }
    }
    txt(api, 3, 26, subslice(msg, 0, split), COLOR_FILL, ALIGN_LEFT);
    let s2 = split + usize::from(split < n && byte_at(msg, split) == b' ');
    txt(api, 3, 33, subslice(msg, s2, (s2 + 30).min(n)), COLOR_FILL, ALIGN_LEFT);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    let code = st.cmp_err.min(13);
    let is_cmp = code != 0 && (code <= 8 || code == ERR_UNCLOSED_STR);
    if is_cmp {
        st.err_line = line_at_pos(st, st.cmp_pos);
    } else if st.err_line == 0 {
        st.err_line = line_for_pc(st, st.pc.saturating_sub(1));
    }

    // 1. Full-width inverted header bar (y=10..19): `lua:<line>` left, category right
    api.fill_rect(0, 10, 128, 9, COLOR_FILL);
    let has_ln = st.err_line > 0;
    let mut buf = [0u8; 28];
    let p = copy_bytes(&mut buf, 0, if has_ln { b"lua:" } else { b"lua:pc" });
    let p = push_u16_dec(&mut buf, p, if has_ln { st.err_line as u16 } else { st.pc }, 1);
    txt(api, 3, 17, subslice(&buf, 0, p), COLOR_CLEAR, ALIGN_LEFT);
    let tag = nth_packed_slice(ERR_TAGS, unsafe { *TAG_MAP.get_unchecked(code as usize) });
    txt(api, 125, 17, tag, COLOR_CLEAR, ALIGN_RIGHT);

    // 2. Standard 2-line word-wrapped Lua error message (y=21..35)
    draw_wrapped_msg(api, nth_packed_slice(ERR_MSGS, code));

    // 3. Rounded source context card (x=2..126, y=37..51) with inverted line-number gutter
    api.draw_rect(2, 37, 124, 14, COLOR_FILL);
    api.clear_corners(2, 37, 124, 14);
    if has_ln {
        api.fill_rect(3, 38, 12, 12, COLOR_FILL);
        let ll = push_u16_dec(&mut buf, 0, st.err_line as u16, 1);
        txt(api, 9, 46, subslice(&buf, 0, ll), COLOR_CLEAR, ALIGN_CENTER);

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
        while s < e && byte_at(&st.src, s) == b' ' {
            s += 1;
        }
        txt(api, 18, 46, subslice(&st.src, s, (s + 26).min(e)), COLOR_FILL, ALIGN_LEFT);
    } else {
        let dp = copy_bytes(&mut buf, 0, b"PC:");
        let dp = push_u16_dec(&mut buf, dp, st.pc, 1);
        let dp = copy_bytes(&mut buf, dp, b" SP:");
        let dp = push_u16_dec(&mut buf, dp, st.sp as u16, 1);
        let dp = copy_bytes(&mut buf, dp, b" VAR:");
        let dp = push_u16_dec(&mut buf, dp, st.var_count as u16, 1);
        txt(api, 64, 46, subslice(&buf, 0, dp), COLOR_FILL, ALIGN_CENTER);
    }

    // 4. Clean bottom action bar (y=54..64)
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    if has_ln {
        draw_key_badge(api, 2, 56, b"M", b"Fix");
    }
    draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
    1
}

krx_entry!(page_entry);
