//! Cooperative Multi-Slot Background Task Runtime (Zone A: Daemons, Services, Drivers, Modules).
//!
//! Hosts up to [`MAX_BG_SLOTS`] concurrent resident background packages in the lower
//! [`ZONE_A_MAX_BYTES`] (`2,048 B`) partition of `TRANSIENT_ARENA`, while foreground
//! applications and P1 demand-paged windows execute cleanly in Zone B above `zone_a_used_bytes()`.

use ::abi::CapabilitySet;
use kernel::proc::Pid;
use kernel::runtime::KrxExecType;
use kernel::sched::Priority;

/// Maximum concurrent resident background packages / driver modules in Zone A.
pub const MAX_BG_SLOTS: usize = 4;

/// Maximum SRAM reservation for Zone A background daemons, services, drivers, and modules.
pub use crate::data::arena::ZONE_A_MAX_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgError {
    SlotsFull,
    OutOfArena,
    InvalidSize,
}

/// Compact resident background task slot (`28 B` on 32-bit Cortex-M0+).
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
    /// Bitmask of `abi::sub::wake::*` sources that wake this slot (`0 B` SRAM growth over `_pad`).
    pub wake_mask: u8,
    /// Latched wake bits awaiting next dispatch (`0 B` SRAM growth over `_pad`).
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

#[inline(always)]
fn slots_ref() -> &'static [BgSlot; MAX_BG_SLOTS] {
    slots_mut()
}

fn slots_mut() -> &'static mut [BgSlot; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(BG_SLOTS) }
}

/// Cooperative multi-slot Zone A background manager for daemons, services, drivers, and modules.
pub struct BgManager;

