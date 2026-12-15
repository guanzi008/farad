//! Shared zero-heap state & byte helpers for `explorer.pkg` (`P1 v2`).
#![allow(dead_code)]

pub use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice,
};
use kern_sdk::{div_rem_10_u16, icon};

pub const WINDOW_CAP: usize = 16;
pub const ROW_STEP_Y: i16 = 11;
pub const WINDOW_ROWS: usize = 4;

pub const MODAL_ACTIONS: u8 = 1;
pub const MODAL_DEL: u8 = 2;

pub const CMD_SCAN_DIR: u32 = 1;
pub const CMD_RENDER_LIST: u32 = 2;
pub const CMD_SCAN_STEP: u32 = 3;
pub const CMD_REWINDOW: u32 = 4;

pub const SCAN_DONE: u8 = 0xFF;
pub const COUNT_PENDING: u32 = u32::MAX;

pub const CMD_RENDER_DETAIL: u32 = 1;

pub const CMD_LOAD_DETAIL: u32 = 1;
pub const CMD_OPEN_SHEET: u32 = 2;
pub const CMD_COPY_USER: u32 = 3;
pub const CMD_PROMPT_DEL: u32 = 4;
pub const CMD_OPEN_HEX: u32 = 5;
pub const CMD_INIT_PICKER: u32 = 6;

pub const ROOT_DIRS: &[u8] = b"apps\0user\0pref\0sys\0log\0ext\0";
pub const ROOT_DIR_COUNT: u8 = 6;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct FileEntry {
    pub name: [u8; 20],
    pub size: u32,
    pub is_dir: u8,
    pub icon_id: u8,
    pub _pad: [u8; 2],
}

#[repr(C, align(4))]
pub struct State {
    pub items: [FileEntry; WINDOW_CAP],
    pub preview: [u8; 160],
    pub preview_len: u8,
    pub preview_mode: u8, // 0 = hex, 1 = text/ascii
    pub cur_dir: [u8; 40],
    pub cur_dir_len: u8, // 0 means root "/"
    pub cur_path: [u8; 48],
    pub cur_path_len: u8,
    pub total_count: u16,
    pub sel: u16,
    pub top: u16,
    pub win_start: u16,
    pub win_len: u8,
    pub view: u8, // 0 = browser, 1 = file inspector
    pub held_key: u8,
    pub repeat_steps: u8,
    pub is_dir_sel: u8,
    pub scan_pos: u8,
    pub repeat_ms: u16,
    pub cur_y: i32,
    pub target_y: i32,
    pub detail_size: u32,
    pub preview_off: u32,
    pub sheet_buf: [u8; 128],
    pub pick_caller: [u8; 32],
    pub pick_caller_len: u8,
    pub _pad3: [u8; 3],
}

impl State {
    #[inline]
    pub fn entry_at(&self, global_idx: u16) -> Option<&FileEntry> {
        if global_idx >= self.win_start {
            let rel = (global_idx - self.win_start) as usize;
            if rel < self.win_len as usize && rel < WINDOW_CAP {
                return Some(unsafe { self.items.get_unchecked(rel) });
            }
        }
        None
    }
}

pub fn cstr(buf: &[u8]) -> &[u8] {
    let mut n = 0;
    while n < buf.len() && byte_at(buf, n) != 0 {
        n += 1;
    }
    subslice(buf, 0, n)
}

pub fn fmt_size(size: u32, buf: &mut [u8; 10]) -> &[u8] {
    let mut p = 0usize;
    if size >= 1024 {
        let kb10 = ((size * 10 + 512) >> 10).min(9999) as u16;
        let (whole, frac) = div_rem_10_u16(kb10);
        p = push_u16_dec(buf, p, whole, 1);
        if whole < 100 && p + 2 < buf.len() {
            set_byte(buf, p, b'.');
            set_byte(buf, p + 1, b'0' + frac as u8);
            p += 2;
        }
        if p < buf.len() {
            set_byte(buf, p, b'K');
            p += 1;
        }
    } else {
        p = push_u16_dec(buf, p, size as u16, 1);
        if p < buf.len() {
            set_byte(buf, p, b'B');
            p += 1;
        }
    }
    subslice(buf, 0, p)
}

#[inline(never)]
pub fn ends_with_ci(name: &[u8], ext: &[u8]) -> bool {
    if name.len() < ext.len() {
        return false;
    }
    let start = name.len() - ext.len();
    let mut i = 0;
    while i < ext.len() {
        let mut a = byte_at(name, start + i);
        let mut b = byte_at(ext, i);
        if a >= b'A' && a <= b'Z' {
            a += 32;
        }
        if b >= b'A' && b <= b'Z' {
            b += 32;
        }
        if a != b {
            return false;
        }
        i += 1;
    }
    true
}

pub fn is_sys_path(path: &[u8]) -> bool {
    path.len() >= 4
        && byte_at(path, 0) == b'/'
        && byte_at(path, 1) == b's'
        && byte_at(path, 2) == b'y'
        && byte_at(path, 3) == b's'
}

pub fn icon_for_entry(name: &[u8], is_dir: bool) -> u8 {
    if is_dir {
        return icon::FILE_FOLDER;
    }
    const EXTS: &[u8] = b".pkg\0.mod\0.cfg\0.ch\0.ct\0.zn\0.bnd\0.vfo\0.dat\0.sig\0.bak\0.kfw\0.bin\0.log\0.hst\0.txt\0.anm\0.gif\0.rle\0.bmp\0";
    const ICONS: [u8; 20] = [
        icon::APPS,
        icon::APPS,
        icon::FILE_CFG,
        icon::FILE_TABLE,
        icon::FILE_TABLE,
        icon::FILE_TABLE,
        icon::FILE_TABLE,
        icon::APP_RADIO,
        icon::FILE_CALIB,
        icon::FILE_CALIB,
        icon::FILE_CALIB,
        icon::FILE_FW,
        icon::FILE_FW,
        icon::FILE_LOG,
        icon::FILE_LOG,
        icon::FILE_LOG,
        icon::FILE_IMAGE,
        icon::FILE_IMAGE,
        icon::FILE_IMAGE,
        icon::FILE_IMAGE,
    ];
    let mut i = 0u8;
    while i < 20 {
        if ends_with_ci(name, kern_sdk::nth_packed_slice(EXTS, i)) {
            return unsafe { *ICONS.get_unchecked(i as usize) };
        }
        i += 1;
    }
    icon::FILE_DOC
}
