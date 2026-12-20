//! P1 v2 Block 3 (`PAGE_UI`): Kern-Standard Script List, 2x2 Card Grid & Rounded Toggle Permissions.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM,
    KrxApiTable, KrxWidget, Op, icon, krx_entry, nth_packed_slice, util::draw_key_badge,
};
use shared::*;

const PERM_NAMES: &[u8] = b"Console\0Graphics\0Keypad\0Audio & Torch\0System & IPC\0Files\0";

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], fg: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, fg, align);
}

#[inline(never)]
fn stem(nm: &[u8]) -> &[u8] {
    let mut n = cstr_len(nm);
    if n > 4 && byte_at(nm, n - 4) == b'.' {
        n -= 4;
    }
    subslice(nm, 0, n)
}

#[inline(never)]
fn fmt_sz(sz_b: u16, sbuf: &mut [u8; 8]) -> usize {
    if sz_b >= 1024 {
        let p = push_u16_dec(sbuf, 0, (sz_b + 511) >> 10, 1);
        set_byte(sbuf, p, b'K');
        p + 1
    } else {
        let p = push_u16_dec(sbuf, 0, sz_b, 1);
        set_byte(sbuf, p, b'B');
        p + 1
    }
}

#[inline(never)]
fn draw_footer(api: &KrxApiTable, lk: &[u8], ll: &[u8], rk: &[u8], rl: &[u8]) {
    api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    if !lk.is_empty() {
        draw_key_badge(api, 2, 56, lk, ll);
    }
    draw_key_badge_right(api, 126, 56, rk, rl);
}

#[inline(never)]
fn render_grid(api: &KrxApiTable, st: &ScriptState) {
    let mut i = 0u8;
    while i < st.count {
        let row = (i >> 1) as i16;
        let col = (i & 1) as i16;
        let x = 2 + col * 61;
        let y = 10 + row * 22 - st.cur_y;
        let rel = i.wrapping_sub(st.win_base);
        if y + 20 > 8 && y < 54 && rel < WIN_SCRIPTS as u8 {
            let slot = rel as usize;
            let is_sel = i == st.sel;
            let checked = (st.sel_mask & (1u8 << slot)) != 0;
            if is_sel {
                api.fill_rect(x, y, 59, 20, COLOR_FILL);
            } else {
                api.draw_rect(x, y, 59, 20, COLOR_FILL);
            }
            api.clear_corners(x, y, 59, 20);
            let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };

            api.draw_icon(x + 3, y + 3, script_icon(st, slot), fg);

            let nm = stem(unsafe { st.names.get_unchecked(slot) });
            txt(api, x + 13, y + 9, subslice(nm, 0, nm.len().min(9)), fg, ALIGN_LEFT);

            let prev = unsafe { st.previews.get_unchecked(slot) };
            let plen = cstr_len(prev);
            if plen > 0 {
                txt(api, x + 4, y + 17, subslice(prev, 0, plen.min(11)), fg, ALIGN_LEFT);
            } else {
                let mut sbuf = [0u8; 8];
                let slen = fmt_sz(unsafe { *st.sizes.get_unchecked(slot) }, &mut sbuf);
                txt(api, x + 4, y + 17, subslice(&sbuf, 0, slen), fg, ALIGN_LEFT);
            }

            if checked {
                api.fill_rect(x + 51, y + 12, 6, 5, fg);
            }
        }
        i += 1;
    }
}

#[inline(never)]
fn script_icon(st: &ScriptState, slot: usize) -> u8 {
    let decl_ic = unsafe { *st.icons.get_unchecked(slot) };
    if decl_ic != 0 {
        decl_ic
    } else if (unsafe { *st.perms.get_unchecked(slot) } & PERM_GFX) != 0 {
        icon::MONITOR
    } else {
        icon::FILE_LOG
    }
}

