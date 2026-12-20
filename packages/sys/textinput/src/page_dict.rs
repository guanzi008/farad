//! P1 v2 Block 1 (`PAGE_DICT`): Streaming KernFS Dictionary (`/user/dict/user.txt`,
//! `/user/dict/words.txt`, `/user/dict/presets.txt`) with zero-heap prefix completion.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::textinput::{FLAG_DIGITS_ONLY, FLAG_SINGLE_LINE, FLAG_UPPER, HANDOFF_REQ};
use kern_sdk::util::subslice_mut;
use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const FALLBACK_PRESETS: &[u8] = b"SIMPLEX\0REPEATER\0EMERGENCY\0TEST\0";
const DICT_SCAN_CAP: u32 = 4096;

#[inline(always)]
fn to_upper(b: u8) -> u8 {
    if b >= b'a' && b <= b'z' { b - 32 } else { b }
}

/// Stream a newline/NUL-delimited dictionary file in 96 B chunks via `st.io_scratch`,
/// writing the first prefix match into `st.sug_buf`.
#[inline(never)]
fn scan_dict_file(
    api: &KrxApiTable,
    st: &mut TextState,
    path: &[u8],
    word_start: usize,
    wlen: usize,
) -> bool {
    let mut off = 0u32;
    let mut cand = [0u8; 20];
    let mut clen = 0usize;
    let mut match_ok = true;

    while off < DICT_SCAN_CAP {
        let got = api.read_file_at(path, off, subslice_mut(&mut st.io_scratch, 0, 96));
        if got == 0 {
            break;
        }
        let mut i = 0usize;
        while i < got {
            let b = byte_at(&st.io_scratch, i);
            i += 1;
            if b == b'\r' {
                continue;
            }
            if b == b'\n' || b == 0 {
                if match_ok && clen > wlen {
                    st.sug_len = copy_bytes(&mut st.sug_buf, 0, subslice(&cand, 0, clen)) as u8;
                    return true;
                }
                clen = 0;
                match_ok = true;
                continue;
            }
            if match_ok && clen < wlen {
                if to_upper(b) != to_upper(byte_at(&st.buf, word_start + clen)) {
                    match_ok = false;
                }
            }
            if clen < cand.len() {
                set_byte(&mut cand, clen, b);
                clen += 1;
            }
        }
        off += got as u32;
        if got < 96 {
            break;
        }
    }
    if match_ok && clen > wlen {
        st.sug_len = copy_bytes(&mut st.sug_buf, 0, subslice(&cand, 0, clen)) as u8;
        return true;
    }
    false
}

/// cmd 0: Update live suggestion in `st.sug_buf` from `/user/dict/user.txt` then `/user/dict/words.txt`.
fn update_suggestion(api: &KrxApiTable, st: &mut TextState) {
    st.sug_len = 0;
    let cur = (st.cursor as usize).min(st.len as usize);
    let mut start = cur;
    while start > 0 {
        let ch = byte_at(&st.buf, start - 1);
        if ch == b' ' || ch == b'\n' {
            break;
        }
        start -= 1;
    }
    let wlen = cur - start;
    st.sug_word_start = start as u8;
    if wlen == 0 || wlen > 12 {
        return;
    }
    if !scan_dict_file(api, st, b"/user/dict/user.txt", start, wlen) {
        let _ = scan_dict_file(api, st, b"/user/dict/words.txt", start, wlen);
    }
}

/// Load newline-delimited `/user/dict/presets.txt` into `st.io_scratch[16..126]` as NUL-packed
/// options, returning `(packed_len, count)` (`(0, 0)` if absent).
#[inline(never)]
fn load_file_presets(api: &KrxApiTable, st: &mut TextState) -> (usize, u8) {
    let got = api.read_file_at(
        b"/user/dict/presets.txt",
        0,
        subslice_mut(&mut st.io_scratch, 16, 126),
    );
    if got == 0 {
        return (0, 0);
    }
    let mut r = 0usize;
    let mut w = 0usize;
    let mut cnt = 0u8;
    let mut seg = 0usize;
    while r < got && cnt < 8 {
        let b = byte_at(&st.io_scratch, 16 + r);
        r += 1;
        if b == b'\r' {
            continue;
        }
        if b == b'\n' || b == 0 {
            if seg > 0 {
                set_byte(&mut st.io_scratch, 16 + w, 0);
                w += 1;
                cnt += 1;
                seg = 0;
            }
        } else {
            set_byte(&mut st.io_scratch, 16 + w, b);
            w += 1;
            seg += 1;
        }
    }
    if seg > 0 && cnt < 8 {
        set_byte(&mut st.io_scratch, 16 + w, 0);
        w += 1;
        cnt += 1;
    }
    (w, cnt)
}

