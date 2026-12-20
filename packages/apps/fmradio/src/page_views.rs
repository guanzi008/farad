//! P1 v2 Block 3 (`PAGE_VIEWS`): Status Bar (`hawk5`/`k1-fw` `SYM_BROADCAST` wave icon),
//! Standby RX Auto-Ducking, and Native Farad Stations Manager with Zero-Collision Icons & Badges.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KRX_CUSTOM_TRAY_ACTIVE, KRX_CUSTOM_TRAY_PERSIST, KRX_ICON_CUSTOM_0, KRX_STATUS_DIVIDER,
    KRX_STATUS_HAS_SIGNAL, KRX_STATUS_VISIBLE, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxRadioState,
    KrxStatusBar, KrxWidget, Op, div_rem_10_u16, icon, krx_entry, prop, sub,
    util::{copy_bytes, draw_key_badge, draw_key_badge_right, push_u16_dec},
};
use shared::*;

/// Exact `hawk5` / `k1-fw` `SYM_BROADCAST` 5x5 broadcast FM wave glyph (MSB-first in bits 7..3).
static FM_ICON_5X5: [u8; 5] = [0xE0, 0x10, 0xC8, 0x28, 0xA8];
static STAR_FULL_8X8: [u8; 8] = [0x18, 0x18, 0xFF, 0x7E, 0x3C, 0x66, 0x42, 0x00];
static STAR_OUTLINE_8X8: [u8; 8] = [0x18, 0x24, 0xE7, 0x42, 0x24, 0x5A, 0x42, 0x00];

fn update_status_bar(api: &KrxApiTable, st: &FmState) {
    let mut sb = unsafe { core::mem::MaybeUninit::<KrxStatusBar>::uninit().assume_init() };
    let p = &mut sb as *mut KrxStatusBar as *mut u8;
    let mut k = 0usize;
    while k < core::mem::size_of::<KrxStatusBar>() {
        unsafe { *p.add(k) = 0; }
        k += 1;
    }
    sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_HAS_SIGNAL;
    let r = st.st.rssi;
    sb.signal_level = u8::from(r >= 12) + u8::from(r >= 24) + u8::from(r >= 38) + u8::from(r >= 54);
    let mut i = 0usize;
    while i < 5 { sb.custom_icon_0[i] = FM_ICON_5X5[i]; i += 1; }
    sb.left_icons[0] = KRX_ICON_CUSTOM_0;
    sb.left_icon_count = 1;
    sb.tray_icon_id = if st.bg_listen != 0 { KRX_ICON_CUSTOM_0 } else { 0 };
    sb.custom_flags = if st.bg_listen != 0 { KRX_CUSTOM_TRAY_PERSIST | KRX_CUSTOM_TRAY_ACTIVE } else { 0 };
    api.set_status_bar(&sb);
}

#[inline(never)]
fn draw_bmp8(api: &KrxApiTable, x: i16, y: i16, bmp: &[u8; 8], col: u8) {
    let a0 = (sub::gfx_draw::BITMAP as usize)
        | ((col as usize) << 8)
        | (8usize << 16)
        | (8usize << 24);
    let a1 = ((x as u16) as usize) | (((y as u16) as usize) << 16);
    let _ = api.call_op(Op::GfxDraw, a0, a1, bmp.as_ptr() as usize);
}

fn draw_list_view(api: &KrxApiTable, st: &mut FmState) {
    if st.preset_count == 0 {
        api.draw_icon(60, 15, icon::SCAN, COLOR_FILL);
        api.draw_text(64, 31, b"No Saved Stations", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        draw_key_badge(api, 26, 42, b"*", b"Hold to Auto-Scan");
        draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
        return;
    }
    if st.mr_idx < st.list_scroll {
        st.list_scroll = st.mr_idx;
    } else if st.mr_idx >= st.list_scroll + 3 {
        st.list_scroll = st.mr_idx - 2;
    }

    let mut lbl = [0u8; 12];
    let mut val = [0u8; 8];
    let mut row = 0u8;
    while row < 3 {
        let idx = (st.list_scroll + row) as usize;
        if idx >= st.preset_count as usize { break; }
        let name = &st.preset_names[idx];
        let mut lp = 0usize;
        if name[0] != 0 {
            while lp < 8 && name[lp] != 0 { lbl[lp] = name[lp]; lp += 1; }
        } else {
            lp = copy_bytes(&mut lbl, 0, b"Station ");
            lp = push_u16_dec(&mut lbl, lp, idx as u16 + 1, 2);
        }
        let (q1, d0) = div_rem_10_u16(st.presets[idx]);
        let (mhz, d1) = div_rem_10_u16(q1);
        let vp = push_u16_dec(&mut val, 0, mhz, 1);
        val[vp] = b'.';
        val[vp + 1] = b'0' + d1;
        val[vp + 2] = b'0' + d0;
        let is_sel = idx == st.mr_idx as usize;
        let y = 10 + (row as i16) * 14;
        // Empty title in native widget so icon + MuMatrix text use exact Settings spacing
        let desc = KrxWidget {
            p0: core::ptr::null(),
            p1: val.as_ptr(),
            x: 2,
            y,
            len0: 0,
            len1: (vp + 3) as u16,
            extra: st.tick_div as u16,
            w: 120,
            h: 13,
            a: u8::from(is_sel),
            b: 0,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const desc as usize, 0);
        let col = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
        let fav = (st.preset_flags[idx] & PF_FAVORITE) != 0;
        draw_bmp8(api, 5, y + 2, if fav { &STAR_FULL_8X8 } else { &STAR_OUTLINE_8X8 }, col);
        api.draw_text(16, y + 9, &lbl[..lp], FONT_MUMATRIX, col, ALIGN_LEFT);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 41, (st.list_scroll as u16) * 14, (st.preset_count as u16) * 14, 41);

    // Native Farad 7px keycap badges (exact y=56 baseline & padding)
    draw_key_badge(api, 2, 56, b"*", b"Fav");
    draw_key_badge(api, 34, 56, b"#", b"Del");
    draw_key_badge_right(api, 126, 56, b"M", b"Tune");
}

fn standby_tick(api: &KrxApiTable, st: &mut FmState) -> u32 {
    let mut rs = unsafe { core::mem::MaybeUninit::<KrxRadioState>::uninit().assume_init() };
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::STATE as usize, &mut rs as *mut KrxRadioState as usize, 0);
    if rs.squelch_open != 0 {
        st.duck_hold = 40;
        if st.ducked == 0 {
            st.ducked = 1;
            st.cfg.mute = 1;
            st.need_cfg = 1;
            let _ = api.prop_set(prop::RF_AF_MODE, 1);
            return 1;
        }
    } else if st.ducked != 0 {
        if st.duck_hold > 0 {
            st.duck_hold -= 1;
        } else {
            st.ducked = 0;
            let _ = api.prop_set(prop::RF_AF_MODE, 0);
            st.cfg.mute = 0;
            st.need_cfg = 1;
            return 1;
        }
    }
    0
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        VIEWS_UPDATE_SB => { update_status_bar(api, st); 1 }
        VIEWS_STANDBY_TICK => standby_tick(api, st),
        _ => {
            api.clear();
            draw_list_view(api, st);
            1
        }
    }
}

krx_entry!(entry);
