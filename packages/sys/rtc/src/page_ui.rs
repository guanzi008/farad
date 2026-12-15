//! P1 v2 Block 0 (`page_ui`): Native Kern Settings Renderer for Date & Time (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, prop};
use shared::*;

fn fmt_tz<'a>(api: &KrxApiTable, q: u8, buf: &'a mut [u8; 24]) -> &'a [u8] {
    let min = ((q.min(104) as i16) - 48) * 15;
    let p = copy_bytes(buf, 0, b"UTC");
    set_byte(buf, p, if min < 0 { b'-' } else { b'+' });
    let abs = min.unsigned_abs();
    let hr = udiv32(api, abs as u32, 60) as u8;
    let rem = (abs as u32 - (hr as u32) * 60) as u8;
    let p = push_2d(api, buf, p + 1, hr);
    set_byte(buf, p, b':');
    let p = push_2d(api, buf, p + 1, rem);
    subslice(buf, 0, p)
}

fn edit_arrows(is_sel: bool, editing: u8, val: i16, lo: i16, hi: i16) -> u8 {
    let mut fl = u8::from(is_sel);
    if is_sel && editing != 0 {
        fl |= FLAG_OUTLINE;
        if val > lo {
            fl |= FLAG_ARROW_LEFT;
        }
        if val < hi {
            fl |= FLAG_ARROW_RIGHT;
        }
    }
    fl
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut RtcState) };
    let sy = st.cur_y;
    let sel = st.sel;
    let anim = st.anim_tick;

    match st.view {
        VIEW_MAIN => {
            let live = rtc_read(api);
            let sync = api.prop_get(prop::RTC_SYNC);
            let tz = api.prop_get(prop::TZ_QUARTER);
            let total = 4 + st.has_gnss;

            let mut row = 0u8;
            while row < total {
                let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
                let is_sel = row == sel;
                let mut fl = u8::from(is_sel);
                let (lbl, val): (&[u8], &[u8]) = match row {
                    0 => {
                        fl |= FLAG_CHEVRON;
                        let p = push_2d(api, &mut st.fmt_buf, 0, byte_at(&live, 4).min(23));
                        set_byte(&mut st.fmt_buf, p, b':');
                        let p = push_2d(api, &mut st.fmt_buf, p + 1, byte_at(&live, 5).min(59));
                        set_byte(&mut st.fmt_buf, p, b':');
                        let p = push_2d(api, &mut st.fmt_buf, p + 1, byte_at(&live, 6).min(59));
                        (b"Time", subslice(&st.fmt_buf, 0, p))
                    }
                    1 => {
                        fl |= FLAG_CHEVRON;
                        let yr = ((byte_at(&live, 0) as u16) | ((byte_at(&live, 1) as u16) << 8)).max(2026);
                        let p = push_u16_dec(&mut st.fmt_buf, 0, yr, 4);
                        set_byte(&mut st.fmt_buf, p, b'-');
                        let p = push_2d(api, &mut st.fmt_buf, p + 1, byte_at(&live, 2).clamp(1, 12));
                        set_byte(&mut st.fmt_buf, p, b'-');
                        let p = push_2d(api, &mut st.fmt_buf, p + 1, byte_at(&live, 3).clamp(1, 31));
                        (b"Date", subslice(&st.fmt_buf, 0, p))
                    }
                    2 => {
                        fl = edit_arrows(is_sel, st.editing, tz as i16, 0, 104);
                        (b"Timezone", fmt_tz(api, tz, &mut st.fmt_buf))
                    }
                    3 => {
                        fl |= FLAG_TOGGLE | if (sync & 1) != 0 { FLAG_TOGGLE_ON } else { 0 };
                        (b"Sync via Wire", b"")
                    }
                    _ => {
                        fl |= FLAG_TOGGLE | if (sync & 2) != 0 { FLAG_TOGGLE_ON } else { 0 };
                        (b"Sync via GPS", b"")
                    }
                };
                draw_row(api, y, lbl, val, fl, anim);
                row += 1;
            }
        }
        VIEW_TIME => {
            let live_sec = if st.sec_touched != 0 {
                st.ed_sec
            } else {
                byte_at(&rtc_read(api), 6).min(59)
            };
            let vals = [st.ed_hr, st.ed_min, live_sec];
            let maxs = [23i16, 59, 59];
            const LBLS: &[u8] = b"Hour\0Minute\0Second\0Apply Time\0";
            let mut row = 0u8;
            while row < 4 {
                let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
                let is_sel = row == sel;
                let (fl, val): (u8, &[u8]) = if row < 3 {
                    let v = unsafe { *vals.get_unchecked(row as usize) };
                    let fl = edit_arrows(is_sel, st.editing, v as i16, 0, unsafe { *maxs.get_unchecked(row as usize) });
                    let p = push_2d(api, &mut st.fmt_buf, 0, v);
                    (fl, subslice(&st.fmt_buf, 0, p))
                } else {
                    (u8::from(is_sel) | FLAG_CHEVRON, b"")
                };
                draw_row(api, y, nth_packed_slice(LBLS, row), val, fl, anim);
                row += 1;
            }
        }
        VIEW_DATE => {
            const LBLS: &[u8] = b"Year\0Month\0Day\0Apply Date\0";
            let dim = days_in_mon(api, st.ed_year, st.ed_mon) as i16;
            let mut row = 0u8;
            while row < 4 {
                let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
                let is_sel = row == sel;
                let (fl, val): (u8, &[u8]) = match row {
                    0 => {
                        let p = push_u16_dec(&mut st.fmt_buf, 0, st.ed_year, 4);
                        (edit_arrows(is_sel, st.editing, st.ed_year as i16, 2026, 2099), subslice(&st.fmt_buf, 0, p))
                    }
                    1 => (
                        edit_arrows(is_sel, st.editing, st.ed_mon as i16, 1, 12),
                        nth_packed_slice(MONTHS, st.ed_mon.saturating_sub(1).min(11)),
                    ),
                    2 => {
                        let p = push_2d(api, &mut st.fmt_buf, 0, st.ed_day);
                        (edit_arrows(is_sel, st.editing, st.ed_day as i16, 1, dim), subslice(&st.fmt_buf, 0, p))
                    }
                    _ => (u8::from(is_sel) | FLAG_CHEVRON, b""),
                };
                draw_row(api, y, nth_packed_slice(LBLS, row), val, fl, anim);
                row += 1;
            }
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
