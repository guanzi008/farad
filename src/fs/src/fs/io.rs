//! KernFS v2.1 Positional File Read, Write, Append, Encrypted, and Ring-Log I/O.

use super::{Fd, KernFS};
use crate::device::{BlockDevice, FsError};
use crate::format::*;
use crypto::crc::CrcEngine;

impl<'a, D: BlockDevice> KernFS<'a, D> {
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
                if batch_pages == 1
                    && self.data_ino == ino
                    && self.data_lpage == start_lpage as u16
                    && self.data_phys != 0
                {
                    phys_buf[0] = self.data_phys;
                } else {
                    let s = start_lpage >> 7;
                    let off_in_l1 = start_lpage & 0x7F;
                    batch_pages = batch_pages.min(128 - off_in_l1);
                    if s < MAX_L1_ROOTS {
                        let l1_phys = self.cur_inode.l1_page(s);
                        if l1_phys != 0 {
                            self.load_page(l1_phys)?;
                            let mut i = 0usize;
                            while i < batch_pages {
                                phys_buf[i] = read_idx_u16(&self.page_buf, off_in_l1 + i);
                                i += 1;
                            }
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
