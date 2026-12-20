//! P1 v2 Block 0 (`PAGE_SCAN`): Script Catalog, Load/New/Delete & Options Sheet.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry};
use shared::*;

/// Parse `--@perm`, `--@icon`, `--@author` (optional space after `--`) + fallback code preview.
#[inline(never)]
fn parse_meta(buf: &[u8], len: usize, prev_out: &mut [u8]) -> u16 {
    let mut perm = PERM_DEFAULT;
    let mut ic = 0u8;
    let mut has_prev = false;
    fill_bytes(prev_out, 0);
    let mut pos = 0usize;
    while pos < len {
        let ls = pos;
        while pos < len && byte_at(buf, pos) != b'\n' {
            pos += 1;
        }
        let le = pos;
        if pos < len {
            pos += 1;
        }
        if ls >= le {
            continue;
        }
        let mut p_src = 0usize;
        if ls + 1 < le && byte_at(buf, ls) == b'-' && byte_at(buf, ls + 1) == b'-' {
            let mut p = ls + 2;
            if p < le && byte_at(buf, p) == b' ' {
                p += 1;
            }
            if p + 2 < le && byte_at(buf, p) == b'@' {
                let tag = byte_at(buf, p + 1);
                while p < le && byte_at(buf, p) != b' ' {
                    p += 1;
                }
                if p < le {
                    p += 1;
                }
                if tag == b'a' {
                    p_src = p;
                } else if tag == b'p' || tag == b'i' {
                    let mut v = 0u8;
                    let mut ok = false;
                    while p < le && byte_at(buf, p) >= b'0' && byte_at(buf, p) <= b'9' {
                        v = v.wrapping_mul(10).wrapping_add(byte_at(buf, p) - b'0');
                        ok = true;
                        p += 1;
                    }
                    if ok {
                        if tag == b'p' {
                            perm = v & PERM_MASK;
                        } else {
                            ic = v;
                        }
                    }
                }
            }
        } else if !has_prev {
            p_src = ls;
        }
        if p_src != 0 && p_src < le {
            let _ = copy_bytes(prev_out, 0, subslice(buf, p_src, p_src + (le - p_src).min(7)));
            has_prev = true;
        }
    }
    (perm as u16) | ((ic as u16) << 8)
}

#[inline(never)]
fn scan_once(api: &KrxApiTable, st: &mut ScriptState) {
    let mut ents_u = MaybeUninit::<[KrxDirEntry; 4]>::uninit();
    let ents = unsafe { ents_u.assume_init_mut() };
    let skip = st.win_base as usize;
    let mut total = 0usize;
    let mut filled = 0usize;
    let mut off = 0u32;
    loop {
        let got = api.list_dir_page(b"/user/scripts", off, ents);
        if got == 0 {
            break;
        }
        off += got as u32;
        let mut ei = 0usize;
        while ei < got {
            let ent = unsafe { ents.get_unchecked(ei) };
            ei += 1;
            if ent.is_dir != 0 {
                continue;
            }
            if total >= skip && filled < WIN_SCRIPTS {
                let dst = unsafe { st.names.get_unchecked_mut(filled) };
                fill_bytes(dst, 0);
                let mut start = 0usize;
                let mut len = 0usize;
                while len < 20 && byte_at(&ent.name, len) != 0 {
                    if byte_at(&ent.name, len) == b'/' {
                        start = len + 1;
                    }
                    len += 1;
                }
                let short = subslice(&ent.name, start, len);
                let _ = copy_bytes(dst, 0, subslice(short, 0, short.len().min(15)));
                let plen = build_script_path(st, filled);
                let n = api.read_file(
                    subslice(&st.path_buf, 0, plen),
                    subslice_mut(&mut st.code, 0, 48),
                );
                let prev_slot = unsafe { st.previews.get_unchecked_mut(filled) };
                let pi = if n > 0 {
                    parse_meta(subslice(&st.code, 0, 48), (n as usize).min(48), prev_slot)
                } else {
                    fill_bytes(prev_slot, 0);
                    PERM_DEFAULT as u16
                };
                unsafe {
                    *st.perms.get_unchecked_mut(filled) = (pi & 0xFF) as u8;
                    *st.icons.get_unchecked_mut(filled) = (pi >> 8) as u8;
                    *st.sizes.get_unchecked_mut(filled) = ent.size.min(65535) as u16;
                }
                filled += 1;
            }
            total += 1;
        }
    }
    st.count = total.min(255) as u8;
    if st.sel >= st.count {
        st.sel = st.count.saturating_sub(1);
    }
}

