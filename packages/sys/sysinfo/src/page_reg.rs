//! P1 v2 Block 3 (`PAGE_REG`): Borderless Editorial Regulatory Marks (FCC & CE) & Compliance Notice.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

const FCC_BMP: [u8; 22] = [
    0xF8, 0xFC, 0xF9, 0xFE, 0xC3, 0x9E, 0xF3, 0x3C, 0xF3, 0x30, 0xC3, 0x30,
    0xC3, 0x30, 0xC3, 0x3C, 0xC3, 0x9E, 0xC1, 0xFE, 0xC0, 0xFC,
];

const CE_BMP: [u8; 20] = [
    0x3C, 0x7C, 0x7C, 0xFC, 0xC0, 0xC0, 0xC0, 0xC0, 0xC0, 0xF8, 0xC0, 0xF8,
    0xC0, 0xC0, 0xC0, 0xC0, 0x7C, 0xFC, 0x3C, 0x7C,
];

fn starts_with(hay: &[u8], pfx: &[u8]) -> bool {
    if hay.len() < pfx.len() {
        return false;
    }
    let mut i = 0usize;
    while i < pfx.len() {
        if byte_at(hay, i) != byte_at(pfx, i) {
            return false;
        }
        i += 1;
    }
    true
}

fn model_fcc_id(st: &SysInfoState) -> &'static [u8] {
    let m = cstr(&st.info.model);
    if st.model_idx == 3 || starts_with(m, b"UV-K10") {
        b"XBPUV-K10"
    } else if st.model_idx == 1 || starts_with(m, b"UV-K5") {
        b"XBPUV-K5"
    } else {
        b"XBPUV-K1"
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SysInfoState) };
    let sy = st.cur_y;
    let fcc = model_fcc_id(st);

    // ── Section: REGULATORY (y = 358..514) ──────────────────────────────────
    sec_hdr(api, 358 - sy, b"REGULATORY", fcc);

    // Borderless FCC monogram block
    let yf = 366 - sy;
    if yf + 19 >= 9 && yf <= 62 {
        api.draw_bitmap(4, yf + 3, 15, 11, &FCC_BMP);
        api.draw_text(24, yf + 8, b"FCC Part 15B / 97", FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
        let p = copy_bytes(&mut st.fmt_buf, 0, b"FCC ID: ");
        let p = copy_bytes(&mut st.fmt_buf, p, fcc);
        api.draw_text(24, yf + 16, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    // Borderless CE conformity block
    let yc = 390 - sy;
    if yc + 19 >= 9 && yc <= 62 {
        api.draw_bitmap(4, yc + 4, 14, 10, &CE_BMP);
        api.draw_text(24, yc + 8, b"CE RED 2014/53/EU", FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
        api.draw_text(24, yc + 16, b"SAR EN 62209-1528", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    // Breathable 9px compliance & safety notice
    const LINES: &[u8] = b"\
Complies with FCC Part 15.\0\
No harmful interference.\0\
Must accept interference.\0\
Mods void user authority.\0\
Hold TX 25mm from face.\0\
Use belt clip body-worn.\0\
Temp 0-40C, alt < 2000m.\0\
Amateur license to TX.\0\
Never TX without antenna.\0\
Use approved Li-Ion pack.\0";

    let mut i = 0u8;
    while i < 10 {
        let yl = 422 + (i as i16) * 9 - sy;
        if yl >= 6 && yl <= 65 {
            api.draw_text(4, yl, nth_packed_slice(LINES, i), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
        i += 1;
    }

    0
}

krx_entry!(page_entry);
