//! Live Package Catalog & Persistent Capability Grant Store (`kernel::pkg`).
//!
//! Single source of truth shared by Home Launcher, `pkgman.mod`, Settings, and `kern_call`.
//! Supports incremental single-file upsert/remove on `/apps/` mutations so RigWire installs
//! and deletions appear live without full directory rescans.

use abi::{AppGrantRecord, Cap, CapabilitySet};
use utils::format::InlineStr;

/// Maximum cached packages in the live RAM catalog (`24 × 48 B = 1,152 B`).
pub const MAX_CATALOG_ENTRIES: usize = 24;

/// Maximum per-package capability revocation records (`16 × 16 B = 256 B`).
pub const MAX_GRANT_RECORDS: usize = 16;

/// Cached live catalog entry (`64 B` exact $2^6$ stride, `4 B` aligned).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct CatalogEntry {
    pub exec_type: u8,
    pub is_valid: bool,
    pub icon_id: u16,
    pub icon_8: [u8; 8],
    pub icon_16_off: u16,
    pub flags: u16,
    pub pkg_crc32: u32,
    pub file_size: u32,
    pub title: InlineStr<16>,
    pub filename: InlineStr<20>,
}

const _: () = {
    assert!(core::mem::size_of::<CatalogEntry>() == 64);
    assert!(core::mem::align_of::<CatalogEntry>() == 4);
};

impl CatalogEntry {
    pub const FLAG_UPDATE_PENDING: u16 = 1 << 0;
    pub const FLAG_SYSTEM_PAGE: u16 = 1 << 1;
    pub const FLAG_SYSTEM_ACTION: u16 = 1 << 2;
    pub const FLAG_BUILTIN: u16 = 1 << 3;

    pub const fn empty() -> Self {
        Self {
            exec_type: 0,
            is_valid: false,
            icon_id: 0,
            icon_8: [0; 8],
            icon_16_off: 0,
            flags: 0,
            pkg_crc32: 0,
            file_size: 0,
            title: InlineStr::new(),
            filename: InlineStr::new(),
        }
    }
}

/// Live RAM package catalog with monotonic `generation` for zero-polling UI updates.
pub struct PkgCatalog<const N: usize = MAX_CATALOG_ENTRIES> {
    entries: [CatalogEntry; N],
    len: u8,
    generation: u16,
}

impl<const N: usize> Default for PkgCatalog<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> PkgCatalog<N> {
    pub const fn new() -> Self {
        Self {
            entries: [CatalogEntry::empty(); N],
            len: 0,
            generation: 1,
        }
    }

    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline(always)]
    pub const fn generation(&self) -> u16 {
        self.generation
    }

    #[inline(always)]
    pub fn entries(&self) -> &[CatalogEntry] {
        &self.entries[..self.len as usize]
    }

    #[inline(always)]
    pub fn get(&self, idx: usize) -> Option<&CatalogEntry> {
        if idx < self.len as usize {
            Some(&self.entries[idx])
        } else {
            None
        }
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.generation = self.generation.wrapping_add(1).max(1);
    }

    /// Incrementally insert or update a single package entry by filename (RigWire / DFU hook).
    pub fn upsert(&mut self, entry: CatalogEntry) -> Option<usize> {
        let fname = entry.filename.as_str();
        let mut i = 0usize;
        while i < self.len as usize {
            if self.entries[i].filename.as_str() == fname {
                self.entries[i] = entry;
                self.generation = self.generation.wrapping_add(1).max(1);
                return Some(i);
            }
            i += 1;
        }
        if (self.len as usize) < N {
            let idx = self.len as usize;
            self.entries[idx] = entry;
            self.len += 1;
            self.generation = self.generation.wrapping_add(1).max(1);
            Some(idx)
        } else {
            None
        }
    }

    /// Remove a package entry by filename and compact the table in O(N).
    pub fn remove_by_filename(&mut self, filename: &str) -> bool {
        let mut i = 0usize;
        while i < self.len as usize {
            if self.entries[i].filename.as_str() == filename {
                let mut j = i;
                while j + 1 < self.len as usize {
                    self.entries[j] = self.entries[j + 1];
                    j += 1;
                }
                self.len -= 1;
                self.entries[self.len as usize] = CatalogEntry::empty();
                self.generation = self.generation.wrapping_add(1).max(1);
                return true;
            }
            i += 1;
        }
        false
    }

    /// Find an entry index by package CRC-32 identifier.
    pub fn find_by_crc(&self, pkg_crc32: u32) -> Option<usize> {
        let mut i = 0usize;
        while i < self.len as usize {
            if self.entries[i].pkg_crc32 == pkg_crc32 {
                return Some(i);
            }
            i += 1;
        }
        None
    }
}

