//! P1 v2 Block 4 (`page_calib`): Reference Thermometer Calibration Wizard (Matoz 11x12).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
};
use shared::*;

#[inline(never)]
fn dt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], a: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, a);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let unit = if st.cfg.fahr != 0 { b'F' } else { b'C' };

    dt(api, 64, 15, b"Set Reference Temp", ALIGN_CENTER);

    let ref_disp = disp_raw(api, st, st.cal_target_x10 as i32);
    draw_matoz_temp(api, st.font_off, 64, 19, ref_disp, st.cfg.fahr != 0);

    api.fill_rect(6, 35, 116, 1, COLOR_FILL);

    let v_now = disp_temp(api, st, st.sm_x10) as i16;
    let q = copy_bytes(&mut st.fmt_buf, 0, b"Now ");
    let q = push_signed_fixed1(&mut st.fmt_buf, q, v_now, false);
    set_byte(&mut st.fmt_buf, q, unit);
    dt(api, 6, 44, subslice(&st.fmt_buf, 0, q + 1), ALIGN_LEFT);

    let new_ofs = disp_delta(api, st, (st.cal_target_x10 as i32 - st.sm_x10).clamp(-50, 50)) as i16;
    let q = copy_bytes(&mut st.fmt_buf, 0, b"Offset ");
    let q = push_signed_fixed1(&mut st.fmt_buf, q, new_ofs, true);
    set_byte(&mut st.fmt_buf, q, unit);
    dt(api, 122, 44, subslice(&st.fmt_buf, 0, q + 1), ALIGN_RIGHT);

    draw_key_badge(api, 2, 55, b"0", b"Reset");
    draw_key_badge_right(api, 126, 55, b"M", b"Save");
    0
}

krx_entry!(page_entry);
