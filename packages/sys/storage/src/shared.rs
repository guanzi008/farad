//! Shared State & Helpers for `storage.mod` (Storage, Usage Charts, Flash Health & Actions).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge, draw_key_badge_box, draw_key_badge_right,
    fill_bytes, push_u16_dec, set_byte, set_status_title as set_title, subslice, udiv32,
};
use kern_sdk::{KrxApiTable, Op, sub};

pub const PAGE_SCAN: u8 = 0;
pub const PAGE_RENDER: u8 = 1;
pub const PAGE_USAGE: u8 = 2;
pub const PAGE_ACTIONS: u8 = 3;

pub const MODAL_ACTIONS: u8 = 50;
pub const MODAL_FORMAT: u8 = 51;
pub const MODAL_CLEAN: u8 = 52;

pub const CMD_ACT_OPEN: u8 = 0;
pub const CMD_ACT_FORMAT: u8 = 1;
pub const CMD_ACT_CLEAN: u8 = 2;
pub const CMD_ACT_PICK_BASE: u8 = 10;

pub const BUCKET_COUNT: usize = 5; // 0=Apps, 1=User, 2=Prefs, 3=System, 4=Other

/// Total scrollable content height (pixels) and viewport height (`y = 9..54` = 45 px).
pub const CONTENT_H: i16 = 216;
pub const VIEW_H: i16 = 45;
pub const MAX_SCROLL: i16 = CONTENT_H - VIEW_H;

/// Draw a Bayer-dithered rectangle (`progress`: `0..=16`, where `4` = 25%, `8` = 50%, `12` = 75%).
#[inline(always)]
pub fn dither_rect(api: &KrxApiTable, x: i16, y: i16, w: i16, h: i16, progress: u8) {
    let a0 = (sub::gfx_draw::DITHER as usize) | ((progress as usize) << 16);
    let a1 = (x as u16 as usize) | ((y as u16 as usize) << 16);
    let a2 = (w as u16 as usize) | ((h as u16 as usize) << 16);
    let _ = api.call_op(Op::GfxDraw, a0, a1, a2);
}

/// Format a byte count into `dst` as `"512 B"` (< 1 KB), `"1.4 KB"` (1..10 KB), or `"124 KB"`.
#[inline(never)]
pub fn fmt_size(api: &KrxApiTable, dst: &mut [u8], bytes: u32) -> usize {
    if bytes < 1024 {
        let p = push_u16_dec(dst, 0, bytes as u16, 1);
        copy_bytes(dst, p, b" B")
    } else if bytes < 10_240 {
        let kb = (bytes >> 10) as u16;
        let rem = bytes & 1023;
        let tenth = udiv32(api, rem * 10, 1024).min(9) as u16;
        let p = push_u16_dec(dst, 0, kb, 1);
        set_byte(dst, p, b'.');
        let p = push_u16_dec(dst, p + 1, tenth, 1);
        copy_bytes(dst, p, b" KB")
    } else {
        let kb = ((bytes + 512) >> 10).min(65535) as u16;
        let p = push_u16_dec(dst, 0, kb, 1);
        copy_bytes(dst, p, b" KB")
    }
}

#[repr(C, align(4))]
pub struct StorageState {
    pub wear: u32,
    pub jedec: u32,
    pub total_file_bytes: u32,
    pub dir_bytes: [u32; BUCKET_COUNT], // [0]=Apps, [1]=User, [2]=Prefs, [3]=System, [4]=Other
    pub dir_files: [u16; BUCKET_COUNT],
    pub top_sizes: [u32; 3],
    pub top_names: [[u8; 16]; 3],
    pub total_sec: u16,
    pub used_sec: u16,
    pub free_sec: u16,
    pub recl_sec: u16,
    pub active_files: u16,
    pub scanned_files: u16,
    pub cur_y: i16,
    pub target_y: i16,
    pub repeat_ms: u16,
    pub held_dir: i8,
    pub _pad_r: u8,
    pub ok: u8,
    pub scanned: u8,
    pub fmt_buf: [u8; 36],
    pub sheet_buf: [u8; 128],
}

impl StorageState {
    pub const fn new() -> Self {
        Self {
            wear: 0,
            jedec: 0,
            total_file_bytes: 0,
            dir_bytes: [0; BUCKET_COUNT],
            dir_files: [0; BUCKET_COUNT],
            top_sizes: [0; 3],
            top_names: [[0; 16]; 3],
            total_sec: 0,
            used_sec: 0,
            free_sec: 0,
            recl_sec: 0,
            active_files: 0,
            scanned_files: 0,
            cur_y: 0,
            target_y: 0,
            repeat_ms: 0,
            held_dir: 0,
            _pad_r: 0,
            ok: 0,
            scanned: 0,
            fmt_buf: [0; 36],
            sheet_buf: [0; 128],
        }
    }
}
