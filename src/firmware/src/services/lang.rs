//! Live Localization & Per-App Language Pack Service (`LNG1`).
//!
//! Keeps only ~104 bytes of cached header/path state in SRAM (0 heap) and streams translations
//! directly from `/user/lang/<lang>.lng` (OS pack) and optional per-app `/user/lang/<app>_<cc>.lng`
//! packs. Switching language in Settings reloads immediately with zero reboot required.

#[cfg(not(test))]
use gfx::media::{CachedGlyphSlot, draw_cached_glyph};
use gfx::media::{
    FontGlyphCache, FontPackHeader, LANG_FONT_CJK_JA, LANG_FONT_CJK_ZH, LangPackHeader, fnv1a_32,
    fnv1a_32_short, lookup_lang_hash_streaming,
};

/// Power-of-two 32-byte RAM cache slot for hot UI translations (eliminates repeated SPI Flash
/// binary searches during 10 Hz marquee and kinetic scroll frames).
/// `len == 0xFF` marks a cached negative miss; `len == 0` marks an empty slot.
#[derive(Clone, Copy)]
#[repr(C)]
struct StrCacheSlot {
    key_hash: u32,
    len: u8,
    bytes: [u8; 27],
}

const _: () = assert!(core::mem::size_of::<StrCacheSlot>() == 32);

struct LangStrCache<const N: usize> {
    slots: [StrCacheSlot; N],
    next_evict: u8,
}

impl<const N: usize> LangStrCache<N> {
    #[cfg(test)]
    const fn new() -> Self {
        assert!(N.is_power_of_two() && N <= 256);
        Self {
            slots: [StrCacheSlot {
                key_hash: 0,
                len: 0,
                bytes: [0; 27],
            }; N],
            next_evict: 0,
        }
    }

    fn clear(&mut self) {
        for s in &mut self.slots {
            s.len = 0;
        }
        self.next_evict = 0;
    }

    fn lookup<'a>(&self, h: u32, out: &'a mut [u8]) -> Option<Option<&'a str>> {
        for s in &self.slots {
            if s.len != 0 && s.key_hash == h {
                if s.len == 0xFF {
                    return Some(None);
                }
                let n = s.len as usize;
                if n <= out.len() {
                    unsafe {
                        core::ptr::copy_nonoverlapping(s.bytes.as_ptr(), out.as_mut_ptr(), n);
                        return Some(Some(core::str::from_utf8_unchecked(out.get_unchecked(..n))));
                    }
                }
            }
        }
        None
    }

    fn insert(&mut self, h: u32, val: Option<&str>) {
        let idx = (self.next_evict as usize) & (N - 1);
        self.next_evict = self.next_evict.wrapping_add(1) & ((N - 1) as u8);
        let slot = unsafe { self.slots.get_unchecked_mut(idx) };
        slot.key_hash = h;
        match val {
            Some(s) if !s.is_empty() && s.len() <= slot.bytes.len() => {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        s.as_bytes().as_ptr(),
                        slot.bytes.as_mut_ptr(),
                        s.len(),
                    );
                }
                slot.len = s.len() as u8;
            }
            None => slot.len = 0xFF,
            _ => slot.len = 0,
        }
    }
}

fn open_hdr_16(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    out: &mut [u8; 16],
) -> u16 {
    if !path.is_empty()
        && let Ok(ino) = storage.lookup_ino(path)
        && ino >= 2
        && storage.read_ino_at(ino, 0, out).unwrap_or(0) == 16
    {
        return ino;
    }
    0
}

fn load_lang_hdr(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    out_hdr: &mut Option<LangPackHeader>,
) -> u16 {
    *out_hdr = None;
    let mut b = [0u8; 16];
    let ino = open_hdr_16(storage, path, &mut b);
    if ino != 0 {
        let h = LangPackHeader::from_bytes(&b);
        if h.is_valid() {
            *out_hdr = Some(h);
            return ino;
        }
    }
    0
}

