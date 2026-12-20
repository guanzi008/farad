//! Dynamic Application Package Catalog & Discovery.
//!
//! Scans KernFS (`/apps/`) for launchable packages (`.app` and `.pkg` with `exec_type == App`),
//! extracts identity metadata, flags invalid/corrupted files at the top,
//! and caches entries for the OS launcher and Settings manager.

use kernel::runtime::KrxExecType;
#[cfg(all(feature = "filesystem", any(test, not(feature = "krx_native"))))]
use kernel::runtime::KrxPreamble;
use utils::format::InlineStr;

/// Cached catalog entry for an installed package (`48 B` fixed stride, `4 B` aligned;
/// all `u8`/`bool` fields sit in offsets `0..31` for 1-insn Cortex-M0+ `ldrb`).
#[derive(Debug, Clone)]
#[repr(C, align(4))]
pub struct PackageCatalogEntry {
    pub exec_type: KrxExecType,
    pub is_valid: bool,
    pub icon_id: u16,
    /// Self-contained 8x8 monochrome icon bitmap from `SECTION_ASSETS` (`[0; 8]` when absent).
    /// Placed at offset 4 (4-byte aligned) to avoid Cortex-M0+ `__aeabi_uwrite4` traps.
    pub icon_8: [u8; 8],
    /// File byte offset of the package's embedded `16x16` `ASSET_ICON_16` bitmap (`0` when absent).
    pub icon_16_off: u16,
    pub title: InlineStr<12>,
    pub path: InlineStr<20>,
}

const _: () = assert!(core::mem::size_of::<PackageCatalogEntry>() == 48);

impl PackageCatalogEntry {
    #[inline(always)]
    pub fn filename(&self) -> &str {
        extract_filename(self.path.as_str())
    }

    #[inline(always)]
    pub fn has_custom_icon_8(&self) -> bool {
        let w = unsafe { &*(&self.icon_8 as *const [u8; 8] as *const [u32; 2]) };
        (w[0] | w[1]) != 0
    }

    /// Resolve the package's 8x8 icon: prefers embedded `SECTION_ASSETS` `ASSET_ICON_8`,
    /// falling back to the `icon_id` system glyph.
    pub fn resolved_icon_8(&self) -> &'static [u8; 8] {
        if self.has_custom_icon_8() {
            unsafe { &*(&self.icon_8 as *const [u8; 8]) }
        } else {
            gfx::icons::system_icon(u8::try_from(self.icon_id).unwrap_or(::abi::icon::APPS))
                .unwrap_or(gfx::icons::ICON_APPS)
        }
    }

    /// Built-in 16x16 launcher icon fallback resolved from `icon_id`.
    #[inline(always)]
    pub fn resolved_icon_16(&self) -> &'static [u8; 32] {
        gfx::icons::icon_16(u8::try_from(self.icon_id).unwrap_or(::abi::icon::APPS))
    }
}

// Launchable user-facing package extensions. Services (`.svc`), daemons (`.dmn`), drivers
// (`.drv`) and system modules (`.mod`) are never Home entries, so they are rejected by name
// before any header I/O.
utils::static_bytes!(static PKG_EXTS = b"apppkg";);

#[cfg(feature = "filesystem")]
fn is_package_ext(bytes: &[u8]) -> bool {
    let n = bytes.len();
    if n <= 4 {
        return false;
    }
    let bp = bytes.as_ptr();
    if unsafe { *bp.add(n - 4) } != b'.' {
        return false;
    }
    let (e0, e1, e2) = unsafe { (*bp.add(n - 3), *bp.add(n - 2), *bp.add(n - 1)) };
    let pp = PKG_EXTS.as_ptr();
    let mut i = 0;
    while i + 3 <= PKG_EXTS.len() {
        if unsafe { e0 == *pp.add(i) && e1 == *pp.add(i + 1) && e2 == *pp.add(i + 2) } {
            return true;
        }
        i += 3;
    }
    false
}

