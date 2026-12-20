//! P1 v2 Block 13 (`PAGE_TOOLBOX`): NumWorks-Style Hierarchical Lua Toolbox (`<= 2,048 B`).
//!
//! Two-level nested category menu (`F` key in editor) with multi-line block presets,
//! automatic indentation propagation, and exact `\x01` cursor placement.
//! Single relocation-free table (`\x02` = folder separator, `\0` = item separator, `\x01` = cursor).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const CAT_TITLES: &[u8] = b"Loops\0Radio\0Graphics\0System\0Math\0Files\0Templates\0";

/// All 7 nested folders packed in one PIC-safe byte table (`\x02` separates folders, `\0` items, `\x01` cursor).
const FOLDERS: &[u8] = b"\
if \x01 then\n  \nend\0\
if \x01 then\n  \nelse\n  \nend\0\
while \x01 do\n  \nend\0\
for i=1,\x01 do\n  \nend\0\
repeat\n  \x01\nuntil \0\
function \x01()\n  \nend\0\
local \x01=0\0\
break\0\x02\
rf.freq()\x01\0\
rf.rssi()\x01\0\
rf.tune(\x01)\0\
rf.sweep(\x01,25000,8)\0\
rf.bin(\x01)\0\
rf.sql()\x01\0\
rf.dtmf(\x01,80)\0\x02\
gfx.clear()\x01\0\
gfx.text(4,18,\x01)\0\
gfx.bar(4,38,99,9,\x01)\0\
gfx.fill(\x01,10,24,14,1)\0\
gfx.circle(64,32,\x01,1)\0\
ui.toast(\"\x01\",800)\0\
ui.title(\"\x01\")\0\x02\
print(\x01)\0\
sys.wait(\x01)\0\
sys.tone(\x01,80)\0\
key()\x01\0\
waitkey()\x01\0\
sys.bt_tx(\"\x01\")\0\x02\
math.clamp(\x01,0,99)\0\
math.min(\x01,0)\0\
math.max(\x01,0)\0\
math.rand(\x01)\0\
bit.band(\x01,15)\0\x02\
fs.read(\"\x01\")\0\
fs.write(\"\x01\",0)\0\
fs.append(\"\x01\",0)\0\
fs.del(\"\x01\")\0\x02\
-- S-Meter\nwhile key()==0 do\n  gfx.clear()\n  gfx.bar(4,36,120,9,rf.rssi()+130)\n  sys.wait(60)\nend\x01\0\
-- Sweep\nrf.sweep(\x01,25000,8)\nfor i=0,7 do\n  gfx.fill(4+i*14,20,9,rf.bin(i)+130,1)\nend\0\
-- Tone\nfor i=1,\x01 do\n  sys.tone(880,90)\nend\0";

#[inline(never)]
fn folder_slice(cat: u8) -> &'static [u8] {
    let mut cur = 0u8;
    let mut s = 0usize;
    let mut i = 0usize;
    while i < FOLDERS.len() {
        if byte_at(FOLDERS, i) == 2 {
            if cur == cat {
                return subslice(FOLDERS, s, i);
            }
            cur += 1;
            s = i + 1;
        }
        i += 1;
    }
    if cur == cat { subslice(FOLDERS, s, FOLDERS.len()) } else { b"" }
}

