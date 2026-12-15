//! Shared zero-heap state & byte helpers for `hexview.krx` (`P1 v2`).
#![allow(dead_code)]

pub use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice,
};

pub const WIN_FILES: usize = 8;
pub const PAGE_BYTES: usize = 256;

pub const DIRS: &[u8] = b"/user\0/pref\0/sys\0/apps\0/ext\0";
pub const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub const CMD_SCAN_DIR: u32 = 1;
pub const CMD_OPEN_SEL: u32 = 2;
pub const CMD_SLIDE_WIN: u32 = 3;

#[repr(C, align(4))]
pub struct State {
    pub page: [u8; PAGE_BYTES],
    pub files: [[u8; 20]; WIN_FILES],
    pub sizes: [u32; WIN_FILES],
    pub cur_path: [u8; 32],
    pub cur_path_len: u8,
    pub dir_idx: u8,
    pub file_count: u8,
    pub win_base: u8,
    pub sel: u8,
    pub top: u8,
    pub view: u8, // 0=Picker, 1=HexView
    pub mode: u8, // 0=Hex+ASCII, 1=DenseHex, 2=Bits
    pub inspector: u8,
    pub file_size: u32,
    pub page_base: u32,
    pub cursor: u32,
    pub mark_active: u8,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub exit_down: u8,
    pub from_handoff: u8,
    pub cur_y: i16,
    pub target_y: i16,
    pub repeat_ms: u16,
    pub insp_y: i16,
    pub insp_target_y: i16,
    pub hex_cur_y: i16,
    pub hex_target_y: i16,
    pub slide_x: i16,
    pub cur_px: i16,
    pub cur_py: i16,
    pub cur_tx: i16,
    pub cur_ty: i16,
    pub asc_px: i16,
    pub asc_tx: i16,
    pub bit_h: [i8; 8],
    pub mark_off: u32,
    pub hud_y: i16,
    pub hud_ms: u16,
}

pub fn cstr(b: &[u8]) -> &[u8] {
    let mut i = 0;
    while i < b.len() && byte_at(b, i) != 0 {
        i += 1;
    }
    subslice(b, 0, i)
}

pub fn push_hex8(dst: &mut [u8], off: usize, v: u8) -> usize {
    if off + 2 <= dst.len() {
        set_byte(dst, off, byte_at(HEX, ((v >> 4) & 0xF) as usize));
        set_byte(dst, off + 1, byte_at(HEX, (v & 0xF) as usize));
    }
    off + 2
}

pub fn push_hex16(dst: &mut [u8], off: usize, v: u16) -> usize {
    let p = push_hex8(dst, off, (v >> 8) as u8);
    push_hex8(dst, p, (v & 0xFF) as u8)
}
