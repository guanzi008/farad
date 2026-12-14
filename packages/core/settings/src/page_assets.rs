//! P1 v2 Block 10 (`PAGE_ASSETS`): Dynamic Language (`__LANG_ASCII__`) & Media Asset Pickers (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, krx_entry, nth_packed_slice};
use shared::*;

const DIRS: &[u8] = b"/user/splash\0/user/rogers\0/user/jingles\0/user/lang\0";
const FILES: &[u8] = b"/pref/display.cfg\0/pref/audio.cfg\0/pref/audio.cfg\0/pref/system.cfg\0";
const TITLES: &[u8] = b"Splash Image\0Roger Beep\0Boot Jingle\0Language\0";
const META: [[u8; 3]; 4] = [[64, 7, 16], [80, 4, 12], [80, 7, 44], [80, 40, 44]];

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let mut ent_slot = core::mem::MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_slot.assume_init_mut() };

    if cmd as u8 == CMD_ASSET_OPEN {
        let d = st.arg0.min(3);
        st.asset_domain = d;
        let dir = nth_packed_slice(DIRS, d);
        let tlen = copy_bytes(&mut st.sheet_title, 0, nth_packed_slice(TITLES, d));
        let mut pos = copy_bytes(&mut st.sheet_buf, 0, if d == ASSET_LANG { b"English\0" } else { b"Off\0" });
        let cur_s = cstr_slice(unsafe {
            core::slice::from_raw_parts(st.str_fields.get_unchecked(d as usize).as_ptr(), 12)
        });
        let mut pretty_slot = core::mem::MaybeUninit::<[u8; 20]>::uninit();
        let pretty = unsafe { pretty_slot.assume_init_mut() };
        let mut full_slot = core::mem::MaybeUninit::<[u8; 32]>::uninit();
        let full = unsafe { full_slot.assume_init_mut() };
        let mut hdr_slot = core::mem::MaybeUninit::<[u8; 16]>::uninit();
        let hdr = unsafe { hdr_slot.assume_init_mut() };

        let mut cnt = 0u8;
        let mut sel = 0u8;
        let mut off = 0u32;
        while api.list_dir_page(dir, off, core::slice::from_mut(ent)) > 0 {
            off += 1;
            let raw = cstr_slice(&ent.name);
            if ent.is_dir != 0 || !asset_matches(d, raw) {
                continue;
            }
            let nlen = if d == ASSET_LANG {
                let p = copy_bytes(full, 0, b"/user/lang/");
                let fl = copy_bytes(full, p, raw);
                let n = read_lng_ascii_name(api, subslice(full, 0, fl), hdr, pretty);
                if n > 0 { n } else { format_pretty_asset(raw, pretty) }
            } else {
                format_pretty_asset(raw, pretty)
            };
            if nlen > 0 && pos + nlen + 1 < st.sheet_buf.len() {
                cnt = cnt.saturating_add(1);
                if sel == 0 && !cur_s.is_empty() && nlen >= cur_s.len() {
                    let mut i = 0usize;
                    while i < cur_s.len() && byte_at(pretty, i) == byte_at(cur_s, i) {
                        i += 1;
                    }
                    if i == cur_s.len() {
                        sel = cnt;
                    }
                }
                pos = copy_bytes(&mut st.sheet_buf, pos, subslice(pretty, 0, nlen));
                set_byte(&mut st.sheet_buf, pos, 0);
                pos += 1;
            }
        }
        st.asset_count = cnt;
        let tag = if d == ASSET_LANG { MODAL_LANG_PICK } else { MODAL_ASSET_PICK };
        api.show_sheet(tag, subslice(&st.sheet_title, 0, tlen), subslice(&st.sheet_buf, 0, pos), sel, true);
        return 0;
    }

    let d = st.asset_domain.min(3);
    let pick = st.arg0 as usize;
    let dir = nth_packed_slice(DIRS, d);
    let file = nth_packed_slice(FILES, d);
    let [clen, flag_off, path_off] = unsafe { *META.get_unchecked(d as usize) };
    let clen = clen as usize;
    let cfg = &mut st.sheet_buf;
    if api.read_file(file, subslice_mut(cfg, 0, clen)) < clen {
        return 0;
    }
    if pick == 0 {
        set_byte(cfg, flag_off as usize, 0);
    } else if pick - 1 < st.asset_count as usize {
        let target = pick - 1;
        let mut off = 0u32;
        let mut seen = 0usize;
        while api.list_dir_page(dir, off, core::slice::from_mut(ent)) > 0 {
            off += 1;
            let raw = cstr_slice(&ent.name);
            if ent.is_dir == 0 && asset_matches(d, raw) {
                if seen == target {
                    set_byte(cfg, flag_off as usize, 1);
                    let po = path_off as usize;
                    let dst = subslice_mut(cfg, po, po + 31);
                    fill_bytes(dst, 0);
                    let p = copy_bytes(dst, 0, dir);
                    set_byte(dst, p, b'/');
                    let _ = copy_bytes(dst, p + 1, raw);
                    break;
                }
                seen += 1;
            }
        }
    }
    save_cfg_crc(api, file, cfg, clen);
    chain_page(PAGE_BOOT, CMD_ASSETS_BOOT, 0)
}

krx_entry!(page_entry);