fn build_lang_path(is_app: bool, stem: &[u8], code: &[u8], out: &mut [u8]) -> usize {
    let clen = gfx::text::find_byte(code, 0).unwrap_or(code.len());
    if clen == 0 {
        return 0;
    }
    let (prefix, ext): (&[u8], &[u8]) = if is_app {
        (b"/user/lang/", b".lng")
    } else {
        (b"/user/fonts/", b".fnt")
    };
    let sep = usize::from(!stem.is_empty());
    let total = prefix.len() + stem.len() + sep + clen + ext.len();
    if total > out.len() {
        return 0;
    }
    let dst = out.as_mut_ptr();
    let mut p = prefix.len();
    unsafe {
        core::ptr::copy_nonoverlapping(prefix.as_ptr(), dst, p);
        if sep != 0 {
            core::ptr::copy_nonoverlapping(stem.as_ptr(), dst.add(p), stem.len());
            p += stem.len();
            *dst.add(p) = b'_';
            p += 1;
        }
        core::ptr::copy_nonoverlapping(code.as_ptr(), dst.add(p), clen);
        core::ptr::copy_nonoverlapping(ext.as_ptr(), dst.add(p + clen), ext.len());
    }
    total
}

fn load_font_stem(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    stem: &[u8],
    out_hdr: &mut Option<FontPackHeader>,
) -> u16 {
    *out_hdr = None;
    let mut fbuf = [0u8; 24];
    let n = build_lang_path(false, b"", stem, &mut fbuf);
    if n > 0
        && let Some(fp) = utils::format::ascii_str(&fbuf[..n])
    {
        let mut b = [0u8; 16];
        let ino = open_hdr_16(storage, fp, &mut b);
        if ino != 0 {
            let h = FontPackHeader::from_bytes(&b);
            if h.is_valid() {
                *out_hdr = Some(h);
                return ino;
            }
        }
    }
    0
}

const CACHE_UNALLOCATED: u16 = 0xFFFF;

#[repr(C, align(4))]
struct LangArenaCache {
    glyph_cache: FontGlyphCache<8>,
    str_cache: LangStrCache<8>,
}

const LANG_CACHE_BYTES: usize = (core::mem::size_of::<LangArenaCache>() + 7) & !7;
const _: () = assert!(LANG_CACHE_BYTES <= 528);

impl LangArenaCache {
    fn clear(&mut self) {
        self.glyph_cache.clear();
        self.str_cache.clear();
    }
}

struct ActiveLang {
    os_hdr: Option<LangPackHeader>,
    app_hdr: Option<LangPackHeader>,
    base_font: Option<FontPackHeader>,
    extra_font_hdr: Option<FontPackHeader>,
    os_ino: u16,
    app_ino: u16,
    base_font_ino: u16,
    extra_font_ino: u16,
    cache_off: u16,
    app_stem: utils::format::InlineStr<12>,
}

impl ActiveLang {
    const fn new() -> Self {
        Self {
            os_hdr: None,
            app_hdr: None,
            base_font: None,
            extra_font_hdr: None,
            os_ino: 0,
            app_ino: 0,
            base_font_ino: 0,
            extra_font_ino: 0,
            cache_off: CACHE_UNALLOCATED,
            app_stem: utils::format::InlineStr::new(),
        }
    }

    #[inline(always)]
    fn cache_mut(&mut self) -> Option<&'static mut LangArenaCache> {
        if self.cache_off == CACHE_UNALLOCATED {
            None
        } else {
            Some(unsafe {
                &mut *(crate::data::arena::arena_base_ptr().add(self.cache_off as usize)
                    as *mut LangArenaCache)
            })
        }
    }
}

static mut ACTIVE_LANG: ActiveLang = ActiveLang::new();

fn state_mut() -> &'static mut ActiveLang {
    unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE_LANG) }
}

/// Active Zone A watermark owned by the dynamic localization glyph/string cache (`0` when English is active).
#[inline(always)]
pub fn zone_a_end_bytes() -> usize {
    let off = state_mut().cache_off;
    if off == CACHE_UNALLOCATED {
        0
    } else {
        (off as usize) + LANG_CACHE_BYTES
    }
}

