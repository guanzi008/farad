//! KernFS v2: 256-Byte Page-Granular, CoW, Power-Loss-Safe Flash Filesystem.

use crate::device::{BlockDevice, FsError};
use crate::format::*;
#[cfg(feature = "secure_fs")]
use crypto::ascon::Ascon128;
use crypto::crc::CrcEngine;

#[cfg(feature = "secure_fs")]
const SECURE_NONCE_LEN: usize = 16;
#[cfg(feature = "secure_fs")]
const SECURE_TAG_LEN: usize = 16;
#[cfg(feature = "secure_fs")]
const SECURE_HDR_LEN: usize = SECURE_NONCE_LEN + SECURE_TAG_LEN;

/// 8-byte open file descriptor handle for zero-path-walk positional I/O.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Fd {
    pub ino: u16,
    pub perm: u8,
    pub flags: u8,
    pub size: u32,
}

const _: () = assert!(core::mem::size_of::<Fd>() == 8);

#[derive(Clone, Copy)]
pub(crate) enum MetaQuery<'a> {
    Child(u16, &'a [u8]),
    FreeSlot,
    /// `(dir_ino, first_ino)`: children of `dir_ino` with inode number `>= first_ino`.
    ListDir(u16, u16),
    CountFiles,
    CountEncrypted,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FsStats {
    pub active_files: u16,
    pub used_sectors: u16,
    pub free_sectors: u16,
    pub deleted_sectors: u16,
    pub wear_cycles: u32,
    pub total_sectors: u16,
}

impl FsStats {
    /// Total sectors available for new writes: currently erased plus GC-reclaimable obsolete sectors.
    #[inline(always)]
    pub const fn avail_sectors(&self) -> u16 {
        self.free_sectors.saturating_add(self.deleted_sectors)
    }

    /// Approximate usable payload bytes available for new writes (`15 * 256 = 3,840 B` per sector).
    #[inline(always)]
    pub const fn avail_bytes(&self) -> usize {
        (self.avail_sectors() as usize) * (DATA_PAGES_PER_BLOCK * PAGE_SIZE)
    }
}

#[repr(C)]
pub struct KernFS<'a, D: BlockDevice> {
    // Keep hot 1-byte/2-byte flags and counters within Thumb-1 imm5 offsets (<= 31 / <= 62).
    pub(crate) cur_alloc_page: u8,
    pub(crate) low_power: bool,
    pub(crate) mounted: bool,
    pub(crate) in_gc: bool,
    pub(crate) block_seq: u16,
    pub(crate) cur_alloc_block: u16,
    pub(crate) hot_next: u8,
    pub(crate) _pad_hot: u8,
    pub(crate) active_files: u16,
    pub(crate) cur_page: u16,
    pub(crate) data_ino: u16,
    pub(crate) data_lpage: u16,
    pub(crate) data_phys: u16,
    pub dev: &'a mut D,
    pub(crate) format_epoch: u32,
    pub(crate) super_seq: u32,
    pub(crate) global_gen: u32,
    pub(crate) total_erases: u32,
    pub(crate) hot_hashes: [u32; 4],
    pub(crate) hot_inos: [u16; 4],
    pub(crate) cur_tag: PageTag,
    pub(crate) cur_inode: Inode,
    pub(crate) meta_pages: [u16; MAX_META_GROUPS],
    pub(crate) block_table: [u8; MAX_BLOCKS],
    pub(crate) page_buf: [u8; PAGE_SIZE],
    #[cfg(feature = "secure_fs")]
    pub(crate) session_unlocked: bool,
    #[cfg(feature = "secure_fs")]
    pub(crate) key_installed: bool,
    #[cfg(feature = "secure_fs")]
    pub(crate) nonce_ctr: u32,
    #[cfg(feature = "secure_fs")]
    pub(crate) enc_key: [u8; 16],
}

