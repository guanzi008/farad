//! Theoretical-Limit Always-On `LNG1` Streamer (`4 B` `.bss`, `0 B` Zone A SRAM).
//!
//! All heavy work (directory scanning, `__LANG_ASCII__` resolution, and BPE-42
//! decompression) is offloaded to `/apps/lang.mod`, which materializes the selected
//! pack as an uncompressed flat `LNG1` table at `/sys/lang.active`.
//!
//! Resident firmware keeps only `(ino: u16, count: u16)` (`4 B` `.bss`, `0 B` Zone A
//! SRAM) and performs a direct $O(\log N)$ binary search via `KernFS::read_ino_at`
//! (`~25 us` @ 12 MHz SPI2, zero path walks, zero BPE/UTF-8 table bloat).

use gfx::media::{FILE_ID_LANG_PACK, LANG_PACK_FLAG_BPE, fnv1a_32};

pub const ACTIVE_LANG_PATH: &str = "/sys/lang.active";

static mut LANG_INO: u16 = 0;
static mut LANG_COUNT: u16 = 0;

#[inline(always)]
pub fn zone_a_end_bytes() -> usize {
    0
}

#[inline(always)]
pub fn reset_arena_cache() {}

#[inline(always)]
pub fn bind_app<D: kernfs::BlockDevice>(_storage: &mut kernfs::KernFS<'_, D>, _path: &str) {}

#[inline(always)]
pub fn unbind_app() {}

#[cfg(not(test))]
#[inline(never)]
fn lookup_hash<'a>(key_hash: u32, out: &'a mut [u8]) -> Option<&'a str> {
    let ino = unsafe { LANG_INO };
    let count = unsafe { LANG_COUNT } as usize;
    let fs = crate::kern_fs();
    let mut lo = 0usize;
    let mut hi = count;
    let mut ent = [0u8; 8];
    let mut found = false;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if fs.read_ino_at(ino, 16 + (mid << 3), &mut ent).unwrap_or(0) != 8 {
            return None;
        }
        let eh = u32::from_le_bytes([ent[0], ent[1], ent[2], ent[3]]);
        if eh == key_hash {
            found = true;
            break;
        } else if eh < key_hash {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let slen = ent[7] as usize;
    if !found || slen == 0 || slen > out.len() {
        return None;
    }
    let soff = (u16::from_le_bytes([ent[4], ent[5]]) as usize) | ((ent[6] as usize) << 16);
    let pool_off = 16 + (count << 3) + soff;
    let dst = unsafe { out.get_unchecked_mut(..slen) };
    if fs.read_ino_at(ino, pool_off, dst).unwrap_or(0) != slen {
        return None;
    }
    Some(unsafe { core::str::from_utf8_unchecked(dst) })
}

fn lean_localize_hook<'a>(key: &str, prefer_short: bool, out: &'a mut [u8]) -> Option<&'a str> {
    #[cfg(not(test))]
    {
        if unsafe { LANG_INO } < 2 {
            return None;
        }
        let base_h = fnv1a_32(key.as_bytes());
        if prefer_short {
            let short_h = (base_h ^ 0x1F).wrapping_mul(0x0100_0193);
            if let Some(s) = lookup_hash(short_h, out) {
                return Some(s);
            }
        }
        lookup_hash(base_h, out)
    }
    #[cfg(test)]
    {
        let _ = (key, prefer_short, out, fnv1a_32);
        None
    }
}

/// Bind the active flat `LNG1` language pack: prefers `sys.lang_path_str()` directly when it is
/// already an uncompressed `LNG1` table (e.g. pushed by Farad Dock into `/user/lang/<code>.lng`),
/// falling back to `/sys/lang.active` materialized by `/apps/lang.mod` from BPE-compressed packs.
#[inline(never)]
pub fn reload_os<D: kernfs::BlockDevice>(
    storage: &mut kernfs::KernFS<'_, D>,
    sys: &crate::config::SystemConfig,
) {
    unsafe {
        LANG_INO = 0;
        LANG_COUNT = 0;
    }
    let mut b = [0u8; 16];
    let mut hook: Option<gfx::text::LocalizeHookFn> = None;
    if sys.lang_active != 0 {
        let user_path = sys.lang_path_str();
        let candidates = [user_path, ACTIVE_LANG_PATH];
        for path in candidates {
            if !path.is_empty()
                && let Ok(ino) = storage.lookup_ino(path)
                && storage.read_ino_at(ino, 0, &mut b).unwrap_or(0) == 16
                && u32::from_be_bytes([b[0], b[1], b[2], b[3]]) == FILE_ID_LANG_PACK
                && (b[13] & LANG_PACK_FLAG_BPE) == 0
            {
                unsafe {
                    LANG_INO = ino;
                    LANG_COUNT = u16::from_le_bytes([b[6], b[7]]);
                }
                hook = Some(lean_localize_hook);
                break;
            }
        }
    }
    gfx::text::set_localize_hook(hook);
}
