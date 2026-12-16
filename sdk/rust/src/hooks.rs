//! Generic, App-Agnostic Inter-App Extension Hook Discovery (`abi::scope::HOOK`).
//!
//! Any `.pkg` / `.mod` application defines its own extension points by name (e.g.
//! `"settings.battery"`, `"vfo.menu"`, `"explorer.open"`) and calls `scan_hooks`
//! to discover installed packages declaring `[[action]] hook = "<point>"` in `krx.toml`.
//!
//! Streams KRX section headers using a 24-byte buffer — zero large stack frames,
//! supports arbitrary header sizes (up to `MAX_HEADER_SIZE`), zero relocations.

use crate::{KrxApiTable, KrxDirEntry, scope};

/// Discovered extension hook entry (`48 B`, zero heap, C-layout).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KrxHookEntry {
    pub path: [u8; 28],
    pub label: [u8; 12],
    pub hook_id: u16,
    pub arg: u8,
    pub icon_id: u8,
    pub path_len: u8,
    pub label_len: u8,
    /// `KrxPreamble.app_type` (`0 = App`, `1 = Service`, `2 = Daemon`, `3 = Driver`, `4 = Module`).
    pub pkg_type: u8,
    pub _pad: u8,
}

impl KrxHookEntry {
    pub const fn empty() -> Self {
        Self {
            path: [0; 28],
            label: [0; 12],
            hook_id: 0,
            arg: 0,
            icon_id: 0,
            path_len: 0,
            label_len: 0,
            pkg_type: 0,
            _pad: 0,
        }
    }

    #[inline(always)]
    pub fn is_background(&self) -> bool {
        self.pkg_type == 1 || self.pkg_type == 2 || self.pkg_type == 3
    }

    #[inline(always)]
    pub fn path_bytes(&self) -> &[u8] {
        let n = (self.path_len as usize).min(self.path.len());
        unsafe { core::slice::from_raw_parts(self.path.as_ptr(), n) }
    }

    #[inline(always)]
    pub fn label_bytes(&self) -> &[u8] {
        let n = (self.label_len as usize).min(self.label.len());
        unsafe { core::slice::from_raw_parts(self.label.as_ptr(), n) }
    }

    /// Invoke this hook: launches foreground `App`/`Module` into Zone B (returning to caller on exit)
    /// or starts a background `Service`/`Daemon`/`Driver` in Zone A without leaving the host app.
    #[inline(always)]
    pub fn invoke(&self, api: &KrxApiTable) -> bool {
        let start_arg = ((self.arg as usize) << 16) | (self.hook_id as usize);
        api.launch_pkg_arg(self.path_bytes(), start_arg)
    }
}

#[inline(always)]
fn byte_at(buf: &[u8], idx: usize) -> u8 {
    unsafe { *buf.as_ptr().add(idx) }
}

#[inline(always)]
fn slice_at(buf: &[u8], start: usize, len: usize) -> &[u8] {
    unsafe { core::slice::from_raw_parts(buf.as_ptr().add(start), len) }
}

#[inline(always)]
fn copy_raw(dst: &mut [u8], off: usize, src: &[u8]) {
    let dp = dst.as_mut_ptr();
    let sp = src.as_ptr();
    let mut i = 0usize;
    while i < src.len() {
        unsafe { core::ptr::write_volatile(dp.add(off + i), *sp.add(i)) };
        i += 1;
    }
}

#[inline(always)]
fn zero_raw(ptr: *mut u8, len: usize) {
    let mut i = 0usize;
    while i < len {
        unsafe { core::ptr::write_volatile(ptr.add(i), 0) };
        i += 1;
    }
}

#[inline(always)]
fn rd_u16_le(buf: &[u8], off: usize) -> u16 {
    (byte_at(buf, off) as u16) | ((byte_at(buf, off + 1) as u16) << 8)
}

