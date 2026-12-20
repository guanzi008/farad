//! Two-Tier Application & Daemon Swap / Hibernation Manager (`app_hibernation`).
//!
//! - **Tier 1 (Volatile RAM RLE/Raw/All-Zero)**: `MAX_SWAP_SLOTS` × `64 B` (`256 B` SRAM)
//!   LRU-managed slots with `16 B` `KrxSwapHeader` + CRC-16 for instant sub-millisecond resume
//!   and **zero flash wear** on frequent app/daemon toggles.
//! - **Tier 2 (Deduplicated KernFS `/sys/swap/` Spill)**: Spills larger states (`> 48 B`) or
//!   LRU-evicted Tier-1 slots into `/sys/swap/aXX.swp` via `KERNEL_IO_SCRATCH` (`512 B`).
//!   - **Mathematically minimal flash wear**:
//!     1. **All-zero fast path** (`SWAP_FLAG_ALL_ZERO`): stores `0 B` payload in Tier-1 RAM (0 flash writes).
//!     2. **CRC-32 flash dedup** (`SwapDedupTracker`): skips SPI NOR program/erase completely whenever
//!        identical bytes are already persisted in `/sys/swap/aXX.swp`.
//!     3. **Zero-write restore + live-bit separation**: `swap_in_tiered` clears only the in-RAM
//!        `TIER2_LIVE_MASK` bit and leaves `/sys/swap/aXX.swp` intact on flash (0 tombstone writes
//!        on restore, 0 stale-state resurrection, and dedup remains hot across suspend/resume cycles).

use kernel::runtime::{KrxSwapHeader, SWAP_FLAG_COMPRESSED_RLE, SwapDedupTracker};

/// Maximum concurrent Tier-1 hibernated slots in volatile SRAM (`4 × 64 B = 256 B`).
pub const MAX_SWAP_SLOTS: usize = 4;

/// Tier-1 payload size per slot (`64 B` power-of-two slot geometry: `16 B` header + `48 B` payload).
pub const SWAP_PAYLOAD_SIZE: usize = 48;

/// Flag bit indicating the entire saved state was all-zero (`0 B` compressed payload, 0 flash wear).
pub const SWAP_FLAG_ALL_ZERO: u16 = 0x0002;

const TIER2_BUCKETS: usize = 16;

static mut TIER2_DEDUP: SwapDedupTracker<TIER2_BUCKETS> = SwapDedupTracker::new();
/// Bitmask of Tier-2 buckets holding an unconsumed (live) checkpoint (`2 B` SRAM).
/// Separated from `TIER2_DEDUP.valid_mask` (which tracks what CRC is physically on flash) so
/// restores require **0 flash writes** while preventing stale-state resurrection.
static mut TIER2_LIVE_MASK: u16 = 0;
static mut SWAP_LRU_CLOCK: u16 = 1;
static mut TIER2_WRITES: u32 = 0;

/// Hibernation placement policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SwapPolicy {
    RamOnly = 0,
    RamThenFlash = 1,
    FlashOnly = 2,
}

/// Fixed 64-byte power-of-two Tier-1 swap container.
/// Uses `header.reserved` as a 16-bit LRU access stamp (`0 B` extra SRAM).
#[derive(Clone, Copy)]
#[repr(C, align(4))]
pub struct SwapSlot {
    pub header: KrxSwapHeader,
    pub payload: [u8; SWAP_PAYLOAD_SIZE],
}

const _: () = assert!(core::mem::size_of::<SwapSlot>() == 64);

impl SwapSlot {
    pub const fn empty() -> Self {
        Self {
            header: KrxSwapHeader {
                ident: [0; 4],
                app_id: 0,
                original_len: 0,
                compressed_len: 0,
                flags: 0,
                crc16: 0,
                reserved: [0; 2],
            },
            payload: [0; SWAP_PAYLOAD_SIZE],
        }
    }

    #[inline(always)]
    pub fn is_in_use(&self) -> bool {
        self.header.is_valid()
    }

    #[inline(always)]
    pub fn lru_stamp(&self) -> u16 {
        u16::from_le_bytes(self.header.reserved)
    }

    #[inline(always)]
    pub fn touch(&mut self) {
        let clk = unsafe {
            let c = &mut *core::ptr::addr_of_mut!(SWAP_LRU_CLOCK);
            *c = c.wrapping_add(1).max(1);
            *c
        };
        self.header.reserved = clk.to_le_bytes();
    }

