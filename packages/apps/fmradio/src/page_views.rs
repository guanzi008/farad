//! P1 v2 Block 3 (`PAGE_VIEWS`): 64-Bin Band Spectrum Analyzer & Scrollable Preset Manager List.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB,
    KRX_CUSTOM_TRAY_ACTIVE, KRX_CUSTOM_TRAY_PERSIST, KRX_ICON_CUSTOM_0, KRX_STATUS_DIVIDER,
    KRX_STATUS_HAS_SIGNAL, KRX_STATUS_VISIBLE, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxRadioState,
    KrxStatusBar, KrxWidget, Op, div_rem_10_u16, icon, krx_entry, prop, sub,
    util::{copy_bytes, push_u16_dec, subslice, udiv32},
};
use shared::*;

/// 5x5 iconic broadcast FM wave glyph (MSB-first in bits 7..3 per `gfx::draw_bitmap`).
static FM_ICON_5X5: [u8; 5] = [0xA8, 0x70, 0x20, 0x20, 0x70];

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
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], color: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, color, align);
}

#[inline(never)]
fn draw_spectrum_view(api: &KrxApiTable, st: &FmState) {
    let (bmin, bmax) = band_lim(st.cfg.band);
    let mut b = unsafe { core::mem::MaybeUninit::<[u8; 20]>::uninit().assume_init() };
    let (q1, d0) = div_rem_10_u16(st.freq_10khz);
    let (mhz, d1) = div_rem_10_u16(q1);
    let p = push_u16_dec(&mut b, 0, mhz, 1);
    b[p] = b'.';
    b[p + 1] = b'0' + d1;
    b[p + 2] = b'0' + d0;
    let p = copy_bytes(&mut b, p + 3, b" MHz SPEC");
    txt(api, 2, 16, subslice(&b, 0, p), COLOR_FILL, ALIGN_LEFT);
    txt(
        api,
        126,
        16,
        if st.spec_scanning != 0 { b"SWEEP" } else { b"F:View" },
        COLOR_FILL,
        ALIGN_RIGHT,
    );

    // 64 spectrum bars across X=0..127, Y=20..54
    rect(api, 0, 54, 128, 1, COLOR_FILL);
    let mut i = 0usize;
    while i < SPEC_BINS {
        let h = ((st.spec[i] as u16 * 34) >> 6).min(34) as u8;
        if h > 0 {
            rect(api, (i as i16) << 1, 54 - h as i16, 1, h, COLOR_FILL);
        }
        i += 1;
    }
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let cx = udiv32(api, (st.freq_10khz.saturating_sub(bmin) as u32) * 126, span).min(126) as i16;
    rect(api, cx, 19, 1, 36, COLOR_FILL);

    let (mn, _) = div_rem_10_u16(bmin);
    let (mn_m, _) = div_rem_10_u16(mn);
    let (mx, _) = div_rem_10_u16(bmax);
    let (mx_m, _) = div_rem_10_u16(mx);
    let l1 = push_u16_dec(&mut b, 0, mn_m, 1);
    txt(api, 2, 62, subslice(&b, 0, l1), COLOR_FILL, ALIGN_LEFT);
    let l2 = push_u16_dec(&mut b, 0, mx_m, 1);
    txt(api, 126, 62, subslice(&b, 0, l2), COLOR_FILL, ALIGN_RIGHT);
    txt(api, 64, 62, b"MENU:Scan */#:Pk", COLOR_FILL, ALIGN_CENTER);
}

#[inline(never)]
fn draw_list_view(api: &KrxApiTable, st: &FmState) {
    if st.preset_count == 0 {
        api.draw_icon(60, 18, icon::SEARCH, COLOR_FILL);
        txt(api, 64, 34, b"No Saved Stations", COLOR_FILL, ALIGN_CENTER);
        txt(api, 64, 44, b"Hold * to Auto-Scan", COLOR_FILL, ALIGN_CENTER);
        return;
    }
    let mut lbl = unsafe { core::mem::MaybeUninit::<[u8; 12]>::uninit().assume_init() };
    let mut val = unsafe { core::mem::MaybeUninit::<[u8; 8]>::uninit().assume_init() };
    let mut row = 0u8;
    while row < 4 {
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
        let ic = if (st.preset_flags[idx] & PF_FAVORITE) != 0 { icon::STAR } else { icon::BOOKMARK };
        let desc = KrxWidget {
            p0: lbl.as_ptr(),
            p1: val.as_ptr(),
            x: 2,
            y: 10 + (row as i16) * 13,
            len0: lp as u16,
            len1: (vp + 3) as u16,
            extra: st.tick_div as u16,
            w: 120,
            h: 13,
            a: u8::from(idx == st.mr_idx as usize),
            b: ic,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const desc as usize, 0);
        row += 1;
    }
    rect(api, 0, 62, 128, 2, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 52, (st.list_scroll as u16) * 13, (st.preset_count as u16) * 13, 52);
}

fn spec_peak_jump(api: &KrxApiTable, st: &mut FmState, up: bool) {
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin).max(1) as u32;
    let cur_bin = udiv32(api, (st.freq_10khz.saturating_sub(bmin) as u32) << 6, span).min(63) as usize;
    let mut step = 1usize;
    while step < SPEC_BINS {
        let idx = if up { (cur_bin + step) & 63 } else { (cur_bin + 64 - step) & 63 };
        let v = st.spec[idx];
        if v >= 16 && v >= st.spec[idx.saturating_sub(1)] && v >= st.spec[(idx + 1).min(63)] {
            st.freq_10khz = bmin + ((span * (idx as u32)) >> 6) as u16;
            st.need_tune = 1;
            return;
        }
        step += 1;
    }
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
        VIEWS_SPEC_PEAK => { spec_peak_jump(api, st, st.op_arg != 0); 1 }
        VIEWS_STANDBY_TICK => standby_tick(api, st),
        _ => {
            api.clear();
            if st.view_mode == VIEW_SPECTRUM { draw_spectrum_view(api, st); }
            else { draw_list_view(api, st); }
            1
        }
    }
}

krx_entry!(entry);
