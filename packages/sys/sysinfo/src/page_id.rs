//! P1 v2 Block 2 (`PAGE_ID`): Live Runtime Telemetry (Uptime, Battery, Current, Temp, Stack, Procs).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, KRX_SYS_INFO_FLAG_HAS_GNSS, KRX_SYS_INFO_FLAG_HAS_RGB_BL,
    KRX_SYS_INFO_FLAG_HAS_SI4732, KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, KrxApiTable, krx_entry, prop,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SysInfoState) };
    let sy = st.cur_y;

    // ── Section: RUNTIME (y = 272..337, 10px pitch) ─────────────────────────
    let usb = api.prop_get(prop::USB_CONNECTED) != 0;
    sec_hdr(api, 272 - sy, b"RUNTIME", if usb { b"USB" } else { b"BAT" });

    let yu = 283 - sy;
    if yu >= 6 && yu <= 65 {
        let secs = udiv32(api, api.prop_get32(prop::TICKS_MS), 1000);
        let (mins, s) = udivmod32(api, secs, 60);
        let (h, m) = udivmod32(api, mins.min(5999), 60);
        let mut p = push_u16_dec(&mut st.fmt_buf, 0, h as u16, 2);
        set_byte(&mut st.fmt_buf, p, b':');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, m as u16, 2);
        set_byte(&mut st.fmt_buf, p, b':');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, s as u16, 2);
        kv_row(api, yu, b"Uptime", subslice(&st.fmt_buf, 0, p));
    }

    let yb = 293 - sy;
    if yb >= 6 && yb <= 65 {
        let mv = api.prop_get32(prop::BATT_MV) as u16;
        let vc = udiv32(api, mv as u32, 10) as u16;
        let pct = api.prop_get(prop::BATT_PCT) as u16;
        let mut p = kern_sdk::util::push_fixed2(&mut st.fmt_buf, 0, vc);
        p = copy_bytes(&mut st.fmt_buf, p, b"V  ");
        p = push_u16_dec(&mut st.fmt_buf, p, pct, 1);
        set_byte(&mut st.fmt_buf, p, b'%');
        kv_row(api, yb, b"Battery", subslice(&st.fmt_buf, 0, p + 1));
    }

    let yi = 303 - sy;
    if yi >= 6 && yi <= 65 {
        let ma = api.prop_get32(prop::BATT_MA) as u16;
        let mut p = push_u16_dec(&mut st.fmt_buf, 0, ma, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b" mA");
        if api.prop_get(prop::CHARGING) != 0 {
            p = copy_bytes(&mut st.fmt_buf, p, b" CHG");
        }
        kv_row(api, yi, b"Current", subslice(&st.fmt_buf, 0, p));
    }

    let yt = 313 - sy;
    if yt >= 6 && yt <= 65 {
        let raw = api.prop_get32(prop::MCU_TEMP) as i16;
        let (whole, frac) = udivmod32(api, raw.unsigned_abs() as u32, 10);
        let mut p = 0usize;
        if raw < 0 {
            set_byte(&mut st.fmt_buf, 0, b'-');
            p = 1;
        }
        p = push_u16_dec(&mut st.fmt_buf, p, whole as u16, 1);
        set_byte(&mut st.fmt_buf, p, b'.');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, frac as u16, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b" C");
        kv_row(api, yt, b"Die Temp", subslice(&st.fmt_buf, 0, p));
    }

    let yst = 323 - sy;
    if yst >= 6 && yst <= 65 {
        let free = api.prop_get32(prop::STACK_FREE) as u16;
        let p = push_u16_dec(&mut st.fmt_buf, 0, free, 1);
        let p = copy_bytes(&mut st.fmt_buf, p, b" B");
        kv_row(api, yst, b"Stack Free", subslice(&st.fmt_buf, 0, p));
    }

    let ypr = 333 - sy;
    if ypr >= 6 && ypr <= 65 {
        let cnt = api.prop_get(prop::PROC_COUNT) as u16;
        let p = push_u16_dec(&mut st.fmt_buf, 0, cnt, 1);
        let p = copy_bytes(&mut st.fmt_buf, p, b" active");
        kv_row(api, ypr, b"Processes", subslice(&st.fmt_buf, 0, p));
    }

    let yhw = 343 - sy;
    if yhw >= 6 && yhw <= 65 {
        let fl = st.info.flags;
        let mut p = 0usize;
        let caps: [(u16, &[u8]); 5] = [
            (KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, b"Torch"),
            (KRX_SYS_INFO_FLAG_HAS_RGB_BL, b"RGB"),
            (KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, b"SoftPwr"),
            (KRX_SYS_INFO_FLAG_HAS_GNSS, b"GNSS"),
            (KRX_SYS_INFO_FLAG_HAS_SI4732, b"HF"),
        ];
        let mut i = 0usize;
        while i < caps.len() {
            let (bit, name) = unsafe { *caps.get_unchecked(i) };
            if (fl & bit) != 0 {
                if p > 0 {
                    set_byte(&mut st.fmt_buf, p, b' ');
                    p += 1;
                }
                p = copy_bytes(&mut st.fmt_buf, p, name);
            }
            i += 1;
        }
        if p == 0 {
            p = copy_bytes(&mut st.fmt_buf, 0, b"Standard");
        }
        kv_row(api, yhw, b"Features", subslice(&st.fmt_buf, 0, p));
    }

    0
}

krx_entry!(page_entry);
