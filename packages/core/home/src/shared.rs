//! Shared state & helpers for `/apps/home.pkg` (P1 Paged Dual-Mode Home Launcher).

pub const MAX_WIN: usize = 6;
pub const BLK_SCAN: usize = 0;
pub const BLK_RENDER: usize = 1;

pub const CMD_SCAN_WIN: u32 = 1;
pub const CMD_RENDER: u32 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomeItem {
    pub title: [u8; 12],
    pub file: [u8; 16],
    pub dir_off: u16,
    pub icon_id: u8,
    pub has_i8: u8,
    pub has_i16: u8,
    pub _pad: u8,
    pub icon_8: [u8; 8],
    pub icon_16: [u8; 32],
}

#[repr(C)]
pub struct State {
    pub sel: u16,
    pub top: u16,
    pub win_start: u16,
    pub total_apps: u16,
    pub vfo_dir_off: u16,
    pub settings_dir_off: u16,
    pub win_len: u8,
    pub is_list: u8,
    pub show_nums: u8,
    pub show_labels: u8,
    pub nav_layout: u8,
    pub pressed: u8,
    pub tick: u8,
    pub dirty_scan: u8,
    pub items: [HomeItem; MAX_WIN],
}

#[inline(always)]
pub fn total_len(st: &State) -> u16 {
    3u16.saturating_add(st.total_apps)
}

#[inline(always)]
pub fn div6(n: u16) -> u16 {
    (((n as u32) * 10_923) >> 16) as u16
}

#[inline(always)]
pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let cap = dst.len().saturating_sub(off);
    let n = src.len().min(cap);
    let mut i = 0;
    while i < n {
        unsafe { *dst.as_mut_ptr().add(off + i) = *src.as_ptr().add(i) };
        i += 1;
    }
    off + n
}

#[inline(always)]
pub fn cstr(buf: &[u8]) -> &[u8] {
    let mut n = 0;
    while n < buf.len() && unsafe { *buf.as_ptr().add(n) } != 0 {
        n += 1;
    }
    unsafe { core::slice::from_raw_parts(buf.as_ptr(), n) }
}

#[inline(always)]
pub fn subslice(buf: &[u8], off: usize, len: usize) -> &[u8] {
    let start = off.min(buf.len());
    let n = len.min(buf.len() - start);
    unsafe { core::slice::from_raw_parts(buf.as_ptr().add(start), n) }
}