/// Scan `/apps` for installed `.pkg`/`.mod` packages declaring `scope::HOOK` matching
/// `target_hook_id` (or ALL hooks if `target_hook_id == 0`).
#[inline]
pub fn scan_hooks(api: &KrxApiTable, target_hook_id: u16, out: &mut [KrxHookEntry]) -> usize {
    scan_hooks_window(api, target_hook_id, 0, out).0
}

/// Fast-path single-hook lookup: stops scanning `/apps` as soon as the first match is found.
#[inline]
pub fn scan_hook_first(api: &KrxApiTable, target_hook_id: u16, out: &mut KrxHookEntry) -> bool {
    let mut hbuf = core::mem::MaybeUninit::<[u8; 48]>::uninit();
    let hbuf = unsafe { hbuf.assume_init_mut() };
    scan_hooks_buf(api, target_hook_id, 0, core::slice::from_mut(out), hbuf, true).0 > 0
}

/// Unbounded streaming hook scanner with sliding viewport window.
///
/// Counts ALL matching `scope::HOOK` declarations across `/apps` (no artificial ceiling)
/// while populating `out` with matches `[skip .. skip + out.len())`.
/// Returns `(filled_in_out, total_matches)`.
#[inline]
pub fn scan_hooks_window(
    api: &KrxApiTable,
    target_hook_id: u16,
    skip: usize,
    out: &mut [KrxHookEntry],
) -> (usize, usize) {
    let mut hbuf = core::mem::MaybeUninit::<[u8; 48]>::uninit();
    let hbuf = unsafe { hbuf.assume_init_mut() };
    scan_hooks_buf(api, target_hook_id, skip, out, hbuf, false)
}

/// Zero-stack-bloat streaming hook scanner using a caller-provided scratch buffer `hbuf`
/// (ideally `120..=256 B` so each package header is read in 1–2 flash I/O calls).
#[inline(always)]
pub fn scan_hooks_buf(
    api: &KrxApiTable,
    target_hook_id: u16,
    skip: usize,
    out: &mut [KrxHookEntry],
    hbuf: &mut [u8],
    stop_when_full: bool,
) -> (usize, usize) {
    let r = scan_hooks_step(api, target_hook_id, skip, out, hbuf, stop_when_full, 0, 255);
    (r.0, r.1)
}

