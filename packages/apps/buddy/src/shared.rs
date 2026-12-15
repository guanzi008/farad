//! Shared zero-heap state & helpers for `buddy.pkg` (Peer Cloner & RigWire Beam, `P1 v2`).
#![allow(dead_code)]

use kern_sdk::div_rem_10_u16;

pub const MAX_FILES: usize = 12;
pub const ROW_STEP_Y: i16 = 13;

pub const VIEW_MENU: u8 = 0;
pub const VIEW_FILES: u8 = 1;
pub const VIEW_LINK: u8 = 2;

pub const MODE_CLONE_OS: u8 = 0;
pub const MODE_FLASH_FW: u8 = 1;
pub const MODE_PEER_CAL: u8 = 2;
pub const MODE_BEAM: u8 = 3;
pub const MODE_COUNT: u8 = 4;

pub const LINK_WAIT: u8 = 0;
pub const LINK_SYNC: u8 = 1;
pub const LINK_XFER: u8 = 2;
pub const LINK_DONE: u8 = 3;
pub const LINK_ERR: u8 = 4;

pub const CMD_SCAN: u32 = 1;
pub const CMD_RENDER: u32 = 2;
pub const CMD_STEP_LINK: u32 = 1;
pub const CMD_RENDER_LINK: u32 = 2;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct FileRow {
    pub name: [u8; 20],
    pub size: u32,
}

#[repr(C, align(4))]
pub struct BuddyState {
    pub files: [FileRow; MAX_FILES],
    pub rx_buf: [u8; 64],
    pub peer_label: [u8; 16],
    pub src_path: [u8; 32],
    pub src_path_len: u8,
    pub view: u8,
    pub mode: u8,
    pub menu_sel: u8,
    pub file_count: u8,
    pub file_sel: u8,
    pub file_top: u8,
    pub link_phase: u8,
    pub pct: u8,
    pub saved_baud: u8,
    pub tick: u8,
    pub _pad: u8,
    pub cur_y: i16,
    pub target_y: i16,
    pub rx_len: u16,
    pub _pad2: u16,
    pub bytes_done: u32,
    pub bytes_total: u32,
}

#[inline(always)]
pub fn byte_at(b: &[u8], i: usize) -> u8 {
    unsafe { *b.as_ptr().add(i) }
}

#[inline(always)]
pub fn set_byte(b: &mut [u8], i: usize, v: u8) {
    unsafe {
        *b.as_mut_ptr().add(i) = v;
    }
}

#[inline(always)]
pub fn subslice(b: &[u8], s: usize, e: usize) -> &[u8] {
    let s = if s <= b.len() { s } else { b.len() };
    let e = if e <= b.len() && e >= s { e } else { s };
    unsafe { core::slice::from_raw_parts(b.as_ptr().add(s), e - s) }
}

pub fn fill_bytes(dst: &mut [u8], v: u8) {
    let mut i = 0;
    while i < dst.len() {
        set_byte(dst, i, v);
        i += 1;
    }
}

pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let mut i = 0;
    while i < src.len() && off + i < dst.len() {
        set_byte(dst, off + i, byte_at(src, i));
        i += 1;
    }
    off + i
}

pub fn cstr(buf: &[u8]) -> &[u8] {
    let mut n = 0;
    while n < buf.len() && byte_at(buf, n) != 0 {
        n += 1;
    }
    subslice(buf, 0, n)
}

pub fn push_u16(buf: &mut [u8], mut p: usize, mut v: u16) -> usize {
    if v == 0 {
        if p < buf.len() {
            set_byte(buf, p, b'0');
            p += 1;
        }
        return p;
    }
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    while v > 0 && n < 6 {
        let (q, r) = div_rem_10_u16(v);
        set_byte(&mut tmp, n, b'0' + r as u8);
        n += 1;
        v = q;
    }
    while n > 0 && p < buf.len() {
        n -= 1;
        set_byte(buf, p, byte_at(&tmp, n));
        p += 1;
    }
    p
}

pub fn fmt_kb(size: u32, buf: &mut [u8; 10]) -> &[u8] {
    let mut p = 0usize;
    if size >= 1024 {
        let kb = ((size + 512) >> 10).min(9999) as u16;
        p = push_u16(buf, p, kb);
        if p < buf.len() {
            set_byte(buf, p, b'K');
            p += 1;
        }
    } else {
        p = push_u16(buf, p, size as u16);
        if p < buf.len() {
            set_byte(buf, p, b'B');
            p += 1;
        }
    }
    subslice(buf, 0, p)
}
