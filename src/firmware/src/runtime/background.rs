//! Cooperative Multi-Slot Background Task Runtime (Zone A: Daemons, Services, Drivers, Modules).
//!
//! Hosts up to [`MAX_BG_SLOTS`] concurrent resident background packages in the elastic
//! [`ZONE_A_MAX_BYTES`] (`4,096 B`) partition of `TRANSIENT_ARENA`, while foreground
//! applications and P1 demand-paged windows execute cleanly in Zone B above `zone_a_used_bytes()`.

use ::abi::CapabilitySet;
use kernel::proc::Pid;
use kernel::runtime::KrxExecType;
use kernel::sched::Priority;

/// Maximum concurrent resident background packages / driver modules in Zone A (matches `ServiceRegistry<6>`).
pub const MAX_BG_SLOTS: usize = 6;

/// Maximum SRAM reservation for Zone A background daemons, services, drivers, and modules.
pub use crate::data::arena::ZONE_A_MAX_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgError {
    SlotsFull,
    OutOfArena,
    InvalidSize,
}

/// Compact resident background task slot (`32 B` on 32-bit Cortex-M0+).
#[derive(Debug, Clone, Copy)]
#[repr(C, align(4))]
pub struct BgSlot {
    pub pid: Pid,
    pub exec_type: u8,
    pub priority: Priority,
    pub active: bool,
    pub arena_off: u16,
    pub arena_len: u16,
    pub period_ms: u16,
    /// KernFS inode of the backing `.dmn`/`.svc`/`.drv` package (`0` if synthetic/test).
    pub pkg_ino: u16,
    /// Bitmask of `abi::sub::wake::*` sources that wake this slot.
    pub wake_mask: u8,
    /// Latched wake bits awaiting next dispatch.
    pub wake_pending: u8,
    pub entry_point: usize,
    pub got_base: u32,
    pub caps: CapabilitySet,
    pub last_tick_ms: u32,
}

#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<BgSlot>() <= 32);

impl BgSlot {
    pub const fn empty() -> Self {
        Self {
            pid: Pid(0),
            exec_type: 0,
            priority: Priority::Idle,
            active: false,
            arena_off: 0,
            arena_len: 0,
            period_ms: 0,
            pkg_ino: 0,
            wake_mask: 0,
            wake_pending: 0,
            entry_point: 0,
            got_base: 0,
            caps: CapabilitySet::NONE,
            last_tick_ms: 0,
        }
    }

    #[inline(always)]
    pub const fn end_off(&self) -> usize {
        (self.arena_off as usize) + (self.arena_len as usize)
    }

    /// Returns the non-zero wake reason bitmask (`abi::sub::wake::*`) if this slot is due to run.
    #[inline(always)]
    pub const fn due_reason(&self, now_ms: u32) -> u8 {
        if !self.active || self.entry_point == 0 {
            return 0;
        }
        let mut reason = self.wake_pending & self.wake_mask;
        if (self.wake_mask & ::abi::sub::wake::TICK) != 0
            && self.period_ms > 0
            && now_ms.wrapping_sub(self.last_tick_ms) >= self.period_ms as u32
        {
            reason |= ::abi::sub::wake::TICK;
        }
        reason
    }

    #[inline(always)]
    pub const fn is_due(&self, now_ms: u32) -> bool {
        self.due_reason(now_ms) != 0
    }
}

static mut BG_SLOTS: [BgSlot; MAX_BG_SLOTS] = [const { BgSlot::empty() }; MAX_BG_SLOTS];
static mut ACTIVE_BG_IDX: u8 = 0xFF;
/// KernFS inodes of Zone A daemons temporarily suspended to satisfy foreground RAM demand
/// (`12 B` SRAM). Automatically respawned when the foreground app exits back to idle.
static mut SUSPENDED_INOS: [u16; MAX_BG_SLOTS] = [0; MAX_BG_SLOTS];

#[inline(always)]
fn slots_ref() -> &'static [BgSlot; MAX_BG_SLOTS] {
    slots_mut()
}

fn slots_mut() -> &'static mut [BgSlot; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(BG_SLOTS) }
}

fn suspended_mut() -> &'static mut [u16; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(SUSPENDED_INOS) }
}

/// Cooperative multi-slot Zone A background manager for daemons, services, drivers, and modules.
pub struct BgManager;

impl BgManager {
    pub fn reset() {
        unsafe { *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = 0xFF };
        for s in slots_mut().iter_mut() {
            s.active = false;
            s.pid = Pid(0);
            s.pkg_ino = 0;
            s.entry_point = 0;
        }
        *suspended_mut() = [0; MAX_BG_SLOTS];
        #[cfg(feature = "filesystem")]
        crate::services::lang::reset_arena_cache();
    }

    /// Record a suspended Zone A package inode for automatic respawn once Zone B clears.
    pub fn record_suspended_ino(ino: u16) {
        if ino == 0 {
            return;
        }
        let list = suspended_mut();
        if list.contains(&ino) {
            return;
        }
        if let Some(slot) = list.iter_mut().find(|v| **v == 0) {
            *slot = ino;
        }
    }

    /// Remove `ino` from the suspended respawn list (e.g. when relaunched manually).
    pub fn clear_suspended_ino(ino: u16) {
        if ino == 0 {
            return;
        }
        for v in suspended_mut().iter_mut() {
            if *v == ino {
                *v = 0;
            }
        }
    }

    /// Returns `true` if at least one Zone A daemon is queued for automatic respawn.
    #[inline(always)]
    pub fn has_suspended() -> bool {
        Self::suspended_count() > 0
    }

    /// Number of Zone A daemons currently suspended awaiting Zone B return to idle.
    #[inline(always)]
    pub fn suspended_count() -> usize {
        let mut n = 0usize;
        for &v in suspended_mut().iter() {
            n += usize::from(v != 0);
        }
        n
    }

    /// Atomically take and clear all suspended daemon inodes.
    pub fn take_suspended_inos() -> [u16; MAX_BG_SLOTS] {
        let list = suspended_mut();
        let copy = *list;
        *list = [0; MAX_BG_SLOTS];
        copy
    }

    /// Locate an already-running Zone A slot backed by KernFS inode `ino` (idempotent launch).
    pub fn find_slot_by_ino(ino: u16) -> Option<usize> {
        if ino == 0 {
            return None;
        }
        slots_ref()
            .iter()
            .position(|s| s.active && s.pkg_ino == ino && s.entry_point != 0)
    }

    /// Bind the backing KernFS inode `ino` to an allocated Zone A slot.
    pub fn set_slot_ino(slot_idx: usize, ino: u16) {
        if let Some(s) = slots_mut().get_mut(slot_idx) {
            s.pkg_ino = ino;
        }
        Self::clear_suspended_ino(ino);
    }