/// cmd 1: Insert preset `st.pick_idx` at cursor (from `/user/dict/presets.txt` or fallback).
fn insert_preset(api: &KrxApiTable, st: &mut TextState) {
    let (plen, pcnt) = load_file_presets(api, st);
    let mut tmp = [0u8; 24];
    let p_len = if pcnt > 0 {
        let packed = subslice(&st.io_scratch, 16, 16 + plen);
        copy_bytes(&mut tmp, 0, nth_packed_slice(packed, st.pick_idx.min(pcnt - 1)))
    } else {
        copy_bytes(&mut tmp, 0, nth_packed_slice(FALLBACK_PRESETS, st.pick_idx.min(3)))
    };
    let mut i = 0usize;
    while i < p_len && (st.len as usize) < (st.max_len as usize) {
        let pos = st.cursor as usize;
        let mut j = st.len as usize;
        while j > pos {
            let prev = byte_at(&st.buf, j - 1);
            set_byte(&mut st.buf, j, prev);
            j -= 1;
        }
        set_byte(&mut st.buf, pos, byte_at(&tmp, i));
        st.len += 1;
        st.cursor += 1;
        i += 1;
    }
    st.sug_len = 0;
}

#[inline(never)]
fn load_request(api: &KrxApiTable, st: &mut TextState) {
    set_title(api, b"Text Input");
    let nr = api.ipc_handoff_take(HANDOFF_REQ, &mut st.io_scratch);
    if nr < 6 {
        return;
    }
    st.req_tag = byte_at(&st.io_scratch, 0);
    st.max_len = byte_at(&st.io_scratch, 1).clamp(1, MAX_TEXT as u8);
    st.req_flags = byte_at(&st.io_scratch, 2);
    if (st.req_flags & FLAG_DIGITS_ONLY) != 0 {
        st.mode = MODE_DIGITS;
    } else if (st.req_flags & FLAG_UPPER) != 0 {
        st.mode = MODE_UPPER;
    }
    if (st.req_flags & FLAG_SINGLE_LINE) != 0 {
        st.multiline = 0;
    }
    let t_len = (byte_at(&st.io_scratch, 3) as usize).min(16);
    let r_len = (byte_at(&st.io_scratch, 4) as usize).min(32);
    let i_len = (byte_at(&st.io_scratch, 5) as usize).min(st.max_len as usize);
    let mut pos = 6usize;
    if pos + t_len <= nr && t_len > 0 {
        let _ = copy_bytes(&mut st.title, 0, subslice(&st.io_scratch, pos, pos + t_len));
        set_title(api, subslice(&st.title, 0, t_len));
    }
    pos += t_len;
    if pos + r_len <= nr && r_len > 0 {
        let _ = copy_bytes(&mut st.ret_path, 0, subslice(&st.io_scratch, pos, pos + r_len));
        st.ret_len = r_len as u8;
    }
    pos += r_len;
    if pos + i_len <= nr && i_len > 0 {
        let _ = copy_bytes(&mut st.buf, 0, subslice(&st.io_scratch, pos, pos + i_len));
        st.len = i_len as u8;
        st.cursor = i_len as u8;
    }
}

#[inline(never)]
fn open_sheet(api: &KrxApiTable, st: &mut TextState, is_presets: bool) {
    let (tag, title, olen): (u8, &[u8], usize) = if is_presets {
        let (plen, pcnt) = load_file_presets(api, st);
        let ol = if pcnt > 0 {
            plen
        } else {
            copy_bytes(&mut st.io_scratch, 16, FALLBACK_PRESETS) - 16
        };
        (MODAL_PRESETS, b"Presets", ol)
    } else {
        let opts: &[u8] = if st.multiline != 0 {
            b"Presets...\0T9 Guide\0Select Text\0Newline\0Clear All\0"
        } else {
            b"Presets...\0T9 Guide\0Select Text\0Clear All\0"
        };
        (MODAL_TOOLS, b"Options", copy_bytes(&mut st.io_scratch, 16, opts) - 16)
    };
    let tlen = copy_bytes(&mut st.io_scratch, 0, title);
    api.show_sheet(
        tag,
        subslice(&st.io_scratch, 0, tlen),
        subslice(&st.io_scratch, 16, 16 + olen),
        0,
        false,
    );
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut TextState) };
    match cmd {
        4 => open_sheet(api, st, true),
        3 => open_sheet(api, st, false),
        2 => load_request(api, st),
        1 => insert_preset(api, st),
        _ => update_suggestion(api, st),
    }
    0
}

krx_entry!(page_entry);