impl<'a, D: BlockDevice> KernFS<'a, D> {
    /// Initialize a `KernFS` directly in uninitialized storage to avoid large
    /// by-value stack copy temporaries during firmware startup.
    pub unsafe fn init_in_place(dst: *mut Self, dev: &'a mut D) {
        unsafe {
            core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
            core::ptr::write(core::ptr::addr_of_mut!((*dst).cur_alloc_page), 1);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).block_seq), 1);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).dev), dev);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).format_epoch), 1);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).super_seq), 1);
            core::ptr::write(core::ptr::addr_of_mut!((*dst).global_gen), 1);
            core::ptr::write_bytes(
                core::ptr::addr_of_mut!((*dst).block_table) as *mut u8,
                BLOCK_TBL_ERASED,
                MAX_BLOCKS,
            );
            #[cfg(feature = "secure_fs")]
            core::ptr::write(core::ptr::addr_of_mut!((*dst).nonce_ctr), 1);
        }
    }

    #[cfg(feature = "secure_fs")]
    pub fn set_encryption_key(&mut self, key: [u8; 16]) {
        self.enc_key = key;
        self.key_installed = true;
        self.session_unlocked = true;
    }

    pub fn unlock_session(&mut self) {
        #[cfg(feature = "secure_fs")]
        {
            self.session_unlocked = self.key_installed;
        }
    }

    pub fn lock_session(&mut self) {
        #[cfg(feature = "secure_fs")]
        {
            self.session_unlocked = false;
            for b in self.enc_key.iter_mut() {
                unsafe { core::ptr::write_volatile(b, 0) };
            }
            core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
            self.key_installed = false;
        }
    }

    #[inline(always)]
    pub fn is_session_unlocked(&self) -> bool {
        #[cfg(feature = "secure_fs")]
        {
            self.session_unlocked
        }
        #[cfg(not(feature = "secure_fs"))]
        {
            true
        }
    }

    pub fn new(dev: &'a mut D) -> Self {
        let mut fs = core::mem::MaybeUninit::<Self>::uninit();
        unsafe {
            Self::init_in_place(fs.as_mut_ptr(), dev);
            fs.assume_init()
        }
    }

    #[inline(always)]
    pub(crate) fn invalidate_cache(&mut self) {
        self.cur_page = 0;
        self.data_ino = 0;
    }

    #[inline(always)]
    pub(crate) fn hot_cache_clear(&mut self) {
        self.hot_hashes = [0; 4];
        self.hot_inos = [0; 4];
        self.hot_next = 0;
    }

    #[inline(always)]
    pub(crate) fn hot_cache_evict_ino(&mut self, ino: u16) {
        let mut i = 0usize;
        while i < 4 {
            if self.hot_inos[i] == ino {
                self.hot_inos[i] = 0;
                self.hot_hashes[i] = 0;
            }
            i += 1;
        }
    }

    #[inline(always)]
    fn hot_cache_insert(&mut self, hash: u32, ino: u16) {
        let mut i = 0usize;
        while i < 4 {
            if self.hot_hashes[i] == hash && self.hot_inos[i] >= 2 {
                self.hot_inos[i] = ino;
                return;
            }
            i += 1;
        }
        let slot = (self.hot_next & 3) as usize;
        self.hot_hashes[slot] = hash;
        self.hot_inos[slot] = ino;
        self.hot_next = self.hot_next.wrapping_add(1) & 3;
    }

    pub(crate) fn reset_tables(&mut self) {
        self.hot_cache_clear();
        self.cur_inode.ino = 0;
        self.invalidate_cache();
        self.active_files = 0;
        self.meta_pages.fill(0);
        self.block_table.fill(BLOCK_TBL_ERASED);
    }

    /// Enable or clear the brown-out guard (blocks erases/writes below safe voltage).
    pub fn set_low_power(&mut self, low_power: bool) {
        self.low_power = low_power;
    }

    pub(crate) fn page_counts(&self) -> (u16, u16, u16) {
        let mut free_pages = 0u16;
        let mut obs_pages = 0u16;
        let mut bad_blocks = 0u16;
        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            let v = self.block_table[b];
            if v == BLOCK_TBL_BAD {
                bad_blocks += 1;
            } else {
                free_pages += (v >> 4) as u16;
                obs_pages += (v & 0x0F) as u16;
            }
        }
        (free_pages, obs_pages, bad_blocks)
    }

    pub fn stats(&self) -> FsStats {
        let total = D::TOTAL_BLOCKS as u16;
        let (free_pages, obs_pages, bad_blocks) = self.page_counts();
        let usable_blocks = (D::TOTAL_BLOCKS - FIRST_DATA_BLOCK) as u16 - bad_blocks;
        let free_sectors = (((free_pages as u32) * 4369 + 4368) >> 16) as u16;
        let deleted_sectors = (((obs_pages as u32) * 4369 + 4368) >> 16) as u16;
        let used_sectors =
            usable_blocks.saturating_sub(free_sectors.saturating_add(deleted_sectors));
        FsStats {
            active_files: self.active_files,
            used_sectors,
            free_sectors,
            deleted_sectors,
            wear_cycles: self.total_erases.max(self.global_gen),
            total_sectors: total,
        }
    }

    pub(crate) fn read_tag(&mut self, phys_page: u16) -> Result<(), FsError> {
        let (block, slot) = split_phys_page(phys_page);
        if block < FIRST_DATA_BLOCK || block >= D::TOTAL_BLOCKS || slot == 0 {
            return Err(FsError::CorruptedData);
        }
        self.dev
            .read(tag_flash_offset(block, slot), self.cur_tag.as_bytes_mut())
    }

    pub(crate) fn load_page(&mut self, phys_page: u16) -> Result<(), FsError> {
        if phys_page != 0 && self.cur_page == phys_page {
            return Ok(());
        }
        self.cur_page = 0;
        self.read_tag(phys_page)?;
        self.dev
            .read(page_flash_offset(phys_page), &mut self.page_buf)?;
        if CrcEngine::crc32(&self.page_buf) != self.cur_tag.crc32 {
            return Err(FsError::CorruptedData);
        }
        self.cur_page = phys_page;
        Ok(())
    }

    pub(crate) fn load_page_or_zero(&mut self, phys: u16) -> Result<(), FsError> {
        if phys != 0 {
            self.load_page(phys)
        } else {
            self.cur_page = 0;
            self.page_buf.fill(0);
            Ok(())
        }
    }

    #[inline(never)]
    pub(crate) fn program_page_buf(
        &mut self,
        phys: u16,
        ino: u16,
        page_idx: u16,
        kind: u8,
    ) -> Result<u16, FsError> {
        self.invalidate_cache();
        let (block, slot) = split_phys_page(phys);
        self.global_gen = self.global_gen.wrapping_add(1);
        self.cur_tag = PageTag {
            ino,
            page_idx,
            generation: self.global_gen,
            state: TAG_STATE_COMMITTED,
            kind,
            _pad: 0xFFFF,
            crc32: CrcEngine::crc32(&self.page_buf),
        };
        if self
            .dev
            .program(tag_flash_offset(block, slot) + 8, &[TAG_STATE_WRITING])
            .is_err()
            || self
                .dev
                .program(page_flash_offset(phys), &self.page_buf)
                .is_err()
            || self
                .dev
                .program(tag_flash_offset(block, slot), self.cur_tag.as_bytes())
                .is_err()
        {
            self.block_table[block] = BLOCK_TBL_BAD;
            return Err(FsError::IoError);
        }
        Ok(phys)
    }

    pub(crate) fn set_tag_state(&mut self, phys_page: u16, new_state: u8) -> Result<(), FsError> {
        let (block, slot) = split_phys_page(phys_page);
        if block < FIRST_DATA_BLOCK || block >= D::TOTAL_BLOCKS || slot == 0 {
            return Ok(());
        }
        if new_state == TAG_STATE_OBSOLETE
            && self.read_tag(phys_page).is_ok()
            && self.cur_tag.state == TAG_STATE_OBSOLETE
        {
            return Ok(());
        }
        self.dev
            .program(tag_flash_offset(block, slot) + 8, &[new_state])?;
        if new_state == TAG_STATE_OBSOLETE {
            let v = self.block_table[block];
            if v != BLOCK_TBL_BAD {
                let free = v >> 4;
                let obs = (v & 0x0F).saturating_add(1).min(DATA_PAGES_PER_BLOCK as u8);
                self.block_table[block] = (free << 4) | obs;
            }
        }
        Ok(())
    }

    /// O(1) direct inode read by inode number `ino >= 2`.
    pub(crate) fn read_inode(
        &mut self,
        ino: u16,
        out: Option<&mut Inode>,
    ) -> Result<bool, FsError> {
        if ino < 2 {
            return Ok(false);
        }
        let g = ((ino - 2) >> 2) as usize;
        let slot = ((ino - 2) & 3) as usize;
        if g >= MAX_META_GROUPS || self.meta_pages[g] == 0 {
            return Ok(false);
        }
        self.load_page(self.meta_pages[g])?;
        let dst = out.unwrap_or(&mut self.cur_inode);
        Inode::read_slot_into(&self.page_buf, slot, dst);
        Ok(dst.ino == ino)
    }

    #[inline(never)]
    pub(crate) fn scan_meta(
        &mut self,
        query: MetaQuery<'_>,
        mut list_cb: Option<&mut dyn FnMut(&str, usize, u8, bool, u16) -> bool>,
    ) -> Result<u16, FsError> {
        let mut matched: u16 = 0;
        let first_ino = match query {
            MetaQuery::ListDir(_, first) => first.max(2),
            _ => 2,
        };
        for g in ((first_ino as usize - 2) >> 2)..MAX_META_GROUPS {
            let mp = self.meta_pages[g];
            if mp == 0 {
                if matches!(query, MetaQuery::FreeSlot) {
                    return Ok((g as u16 * 4) + 2);
                }
                continue;
            }
            self.load_page(mp)?;
            for slot in 0..INODES_PER_PAGE {
                let slot_ino = (g as u16 * 4) + (slot as u16) + 2;
                let slot_free = Inode::slot_is_free(&self.page_buf, slot);
                if matches!(query, MetaQuery::FreeSlot) {
                    if slot_free {
                        return Ok(slot_ino);
                    }
                    continue;
                }
                if slot_free || slot_ino < first_ino {
                    continue;
                }
                Inode::read_slot_into(&self.page_buf, slot, &mut self.cur_inode);
                match query {
                    MetaQuery::Child(parent_ino, name_bytes) => {
                        if self.cur_inode.parent_ino == parent_ino
                            && (name_bytes.is_empty() || self.cur_inode.name_bytes() == name_bytes)
                        {
                            return Ok(slot_ino);
                        }
                    }
                    MetaQuery::ListDir(dir_ino, _) => {
                        if self.cur_inode.parent_ino == dir_ino {
                            matched += 1;
                            if let Some(cb) = list_cb.as_deref_mut()
                                && !cb(
                                    self.cur_inode.name_str(),
                                    self.cur_inode.size as usize,
                                    self.cur_inode.perm,
                                    self.cur_inode.is_dir(),
                                    slot_ino,
                                )
                            {
                                return Ok(matched);
                            }
                        }
                    }
                    MetaQuery::CountFiles => {
                        if !self.cur_inode.is_dir() {
                            matched += 1;
                        }
                    }
                    MetaQuery::CountEncrypted => {
                        if !self.cur_inode.is_dir() && (self.cur_inode.perm & 0x08) != 0 {
                            matched += 1;
                        }
                    }
                    MetaQuery::FreeSlot => {}
                }
            }
        }
        Ok(matched)
    }

    pub fn count_encrypted_files(&mut self) -> usize {
        if !self.mounted {
            return 0;
        }
        self.scan_meta(MetaQuery::CountEncrypted, None).unwrap_or(0) as usize
    }

    #[inline(always)]
    pub(crate) fn find_child_inode(
        &mut self,
        parent_ino: u16,
        name: &[u8],
    ) -> Result<bool, FsError> {
        Ok(self.scan_meta(MetaQuery::Child(parent_ino, name), None)? != 0)
    }

    pub(crate) fn alloc_ino(&mut self) -> Result<u16, FsError> {
        let ino = self.scan_meta(MetaQuery::FreeSlot, None)?;
        if ino == 0 {
            Err(FsError::CapacityFull)
        } else {
            Ok(ino)
        }
    }

    pub(crate) fn init_new_cur_inode(&mut self, parent_ino: u16, name: &[u8]) {
        self.cur_inode = Inode::EMPTY;
        self.cur_inode.parent_ino = parent_ino;
        let l = name.len().min(MAX_NAME_LEN);
        self.cur_inode.name[..l].copy_from_slice(&name[..l]);
        self.cur_inode.name_len = l as u8;
    }

    /// Commits a modified or deleted (`inode.ino == 0`) inode at `target_ino` in a single atomic page write.
    #[inline(never)]
    pub(crate) fn commit_inode_at(
        &mut self,
        target_ino: u16,
        inode: Option<&Inode>,
        extra_obsolete: &[u16],
    ) -> Result<(), FsError> {
        let new_mp = self.alloc_page_no_gc()?;
        let g = (((target_ino - 2) >> 2) as usize) & (MAX_META_GROUPS - 1);
        let slot = ((target_ino - 2) & 3) as usize;
        let old_mp = self.meta_pages[g];
        self.load_page_or_zero(old_mp)?;
        self.invalidate_cache();
        inode
            .unwrap_or(&self.cur_inode)
            .write_slot(&mut self.page_buf, slot);
        self.program_page_buf(new_mp, 0, g as u16, TAG_KIND_META)?;
        self.meta_pages[g] = new_mp;
        if old_mp != 0 {
            let _ = self.set_tag_state(old_mp, TAG_STATE_OBSOLETE);
        }
        for &ep in extra_obsolete {
            if ep != 0 {
                let _ = self.set_tag_state(ep, TAG_STATE_OBSOLETE);
            }
        }
        Ok(())
    }

    #[inline(always)]
    pub(crate) fn commit_inode(
        &mut self,
        inode: &Inode,
        extra_obsolete: &[u16],
    ) -> Result<(), FsError> {
        self.commit_inode_at(inode.ino, Some(inode), extra_obsolete)
    }

    #[inline(always)]
    pub(crate) fn commit_cur_inode(&mut self, extra_obsolete: &[u16]) -> Result<(), FsError> {
        self.commit_inode_at(self.cur_inode.ino, None, extra_obsolete)
    }

    /// Resolves `path` and loads the target into `self.cur_inode` if found (`Ok(true)`).
    /// When not found and `create_dirs == true`, initializes `self.cur_inode` with `parent_ino` and `basename` (`Ok(false)`).
    #[inline(never)]
    pub(crate) fn resolve_path(&mut self, path: &str, create_dirs: bool) -> Result<bool, FsError> {
        let b = path.as_bytes();
        let mut end = b.len();
        if end == 0 || end > 31 || b[0] != b'/' {
            return Err(FsError::InvalidPath);
        }
        for j in 1..end {
            if b[j] == b'.' && b[j - 1] == b'.' {
                return Err(FsError::InvalidPath);
            }
        }
        while end > 1 && b[end - 1] == b'/' {
            end -= 1;
        }
        if end <= 1 {
            return Err(FsError::InvalidPath);
        }
        let mut parent = ROOT_INO;
        let mut i = 1usize;
        loop {
            let start = i;
            while i < end && b[i] != b'/' {
                i += 1;
            }
            let seg = &b[start..i];
            if seg.is_empty() || seg == b"." || seg.len() > MAX_NAME_LEN {
                return Err(FsError::InvalidPath);
            }
            if !self.mounted {
                if i == end {
                    return Err(FsError::NotFound);
                }
                i += 1;
                continue;
            }
            let found = self.find_child_inode(parent, seg)?;
            if i == end {
                if !found {
                    if !create_dirs {
                        return Err(FsError::NotFound);
                    }
                    self.init_new_cur_inode(parent, seg);
                }
                return Ok(found);
            }
            i += 1; // skip '/'
            if found {
                if !self.cur_inode.is_dir() {
                    return Err(FsError::InvalidPath);
                }
                parent = self.cur_inode.ino;
            } else {
                if !create_dirs {
                    return Err(FsError::NotFound);
                }
                let ino = self.alloc_ino()?;
                self.init_new_cur_inode(parent, seg);
                self.cur_inode.ino = ino;
                self.cur_inode.flags = INODE_FLAG_DIR;
                self.commit_cur_inode(&[])?;
                parent = ino;
            }
        }
    }

    pub(crate) fn lookup_inode(&mut self, path: &str) -> Result<(), FsError> {
        let hash = CrcEngine::crc32(path.as_bytes());
        if self.mounted {
            let mut i = 0usize;
            while i < 4 {
                let ino = self.hot_inos[i];
                if ino >= 2 && self.hot_hashes[i] == hash {
                    if self.cur_inode.ino == ino {
                        return Ok(());
                    }
                    if self.read_inode(ino, None).unwrap_or(false) {
                        return Ok(());
                    }
                    self.hot_inos[i] = 0;
                    self.hot_hashes[i] = 0;
                    break;
                }
                i += 1;
            }
        }
        self.resolve_path(path, false)?;
        self.hot_cache_insert(hash, self.cur_inode.ino);
        Ok(())
    }

    pub fn exists(&mut self, path: &str) -> bool {
        self.lookup_inode(path).is_ok()
    }

    pub fn stat_info(&mut self, path: &str) -> Result<(usize, bool), FsError> {
        self.lookup_inode(path)?;
        Ok((self.cur_inode.size as usize, self.cur_inode.is_dir()))
    }

    #[inline(always)]
    pub fn file_size(&mut self, path: &str) -> Result<usize, FsError> {
        self.stat_info(path).map(|(sz, _)| sz)
    }

    #[inline(always)]
    pub fn cur_ino(&self) -> u16 {
        self.cur_inode.ino
    }

    pub fn get_permission(&mut self, path: &str) -> Result<u8, FsError> {
        self.lookup_inode(path)?;
        Ok(self.cur_inode.perm)
    }

    pub fn create_dir(&mut self, path: &str) -> Result<(), FsError> {
        if path == "/" {
            return if self.mounted {
                Ok(())
            } else {
                Err(FsError::NotFound)
            };
        }
        if self.resolve_path(path, true)? {
            return if self.cur_inode.is_dir() {
                Ok(())
            } else {
                Err(FsError::InvalidPath)
            };
        }
        self.cur_inode.ino = self.alloc_ino()?;
        self.cur_inode.flags = INODE_FLAG_DIR;
        self.commit_cur_inode(&[])
    }

    pub(crate) fn resolve_inode_page(
        &mut self,
        inode: &Inode,
        lpage_idx: usize,
    ) -> Result<u16, FsError> {
        let depth = inode.depth;
        let s = if depth == DEPTH_DIRECT {
            lpage_idx
        } else if depth == DEPTH_SINGLE_INDIRECT {
            lpage_idx >> 7
        } else {
            return Ok(0);
        };
        if s >= MAX_L1_ROOTS {
            return Ok(0);
        }
        let mut p = inode.l1_page(s);
        if p != 0 && depth == DEPTH_SINGLE_INDIRECT {
            self.load_page(p)?;
            p = read_idx_u16(&self.page_buf, lpage_idx & 0x7F);
        }
        Ok(p)
    }

    #[inline(never)]
    pub(crate) fn resolve_data_page(&mut self, lpage_idx: u16) -> Result<u16, FsError> {
        let idx = lpage_idx as usize;
        match self.cur_inode.depth {
            DEPTH_DIRECT => Ok(if idx < MAX_L1_ROOTS {
                self.cur_inode.l1_page(idx)
            } else {
                0
            }),
            DEPTH_SINGLE_INDIRECT => {
                let s = idx >> 7;
                if s >= MAX_L1_ROOTS {
                    return Ok(0);
                }
                let l1 = self.cur_inode.l1_page(s);
                if l1 == 0 {
                    return Ok(0);
                }
                self.load_page(l1)?;
                Ok(read_idx_u16(&self.page_buf, idx & 0x7F))
            }
            _ => Ok(0),
        }
    }

    /// Return `(ino, depth, size)` and up to `MAX_L1_ROOTS` (`12`) L1 physical page IDs for the
    /// already-loaded `cur_inode` with zero additional flash I/O.
    pub fn cur_inode_extents(&self, out_l1: &mut [u16]) -> Option<(u16, u8, u32)> {
        if self.cur_inode.ino == 0 || self.cur_inode.is_dir() || self.cur_inode.is_inline() {
            return None;
        }
        out_l1.fill(0);
        let n = out_l1.len().min(MAX_L1_ROOTS);
        for i in 0..n {
            out_l1[i] = self.cur_inode.l1_page(i);
        }
        Some((
            self.cur_inode.ino,
            self.cur_inode.depth,
            self.cur_inode.size,
        ))
    }

    /// Return `(depth, size)` and up to `MAX_L1_ROOTS` (`12`) L1 physical page IDs (`<= 384 KiB`).
    /// Used by Stage-2 `kboot` and `FsRead::EXTENTS` to stream verified firmware images over DMA.
    pub fn file_extents(&mut self, path: &str, out_l1: &mut [u16]) -> Result<(u8, u32), FsError> {
        self.lookup_inode(path)?;
        let (_, depth, size) = self.cur_inode_extents(out_l1).ok_or(FsError::InvalidPath)?;
        Ok((depth, size))
    }

    /// Open a file and return an 8-byte descriptor for zero-path-walk positional I/O.
    pub fn open(&mut self, path: &str, write: bool) -> Result<Fd, FsError> {
        self.lookup_inode(path)?;
        if self.cur_inode.is_dir() {
            return Err(FsError::InvalidPath);
        }
        if write && (self.cur_inode.perm & (ATTR_READ_ONLY | ATTR_SYSTEM)) != 0 {
            return Err(FsError::AccessDenied);
        }
        if (self.cur_inode.perm & ATTR_ENCRYPTED) != 0 && !self.is_session_unlocked() {
            return Err(FsError::EncryptedNoKey);
        }
        Ok(Fd {
            ino: self.cur_inode.ino,
            perm: self.cur_inode.perm,
            flags: self.cur_inode.flags,
            size: self.cur_inode.size,
        })
    }

    #[inline(always)]
    pub fn read_fd(&mut self, fd: Fd, off: usize, dst: &mut [u8]) -> Result<usize, FsError> {
        if (fd.perm & ATTR_ENCRYPTED) != 0 {
            return Err(FsError::EncryptedNoKey);
        }
        self.read_ino_at(fd.ino, off, dst)
    }

    #[inline(always)]
    pub fn read_struct<T: Copy>(&mut self, path: &str, out: &mut T) -> Result<usize, FsError> {
        let slice = unsafe {
            core::slice::from_raw_parts_mut(out as *mut T as *mut u8, core::mem::size_of::<T>())
        };
        self.read_file(path, slice)
    }

    #[inline(always)]
    pub fn write_struct<T: Copy>(&mut self, path: &str, data: &T) -> Result<(), FsError> {
        let slice = unsafe {
            core::slice::from_raw_parts(data as *const T as *const u8, core::mem::size_of::<T>())
        };
        self.write_file(path, slice)
    }

    pub fn lookup_ino(&mut self, path: &str) -> Result<u16, FsError> {
        self.lookup_inode(path)?;
        if (self.cur_inode.perm & ATTR_ENCRYPTED) != 0 {
            return Err(FsError::EncryptedNoKey);
        }
        Ok(self.cur_inode.ino)
    }

    pub fn read_file(&mut self, path: &str, buf: &mut [u8]) -> Result<usize, FsError> {
        #[cfg(feature = "secure_fs")]
        {
            self.lookup_inode(path)?;
            if (self.cur_inode.perm & ATTR_ENCRYPTED) != 0 {
                if !self.session_unlocked {
                    return Err(FsError::EncryptedNoKey);
                }
                let mut hdr = [0u8; SECURE_HDR_LEN];
                if self.read_cur_inode_at(0, &mut hdr)? < SECURE_HDR_LEN {
                    return Err(FsError::CorruptedData);
                }
                let mut nonce = [0u8; SECURE_NONCE_LEN];
                nonce.copy_from_slice(&hdr[..SECURE_NONCE_LEN]);
                let n = self.read_cur_inode_at(SECURE_HDR_LEN, buf)?;
                let cipher = Ascon128::new(self.enc_key);
                cipher.apply_keystream(&nonce, &mut buf[..n]);
                let expected = cipher.compute_mac(&nonce, path.as_bytes(), &buf[..n]);
                let mut diff = 0u8;
                for i in 0..SECURE_TAG_LEN {
                    diff |= expected[i] ^ hdr[SECURE_NONCE_LEN + i];
                }
                if diff != 0 {
                    buf[..n].fill(0);
                    return Err(FsError::CorruptedData);
                }
                return Ok(n);
            }
            self.read_cur_inode_at(0, buf)
        }
        #[cfg(not(feature = "secure_fs"))]
        {
            self.read_file_at(path, 0, buf)
        }
    }

    #[inline(always)]
    pub fn read_file_at(
        &mut self,
        path: &str,
        offset: usize,
        buf: &mut [u8],
    ) -> Result<usize, FsError> {
        self.lookup_ino(path)?;
        self.read_cur_inode_at(offset, buf)
    }

    pub fn read_ino_at(
        &mut self,
        ino: u16,
        offset: usize,
        buf: &mut [u8],
    ) -> Result<usize, FsError> {
        if !self.mounted || (self.cur_inode.ino != ino && !self.read_inode(ino, None)?) {
            return Err(FsError::NotFound);
        }
        if (self.cur_inode.perm & ATTR_ENCRYPTED) != 0 {
            return Err(FsError::EncryptedNoKey);
        }
        self.read_cur_inode_at(offset, buf)
    }

    #[inline(never)]
    pub fn read_cur_inode_at(&mut self, offset: usize, buf: &mut [u8]) -> Result<usize, FsError> {
        if self.cur_inode.is_dir() {
            return Err(FsError::InvalidPath);
        }
        let total = self.cur_inode.size as usize;
        if offset >= total || buf.is_empty() {
            return Ok(0);
        }
        let to_read = (total - offset).min(buf.len());
        if self.cur_inode.is_inline() {
            let end = (offset + to_read).min(MAX_INLINE_LEN);
            let n = end.saturating_sub(offset);
            unsafe {
                core::ptr::copy_nonoverlapping(
                    self.cur_inode.inline_data.as_ptr().add(offset),
                    buf.as_mut_ptr(),
                    n,
                );
            }
            return Ok(n);
        }
        let ino = self.cur_inode.ino;
        let depth = self.cur_inode.depth;
        let mut copied = 0usize;
        while copied < to_read {
            let pos = offset + copied;
            let start_lpage = pos >> 8;
            let in_page = pos & 0xFF;
            let rem_bytes = to_read - copied;
            let end_lpage = (pos + rem_bytes - 1) >> 8;
            let mut batch_pages = (end_lpage - start_lpage + 1).min(8);

            let mut phys_buf = [0u16; 8];
            if depth == DEPTH_DIRECT {
                let mut i = 0usize;
                while i < batch_pages {
                    let lp = start_lpage + i;
                    if lp < MAX_L1_ROOTS {
                        phys_buf[i] = self.cur_inode.l1_page(lp);
                    }
                    i += 1;
                }
            } else if depth == DEPTH_SINGLE_INDIRECT {
                let s = start_lpage >> 7;
                let off_in_l1 = start_lpage & 0x7F;
                batch_pages = batch_pages.min(128 - off_in_l1);
                if s < MAX_L1_ROOTS {
                    let l1_phys = self.cur_inode.l1_page(s);
                    if l1_phys != 0 {
                        // Load L1 index page into `self.page_buf` once; direct-DMA data reads below
                        // bypass `self.page_buf` so this L1 page stays cached across all 128 pages (32 KiB).
                        self.load_page(l1_phys)?;
                        let mut i = 0usize;
                        while i < batch_pages {
                            phys_buf[i] = read_idx_u16(&self.page_buf, off_in_l1 + i);
                            i += 1;
                        }
                    }
                }
            }

            let mut p_idx = 0usize;
            while p_idx < batch_pages && copied < to_read {
                let cur_in_page = if p_idx == 0 { in_page } else { 0 };
                let rem = to_read - copied;
                let first_phys = phys_buf[p_idx];

                // Fast zero-copy coalesced DMA burst for aligned full 256-byte pages:
                // streams directly into `buf` (preserving L1 index in `self.page_buf`)
                // and verifies each page's `PageTag` CRC-32 in-place.
                if cur_in_page == 0 && rem >= PAGE_SIZE && first_phys != 0 {
                    let max_full = (rem >> 8).min(batch_pages - p_idx);
                    let mut run_pages = 1usize;
                    while run_pages < max_full
                        && phys_buf[p_idx + run_pages] == first_phys.wrapping_add(run_pages as u16)
                    {
                        run_pages += 1;
                    }
                    let run_bytes = run_pages << 8;
                    let dst = &mut buf[copied..copied + run_bytes];
                    self.dev.read(page_flash_offset(first_phys), dst)?;
                    let mut k = 0usize;
                    while k < run_pages {
                        self.read_tag(first_phys.wrapping_add(k as u16))?;
                        if CrcEngine::crc32(&dst[(k << 8)..((k + 1) << 8)]) != self.cur_tag.crc32 {
                            return Err(FsError::CorruptedData);
                        }
                        k += 1;
                    }
                    self.data_ino = ino;
                    self.data_lpage = (start_lpage + p_idx + run_pages - 1) as u16;
                    self.data_phys = first_phys.wrapping_add((run_pages - 1) as u16);
                    copied += run_bytes;
                    p_idx += run_pages;
                } else {
                    let take = rem.min(PAGE_SIZE - cur_in_page);
                    if first_phys == 0 {
                        buf[copied..copied + take].fill(0);
                    } else {
                        self.load_page(first_phys)?;
                        buf[copied..copied + take]
                            .copy_from_slice(&self.page_buf[cur_in_page..cur_in_page + take]);
                    }
                    self.data_ino = ino;
                    self.data_lpage = (start_lpage + p_idx) as u16;
                    self.data_phys = first_phys;
                    copied += take;
                    p_idx += 1;
                }
            }
        }
        Ok(copied)
    }

    #[cfg(feature = "secure_fs")]
    fn write_encrypted(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        if !self.session_unlocked {
            return Err(FsError::EncryptedNoKey);
        }
        self.nonce_ctr = self.nonce_ctr.wrapping_add(1);
        let wear = self.stats().wear_cycles;
        let mut seed = [0u8; SECURE_NONCE_LEN];
        seed[..4].copy_from_slice(&self.nonce_ctr.to_le_bytes());
        seed[4..8].copy_from_slice(&wear.to_le_bytes());
        let cipher = Ascon128::new(self.enc_key);
        let nonce = cipher.compute_mac(&seed, path.as_bytes(), data);
        let tag = cipher.compute_mac(&nonce, path.as_bytes(), data);
        let mut ks = cipher.keystream_state(&nonce);
        let mut buf = [0u8; SECURE_HDR_LEN + 64];
        buf[..SECURE_NONCE_LEN].copy_from_slice(&nonce);
        buf[SECURE_NONCE_LEN..SECURE_HDR_LEN].copy_from_slice(&tag);
        let first = data.len().min(64);
        buf[SECURE_HDR_LEN..SECURE_HDR_LEN + first].copy_from_slice(&data[..first]);
        Ascon128::apply_keystream_chunk(&mut ks, &mut buf[SECURE_HDR_LEN..SECURE_HDR_LEN + first]);
        self.write_file_raw(path, &buf[..SECURE_HDR_LEN + first])?;
        let mut off = first;
        while off < data.len() {
            let n = (data.len() - off).min(64);
            buf[..n].copy_from_slice(&data[off..off + n]);
            Ascon128::apply_keystream_chunk(&mut ks, &mut buf[..n]);
            self.write_at(path, SECURE_HDR_LEN + off, &buf[..n])?;
            off += n;
        }
        Ok(())
    }

    pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        if self.low_power {
            return Err(FsError::LowPower);
        }
        if let Ok(perm) = self.get_permission(path) {
            if (perm & (ATTR_READ_ONLY | ATTR_SYSTEM)) != 0 {
                return Err(FsError::AccessDenied);
            }
            if (perm & ATTR_ENCRYPTED) != 0 {
                #[cfg(feature = "secure_fs")]
                return self.write_encrypted(path, data);
                #[cfg(not(feature = "secure_fs"))]
                return Err(FsError::EncryptedNoKey);
            }
        }
        self.write_file_raw(path, data)
    }

    fn write_file_raw(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        if self.low_power {
            return Err(FsError::LowPower);
        }
        let has_existing = self.resolve_path(path, true)?;
        if has_existing && self.cur_inode.is_dir() {
            return Err(FsError::InvalidPath);
        }
        if !has_existing && !self.has_free_room_for_new() {
            return Err(FsError::CapacityFull);
        }

        let mut old_depth = 0u8;
        let mut old_ptrs = core::mem::MaybeUninit::<[u8; MAX_INLINE_LEN]>::uninit();
        if has_existing {
            self.hot_cache_evict_ino(self.cur_inode.ino);
        }
        self.invalidate_cache();
        if has_existing {
            if !self.cur_inode.is_inline() {
                old_depth = self.cur_inode.depth;
                old_ptrs.write(self.cur_inode.inline_data);
            }
            self.cur_inode.inline_data = [0; MAX_INLINE_LEN];
        } else {
            self.cur_inode.ino = self.alloc_ino()?;
        }
        self.cur_inode.size = data.len() as u32;
        self.cur_inode.generation = self.global_gen + 1;

        if data.len() <= MAX_INLINE_LEN {
            self.cur_inode.flags = INODE_FLAG_INLINE;
            self.cur_inode.depth = DEPTH_NONE_OR_INLINE;
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    self.cur_inode.inline_data.as_mut_ptr(),
                    data.len(),
                );
            }
            self.commit_cur_inode(&[])?;
        } else {
            self.cur_inode.flags = 0;
            self.cur_inode.size = 0;
            self.cur_inode.depth = DEPTH_DIRECT;
            self.write_pages_at(0, data)?;
        }
        self.hot_cache_insert(CrcEngine::crc32(path.as_bytes()), self.cur_inode.ino);

        if has_existing {
            if old_depth != 0 {
                // SAFETY: `old_ptrs` is written above whenever `old_depth != 0`.
                self.mark_tree_obsolete(old_depth, unsafe { old_ptrs.assume_init_ref() });
            }
        } else {
            self.active_files = self.active_files.saturating_add(1);
        }
        Ok(())
    }

    pub fn write_at(&mut self, path: &str, offset: usize, data: &[u8]) -> Result<(), FsError> {
        match self.lookup_inode(path) {
            Ok(()) => {}
            Err(FsError::NotFound) if self.mounted => {
                if offset == 0 {
                    return self.write_file(path, data);
                }
                self.write_file(path, &[])?;
            }
            Err(e) => return Err(e),
        }
        if self.cur_inode.is_dir() {
            return Err(FsError::InvalidPath);
        }
        if self.low_power {
            return Err(FsError::LowPower);
        }
        let new_end = offset + data.len();
        let new_size = (self.cur_inode.size as usize).max(new_end);
        if new_size <= MAX_INLINE_LEN && self.cur_inode.is_inline() {
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    self.cur_inode.inline_data.as_mut_ptr().add(offset),
                    data.len(),
                );
            }
            self.cur_inode.size = new_size as u32;
            self.cur_inode.generation = self.global_gen + 1;
            return self.commit_cur_inode(&[]);
        }
        self.write_pages_at(offset, data)
    }

    pub fn append_file(&mut self, path: &str, data: &[u8]) -> Result<(), FsError> {
        let cur_sz = self.file_size(path).unwrap_or(0);
        self.write_at(path, cur_sz, data)
    }

    /// Append fixed or variable records in a bounded cyclic ring buffer (`max_bytes`).
    /// Persists the cyclic write cursor in `inode.root_page` (for `max_bytes <= 65535`).
    pub fn write_ring(&mut self, path: &str, max_bytes: usize, data: &[u8]) -> Result<(), FsError> {
        if let Ok(perm) = self.get_permission(path) {
            if (perm & (ATTR_READ_ONLY | ATTR_SYSTEM)) != 0 {
                return Err(FsError::AccessDenied);
            }
            if (perm & ATTR_ENCRYPTED) != 0 {
                return Err(FsError::EncryptedNoKey);
            }
        }
        if max_bytes == 0 || data.len() > max_bytes {
            return Err(FsError::CapacityFull);
        }
        let cur_sz = self.file_size(path).unwrap_or(0);
        if cur_sz + data.len() <= max_bytes {
            self.append_file(path, data)?;
            if self.lookup_inode(path).is_ok() {
                let end = cur_sz + data.len();
                self.cur_inode.flags |= INODE_FLAG_RING;
                self.cur_inode.root_page = if end >= max_bytes { 0 } else { end as u16 };
                let _ = self.commit_cur_inode(&[]);
            }
            Ok(())
        } else {
            match self.lookup_inode(path) {
                Ok(()) => {}
                Err(FsError::NotFound) if self.mounted => return self.write_file(path, data),
                Err(e) => return Err(e),
            }
            let raw_cur = self.cur_inode.root_page as usize;
            let cursor = if raw_cur >= max_bytes { 0 } else { raw_cur };
            let mut next_cursor = cursor + data.len();
            if next_cursor >= max_bytes {
                next_cursor -= max_bytes;
            }
            self.cur_inode.flags |= INODE_FLAG_RING;
            self.cur_inode.root_page = next_cursor as u16;
            let first = (max_bytes - cursor).min(data.len());
            self.write_pages_at(cursor, &data[..first])?;
            if first < data.len() {
                self.write_pages_at(0, &data[first..])?;
            }
            if (self.cur_inode.size as usize) > max_bytes {
                self.cur_inode.size = max_bytes as u32;
                let _ = self.commit_cur_inode(&[]);
            }
            Ok(())
        }
    }

    /// Unmount the filesystem and perform a full raw `0xFF` erase of the underlying flash device.
    pub fn wipe_raw(&mut self) -> Result<(), FsError> {
        self.mounted = false;
        self.dev.chip_erase()
    }
}