/// Resumable scanner: processes at most `max_pages` directory pages (3 entries each) starting
/// at directory offset `start_off`. Returns `(found, total, next_off, done)` so callers can spread
/// a full `/apps` scan across UI ticks (gradual, lag-free) with zero extra buffers.
#[inline(never)]
pub fn scan_hooks_step(
    api: &KrxApiTable,
    target_hook_id: u16,
    skip: usize,
    out: &mut [KrxHookEntry],
    hbuf: &mut [u8],
    stop_when_full: bool,
    start_off: u32,
    max_pages: u8,
) -> (usize, usize, u32, bool) {
    let mut ents = core::mem::MaybeUninit::<[KrxDirEntry; 3]>::uninit();
    let ents = unsafe { ents.assume_init_mut() };
    let mut pbuf = core::mem::MaybeUninit::<[u8; 28]>::uninit();
    let pbuf = unsafe { pbuf.assume_init_mut() };
    let mut found = 0usize;
    let mut total = 0usize;
    let mut dir_off = start_off;
    let mut pages = 0u8;
    let mut done = false;

    loop {
        if pages >= max_pages {
            break;
        }
        pages += 1;
        let got = api.list_dir_page(b"/apps", dir_off, ents);
        if got == 0 {
            done = true;
            break;
        }
        dir_off += got as u32;
        let mut ei = 0usize;
        while ei < got {
            let ent = unsafe { ents.get_unchecked(ei) };
            ei += 1;
            if ent.is_dir != 0 || ent.size < 64 {
                continue;
            }
            let mut nlen = 0usize;
            while nlen < 24 && byte_at(&ent.name, nlen) != 0 {
                nlen += 1;
            }
            if nlen < 5 {
                continue;
            }
            // Fast suffix check: only `.pkg` / `.mod` packages can declare KRX hooks.
            let d0 = byte_at(&ent.name, nlen - 4);
            let d3 = byte_at(&ent.name, nlen - 1);
            if d0 != b'.' || (d3 != b'g' && d3 != b'd') {
                continue;
            }
            let has_pfx = nlen > 6
                && byte_at(&ent.name, 0) == b'/'
                && byte_at(&ent.name, 1) == b'a'
                && byte_at(&ent.name, 5) == b'/';
            let short_start = if has_pfx { 6 } else { 0 };
            let short_len = nlen - short_start;
            if short_len + 6 > 28 {
                continue;
            }
            copy_raw(pbuf, 0, b"/apps/");
            copy_raw(pbuf, 6, slice_at(&ent.name, short_start, short_len));
            let path = slice_at(pbuf, 0, 6 + short_len);

            // Single 128 B chunk read covers preamble + manifest + caps + actions for most pkgs.
            let mut win_off = 0usize;
            let mut win_len = api.read_file_at(path, 0, hbuf);
            if win_len < 24
                || byte_at(hbuf, 0) != 0xC0
                || byte_at(hbuf, 1) != 0xDE
                || byte_at(hbuf, 2) != 0x01
                || byte_at(hbuf, 3) != 0xFE
            {
                continue;
            }
            let pkg_type = byte_at(hbuf, 4);
            let hdr_len = rd_u16_le(hbuf, 8) as usize;
            let mut off = 24usize;
            let mut pkg_icon = crate::icon::APPS;
            let mut act_off = 0usize;
            let mut act_end = 0usize;

            while off + 4 <= hdr_len {
                if off < win_off || off + 4 > win_off + win_len {
                    win_off = off;
                    win_len = api.read_file_at(path, win_off as u32, hbuf);
                    if win_len < 4 {
                        break;
                    }
                }
                let lo = off - win_off;
                let sid = rd_u16_le(hbuf, lo);
                let slen = rd_u16_le(hbuf, lo + 2) as usize;
                if slen < 4 || off + slen > hdr_len {
                    break;
                }
                if sid == 0x000B && slen >= 20 {
                    act_off = off + 4;
                    act_end = off + slen;
                    break;
                }
                off += slen;
            }

            if act_off == 0 {
                continue;
            }
            let mut pos = act_off;
            while pos + 16 <= act_end {
                if pos < win_off || pos + 16 > win_off + win_len {
                    win_off = pos;
                    win_len = api.read_file_at(path, win_off as u32, hbuf);
                    if win_len < 16 {
                        break;
                    }
                }
                let lo = pos - win_off;
                let aid = rd_u16_le(hbuf, lo);
                let smask = byte_at(hbuf, lo + 2);
                let flags = byte_at(hbuf, lo + 3);
                if (smask & scope::HOOK) != 0 && (target_hook_id == 0 || aid == target_hook_id) {
                    if total >= skip && found < out.len() {
                        let dst = unsafe { out.get_unchecked_mut(found) };
                        zero_raw(
                            dst as *mut KrxHookEntry as *mut u8,
                            core::mem::size_of::<KrxHookEntry>(),
                        );
                        copy_raw(&mut dst.path, 0, path);
                        dst.path_len = path.len() as u8;
                        let mut llen = 0usize;
                        while llen < 12 && byte_at(hbuf, lo + 4 + llen) != 0 {
                            unsafe {
                                *dst.label.as_mut_ptr().add(llen) = byte_at(hbuf, lo + 4 + llen);
                            }
                            llen += 1;
                        }
                        dst.label_len = llen as u8;
                        dst.hook_id = aid;
                        dst.arg = flags;
                        dst.icon_id = pkg_icon;
                        dst.pkg_type = pkg_type;
                        found += 1;
                        if stop_when_full && found >= out.len() {
                            return (found, total + 1, dir_off, false);
                        }
                    }
                    total += 1;
                }
                pos += 16;
            }
        }
    }
    (found, total, dir_off, done)
}
