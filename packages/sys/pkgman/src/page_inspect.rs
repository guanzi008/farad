//! P1 Block 1 (`page_inspect.rs`): Package Info & Interactive 2-Column Permissions (✓ / ×).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

const CAP_SHORT: &[u8] = b"\
Radio RX\0\
Radio TX\0\
FS Read\0\
FS Write\0\
FS Admin\0\
Display\0\
Serial\0\
Power\0\
Audio\0\
Keypad\0\
Tasks\0\
HW Bus\0\
Calib\0\
Prefs\0";

/// Crisp 5x5 checkmark (`✓`) and cross (`×`) glyphs drawn with 2 lines each.
#[inline(never)]
fn draw_status_mark(api: &KrxApiTable, x: i16, y: i16, ok: bool, color: u8) {
    if ok {
        api.draw_line(x, y + 2, x + 1, y + 3, color);
        api.draw_line(x + 1, y + 3, x + 4, y, color);
    } else {
        api.draw_line(x, y, x + 4, y + 4, color);
        api.draw_line(x + 4, y, x, y + 4, color);
    }
}

fn page_entry(_op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let it = &st.detail;
    let sy = st.det_cur_y;
    let mut buf = [0u8; 32];

    // ── Section: PACKAGE INFO (y = 64..118) ─────────────────────────────────
    if sy < 124 && sy + 64 >= 58 {
        sec_hdr(api, 64 - sy, b"PACKAGE INFO", b"");

        let p = copy_bytes(&mut buf, 0, b"/apps/");
        let p = copy_bytes(&mut buf, p, cstr(&it.file));
        kv_row(api, 75 - sy, b"Path", subslice(&buf, 0, p));

        let tname = nth_packed_slice(
            b"User App\0Service\0Daemon\0Driver\0System Mod\0",
            it.exec_type.saturating_sub(1).min(4),
        );
        kv_row(api, 85 - sy, b"Type", tname);

        let pname = nth_packed_slice(
            b"N0 Fixed\0P0 Leaf\0N1 Native\0P1 Paged\0",
            it.profile.wrapping_sub(0x10).min(3),
        );
        let pp = copy_bytes(&mut buf, 0, pname);
        let pp = copy_bytes(&mut buf, pp, b" v");
        let pp = push_u16_dec(&mut buf, pp, it.abi as u16, false);
        kv_row(api, 95 - sy, b"Runtime", subslice(&buf, 0, pp));

        let sp = push_u32(api, &mut buf, 0, it.size);
        let sp = copy_bytes(&mut buf, sp, b" B");
        kv_row(api, 105 - sy, b"Size", subslice(&buf, 0, sp));

        let cp = push_hex32(&mut buf, 0, it.crc32);
        kv_row(api, 115 - sy, b"CRC-32", subslice(&buf, 0, cp));
    }

    // ── Section: 2-Column Interactive PERMISSIONS (y = 128..204) ────────────
    if sy + 64 >= 122 {
        let n_caps = count_caps(it.caps);
        let p = push_u16_dec(&mut buf, 0, n_caps as u16, false);
        let p = copy_bytes(&mut buf, p, b"/14");
        sec_hdr(api, 128 - sy, b"PERMISSIONS", subslice(&buf, 0, p));

        let mut ci = 0usize;
        while ci < CAP_COUNT {
            let row = (ci >> 1) as i16;
            let col = (ci & 1) as i16;
            let y = 134 + row * 10 - sy;
            if y >= 2 && y <= 63 {
                let x = if col == 0 { 4i16 } else { 64i16 };
                let bit = unsafe { *CAP_BITS.get_unchecked(ci) };
                let ok = (it.caps & (1u32 << bit)) != 0;
                let req = (it.req_caps & (1u32 << bit)) != 0;
                let focused = st.btn == (2 + ci as u8);
                let fg = if focused {
                    api.fill_rect(x - 1, y, 58, 9, COLOR_FILL);
                    api.clear_corners(x - 1, y, 58, 9);
                    COLOR_CLEAR
                } else {
                    if req && !ok {
                        api.draw_rect(x - 1, y, 58, 9, COLOR_FILL);
                        api.clear_corners(x - 1, y, 58, 9);
                    }
                    COLOR_FILL
                };
                draw_status_mark(api, x + 1, y + 2, ok, fg);
                api.draw_text(
                    x + 9,
                    y + 6,
                    nth_packed_slice(CAP_SHORT, ci as u8),
                    FONT_TOMTHUMB,
                    fg,
                    ALIGN_LEFT,
                );
            }
            ci += 1;
        }
    }
    0
}

krx_entry!(page_entry);
