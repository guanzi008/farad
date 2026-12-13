//! Shared state and zero-reloc helpers for `pkgman.mod` (P1 paged, 0-lag SRAM cache).
#![allow(dead_code)]

use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, div_rem_10_u16};

pub const CACHE_CAP: usize = 24;
pub const WINDOW_ROWS: usize = 4;
pub const LIST_TOP_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;
pub const MODAL_CONFIRM_DEL: u8 = 1;

pub const CMD_SCAN_STEP: u32 = 0;
pub const CMD_SCAN_DETAIL: u32 = 1;

/// Full 14-capability table inspected in Package Detail (no truncation!).
pub const CAP_COUNT: usize = 14;
pub const CAP_BITS: [u8; CAP_COUNT] = [0, 1, 2, 3, 4, 5, 6, 10, 12, 18, 19, 22, 24, 25];

/// Compact cached row metadata (`24 B` × `24` = `576 B`): zero flash reads on scroll!
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PkgSummary {
    pub name: [u8; 16], // 16 B: NUL-terminated display title
    pub size: u32,      // 4 B:  File size in bytes
    pub dir_off: u16,   // 2 B:  `/apps` directory index for on-demand detail read
    pub exec_type: u8,  // 1 B:  1=App, 2=Service, 3=Daemon, 4=Driver, 5=Module
    pub icon_id: u8,    // 1 B:  8x8 SYSTEM_ICONS_8 glyph ID
}

/// Full metadata loaded ONCE when opening `Detail` for a single package.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PkgDetail {
    pub name: [u8; 16],
    pub file: [u8; 20],
    pub author: [u8; 16],
    pub size: u32,
    pub crc32: u32,
    pub caps: u32,
    pub req_caps: u32,
    pub ver: [u8; 3],
    pub exec_type: u8,
    pub profile: u8,
    pub icon_id: u8,
    pub abi: u8,
    pub signed: u8,
    pub icon16: [u8; 32],
    pub has_icon16: u8,
    pub _pad: [u8; 3],
}

#[repr(C, align(4))]
pub struct State {
    pub items: [PkgSummary; CACHE_CAP],
    pub detail: PkgDetail,
    pub dir_total: u16,
    pub scan_off: u16,
    pub sel: u16,
    pub top: u16,
    pub cur_y: i16,
    pub target_y: i16,
    pub det_cur_y: i16,
    pub det_target_y: i16,
    pub det_max_y: i16,
    pub repeat_ms: u16,
    pub scan_done: u8,
    pub filter: u8,        // 0=All, 1=Apps, 2=Modules
    pub view: u8,          // 0=List, 1=Detail
    pub btn: u8,           // 0=Open, 1=Remove, 2..15=Permission 0..13
    pub direct_detail: u8, // 1 if launched directly into detail from Home Hold
    pub held_key: u8,
    pub repeat_steps: u8,
}

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
pub fn byte_at(b: &[u8], i: usize) -> u8 {
    unsafe { *b.as_ptr().add(i) }
}

#[inline(always)]
pub fn set_byte(b: &mut [u8], i: usize, v: u8) {
    unsafe { *b.as_mut_ptr().add(i) = v; }
}

#[inline(always)]
pub fn subslice(b: &[u8], start: usize, end: usize) -> &[u8] {
    unsafe { core::slice::from_raw_parts(b.as_ptr().add(start), end.saturating_sub(start)) }
}

#[inline(always)]
pub fn subslice_mut(b: &mut [u8], start: usize, end: usize) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(b.as_mut_ptr().add(start), end.saturating_sub(start)) }
}

pub fn fill_bytes(dst: &mut [u8], v: u8) {
    let mut i = 0;
    while i < dst.len() {
        set_byte(dst, i, v);
        i += 1;
    }
}

pub fn cstr(b: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < b.len() && byte_at(b, i) != 0 {
        i += 1;
    }
    subslice(b, 0, i)
}

pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let mut i = 0;
    while i < src.len() && off + i < dst.len() {
        set_byte(dst, off + i, byte_at(src, i));
        i += 1;
    }
    off + i
}

