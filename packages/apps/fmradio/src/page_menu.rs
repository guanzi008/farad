//! P1 v2 Block 2 (`PAGE_MENU`): Native Farad Settings-Style `KRX_WIDGET_MENU_ITEM` UI
//! (animated toggles, chevrons, value pills, 8x8 icons, scrollbar — zero clunky modals!).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, TUNER_CFG_MONO, TUNER_CFG_SOFT_MUTE_LOW, krx_entry, nth_packed_slice, sub,
};
use shared::*;

const FLAG_SELECTED: u8 = 1 << 0;
const FLAG_CHEVRON: u8 = 1 << 1;
const FLAG_TOGGLE: u8 = 1 << 3;

const LABELS: &[u8] = b"Stations\0Spectrum\0Signal Lab\0Auto-Scan\0Save\0Rename\0Standby RX\0Bg Play\0Band\0Step\0Audio\0Force Mono\0Soft-Mute\0Seek Sens\0Meters\0Sleep\0";

/// 16 bold, filled, semantically accurate 8x8 FM menu icons (zero `/sys/icons.icn` dependency).
static MENU_ICONS: [[u8; 8]; 16] = [
    [0x7E, 0x7E, 0x7E, 0x7E, 0x7E, 0x66, 0x42, 0x00], // 0: Stations (filled bookmark)
    [0x00, 0x18, 0x18, 0x5A, 0x5A, 0xDB, 0xDB, 0xFF], // 1: Spectrum (filled bars)
    [0x18, 0x24, 0x24, 0x42, 0x81, 0x00, 0xFF, 0xFF], // 2: Signal Lab (scope wave)
    [0x3C, 0x7E, 0x66, 0x66, 0x7E, 0x3C, 0x0E, 0x06], // 3: Auto-Scan (filled magnifier)
    [0xFE, 0xD6, 0xD6, 0xFE, 0xC6, 0xC6, 0xFE, 0x00], // 4: Save (filled floppy)
    [0x06, 0x0F, 0x1E, 0x3C, 0x78, 0xF0, 0xE0, 0x00], // 5: Rename (filled pencil)
    [0x42, 0xA5, 0x99, 0x18, 0x18, 0x3C, 0x3C, 0x7E], // 6: Standby RX (filled tower)
    [0x3C, 0x7E, 0xE7, 0xC3, 0xE7, 0xE7, 0x66, 0x00], // 7: Bg Play (filled headphones)
    [0x3C, 0x7E, 0xDB, 0xFF, 0xFF, 0xDB, 0x7E, 0x3C], // 8: Band (filled globe)
    [0x00, 0x24, 0x66, 0xFF, 0xFF, 0x66, 0x24, 0x00], // 9: Step (filled <-> arrows)
    [0x0E, 0x1E, 0x1A, 0x18, 0x18, 0x78, 0xF8, 0x70], // 10: Audio (filled music note)
    [0x3C, 0x7E, 0xFF, 0xE7, 0xE7, 0xFF, 0x7E, 0x3C], // 11: Force Mono (filled circle)
    [0x18, 0x38, 0xFA, 0xFD, 0xFA, 0x38, 0x18, 0x00], // 12: Soft-Mute (filled spk off)
    [0x1C, 0x38, 0x70, 0xFE, 0x7C, 0x38, 0x10, 0x00], // 13: Seek Sens (filled bolt)
    [0x3C, 0x7E, 0xE7, 0xD7, 0xCF, 0xFF, 0x7E, 0x00], // 14: Meters (filled gauge)
    [0x1C, 0x38, 0x70, 0x70, 0x70, 0x3C, 0x1F, 0x00], // 15: Sleep (filled crescent moon)
];

#[inline(never)]
fn draw_bmp8(api: &KrxApiTable, x: i16, y: i16, bmp: &[u8; 8], col: u8) {
    let a0 = (sub::gfx_draw::BITMAP as usize)
        | ((col as usize) << 8)
        | (8usize << 16)
        | (8usize << 24);
    let a1 = ((x as u16) as usize) | (((y as u16) as usize) << 16);
    let _ = api.call_op(Op::GfxDraw, a0, a1, bmp.as_ptr() as usize);
}

