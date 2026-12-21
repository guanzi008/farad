//! Theoretical-Limit Always-On `LNG1` + `FNT1` (`tiny5.fnt`) Streamer (`0 B` Zone A SRAM).
//!
//! Shares one $O(\log N)$ 8-byte binary-search engine across both:
//! - `/sys/lang.active` (or `/user/lang/<code>.lng`) flat `LNG1` string tables
//! - `/user/fonts/tiny5.fnt` external Unicode BMP glyph packs (Cyrillic, Greek, Latin-Ext)
//!
//! Uses a compact `16`-slot ring glyph cache (`16 × 16 B = 256 B`, covering all Cyrillic
//! bitmaps up to 10 B) plus a `4`-slot negative string-miss hash cache (`16 B`) so hot UI
//! screens render smoothly with minimal SPI2 Flash reads.

use gfx::media::{FILE_ID_FONT_PACK, FILE_ID_LANG_PACK, LANG_PACK_FLAG_BPE, fnv1a_32};

pub const ACTIVE_LANG_PATH: &str = "/sys/lang.active";
pub const TINY5_FONT_PATH: &str = "/user/fonts/tiny5.fnt";

#[cfg(not(test))]
const GLYPH_CACHE_SLOTS: usize = 16;

#[cfg(not(test))]
#[derive(Clone, Copy)]
#[repr(C)]
struct GlyphSlot {
    cp: u16,
    dim_wh: u8,
    adv: u8,
    xyo: u8,
    flags: u8, // bit 7 = blank
    bmp: [u8; 10],
}

#[cfg(not(test))]
const _: () = assert!(core::mem::size_of::<GlyphSlot>() == 16);

#[cfg(not(test))]
const EMPTY_SLOT: GlyphSlot = GlyphSlot {
    cp: 0,
    dim_wh: 0,
    adv: 0,
    xyo: 0,
    flags: 0,
    bmp: [0; 10],
};

#[repr(C)]
struct LeanState {
    lang_ino: u16,
    lang_count: u16,
    font_ino: u16,
    font_count: u16,
    #[cfg(not(test))]
    evict: u8,
    #[cfg(not(test))]
    miss_evict: u8,
    #[cfg(not(test))]
    miss_h: [u32; 4],
    #[cfg(not(test))]
    cache: [GlyphSlot; GLYPH_CACHE_SLOTS],
}

static mut STATE: LeanState = LeanState {
    lang_ino: 0,
    lang_count: 0,
    font_ino: 0,
    font_count: 0,
    #[cfg(not(test))]
    evict: 0,
    #[cfg(not(test))]
    miss_evict: 0,
    #[cfg(not(test))]
    miss_h: [0; 4],
    #[cfg(not(test))]
    cache: [EMPTY_SLOT; GLYPH_CACHE_SLOTS],
};

#[inline(always)]
fn st_mut() -> &'static mut LeanState {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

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
fn rd_ino(ino: u16, off: usize, dst: &mut [u8]) -> bool {
    crate::kern_fs().read_ino_at(ino, off, dst).unwrap_or(0) == dst.len()
}

#[cfg(not(test))]
#[inline(never)]
fn bsearch_8b(ino: u16, count: u16, key: u32, is_u16: bool, ent: &mut [u8; 8]) -> bool {
    let mut lo = 0usize;
    let mut hi = count as usize;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if !rd_ino(ino, 16 + (mid << 3), ent) {
            return false;
        }
        let eh = if is_u16 {
            u16::from_le_bytes([ent[0], ent[1]]) as u32
        } else {
            u32::from_le_bytes([ent[0], ent[1], ent[2], ent[3]])
        };
        if eh == key {
            return true;
        }
        if eh < key {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    false
}

#[cfg(not(test))]
#[inline(never)]
fn lookup_hash<'a>(key_hash: u32, out: &'a mut [u8]) -> Option<&'a str> {
    let st = st_mut();
    for &mh in &st.miss_h {
        if mh == key_hash {
            return None;
        }
    }
    let mut ent = [0u8; 8];
    if !bsearch_8b(st.lang_ino, st.lang_count, key_hash, false, &mut ent) {
        st.miss_h[(st.miss_evict as usize) & 3] = key_hash;
        st.miss_evict = st.miss_evict.wrapping_add(1);
        return None;
    }
    let slen = ent[7] as usize;
    if slen == 0 || slen > out.len() {
        return None;
    }
    let soff = (u16::from_le_bytes([ent[4], ent[5]]) as usize) | ((ent[6] as usize) << 16);
    let pool_off = 16 + ((st.lang_count as usize) << 3) + soff;
    let dst = unsafe { out.get_unchecked_mut(..slen) };
    if !rd_ino(st.lang_ino, pool_off, dst) {
        return None;
    }
    Some(unsafe { core::str::from_utf8_unchecked(dst) })
}

fn lean_localize_hook<'a>(key: &str, prefer_short: bool, out: &'a mut [u8]) -> Option<&'a str> {
    #[cfg(not(test))]
    {
        if st_mut().lang_ino < 2 {
            return None;
        }
        let base_h = fnv1a_32(key.as_bytes());
        if prefer_short
            && let Some(s) = lookup_hash((base_h ^ 0x1F).wrapping_mul(0x0100_0193), out)
        {
            return Some(s);
        }
        lookup_hash(base_h, out)
    }
    #[cfg(test)]
    {
        let _ = (key, prefer_short, out, fnv1a_32);
        None
    }
}