pub fn push_u16_dec(dst: &mut [u8], off: usize, mut v: u16, dec1: bool) -> usize {
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    if v == 0 {
        set_byte(&mut tmp, 0, b'0');
        n = 1;
    } else {
        while v > 0 && n < 5 {
            let (q, r) = div_rem_10_u16(v);
            set_byte(&mut tmp, n, b'0' + r);
            v = q;
            n += 1;
        }
    }
    let mut p = off;
    if dec1 && n == 1 && p + 3 <= dst.len() {
        set_byte(dst, p, b'0');
        set_byte(dst, p + 1, b'.');
        set_byte(dst, p + 2, byte_at(&tmp, 0));
        return p + 3;
    }
    while n > 0 && p < dst.len() {
        if dec1 && n == 1 {
            set_byte(dst, p, b'.');
            p += 1;
        }
        n -= 1;
        if p < dst.len() {
            set_byte(dst, p, byte_at(&tmp, n));
            p += 1;
        }
    }
    p
}

pub fn push_size_short(dst: &mut [u8], off: usize, size: u32) -> usize {
    if size < 1024 {
        let p = push_u16_dec(dst, off, size as u16, false);
        copy_bytes(dst, p, b"B")
    } else {
        let tenths = ((size >> 10) as u16) * 10 + ((((size & 1023) * 10) >> 10) as u16);
        let p = push_u16_dec(dst, off, tenths, true);
        copy_bytes(dst, p, b"K")
    }
}

pub fn push_hex32(dst: &mut [u8], off: usize, val: u32) -> usize {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut p = copy_bytes(dst, off, b"0x");
    let mut shift = 28i32;
    while shift >= 0 && p < dst.len() {
        let nib = ((val >> shift) & 0xF) as usize;
        set_byte(dst, p, byte_at(HEX, nib));
        p += 1;
        shift -= 4;
    }
    p
}

pub fn push_u32(api: &KrxApiTable, dst: &mut [u8], off: usize, mut v: u32) -> usize {
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    if v == 0 {
        set_byte(&mut tmp, 0, b'0');
        n = 1;
    } else {
        while v > 0 && n < 10 {
            let q = api.udivmod(v, 10);
            let r = (v - q * 10) as u8;
            set_byte(&mut tmp, n, b'0' + r);
            v = q;
            n += 1;
        }
    }
    let mut p = off;
    while n > 0 && p < dst.len() {
        n -= 1;
        set_byte(dst, p, byte_at(&tmp, n));
        p += 1;
    }
    p
}

#[inline(never)]
pub fn sec_hdr(api: &KrxApiTable, y: i16, title: &[u8], tag: &[u8]) {
    if y >= 5 && y <= 65 {
        api.draw_text(4, y, title, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        if !tag.is_empty() {
            api.draw_text(121, y, tag, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        api.draw_line(4, y + 2, 121, y + 2, COLOR_FILL);
    }
}

#[inline(never)]
pub fn kv_row(api: &KrxApiTable, y: i16, k: &[u8], v: &[u8]) {
    if y >= 6 && y <= 65 {
        api.draw_text(4, y, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        api.draw_text(121, y, v, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }
}

pub fn count_caps(caps: u32) -> u8 {
    let mut c = 0u8;
    let mut i = 0usize;
    while i < CAP_COUNT {
        if (caps & (1u32 << unsafe { *CAP_BITS.get_unchecked(i) })) != 0 {
            c += 1;
        }
        i += 1;
    }
    c
}

#[inline(always)]
pub fn matches_filter(exec_type: u8, filter: u8) -> bool {
    let is_mod = exec_type >= 2;
    if filter == 1 { !is_mod } else if filter == 2 { is_mod } else { true }
}

pub fn filtered_lookup(st: &State, target_pos: u16) -> (u16, Option<&PkgSummary>, u32) {
    let n = (st.dir_total as usize).min(CACHE_CAP);
    let mut count = 0u16;
    let mut bytes = 0u32;
    let mut hit: Option<&PkgSummary> = None;
    let mut i = 0usize;
    while i < n {
        let it = unsafe { st.items.get_unchecked(i) };
        if matches_filter(it.exec_type, st.filter) {
            if count == target_pos {
                hit = Some(it);
            }
            count += 1;
            bytes = bytes.saturating_add(it.size);
        }
        i += 1;
    }
    (count, hit, bytes)
}
