//! Cooperative Zone A Priority Scheduler, Fault Containment, and Hook/Overlay Dispatch.

#[cfg(test)]
use super::BgSlot;
use super::{ACTIVE_BG_IDX, BgManager, MAX_BG_SLOTS, slots_mut, slots_ref};
use kernel::proc::Pid;
use kernel::sched::Priority;

impl BgManager {
    /// Return slot indices ordered from highest to lowest priority.
    pub(super) fn prio_order() -> [u8; MAX_BG_SLOTS] {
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
        super::super::fault::consume_bg_fault(pid);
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
        let api = kernel::proc::abi::KrxApiTable::with_call(
            s.caps.raw(),
            super::super::syscall::kern_call,
        );
        let res = unsafe {
            let prev = *core::ptr::addr_of!(ACTIVE_BG_IDX);
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = slot_idx as u8;
            let r = super::super::native_runner::invoke_krx_native(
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
        let mask = if is_ev {
            ::abi::sub::wake::OVERLAY_KEY
        } else {
            ::abi::sub::wake::OVERLAY
        };
        let kev = kernel::proc::abi::KrxEvent {
            kind: kernel::proc::abi::KRX_EV_KEY,
            key,
            flags: 0,
            reserved: 0,
            payload: state as u32,
        };
        let param = if is_ev {
            &raw const kev as *const ()
        } else {
            core::ptr::null()
        };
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
