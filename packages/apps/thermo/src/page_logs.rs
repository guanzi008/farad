//! P1 v2 Block 2 (`page_logs`): Persistent `/user/thermo.csv` Status & Scrollable Event Log Ring.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, s: &[u8]) {
    let w = (s.len() as u8).saturating_mul(4).saturating_add(4);
    api.fill_rect(x, y, w, 7, COLOR_FILL);
    api.draw_text(x + 2, y + 5, s, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top summary bar
    let q = push_u16_dec(&mut st.fmt_buf, 0, st.csv_count, 1);
    let q = copy_bytes(&mut st.fmt_buf, q, b" Saved");
    pill(api, 2, 10, subslice(&st.fmt_buf, 0, q));

    let q = copy_bytes(&mut st.fmt_buf, 0, b"Auto: ");
    let q = copy_bytes(&mut st.fmt_buf, q, nth_packed_slice(AUTOLOG_NAMES, st.cfg.autolog_idx & 3));
    txt(api, 125, 15, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

    api.fill_rect(2, 18, 120, 1, COLOR_FILL);

    if st.ring_cnt == 0 {
        txt(api, 64, 33, b"No logs saved yet", ALIGN_CENTER);
        txt(api, 64, 43, b"Press Menu to save", ALIGN_CENTER);
    } else {
        let cnt = (st.ring_cnt as usize).min(LOG_RING_MAX);
        let scroll = (st.log_scroll as usize).min(cnt.saturating_sub(1));
        let rows = (cnt - scroll).min(4);
        let mut r = 0usize;
        while r < rows {
            let age_idx = scroll + r;
            let mut raw_idx = st.ring_head as usize + LOG_RING_MAX * 2 - 1 - age_idx;
            while raw_idx >= LOG_RING_MAX {
                raw_idx -= LOG_RING_MAX;
            }
            let e = unsafe { *st.ring.get_unchecked(raw_idx) };
            let y = 26 + (r as i16) * 8;

            let mut p = push_2d(api, &mut st.fmt_buf, 0, e.hr);
            set_byte(&mut st.fmt_buf, p, b':');
            p = push_2d(api, &mut st.fmt_buf, p + 1, e.min);
            set_byte(&mut st.fmt_buf, p, b':');
            p = push_2d(api, &mut st.fmt_buf, p + 1, e.sec);
            txt(api, 3, y, subslice(&st.fmt_buf, 0, p), ALIGN_LEFT);

            let v_amb = disp_temp(api, st, e.amb_x10 as i32).clamp(-999, 2500) as i16;
            let p = push_signed_fixed1(&mut st.fmt_buf, 0, v_amb, false);
            set_byte(&mut st.fmt_buf, p, if st.cfg.fahr != 0 { b'F' } else { b'C' });
            txt(api, 86, y, subslice(&st.fmt_buf, 0, p + 1), ALIGN_RIGHT);

            pill(api, 92, y - 5, nth_packed_slice(TAG_NAMES, e.tag & 3));
            r += 1;
        }
        if cnt > 4 {
            api.draw_scrollbar(124, 19, 32, scroll as u16, cnt as u16, 4);
        }
    }

    draw_key_badge(api, 2, 55, b"F", b"Auto");
    txt(api, 64, 61, b"0 Clear", ALIGN_CENTER);
    draw_key_badge_right(api, 126, 55, b"M", b"Save");
    0
}

krx_entry!(page_entry);
