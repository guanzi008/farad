//! P1 v2 Block 6 (`PAGE_SC_RENDER`): Pure-RAM 21-Row Shortcuts Renderer (Zero Flash I/O).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, hash_app_action, icon, krx_entry, nth_packed_slice};
use shared::*;

const SLOT_LABELS: &[u8] =
    b"S1\0S1+\0S2\0S2+\0M+\0F+1\0F+2\0F+3\0F+4\0F+5\0F+6\0F+7\0F+8\0F+9\0F+0\0F+*\0F+M\0F+S1\0F+S2\0";
const CTX_NAMES: &[u8] = b"Global\0VFO\0Home\0Settings\0Apps\0";
const BUILTIN_NAMES: &[u8] =
    b"None\0Flashlight\0Settings\0Lock Keys\0Home\0Sleep\0TX Lock\0Cycle Color\0";
const BUILTIN_ICONS: [u8; 8] = [
    0,
    icon::APP_TORCH,
    icon::APP_SETTINGS,
    icon::SECURITY,
    icon::HOME,
    icon::SLEEP,
    icon::SECURITY,
    icon::DISPLAY,
];

#[inline(never)]
fn push_sc_entry(
    sc: &mut ShortcutCache,
    n: &mut usize,
    full: &[u8],
    aid: u16,
    aicon: u8,
    label: &[u8],
) {
    if *n >= MAX_SC_APPS || label.is_empty() {
        return;
    }
    let idx = *n;
    unsafe {
        *sc.app_hashes.get_unchecked_mut(idx) = hash_app_action(full, aid);
        *sc.app_icons.get_unchecked_mut(idx) = aicon;
    }
    if aid != 0 {
        sc.app_is_action |= 1u16 << idx;
    }
    let dst = unsafe { sc.app_names.get_unchecked_mut(idx) };
    fill_bytes(dst, 0);
    let _ = copy_bytes(dst, 0, subslice(label, 0, label.len().min(10)));
    let c0 = byte_at(dst, 0);
    if c0 >= b'a' && c0 <= b'z' {
        set_byte(dst, 0, c0 - 32);
    }
    *n = idx + 1;
}

