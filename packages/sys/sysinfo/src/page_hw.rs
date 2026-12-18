//! P1 v2 Block 1 (`PAGE_HW`): Breathable Silicon, Storage, Calib, Security & MCU UID Section.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_CALIB_VALID, KRX_SYS_INFO_FLAG_HAS_CERT, KRX_SYS_INFO_FLAG_RDP_PROTECTED,
    KrxApiTable, Op, krx_entry, prop, sub,
};
use shared::*;

fn flash_vendor_label(jedec: u32) -> &'static [u8] {
    match (jedec >> 16) as u8 {
        0x85 => b"Puya ",
        0xEF => b"Winb ",
        0xC8 => b"Giga ",
        0x5E => b"Zbit ",
        0x20 => b"XTX ",
        _ => b"SPI ",
    }
}

#[inline(never)]
fn draw_uid_half(api: &KrxApiTable, st: &mut SysInfoState, y: i16, label: &[u8], start: usize) {
    if y >= 6 && y <= 65 {
        let mut p = 0usize;
        let mut i = 0usize;
        while i < 6 {
            if i == 2 || i == 4 {
                set_byte(&mut st.fmt_buf, p, b'-');
                p += 1;
            }
            p = push_hex2(&mut st.fmt_buf, p, byte_at(&st.info.mcu_uid, start + i));
            i += 1;
        }
        kv_row(api, y, label, subslice(&st.fmt_buf, 0, p));
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SysInfoState) };
    let sy = st.cur_y;

    // ── Section: HARDWARE (y = 117..212, 10px pitch) ────────────────────────
    let yhw = 117 - sy;
    if yhw >= 5 && yhw <= 66 {
        let mhz = udiv32(api, api.prop_get32(prop::CPU_HZ), 1_000_000) as u16;
        let p = push_u16_dec(&mut st.fmt_buf, 0, mhz, 1);
        let p = copy_bytes(&mut st.fmt_buf, p, b" MHz");
        sec_hdr(api, yhw, b"HARDWARE", subslice(&st.fmt_buf, 0, p));
    }

    kv_row(api, 128 - sy, b"MCU", cstr(&st.info.mcu));

    let ym = 138 - sy;
    if ym >= 6 && ym <= 65 {
        let mut p = push_u16_dec(&mut st.fmt_buf, 0, st.info.flash_kb, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b"K / ");
        p = push_u16_dec(&mut st.fmt_buf, p, st.info.sram_kb, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b"K");
        kv_row(api, ym, b"Flash/RAM", subslice(&st.fmt_buf, 0, p));
    }

    let yrf = 148 - sy;
    if yrf >= 6 && yrf <= 65 {
        let mut p = copy_bytes(&mut st.fmt_buf, 0, b"BK4829 0x");
        p = push_hex_u32(&mut st.fmt_buf, p, st.rf_chip_id & 0xFFFF, 4);
        kv_row(api, yrf, b"RF IC", subslice(&st.fmt_buf, 0, p));
    }

    let yfl = 158 - sy;
    if yfl >= 6 && yfl <= 65 {
        let j = st.jedec_id & 0x00FF_FFFF;
        let mut p = copy_bytes(&mut st.fmt_buf, 0, flash_vendor_label(j));
        p = copy_bytes(&mut st.fmt_buf, p, b"0x");
        p = push_hex_u32(&mut st.fmt_buf, p, j, 6);
        kv_row(api, yfl, b"NOR Flash", subslice(&st.fmt_buf, 0, p));
    }

    let yfs = 168 - sy;
    if yfs >= 6 && yfs <= 65 {
        let mut p = push_u16_dec(&mut st.fmt_buf, 0, st.fs_used_kb, 1);
        set_byte(&mut st.fmt_buf, p, b'/');
        p = push_u16_dec(&mut st.fmt_buf, p + 1, st.fs_total_kb, 1);
        p = copy_bytes(&mut st.fmt_buf, p, b"K (");
        p = push_u16_dec(&mut st.fmt_buf, p, st.fs_files, 1);
        set_byte(&mut st.fmt_buf, p, b')');
        kv_row(api, yfs, b"KernFS", subslice(&st.fmt_buf, 0, p + 1));
    }

    let ycal = 178 - sy;
    if ycal >= 6 && ycal <= 65 {
        let mut p = if st.has_calib != 0 {
            set_byte(&mut st.fmt_buf, 0, if st.xtal_trim < 0 { b'-' } else { b'+' });
            push_u16_dec(&mut st.fmt_buf, 1, st.xtal_trim.unsigned_abs(), 1)
        } else {
            copy_bytes(&mut st.fmt_buf, 0, b"Default")
        };
        if (st.info.flags & KRX_SYS_INFO_FLAG_CALIB_VALID) != 0 {
            p = copy_bytes(&mut st.fmt_buf, p, b" OK");
        }
        kv_row(api, ycal, b"XTAL Trim", subslice(&st.fmt_buf, 0, p));
    }

    draw_uid_half(api, st, 188 - sy, b"UID High", 0);
    draw_uid_half(api, st, 198 - sy, b"UID Low", 6);

    // ── Section: SECURITY (y = 212..260, 10px pitch) ────────────────────────
    let f = st.info.flags;
    let rdp = (f & KRX_SYS_INFO_FLAG_RDP_PROTECTED) != 0;
    let cal = (f & KRX_SYS_INFO_FLAG_CALIB_VALID) != 0;
    let cert = (f & KRX_SYS_INFO_FLAG_HAS_CERT) != 0;
    let sec_st = api.call_op(Op::SysSec, sub::sys_sec::STATUS as usize, 0, 0);
    let pin_set = (sec_st & 1) != 0;
    sec_hdr(api, 212 - sy, b"SECURITY", if rdp { b"Locked" } else { b"Open" });
    kv_row(api, 223 - sy, b"Flash Lock", if rdp { b"RDP Protected" } else { b"Unlocked" });
    kv_row(api, 233 - sy, b"Calib Seal", if cal { b"Verified OK" } else { b"Default" });
    kv_row(api, 243 - sy, b"Factory Cert", if cert { b"QS-1 Present" } else { b"Not Found" });
    kv_row(api, 253 - sy, b"Passcode", if pin_set { b"Active" } else { b"Not Set" });

    0
}

krx_entry!(page_entry);