pub fn extract_filename(path: &str) -> &str {
    let start = gfx::text::rfind_byte(path, b'/').map_or(0, |i| i + 1);
    &path[start..]
}

#[cfg(all(feature = "krx_native", not(test)))]
pub const MAX_CATALOG_PACKAGES: usize = 4;
#[cfg(any(not(feature = "krx_native"), test))]
pub const MAX_CATALOG_PACKAGES: usize = 8;
pub const MAX_CATALOG_ACTIONS: usize = 2;

/// Cached declared action from a KRX app's `SECTION_ACTIONS` (16 B, wire-identical to `KrxActionDecl`
/// with `flags` byte repurposed as `pkg_idx` for zero-unpacking copy).
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct CatalogAction {
    pub action_id: u16,
    pub scope_mask: u8,
    pub pkg_idx: u8,
    pub label: [u8; 12],
}

const _: () = assert!(core::mem::size_of::<CatalogAction>() == 16);

impl CatalogAction {
    pub fn label_str(&self) -> &str {
        let len = self.label.iter().position(|&b| b == 0).unwrap_or(12);
        utils::format::ascii_str(&self.label[..len]).unwrap_or("")
    }
}

/// In-memory sliding-window catalog of discovered dynamic packages.
/// Hot scalars sit at offset `0..8` for 1-instruction Cortex-M0+ `ldrb`/`ldrh` access.
#[repr(C)]
pub struct PackageCatalog {
    /// Next entry index in `entries` pending lazy KRX header hydration (`== entries.len()` when done).
    pub hydrated_len: u8,
    /// Whether `/apps/vfo.pkg` is installed (occupies Launcher slot 0).
    pub has_vfo_krx: bool,
    /// Whether `/apps/settings.pkg` is installed (occupies Launcher slot 1).
    pub has_settings_krx: bool,
    pub scanned: bool,
    /// Global user-app index corresponding to `entries[0]`.
    pub win_start: u16,
    /// Total number of non-builtin `.pkg` user apps in `/apps/` (unbounded).
    pub total_apps: u16,
    pub entries: heapless::Vec<PackageCatalogEntry, MAX_CATALOG_PACKAGES>,
    pub actions: heapless::Vec<CatalogAction, MAX_CATALOG_ACTIONS>,
}

impl PackageCatalog {
    pub const fn new() -> Self {
        Self {
            entries: heapless::Vec::new(),
            actions: heapless::Vec::new(),
            win_start: 0,
            total_apps: 0,
            hydrated_len: 0,
            has_vfo_krx: false,
            has_settings_krx: false,
            scanned: false,
        }
    }

    /// Mark catalog dirty to trigger a re-scan on next access.
    #[inline(always)]
    pub fn mark_dirty(&mut self) {
        self.scanned = false;
    }

    /// True while one or more entries in the active window still await lazy header hydration.
    #[inline(always)]
    pub fn needs_hydration(&self) -> bool {
        (self.hydrated_len as usize) < self.entries.len()
    }

    /// Returns true if any valid user app or core `.pkg` override (`vfo.pkg`/`settings.pkg`) exists.
    #[inline(always)]
    pub fn has_any_apps(&self) -> bool {
        self.has_vfo_krx || self.has_settings_krx || self.entries.iter().any(|e| e.is_valid)
    }

    /// Resolve a user app by its global index (`0..total_apps`) if currently cached in the window.
    #[inline(always)]
    pub fn entry_at_global(&self, global_app_idx: u16) -> Option<&PackageCatalogEntry> {
        let rel = global_app_idx.checked_sub(self.win_start)? as usize;
        self.entries.get(rel)
    }