#[inline(never)]
fn sc_load(api: &KrxApiTable, st: &mut SharedState) {
    let _ = api.read_file(b"/pref/keys.cfg", &mut st.sc_mut().keys_cfg);
    st.sc_mut().app_is_action = 0;
    let mut ent_slot = core::mem::MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_slot.assume_init_mut() };
    let mut pbuf_slot = core::mem::MaybeUninit::<[u8; 32]>::uninit();
    let pbuf = unsafe { pbuf_slot.assume_init_mut() };
    let mut n = 0usize;
    let mut off = 0u32;
    while n < MAX_SC_APPS {
        if api.list_dir_page(b"/apps", off, core::slice::from_mut(ent)) == 0 {
            break;
        }
        off += 1;
        let short = strip_apps_prefix(cstr_slice(&ent.name));
        let pl = copy_bytes(pbuf, 0, b"/apps/");
        let pl = copy_bytes(pbuf, pl, short);
        let full = subslice(pbuf, 0, pl);

        let mut aicon = icon::APPS;
        let mut found_act = false;
        let hdr = subslice_mut(&mut st.sheet_buf, 0, 32);
        if api.read_file_at(full, 0, hdr) >= 24 && rd16(hdr, 0) == 0xDEC0 {
            let hdr_len = (rd16(hdr, 8) as usize).min(2048);
            let mut act_off = 0u32;
            let mut act_sz = 0usize;
            let mut soff = 24usize;
            while soff + 4 <= hdr_len {
                let thdr = subslice_mut(&mut st.sheet_buf, 0, 32);
                let nr = api.read_file_at(full, soff as u32, thdr) as usize;
                if nr < 4 {
                    break;
                }
                let sid = rd16(thdr, 0);
                let slen = rd16(thdr, 2) as usize;
                if slen < 4 || soff + slen > hdr_len {
                    break;
                }
                if sid == 1 && nr >= 29 {
                    let ic = byte_at(thdr, 27);
                    if ic != 0 {
                        aicon = ic;
                    }
                } else if sid == 0x000B && slen >= 20 {
                    act_off = (soff + 4) as u32;
                    act_sz = slen - 4;
                }
                soff += slen;
            }
            if act_sz >= 16 {
                let abuf = subslice_mut(&mut st.sheet_buf, 0, act_sz.min(192));
                let alen = api.read_file_at(full, act_off, abuf) as usize;
                if alen >= 16 {
                    let cnt = alen >> 4;
                    let mut k = 0usize;
                    while k < cnt && n < MAX_SC_APPS {
                        let eb = k * 16;
                        let smask = byte_at(abuf, eb + 2);
                        // Only user-facing SHORTCUT actions; exclude internal SYSTEM_PAGE/SYSTEM_ACTION/HOOK entries
                        if (smask & 1) != 0 && (smask & (4 | 8 | 16)) == 0 {
                            let lbl = cstr_slice(subslice(abuf, eb + 4, eb + 16));
                            let sc = unsafe { &mut st.cache.sc };
                            push_sc_entry(sc, &mut n, full, rd16(abuf, eb), aicon, lbl);
                            found_act = true;
                        }
                        k += 1;
                    }
                }
            }
        }
        if !found_act && !is_mod_name(short) {
            let sc = unsafe { &mut st.cache.sc };
            push_sc_entry(sc, &mut n, full, 0, aicon, subslice(short, 0, short.len().saturating_sub(4)));
        }
    }
    st.sc_mut().app_n = n as u8;
    st.sc_scope = 0;
    enter_view(api, st, VIEW_SHORTCUTS, b"Shortcuts", 16);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    if cmd == 1 {
        sc_load(api, st);
        return 0;
    }
    let sy = st.cur_y;
    let sel = st.sel;
    let scope = st.sc_scope;
    let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
    let app_n = (sc.app_n as usize).min(MAX_SC_APPS);
    let mut row = 0u8;
    while row < 21 {
        let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
        if y > -ROW_STEP_Y && y < 64 {
            let mut fl = u8::from(row == sel);
            let mut ic = 0u8;
            let (lbl, val): (&[u8], &[u8]) = if row == 0 {
                (b"Scope", nth_packed_slice(CTX_NAMES, scope))
            } else if row == 1 {
                fl |= FLAG_TOGGLE | if byte_at(&sc.keys_cfg, 8) != 0 { FLAG_TOGGLE_ON } else { 0 };
                (b"Show Drawer", b"")
            } else {
                let slot = row - 2;
                fl |= FLAG_SHORTCUT;
                let (act, ov) = get_slot_action_override(&sc.keys_cfg, slot, scope);
                let base_lbl: &[u8] = if act <= 7 {
                    ic = unsafe { *BUILTIN_ICONS.get_unchecked(act as usize) };
                    nth_packed_slice(BUILTIN_NAMES, act as u8)
                } else {
                    ic = icon::APPS;
                    let mut found: &[u8] = b"App";
                    let mut i = 0usize;
                    while i < app_n {
                        if unsafe { *sc.app_hashes.get_unchecked(i) } == act {
                            found = cstr_slice(unsafe { sc.app_names.get_unchecked(i) });
                            let aic = unsafe { *sc.app_icons.get_unchecked(i) };
                            if aic != 0 {
                                ic = aic;
                            }
                            break;
                        }
                        i += 1;
                    }
                    found
                };
                let disp = if ov {
                    set_byte(&mut st.fmt_buf, 0, b'*');
                    let end = copy_bytes(&mut st.fmt_buf, 1, base_lbl);
                    subslice(&st.fmt_buf, 0, end)
                } else {
                    base_lbl
                };
                (nth_packed_slice(SLOT_LABELS, slot), disp)
            };
            draw_row(api, y, lbl, val, (ic as u16) | ((fl as u16) << 8), 0);
        }
        row += 1;
    }
    0
}

krx_entry!(page_entry);