pub fn reset_arena_cache() {
    state_mut().cache_off = CACHE_UNALLOCATED;
}

fn sync_arena_cache(st: &mut ActiveLang) {
    #[cfg(feature = "krx_native")]
    let fg_loaded = crate::runtime::native_runner::slot_ref().is_loaded;
    #[cfg(not(feature = "krx_native"))]
    let fg_loaded = false;

    let want = st.os_hdr.is_some() || st.app_hdr.is_some();
    if !want {
        if !fg_loaded {
            st.cache_off = CACHE_UNALLOCATED;
        } else if let Some(c) = st.cache_mut() {
            c.clear();
        }
    } else if st.cache_off == CACHE_UNALLOCATED && !fg_loaded {
        let off = crate::data::arena::zone_a_used_bytes();
        if off + LANG_CACHE_BYTES <= crate::data::arena::ZONE_A_MAX_BYTES {
            unsafe {
                core::ptr::write_bytes(
                    crate::data::arena::arena_base_ptr().add(off),
                    0,
                    LANG_CACHE_BYTES,
                );
            }
            st.cache_off = off as u16;
        }
    }
}

#[inline(always)]
pub fn is_active() -> bool {
    let st = state_mut();
    st.os_hdr.is_some() || st.app_hdr.is_some()
}

/// Extract bare stem from `/apps/settings.pkg` -> `"settings"`.
fn extract_stem(path: &str) -> &str {
    let fname = crate::apps::launcher::catalog::extract_filename(path);
    let end = gfx::text::rfind_byte(fname, b'.').unwrap_or(fname.len());
    &fname[..end]
}

/// Build `/user/lang/<stem>_<cc>.lng` into `out`, returning the slice length (0 if too long).
pub fn build_app_lang_path(stem: &str, lang_code: &[u8; 4], out: &mut [u8; 32]) -> usize {
    if stem.is_empty() {
        return 0;
    }
    build_lang_path(true, stem.as_bytes(), lang_code, out)
}

fn clear_os_state(st: &mut ActiveLang) {
    st.os_hdr = None;
    st.app_hdr = None;
    st.base_font = None;
    st.extra_font_hdr = None;
    st.os_ino = 0;
    st.app_ino = 0;
    st.base_font_ino = 0;
    st.extra_font_ino = 0;
    sync_arena_cache(st);
    gfx::text::set_ext_font_hooks(None, None);
    gfx::text::set_localize_hook(None);
}

/// Reload the active OS language pack immediately (zero reboot), mount companion external `.fnt`
/// packs (`/user/fonts/tiny5.fnt` + data-driven script pack), and re-bind any active app pack.
pub fn reload_os(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    sys: &crate::config::SystemConfig,
) {
    let st = state_mut();
    if sys.lang_active == 0 {
        if st.os_hdr.is_some()
            || st.app_hdr.is_some()
            || st.base_font.is_some()
            || st.extra_font_hdr.is_some()
            || st.cache_off != CACHE_UNALLOCATED
        {
            clear_os_state(st);
        }
        return;
    }
    if let Some(c) = st.cache_mut() {
        c.glyph_cache.clear();
    }
    st.os_ino = load_lang_hdr(storage, sys.lang_path_str(), &mut st.os_hdr);
    let Some(os_hdr) = st.os_hdr else {
        clear_os_state(st);
        return;
    };
    sync_arena_cache(st);
    st.base_font_ino = load_font_stem(storage, b"tiny5", &mut st.base_font);
    st.extra_font_ino = load_font_stem(storage, &os_hdr.lang_code, &mut st.extra_font_hdr);
    if st.extra_font_hdr.is_none() {
        let stem: &[u8] = if (os_hdr.font_hint & LANG_FONT_CJK_JA) != 0 {
            b"cjk_ja"
        } else if (os_hdr.font_hint & LANG_FONT_CJK_ZH) != 0 {
            b"cjk_zh"
        } else {
            b""
        };
        st.extra_font_ino = load_font_stem(storage, stem, &mut st.extra_font_hdr);
    }
    if st.base_font.is_some() || st.extra_font_hdr.is_some() {
        gfx::text::set_ext_font_hooks(Some(ext_glyph_draw_hook), Some(ext_glyph_width_hook));
    } else {
        gfx::text::set_ext_font_hooks(None, None);
    }
    gfx::text::set_localize_hook(Some(os_localize_hook));
    reload_bound_app(storage);
}

