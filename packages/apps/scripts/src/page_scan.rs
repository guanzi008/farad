//! P1 v2 Block 0 (`PAGE_SCAN`): Script Catalog, Demo Seeder, Load/New/Delete & Options Sheet.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry};
use shared::*;

const DEMO_BOUNCE: &[u8] = b"--@perm 31\nlocal x=20\nlocal y=18\nlocal dx=3\nlocal dy=2\nwhile true do\n  gfx.clear()\n  gfx.rect(0,9,128,55,1)\n  gfx.fill(x,y,8,8,1)\n  gfx.text(4,17,\"BOUNCE\")\n  x=x+dx\n  y=y+dy\n  if x<2 or x>118 then dx=-dx end\n  if y<20 or y>54 then dy=-dy end\n  sys.wait(40)\nend\n";

const DEMO_SYSMON: &[u8] = b"--@perm 17\ncls()\nprint(\"System Monitor\")\nfor i=1,5 do\n  print(\"Batt:\",sys.batt(),\"%\",sys.mv(),\"mV\")\n  print(\"RSSI:\",rf.rssi(),\"dBm\")\n  sys.wait(500)\nend\nprint(\"Done\")\n";

#[inline(never)]
fn parse_perm_hdr(buf: &[u8], len: usize) -> u8 {
    if len >= 8
        && (byte_at(buf, 0) == b'#' || byte_at(buf, 0) == b'-')
        && (byte_at(buf, 1) == b'@' || byte_at(buf, 2) == b'@')
    {
        let mut i = 3usize;
        while i < len && byte_at(buf, i) != b' ' && byte_at(buf, i) != b'\n' {
            i += 1;
        }
        while i < len && byte_at(buf, i) == b' ' {
            i += 1;
        }
        let mut v = 0u8;
        let mut ok = false;
        while i < len {
            let c = byte_at(buf, i);
            if c >= b'0' && c <= b'9' {
                v = v.wrapping_mul(10).wrapping_add(c - b'0');
                ok = true;
                i += 1;
            } else {
                break;
            }
        }
        if ok {
            return v & 0x1F;
        }
    }
    PERM_DEFAULT
}

#[inline(never)]
fn scan_scripts(api: &KrxApiTable, st: &mut ScriptState) {
    st.count = 0;
    let mut batch_u = MaybeUninit::<[KrxDirEntry; 4]>::uninit();
    let batch = unsafe { batch_u.assume_init_mut() };
    let mut off = 0u32;
    let mut has_lua = false;
    while (st.count as usize) < MAX_SCRIPTS {
        let got = api.list_dir_page(b"/user/scripts", off, batch);
        if got == 0 {
            break;
        }
        off += got as u32;
        let mut bi = 0usize;
        while bi < got && (st.count as usize) < MAX_SCRIPTS {
            let ent = unsafe { batch.get_unchecked(bi) };
            bi += 1;
            if ent.is_dir != 0 {
                continue;
            }
            let idx = st.count as usize;
            let dst = unsafe { st.names.get_unchecked_mut(idx) };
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
            if short.len() >= 4 && byte_at(short, short.len() - 3) == b'l' {
                has_lua = true;
            }
            let _ = copy_bytes(dst, 0, subslice(short, 0, short.len().min(19)));
            let plen = build_script_path(st, idx);
            let n = api.read_file(subslice(&st.path_buf, 0, plen), &mut st.scratch);
            let pm = if n > 0 { parse_perm_hdr(&st.scratch, n as usize) } else { PERM_DEFAULT };
            unsafe {
                *st.perms.get_unchecked_mut(idx) = pm;
                *st.sizes.get_unchecked_mut(idx) = ent.size.min(65535) as u16;
            }
            st.count += 1;
        }
        if got < 4 {
            break;
        }
    }
    if !has_lua {
        let _ = api.write_file(b"/user/scripts/bounce.lua", DEMO_BOUNCE);
        let _ = api.write_file(b"/user/scripts/sysmon.lua", DEMO_SYSMON);
        if st.count == 0 {
            let d0 = unsafe { st.names.get_unchecked_mut(0) };
            fill_bytes(d0, 0);
            let _ = copy_bytes(d0, 0, b"bounce.lua");
            let d1 = unsafe { st.names.get_unchecked_mut(1) };
            fill_bytes(d1, 0);
            let _ = copy_bytes(d1, 0, b"sysmon.lua");
            st.perms[0] = 31;
            st.perms[1] = 17;
            st.sizes[0] = DEMO_BOUNCE.len() as u16;
            st.sizes[1] = DEMO_SYSMON.len() as u16;
            st.count = 2;
        }
    }
    if st.sel >= st.count {
        st.sel = st.count.saturating_sub(1);
    }
}

#[inline(never)]
fn load_selected(api: &KrxApiTable, st: &mut ScriptState) -> bool {
    if st.count == 0 {
        return false;
    }
    let idx = (st.sel as usize).min(MAX_SCRIPTS - 1);
    let plen = build_script_path(st, idx);
    fill_bytes(&mut st.src, 0);
    let n = api.read_file(subslice(&st.path_buf, 0, plen), &mut st.src);
    if n <= 0 {
        st.src_len = 0;
        return false;
    }
    st.src_len = (n as usize).min(MAX_SRC) as u16;
    st.active_perms = parse_perm_hdr(&st.src, st.src_len as usize);
    unsafe { *st.perms.get_unchecked_mut(idx) = st.active_perms };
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
            let opts = b"Run\0Edit Source\0Permissions\0New Script\0Delete\0";
            let n = copy_bytes(&mut st.scratch, 0, opts);
            api.show_sheet(MODAL_OPTS, b"Script", subslice(&st.scratch, 0, n), 0, false);
            1
        }
        4 => {
            if st.count > 0 {
                let plen = build_script_path(st, st.sel as usize);
                let _ = api.remove_file(subslice(&st.path_buf, 0, plen));
                scan_scripts(api, st);
            }
            1
        }
        8 => {
            let n = st.count.min(9);
            let mut nm = [0u8; 16];
            let p = copy_bytes(&mut nm, 0, b"script");
            set_byte(&mut nm, p, b'1' + n);
            let p = copy_bytes(&mut nm, p + 1, b".lua");
            let pp = copy_bytes(&mut st.path_buf, 0, b"/user/scripts/");
            let pp = copy_bytes(&mut st.path_buf, pp, subslice(&nm, 0, p));
            let _ = api.write_file(
                subslice(&st.path_buf, 0, pp),
                b"--@perm 23\ncls()\nprint(\"Hello Lua!\")\n",
            );
            scan_scripts(api, st);
            st.sel = st.count.saturating_sub(1);
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