#[inline(never)]
fn scan_scripts(api: &KrxApiTable, st: &mut ScriptState) {
    scan_once(api, st);
    let want_base = visible_top_idx(st);
    if want_base != st.win_base {
        st.win_base = want_base;
        st.sel_mask = 0;
        scan_once(api, st);
    }
}

#[inline(never)]
fn load_selected(api: &KrxApiTable, st: &mut ScriptState) -> bool {
    if st.count == 0 {
        return false;
    }
    let idx = win_slot(st, st.sel);
    let plen = build_script_path(st, idx);
    fill_bytes(&mut st.src, 0);
    let n = api.read_file(subslice(&st.path_buf, 0, plen), &mut st.src);
    if n <= 0 {
        st.src_len = 0;
        return false;
    }
    st.src_len = (n as usize).min(MAX_SRC) as u16;
    st.active_perms = unsafe { *st.perms.get_unchecked(idx) };
    let mut lines = 1u8;
    let mut i = 0usize;
    while i < st.src_len as usize {
        if byte_at(&st.src, i) == b'\n' && i + 1 < st.src_len as usize {
            lines = lines.saturating_add(1);
        }
        i += 1;
    }
    st.edit_lines_total = lines;
    st.edit_line = 0;
    true
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    match cmd {
        0 => {
            scan_scripts(api, st);
            1
        }
        1 => u32::from(load_selected(api, st)),
        3 => {
            api.show_sheet(
                MODAL_OPTS,
                b"Script",
                b"Run\0Edit Source\0Permissions\0New Script\0Delete\0",
                0,
                false,
            );
            1
        }
        4 => {
            if st.count > 0 {
                let mask = if st.sel_mask != 0 {
                    st.sel_mask
                } else {
                    1u8 << (win_slot(st, st.sel) as u8)
                };
                let mut i = 0usize;
                let wlen = (st.count.saturating_sub(st.win_base) as usize).min(WIN_SCRIPTS);
                while i < wlen {
                    if (mask & (1u8 << i)) != 0 {
                        let plen = build_script_path(st, i);
                        let _ = api.remove_file(subslice(&st.path_buf, 0, plen));
                    }
                    i += 1;
                }
                st.sel_mask = 0;
                scan_scripts(api, st);
            }
            1
        }
        5 => {
            api.show_confirm(MODAL_DEL, b"Delete", b"Delete this script?", b"Delete", b"Cancel", 0);
            1
        }
        8 => {
            let n = st.count.saturating_add(1).min(99);
            let p = copy_bytes(&mut st.path_buf, 0, b"/user/scripts/script00.lua");
            let t = (((n as u16) * 205) >> 11) as u8;
            let r = n - t * 10;
            set_byte(&mut st.path_buf, 20, b'0' + t);
            set_byte(&mut st.path_buf, 21, b'0' + r);
            let _ = api.write_file(
                subslice(&st.path_buf, 0, p),
                b"--@perm 23\n--@author User\nui.title(\"S-Meter\")\nwhile key()==0 do\n  local r=rf.rssi()\n  gfx.clear()\n  gfx.text(4,18,rf.freq())\n  gfx.text(4,30,r)\n  gfx.bar(4,38,120,10,math.clamp(r+130,0,100))\n  sys.wait(60)\nend\n",
            );
            st.sel = 255;
            scan_scripts(api, st);
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
