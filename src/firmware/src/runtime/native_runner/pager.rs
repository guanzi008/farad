//! `P1 v2` Demand-Paged Way Cache, Fault Handler & Cross-Page Call Thunks.

use super::{flush_instruction_pipeline, slot_mut, slot_ref};
#[cfg(feature = "krx_paged")]
use kernel::runtime::{BLOCK_FLAG_HINT_NEXT, BLOCK_FLAG_LZSS, PageReturnFrame, StreamedPageDesc};

/// 0-wait-state SRAM fast-path way cache (`tags[way] == page_id`), loaded sizes,
/// and true-LRU access ticks for the `P1 v2` `.data.ramfunc` hit veneer.
#[cfg(feature = "krx_paged")]
#[repr(C, align(4))]
struct WayFastCache {
    base_vma: usize,
    clock: u16,
    page_shift: u8,
    last_slot: u8,
    tags: [u16; 4],
    sizes: [u16; 4],
    ticks: [u16; 4],
}

#[cfg(feature = "krx_paged")]
impl WayFastCache {
    const fn zeroed() -> Self {
        Self {
            base_vma: 0,
            clock: 0,
            page_shift: 0,
            last_slot: 0,
            tags: [0; 4],
            sizes: [0; 4],
            ticks: [0; 4],
        }
    }

    fn clear_ways(&mut self) {
        self.tags = [0xFFFF; 4];
        self.sizes = [0; 4];
        self.ticks = [0; 4];
    }
}

#[cfg(feature = "krx_paged")]
static mut WAY_FAST: WayFastCache = WayFastCache::zeroed();

#[cfg(feature = "krx_paged")]
pub(crate) fn invalidate_paged_cache() {
    unsafe { (*core::ptr::addr_of_mut!(WAY_FAST)).clear_ways() };
    if let Some(w) = slot_mut().window_mut() {
        for s in 0..(w.cache.active_slots as usize) {
            w.cache.invalidate_way(s);
        }
    }
}

#[cfg(feature = "krx_paged")]
pub(crate) fn reset_way_tags(base_vma: usize, page_size: u16) {
    let wf = unsafe { &mut *core::ptr::addr_of_mut!(WAY_FAST) };
    wf.clear_ways();
    wf.clock = 0;
    wf.last_slot = 0;
    wf.base_vma = base_vma;
    wf.page_shift = if page_size >= 2048 {
        11
    } else if page_size >= 1024 {
        10
    } else {
        9
    };
}

#[cfg(feature = "krx_paged")]
#[inline(always)]
pub(crate) fn set_way_tag(way: usize, page_id: u16, loaded_size: u16, tick: u16) {
    if way < 4 {
        let wf = unsafe { &mut *core::ptr::addr_of_mut!(WAY_FAST) };
        wf.tags[way] = page_id;
        wf.sizes[way] = loaded_size;
        wf.ticks[way] = tick;
        if tick != 0 {
            wf.clock = tick;
        }
    }
}

/// 12-cycle `.data.ramfunc` hit-path resolver: returns Thumb target address on bounds-checked
/// way hit (updating true-LRU tick in 0-wait-state SRAM) or `0` on miss.
#[cfg(feature = "krx_paged")]
#[inline(never)]
#[cfg_attr(
    all(target_arch = "arm", not(test)),
    unsafe(link_section = ".data.ramfunc")
)]
pub fn krx_paged_hit_fast(page_id: u16, func_offset: u16) -> usize {
    if page_id == kernel::runtime::EMPTY_PAGE_ID || (func_offset & 1) != 0 {
        return 0;
    }
    let wf = unsafe { &mut *core::ptr::addr_of_mut!(WAY_FAST) };
    let mut w = 0usize;
    while w < 4 {
        if unsafe { *wf.tags.get_unchecked(w) } == page_id {
            if func_offset >= unsafe { *wf.sizes.get_unchecked(w) } {
                return 0;
            }
            let clk = wf.clock.wrapping_add(1);
            wf.clock = clk;
            unsafe { *wf.ticks.get_unchecked_mut(w) = clk };
            wf.last_slot = w as u8;
            return (wf.base_vma + (w << (wf.page_shift as usize)) + (func_offset as usize)) | 1;
        }
        w += 1;
    }
    0
}

