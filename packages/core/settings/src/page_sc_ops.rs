//! P1 v2 Block 7 (`PAGE_SC_OPS`): Icon + Dashed-Divider Shortcut Target Picker & Saver.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, KRX_SYS_INFO_FLAG_HAS_RGB_BL, KrxApiTable, KrxSysInfo, Op,
    icon, krx_entry, nth_packed_slice, sub,
};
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

/// Draw a subtle 50% Bayer-dithered dashed-dot divider line across the list between groups.
#[inline(never)]
fn draw_dashed_sep(api: &KrxApiTable, y: i16) {
    if y >= 9 && y < 63 {
        let a0 = (sub::gfx_draw::DITHER as usize) | (8usize << 16);
        let a1 = (6u16 as usize) | ((y as u16 as usize) << 16);
        let a2 = (112u16 as usize) | (1usize << 16);
        let _ = api.call_op(Op::GfxDraw, a0, a1, a2);
    }
}

fn builtin_mask(api: &KrxApiTable) -> u8 {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    let fl = if api.sys_info(unsafe { si.assume_init_mut() }) {
        unsafe { si.assume_init_ref() }.flags
    } else {
        0
    };
    0x7D | if (fl & KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT) != 0 { 2 } else { 0 }
        | if (fl & KRX_SYS_INFO_FLAG_HAS_RGB_BL) != 0 { 0x80 } else { 0 }
}

/// Map picker row `p` (`0..builtin_cnt+app_n`) to `(target_id, icon, label, group)` with Actions grouped before Apps.
#[inline(never)]
fn resolve_pick_slot(sc: &ShortcutCache, p: usize, mask: u8) -> Option<(u16, u8, &[u8], u8)> {
    let mut seen = 0usize;
    let mut bid = 0usize;
    while bid < 8 {
        if (mask & (1u8 << bid)) != 0 {
            if seen == p {
                return Some((
                    bid as u16,
                    unsafe { *BUILTIN_ICONS.get_unchecked(bid) },
                    nth_packed_slice(BUILTIN_NAMES, bid as u8),
                    0, // group 0 = System
                ));
            }
            seen += 1;
        }
        bid += 1;
    }
    let app_n = (sc.app_n as usize).min(MAX_SC_APPS);
    let mut k = p - seen;
    // Pass 1: Declarative Actions (group 1)
    let mut i = 0usize;
    while i < app_n {
        if (sc.app_is_action & (1u16 << i)) != 0 {
            if k == 0 {
                return Some((
                    unsafe { *sc.app_hashes.get_unchecked(i) },
                    unsafe { *sc.app_icons.get_unchecked(i) },
                    cstr_slice(unsafe { sc.app_names.get_unchecked(i) }),
                    1,
                ));
            }
            k -= 1;
        }
        i += 1;
    }
    // Pass 2: Plain App Launches (group 2)
    let mut j = 0usize;
    while j < app_n {
        if (sc.app_is_action & (1u16 << j)) == 0 {
            if k == 0 {
                return Some((
                    unsafe { *sc.app_hashes.get_unchecked(j) },
                    unsafe { *sc.app_icons.get_unchecked(j) },
                    cstr_slice(unsafe { sc.app_names.get_unchecked(j) }),
                    2,
                ));
            }
            k -= 1;
        }
        j += 1;
    }
    None
}

#[inline(never)]
fn sc_open(api: &KrxApiTable, st: &mut SharedState, row: u8, mask: u8) {
    if row == 0 {
        let tlen = copy_bytes(&mut st.sheet_title, 0, b"Scope");
        let olen = copy_bytes(&mut st.sheet_buf, 0, CTX_NAMES);
        api.show_sheet(
            MODAL_SHORTCUT_SCOPE,
            subslice(&st.sheet_title, 0, tlen),
            subslice(&st.sheet_buf, 0, olen),
            st.sc_scope,
            true,
        );
    } else if row >= 2 {
        let slot = row - 2;
        st.sc_slot = slot;
        let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
        let (cur_act, _) = get_slot_action_override(&sc.keys_cfg, slot, st.sc_scope);
        let bcnt = 6u8 + ((mask >> 1) & 1) + (mask >> 7);
        let tcnt = bcnt.saturating_add(sc.app_n.min(MAX_SC_APPS as u8));
        let mut sel = 0u8;
        let mut i = 0usize;
        while i < tcnt as usize {
            if let Some((h, _, _, _)) = resolve_pick_slot(sc, i, mask)
                && h == cur_act
            {
                sel = i as u8;
                break;
            }
            i += 1;
        }
        st.sc_target_count = tcnt;
        st.sel = sel;
        scroll_adjust(st, sel, tcnt, false);
        enter_view(api, st, VIEW_SC_PICK, nth_packed_slice(SLOT_LABELS, slot), 16);
    }
}