    #[inline(always)]
    pub fn clear(&mut self) {
        self.header.ident = [0; 4];
        self.header.reserved = [0; 2];
    }
}

pub static mut SWAP_SLOTS: [SwapSlot; MAX_SWAP_SLOTS] =
    [const { SwapSlot::empty() }; MAX_SWAP_SLOTS];

pub use kernel::runtime::{packbits_compress, packbits_decompress};

/// Distinct bucket mapping separating foreground apps (`0..8`) from Zone A daemons (`0x80..`).
#[inline(always)]
const fn tier2_bucket(app_id: usize) -> usize {
    if (app_id & 0x80) != 0 {
        8 + (app_id & 7)
    } else {
        app_id & 7
    }
}

#[inline(always)]
fn set_tier2_live(app_id: usize, live: bool) {
    let bit = 1u16 << tier2_bucket(app_id);
    unsafe {
        let m = &mut *core::ptr::addr_of_mut!(TIER2_LIVE_MASK);
        if live {
            *m |= bit;
        } else {
            *m &= !bit;
        }
    }
}

#[inline(always)]
fn is_tier2_live(app_id: usize) -> bool {
    let bit = 1u16 << tier2_bucket(app_id);
    (unsafe { *core::ptr::addr_of!(TIER2_LIVE_MASK) } & bit) != 0
}

fn format_swap_path(app_id: usize, buf: &mut [u8; 17]) -> &str {
    let p = buf.as_mut_ptr();
    unsafe {
        core::ptr::copy_nonoverlapping(b"/sys/swap/a00.swp".as_ptr(), p, 17);
        for i in 0..2usize {
            let nib = ((app_id >> ((1 - i) << 2)) & 0x0F) as u8;
            *p.add(11 + i) = if nib < 10 {
                b'0' + nib
            } else {
                b'a' + nib - 10
            };
        }
        core::str::from_utf8_unchecked(buf)
    }
}

/// Compress `src_state` into `dst_payload`, using:
/// 1. `SWAP_FLAG_ALL_ZERO` (`0 B` payload) if every byte is zero;
/// 2. `SWAP_FLAG_COMPRESSED_RLE` if PackBits compresses smaller than raw (and fits in `dst_payload`);
/// 3. Raw uncompressed (`flags = 0`) if PackBits expands incompressible bytes and raw fits.
fn compress_with_header(
    app_id: usize,
    src_state: &[u8],
    dst_hdr: &mut KrxSwapHeader,
    dst_payload: &mut [u8],
) -> Result<u16, ()> {
    if src_state.iter().all(|&b| b == 0) {
        *dst_hdr = KrxSwapHeader::new(
            app_id as u16,
            src_state.len() as u16,
            0,
            SWAP_FLAG_ALL_ZERO,
            0,
        );
        return Ok(0);
    }
    if let Ok(comp_len) = packbits_compress(src_state, dst_payload)
        && comp_len <= src_state.len()
    {
        let crc =
            crypto::crc::CrcEngine::crc16_ccitt(unsafe { dst_payload.get_unchecked(..comp_len) });
        *dst_hdr = KrxSwapHeader::new(
            app_id as u16,
            src_state.len() as u16,
            comp_len as u16,
            SWAP_FLAG_COMPRESSED_RLE,
            crc,
        );
        return Ok(comp_len as u16);
    }
    if src_state.len() <= dst_payload.len() {
        let len = src_state.len();
        dst_payload[..len].copy_from_slice(src_state);
        let crc = crypto::crc::CrcEngine::crc16_ccitt(unsafe { dst_payload.get_unchecked(..len) });
        *dst_hdr = KrxSwapHeader::new(app_id as u16, len as u16, len as u16, 0, crc);
        return Ok(len as u16);
    }
    Err(())
}