    /// Drop the just-hydrated (`idx == hydrated_len - 1`), non-launchable entry from the window
    /// and the global app count. Cached `actions` reference earlier entries only, so their
    /// `pkg_idx` values stay valid; the next entry slides into `idx` and is hydrated next.
    pub fn remove_entry(&mut self, idx: usize) {
        // Bubble to the tail with in-place swaps and pop (no generic `Vec::remove` shifting).
        for i in idx + 1..self.entries.len() {
            self.entries.swap(i - 1, i);
        }
        if self.entries.pop().is_some() {
            self.hydrated_len = idx as u8;
            self.total_apps = self.total_apps.saturating_sub(1);
        }
    }

    /// Perform a cached zero-allocation discovery pass across `/apps/` in storage.
    #[cfg(feature = "filesystem")]
    #[inline(never)]
    pub fn scan<D: kernfs::BlockDevice>(&mut self, filesystem: &mut kernfs::KernFS<'_, D>) {
        if !self.scanned {
            self.begin_window(filesystem, 0);
            while self.hydrate_one(filesystem) {}
        }
    }

    /// Fast 0-header directory pass: counts all user apps and captures up to 12 paths starting
    /// at `start`, pre-populating filename stems so the UI renders immediately with zero lag.
    /// Call `hydrate_one()` on idle UI ticks to lazily load KRX headers and icons.
    #[cfg(feature = "filesystem")]
    #[inline(never)]
    pub fn begin_window<D: kernfs::BlockDevice>(
        &mut self,
        filesystem: &mut kernfs::KernFS<'_, D>,
        start: u16,
    ) {
        self.entries.clear();
        self.actions.clear();
        self.win_start = start;
        self.total_apps = 0;
        self.hydrated_len = 0;
        self.has_vfo_krx = false;
        self.has_settings_krx = false;

        let mut seen = 0u16;
        let _ = filesystem.list_dir("/apps", 0, &mut |name, size, _perm, is_dir, _ino| {
            let base = extract_filename(name);
            let b = base.as_bytes();
            if is_dir
                || size == 0
                || base.is_empty()
                || !is_package_ext(b)
                || utils::format::ascii_eq_ignore_case(base, "home.pkg")
            {
                return true;
            }
            if utils::format::ascii_eq_ignore_case(base, "vfo.pkg") {
                self.has_vfo_krx = true;
                return true;
            }
            if utils::format::ascii_eq_ignore_case(base, "settings.pkg") {
                self.has_settings_krx = true;
                return true;
            }
            let app_idx = seen;
            seen = seen.saturating_add(1);
            if app_idx < start || self.entries.len() >= MAX_CATALOG_PACKAGES {
                return true;
            }
            let dst_idx = self.entries.len();
            let entry = unsafe {
                let ptr = self.entries.as_mut_ptr().add(dst_idx);
                core::ptr::write_bytes(ptr, 0, 1);
                self.entries.set_len(dst_idx + 1);
                &mut *ptr
            };
            unsafe {
                core::ptr::copy_nonoverlapping(b"/apps/".as_ptr(), entry.path.buf.as_mut_ptr(), 6);
            }
            entry.path.len = utils::format::copy_trunc_utf8(&mut entry.path.buf, 6, base);
            entry.title.set(&base[..base.len().saturating_sub(4)]);
            entry.icon_id = ::abi::icon::APPS as u16;
            true
        });
        self.total_apps = seen;
        self.scanned = true;
    }

