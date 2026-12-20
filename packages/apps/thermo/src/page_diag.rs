//! P1 v2 Block 3 (`page_diag`): Human-Readable Sensor, Heat Model & 1-Hour Forecast Details.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn row_kv(api: &KrxApiTable, y: i16, k: &[u8], v: &[u8]) {
    api.draw_text(4, y, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(124, y, v, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    let unit = if st.cfg.fahr != 0 { b'F' } else { b'C' };

    // Row 0: Raw Sensor & Radio Self-Heating
    let v_die = disp_raw(api, st, st.chip_x10) as i16;
    let v_heat = disp_delta(api, st, -st.heat_x10) as i16;
    let q = push_signed_fixed1(&mut st.fmt_buf, 0, v_die, false);
    set_byte(&mut st.fmt_buf, q, unit);
    let q = copy_bytes(&mut st.fmt_buf, q + 1, b" (");
    let q = push_signed_fixed1(&mut st.fmt_buf, q, v_heat, true);
    set_byte(&mut st.fmt_buf, q, b')');
    row_kv(api, 16, b"Sensor", subslice(&st.fmt_buf, 0, q + 1));

    // Row 1: Warm-Up Model State
    let ftxt = nth_packed_slice(b"Settling\0Active\0Restored\0Cold Model\0", st.fit_status & 3);
    row_kv(api, 24, b"Warm-Up", ftxt);

    // Row 2: 1-Hour Forecast from Trend
    let tr = sdiv_round(api, st.ta - st.tb, 437);
    if tr > -3 && tr < 3 {
        row_kv(api, 32, b"In 1 Hour", b"Steady");
    } else {
        let proj = disp_temp(api, st, st.sm_x10 + tr) as i16;
        let q = copy_bytes(&mut st.fmt_buf, 0, b"~");
        let q = push_signed_fixed1(&mut st.fmt_buf, q, proj, false);
        set_byte(&mut st.fmt_buf, q, unit);
        row_kv(api, 32, b"In 1 Hour", subslice(&st.fmt_buf, 0, q + 1));
    }

    // Row 3: Comfort Zone & Spread
    let cur_c = st.sm_x10 + st.cfg.ofs_x10 as i32;
    row_kv(api, 40, b"Feeling", comfort_name(cur_c));

    // Row 4: Radio Model & Uptime
    let mname = nth_packed_slice(MODEL_NAMES, active_model(st) & 3);
    let up_m = udiv32(api, st.uptime_s, 60).min(9999) as u16;
    let q = copy_bytes(&mut st.fmt_buf, 0, mname);
    let q = copy_bytes(&mut st.fmt_buf, q, b" ");
    let q = push_u16_dec(&mut st.fmt_buf, q, up_m, 1);
    let q = copy_bytes(&mut st.fmt_buf, q, b" min");
    row_kv(api, 48, b"Radio", subslice(&st.fmt_buf, 0, q));

    // Clean bottom hints
    draw_key_badge(api, 2, 55, b"0", b"Recalc");
    draw_key_badge_right(api, 126, 55, b"EX", b"Back");
    0
}

krx_entry!(page_entry);