/// Persistent per-package capability revocation store backed by `/pref/apps.cfg`.
pub struct GrantStore<const N: usize = MAX_GRANT_RECORDS> {
    records: [AppGrantRecord; N],
    len: u8,
}

impl<const N: usize> Default for GrantStore<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> GrantStore<N> {
    pub const fn new() -> Self {
        Self {
            records: [AppGrantRecord {
                pkg_id_crc32: 0,
                revoked_caps: 0,
                flags: 0,
                stack_div16: 0,
                persist_override: 0,
                record_crc32: 0,
            }; N],
            len: 0,
        }
    }

    pub fn records(&self) -> &[AppGrantRecord] {
        &self.records[..self.len as usize]
    }

    pub fn revoked_mask(&self, pkg_id_crc32: u32) -> u32 {
        let mut i = 0usize;
        while i < self.len as usize {
            if self.records[i].pkg_id_crc32 == pkg_id_crc32 {
                return self.records[i].revoked_caps;
            }
            i += 1;
        }
        0
    }

    /// Compute effective capability tokens: `(declared & hw_caps) & !revoked`.
    #[inline]
    pub fn effective_caps(
        &self,
        pkg_id_crc32: u32,
        declared: CapabilitySet,
        hw_caps: CapabilitySet,
    ) -> CapabilitySet {
        let revoked = self.revoked_mask(pkg_id_crc32);
        CapabilitySet::from_raw((declared.raw() & hw_caps.raw()) & !revoked)
    }

    /// Allow or deny a specific `Cap` for `pkg_id_crc32`.
    pub fn set_cap_allowed(&mut self, pkg_id_crc32: u32, cap: Cap, allowed: bool) -> bool {
        let bit = 1u32 << cap.bit();
        let mut i = 0usize;
        while i < self.len as usize {
            if self.records[i].pkg_id_crc32 == pkg_id_crc32 {
                if allowed {
                    self.records[i].revoked_caps &= !bit;
                } else {
                    self.records[i].revoked_caps |= bit;
                }
                return true;
            }
            i += 1;
        }
        if allowed {
            return true;
        }
        if (self.len as usize) < N {
            self.records[self.len as usize] = AppGrantRecord {
                pkg_id_crc32,
                revoked_caps: bit,
                flags: 0,
                stack_div16: 0,
                persist_override: 0,
                record_crc32: 0,
            };
            self.len += 1;
            true
        } else {
            false
        }
    }

    /// Purge grant entry when a package is uninstalled.
    pub fn purge(&mut self, pkg_id_crc32: u32) {
        let mut i = 0usize;
        while i < self.len as usize {
            if self.records[i].pkg_id_crc32 == pkg_id_crc32 {
                let mut j = i;
                while j + 1 < self.len as usize {
                    self.records[j] = self.records[j + 1];
                    j += 1;
                }
                self.len -= 1;
                return;
            }
            i += 1;
        }
    }
}

/// 8-byte ($2^3$) declarative binding from an intent or hook ID to a package inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct IntentBinding {
    pub intent_id: u16,
    pub pkg_ino: u16,
    pub action_id: u16,
    pub priority: u8,
    pub flags: u8,
}

const _: () = {
    assert!(core::mem::size_of::<IntentBinding>() == 8);
    assert!(core::mem::align_of::<IntentBinding>() == 4);
};

impl IntentBinding {
    pub const FLAG_FALLBACK: u8 = 1 << 0;

    pub const fn empty() -> Self {
        Self {
            intent_id: 0,
            pkg_ino: 0,
            action_id: 0,
            priority: 0,
            flags: 0,
        }
    }
}

/// Zero-allocation declarative intent & hook router (`kernel::pkg`).
///
/// Resolves system intents (`os.home`, `os.radio`, `os.settings`, `os.view.<fourcc>`)
/// and extension hooks (`hook.*`) directly to `(pkg_ino, action_id)` with zero
/// hardcoded `/apps/*.pkg` paths.
pub struct IntentRouter<const N: usize = 24> {
    bindings: [IntentBinding; N],
    len: u8,
}

impl<const N: usize> Default for IntentRouter<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> IntentRouter<N> {
    pub const fn new() -> Self {
        Self {
            bindings: [IntentBinding::empty(); N],
            len: 0,
        }
    }

