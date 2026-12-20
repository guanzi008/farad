//! Host unit tests for Tier-1 RAM and Tier-2 KernFS app hibernation swap.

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
