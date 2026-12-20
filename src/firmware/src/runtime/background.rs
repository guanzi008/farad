//! Cooperative Multi-Slot Background Task Runtime (Zone A: Daemons, Services, Drivers, Modules).
//!
//! Hosts up to [`MAX_BG_SLOTS`] concurrent resident background packages in the elastic
//! [`ZONE_A_MAX_BYTES`] (`4,096 B`) partition of `TRANSIENT_ARENA`, while foreground
//! applications and P1 demand-paged windows execute cleanly in Zone B above `zone_a_used_bytes()`.

mod dispatch;
#[cfg(test)]
pub(crate) mod tests;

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
                // Evict cleanly (hibernating mutable tail), without adding to `SUSPENDED_INOS`
                // because we reload immediately.
                Self::swap_slot_tail(&s, false);
                Self::evict_slot(idx, false);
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
        Self::find_zone_a_gap_within(aligned_len, Self::zone_a_limit(), 0)
    }

    /// Check whether evicting strictly lower-priority non-`Safety` slots (and `.lng` cache) would
    /// actually yield a contiguous gap of `aligned_len` within `zone_a_limit`, preventing pointless
    /// evictions on doomed allocations.
    fn can_fit_after_evicting_lower(aligned_len: usize, priority: Priority) -> bool {
        Self::find_zone_a_gap_within(aligned_len, Self::zone_a_limit(), priority as u8).is_some()
    }

    #[inline(never)]
    fn find_zone_a_gap_within(
        aligned_len: usize,
        zone_a_limit: usize,
        min_prio: u8,
    ) -> Option<usize> {
        const LANG_CACHE_MAX_BYTES: usize = 272;
        if aligned_len > zone_a_limit {
            return None;
        }
        let slots = slots_ref();
        let ignore_lang = min_prio != 0;
        #[cfg(feature = "filesystem")]
        let lang_end = if ignore_lang {
            0
        } else {
            (crate::services::lang::zone_a_end_bytes() + 7) & !7
        };
        #[cfg(not(feature = "filesystem"))]
        let lang_end = 0usize;
        let lang_start = lang_end.saturating_sub(LANG_CACHE_MAX_BYTES) & !7;

        let keep = |s: &BgSlot| {
            s.active
                && (min_prio == 0
                    || s.priority == Priority::Safety
                    || (s.priority as u8) >= min_prio)
        };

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
                if !keep(s) {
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
                if keep(other) && cand < other.end_off() && cand_end > other.arena_off as usize {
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
            Self::swap_slot_tail(&s, false);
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

    #[inline(never)]
    fn swap_slot_tail(s: &BgSlot, is_in: bool) {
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
                let req = ::abi::KrxSwapReq {
                    key: 0x80 | (s.pkg_ino & 0x7F),
                    len: len as u16,
                    ptr: got as u32,
                    reserved: [0; 2],
                };
                let op = if is_in {
                    ::abi::SWAP_OP_GET
                } else {
                    ::abi::SWAP_OP_PUT
                };
                let _ = super::syscall::service::dispatch_kernel_hook(
                    ::abi::SVC_SWAP,
                    op,
                    &raw const req as *const (),
                );
            }
        }
    }

    /// Restore a previously hibernated Zone A daemon's mutable tail (zero-cost no-op if none).
    #[inline(always)]
    pub fn restore_slot_tail(slot_idx: usize) {
        if let Some(s) = slots_ref().get(slot_idx).copied() {
            Self::swap_slot_tail(&s, true);
        }
    }

    /// Pick the best evictable non-`Safety` Zone A slot whose priority is `< max_prio`
    /// (pass `u8::MAX` to consider all non-`Safety` slots). When `prefer_high_end` is true,
    /// prefers highest `end_off` first (to directly lower the watermark); otherwise prefers
    /// lowest priority first, breaking ties by highest `end_off`.
    #[inline(never)]
    fn pick_victim(max_prio: u8, prefer_high_end: bool) -> Option<usize> {
        let slots = slots_ref();
        let mut victim: Option<usize> = None;
        for (idx, s) in slots.iter().enumerate() {
            let p = s.priority as u8;
            if !s.active || s.priority == Priority::Safety || p >= max_prio {
                continue;
            }
            let replace = match victim {
                None => true,
                Some(v) => {
                    let cur = &slots[v];
                    let cp = cur.priority as u8;
                    if prefer_high_end {
                        s.end_off() > cur.end_off() || (s.end_off() == cur.end_off() && p < cp)
                    } else {
                        p < cp || (p == cp && s.end_off() > cur.end_off())
                    }
                }
            };
            if replace {
                victim = Some(idx);
            }
        }
        victim
    }

    /// Suspend and reap a single lowest-priority non-`Safety` Zone A slot (used to recover
    /// when `PROC_TABLE` is full so foreground launches never fail with `Out of RAM.`).
    #[inline(never)]
    pub fn reclaim_one_slot() -> bool {
        if let Some(idx) = Self::pick_victim(u8::MAX, false) {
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
            let victim = if Self::can_fit_after_evicting_lower(aligned_len, priority) {
                Self::pick_victim(priority as u8, false)
            } else {
                None
            };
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

    /// Reap any active Zone A background slot whose backing KernFS inode was deleted or replaced
    /// (e.g. live RigWire overwrite or uninstall of `/apps/notifyd.dmn` or `/apps/bk1080.drv`).
    #[cfg(feature = "filesystem")]
    pub fn reap_stale_inos<D: kernfs::BlockDevice>(storage: &mut kernfs::KernFS<'_, D>) -> usize {
        let mut reaped = 0usize;
        for i in 0..MAX_BG_SLOTS {
            let (active, pid, ino) = {
                let s = &slots_ref()[i];
                (s.active, s.pid, s.pkg_ino)
            };
            if active && ino != 0 && storage.read_ino_at(ino, 0, &mut [0u8; 1]).is_err() {
                let _ = Self::invoke_slot_op(i, kernel::proc::abi::KRX_OP_EXIT, core::ptr::null());
                crate::orchestrator::reap_pid_only(pid);
                reaped += 1;
            }
        }
        reaped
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
        // 2. Suspend lowest-priority non-Safety slots until live bytes fit, compacting holes when sufficient.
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
            if let Some(idx) = Self::pick_victim(u8::MAX, !can_compact) {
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
}