#[cfg(not(test))]
#[inline(never)]
fn fetch_glyph(cp: u16) -> Option<&'static GlyphSlot> {
    let st = st_mut();
    if st.font_ino < 2 {
        return None;
    }
    for s in &st.cache {
        if s.cp == cp {
            return Some(s);
        }
    }
    let mut ent = [0u8; 8];
    if !bsearch_8b(st.font_ino, st.font_count, cp as u32, true, &mut ent) {
        return None;
    }
    let idx = (st.evict as usize) & (GLYPH_CACHE_SLOTS - 1);
    st.evict = st.evict.wrapping_add(1);
    let slot = &mut st.cache[idx];
    if (ent[4] & 0x80) == 0 {
        let w = ((ent[5] >> 4) + 1) as usize;
        let h = ((ent[5] & 0x0F) + 1) as usize;
        let nbytes = (w * h + 7) >> 3;
        if nbytes > 10 {
            return None;
        }
        let boff =
            (u16::from_le_bytes([ent[2], ent[3]]) as usize) | (((ent[4] & 0x7F) as usize) << 16);
        let pool_off = 16 + ((st.font_count as usize) << 3) + boff;
        if !rd_ino(st.font_ino, pool_off, unsafe {
            slot.bmp.get_unchecked_mut(..nbytes)
        }) {
            slot.cp = 0;
            return None;
        }
    }
    slot.cp = cp;
    slot.dim_wh = ent[5];
    slot.adv = ent[6];
    slot.xyo = ent[7];
    slot.flags = ent[4] & 0x80;
    Some(slot)
}

fn lean_glyph_draw(
    canvas: &mut gfx::Canvas,
    x: i16,
    y: i16,
    cp: u16,
    min_x: i16,
    max_x: i16,
    color: gfx::Color,
) -> Option<i16> {
    #[cfg(not(test))]
    {
        let s = fetch_glyph(cp)?;
        if (s.flags & 0x80) == 0 {
            let w = (s.dim_wh >> 4) + 1;
            let h = (s.dim_wh & 0x0F) + 1;
            let xo = (s.xyo as i8) >> 4;
            let yo = ((s.xyo << 4) as i8) >> 4;
            gfx::media::draw_bitmap_clipped_mode(
                canvas,
                x + xo as i16,
                ((y + 1) - (h as i16) - (yo as i16)).max(0),
                w,
                h,
                &s.bmp,
                true,
                min_x,
                max_x,
                color,
            );
        }
        Some(s.adv as i16)
    }
    #[cfg(test)]
    {
        let _ = (canvas, x, y, cp, min_x, max_x, color);
        None
    }
}

fn lean_glyph_width(cp: u16) -> Option<i16> {
    #[cfg(not(test))]
    {
        fetch_glyph(cp).map(|s| s.adv as i16)
    }
    #[cfg(test)]
    {
        let _ = cp;
        None
    }
}

#[inline(never)]
fn open_hdr<D: kernfs::BlockDevice>(
    storage: &mut kernfs::KernFS<'_, D>,
    path: &str,
    b: &mut [u8; 16],
) -> u16 {
    if !path.is_empty()
        && let Ok(ino) = storage.lookup_ino(path)
        && ino >= 2
        && storage.read_ino_at(ino, 0, b).unwrap_or(0) == 16
    {
        return ino;
    }
    0
}

/// Bind the active flat `LNG1` language pack and `/user/fonts/tiny5.fnt` external glyph pack.
#[inline(never)]
pub fn reload_os<D: kernfs::BlockDevice>(
    storage: &mut kernfs::KernFS<'_, D>,
    sys: &crate::config::SystemConfig,
) {
    let st = st_mut();
    st.lang_ino = 0;
    st.font_ino = 0;
    #[cfg(not(test))]
    {
        st.miss_h = [0; 4];
        for s in &mut st.cache {
            s.cp = 0;
        }
    }
    let mut b = [0u8; 16];
    let mut hook: Option<gfx::text::LocalizeHookFn> = None;
    if sys.lang_active != 0 {
        for path in [sys.lang_path_str(), ACTIVE_LANG_PATH] {
            let ino = open_hdr(storage, path, &mut b);
            if ino != 0
                && u32::from_be_bytes([b[0], b[1], b[2], b[3]]) == FILE_ID_LANG_PACK
                && (b[13] & LANG_PACK_FLAG_BPE) == 0
            {
                st.lang_ino = ino;
                st.lang_count = u16::from_le_bytes([b[6], b[7]]);
                hook = Some(lean_localize_hook);
                break;
            }
        }
    }
    let fino = open_hdr(storage, TINY5_FONT_PATH, &mut b);
    let mut fh: Option<gfx::text::ExtGlyphDrawFn> = None;
    let mut fw: Option<gfx::text::ExtGlyphWidthFn> = None;
    if fino != 0 && u32::from_be_bytes([b[0], b[1], b[2], b[3]]) == FILE_ID_FONT_PACK && b[10] == 3
    {
        st.font_ino = fino;
        st.font_count = u16::from_le_bytes([b[6], b[7]]);
        fh = Some(lean_glyph_draw);
        fw = Some(lean_glyph_width);
    }
    gfx::text::set_ext_font_hooks(fh, fw);
    gfx::text::set_localize_hook(hook);
}