#[inline(never)]
fn sc_pick_render(api: &KrxApiTable, st: &mut SharedState, mask: u8) {
    let sy = st.cur_y;
    let sel = st.sel;
    let tcnt = st.sc_target_count;
    let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
    let (cur_act, _) = get_slot_action_override(&sc.keys_cfg, st.sc_slot, st.sc_scope);

    let mut prev_grp = 0u8;
    let mut row = 0u8;
    while row < tcnt {
        if let Some((h, aic, lbl, grp)) = resolve_pick_slot(sc, row as usize, mask) {
            let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
            // Draw crisp dashed-dot separator between System | Actions | Apps groups
            if row > 0 && grp != prev_grp {
                draw_dashed_sep(api, y - 1);
            }
            prev_grp = grp;
            if y > -ROW_STEP_Y && y < 64 {
                let is_sel = row == sel;
                let fl = u8::from(is_sel);
                draw_row(api, y, lbl, b"", (aic as u16) | ((fl as u16) << 8), st.anim_tick);
                // Crisp 8x8 filled circular radio button on the right
                let col = if is_sel { kern_sdk::COLOR_CLEAR } else { kern_sdk::COLOR_FILL };
                draw_radio(api, 113, y + 2, h == cur_act, col);
            }
        }
        row += 1;
    }
}

#[inline(never)]
fn sc_apply_pick(api: &KrxApiTable, st: &mut SharedState, pick: u8, mask: u8) {
    let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
    let Some((target, _, _, _)) = resolve_pick_slot(sc, pick as usize, mask) else {
        return;
    };
    let slot = st.sc_slot;
    let scope = st.sc_scope;
    let b = target.to_le_bytes();
    let cfg = &mut st.sc_mut().keys_cfg;
    let mut changed = false;
    if scope == 0 {
        let o = 10 + (slot as usize) * 2;
        set_byte(cfg, o, b[0]);
        set_byte(cfg, o + 1, b[1]);
        changed = true;
    } else {
        let mut i = 0usize;
        while i < 3 {
            let o = 48 + i * 4;
            if (byte_at(cfg, o) == slot && byte_at(cfg, o + 1) == scope) || byte_at(cfg, o + 1) == 0
            {
                set_byte(cfg, o, slot);
                set_byte(cfg, o + 1, if target == 0 { 0 } else { scope });
                set_byte(cfg, o + 2, b[0]);
                set_byte(cfg, o + 3, b[1]);
                changed = true;
                break;
            }
            i += 1;
        }
        if !changed {
            api.show_toast(b"Max 3 rules", 1200);
        }
    }
    if changed {
        save_cfg_crc(api, b"/pref/keys.cfg", &mut st.sc_mut().keys_cfg, 64);
    }
    st.sel = slot.saturating_add(2);
    scroll_adjust(st, st.sel, 21, false);
    enter_view(api, st, VIEW_SHORTCUTS, b"Shortcuts", -16);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let mask = builtin_mask(api);
    match cmd as u8 {
        CMD_SC_OPEN => sc_open(api, st, st.arg0, mask),
        CMD_SC_APPLY_PICK => sc_apply_pick(api, st, st.arg0, mask),
        CMD_SC_TOGGLE_DRAWER => {
            let next = u8::from(byte_at(&st.sc().keys_cfg, 8) == 0);
            set_byte(&mut st.sc_mut().keys_cfg, 8, next);
            save_cfg_crc(api, b"/pref/keys.cfg", &mut st.sc_mut().keys_cfg, 64);
        }
        CMD_SC_PICK_RENDER => sc_pick_render(api, st, mask),
        _ => {}
    }
    0
}

krx_entry!(page_entry);