/// Build display-friendly null-separated sheet labels into `out` (strips `\x01`, stops at `\n`).
#[inline(never)]
fn build_labels(folder: &[u8], out: &mut [u8]) -> usize {
    let mut p = 0usize;
    let mut i = 0usize;
    while i < folder.len() && p + 2 < out.len() {
        let mut col = 0usize;
        while i < folder.len() {
            let b = byte_at(folder, i);
            i += 1;
            if b == 0 {
                break;
            }
            if b == b'\n' {
                while i < folder.len() && byte_at(folder, i) != 0 {
                    i += 1;
                }
                if i < folder.len() {
                    i += 1;
                }
                break;
            }
            if b != 1 && col < 20 && p + 2 < out.len() {
                set_byte(out, p, b);
                p += 1;
                col += 1;
            }
        }
        set_byte(out, p, 0);
        p += 1;
    }
    p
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

/// Insert a multi-line snippet with current-line indentation propagation and `\x01` cursor placement.
#[inline(never)]
fn insert_preset(st: &mut ScriptState, raw: &[u8]) {
    let (ls, le) = line_bounds(st);
    if st.edit_sub == 0 {
        let ulen = (le - ls).min(MAX_UNDO);
        let _ = copy_bytes(&mut st.code, 0, subslice(&st.src, ls, ls + ulen));
        st.undo_len = ulen as u8;
        st.undo_dirty = st.src_dirty;
    }
    let col = (st.edit_col as usize).min(le - ls);
    let mut base_ind = 0usize;
    while ls + base_ind < le && base_ind < 6 && byte_at(&st.src, ls + base_ind) == b' ' {
        base_ind += 1;
    }

    let mut exp = [0u8; 160];
    let mut out_len = 0usize;
    let mut cur_line_delta = 0u8;
    let mut cur_col = col;
    let mut found_cur = false;
    let mut cur_line_off = col;
    let mut i = 0usize;
    while i < raw.len() && out_len < 160 {
        let b = byte_at(raw, i);
        i += 1;
        if b == 1 {
            found_cur = true;
            cur_col = cur_line_off;
            continue;
        }
        set_byte(&mut exp, out_len, b);
        out_len += 1;
        if b == b'\n' {
            if !found_cur {
                cur_line_delta = cur_line_delta.saturating_add(1);
            }
            cur_line_off = 0;
            let mut sp = 0usize;
            while sp < base_ind && out_len < 160 {
                set_byte(&mut exp, out_len, b' ');
                out_len += 1;
                cur_line_off += 1;
                sp += 1;
            }
        } else {
            cur_line_off += 1;
        }
    }
    if !found_cur {
        cur_col = cur_line_off;
    }

    let len = st.src_len as usize;
    let add = out_len.min(MAX_SRC.saturating_sub(len));
    let pos = ls + col;
    let tail = len - pos;
    let mut k = tail;
    while k > 0 {
        k -= 1;
        let b = byte_at(&st.src, pos + k);
        set_byte(&mut st.src, pos + add + k, b);
    }
    let _ = copy_bytes(&mut st.src, pos, subslice(&exp, 0, add));
    let new_len = len + add;
    st.src_len = new_len as u16;
    let mut lines = 1u8;
    let mut li = 0usize;
    while li < new_len {
        if byte_at(&st.src, li) == b'\n' && li + 1 < new_len {
            lines = lines.saturating_add(1);
        }
        li += 1;
    }
    st.edit_lines_total = lines;
    st.edit_line = st
        .edit_line
        .saturating_add(cur_line_delta)
        .min(st.edit_lines_total.saturating_sub(1));
    st.edit_col = cur_col.min(60) as u8;
    st.edit_sub = 1;
    st.tap_key = 0;
    st.tap_ms = 0;
    st.src_dirty = 1;
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    let pick = st.edit_key;
    let cat_state = st.edit_t9_mode >> 4;
    if cat_state == 0 {
        let cat = pick.min(6);
        st.edit_t9_mode = (st.edit_t9_mode & 3) | ((cat + 1) << 4);
        // Build sheet labels in idle `st.code[48..224]` (arena-backed, preserves `st.code[0..48]` undo!).
        let n = build_labels(folder_slice(cat), subslice_mut(&mut st.code, 48, 224));
        api.show_sheet(
            MODAL_EDIT_SNIP,
            nth_packed_slice(CAT_TITLES, cat),
            subslice(&st.code, 48, 48 + n),
            0,
            false,
        );
    } else {
        let cat = (cat_state - 1).min(6);
        st.edit_t9_mode &= 3;
        let raw = nth_packed_slice(folder_slice(cat), pick);
        if !raw.is_empty() {
            insert_preset(st, raw);
        }
    }
    1
}

krx_entry!(page_entry);