    #[inline(always)]
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Register or update a `(intent_id, pkg_ino)` binding.
    pub fn register(&mut self, binding: IntentBinding) -> bool {
        let mut i = 0usize;
        while i < self.len as usize {
            if self.bindings[i].intent_id == binding.intent_id
                && self.bindings[i].pkg_ino == binding.pkg_ino
            {
                self.bindings[i] = binding;
                return true;
            }
            i += 1;
        }
        if (self.len as usize) < N {
            self.bindings[self.len as usize] = binding;
            self.len += 1;
            true
        } else {
            false
        }
    }

    /// Resolve the highest-priority binding for `intent_id`.
    pub fn resolve(&self, intent_id: u16) -> Option<IntentBinding> {
        let mut best: Option<IntentBinding> = None;
        let mut i = 0usize;
        while i < self.len as usize {
            let b = self.bindings[i];
            if b.intent_id == intent_id {
                match best {
                    None => best = Some(b),
                    Some(cur) if b.priority > cur.priority => best = Some(b),
                    _ => {}
                }
            }
            i += 1;
        }
        best
    }

    /// Collect all bindings matching a hook/intent ID into `out`, returning count written.
    pub fn collect(&self, intent_id: u16, out: &mut [IntentBinding]) -> usize {
        let mut n = 0usize;
        let mut i = 0usize;
        while i < self.len as usize && n < out.len() {
            if self.bindings[i].intent_id == intent_id {
                out[n] = self.bindings[i];
                n += 1;
            }
            i += 1;
        }
        n
    }

    /// Remove all bindings owned by an uninstalled package inode.
    pub fn unregister_ino(&mut self, pkg_ino: u16) {
        let mut write = 0usize;
        let mut read = 0usize;
        while read < self.len as usize {
            if self.bindings[read].pkg_ino != pkg_ino {
                self.bindings[write] = self.bindings[read];
                write += 1;
            }
            read += 1;
        }
        self.len = write as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_catalog_incremental_upsert_remove_and_generation() {
        let mut cat = PkgCatalog::<8>::new();
        let g0 = cat.generation();

        let mut e = CatalogEntry::empty();
        e.filename.set("hexview.pkg");
        e.title.set("HexView");
        e.pkg_crc32 = 0x1122_3344;
        e.file_size = 4096;
        assert_eq!(cat.upsert(e), Some(0));
        assert_eq!(cat.len(), 1);
        assert_ne!(cat.generation(), g0);

        // Updating same filename updates in-place without duplicating
        let g1 = cat.generation();
        e.file_size = 8192;
        assert_eq!(cat.upsert(e), Some(0));
        assert_eq!(cat.len(), 1);
        assert_eq!(cat.get(0).unwrap().file_size, 8192);
        assert_ne!(cat.generation(), g1);

        assert!(cat.remove_by_filename("hexview.pkg"));
        assert!(cat.is_empty());
        assert!(!cat.remove_by_filename("hexview.pkg"));
    }

    #[test]
    fn grant_store_revokes_and_restores_capabilities() {
        let mut grants = GrantStore::<4>::new();
        let declared = CapabilitySet::NONE
            .with(Cap::RadioRx)
            .with(Cap::RadioTx)
            .with(Cap::DisplayDirect);
        let hw = declared;

        assert!(grants.set_cap_allowed(0xABCD, Cap::RadioTx, false));
        let eff = grants.effective_caps(0xABCD, declared, hw);
        assert!(eff.contains(Cap::RadioRx));
        assert!(!eff.contains(Cap::RadioTx));

        assert!(grants.set_cap_allowed(0xABCD, Cap::RadioTx, true));
        assert!(
            grants
                .effective_caps(0xABCD, declared, hw)
                .contains(Cap::RadioTx)
        );
    }

    #[test]
    fn intent_router_resolves_priority_and_unregisters_on_uninstall() {
        let mut router = IntentRouter::<8>::new();
        let rom_home = IntentBinding {
            intent_id: abi::intent::OS_HOME,
            pkg_ino: 0,
            action_id: 0,
            priority: 1,
            flags: IntentBinding::FLAG_FALLBACK,
        };
        let user_home = IntentBinding {
            intent_id: abi::intent::OS_HOME,
            pkg_ino: 42,
            action_id: 1,
            priority: 10,
            flags: 0,
        };
        assert!(router.register(rom_home));
        assert!(router.register(user_home));
        assert_eq!(router.resolve(abi::intent::OS_HOME).unwrap().pkg_ino, 42);

        let mut list = [IntentBinding::empty(); 4];
        assert_eq!(router.collect(abi::intent::OS_HOME, &mut list), 2);

        // Uninstalling pkg_ino=42 cleanly falls back to ROM failsafe binding
        router.unregister_ino(42);
        assert_eq!(router.resolve(abi::intent::OS_HOME).unwrap().pkg_ino, 0);
    }
}
