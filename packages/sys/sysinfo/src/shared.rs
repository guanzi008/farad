//! Shared State & Helpers for `sysinfo.krx` (Pure Read-Only Continuous Radio & Regulatory Info).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice, udiv32,
};
use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, KrxSysInfo, Op};

pub const PAGE_TOP: u8 = 0;
pub const PAGE_HW: u8 = 1;
pub const PAGE_ID: u8 = 2;
pub const PAGE_REG: u8 = 3;

/// Total continuous scroll height (`y = 9..62` = `53 px` viewport).
pub const CONTENT_H: i16 = 518;
pub const VIEW_H: i16 = 53;
pub const MAX_SCROLL: i16 = CONTENT_H - VIEW_H;

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

pub fn udivmod32(api: &KrxApiTable, n: u32, d: u32) -> (u32, u32) {
    let mut rem = 0u32;
    let q = api.call_op(Op::SysDiv, n as usize, d as usize, &raw mut rem as usize) as u32;
    (q, rem)
}

pub fn cstr(b: &[u8]) -> &[u8] {
    let mut n = 0usize;
    while n < b.len() && byte_at(b, n) != 0 {
        n += 1;
    }
    while n > 0 && byte_at(b, n - 1) <= b' ' {
        n -= 1;
    }
    let mut s = 0usize;
    while s < n && byte_at(b, s) <= b' ' {
        s += 1;
    }
    subslice(b, s, n)
}

pub fn push_hex2(dst: &mut [u8], off: usize, v: u8) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    if off + 2 <= dst.len() {
        set_byte(dst, off, byte_at(HEX, ((v >> 4) & 0xF) as usize));
        set_byte(dst, off + 1, byte_at(HEX, (v & 0xF) as usize));
    }
    off + 2
}

pub fn push_hex_u32(dst: &mut [u8], mut off: usize, v: u32, nibbles: u8) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut i = nibbles as i32;
    while i > 0 && off < dst.len() {
        i -= 1;
        set_byte(dst, off, byte_at(HEX, ((v >> (i * 4)) & 0xF) as usize));
        off += 1;
    }
    off
}

/// Editorial section header: crisp 2x5 accent bar + uppercase title + right tag + hairline.
#[inline(never)]
pub fn sec_hdr(api: &KrxApiTable, y: i16, title: &[u8], tag: &[u8]) {
    if y >= 5 && y <= 66 {
        api.fill_rect(4, y - 5, 2, 5, COLOR_FILL);
        api.draw_text(8, y, title, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        if !tag.is_empty() {
            api.draw_text(120, y, tag, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        api.draw_line(4, y + 2, 120, y + 2, COLOR_FILL);
    }
}

/// Breathable left-key / right-justified value row (`10 px` pitch, `4 px` margins).
#[inline(never)]
pub fn kv_row(api: &KrxApiTable, y: i16, k: &[u8], v: &[u8]) {
    if y >= 6 && y <= 65 {
        api.draw_text(4, y, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        api.draw_text(120, y, v, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }
}

#[repr(C, align(4))]
pub struct SysInfoState {
    pub info: KrxSysInfo,
    pub jedec_id: u32,
    pub rf_chip_id: u32,
    pub radio_id: u32,
    pub fs_used_kb: u16,
    pub fs_total_kb: u16,
    pub fs_files: u16,
    pub owner: [u8; 12],
    pub tag: [u8; 8],
    pub model_idx: u8,
    pub has_calib: u8,
    pub xtal_trim: i16,
    pub cur_y: i16,
    pub target_y: i16,
    pub tick_ctr: u16,
    pub repeat_ms: u16,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub ok: u8,
    pub probed: u8,
    pub fmt_buf: [u8; 44],
}

impl SysInfoState {
    pub const fn new() -> Self {
        Self {
            info: unsafe { core::mem::zeroed() },
            jedec_id: 0,
            rf_chip_id: 0,
            radio_id: 0,
            fs_used_kb: 0,
            fs_total_kb: 0,
            fs_files: 0,
            owner: [0; 12],
            tag: [0; 8],
            model_idx: 0,
            has_calib: 0,
            xtal_trim: 0,
            cur_y: 0,
            target_y: 0,
            tick_ctr: 0,
            repeat_ms: 0,
            held_key: 0,
            repeat_steps: 0,
            ok: 0,
            probed: 0,
            fmt_buf: [0; 44],
        }
    }
}