    /// Returns the currently executing Zone A background slot during its start or tick callback.
    #[inline(never)]
    pub fn active_bg_slot() -> Option<&'static BgSlot> {
        let idx = unsafe { *core::ptr::addr_of!(ACTIVE_BG_IDX) } as usize;
        slots_ref().get(idx).filter(|s| s.active)
    }

    /// Number of currently active resident background tasks.
    pub fn active_count() -> usize {
        let mut n = 0usize;
        for s in slots_ref() {
            n += usize::from(s.active);
        }
        n
    }

    /// Byte watermark of Zone A currently reserved by active background tasks (`0` when idle,
    /// always 8-byte aligned and `<= ZONE_A_MAX_BYTES`).
    pub fn zone_a_used_bytes() -> usize {
        let mut max_end = 0usize;
        for s in slots_ref() {
            if s.active {
                max_end = max_end.max(s.end_off());
            }
        }
        (max_end + 7) & !7
    }

    /// Total live bytes actually occupied by active Zone A slots (excluding fragmented holes).
    pub fn live_bytes() -> usize {
        let mut sum = 0usize;
        for s in slots_ref() {
            if s.active {
                sum += s.arena_len as usize;
            }
        }
        (sum + 7) & !7
    }

    /// Returns `true` when Zone A contains reclaimable hole bytes below a live slot and at least
    /// one active slot is backed by a KernFS inode (`pkg_ino != 0`) so compaction can reload it.
    pub fn is_fragmented() -> bool {
        let used = Self::zone_a_used_bytes();
        let live = Self::live_bytes();
        used > live && slots_ref().iter().any(|s| s.active && s.pkg_ino != 0)
    }

    #[cfg(test)]
    pub(crate) fn compact_in_place_for_test() {
        let mut cursor = 0usize;
        for idx in Self::prio_order() {
            let s = &mut slots_mut()[idx as usize];
            if s.active && s.pkg_ino != 0 {
                s.arena_off = cursor as u16;
                cursor = (cursor + s.arena_len as usize + 7) & !7;
            }
        }
    }
    /// cleanly unloads all KernFS-backed active slots and returns their `pkg_ino`s in descending
    /// priority order (`Safety > Capture > Radio > Ui > Idle`) so reloading packs high-priority
    /// services at `[0..]` and eliminates every fragmented hole.
    #[inline(never)]
    pub fn prepare_compact_inos() -> ([u16; MAX_BG_SLOTS], usize) {
        let mut out = [0u16; MAX_BG_SLOTS];
        if super::native_runner::slot_ref().is_loaded
            || Self::active_bg_slot().is_some()
            || !Self::is_fragmented()
        {
            return (out, 0);
        }
        #[cfg(feature = "filesystem")]
        crate::services::lang::reset_arena_cache();

        let mut n = 0usize;
        for idx in Self::prio_order() {
            let idx = idx as usize;
            let s = slots_ref()[idx];
            if s.active && s.pkg_ino != 0 {
                out[n] = s.pkg_ino;
                n += 1;
                // Evict cleanly (hibernating mutable tail when `app_hibernation` is enabled),
                // without adding to `SUSPENDED_INOS` because we reload immediately.
                #[cfg(feature = "app_hibernation")]
                Self::hibernate_slot_tail(&s);
                if s.entry_point != 0 {
                    let _ = Self::invoke_slot_op(
                        idx,
                        kernel::proc::abi::KRX_OP_EXIT,
                        core::ptr::null(),
                    );
                }
                Self::stop_pid(s.pid);
                if s.pid.0 != 0 {
                    crate::orchestrator::reap_pid_only(s.pid);
                }
            }
        }
        (out, n)
    }

    #[inline(always)]
    fn zone_a_limit() -> usize {
        let fg = super::native_runner::slot_ref();
        if fg.is_loaded {
            (fg.arena_off as usize).min(ZONE_A_MAX_BYTES)
        } else {
            ZONE_A_MAX_BYTES
        }
    }

    /// Find the lowest 8-byte-aligned disjoint Zone A offset of length `aligned_len` (first-fit,
    /// reusing gaps left by unloaded driver modules without heap fragmentation).
    fn find_zone_a_gap(aligned_len: usize) -> Option<usize> {
        Self::find_zone_a_gap_within(aligned_len, Self::zone_a_limit())
    }

    /// Check whether evicting strictly lower-priority non-`Safety` slots (and `.lng` cache) would
    /// actually yield a contiguous gap of `aligned_len` within `zone_a_limit`, preventing pointless
    /// evictions on doomed allocations.
    fn can_fit_after_evicting_lower(aligned_len: usize, priority: Priority) -> bool {
        let limit = Self::zone_a_limit();
        if aligned_len > limit {
            return false;
        }
        let slots = slots_ref();
        for k in 0..=MAX_BG_SLOTS {
            let cand = if k == 0 {
                0
            } else {
                let s = &slots[k - 1];
                if !s.active || (s.priority != Priority::Safety && (s.priority as u8) < (priority as u8)) {
                    continue;
                }
                (s.end_off() + 7) & !7
            };
            let cand_end = cand + aligned_len;
            if cand_end > limit {
                continue;
            }
            let mut overlaps = false;
            for other in slots {
                if other.active
                    && (other.priority == Priority::Safety
                        || (other.priority as u8) >= (priority as u8))
                    && cand < other.end_off()
                    && cand_end > other.arena_off as usize
                {
                    overlaps = true;
                    break;
                }
            }
            if !overlaps {
                return true;
            }
        }
        false
    }

    fn find_zone_a_gap_within(aligned_len: usize, zone_a_limit: usize) -> Option<usize> {
        const LANG_CACHE_MAX_BYTES: usize = 272;
        let slots = slots_ref();
        #[cfg(feature = "filesystem")]
        let lang_end = (crate::services::lang::zone_a_end_bytes() + 7) & !7;
        #[cfg(not(feature = "filesystem"))]
        let lang_end = 0usize;
        let lang_start = lang_end.saturating_sub(LANG_CACHE_MAX_BYTES) & !7;

        let mut best: Option<usize> = None;
        for k in 0..=(MAX_BG_SLOTS + 1) {
            let cand = if k == 0 {
                0
            } else if k == MAX_BG_SLOTS + 1 {
                if lang_end == 0 {
                    continue;
                }
                lang_end
            } else {
                let s = &slots[k - 1];
                if !s.active {
                    continue;
                }
                (s.end_off() + 7) & !7
            };
            let cand_end = cand + aligned_len;
            if cand_end > zone_a_limit {
                continue;
            }
            if lang_end > 0 && cand < lang_end && cand_end > lang_start {
                continue;
            }
            let mut overlaps = false;
            for other in slots {
                if other.active && cand < other.end_off() && cand_end > other.arena_off as usize {
                    overlaps = true;
                    break;
                }
            }
            if !overlaps && best.is_none_or(|b| cand < b) {
                best = Some(cand);
            }
        }
        best
    }

    /// Cleanly evict Zone A slot `idx` (invoking `KRX_OP_EXIT`, optionally hibernating its
    /// mutable tail when `app_hibernation` is enabled, recording its `pkg_ino` for auto-respawn
    /// if `suspend` is true, and atomically reaping PCB/services/leases/IPC).
    #[inline(never)]
    fn evict_slot(idx: usize, suspend: bool) {
        let Some(s) = slots_ref().get(idx).copied() else {
            return;
        };
        if !s.active {
            return;
        }
        if suspend && s.pkg_ino != 0 {
            #[cfg(feature = "app_hibernation")]
            Self::hibernate_slot_tail(&s);
            Self::record_suspended_ino(s.pkg_ino);
        }
        if s.entry_point != 0 {
            let _ = Self::invoke_slot_op(idx, kernel::proc::abi::KRX_OP_EXIT, core::ptr::null());
        }
        Self::stop_pid(s.pid);
        if s.pid.0 != 0 {
            crate::orchestrator::reap_pid_only(s.pid);
        }
    }

    #[cfg(feature = "app_hibernation")]
    fn hibernate_slot_tail(s: &BgSlot) {
        let arena_base = crate::data::arena::arena_base_ptr() as usize;
        let slot_start = arena_base + s.arena_off as usize;
        let slot_end = arena_base + s.end_off();
        let got = s.got_base as usize;
        if got > slot_start && got < slot_end {
            let len = slot_end - got;
            if len <= 480 {
                let tail = unsafe { core::slice::from_raw_parts(got as *const u8, len) };
                let _ = super::swap::AppSwapManager::swap_out_tiered(
                    0x80 | (s.pkg_ino as usize & 0x7F),
                    tail,
                    Some(crate::services::storage_mut()),
                    super::swap::SwapPolicy::RamThenFlash,
                );
            }
        }
    }

    /// Restore a previously hibernated Zone A daemon's mutable tail (zero-cost no-op if none).
    #[cfg(feature = "app_hibernation")]
    pub fn restore_slot_tail(slot_idx: usize) {
        let Some(s) = slots_ref().get(slot_idx).copied() else {
            return;
        };
        if !s.active || s.pkg_ino == 0 {
            return;
        }
        let arena_base = crate::data::arena::arena_base_ptr() as usize;
        let slot_start = arena_base + s.arena_off as usize;
        let slot_end = arena_base + s.end_off();
        let got = s.got_base as usize;
        if got > slot_start && got < slot_end {
            let len = slot_end - got;
            if len <= 480 {
                let tail = unsafe { core::slice::from_raw_parts_mut(got as *mut u8, len) };
                let _ = super::swap::AppSwapManager::swap_in_tiered(
                    0x80 | (s.pkg_ino as usize & 0x7F),
                    tail,
                    Some(crate::services::storage_mut()),
                );
            }
        }
    }

    /// Suspend and reap a single lowest-priority non-`Safety` Zone A slot (used to recover
    /// when `PROC_TABLE` is full so foreground launches never fail with `Out of RAM.`).
    #[inline(never)]
    pub fn reclaim_one_slot() -> bool {
        let mut victim: Option<usize> = None;
        for (idx, s) in slots_ref().iter().enumerate() {
            if !s.active || s.priority == Priority::Safety {
                continue;
            }
            let replace = match victim {
                None => true,
                Some(v) => {
                    let cur = &slots_ref()[v];
                    (s.priority as u8) < (cur.priority as u8)
                        || (s.priority == cur.priority && s.end_off() > cur.end_off())
                }
            };
            if replace {
                victim = Some(idx);
            }
        }
        if let Some(idx) = victim {
            Self::evict_slot(idx, true);
            true
        } else {
            false
        }
    }

    /// Reserve a disjoint 8-byte-aligned Zone A sub-slice for a resident background task or driver module.
    /// Automatically reclaims the rebuildable `.lng` cache or strictly lower-priority non-`Safety`
    /// slots if needed to prevent OOM. Returns `(slot_idx, arena_offset)` on success.
    pub fn alloc_slot(
        pid: Pid,
        exec_type: KrxExecType,
        priority: Priority,
        caps: CapabilitySet,
        size_bytes: usize,
        period_ms: u16,
    ) -> Result<(usize, usize), BgError> {
        if size_bytes == 0 || size_bytes > ZONE_A_MAX_BYTES {
            return Err(BgError::InvalidSize);
        }
        let aligned_len = (size_bytes + 7) & !7;
        for _ in 0..=MAX_BG_SLOTS {
            let free_idx = slots_ref().iter().position(|s| !s.active);
            let gap = free_idx.and_then(|_| Self::find_zone_a_gap(aligned_len));
            if let (Some(idx), Some(base_off)) = (free_idx, gap) {
                let slot = &mut slots_mut()[idx];
                slot.pid = pid;
                slot.exec_type = exec_type as u8;
                slot.priority = priority;
                slot.active = true;
                slot.arena_off = base_off as u16;
                slot.arena_len = aligned_len as u16;
                slot.period_ms = period_ms;
                slot.pkg_ino = 0;
                slot.wake_mask = if period_ms > 0 {
                    ::abi::sub::wake::TICK | ::abi::sub::wake::IPC
                } else {
                    ::abi::sub::wake::IPC
                };
                slot.wake_pending = 0;
                slot.entry_point = 0;
                slot.got_base = 0;
                slot.caps = caps;
                slot.last_tick_ms = 0;
                return Ok((idx, base_off));
            }
            // Step 1: evict rebuildable `.lng` arena cache before touching any live service.
            #[cfg(feature = "filesystem")]
            if free_idx.is_some() && crate::services::lang::zone_a_end_bytes() > 0 {
                crate::services::lang::reset_arena_cache();
                continue;
            }
            // Step 2: only evict strictly lower-priority non-Safety slots if eviction can succeed.
            let mut victim: Option<usize> = None;
            if Self::can_fit_after_evicting_lower(aligned_len, priority) {
                for (i, s) in slots_ref().iter().enumerate() {
                    if !s.active
                        || s.priority == Priority::Safety
                        || (s.priority as u8) >= (priority as u8)
                    {
                        continue;
                    }
                    let replace = match victim {
                        None => true,
                        Some(v) => {
                            let cur = &slots_ref()[v];
                            (s.priority as u8) < (cur.priority as u8)
                                || (s.priority == cur.priority && s.end_off() > cur.end_off())
                        }
                    };
                    if replace {
                        victim = Some(i);
                    }
                }
            }
            if let Some(v) = victim {
                Self::evict_slot(v, true);
                continue;
            }
            return Err(if free_idx.is_none() {
                BgError::SlotsFull
            } else {
                BgError::OutOfArena
            });
        }
        Err(BgError::OutOfArena)
    }

    fn slot_by_pid_mut(pid: u8) -> Option<&'static mut BgSlot> {
        if pid == 0 {
            return None;
        }
        slots_mut().iter_mut().find(|s| s.active && s.pid.0 == pid)
    }

    /// Update a resident Zone A slot's event wake bitmask and timer period (`period_ms = 0` = pure event-driven, 0% idle CPU).
    pub fn set_wait_mask(pid: Pid, wake_mask: u8, period_ms: u16) -> bool {
        let Some(slot) = Self::slot_by_pid_mut(pid.0) else {
            return false;
        };
        slot.wake_mask = wake_mask;
        slot.period_ms = period_ms;
        true
    }

    /// Latch a wake event bit (`abi::sub::wake::*`) on the Zone A slot owned by `pid`.
    pub fn notify_pid(pid: u8, wake_bit: u8) -> bool {
        if wake_bit == 0 {
            return false;
        }
        let Some(slot) = Self::slot_by_pid_mut(pid) else {
            return false;
        };
        slot.wake_pending |= wake_bit;
        true
    }

    /// Locate the Zone A slot index owned by `pid` (if active and ready).
    pub fn find_slot_by_pid(pid: u8) -> Option<usize> {
        if pid == 0 {
            return None;
        }
        slots_ref()
            .iter()
            .position(|s| s.active && s.pid.0 == pid && s.entry_point != 0)
    }

    /// Bind the relocated Thumb-1 entry point and GOT base for an allocated Zone A slot.
    pub fn activate(slot_idx: usize, entry_point: usize, got_base: u32) -> bool {
        let Some(slot) = slots_mut().get_mut(slot_idx) else {
            return false;
        };
        if !slot.active {
            return false;
        }
        slot.entry_point = entry_point;
        slot.got_base = got_base;
        true
    }

    /// Stop and release the Zone A slot owned by `pid`.
    pub fn stop_pid(pid: Pid) -> bool {
        let Some(slot) = Self::slot_by_pid_mut(pid.0) else {
            return false;
        };
        slot.active = false;
        slot.pid = Pid(0);
        slot.pkg_ino = 0;
        slot.entry_point = 0;
        true
    }

    /// Reclaim Zone A RAM until at least `needed_zone_b` bytes are available for a foreground app
    /// (never evicting `Priority::Safety`):
    /// 1. Evicts rebuildable `.lng` cache first (zero service disruption).
    /// 2. If Zone A is fragmented and compacting holes alone satisfies `needed_zone_b`, compacts
    ///    without suspending ANY service.
    /// 3. Suspends lowest-priority non-`Safety` slots first (`Idle` before `Ui` before `Radio`,
    ///    ties broken by highest `end_off`), recording their inodes for auto-respawn, and compacts
    ///    any surviving higher-priority slots down to `[0..]` so e.g. `bk1080.drv` (`Radio`)
    ///    coexists with `fmradio.pkg` even if it originally loaded above `notifyd.dmn` (`Idle`).
    #[inline(never)]
    pub fn reclaim_for_foreground(needed_zone_b: usize) -> usize {
        // 1. Always evict the rebuildable `.lng` cache before touching any live service.
        #[cfg(feature = "filesystem")]
        if crate::data::arena::TRANSIENT_ARENA_BYTES
            .saturating_sub(crate::data::arena::zone_a_used_bytes())
            < needed_zone_b
            && crate::services::lang::zone_a_end_bytes() > 0
        {
            crate::services::lang::reset_arena_cache();
        }
        // 2. If compacting fragmented holes alone frees enough Zone B, keep ALL services alive!
        #[cfg(feature = "filesystem")]
        if crate::data::arena::TRANSIENT_ARENA_BYTES
            .saturating_sub(crate::data::arena::zone_a_used_bytes())
            < needed_zone_b
            && crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(Self::live_bytes())
                >= needed_zone_b
            && Self::is_fragmented()
        {
            super::loader::compact_zone_a();
        }
        // 3. Suspend lowest-priority non-Safety slots until live bytes fit, then compact if needed.
        loop {
            let used = crate::data::arena::zone_a_used_bytes();
            if crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(used) >= needed_zone_b {
                return used;
            }
            // If surviving live bytes ALREADY fit once holes are compacted, compact now!
            #[cfg(feature = "filesystem")]
            if crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(Self::live_bytes())
                >= needed_zone_b
                && Self::is_fragmented()
            {
                super::loader::compact_zone_a();
                let compacted = crate::data::arena::zone_a_used_bytes();
                if compacted < used {
                    continue;
                }
            }
            // Pick the lowest-priority active non-Safety slot (ties broken by highest end_off).
            // When `pkg_ino == 0` (synthetic test slots that cannot reload), prefer highest end_off
            // so evicting directly lowers the watermark.
            let can_compact = slots_ref().iter().any(|s| s.active && s.pkg_ino != 0);
            let mut victim: Option<usize> = None;
            for (idx, s) in slots_ref().iter().enumerate() {
                if !s.active || s.priority == Priority::Safety {
                    continue;
                }
                let replace = match victim {
                    None => true,
                    Some(v) => {
                        let cur = &slots_ref()[v];
                        if can_compact {
                            (s.priority as u8) < (cur.priority as u8)
                                || (s.priority == cur.priority && s.end_off() > cur.end_off())
                        } else {
                            s.end_off() > cur.end_off()
                                || (s.end_off() == cur.end_off()
                                    && (s.priority as u8) < (cur.priority as u8))
                        }
                    }
                };
                if replace {
                    victim = Some(idx);
                }
            }
            if let Some(idx) = victim {
                Self::evict_slot(idx, true);
            } else {
                return used;
            }
            let after = crate::data::arena::zone_a_used_bytes();
            if after >= used && !Self::is_fragmented() {
                return after;
            }
        }
    }

    /// Return slot indices ordered from highest to lowest priority.
    fn prio_order() -> [u8; MAX_BG_SLOTS] {
        let s = slots_ref();
        let mut ord = [0u8, 1, 2, 3, 4, 5];
        let mut i = 1usize;
        while i < MAX_BG_SLOTS {
            let mut j = i;
            while j > 0
                && (s[ord[j] as usize].priority as u8) > (s[ord[j - 1] as usize].priority as u8)
            {
                ord.swap(j, j - 1);
                j -= 1;
            }
            i += 1;
        }
        ord
    }

    /// Cooperatively dispatch all due background tasks in strict priority order
    /// (`Safety > Capture > Radio > Ui > Idle`), returning the number of tasks ticked.
    #[cfg(test)]
    pub fn tick_due<F: FnMut(&BgSlot)>(now_ms: u32, mut run: F) -> usize {
        let mut ran = 0usize;
        for idx in Self::prio_order() {
            let slot = &mut slots_mut()[idx as usize];
            if slot.is_due(now_ms) {
                slot.last_tick_ms = now_ms;
                run(slot);
                ran += 1;
            }
        }
        ran
    }

    #[inline(never)]
    fn contain_bg_fault(pid: Pid) {
        if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
            pcb.health.record_fault();
        }
        super::fault::consume_bg_fault(pid);
        crate::orchestrator::reap_pid_only(pid);
    }

    #[inline(never)]
    fn invoke_slot_fn(slot_idx: usize, fn_ptr: usize, op: u32, param: *const ()) -> u32 {
        let Some(s) = slots_ref().get(slot_idx) else {
            return 0xFFFF_FFFF;
        };
        if !s.active || fn_ptr == 0 {
            return 0xFFFF_FFFF;
        }
        let pid = s.pid;
        let api =
            kernel::proc::abi::KrxApiTable::with_call(s.caps.raw(), super::syscall::kern_call);
        let res = unsafe {
            let prev = *core::ptr::addr_of!(ACTIVE_BG_IDX);
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = slot_idx as u8;
            let r = super::native_runner::invoke_krx_native(
                fn_ptr,
                s.got_base,
                op,
                &raw const api,
                param,
            );
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = prev;
            r
        };
        if res == kernel::runtime::fault::KRX_FAULT_SENTINEL {
            Self::contain_bg_fault(pid);
        }
        res
    }

    /// Invoke an op (`KRX_OP_START` or `KRX_OP_EVENT`) on a resident Zone A slot with its
    /// own `Pid` and `CapabilitySet` bound for `kern_call`.
    pub fn invoke_slot_op(slot_idx: usize, op: u32, param: *const ()) -> u32 {
        let Some(s) = slots_ref().get(slot_idx) else {
            return 0xFFFF_FFFF;
        };
        Self::invoke_slot_fn(slot_idx, s.entry_point, op, param)
    }

    /// Invoke an arbitrary Thumb-1 hook function owned by resident Zone A driver `pid` directly
    /// on the caller's stack with the driver's `got_base` (`r9`) and `CapabilitySet` bound.
    pub fn invoke_hook_pid(pid: Pid, fn_ptr: usize, op: u32, param: *const ()) -> Option<u32> {
        let idx = Self::find_slot_by_pid(pid.0)?;
        if fn_ptr == 0 {
            return None;
        }
        let res = Self::invoke_slot_fn(idx, fn_ptr, op, param);
        if res == kernel::runtime::fault::KRX_FAULT_SENTINEL {
            None
        } else {
            Some(res)
        }
    }

    /// Generic Zone A overlay dispatcher (`0 B` SRAM):
    /// - `op == KRX_OP_RENDER`: render all active slots with `wake::OVERLAY`.
    /// - `op == KRX_OP_EVENT`: offer `(key, state)` to slots with `wake::OVERLAY_KEY`, returning `true` if consumed.
    #[inline(never)]
    pub fn overlay_dispatch(op: u32, key: u8, state: u8) -> bool {
        let is_ev = op == kernel::proc::abi::KRX_OP_EVENT;
        let mask = if is_ev { ::abi::sub::wake::OVERLAY_KEY } else { ::abi::sub::wake::OVERLAY };
        let kev = kernel::proc::abi::KrxEvent {
            kind: kernel::proc::abi::KRX_EV_KEY,
            key,
            flags: 0,
            reserved: 0,
            payload: state as u32,
        };
        let param = if is_ev { &raw const kev as *const () } else { core::ptr::null() };
        let mut i = 0usize;
        while i < MAX_BG_SLOTS {
            let s = &slots_ref()[i];
            if s.active && (s.wake_mask & mask) != 0 {
                let rc = Self::invoke_slot_op(i, op, param);
                if is_ev
                    && rc != 0
                    && rc != 0xFFFF_FFFF
                    && rc != kernel::runtime::fault::KRX_FAULT_SENTINEL
                {
                    return true;
                }
            }
            i += 1;
        }
        false
    }

    /// Cooperative OS tick hook called from the orchestrator when background tasks are loaded.
    /// Returns `true` if any active Zone A service has `wake::OVERLAY` armed (requests compositor redraw).
    pub fn tick_system(now_ms: u32) -> bool {
        let mut has_ov = false;
        for idx in Self::prio_order() {
            let idx = idx as usize;
            let (reason, is_safety) = {
                let s = &mut slots_mut()[idx];
                if s.active && (s.wake_mask & ::abi::sub::wake::OVERLAY) != 0 {
                    has_ov = true;
                }
                let r = s.due_reason(now_ms);
                if r == 0 {
                    continue;
                }
                s.wake_pending &= !r;
                if (r & ::abi::sub::wake::TICK) != 0 {
                    s.last_tick_ms = now_ms;
                }
                (r, s.priority == Priority::Safety)
            };
            let min_margin = if is_safety { 256 } else { 320 };
            if kernel::sys::SystemDiagnostics::stack_margin_bytes() < min_margin {
                continue;
            }
            let tick_ev = kernel::proc::abi::KrxEvent {
                kind: kernel::proc::abi::KRX_EV_TICK,
                key: 0,
                flags: reason,
                reserved: 0,
                payload: reason as u32,
            };
            let _ = Self::invoke_slot_op(
                idx,
                kernel::proc::abi::KRX_OP_EVENT,
                &raw const tick_ev as *const (),
            );
        }
        has_ov
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use core::sync::atomic::{AtomicBool, Ordering};

    static BG_TEST_LOCK: AtomicBool = AtomicBool::new(false);

    pub(crate) struct BgTestGuard;

    impl BgTestGuard {
        pub(crate) fn lock() -> Self {
            while BG_TEST_LOCK
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                core::hint::spin_loop();
            }
            Self
        }
    }

    impl Drop for BgTestGuard {
        fn drop(&mut self) {
            BG_TEST_LOCK.store(false, Ordering::Release);
        }
    }

    #[test]
    fn zone_a_coexists_with_zone_b_and_reclaims_on_stop() {
        let _guard = BgTestGuard::lock();
        super::super::native_runner::init_native_slot();
        BgManager::reset();
        assert_eq!(BgManager::active_count(), 0);
        assert_eq!(BgManager::zone_a_used_bytes(), 0);
        assert_eq!(
            crate::data::arena::zone_b_base_ptr(),
            crate::data::arena::arena_base_ptr()
        );

        let (s0, off0) = BgManager::alloc_slot(
            Pid(10),
            KrxExecType::Daemon,
            Priority::Radio,
            CapabilitySet::NONE,
            256,
            100,
        )
        .unwrap();
        assert_eq!((s0, off0), (0, 0));
        assert_eq!(BgManager::zone_a_used_bytes(), 256);

        let (s1, off1) = BgManager::alloc_slot(
            Pid(11),
            KrxExecType::Service,
            Priority::Safety,
            CapabilitySet::NONE,
            252,
            50,
        )
        .unwrap();
        assert_eq!(s1, 1);
        assert_eq!(off1, 256);
        assert_eq!(BgManager::zone_a_used_bytes(), 512);
        assert_eq!(
            crate::data::arena::zone_b_base_ptr() as usize
                - crate::data::arena::arena_base_ptr() as usize,
            512
        );
        assert_eq!(crate::data::arena::zone_b_cache_bytes(), 4096);

        // Slots 2..5 allow up to 6 concurrent compact driver/hook modules in Zone A.
        let (s2, off2) = BgManager::alloc_slot(
            Pid(12),
            KrxExecType::Driver,
            Priority::Idle,
            CapabilitySet::NONE,
            128,
            100,
        )
        .unwrap();
        assert_eq!((s2, off2), (2, 512));
        let (s3, off3) = BgManager::alloc_slot(
            Pid(13),
            KrxExecType::Module,
            Priority::Idle,
            CapabilitySet::NONE,
            128,
            100,
        )
        .unwrap();
        assert_eq!((s3, off3), (3, 640));
        let (s4, off4) = BgManager::alloc_slot(
            Pid(15),
            KrxExecType::Module,
            Priority::Idle,
            CapabilitySet::NONE,
            128,
            100,
        )
        .unwrap();
        assert_eq!((s4, off4), (4, 768));
        let (s5, off5) = BgManager::alloc_slot(
            Pid(16),
            KrxExecType::Module,
            Priority::Idle,
            CapabilitySet::NONE,
            128,
            100,
        )
        .unwrap();
        assert_eq!((s5, off5), (5, 896));

        assert_eq!(
            BgManager::alloc_slot(
                Pid(14),
                KrxExecType::Module,
                Priority::Idle,
                CapabilitySet::NONE,
                64,
                100
            ),
            Err(BgError::SlotsFull)
        );
        // Freeing slot 2 reuses its exact [512..640) gap via first-fit (zero fragmentation).
        assert!(BgManager::stop_pid(Pid(12)));
        assert_eq!(
            BgManager::alloc_slot(
                Pid(14),
                KrxExecType::Module,
                Priority::Idle,
                CapabilitySet::NONE,
                ZONE_A_MAX_BYTES - 896,
                100
            ),
            Err(BgError::OutOfArena)
        );
        let (s2_reused, off2_reused) = BgManager::alloc_slot(
            Pid(14),
            KrxExecType::Driver,
            Priority::Idle,
            CapabilitySet::NONE,
            128,
            100,
        )
        .unwrap();
        assert_eq!((s2_reused, off2_reused), (2, 512));
        assert!(BgManager::stop_pid(Pid(14)));
        assert!(BgManager::stop_pid(Pid(13)));
        assert!(BgManager::stop_pid(Pid(15)));
        assert!(BgManager::stop_pid(Pid(16)));

        assert!(BgManager::activate(s0, 0x2000_0001, 0x2000_0100));
        assert!(BgManager::activate(s1, 0x2000_0201, 0x2000_0300));
        let mut order = [0u8; 2];
        let mut n = 0usize;
        let ran = BgManager::tick_due(200, |slot| {
            order[n] = slot.pid.0;
            n += 1;
        });
        assert_eq!(ran, 2);
        assert_eq!(order, [11, 10]);

        assert_eq!(BgManager::tick_due(240, |_| {}), 0);
        let mut who = 0u8;
        assert_eq!(BgManager::tick_due(260, |s| who = s.pid.0), 1);
        assert_eq!(who, 11);

        assert!(BgManager::stop_pid(Pid(11)));
        assert_eq!(BgManager::zone_a_used_bytes(), 256);
        assert!(BgManager::stop_pid(Pid(10)));
        assert_eq!(BgManager::zone_a_used_bytes(), 0);
        assert_eq!(BgManager::active_count(), 0);
    }

    #[test]
    fn event_driven_wait_mask_sleeps_at_zero_cpu_until_notified() {
        let _guard = BgTestGuard::lock();
        use ::abi::sub::wake;
        BgManager::reset();
        let (idx, _) = BgManager::alloc_slot(
            Pid(20),
            KrxExecType::Service,
            Priority::Radio,
            CapabilitySet::NONE,
            128,
            0,
        )
        .unwrap();
        assert!(BgManager::activate(idx, 0x2000_1A01, 0x2000_1B00));
        assert!(BgManager::set_wait_mask(
            Pid(20),
            wake::IPC | wake::USB_EP,
            0
        ));

        // Pure event-driven service consumes 0 CPU across arbitrary timer ticks.
        assert_eq!(BgManager::tick_due(100, |_| {}), 0);
        assert_eq!(BgManager::tick_due(5_000, |_| {}), 0);

        // Unmasked wake bit keeps slot asleep.
        assert!(BgManager::notify_pid(20, wake::RF_RX));
        assert_eq!(BgManager::tick_due(5_010, |_| {}), 0);

        // Masked wake bit (IPC) wakes immediately on next pass.
        assert!(BgManager::notify_pid(20, wake::IPC));
        let mut woke = 0u8;
        assert_eq!(
            BgManager::tick_due(5_010, |s| woke = s.due_reason(5_010)),
            1
        );
        assert_ne!(woke & wake::IPC, 0);
        BgManager::reset();
    }

    #[test]
    fn fuzz_zone_a_first_fit_fragmentation_and_lifecycle() {
        let _guard = BgTestGuard::lock();
        use ::abi::sub::wake;
        BgManager::reset();

        // 1. Worst-case middle-hole coalescing: 4x256 B -> free middle [1, 2] -> alloc 512 B in gap.
        let mut pids = [Pid(1), Pid(2), Pid(3), Pid(4)];
        for (i, &pid) in pids.iter().enumerate() {
            let (slot, off) = BgManager::alloc_slot(
                pid,
                KrxExecType::Driver,
                Priority::Radio,
                CapabilitySet::NONE,
                256,
                50,
            )
            .unwrap();
            assert_eq!((slot, off), (i, i * 256));
        }
        assert!(BgManager::stop_pid(pids[1]));
        assert!(BgManager::stop_pid(pids[2]));
        let (reused_slot, reused_off) = BgManager::alloc_slot(
            Pid(9),
            KrxExecType::Service,
            Priority::Safety,
            CapabilitySet::NONE,
            512,
            25,
        )
        .unwrap();
        assert_eq!(reused_off, 256);
        assert!(reused_slot == 1 || reused_slot == 2);
        assert_eq!(BgManager::zone_a_used_bytes(), 1024);
        BgManager::reset();

        // 2. 4,000 randomized adversarial alloc/activate/stop/wake/tick iterations.
        let mut rng: u32 = 0xFA4A_D001;
        let mut next_u32 = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let mut live: [(bool, u8, u16, u16, Priority); MAX_BG_SLOTS] =
            [(false, 0, 0, 0, Priority::Idle); MAX_BG_SLOTS];
        let mut next_pid: u8 = 10;
        let mut now_ms: u32 = 1000;
        let mut alloc_ok: u32 = 0;

        for _ in 0..4_000 {
            let action = next_u32() % 10;
            now_ms = now_ms.wrapping_add((next_u32() % 40) + 1);
            match action {
                0..=4 => {
                    let pid = Pid(next_pid);
                    next_pid = if next_pid == 250 { 10 } else { next_pid + 1 };
                    let req_bytes = ((next_u32() % 520) + 1) as usize;
                    let prio = match next_u32() % 4 {
                        0 => Priority::Safety,
                        1 => Priority::Radio,
                        2 => Priority::Ui,
                        _ => Priority::Idle,
                    };
                    let kind = match next_u32() % 4 {
                        0 => KrxExecType::Driver,
                        1 => KrxExecType::Service,
                        2 => KrxExecType::Daemon,
                        _ => KrxExecType::Module,
                    };
                    let period = (next_u32() % 5) as u16 * 25;
                    if let Ok((idx, off)) =
                        BgManager::alloc_slot(pid, kind, prio, CapabilitySet::NONE, req_bytes, period)
                    {
                        let aligned = ((req_bytes + 7) & !7) as u16;
                        assert_eq!(off & 7, 0, "Zone A offset must be 8-byte aligned");
                        assert!(
                            off + (aligned as usize) <= ZONE_A_MAX_BYTES,
                            "Zone A allocation overflowed ZONE_A_MAX_BYTES"
                        );
                        assert!(BgManager::activate(
                            idx,
                            0x2000_0001 + off,
                            (0x2000_0040 + off) as u32
                        ));
                        alloc_ok += 1;
                    }
                    // Resync shadow table (alloc_slot may have evicted lower-priority slots).
                    for (k, s) in slots_ref().iter().enumerate() {
                        live[k] = (s.active, s.pid.0, s.arena_off, s.arena_len, s.priority);
                    }
                }
                5..=7 => {
                    let idx = (next_u32() as usize) % MAX_BG_SLOTS;
                    if live[idx].0 {
                        assert!(BgManager::stop_pid(Pid(live[idx].1)));
                        live[idx].0 = false;
                    }
                }
                8 => {
                    let idx = (next_u32() as usize) % MAX_BG_SLOTS;
                    if live[idx].0 {
                        let mask = ((next_u32() & 0x1F) as u8) | wake::IPC;
                        let _ = BgManager::set_wait_mask(Pid(live[idx].1), mask, (next_u32() % 30) as u16);
                        let _ = BgManager::notify_pid(live[idx].1, (next_u32() & 0x1F) as u8);
                    }
                }
                _ => {
                    let mut last_prio = u8::MAX;
                    BgManager::tick_due(now_ms, |slot| {
                        let p = slot.priority as u8;
                        assert!(p <= last_prio, "tick_due violated descending priority order");
                        last_prio = p;
                    });
                }
            }

            // Invariants on every iteration: pairwise disjointness + exact high-water mark.
            let mut expected_hwm: usize = 0;
            let mut expected_count: usize = 0;
            for i in 0..MAX_BG_SLOTS {
                if !live[i].0 {
                    continue;
                }
                expected_count += 1;
                let a0 = live[i].2 as usize;
                let a1 = a0 + live[i].3 as usize;
                if a1 > expected_hwm {
                    expected_hwm = a1;
                }
                for j in (i + 1)..MAX_BG_SLOTS {
                    if !live[j].0 {
                        continue;
                    }
                    let b0 = live[j].2 as usize;
                    let b1 = b0 + live[j].3 as usize;
                    assert!(
                        a1 <= b0 || b1 <= a0,
                        "Zone A overlap between slots {i} [{a0}..{a1}) and {j} [{b0}..{b1})"
                    );
                }
            }
            assert_eq!(BgManager::active_count(), expected_count);
            assert_eq!(BgManager::zone_a_used_bytes(), expected_hwm);
            assert_eq!(
                crate::data::arena::zone_b_base_ptr() as usize
                    - crate::data::arena::arena_base_ptr() as usize,
                expected_hwm
            );
        }

        assert!(alloc_ok > 500, "fuzz loop must exercise substantial allocations");
        for entry in live.iter() {
            if entry.0 {
                assert!(BgManager::stop_pid(Pid(entry.1)));
            }
        }
        assert_eq!(BgManager::active_count(), 0);
        assert_eq!(BgManager::zone_a_used_bytes(), 0);
        pids[0] = Pid(0);
        let _ = pids;
        BgManager::reset();
    }

    #[test]
    fn zone_a_alloc_never_overwrites_loaded_foreground_zone_b() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();

        // Simulate a foreground app loaded at pinned Zone B offset 256 (immune to parallel
        // host tests touching global `NATIVE_SLOT` by using `find_zone_a_gap_within` directly).
        let fg_limit = 256usize;
        assert_eq!(BgManager::find_zone_a_gap_within(256, fg_limit), Some(0));
        assert!(BgManager::alloc_slot(
            Pid(10),
            KrxExecType::Daemon,
            Priority::Ui,
            CapabilitySet::NONE,
            256,
            100,
        )
        .is_ok());
        // Any further Zone A allocation would overlap Zone B [256..) and must be refused.
        assert_eq!(BgManager::find_zone_a_gap_within(64, fg_limit), None);
        // Stopping the daemon frees [0..256) so Zone A can allocate below `fg_limit` again,
        // while a local `NativeExecSlot` with pinned `arena_off = 256` never shifts its base.
        let mut fg: super::super::native_runner::NativeExecSlot = unsafe { core::mem::zeroed() };
        fg.is_loaded = true;
        fg.arena_off = fg_limit as u16;
        let pinned = fg.arena_base();
        assert!(BgManager::stop_pid(Pid(10)));
        assert_eq!(BgManager::zone_a_used_bytes(), 0);
        assert_eq!(BgManager::find_zone_a_gap_within(64, fg_limit), Some(0));
        assert_eq!(fg.arena_base(), pinned);

        BgManager::reset();
    }

    #[test]
    fn elastic_zone_a_hosts_multiple_services_and_reclaims_for_foreground() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();

        // 1. Elastic Zone A hosts 3 concurrent 1 KiB services (3,072 B > old 2 KiB wall)
        assert!(BgManager::alloc_slot(
            Pid(20),
            KrxExecType::Daemon,
            Priority::Safety,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok());
        assert!(BgManager::alloc_slot(
            Pid(21),
            KrxExecType::Service,
            Priority::Radio,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok());
        assert!(BgManager::alloc_slot(
            Pid(22),
            KrxExecType::Daemon,
            Priority::Idle,
            CapabilitySet::NONE,
            1024,
            100,
        )
        .is_ok());
        assert_eq!(BgManager::zone_a_used_bytes(), 3072);

        // 2. Foreground app needing 4,096 B reclaims top Idle (Pid 22), leaving Safety + Radio (2,048 B)
        let after_4k = BgManager::reclaim_for_foreground(4096);
        assert_eq!(after_4k, 2048);
        assert_eq!(BgManager::active_count(), 2);

        // 3. Foreground app needing 5,120 B reclaims Radio (Pid 21), but NEVER evicts Safety (Pid 20)
        let after_5k = BgManager::reclaim_for_foreground(5120);
        assert_eq!(after_5k, 1024);
        assert_eq!(BgManager::active_count(), 1);
        assert!(BgManager::stop_pid(Pid(20)));
        BgManager::reset();
    }

    #[test]
    fn fuzz_zone_a_zone_b_fg_lifecycle_interleaving() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();

        let mut rng = 0x9E37_79B9u32;
        let mut next = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let mut live_pids: [u8; MAX_BG_SLOTS] = [0; MAX_BG_SLOTS];
        let mut next_pid = 2u8;
        let mut fg_arena_off: Option<usize> = None;

        for _ in 0..2000usize {
            let op = next() % 10;
            if op < 3 {
                // Spawn or replace foreground app at current zone_a_used_bytes().
                let z = BgManager::zone_a_used_bytes();
                assert_eq!(z & 7, 0, "Zone A watermark must stay 8-byte aligned");
                fg_arena_off = Some(z);
            } else if op == 3 {
                // Unload foreground app.
                fg_arena_off = None;
            } else if op < 7 {
                // Attempt Zone A daemon/service allocation of random size (1..=640 B).
                let sz = ((next() as usize) % 640) + 1;
                let aligned = (sz + 7) & !7;
                let limit = fg_arena_off.map_or(ZONE_A_MAX_BYTES, |o| o.min(ZONE_A_MAX_BYTES));
                let free_idx = slots_ref().iter().position(|s| !s.active);
                if let (Some(idx), Some(off)) = (free_idx, BgManager::find_zone_a_gap_within(aligned, limit)) {
                    let pid = next_pid;
                    next_pid = if next_pid >= 240 { 2 } else { next_pid + 1 };
                    let s = &mut slots_mut()[idx];
                    s.active = true;
                    s.pid = Pid(pid);
                    s.arena_off = off as u16;
                    s.arena_len = aligned as u16;
                    assert_eq!(off & 7, 0);
                    live_pids[idx] = pid;
                }
            } else {
                // Stop a random live Zone A slot.
                let idx = (next() as usize) % MAX_BG_SLOTS;
                if live_pids[idx] != 0 {
                    assert!(BgManager::stop_pid(Pid(live_pids[idx])));
                    live_pids[idx] = 0;
                }
            }

            // Global invariant check at EVERY step:
            let slots = slots_ref();
            for i in 0..MAX_BG_SLOTS {
                if !slots[i].active {
                    continue;
                }
                let a0 = slots[i].arena_off as usize;
                let a1 = slots[i].end_off();
                assert!(a0 & 7 == 0 && a1 <= ZONE_A_MAX_BYTES && a0 < a1);
                if let Some(fg_off) = fg_arena_off {
                    assert!(
                        a1 <= fg_off,
                        "Zone A [{a0}..{a1}) overlapped Zone B fg at {fg_off}"
                    );
                }
                for j in (i + 1)..MAX_BG_SLOTS {
                    if slots[j].active {
                        let b0 = slots[j].arena_off as usize;
                        let b1 = slots[j].end_off();
                        assert!(a1 <= b0 || b1 <= a0, "Zone A slots {i} and {j} overlapped");
                    }
                }
            }
        }

        BgManager::reset();
    }

    #[test]
    fn zone_a_priority_eviction_suspend_and_idempotency() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();

        // Fill all 6 slots: 1 Safety, 2 Radio, 3 Idle with distinct KernFS inodes.
        let specs = [
            (Pid(30), Priority::Safety, 101u16, 512usize),
            (Pid(31), Priority::Radio, 102u16, 512usize),
            (Pid(32), Priority::Radio, 103u16, 512usize),
            (Pid(33), Priority::Idle, 104u16, 512usize),
            (Pid(34), Priority::Idle, 105u16, 512usize),
            (Pid(35), Priority::Idle, 106u16, 512usize),
        ];
        for (pid, prio, ino, sz) in specs {
            let (idx, off) = BgManager::alloc_slot(
                pid,
                KrxExecType::Daemon,
                prio,
                CapabilitySet::NONE,
                sz,
                100,
            )
            .unwrap();
            BgManager::set_slot_ino(idx, ino);
            assert!(BgManager::activate(idx, 0x2000_0001 + off, 0x2000_0100));
        }
        assert_eq!(BgManager::active_count(), 6);
        assert_eq!(BgManager::zone_a_used_bytes(), 3072);
        assert_eq!(BgManager::find_slot_by_ino(102), Some(1));

        // Incoming Radio service preempts the top Idle slot (ino 106) and records it as suspended.
        let (idx_new, _) = BgManager::alloc_slot(
            Pid(36),
            KrxExecType::Service,
            Priority::Radio,
            CapabilitySet::NONE,
            512,
            100,
        )
        .unwrap();
        BgManager::set_slot_ino(idx_new, 107);
        assert!(BgManager::has_suspended());
        let susp = BgManager::take_suspended_inos();
        assert!(susp.contains(&106));
        assert!(!BgManager::has_suspended());

        // Foreground app needing 5,632 B evicts every non-Safety slot (recording their inodes),
        // leaving ONLY Safety (Pid 30, 512 B).
        assert!(BgManager::reclaim_one_slot());
        assert_eq!(BgManager::active_count(), 5);
        let after = BgManager::reclaim_for_foreground(5632);
        assert_eq!(after, 512);
        assert_eq!(BgManager::active_count(), 1);
        assert!(!BgManager::reclaim_one_slot());
        assert!(BgManager::has_suspended());
        let susp2 = BgManager::take_suspended_inos();
        assert!(susp2.contains(&102));
        assert!(susp2.contains(&103));
        assert!(susp2.contains(&104));
        assert!(susp2.contains(&105));
        assert!(susp2.contains(&107));
        assert!(!susp2.contains(&101));

        BgManager::reset();
    }

    extern "C" fn faulting_bg_entry(
        _op: u32,
        _api: *const kernel::proc::abi::KrxApiTable,
        _param: *const (),
    ) -> u32 {
        super::super::fault::raise_contract_fault(
            kernel::runtime::fault::Exception::Fault,
            0,
            0xDEAD_BEEF,
        );
        kernel::runtime::fault::KRX_FAULT_SENTINEL
    }

    #[test]
    fn zone_a_fault_is_isolated_from_running_foreground_app() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();
        super::super::native_runner::init_native_slot();
        super::super::fault::clear_loaded_pkg();

        // Pretend a Zone B foreground app (Pid 5) is loaded and running.
        let fg = super::super::native_runner::slot_mut();
        fg.is_loaded = true;
        fg.pid = Pid(5);
        fg.arena_off = 512;
        super::super::fault::note_loaded_pkg(Pid(5), "/apps/scripts.pkg");

        // Allocate a Zone A daemon (Pid 42) in [0..64) with a host trampoline that faults.
        let (idx, off) = BgManager::alloc_slot(
            Pid(42),
            KrxExecType::Daemon,
            Priority::Ui,
            CapabilitySet::NONE,
            64,
            10,
        )
        .unwrap();
        let arena = crate::data::arena::transient_arena_bytes_mut();
        arena[off..off + 4].copy_from_slice(&[0x00, 0x4b, 0x18, 0x47]);
        let fn_addr = faulting_bg_entry as *const () as usize;
        let fn_bytes = fn_addr.to_ne_bytes();
        arena[off + 4..off + 4 + fn_bytes.len()].copy_from_slice(&fn_bytes);
        let entry = (crate::data::arena::arena_base_ptr() as usize + off) | 1;
        assert!(BgManager::activate(idx, entry, 0));

        // Ticking the faulting Zone A daemon must contain & reap ONLY Pid 42, leaving
        // zero pending fault and keeping the foreground app (Pid 5) completely intact.
        let _ = BgManager::tick_system(100);
        assert_eq!(BgManager::active_count(), 0);
        assert!(
            !super::super::fault::has_pending_fault(),
            "Zone A fault must never leak into Zone B foreground app"
        );
        assert!(super::super::native_runner::slot_ref().is_loaded);
        assert_eq!(super::super::native_runner::slot_ref().pid, Pid(5));

        super::super::native_runner::init_native_slot();
        super::super::fault::clear_loaded_pkg();
        BgManager::reset();
    }

    #[test]
    fn zone_a_priority_eviction_and_compaction_preserves_radio_driver_above_idle_daemon() {
        let _guard = BgTestGuard::lock();
        super::super::native_runner::init_native_slot();
        BgManager::reset();

        // Simulate boot: notifyd.dmn (Idle, 1840 B) loads at [0..1840), then bk1080.drv
        // (Radio, 1920 B) loads above it at [1840..3760).
        let (s_idle, off_idle) = BgManager::alloc_slot(
            Pid(50),
            KrxExecType::Daemon,
            Priority::Idle,
            CapabilitySet::NONE,
            1840,
            100,
        )
        .unwrap();
        BgManager::set_slot_ino(s_idle, 201);
        assert_eq!(off_idle, 0);

        let (s_radio, off_radio) = BgManager::alloc_slot(
            Pid(51),
            KrxExecType::Driver,
            Priority::Radio,
            CapabilitySet::NONE,
            1920,
            100,
        )
        .unwrap();
        BgManager::set_slot_ino(s_radio, 202);
        assert_eq!(off_radio, 1840);
        assert_eq!(BgManager::zone_a_used_bytes(), 3760);
        assert_eq!(BgManager::live_bytes(), 3760);
        assert!(!BgManager::is_fragmented());

        // Foreground fmradio.pkg needs 3,912 B. Priority-first eviction suspends Idle (201)
        // FIRST and compacts surviving Radio (202) down to offset 0, yielding 4,224 B >= 3,912 B.
        let after = BgManager::reclaim_for_foreground(3912);
        assert_eq!(after, 1920);
        assert!(BgManager::has_suspended());
        let susp = BgManager::take_suspended_inos();
        assert!(susp.contains(&201), "Idle notifyd.dmn must be suspended first");
        assert!(!susp.contains(&202), "Radio bk1080.drv must survive when live bytes fit");
        assert_eq!(BgManager::active_count(), 1);
        assert_eq!(BgManager::live_bytes(), 1920);
        assert!(!BgManager::is_fragmented());
        assert!(crate::data::arena::zone_b_free_bytes() >= 3912);

        // Also verify `prepare_compact_inos` preserves descending priority order (`Safety > Radio`).
        let (s_safe, _) = BgManager::alloc_slot(
            Pid(53),
            KrxExecType::Service,
            Priority::Safety,
            CapabilitySet::NONE,
            512,
            100,
        )
        .unwrap();
        BgManager::set_slot_ino(s_safe, 203);
        assert!(BgManager::stop_pid(Pid(51)));
        assert!(BgManager::is_fragmented());
        let (inos, cnt) = BgManager::prepare_compact_inos();
        assert_eq!(cnt, 1);
        assert_eq!(inos[0], 203);
        assert_eq!(BgManager::active_count(), 0);

        BgManager::reset();
    }
}
