//! P1 v2 Block 2 (`page_bearings`): Field Bearing & Checkpoint Log (`/user/foxhunt.csv`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };

    // Top bar: saved count + strongest peak
    let q = push_u16_dec(&mut st.fmt_buf, 0, st.log_seq, 1);
    let q = copy_bytes(&mut st.fmt_buf, q, b" Saved");
    txt(api, 3, 15, subslice(&st.fmt_buf, 0, q), ALIGN_LEFT);

    let q = copy_bytes(&mut st.fmt_buf, 0, b"Best ");
    let q = push_i16(&mut st.fmt_buf, q, st.peak_dbm);
    let q = copy_bytes(&mut st.fmt_buf, q, b"dBm");
    txt(api, 125, 15, subslice(&st.fmt_buf, 0, q), ALIGN_RIGHT);

    api.fill_rect(2, 18, 120, 1, COLOR_FILL);

    if st.log_cnt == 0 {
        txt(api, 64, 33, b"No bearings saved yet", ALIGN_CENTER);
        txt(api, 64, 43, b"Press Menu to mark", ALIGN_CENTER);
    } else {
        let cnt = (st.log_cnt as usize).min(BEARING_MAX);
        // Find strongest reading across saved entries
        let mut best_dbm = -200i16;
        let mut k = 0usize;
        while k < cnt {
            let v = unsafe { (*st.logs.get_unchecked(k)).dbm };
            if v > best_dbm { best_dbm = v; }
            k += 1;
        }

        let scroll = (st.log_scroll as usize).min(cnt.saturating_sub(1));
        let rows = (cnt - scroll).min(4);
        let mut r = 0usize;
        while r < rows {
            let mut raw = st.log_head as usize + BEARING_MAX * 2 - 1 - (scroll + r);
            while raw >= BEARING_MAX { raw -= BEARING_MAX; }
            let e = unsafe { *st.logs.get_unchecked(raw) };
            let y = 26 + (r as i16) * 8;

            // Highlight strongest bearing row
            let is_best = e.dbm == best_dbm;
            if is_best {
                api.fill_rect(2, y - 5, 118, 7, COLOR_FILL);
            }
            let fg = if is_best { COLOR_CLEAR } else { COLOR_FILL };

            // "#seq  deg°"
            set_byte(&mut st.fmt_buf, 0, b'#');
            let p = push_u16_dec(&mut st.fmt_buf, 1, e.seq, 1);
            let p = copy_bytes(&mut st.fmt_buf, p, b"  ");
            let p = push_u16_dec(&mut st.fmt_buf, p, e.deg, 3);
            let p = copy_bytes(&mut st.fmt_buf, p, b" deg");
            api.draw_text(4, y, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, fg, ALIGN_LEFT);

            // S-unit / dBm
            let p = push_i16(&mut st.fmt_buf, 0, e.dbm);
            let p = copy_bytes(&mut st.fmt_buf, p, b"dBm");
            api.draw_text(118, y, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, fg, ALIGN_RIGHT);

            r += 1;
        }
        if cnt > 4 {
            api.draw_scrollbar(124, 19, 32, scroll as u16, cnt as u16, 4);
        }
    }

    draw_key_badge(api, 2, 55, b"0", b"Clear");
    draw_key_badge_right(api, 126, 55, b"M", b"Save");
    0
}

krx_entry!(page_entry);