fn verify_and_decompress(
    expected_app_id: usize,
    hdr: &KrxSwapHeader,
    comp: &[u8],
    dst_state: &mut [u8],
) -> Result<usize, ()> {
    let orig_len = hdr.original_len as usize;
    let comp_len = hdr.compressed_len as usize;
    if !hdr.is_valid()
        || hdr.app_id != expected_app_id as u16
        || orig_len > dst_state.len()
        || comp_len > comp.len()
    {
        return Err(());
    }
    if (hdr.flags & SWAP_FLAG_ALL_ZERO) != 0 {
        dst_state[..orig_len].fill(0);
        return Ok(orig_len);
    }
    let slice = unsafe { comp.get_unchecked(..comp_len) };
    if crypto::crc::CrcEngine::crc16_ccitt(slice) != hdr.crc16 {
        return Err(());
    }
    if hdr.is_rle() {
        let decomp_len = packbits_decompress(slice, &mut dst_state[..orig_len])?;
        if decomp_len != orig_len {
            return Err(());
        }
        Ok(decomp_len)
    } else {
        if comp_len != orig_len {
            return Err(());
        }
        dst_state[..orig_len].copy_from_slice(slice);
        Ok(orig_len)
    }
}

fn find_slot_idx(app_id: usize) -> Option<usize> {
    let slots = unsafe { &*core::ptr::addr_of!(SWAP_SLOTS) };
    let mut i = 0;
    while i < MAX_SWAP_SLOTS {
        if slots[i].is_in_use() && slots[i].header.app_id == app_id as u16 {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_empty_or_lru_slot(app_id: usize) -> (usize, bool) {
    let slots = unsafe { &*core::ptr::addr_of!(SWAP_SLOTS) };
    if let Some(idx) = find_slot_idx(app_id) {
        return (idx, false);
    }
    let mut lru_idx = 0usize;
    let mut lru_stamp = u16::MAX;
    let mut i = 0;
    while i < MAX_SWAP_SLOTS {
        if !slots[i].is_in_use() {
            return (i, false);
        }
        let st = slots[i].lru_stamp();
        if st < lru_stamp {
            lru_stamp = st;
            lru_idx = i;
        }
        i += 1;
    }
    (lru_idx, true)
}

/// Write a pre-formatted `KrxSwapHeader + payload` buffer to Tier-2 `/sys/swap/aXX.swp`,
/// skipping the SPI flash write completely when CRC-32 matches the already-persisted image.
fn write_tier2_dedup<D: kernfs::BlockDevice>(
    app_id: usize,
    raw_frame: &[u8],
    vfs: &mut kernfs::KernFS<'_, D>,
) -> Result<(), ()> {
    let bucket = tier2_bucket(app_id);
    let payload_crc = crypto::crc::CrcEngine::crc32(raw_frame);
    let dedup = unsafe { &mut *core::ptr::addr_of_mut!(TIER2_DEDUP) };
    if dedup.lookup_unchanged(bucket, payload_crc).is_some() {
        set_tier2_live(app_id, true);
        return Ok(());
    }
    let mut pbuf = [0u8; 17];
    vfs.write_file(format_swap_path(app_id, &mut pbuf), raw_frame)
        .map_err(|_| ())?;
    dedup.record_written(bucket, payload_crc, raw_frame.len() as u16);
    unsafe {
        let w = &mut *core::ptr::addr_of_mut!(TIER2_WRITES);
        *w = w.wrapping_add(1);
    }
    set_tier2_live(app_id, true);
    Ok(())
}

/// Zero-allocation Two-Tier Application & Daemon State Hibernation Manager.
pub struct AppSwapManager;

impl AppSwapManager {
    /// Reset all in-RAM Tier-1 slots, live bits, and dedup tracking (cold boot / tests).
    pub fn reset_all() {
        let slots = unsafe { &mut *core::ptr::addr_of_mut!(SWAP_SLOTS) };
        for s in slots.iter_mut() {
            s.clear();
        }
        unsafe {
            (*core::ptr::addr_of_mut!(TIER2_DEDUP)).clear();
            *core::ptr::addr_of_mut!(TIER2_LIVE_MASK) = 0;
            *core::ptr::addr_of_mut!(SWAP_LRU_CLOCK) = 1;
            *core::ptr::addr_of_mut!(TIER2_WRITES) = 0;
        }
    }

    /// Cumulative Tier-2 SPI flash writes performed since boot (excludes CRC-32 dedup hits).
    #[inline(always)]
    pub fn tier2_write_count() -> u32 {
        unsafe { *core::ptr::addr_of!(TIER2_WRITES) }
    }

    /// Hibernate state into Tier-1 RAM (fast RLE/raw/all-zero slot, 0 flash wear).
    #[inline(always)]
    pub fn swap_out(app_id: usize, src_state: &[u8]) -> Result<u16, ()> {
        Self::swap_out_tiered::<drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>(
            app_id,
            src_state,
            None,
            SwapPolicy::RamOnly,
        )
    }

    /// Two-tier hibernation: tries Tier-1 RAM first (spilling LRU victim to Tier-2 on overflow
    /// when `storage` is provided), falling back to deduplicated Tier-2 `/sys/swap/aXX.swp` when
    /// compressed payload exceeds `48 B` or `FlashOnly` is requested.
    pub fn swap_out_tiered<D: kernfs::BlockDevice>(
        app_id: usize,
        src_state: &[u8],
        mut storage: Option<&mut kernfs::KernFS<'_, D>>,
        policy: SwapPolicy,
    ) -> Result<u16, ()> {
        if policy != SwapPolicy::FlashOnly {
            let (idx, needs_evict) = find_empty_or_lru_slot(app_id);
            let slots = unsafe { &mut *core::ptr::addr_of_mut!(SWAP_SLOTS) };
            let mut tmp_hdr = KrxSwapHeader::new(0, 0, 0, 0, 0);
            let mut tmp_pay = [0u8; SWAP_PAYLOAD_SIZE];
            if let Ok(n) = compress_with_header(app_id, src_state, &mut tmp_hdr, &mut tmp_pay) {
                // If Tier-1 was full, spill the LRU victim to Tier-2 before reusing its slot.
                if needs_evict {
                    if policy == SwapPolicy::RamOnly {
                        return Err(());
                    }
                    if let Some(vfs) = storage.as_deref_mut()
                        && let Some(stage) = crate::data::arena::try_staging_buf()
                    {
                        let vic = slots[idx];
                        let total = KrxSwapHeader::SIZE + vic.header.compressed_len as usize;
                        if total <= stage.len() {
                            stage[..KrxSwapHeader::SIZE].copy_from_slice(&vic.header.to_bytes());
                            stage[KrxSwapHeader::SIZE..total]
                                .copy_from_slice(&vic.payload[..vic.header.compressed_len as usize]);
                            let _ =
                                write_tier2_dedup(vic.header.app_id as usize, &stage[..total], vfs);
                        }
                    }
                }
                slots[idx].header = tmp_hdr;
                slots[idx].payload[..n as usize].copy_from_slice(&tmp_pay[..n as usize]);
                slots[idx].touch();
                // Tier-1 now owns the newest state; mark any older Tier-2 image non-live
                // (while keeping `TIER2_DEDUP` intact to avoid future wear if spilled back).
                set_tier2_live(app_id, false);
                return Ok(n);
            }
            if !needs_evict && slots[idx].is_in_use() && slots[idx].header.app_id == app_id as u16 {
                slots[idx].clear();
            }
        }
        if policy == SwapPolicy::RamOnly {
            return Err(());
        }
        let vfs = storage.ok_or(())?;
        let stage = crate::data::arena::try_staging_buf().ok_or(())?;
        let hdr = unsafe { &mut *(stage.as_mut_ptr() as *mut KrxSwapHeader) };
        let pay_bytes = unsafe {
            core::slice::from_raw_parts_mut(
                stage.as_mut_ptr().add(KrxSwapHeader::SIZE),
                stage.len() - KrxSwapHeader::SIZE,
            )
        };
        let comp_len = compress_with_header(app_id, src_state, hdr, pay_bytes)?;
        let total = KrxSwapHeader::SIZE + comp_len as usize;
        write_tier2_dedup(app_id, unsafe { stage.get_unchecked(..total) }, vfs)?;
        Ok(comp_len)
    }

    /// Restore hibernated state from Tier-1 RAM.
    #[inline(always)]
    pub fn swap_in(app_id: usize, dst_state: &mut [u8]) -> Result<usize, ()> {
        Self::swap_in_tiered::<drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>(
            app_id, dst_state, None,
        )
    }

    /// Two-tier restore: checks Tier-1 RAM first, then falls back to live Tier-2 `/sys/swap/aXX.swp`.
    /// Clears `TIER2_LIVE_MASK` without deleting the file on flash (0 flash writes on restore,
    /// zero stale-state resurrection, and CRC-32 dedup stays hot across suspend/resume cycles).
    pub fn swap_in_tiered<D: kernfs::BlockDevice>(
        app_id: usize,
        dst_state: &mut [u8],
        storage: Option<&mut kernfs::KernFS<'_, D>>,
    ) -> Result<usize, ()> {
        if let Some(idx) = find_slot_idx(app_id) {
            let slot = unsafe { &mut (*core::ptr::addr_of_mut!(SWAP_SLOTS))[idx] };
            let n = verify_and_decompress(app_id, &slot.header, &slot.payload, dst_state)?;
            slot.clear();
            return Ok(n);
        }
        if !is_tier2_live(app_id) {
            return Err(());
        }
        let vfs = storage.ok_or(())?;
        let stage = crate::data::arena::try_staging_buf().ok_or(())?;
        let mut pbuf = [0u8; 17];
        let path = format_swap_path(app_id, &mut pbuf);
        let n = vfs.read_file(path, stage).map_err(|_| ())?;
        if n < KrxSwapHeader::SIZE {
            return Err(());
        }
        let hdr = unsafe { &*(stage.as_ptr() as *const KrxSwapHeader) };
        let res = verify_and_decompress(
            app_id,
            hdr,
            unsafe { stage.get_unchecked(KrxSwapHeader::SIZE..n) },
            dst_state,
        );
        if res.is_ok() {
            set_tier2_live(app_id, false);
        }
        res
    }

    /// Check if `app_id` currently has a live checkpoint in Tier-1 RAM or Tier-2 flash.
    #[inline]
    pub fn has_swap(app_id: usize) -> bool {
        find_slot_idx(app_id).is_some() || is_tier2_live(app_id)
    }

    /// Release Tier-1 swap slot without decompressing (e.g. on application kill).
    pub fn clear_swap(app_id: usize) -> bool {
        let had = is_tier2_live(app_id);
        set_tier2_live(app_id, false);
        if let Some(idx) = find_slot_idx(app_id) {
            unsafe { (*core::ptr::addr_of_mut!(SWAP_SLOTS))[idx].clear() };
            true
        } else {
            had
        }
    }

    /// Explicitly purge both Tier-1 RAM and Tier-2 `/sys/swap/aXX.swp` state (and dedup entry)
    /// when an application/daemon is permanently killed or uninstalled.
    pub fn purge_swap<D: kernfs::BlockDevice>(
        app_id: usize,
        storage: Option<&mut kernfs::KernFS<'_, D>>,
    ) {
        Self::clear_swap(app_id);
        unsafe { (*core::ptr::addr_of_mut!(TIER2_DEDUP)).invalidate(tier2_bucket(app_id)) };
        if let Some(vfs) = storage {
            let mut pbuf = [0u8; 17];
            let _ = vfs.remove(format_swap_path(app_id, &mut pbuf));
        }
    }

    /// Return `(active_tier1_slots, total_tier1_payload_bytes)`.
    pub fn stats() -> (u8, u16) {
        let slots = unsafe { &*core::ptr::addr_of!(SWAP_SLOTS) };
        let mut cnt = 0u8;
        let mut bytes = 0u16;
        for s in slots {
            if s.is_in_use() {
                cnt += 1;
                bytes = bytes.saturating_add(s.header.compressed_len);
            }
        }
        (cnt, bytes)
    }

    /// Total bytes currently occupied by Tier-1 hibernated swap payloads.
    pub fn total_swap_bytes_used() -> usize {
        Self::stats().1 as usize
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use core::sync::atomic::{AtomicBool, Ordering};

    static SWAP_TEST_LOCK: AtomicBool = AtomicBool::new(false);
    pub(crate) struct SwapTestGuard;
    impl SwapTestGuard {
        pub(crate) fn lock() -> Self {
            while SWAP_TEST_LOCK
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                core::hint::spin_loop();
            }
            AppSwapManager::reset_all();
            Self
        }
    }
    impl Drop for SwapTestGuard {
        fn drop(&mut self) {
            AppSwapManager::reset_all();
            SWAP_TEST_LOCK.store(false, Ordering::Release);
        }
    }

    /// Wear-counting NOR flash mock (64 KiB = 16 × 4 KiB sectors) enforcing real NOR bit-clearing.
    struct WearMockFlash {
        mem: [u8; 64 * 1024],
        writes: usize,
        erases: usize,
    }

    impl WearMockFlash {
        fn new() -> Self {
            Self {
                mem: [0xFF; 64 * 1024],
                writes: 0,
                erases: 0,
            }
        }
    }

    impl kernfs::BlockDevice for WearMockFlash {
        const TOTAL_BLOCKS: usize = 16;

        fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), kernfs::FsError> {
            buf.copy_from_slice(&self.mem[offset..offset + buf.len()]);
            Ok(())
        }
        fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), kernfs::FsError> {
            for (i, &b) in data.iter().enumerate() {
                self.mem[offset + i] &= b;
            }
            self.writes += 1;
            Ok(())
        }
        fn erase_sector(&mut self, sector_addr: usize) -> Result<(), kernfs::FsError> {
            let a = sector_addr & !4095;
            self.mem[a..a + 4096].fill(0xFF);
            self.erases += 1;
            Ok(())
        }
    }

    #[test]
    fn tier1_ram_swap_roundtrip_and_clear() {
        let _g = SwapTestGuard::lock();
        let src = [0x42u8; 32];
        let comp = AppSwapManager::swap_out(1, &src).unwrap();
        assert!(comp < 16);
        assert!(AppSwapManager::has_swap(1));

        let mut dst = [0u8; 32];
        assert_eq!(AppSwapManager::swap_in(1, &mut dst), Ok(32));
        assert_eq!(dst, src);
        assert!(!AppSwapManager::has_swap(1));
    }

    #[test]
    fn all_zero_fast_path_and_incompressible_raw_fallback() {
        let _g = SwapTestGuard::lock();
        let zeros = [0u8; 256];
        let comp = AppSwapManager::swap_out(2, &zeros).unwrap();
        assert_eq!(comp, 0);
        let mut dst_z = [0xAAu8; 256];
        assert_eq!(AppSwapManager::swap_in(2, &mut dst_z), Ok(256));
        assert_eq!(dst_z, zeros);

        let mut raw = [0u8; 40];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(73).wrapping_add(19);
        }
        let comp_raw = AppSwapManager::swap_out(3, &raw).unwrap();
        assert_eq!(comp_raw, 40);
        let mut dst_r = [0u8; 40];
        assert_eq!(AppSwapManager::swap_in(3, &mut dst_r), Ok(40));
        assert_eq!(dst_r, raw);
    }

    #[test]
    fn tier2_swap_path_and_large_payload_codec_roundtrip() {
        let _g = SwapTestGuard::lock();
        let mut pbuf = [0u8; 17];
        assert_eq!(format_swap_path(0x07, &mut pbuf), "/sys/swap/a07.swp");
        assert_eq!(format_swap_path(0xAB, &mut pbuf), "/sys/swap/aab.swp");

        let mut src = [0u8; 96];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(11);
        }
        assert!(AppSwapManager::swap_out(7, &src).is_err());

        let stage = crate::data::arena::try_staging_buf().expect("staging buffer available");
        let (hdr_bytes, pay_bytes) = stage.split_at_mut(KrxSwapHeader::SIZE);
        let hdr = unsafe { &mut *(hdr_bytes.as_mut_ptr() as *mut KrxSwapHeader) };
        let comp_len = compress_with_header(7, &src, hdr, pay_bytes).expect("Tier-2 compress");
        assert!(comp_len as usize > SWAP_PAYLOAD_SIZE);

        let mut dst = [0u8; 96];
        let n = verify_and_decompress(7, hdr, &pay_bytes[..comp_len as usize], &mut dst)
            .expect("Tier-2 decompress");
        assert_eq!(n, 96);
        assert_eq!(dst, src);
        // Mismatched app_id must be rejected even with valid CRC-16.
        assert!(verify_and_decompress(8, hdr, &pay_bytes[..comp_len as usize], &mut dst).is_err());
    }

    #[test]
    fn tier1_lru_capacity_stats_and_purge() {
        let _g = SwapTestGuard::lock();
        for id in 10..14 {
            let payload = [id as u8; 24];
            assert!(AppSwapManager::swap_out(id, &payload).is_ok());
        }
        let (cnt, bytes) = AppSwapManager::stats();
        assert_eq!(cnt as usize, MAX_SWAP_SLOTS);
        assert!(bytes > 0);
        assert!(AppSwapManager::swap_out(14, &[0x55u8; 24]).is_err());

        AppSwapManager::purge_swap::<WearMockFlash>(10, None);
        assert!(!AppSwapManager::has_swap(10));
        assert_eq!(AppSwapManager::stats().0 as usize, MAX_SWAP_SLOTS - 1);
        assert!(AppSwapManager::swap_out(14, &[0x55u8; 24]).is_ok());
    }

    #[test]
    fn end_to_end_kernfs_tier2_zero_wear_dedup_lru_spill_and_no_stale_resurrection() {
        let _g = SwapTestGuard::lock();
        let mut dev = WearMockFlash::new();
        let mut fs = kernfs::KernFS::new(&mut dev);
        fs.format(None).unwrap();
        let _ = fs.create_dir("/sys");
        let _ = fs.create_dir("/sys/swap");

        // 1. Large incompressible 128 B state spills to Tier-2 `/sys/swap/a01.swp`.
        let mut state1 = [0u8; 128];
        for (i, b) in state1.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(53).wrapping_add(7);
        }
        let writes_before = fs.dev.writes;
        let erases_before = fs.dev.erases;
        assert!(
            AppSwapManager::swap_out_tiered(1, &state1, Some(&mut fs), SwapPolicy::RamThenFlash)
                .is_ok()
        );
        let writes_after_first = fs.dev.writes;
        assert!(writes_after_first > writes_before, "first Tier-2 write must persist to flash");

        // 2. 50 repeated suspend/resume cycles of unchanged state must cause ZERO additional
        //    flash writes and ZERO flash erases!
        for _ in 0..50 {
            let mut out = [0u8; 128];
            assert_eq!(AppSwapManager::swap_in_tiered(1, &mut out, Some(&mut fs)), Ok(128));
            assert_eq!(out, state1);
            // Second restore without re-suspending must NOT resurrect stale Tier-2 state!
            assert!(AppSwapManager::swap_in_tiered(1, &mut out, Some(&mut fs)).is_err());
            assert!(
                AppSwapManager::swap_out_tiered(1, &state1, Some(&mut fs), SwapPolicy::RamThenFlash)
                    .is_ok()
            );
        }
        assert_eq!(
            fs.dev.writes, writes_after_first,
            "50 unchanged suspend/resume cycles must perform 0 extra flash writes"
        );
        assert_eq!(AppSwapManager::tier2_write_count(), 1);
        assert_eq!(fs.dev.erases, erases_before, "0 flash sector erases expected");

        // 3. Overflowing Tier-1 (4 slots) with 5 distinct apps spills the LRU victim (app 2)
        //    to Tier-2 while keeping apps 3..=6 in Tier-1 RAM, and ALL 5 restore identically.
        let mut expected = [[0u8; 24]; 5];
        for k in 0..5usize {
            let id = 2 + k;
            expected[k].fill((0xA0 + k) as u8);
            assert!(
                AppSwapManager::swap_out_tiered(
                    id,
                    &expected[k],
                    Some(&mut fs),
                    SwapPolicy::RamThenFlash
                )
                .is_ok()
            );
        }
        for k in 0..5usize {
            let id = 2 + k;
            let mut out = [0u8; 24];
            assert_eq!(
                AppSwapManager::swap_in_tiered(id, &mut out, Some(&mut fs)),
                Ok(24),
                "app {id} must restore cleanly across Tier-1/Tier-2 spill"
            );
            assert_eq!(out, expected[k]);
        }

        // 4. Corruption detection: flipping 1 bit in `/sys/swap/a01.swp` fails CRC-16 cleanly.
        let mut raw = [0u8; 256];
        let n = fs.read_file("/sys/swap/a01.swp", &mut raw).unwrap();
        raw[KrxSwapHeader::SIZE] ^= 0x01;
        fs.write_file("/sys/swap/a01.swp", &raw[..n]).unwrap();
        let mut bad_out = [0u8; 128];
        assert!(AppSwapManager::swap_in_tiered(1, &mut bad_out, Some(&mut fs)).is_err());

        // 5. Explicit purge removes `/sys/swap/a01.swp` cleanly.
        AppSwapManager::purge_swap(1, Some(&mut fs));
        assert!(!AppSwapManager::has_swap(1));
        assert!(fs.read_file("/sys/swap/a01.swp", &mut raw).is_err());
    }
}
