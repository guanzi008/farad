//! Generic, App-Agnostic Inter-App Extension Hook Discovery (`abi::scope::HOOK`).
//!
//! Any `.krx` / `.mod` application defines its own extension points by name (e.g.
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

/// Scan `/apps` for installed `.krx`/`.mod` packages declaring `scope::HOOK` matching
/// `target_hook_id` (or ALL hooks if `target_hook_id == 0`), streaming sections with a
/// 24-byte stack buffer (zero large stack frames, handles headers of any size).
#[inline]
pub fn scan_hooks(api: &KrxApiTable, target_hook_id: u16, out: &mut [KrxHookEntry]) -> usize {
    if target_hook_id == 0 {
        scan_hooks_matching(api, &[], out)
    } else {
        let one = [target_hook_id];
        scan_hooks_matching(api, &one, out)
    }
}

/// Scan `/apps` for `scope::HOOK` declarations whose `action_id` appears in `wanted`
/// (or ALL hooks when `wanted` is empty). Prevents unrelated hooks from exhausting caller slots.
#[inline(never)]
pub fn scan_hooks_matching(
    api: &KrxApiTable,
    wanted: &[u16],
    out: &mut [KrxHookEntry],
) -> usize {
    if out.is_empty() {
        return 0;
    }
    let mut ent = core::mem::MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent.assume_init_mut() };
    let mut pbuf = core::mem::MaybeUninit::<[u8; 28]>::uninit();
    let pbuf = unsafe { pbuf.assume_init_mut() };
    let mut sbuf = core::mem::MaybeUninit::<[u8; 24]>::uninit();
    let sbuf = unsafe { sbuf.assume_init_mut() };
    let mut found = 0usize;
    let mut dir_off = 0u32;

    while found < out.len() {
        if api.list_dir_page(b"/apps", dir_off, core::slice::from_mut(ent)) == 0 {
            break;
        }
        dir_off += 1;
        if ent.is_dir != 0 {
            continue;
        }
        let mut nlen = 0usize;
        while nlen < 24 && byte_at(&ent.name, nlen) != 0 {
            nlen += 1;
        }
        if nlen < 5 {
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

        if api.read_file_at(path, 0, sbuf) < 24
            || byte_at(sbuf, 0) != 0xC0
            || byte_at(sbuf, 1) != 0xDE
            || byte_at(sbuf, 2) != 0x01
            || byte_at(sbuf, 3) != 0xFE
        {
            continue;
        }
        let pkg_type = byte_at(sbuf, 4);
        let hdr_len = rd_u16_le(sbuf, 8) as usize;
        let mut off = 24usize;
        let mut pkg_icon = crate::icon::APPS;
        let mut act_off = 0usize;
        let mut act_end = 0usize;

        while off + 4 <= hdr_len {
            let hdr_slice = unsafe { core::slice::from_raw_parts_mut(sbuf.as_mut_ptr(), 16) };
            let nr = api.read_file_at(path, off as u32, hdr_slice);
            if nr < 4 {
                break;
            }
            let sid = rd_u16_le(sbuf, 0);
            let slen = rd_u16_le(sbuf, 2) as usize;
            if slen < 4 || off + slen > hdr_len {
                break;
            }
            if sid == 0x0001 && nr >= 14 {
                pkg_icon = byte_at(sbuf, 12);
            } else if sid == 0x000B && slen >= 20 {
                act_off = off + 4;
                act_end = off + slen;
            }
            off += slen;
        }

        if act_off == 0 {
            continue;
        }
        let mut pos = act_off;
        while pos + 16 <= act_end && found < out.len() {
            let decl_slice = unsafe { core::slice::from_raw_parts_mut(sbuf.as_mut_ptr(), 16) };
            if api.read_file_at(path, pos as u32, decl_slice) < 16 {
                break;
            }
            let aid = rd_u16_le(sbuf, 0);
            let smask = byte_at(sbuf, 2);
            let flags = byte_at(sbuf, 3);
            let mut want_ok = wanted.is_empty();
            if !want_ok {
                let mut wi = 0usize;
                while wi < wanted.len() {
                    if unsafe { *wanted.get_unchecked(wi) } == aid {
                        want_ok = true;
                        break;
                    }
                    wi += 1;
                }
            }
            if (smask & scope::HOOK) != 0 && want_ok {
                let dst = unsafe { out.get_unchecked_mut(found) };
                zero_raw(
                    dst as *mut KrxHookEntry as *mut u8,
                    core::mem::size_of::<KrxHookEntry>(),
                );
                copy_raw(&mut dst.path, 0, path);
                dst.path_len = path.len() as u8;
                let mut llen = 0usize;
                while llen < 12 && byte_at(sbuf, 4 + llen) != 0 {
                    unsafe {
                        *dst.label.as_mut_ptr().add(llen) = byte_at(sbuf, 4 + llen);
                    }
                    llen += 1;
                }
                dst.label_len = llen as u8;
                dst.hook_id = aid;
                dst.arg = flags;
                dst.icon_id = pkg_icon;
                dst.pkg_type = pkg_type;
                found += 1;
            }
            pos += 16;
        }
    }
    found
}
