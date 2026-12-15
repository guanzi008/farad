//! P1 Block 2: Zero-Waste File Inspector + 5-Line Side-by-Side Hex/ASCII & Text Viewer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn draw_small(api: &KrxApiTable, x: i16, y: i16, s: &[u8]) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
}

#[inline(never)]
fn hex_nibble(n: u8) -> u8 {
    let v = n & 0xF;
    if v < 10 { b'0' + v } else { b'A' + v - 10 }
}

fn push_hex4(dst: &mut [u8], mut p: usize, v: u16) -> usize {
    let mut s = 12i32;
    while s >= 0 {
        set_byte(dst, p, hex_nibble((v >> s) as u8));
        p += 1;
        s -= 4;
    }
    p
}

fn detect_format(prev: &[u8], icon_id: u8) -> &'static [u8] {
    let mut idx: u8 = 7;
    if prev.len() >= 4 {
        let id = u32::from_le_bytes([
            byte_at(prev, 0),
            byte_at(prev, 1),
            byte_at(prev, 2),
            byte_at(prev, 3),
        ]);
        if id == 0xFE01_DEC0 {
            idx = 0;
        } else if id == 0x3157_464B {
            idx = 1;
        } else if id == 0x4E41_4843 || id == 0x544E_4F43 || id == 0x454E_4F5A {
            idx = 2;
        }
    }
    if idx == 7 {
        idx = if icon_id == kern_sdk::icon::FILE_CFG {
            3
        } else if icon_id == kern_sdk::icon::APP_RADIO {
            4
        } else if icon_id == kern_sdk::icon::FILE_CALIB {
            5
        } else if icon_id == kern_sdk::icon::FILE_LOG {
            6
        } else {
            7
        };
    }
    nth_packed_slice(
        b"KRX2 Package\0KFW Firmware\0ORTF Table\0Kern Config\0VFO State\0Calib Data\0Text / Log\0Binary File\0",
        idx,
    )
}

fn render_detail(api: &KrxApiTable, st: &State) {
    let icon_id = st.entry_at(st.sel).map_or(kern_sdk::icon::FILE_DOC, |e| e.icon_id);
    let prev = subslice(&st.preview, 0, st.preview_len as usize);

    // Compact 1-line metadata strip (status bar already shows filename)
    draw_small(api, 2, 15, detect_format(prev, icon_id));
    let mut sbuf = [0u8; 10];
    let sz = fmt_size(st.detail_size, &mut sbuf);
    api.draw_text(124, 15, sz, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    api.draw_line(2, 17, 123, 17, COLOR_FILL);

    // Full 5-line Hex+ASCII or Text viewer (y = 24, 31, 38, 45, 52)
    if prev.is_empty() {
        draw_small(api, 2, 34, b"(Empty file)");
    } else if st.preview_mode == 0 {
        // 5 rows x 6 bytes = 30 bytes/page with side-by-side ASCII (fits 120 px cleanly)
        let mut row = 0usize;
        while row < 5 {
            let base = row * 6;
            if base >= prev.len() {
                break;
            }
            let y = 24 + (row as i16) * 7;
            let mut lbuf = [0u8; 24];
            let mut p = push_hex4(&mut lbuf, 0, (st.preview_off + base as u32) as u16);
            set_byte(&mut lbuf, p, b' ');
            p += 1;
            let mut col = 0usize;
            while col < 6 && base + col < prev.len() {
                let b = byte_at(prev, base + col);
                set_byte(&mut lbuf, p, hex_nibble(b >> 4));
                set_byte(&mut lbuf, p + 1, hex_nibble(b));
                set_byte(&mut lbuf, p + 2, b' ');
                p += 3;
                col += 1;
            }
            draw_small(api, 2, y, subslice(&lbuf, 0, p.saturating_sub(1)));

            // Side-by-side ASCII column aligned at x = 96
            let mut abuf = [0u8; 6];
            let mut ai = 0usize;
            while ai < 6 && base + ai < prev.len() {
                let b = byte_at(prev, base + ai);
                set_byte(&mut abuf, ai, if b >= 0x20 && b <= 0x7E { b } else { b'.' });
                ai += 1;
            }
            draw_small(api, 96, y, subslice(&abuf, 0, ai));
            row += 1;
        }
    } else {
        // Text/ASCII mode: 5 rows x 28 chars = 140 chars/page
        let mut row = 0usize;
        while row < 5 {
            let base = row * 28;
            if base >= prev.len() {
                break;
            }
            let mut lbuf = [0u8; 28];
            let mut col = 0usize;
            while col < 28 && base + col < prev.len() {
                let b = byte_at(prev, base + col);
                set_byte(&mut lbuf, col, if b >= 0x20 && b <= 0x7E { b } else { b'.' });
                col += 1;
            }
            draw_small(api, 2, 24 + (row as i16) * 7, subslice(&lbuf, 0, col));
            row += 1;
        }
    }

    let page_bytes: u32 = if st.preview_mode == 0 { 30 } else { 140 };
    if st.detail_size > page_bytes {
        api.draw_scrollbar(
            125,
            19,
            34,
            (st.preview_off >> 3).min(65535) as u16,
            ((st.detail_size + 7) >> 3).min(65535) as u16,
            (page_bytes >> 3).max(1) as u16,
        );
    }

    api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
    draw_key_badge(api, 2, 56, b"*", if st.preview_mode == 0 { b"Text" } else { b"Hex" });
    draw_key_badge_right(api, 126, 56, b"M", b"Actions");
}

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    render_detail(api, unsafe { &*(param as *const State) });
    1
}

krx_entry!(page_entry);