#[inline(always)]
#[cfg(test)]
pub(crate) fn coalesce_phys_run(pages: &[u16]) -> (u16, usize) {
    let first = pages[0];
    let mut run = 1usize;
    while run < pages.len() {
        let next = if first == 0 {
            0
        } else {
            first.wrapping_add(run as u16)
        };
        if pages[run] != next {
            break;
        }
        run += 1;
    }
    (first, run)
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn read_slot_pkg_bytes(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    offset: usize,
    dst: &mut [u8],
) -> bool {
    let slot = slot_ref();
    let res = if slot.pkg_ino >= 2 {
        storage.read_ino_at(slot.pkg_ino, offset, dst)
    } else {
        storage.read_file_at(super::super::fault::loaded_pkg_path(), offset, dst)
    };
    res == Ok(dst.len())
}

#[cfg(feature = "krx_paged")]
fn read_block_entry_from_pkg(entry_off: u32) -> Option<kernel::runtime::BlockEntry> {
    let slot = slot_ref();
    let bmap_base = slot.window.cache.block_map_flash_offset;
    if bmap_base != 0 && entry_off >= bmap_base {
        let idx = ((entry_off - bmap_base) >> 3) as usize;
        if idx < slot.inline_bmap_len as usize {
            return Some(slot.inline_bmap[idx]);
        }
    }
    let mut raw = [0u8; kernel::runtime::BlockEntry::SIZE];
    if read_slot_pkg_bytes(crate::kern_fs(), entry_off as usize, &mut raw) {
        kernel::runtime::BlockEntry::parse(&raw)
    } else {
        None
    }
}

#[cfg(feature = "krx_paged")]
#[inline(always)]
pub(super) fn trap_fill_page_tail(way_slice: &mut [u8], used_len: usize) {
    let mut i = (used_len + 1) & !1;
    while i + 1 < way_slice.len() {
        way_slice[i] = 0x00;
        way_slice[i + 1] = 0xDE;
        i += 2;
    }
}

#[cfg(feature = "krx_paged")]
fn stream_paged_way(
    slot_byte_off: usize,
    page_size: usize,
    desc: &StreamedPageDesc,
) -> Option<u16> {
    let raw_len = (desc.raw_size as usize).min(page_size);
    let slot = slot_ref();
    let zone_a_off = slot.arena_off as usize;
    let file_size = slot.file_size as usize;
    if raw_len == 0
        || (file_size > 0 && (desc.flash_offset as usize).saturating_add(raw_len) > file_size)
        || zone_a_off
            .saturating_add(slot_byte_off)
            .saturating_add(page_size)
            > crate::data::arena::TRANSIENT_ARENA_BYTES
    {
        return None;
    }
    let slot_vma = slot.arena_base() + slot_byte_off;
    let slot_slice = unsafe { core::slice::from_raw_parts_mut(slot_vma as *mut u8, page_size) };
    let is_lzss = (desc.flags & BLOCK_FLAG_LZSS) != 0;
    let read_start = if is_lzss { page_size - raw_len } else { 0 };
    let actual_len = if !read_slot_pkg_bytes(
        crate::kern_fs(),
        desc.flash_offset as usize,
        &mut slot_slice[read_start..read_start + raw_len],
    ) {
        None
    } else if is_lzss {
        utils::codec::lzss_decompress_inplace(slot_slice, read_start, page_size)
            .ok()
            .filter(|&n| n > 0 && n <= page_size)
    } else {
        Some(raw_len)
    };
    trap_fill_page_tail(slot_slice, actual_len.unwrap_or(0));
    flush_instruction_pipeline();
    actual_len.map(|n| n as u16)
}

#[cfg(feature = "krx_paged")]
fn fault_in_way(page_id: u16, is_demand: bool) -> Option<(usize, StreamedPageDesc)> {
    let slot = slot_mut();
    let slot_pid = slot.pid;
    let win = slot.window_mut()?;
    let wf = unsafe { &*core::ptr::addr_of!(WAY_FAST) };
    win.cache.sync_lru_ticks(wf.clock, &wf.ticks);
    let page_size = win.cache.page_size() as usize;
    let (s, mut desc) = win
        .cache
        .alloc_way_for_miss(page_id, is_demand, read_block_entry_from_pkg)
        .ok()?;
    let tick = win.cache.access_clock;
    let slot_byte_off = win.cache.slot_byte_offset(s);
    let Some(actual_exec_size) = stream_paged_way(slot_byte_off, page_size, &desc) else {
        if let Some(w) = slot_mut().window_mut() {
            w.cache.invalidate_way(s);
        }
        set_way_tag(s, 0xFFFF, 0, 0);
        return None;
    };
    desc.exec_size = actual_exec_size;
    if let Some(w) = slot_mut().window_mut() {
        w.cache.ways[s].loaded_size = actual_exec_size;
    }
    set_way_tag(s, page_id, actual_exec_size, tick);
    if is_demand && let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(slot_pid) {
        pcb.health.record_page_fault();
    }
    Some((s, desc))
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
pub fn krx_page_fault(page_id: u16, func_offset: u16) -> usize {
    if page_id == kernel::runtime::EMPTY_PAGE_ID || (func_offset & 1) != 0 {
        return 0;
    }
    let fast_addr = krx_paged_hit_fast(page_id, func_offset);
    if fast_addr != 0 {
        let slot = slot_mut();
        slot.current_page = page_id;
        slot.current_slot = unsafe { (*core::ptr::addr_of!(WAY_FAST)).last_slot };
        return fast_addr;
    }
    let slot = slot_mut();
    if !slot.is_loaded || !slot.is_paged {
        return 0;
    }

    let Some((slot_idx, desc)) = fault_in_way(page_id, true) else {
        return 0;
    };
    if (desc.flags & BLOCK_FLAG_HINT_NEXT) != 0
        && slot_ref().window.cache.active_slots > 1
        && let Some(next_id) = page_id.checked_add(1)
    {
        let _ = fault_in_way(next_id, false);
    }
    let loaded_size = desc.exec_size;

    if func_offset >= loaded_size {
        return 0;
    }

    let slot = slot_mut();
    let slot_byte_off = slot.window.cache.slot_byte_offset(slot_idx);
    slot.current_page = page_id;
    slot.current_slot = slot_idx as u8;
    let slot_vma = slot.arena_base() + slot_byte_off;
    (slot_vma + (func_offset as usize)) | 1
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
pub fn krx_call_paged(target_page_id: u16, target_offset: u16, return_offset: u16) -> usize {
    let slot = slot_mut();
    let caller_page_id = slot.current_page;
    let Some(win) = slot.window_mut() else {
        return 0;
    };
    if win
        .shadow_stack
        .push(PageReturnFrame {
            caller_page_id,
            return_offset,
        })
        .is_err()
    {
        return 0;
    }
    let target_addr = krx_page_fault(target_page_id, target_offset);
    if target_addr == 0
        && let Some(w) = slot_mut().window_mut()
    {
        let _ = w.shadow_stack.pop();
    }
    target_addr
}

#[cfg(feature = "krx_paged")]
pub fn krx_call_vfp(raw_vfp: u32, return_offset: u16) -> usize {
    let vfp = ::abi::Vfp32(raw_vfp);
    if !vfp.is_virtual() {
        let addr = (raw_vfp as usize) & !1;
        let slot = slot_ref();
        let base = slot.arena_base();
        let end = base.saturating_add(slot.code_size as usize);
        if !slot.is_loaded || addr < base || addr >= end {
            return 0;
        }
        return addr | 1;
    }
    if return_offset == 0xFFFF {
        krx_page_fault(vfp.page_id(), vfp.offset())
    } else {
        krx_call_paged(vfp.page_id(), vfp.offset(), return_offset)
    }
}

#[cfg(feature = "krx_paged")]
pub fn krx_return_thunk() -> usize {
    let Some(win) = slot_mut().window_mut() else {
        return 0;
    };
    let Ok(frame) = win.shadow_stack.pop() else {
        return 0;
    };
    krx_page_fault(frame.caller_page_id, frame.return_offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extent_streamer_coalesces_contiguous_and_sparse_runs() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        assert_eq!(coalesce_phys_run(&[10, 11, 12, 13, 20, 21]), (10, 4));
        assert_eq!(coalesce_phys_run(&[20, 21, 5]), (20, 2));
        assert_eq!(coalesce_phys_run(&[0, 0, 0, 7]), (0, 3));
        assert_eq!(coalesce_phys_run(&[42]), (42, 1));

        #[cfg(feature = "krx_paged")]
        {
            reset_way_tags(0x2000_1000, 1024);
            assert_eq!(krx_paged_hit_fast(0, 0), 0);
            set_way_tag(2, 5, 600, 1);
            assert_eq!(
                krx_paged_hit_fast(5, 0x40),
                (0x2000_1000 + (2 << 10) + 0x40) | 1
            );
            let wf = unsafe { &*core::ptr::addr_of!(WAY_FAST) };
            assert_eq!(wf.last_slot, 2);
            assert_eq!(wf.clock, 2);
            assert_eq!(wf.ticks[2], 2);
            assert_eq!(krx_paged_hit_fast(5, 600), 0); // out-of-bounds offset rejected
            assert_eq!(krx_paged_hit_fast(6, 0), 0); // miss

            // Verify unused code page tail is filled with Thumb `udf #0` (0xDE00)
            let mut page_buf = [0xAAu8; 16];
            trap_fill_page_tail(&mut page_buf, 5);
            assert_eq!(&page_buf[..6], &[0xAA, 0xAA, 0xAA, 0xAA, 0xAA, 0xAA]);
            assert_eq!(
                &page_buf[6..],
                &[0x00, 0xDE, 0x00, 0xDE, 0x00, 0xDE, 0x00, 0xDE, 0x00, 0xDE]
            );

            // Hardening: reject EMPTY_PAGE_ID, odd Thumb offsets, unloaded slots, and OOB raw VFP.
            assert_eq!(krx_paged_hit_fast(kernel::runtime::EMPTY_PAGE_ID, 0), 0);
            assert_eq!(krx_paged_hit_fast(5, 0x41), 0);
            super::super::init_native_slot();
            assert_eq!(krx_page_fault(0, 0), 0);
            assert_eq!(krx_call_vfp(0x0800_0000, 0xFFFF), 0);
        }
    }
}
