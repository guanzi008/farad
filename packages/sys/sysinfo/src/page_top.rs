//! P1 v2 Block 0 (`PAGE_TOP`): Borderless Editorial Header & Identity Section.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KRX_SYS_INFO_FLAG_HAS_CERT, KrxApiTable, krx_entry, prop,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SysInfoState) };
    let sy = st.cur_y;

    // ── Editorial Hero Header (y = 12..32, zero outer box) ──────────────────
    let y0 = 20 - sy;
    if y0 >= 4 && y0 <= 66 {
        let model = cstr(&st.info.model);
        let title = if model.is_empty() { b"Farad Radio" } else { model };
        api.draw_text(4, y0, title, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

        let mut p = copy_bytes(&mut st.fmt_buf, 0, b"v");
        p = push_u16_dec(&mut st.fmt_buf, p, st.info.fw_major as u16, 1);
        set_byte(&mut st.fmt_buf, p, b'.');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, st.info.fw_minor as u16, 1);
        set_byte(&mut st.fmt_buf, p, b'.');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, st.info.fw_patch as u16, 1);
        // Subtle inverted version pill on the right
        let pw = (p as i16) * 4 + 4;
        api.fill_rect(120 - pw, y0 - 6, pw as u8, 7, COLOR_FILL);
        api.draw_text(118, y0 - 1, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
    }

    let y1 = 29 - sy;
    if y1 >= 5 && y1 <= 66 {
        let mut b = copy_bytes(&mut st.fmt_buf, 0, cstr(&st.info.git_hash));
        let dt = cstr(&st.info.build_date);
        if !dt.is_empty() {
            set_byte(&mut st.fmt_buf, b, b' ');
            b = copy_bytes(&mut st.fmt_buf, b + 1, dt);
        }
        api.draw_text(4, y1, subslice(&st.fmt_buf, 0, b), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

        let mut r = copy_bytes(&mut st.fmt_buf, 0, b"ABI ");
        r = push_u16_dec(&mut st.fmt_buf, r, api.prop_get(prop::OS_VERSION) as u16, 1);
        api.draw_text(120, y1, subslice(&st.fmt_buf, 0, r), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }

    // ── Section: IDENTITY (y = 42..108, 10px row pitch) ─────────────────────
    let bv = cstr(&st.info.boot_ver);
    sec_hdr(api, 42 - sy, b"IDENTITY", bv);

    let own = cstr(&st.owner);
    kv_row(api, 53 - sy, b"Owner", if own.is_empty() { b"(unset)" } else { own });

    let tag = cstr(&st.tag);
    kv_row(api, 63 - sy, b"Tag", if tag.is_empty() { b"-" } else { tag });

    let yid = 73 - sy;
    if yid >= 6 && yid <= 65 {
        let mut p = copy_bytes(&mut st.fmt_buf, 0, b"#");
        let (hi, lo) = udivmod32(api, st.radio_id, 10_000);
        if hi > 0 {
            p = push_u16_dec(&mut st.fmt_buf, p, hi as u16, 1);
            p = push_u16_dec(&mut st.fmt_buf, p, lo as u16, 4);
        } else {
            p = push_u16_dec(&mut st.fmt_buf, p, lo as u16, 1);
        }
        kv_row(api, yid, b"Radio ID", subslice(&st.fmt_buf, 0, p));
    }

    kv_row(api, 83 - sy, b"Serial", cstr(&st.info.serial));

    let ymac = 93 - sy;
    if ymac >= 6 && ymac <= 65 {
        let mut p = 0usize;
        let mut i = 0usize;
        while i < 6 {
            if i > 0 {
                set_byte(&mut st.fmt_buf, p, b':');
                p += 1;
            }
            p = push_hex2(&mut st.fmt_buf, p, byte_at(&st.info.mac, i));
            i += 1;
        }
        kv_row(api, ymac, b"MAC", subslice(&st.fmt_buf, 0, p));
    }

    let yqs = 103 - sy;
    if yqs >= 6 && yqs <= 65 {
        let has_cert = (st.info.flags & KRX_SYS_INFO_FLAG_HAS_CERT) != 0;
        let qlen = (st.info.qs1_len as usize).min(17);
        let p = if !has_cert {
            copy_bytes(&mut st.fmt_buf, 0, b"(no cert)")
        } else if st.info.qs1_status == 1 || qlen == 0 {
            copy_bytes(&mut st.fmt_buf, 0, b"(invalid)")
        } else {
            let mut k = copy_bytes(&mut st.fmt_buf, 0, subslice(&st.info.qs1, 0, qlen));
            if st.info.qs1_status == 2 {
                k = copy_bytes(&mut st.fmt_buf, k, b" OK");
            }
            k
        };
        kv_row(api, yqs, b"QS-1", subslice(&st.fmt_buf, 0, p));
    }

    0
}

krx_entry!(page_entry);