fn os_localize_hook<'a>(key: &str, prefer_short: bool, out: &'a mut [u8]) -> Option<&'a str> {
    #[cfg(not(test))]
    {
        return translate_opt(crate::kern_fs(), key, prefer_short, out);
    }
    #[cfg(test)]
    {
        let _ = (key, prefer_short, out);
        None
    }
}

#[cfg(not(test))]
fn fetch_ext_glyph(cp: u16) -> Option<&'static CachedGlyphSlot> {
    let st = state_mut();
    let (bh, bi, eh, ei) = (
        st.base_font,
        st.base_font_ino,
        st.extra_font_hdr,
        st.extra_font_ino,
    );
    let gc = &mut st.cache_mut()?.glyph_cache;
    if let Some(hit) = gc.peek(0, cp) {
        return hit;
    }
    if let Some(hit) = gc.peek(1, cp) {
        return hit;
    }
    let fs = crate::kern_fs();
    let base = (0u8, bh, bi);
    let extra = (1u8, eh, ei);
    let sources = if cp >= 0x1100 {
        [extra, base]
    } else {
        [base, extra]
    };
    for (pack_id, hdr_opt, ino) in sources {
        if let Some(hdr) = hdr_opt
            && ino >= 2
            && let Some(slot) = gc.fetch(
                pack_id,
                &hdr,
                |off, dst| fs.read_ino_at(ino, off, dst).unwrap_or(0),
                cp,
            )
        {
            return Some(unsafe { &*(slot as *const CachedGlyphSlot) });
        }
    }
    gc.put_miss(0, cp);
    None
}

fn ext_glyph_draw_hook(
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
        return fetch_ext_glyph(cp)
            .map(|slot| draw_cached_glyph(canvas, x, y + 1, slot, min_x, max_x, color));
    }
    #[cfg(test)]
    {
        let _ = (canvas, x, y, cp, min_x, max_x, color);
        None
    }
}

fn ext_glyph_width_hook(cp: u16) -> Option<i16> {
    #[cfg(not(test))]
    {
        return fetch_ext_glyph(cp).map(|slot| slot.entry.x_advance as i16);
    }
    #[cfg(test)]
    {
        let _ = cp;
        None
    }
}

fn reload_bound_app(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
) {
    let st = state_mut();
    st.app_hdr = None;
    st.app_ino = 0;
    if let Some(c) = st.cache_mut() {
        c.str_cache.clear();
    }
    if let Some(os_hdr) = st.os_hdr
        && !st.app_stem.is_empty()
    {
        let mut pbuf = [0u8; 32];
        let n = build_app_lang_path(st.app_stem.as_str(), &os_hdr.lang_code, &mut pbuf);
        if n > 0
            && let Some(p) = utils::format::ascii_str(&pbuf[..n])
        {
            st.app_ino = load_lang_hdr(storage, p, &mut st.app_hdr);
        }
    }
    sync_arena_cache(st);
}

/// Bind an optional per-app localized pack (`/user/lang/<stem>_<cc>.lng`) on KRX app launch.
pub fn bind_app(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    app_path: &str,
) {
    state_mut().app_stem.set(extract_stem(app_path));
    reload_bound_app(storage);
}

/// Clear any active per-app localization binding on KRX app exit.
pub fn unbind_app() {
    let st = state_mut();
    st.app_stem.clear();
    st.app_hdr = None;
    st.app_ino = 0;
    if let Some(c) = st.cache_mut() {
        c.str_cache.clear();
    }
    sync_arena_cache(st);
}

