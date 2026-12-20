//! P1 v2 Block 4 (`PAGE_EDIT`): Script Save, Permission Header & Line Actions Sheet.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn count_lines(st: &ScriptState) -> u8 {
    let mut n = 1u8;
    let mut i = 0usize;
    let len = st.src_len as usize;
    while i < len {
        if byte_at(&st.src, i) == b'\n' && i + 1 < len {
            n = n.saturating_add(1);
        }
        i += 1;
    }
    n
}

#[inline(never)]
fn save_selected(api: &KrxApiTable, st: &mut ScriptState) {
    if st.count == 0 {
        return;
    }
    let idx = win_slot(st, st.sel);
    let plen = build_script_path(st, idx);
    let _ = api.write_file(
        subslice(&st.path_buf, 0, plen),
        subslice(&st.src, 0, st.src_len as usize),
    );
    st.src_dirty = 0;
}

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
fn splice_src(st: &mut ScriptState, s: usize, e: usize, rep: &[u8]) {
    let len = st.src_len as usize;
    let old_w = e - s;
    let new_w = rep.len().min(MAX_SRC - (len - old_w));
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
    let _ = copy_bytes(&mut st.src, s, subslice(rep, 0, new_w));
    st.src_len = (len - old_w + new_w) as u16;
    st.edit_lines_total = count_lines(st);
    st.src_dirty = 1;
}

#[inline(never)]
fn update_perm_header(st: &mut ScriptState, new_perm: u8) {
    let mut end = 0usize;
    let len = st.src_len as usize;
    if len >= 7
        && (byte_at(&st.src, 0) == b'#' || byte_at(&st.src, 0) == b'-')
        && (byte_at(&st.src, 1) == b'@' || byte_at(&st.src, 2) == b'@')
    {
        while end < len && byte_at(&st.src, end) != b'\n' {
            end += 1;
        }
        if end < len {
            end += 1;
        }
    }
    let mut hdr = [0u8; 12];
    let mut p = copy_bytes(&mut hdr, 0, b"--@perm ");
    let mut t = 0u8;
    let mut r = new_perm;
    while r >= 10 {
        r -= 10;
        t += 1;
    }
    if t > 0 {
        set_byte(&mut hdr, p, b'0' + t);
        p += 1;
    }
    set_byte(&mut hdr, p, b'0' + r);
    set_byte(&mut hdr, p + 1, b'\n');
    splice_src(st, 0, end, subslice(&hdr, 0, p + 2));
    st.active_perms = new_perm;
    let idx = win_slot(st, st.sel);
    unsafe { *st.perms.get_unchecked_mut(idx) = new_perm };
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    match cmd {
        0 => save_selected(api, st),
        1 => {
            let new_p = st.active_perms ^ (1u8 << (st.perm_sel & 7));
            update_perm_header(st, new_p);
            save_selected(api, st);
        }
        7 => match st.edit_key {
            0 => {
                // Smart auto-indent: match current line's indent, +2 spaces after block openers
                let (s, e) = line_bounds(st);
                let mut ind = 0usize;
                while s + ind < e && ind < 6 && byte_at(&st.src, s + ind) == b' ' {
                    ind += 1;
                }
                // Trim trailing spaces to check for `do`, `then`, `else`, `repeat`
                let mut te = e;
                while te > s && byte_at(&st.src, te - 1) == b' ' {
                    te -= 1;
                }
                let opens = (te >= s + 2
                    && byte_at(&st.src, te - 2) == b'd'
                    && byte_at(&st.src, te - 1) == b'o')
                    || (te >= s + 4
                        && byte_at(&st.src, te - 4) == b't'
                        && byte_at(&st.src, te - 1) == b'n')
                    || (te >= s + 4
                        && byte_at(&st.src, te - 4) == b'e'
                        && byte_at(&st.src, te - 1) == b'e')
                    || (te >= s + 6
                        && byte_at(&st.src, te - 6) == b'r'
                        && byte_at(&st.src, te - 1) == b't');
                if opens && ind + 2 <= 8 {
                    ind += 2;
                }
                let mut ins = [0u8; 12];
                fill_bytes(&mut ins, b' ');
                set_byte(&mut ins, 0, b'\n');
                splice_src(st, e, e, subslice(&ins, 0, 1 + ind));
                st.edit_line = st.edit_line.saturating_add(1).min(st.edit_lines_total.saturating_sub(1));
                st.edit_col = ind as u8;
            }
            1 => {
                let (s, e) = line_bounds(st);
                let del_e = if e < st.src_len as usize { e + 1 } else { e };
                splice_src(st, s, del_e, b"");
                if st.edit_line >= st.edit_lines_total {
                    st.edit_line = st.edit_lines_total.saturating_sub(1);
                }
                st.edit_col = 0;
            }
            3 => {
                // Duplicate current line directly below
                let (s, e) = line_bounds(st);
                let n = (e - s).min(47);
                let mut dup = [0u8; 48];
                set_byte(&mut dup, 0, b'\n');
                let mut i = 0usize;
                while i < n {
                    set_byte(&mut dup, 1 + i, byte_at(&st.src, s + i));
                    i += 1;
                }
                splice_src(st, e, e, subslice(&dup, 0, 1 + n));
                st.edit_line = st.edit_line.saturating_add(1).min(st.edit_lines_total.saturating_sub(1));
                st.edit_col = n as u8;
            }
            _ => save_selected(api, st),
        },
        _ => return 0,
    }
    1
}

krx_entry!(page_entry);