impl BgManager {
    pub fn reset() {
        unsafe { *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = 0xFF };
        for s in slots_mut().iter_mut() {
            s.active = false;
            s.pid = Pid(0);
            s.entry_point = 0;
        }
        #[cfg(feature = "filesystem")]
        crate::services::lang::reset_arena_cache();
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

    /// Find the lowest 8-byte-aligned disjoint Zone A offset of length `aligned_len` (first-fit,
    /// reusing gaps left by unloaded driver modules without heap fragmentation).
    fn find_zone_a_gap(aligned_len: usize) -> Option<usize> {
        // Never grow Zone A into an active foreground app's pinned Zone B arena range.
        let fg = super::native_runner::slot_ref();
        let zone_a_limit = if fg.is_loaded {
            (fg.arena_off as usize).min(ZONE_A_MAX_BYTES)
        } else {
            ZONE_A_MAX_BYTES
        };
        Self::find_zone_a_gap_within(aligned_len, zone_a_limit)
    }

    fn find_zone_a_gap_within(aligned_len: usize, zone_a_limit: usize) -> Option<usize> {
        let slots = slots_ref();
        #[cfg(feature = "filesystem")]
        let lang_end = (crate::services::lang::zone_a_end_bytes() + 7) & !7;
        #[cfg(not(feature = "filesystem"))]
        let lang_end = 0usize;

        let mut best: Option<usize> = None;
        for k in 0..=MAX_BG_SLOTS {
            let cand = if k == 0 {
                lang_end
            } else {
                let s = &slots[k - 1];
                if !s.active {
                    continue;
                }
                ((s.end_off() + 7) & !7).max(lang_end)
            };
            let cand_end = cand + aligned_len;
            if cand_end > zone_a_limit {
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

    /// Reserve a disjoint 8-byte-aligned Zone A sub-slice for a resident background task or driver module.
    /// Returns `(slot_idx, arena_offset)` on success.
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
        let free_idx = slots_ref().iter().position(|s| !s.active).ok_or(BgError::SlotsFull)?;
        let base_off = Self::find_zone_a_gap(aligned_len).ok_or(BgError::OutOfArena)?;
        let slot = &mut slots_mut()[free_idx];
        slot.pid = pid;
        slot.exec_type = exec_type as u8;
        slot.priority = priority;
        slot.active = true;
        slot.arena_off = base_off as u16;
        slot.arena_len = aligned_len as u16;
        slot.period_ms = period_ms;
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
        Ok((free_idx, base_off))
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
        slot.entry_point = 0;
        true
    }

    /// Reclaim Zone A RAM from the top watermark downward until at least `needed_zone_b` bytes are
    /// available for a foreground app (never evicting `Priority::Safety`). Cleanly invokes
    /// `KRX_OP_EXIT` and reaps services/leases before freeing each slot, and releases the `.lng`
    /// arena cache if it pins the watermark. Returns the new `zone_a_used_bytes()`.
    #[inline(never)]
    pub fn reclaim_for_foreground(needed_zone_b: usize) -> usize {
        loop {
            let used = crate::data::arena::zone_a_used_bytes();
            if crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(used) >= needed_zone_b {
                return used;
            }
            // Pick the active non-Safety slot with the highest end_off (ties broken by lowest priority)
            // so evicting it directly lowers the Zone A watermark.
            let mut victim: Option<usize> = None;
            for (idx, s) in slots_ref().iter().enumerate() {
                if !s.active || s.priority == Priority::Safety {
                    continue;
                }
                let replace = match victim {
                    None => true,
                    Some(v) => {
                        let cur = &slots_ref()[v];
                        s.end_off() > cur.end_off()
                            || (s.end_off() == cur.end_off()
                                && (s.priority as u8) < (cur.priority as u8))
                    }
                };
                if replace {
                    victim = Some(idx);
                }
            }
            if let Some(idx) = victim {
                let pid = slots_ref()[idx].pid;
                if slots_ref()[idx].entry_point != 0 {
                    let _ = Self::invoke_slot_op(
                        idx,
                        kernel::proc::abi::KRX_OP_EXIT,
                        core::ptr::null(),
                    );
                }
                Self::stop_pid(pid);
                if pid.0 != 0 {
                    crate::orchestrator::reap_pid_only(pid);
                }
            } else {
                #[cfg(feature = "filesystem")]
                crate::services::lang::reset_arena_cache();
            }
            let after = crate::data::arena::zone_a_used_bytes();
            if after >= used {
                return after;
            }
        }
    }

    /// Return slot indices ordered from highest to lowest priority.
    fn prio_order() -> [u8; MAX_BG_SLOTS] {
        let s = slots_ref();
        let mut ord = [0u8, 1, 2, 3];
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
    fn invoke_slot_fn(slot_idx: usize, fn_ptr: usize, op: u32, param: *const ()) -> u32 {
        let Some(s) = slots_ref().get(slot_idx) else {
            return 0xFFFF_FFFF;
        };
        if !s.active || fn_ptr == 0 {
            return 0xFFFF_FFFF;
        }
        let api =
            kernel::proc::abi::KrxApiTable::with_call(s.caps.raw(), super::syscall::kern_call);
        unsafe {
            let prev = *core::ptr::addr_of!(ACTIVE_BG_IDX);
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = slot_idx as u8;
            let res = super::native_runner::invoke_krx_native(
                fn_ptr,
                s.got_base,
                op,
                &raw const api,
                param,
            );
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = prev;
            res
        }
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
        Some(Self::invoke_slot_fn(idx, fn_ptr, op, param))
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
            if s.active && (s.wake_mask & mask) != 0 && Self::invoke_slot_op(i, op, param) != 0 && is_ev {
                return true;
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
            let (pid, reason) = {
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
                (s.pid, r)
            };
            let tick_ev = kernel::proc::abi::KrxEvent {
                kind: kernel::proc::abi::KRX_EV_TICK,
                key: 0,
                flags: reason,
                reserved: 0,
                payload: reason as u32,
            };
            let low_stack = kernel::sys::SystemDiagnostics::stack_margin_bytes() < 256;
            let res = if low_stack {
                0
            } else {
                Self::invoke_slot_op(
                    idx,
                    kernel::proc::abi::KRX_OP_EVENT,
                    &raw const tick_ev as *const (),
                )
            };
            if !low_stack && res == kernel::runtime::fault::KRX_FAULT_SENTINEL {
                if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
                    pcb.health.record_fault();
                }
                Self::stop_pid(pid);
            }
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

        // Slots 2 and 3 allow up to 4 concurrent compact driver/hook modules in Zone A.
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
                ZONE_A_MAX_BYTES - 640,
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
                        live[idx] = (true, pid.0, off as u16, aligned, prio);
                        alloc_ok += 1;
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
}