#[inline(never)]
fn draw_row(api: &KrxApiTable, y: i16, lbl: &[u8], val: &[u8], flags: u8, ic_idx: usize, anim: u16) {
    // Draw native rounded capsule, toggle, chevron, and right-aligned value pill with empty title
    let desc = KrxWidget {
        p0: core::ptr::null(),
        p1: val.as_ptr(),
        x: 2,
        y,
        len0: 0,
        len1: val.len() as u16,
        extra: anim,
        w: 120,
        h: 13,
        a: flags,
        b: 0,
        _pad: [0; 2],
    };
    let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const desc as usize, 0);
    // Exact native `draw_list_row` geometry: 8x8 icon at (5, y+2), MuMatrix label at (16, y+9)
    let col = if (flags & FLAG_SELECTED) != 0 { COLOR_CLEAR } else { COLOR_FILL };
    draw_bmp8(api, 5, y + 2, &MENU_ICONS[ic_idx & 15], col);
    api.draw_text(16, y + 9, lbl, FONT_MUMATRIX, col, ALIGN_LEFT);
}

fn render_menu(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.menu_top + row;
        if idx >= MENU_ITEMS { break; }
        const VALS: &[u8] = b"EU\0Wide\0JP\0OIRT\0Full\050k\0100k\0200k\050u\075u\0RAW\0Bass\016dB\014dB\012dB\010dB\0Off\0Norm\0DX\0Local\0Quiet\02.5Hz\05Hz\0Off\015m\030m\045m\060m\0";
        let mut flags = if idx == st.menu_sel { FLAG_SELECTED } else { 0 };
        let vi: u8 = match idx {
            0 | 1 | 2 | 5 => { flags |= FLAG_CHEVRON; 255 }
            6 => { flags |= FLAG_TOGGLE | (u8::from(st.standby_en != 0) << 4); 255 }
            7 => { flags |= FLAG_TOGGLE | (u8::from(st.bg_listen != 0) << 4); 255 }
            8 => st.cfg.band.min(4),
            9 => 5 + u8::from(st.cfg.step_10khz >= 10) + u8::from(st.cfg.step_10khz >= 20),
            10 => 8 + (st.audio_prof & 3),
            11 => { flags |= FLAG_TOGGLE | (u8::from((st.cfg.flags & TUNER_CFG_MONO) != 0) << 4); 255 }
            12 => if (st.cfg.flags & TUNER_CFG_SOFT_MUTE_LOW) != 0 { 16 } else { 12 + (st.cfg.soft_mute_atten & 3) },
            13 => 17 + st.seek_sens.min(2),
            14 => 20 + st.poll_mode.min(2),
            15 => 23 + (st.sleep_min >> 4).min(4),
            _ => 255,
        };
        let val = if vi == 255 { b"" } else { nth_packed_slice(VALS, vi) };
        draw_row(
            api,
            10 + (row as i16) * 13,
            nth_packed_slice(LABELS, idx),
            val,
            flags,
            idx as usize,
            st.tick_div as u16,
        );
        row += 1;
    }
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 52, (st.menu_top as u16) * 13, (MENU_ITEMS as u16) * 13, 52);
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        MENU_RENDER => render_menu(api, st),
        MENU_STEP => {
            st.menu_sel = if st.op_arg != 0 {
                if st.menu_sel + 1 >= MENU_ITEMS { 0 } else { st.menu_sel + 1 }
            } else if st.menu_sel == 0 { MENU_ITEMS - 1 } else { st.menu_sel - 1 };
            if st.menu_sel < st.menu_top { st.menu_top = st.menu_sel; }
            else if st.menu_sel >= st.menu_top + 4 { st.menu_top = st.menu_sel - 3; }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
