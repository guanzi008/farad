//! Shared Transient Scratch & Application Execution Arena.
//!
//! Provides a zero-alloc 6.5 KiB (`6,656 B`) aligned arena in `.uninit` RAM
//! supporting full 6.5 KiB N1 native images (or 5 KiB P0 root + 1.5 KiB leaf
//! overlay window at `[5120..6656)`), with transient OS scratch/staging buffers
//! placed in `[5120..6656)` and guarded against overwriting active P0 leaf code.
//! Expanded from 6.0 KiB using SRAM reclaimed from offloaded subsystems (such as
//! `home.pkg` slimming `PACKAGE_CATALOG`), so Zone A daemons (`notifyd.dmn` +
//! `swap.dmn`) coexist natively alongside Zone B foreground apps without thrashing.

pub const TRANSIENT_ARENA_WORDS: usize = 1664; // 6.5 KiB aligned arena
pub const TRANSIENT_ARENA_BYTES: usize = TRANSIENT_ARENA_WORDS * 4;
pub const TRANSIENT_SCRATCH_OFFSET: usize = 5120;
/// Elastic Zone A ceiling for concurrent resident background tasks + the `.lng` cache.
/// Partition of the fixed 6.5 KiB `TRANSIENT_ARENA` (0 B extra SRAM): Zone A expands dynamically up
/// to 4.5 KiB while idle/alongside compact apps, and automatically yields back to Zone B via
/// `BgManager::reclaim_for_foreground()` whenever a larger foreground app launches.
pub const ZONE_A_MAX_BYTES: usize = 4608;

#[repr(align(8))]
pub struct AlignedArena(pub [u32; TRANSIENT_ARENA_WORDS]);

#[repr(align(8))]
pub struct AlignedIoScratch(pub [u32; 128]);

#[unsafe(link_section = ".uninit")]
pub static mut TRANSIENT_ARENA: AlignedArena = AlignedArena([0u32; TRANSIENT_ARENA_WORDS]);

/// Dedicated 512 B kernel I/O and wire staging buffer strictly disjoint from `TRANSIENT_ARENA`,
/// ensuring filesystem, calibration, melody, and RigWire operations never alias or evict `P0`/`P1` code.
#[unsafe(link_section = ".uninit")]
static mut KERNEL_IO_SCRATCH: AlignedIoScratch = AlignedIoScratch([0u32; 128]);

pub fn arena_base_ptr() -> *mut u8 {
    core::ptr::addr_of_mut!(TRANSIENT_ARENA) as *mut u8
}

/// Active Zone A byte reservation (`0` when no resident background daemon/service/module or active `.lng` cache is loaded).
#[inline(always)]
pub fn zone_a_used_bytes() -> usize {
    #[cfg(feature = "krx_native")]
    let bg = crate::runtime::background::BgManager::zone_a_used_bytes();
    #[cfg(not(feature = "krx_native"))]
    let bg = 0;
    #[cfg(feature = "filesystem")]
    let lang = crate::services::lang::zone_a_end_bytes();
    #[cfg(not(feature = "filesystem"))]
    let lang = 0;
    bg.max(lang)
}

/// Base pointer of Zone B (foreground app / P1 demand-paged window), strictly disjoint from Zone A.
#[inline(always)]
pub fn zone_b_base_ptr() -> *mut u8 {
    unsafe { arena_base_ptr().add(zone_a_used_bytes()) }
}

/// Remaining contiguous Zone B byte span above active Zone A services/caches.
#[inline(always)]
pub fn zone_b_free_bytes() -> usize {
    TRANSIENT_ARENA_BYTES.saturating_sub(zone_a_used_bytes())
}

/// Maximum byte span available to Zone B's P1 v2 demand-paged cache without overlapping Zone A.
#[inline(always)]
pub fn zone_b_cache_bytes() -> usize {
    zone_b_free_bytes().min(4096)
}

#[inline(always)]
pub fn transient_arena_bytes_mut() -> &'static mut [u8; TRANSIENT_ARENA_BYTES] {
    unsafe { &mut *(arena_base_ptr() as *mut [u8; TRANSIENT_ARENA_BYTES]) }
}

#[inline(always)]
pub fn scratch_tail_bytes_mut()
-> &'static mut [u8; TRANSIENT_ARENA_BYTES - TRANSIENT_SCRATCH_OFFSET] {
    unsafe {
        &mut *(arena_base_ptr().add(TRANSIENT_SCRATCH_OFFSET)
            as *mut [u8; TRANSIENT_ARENA_BYTES - TRANSIENT_SCRATCH_OFFSET])
    }
}

/// Safe fallible staging buffer accessor backed by dedicated `KERNEL_IO_SCRATCH` (`512 B`).
/// Returns `None` while an active RigWire `CH_DATA` write transfer owns the staging buffer.
#[inline(always)]
pub fn try_staging_buf() -> Option<&'static mut [u8; 512]> {
    #[cfg(feature = "wire")]
    if crate::services::wire::is_write_transfer_active() {
        return None;
    }
    Some(staging_buf())
}

/// Dedicated 512 B kernel I/O staging buffer (never aliases `TRANSIENT_ARENA` or invalidates `P0`/`P1`).
pub fn staging_buf() -> &'static mut [u8; 512] {
    unsafe { &mut *(core::ptr::addr_of_mut!(KERNEL_IO_SCRATCH) as *mut [u8; 512]) }
}