fn lookup_lang_slot<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    hdr: &LangPackHeader,
    ino: u16,
    primary_hash: u32,
    fallback_hash: Option<u32>,
    out: &'a mut [u8],
) -> Option<&'a str> {
    let mut read_fn = |off: usize, dst: &mut [u8]| storage.read_ino_at(ino, off, dst).unwrap_or(0);
    if let Some(s) = lookup_lang_hash_streaming(hdr, &mut read_fn, primary_hash, out) {
        return Some(s);
    }
    if let Some(fb) = fallback_hash {
        return lookup_lang_hash_streaming(hdr, &mut read_fn, fb, out);
    }
    None
}

/// Look up `key` via `RAM cache -> app pack -> OS pack`, returning `None` on miss or when inactive.
pub fn translate_opt<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    key: &str,
    prefer_short: bool,
    out: &'a mut [u8],
) -> Option<&'a str> {
    let st = state_mut();
    if st.os_hdr.is_none() && st.app_hdr.is_none() {
        return None;
    }
    let full_hash = fnv1a_32(key.as_bytes());
    let (primary_hash, fallback_hash) = if prefer_short {
        (fnv1a_32_short(key.as_bytes()), Some(full_hash))
    } else {
        (full_hash, None)
    };
    if let Some(c) = st.cache_mut()
        && let Some(hit) = c.str_cache.lookup(primary_hash, out)
    {
        return hit;
    }
    let mut found = None;
    for (hdr_opt, ino) in [(st.app_hdr, st.app_ino), (st.os_hdr, st.os_ino)] {
        if let Some(hdr) = hdr_opt
            && ino >= 2
        {
            found = lookup_lang_slot(storage, &hdr, ino, primary_hash, fallback_hash, out);
            if found.is_some() {
                break;
            }
        }
    }
    if let Some(c) = st.cache_mut() {
        c.str_cache.insert(primary_hash, found);
    }
    found
}

/// Translate `key` via `app pack -> OS pack -> English literal` with 0 SPI I/O when inactive.
#[inline(always)]
pub fn translate<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    key: &'a str,
    prefer_short: bool,
    out: &'a mut [u8],
) -> &'a str {
    translate_opt(storage, key, prefer_short, out).unwrap_or(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_lang_path_builds_cleanly_within_32_bytes() {
        let mut buf = [0u8; 32];
        let n = build_app_lang_path("settings", b"ja\0\0", &mut buf);
        assert_eq!(&buf[..n], b"/user/lang/settings_ja.lng");

        let n2 = build_app_lang_path("beacon", b"zhCN", &mut buf);
        assert_eq!(&buf[..n2], b"/user/lang/beacon_zhCN.lng");

        assert_eq!(extract_stem("/apps/settings.pkg"), "settings");
        assert_eq!(extract_stem("/apps/calib.mod"), "calib");
    }

    #[test]
    fn associative_lang_str_cache_avoids_conflicts_and_evicts_ring() {
        let mut cache = LangStrCache::<4>::new();
        let mut out = [0u8; 32];
        assert!(cache.lookup(0x1001, &mut out).is_none());

        // Same low bits (`0x1001` and `0x2001`) must coexist without conflict eviction
        cache.insert(0x1001, Some("Settings"));
        cache.insert(0x2001, Some("Radio"));
        cache.insert(0x1002, None);
        cache.insert(0x1003, Some("Audio"));
        assert_eq!(cache.lookup(0x1001, &mut out), Some(Some("Settings")));
        assert_eq!(cache.lookup(0x2001, &mut out), Some(Some("Radio")));
        assert_eq!(cache.lookup(0x1002, &mut out), Some(None));
        assert_eq!(cache.lookup(0x1003, &mut out), Some(Some("Audio")));

        // 5th insert evicts oldest ring slot (`0x1001`)
        cache.insert(0x1004, Some("Display"));
        assert!(cache.lookup(0x1001, &mut out).is_none());
        assert_eq!(cache.lookup(0x1004, &mut out), Some(Some("Display")));

        cache.clear();
        assert!(cache.lookup(0x1004, &mut out).is_none());
    }
}