#[inline(never)]
fn render_list(api: &KrxApiTable, st: &ScriptState) {
    if st.count == 0 {
        txt(api, 64, 30, b"No Scripts", COLOR_FILL, ALIGN_CENTER);
        draw_footer(api, b"", b"", b"M", b"New");
        return;
    }
    if st.layout_mode != 0 {
        render_grid(api, st);
    } else {
        let mut i = 0u8;
        while i < st.count {
            let y = 10 + (i as i16) * 11 - st.cur_y;
            let rel = i.wrapping_sub(st.win_base);
            if y + 11 > 9 && y < 54 && rel < WIN_SCRIPTS as u8 {
                let slot = rel as usize;
                let nm = stem(unsafe { st.names.get_unchecked(slot) });
                let ic = script_icon(st, slot);
                let checked = (st.sel_mask & (1u8 << slot)) != 0;
                let mut sbuf = [0u8; 8];
                let slen = if checked {
                    copy_bytes(&mut sbuf, 0, b"SEL")
                } else {
                    fmt_sz(unsafe { *st.sizes.get_unchecked(slot) }, &mut sbuf)
                };
                let w = KrxWidget {
                    p0: nm.as_ptr(),
                    p1: sbuf.as_ptr(),
                    x: 2,
                    y,
                    len0: nm.len().min(18) as u16,
                    len1: slen as u16,
                    extra: 0,
                    w: 120,
                    h: 11,
                    a: if i == st.sel { 1 } else { 0 },
                    b: ic,
                    _pad: [0; 2],
                };
                let _ = api.call_op(
                    Op::UiWidget,
                    KRX_WIDGET_MENU_ITEM as usize,
                    (&w as *const KrxWidget) as usize,
                    0,
                );
            }
            i += 1;
        }
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.count > 4 {
        let total_h = if st.layout_mode != 0 {
            (((st.count + 1) >> 1) as u16) * 22
        } else {
            (st.count as u16) * 11
        };
        api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, total_h, 44);
    }
    draw_footer(
        api,
        b"*",
        if st.layout_mode != 0 { b"List" } else { b"Grid" },
        b"M",
        if st.sel_mask != 0 { b"Sel" } else { b"Run" },
    );
}

#[inline(never)]
fn render_perms(api: &KrxApiTable, st: &ScriptState) {
    const PERM_ICONS: [u8; PERM_COUNT as usize] = [
        icon::FILE_LOG,
        icon::MONITOR,
        icon::KEYPAD,
        icon::SPEAKER,
        icon::APP_SETTINGS,
        icon::FOLDER,
    ];
    let top = st.perm_sel.saturating_sub(3) as i16;
    let mut i = 0u8;
    while i < PERM_COUNT {
        let y = 10 + ((i as i16) - top) * 11;
        if y >= 9 && y < 54 {
            let lbl = nth_packed_slice(PERM_NAMES, i);
            let on = (st.active_perms & (1u8 << i)) != 0;
            let flags = u8::from(i == st.perm_sel) | (1 << 3) | if on { 1 << 4 } else { 0 };
            let w = KrxWidget {
                p0: lbl.as_ptr(),
                p1: core::ptr::null(),
                x: 2,
                y,
                len0: lbl.len() as u16,
                len1: 0,
                extra: 0,
                w: 120,
                h: 11,
                a: flags,
                b: unsafe { *PERM_ICONS.get_unchecked(i as usize) },
                _pad: [0; 2],
            };
            let _ = api.call_op(
                Op::UiWidget,
                KRX_WIDGET_MENU_ITEM as usize,
                (&w as *const KrxWidget) as usize,
                0,
            );
        }
        i += 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 44, (top as u16) * 11, 55, 44);
    draw_footer(api, b"EXIT", b"Back", b"M", b"Toggle");
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const ScriptState) };
    if st.view == VIEW_PERMS {
        render_perms(api, st);
    } else {
        render_list(api, st);
    }
    1
}

krx_entry!(page_entry);