    /// Lazily reads and parses the KRX header for at most ONE unhydrated entry in the window.
    /// Returns `true` if work was performed (caller should redraw / schedule next idle tick).
    #[cfg(feature = "filesystem")]
    #[cfg(any(test, not(feature = "krx_native")))]
    #[inline(never)]
    pub fn hydrate_one<D: kernfs::BlockDevice>(
        &mut self,
        filesystem: &mut kernfs::KernFS<'_, D>,
    ) -> bool {
        let idx = self.hydrated_len as usize;
        if idx >= self.entries.len() {
            return false;
        }
        self.hydrated_len += 1;
        let path = self.entries[idx].path;
        if let Ok((hdr_buf, summary)) =
            crate::runtime::read_krx_summary_in_scratch(filesystem, path.as_str())
        {
            let entry = &mut self.entries[idx];
            if summary.preamble.execution_class().is_none() {
                return true;
            }
            if summary.exec_type != KrxExecType::App {
                // Valid non-app images (e.g. a stale `sysinfo.pkg` module sibling) are not
                // launchable: drop them so they never appear as Home tiles.
                self.remove_entry(idx);
                return true;
            }
            entry.is_valid = true;
            entry.exec_type = summary.exec_type;
            entry.icon_id = summary.icon_id;
            if let Some(title) = summary.title.filter(|t| !t.is_empty()) {
                entry.title.set(title);
            }
            if let Some(assets) = summary.aux.assets {
                if let Some((_, _, ic8)) =
                    KrxPreamble::find_icon_in_assets(assets, kernel::runtime::ASSET_ICON_8)
                    && ic8.len() >= 8
                {
                    entry.icon_8.copy_from_slice(&ic8[..8]);
                }
                if let Some((_, _, ic16)) =
                    KrxPreamble::find_icon_in_assets(assets, kernel::runtime::ASSET_ICON_16)
                    && ic16.len() >= 32
                {
                    let off = ic16.as_ptr() as usize - hdr_buf.as_ptr() as usize;
                    if off <= u16::MAX as usize {
                        entry.icon_16_off = off as u16;
                    }
                }
            }
            let act_body = summary.aux.actions.unwrap_or(&[]);
            let mut aoff = 0usize;
            while aoff + kernel::runtime::KrxActionDecl::SIZE <= act_body.len()
                && self.actions.len() < MAX_CATALOG_ACTIONS
            {
                let alen = self.actions.len();
                unsafe {
                    let dst = self.actions.as_mut_ptr().add(alen);
                    core::ptr::copy_nonoverlapping(
                        act_body.as_ptr().add(aoff),
                        dst.cast::<u8>(),
                        kernel::runtime::KrxActionDecl::SIZE,
                    );
                    (*dst).pkg_idx = idx as u8;
                    self.actions.set_len(alen + 1);
                }
                aoff += kernel::runtime::KrxActionDecl::SIZE;
            }
        }
        true
    }

    #[cfg(not(feature = "filesystem"))]
    pub fn scan<D: kernfs::BlockDevice>(&mut self, _filesystem: &mut kernfs::KernFS<'_, D>) {}

    #[cfg(not(feature = "filesystem"))]
    pub fn begin_window<D: kernfs::BlockDevice>(
        &mut self,
        _filesystem: &mut kernfs::KernFS<'_, D>,
        _start: u16,
    ) {
    }

    #[cfg(any(not(feature = "filesystem"), all(feature = "krx_native", not(test))))]
    pub fn hydrate_one<D: kernfs::BlockDevice>(
        &mut self,
        _filesystem: &mut kernfs::KernFS<'_, D>,
    ) -> bool {
        false
    }
}

pub static mut PACKAGE_CATALOG: PackageCatalog = PackageCatalog::new();

pub fn get_catalog() -> &'static mut PackageCatalog {
    unsafe { &mut *core::ptr::addr_of_mut!(PACKAGE_CATALOG) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_krx_header_and_app_type_validate() {
        const SCRIPTS_KRX: &[u8] =
            include_bytes!("../../../../../packages/apps/scripts/scripts.pkg");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(SCRIPTS_KRX.len());
        let summary =
            KrxPreamble::summarize(&SCRIPTS_KRX[..hdr_len]).expect("scripts.pkg header must parse");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert_eq!(summary.title(), "Scripts");
        assert_eq!(summary.exec_type, KrxExecType::App);
        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Paged)
        );
        let assets = summary
            .aux
            .assets
            .expect("scripts.pkg must include icon assets");
        assert!(KrxPreamble::find_icon_in_assets(assets, kernel::runtime::ASSET_ICON_16).is_some());
    }

    #[test]
    fn pkgman_mod_header_and_seal_validate() {
        const PKGMAN_MOD: &[u8] = include_bytes!("../../../../../packages/sys/pkgman/pkgman.mod");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(PKGMAN_MOD.len());
        let summary =
            KrxPreamble::summarize(&PKGMAN_MOD[..hdr_len]).expect("pkgman.mod header must parse");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert_eq!(summary.title(), "Packages");
        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Paged)
        );
        let exec = summary
            .exec()
            .expect("pkgman.mod must have execution section");
        let page_size = exec.page_size as usize;
        assert!(page_size > 0 && page_size <= 2048);
        assert!(
            (exec.payload_size as usize) + page_size <= crate::data::arena::TRANSIENT_ARENA_BYTES,
            "pkgman.mod root ({}) + page ({}) exceeds TRANSIENT_ARENA_BYTES ({})",
            exec.payload_size,
            page_size,
            crate::data::arena::TRANSIENT_ARENA_BYTES
        );
    }

    #[test]
    fn panic_mod_header_validates_within_max_header_size() {
        const PANIC_MOD: &[u8] = include_bytes!("../../../../../packages/sys/panic/panic.mod");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(PANIC_MOD.len());
        let summary = KrxPreamble::summarize(&PANIC_MOD[..hdr_len])
            .expect("panic.mod header must parse within KrxPreamble::MAX_HEADER_SIZE");

        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Paged)
        );
        assert_eq!(summary.exec_type, KrxExecType::Module);
        assert!(
            summary.aux.actions.is_none(),
            "panic.mod is a boot-time panic screen and should not register a Settings page"
        );
        assert_eq!(summary.title(), "Panic");
        assert_eq!(
            summary.abi,
            ::abi::VERSION,
            "rebuild packages: ./kern pkg all"
        );
        assert!(summary.exec().is_some());
        #[cfg(feature = "krx_native")]
        {
            assert!(
                summary.aux.block_map.is_some(),
                "panic.mod must carry P1 block_map"
            );
        }
    }

    #[test]
    fn splash_mod_header_and_icons_validate() {
        const SPLASH_MOD: &[u8] = include_bytes!("../../../../../packages/sys/splash/splash.mod");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(SPLASH_MOD.len());
        let summary = KrxPreamble::summarize(&SPLASH_MOD[..hdr_len])
            .expect("splash.mod header must parse within KrxPreamble::MAX_HEADER_SIZE");

        assert_eq!(summary.exec_type, KrxExecType::Module);
        assert_eq!(summary.title(), "Splash");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert!(summary.exec().is_some());
        // Splash declares only `HOOK`-scoped Settings integrations (no launcher shortcuts).
        assert!(summary.aux.actions.is_some());
        assert_eq!(
            KrxPreamble::find_icon_asset(SPLASH_MOD, kernel::runtime::ASSET_ICON_8)
                .map(|(w, h, b)| (w, h, b.len())),
            Some((8, 8, 8))
        );
        assert_eq!(
            KrxPreamble::find_icon_asset(SPLASH_MOD, kernel::runtime::ASSET_ICON_16)
                .map(|(w, h, b)| (w, h, b.len())),
            Some((16, 16, 32))
        );
    }

    #[test]
    fn rust_krx_package_and_self_contained_icon_assets_validate() {
        const HELLO_RUST: &[u8] =
            include_bytes!("../../../../../packages/examples/hello_rust/hello_rust.pkg");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(HELLO_RUST.len());
        let summary = KrxPreamble::summarize(&HELLO_RUST[..hdr_len])
            .expect("hello_rust.pkg header must parse");
        assert_eq!(summary.title(), "Hello Rust");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Native)
        );
        let (w8, h8, bits8) =
            KrxPreamble::find_icon_asset(HELLO_RUST, kernel::runtime::ASSET_ICON_8)
                .expect("hello_rust.pkg must carry its 8x8 icon in SECTION_ASSETS");
        assert_eq!((w8, h8, bits8.len()), (8, 8, 8));
        assert_eq!(bits8[0], 0b0011_1100);
        let (w16, h16, bits16) =
            KrxPreamble::find_icon_asset(HELLO_RUST, kernel::runtime::ASSET_ICON_16)
                .expect("hello_rust.pkg must carry its 16x16 icon in SECTION_ASSETS");
        assert_eq!((w16, h16, bits16.len()), (16, 16, 32));

        let cat = PackageCatalog::new();
        let _ = cat;
        let mut entry = PackageCatalogEntry {
            exec_type: KrxExecType::App,
            is_valid: true,
            title: InlineStr::from_str("Hello Rust"),
            path: InlineStr::from_str("/apps/hello_rust.pkg"),
            icon_16_off: 128,
            icon_id: summary.icon_id,
            icon_8: [0; 8],
        };
        entry.icon_8.copy_from_slice(bits8);
        assert_eq!(entry.resolved_icon_8(), bits8);
        assert_eq!(bits16.len(), 32);
    }

    #[test]
    fn core_settings_krx_package_validates_header_and_icons() {
        const SETTINGS_KRX: &[u8] =
            include_bytes!("../../../../../packages/core/settings/settings.pkg");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(SETTINGS_KRX.len());
        let summary = KrxPreamble::summarize(&SETTINGS_KRX[..hdr_len])
            .expect("settings.pkg header must parse");
        assert_eq!(summary.title(), "Settings");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Paged)
        );
        let (w8, h8, bits8) =
            KrxPreamble::find_icon_asset(SETTINGS_KRX, kernel::runtime::ASSET_ICON_8)
                .expect("settings.pkg must carry its 8x8 icon in SECTION_ASSETS");
        assert_eq!((w8, h8, bits8.len()), (8, 8, 8));
        assert_eq!(bits8, gfx::icons::ICON_APP_SETTINGS);
        let (w16, h16, bits16) =
            KrxPreamble::find_icon_asset(SETTINGS_KRX, kernel::runtime::ASSET_ICON_16)
                .expect("settings.pkg must carry its 16x16 icon in SECTION_ASSETS");
        assert_eq!((w16, h16, bits16.len()), (16, 16, 32));
        assert_eq!(bits16, gfx::icons::ICON_16_SETTINGS);
        #[cfg(feature = "krx_native")]
        {
            assert!(
                summary.aux.block_map.is_some(),
                "settings.pkg must carry P1 block_map"
            );
        }
    }

    #[test]
    fn core_vfo_krx_package_validates_header_and_icons() {
        const VFO_KRX: &[u8] = include_bytes!("../../../../../packages/core/vfo/vfo.pkg");
        let hdr_len = KrxPreamble::MAX_HEADER_SIZE.min(VFO_KRX.len());
        let summary = KrxPreamble::summarize(&VFO_KRX[..hdr_len]).expect("vfo.pkg header parses");
        assert_eq!(summary.title(), "Radio");
        assert_eq!(summary.abi, ::abi::VERSION);
        assert_eq!(
            summary.preamble.execution_class(),
            Some(kernel::runtime::KrxClass::Native)
        );
        let (w8, h8, bits8) = KrxPreamble::find_icon_asset(VFO_KRX, kernel::runtime::ASSET_ICON_8)
            .expect("vfo.pkg must carry its 8x8 icon in SECTION_ASSETS");
        assert_eq!((w8, h8, bits8.len()), (8, 8, 8));
        assert_eq!(bits8, gfx::icons::ICON_APP_RADIO);
        let (w16, h16, bits16) =
            KrxPreamble::find_icon_asset(VFO_KRX, kernel::runtime::ASSET_ICON_16)
                .expect("vfo.pkg must carry its 16x16 icon in SECTION_ASSETS");
        assert_eq!((w16, h16, bits16.len()), (16, 16, 32));
        assert_eq!(bits16, gfx::icons::ICON_16_RADIO);
    }
}
