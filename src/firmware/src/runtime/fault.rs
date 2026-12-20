//! Contained KRX Application Exception Capture, Unwind Landing, and Firmware Dialog.
//!
//! When a KRX application triggers a `HardFault` or a runtime contract violation
//! (`Denied`, `BadPtr`, `BadArg`, `UnleasedBus`, `NoOp`, `Stack`), the fault is
//! contained without rebooting the radio:
//! 1. RF TX is immediately quenched (`bk4829_fault_quench`).
//! 2. The stacked exception frame PC is rewritten to `krx_fault_landing`, which
//!    restores the saved host stack/registers and returns `KRX_FAULT_SENTINEL`.
//! 3. `finish_fault_cleanup` revokes all leases, VFO locks, services, IPC, and
//!    opens the firmware Exception Dialog (`[Retry] [Close]`).

#[cfg(all(target_arch = "arm", not(test)))]
use kernel::runtime::fault::KRX_FAULT_SENTINEL;
use kernel::runtime::fault::{AppFault, Exception};

/// Non-zero while executing inside a KRX guest invocation (`invoke_krx_trampoline`).
#[unsafe(no_mangle)]
pub static mut GUEST_IN_FLIGHT: u8 = 0;

/// Saved host MSP stack inside `invoke_krx_trampoline` (depth 0 = outer guest, depth 1 = nested
/// Zone A hook invoked from a Zone B syscall) so a faulting service unwinds only its own frame.
#[unsafe(no_mangle)]
pub static mut FAULT_HOST_SP: [u32; 2] = [0; 2];

/// Guest GOT base (`r9`) passed to `invoke_krx_trampoline`.
#[unsafe(no_mangle)]
pub static mut GUEST_GOT_BASE: u32 = 0;

#[repr(C)]
struct FaultState {
    active: AppFault,
    loaded_pid: u8,
    fault_pkg: utils::format::InlineStr<31>,
    loaded_pkg: utils::format::InlineStr<31>,
}

/// Consolidated `.bss` fault & recovery identity (far below `_stack_end` so a stack overflow
/// that clobbers `NATIVE_SLOT` cannot lose recovery identity; single base pointer on Thumb-1).
static mut FAULT_STATE: FaultState = FaultState {
    active: AppFault::NONE,
    loaded_pid: 0,
    fault_pkg: utils::format::InlineStr::new(),
    loaded_pkg: utils::format::InlineStr::new(),
};

#[inline(always)]
fn fault_state_mut() -> &'static mut FaultState {
    unsafe { &mut *core::ptr::addr_of_mut!(FAULT_STATE) }
}

fn current_fault_pid(st: &FaultState) -> kernel::proc::Pid {
    if let Some(bg) = super::background::BgManager::active_bg_slot() {
        return bg.pid;
    }
    if st.loaded_pid != 0 {
        kernel::proc::Pid(st.loaded_pid)
    } else {
        super::native_runner::slot_ref().pid
    }
}

/// Snapshot package path and PID when a KRX package loads into `NATIVE_SLOT`.
#[inline(never)]
pub fn note_loaded_pkg(pid: kernel::proc::Pid, path: &str) {
    let st = fault_state_mut();
    st.loaded_pkg.set(path);
    st.loaded_pid = pid.0;
}

/// Clear loaded package metadata on clean guest unload.
#[inline(always)]
pub fn clear_loaded_pkg() {
    let st = fault_state_mut();
    st.loaded_pkg.clear();
    st.loaded_pid = 0;
}

/// Active loaded foreground package path (stored in `.bss`, immune to `.uninit` stack overflow).
#[inline(always)]
pub fn loaded_pkg_path() -> &'static str {
    let st = fault_state_mut();
    let len = st.loaded_pkg.len as usize;
    if len == 0 || len > st.loaded_pkg.buf.len() {
        return "";
    }
    let bytes = unsafe { core::slice::from_raw_parts(st.loaded_pkg.buf.as_ptr(), len) };
    utils::format::ascii_str(bytes).unwrap_or("")
}

/// Returns true when executing in Thread mode inside a fault-guarded KRX guest trampoline.
#[cfg(all(target_arch = "arm", not(test)))]
#[inline(always)]
pub fn can_contain_guest_in_thread() -> bool {
    let ipsr: u32;
    unsafe {
        core::arch::asm!("mrs {}, IPSR", out(reg) ipsr, options(nomem, nostack));
        let depth = GUEST_IN_FLIGHT;
        (ipsr & 0x3F) == 0
            && depth != 0
            && FAULT_HOST_SP[(depth.saturating_sub(1) as usize).min(1)] != 0
    }
}

/// Immediately contain a synchronous guest fault or stack exhaustion in Thread mode
/// by unwinding straight back to `krx_fault_landing` without disabling USBD or rebooting.
#[cfg(all(target_arch = "arm", not(test)))]
#[inline(never)]
pub unsafe fn unwind_guest_fault(kind: Exception, op: u8) -> ! {
    let target_sp = unsafe {
        cortex_m::interrupt::disable();
        let next_depth = GUEST_IN_FLIGHT.saturating_sub(1);
        GUEST_IN_FLIGHT = next_depth;
        FAULT_HOST_SP[(next_depth as usize).min(1)]
    };
    <bsp::BspSafety as bsp::BoardSafety>::emergency_tx_off(&mut bsp::BspSafety);
    let st = fault_state_mut();
    st.active = AppFault {
        pid: current_fault_pid(st),
        kind,
        op,
        _pad: 0,
        pc_off: 0,
        _pad2: 0,
        addr: 0,
    };
    // Rewind MSP to the faulting frame's saved host SP first so `paint_stack` paints safely below it.
    unsafe {
        core::arch::asm!(
            "mov sp, r0",
            "bl {paint}",
            "bl {landing}",
            in("r0") target_sp,
            paint = sym kernel::sys::SystemDiagnostics::paint_stack,
            landing = sym krx_fault_landing,
            options(noreturn)
        );
    }
}

/// Record a synchronous runtime contract violation (e.g. capability denied, bad pointer).
#[inline(never)]
pub fn raise_contract_fault(kind: Exception, op: u8, addr: u32) {
    let st = fault_state_mut();
    st.active = AppFault {
        pid: current_fault_pid(st),
        kind,
        op,
        _pad: 0,
        pc_off: 0,
        _pad2: 0,
        addr,
    };
}

/// Consume a pending fault attributed to a Zone A background slot so it never leaks into
/// an innocent Zone B foreground app on its next tick.
#[inline(never)]
pub fn consume_bg_fault(pid: kernel::proc::Pid) {
    let st = fault_state_mut();
    if st.active.is_active() && (st.active.pid == pid || pid.0 == 0) {
        st.active = AppFault::NONE;
    }
}

/// Returns true if an unconsumed app fault is pending.
#[inline(always)]
pub fn has_pending_fault() -> bool {
    fault_state_mut().active.is_active()
}

/// Returns the saved package path for the last faulted app, if any.
pub fn fault_pkg_path() -> Option<&'static str> {
    let pkg = &fault_state_mut().fault_pkg;
    (!pkg.is_empty()).then_some(pkg.as_str())
}

/// Clears the saved fault package path after handling `[Retry]` or `[Close]`.
pub fn clear_fault_pkg() {
    fault_state_mut().fault_pkg.clear();
}

/// Called from `HardFault` (Handler mode, interrupts masked) when `GUEST_IN_FLIGHT != 0`.
///
/// Quenches RF TX, records `AppFault`, rewrites the stacked exception frame `PC` to
/// `krx_fault_landing`, and returns `1` so `HardFault` executes `bx lr` straight into
/// Thread mode recovery. Returns `0` if the exception frame pointer is outside SRAM.
#[cfg(all(target_arch = "arm", not(test)))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn try_contain_app_fault(frame: *mut u32, is_stack_ovf: u32) -> u32 {
    unsafe {
        GUEST_IN_FLIGHT = GUEST_IN_FLIGHT.saturating_sub(1);
    }
    <bsp::BspSafety as bsp::BoardSafety>::emergency_tx_off(&mut bsp::BspSafety);

    let sp = frame as u32;
    if sp < 0x2000_0000 || sp > (0x2000_4000 - 32) || (sp & 3) != 0 {
        return 0;
    }

    let (kind, fault_pc) = if is_stack_ovf != 0 {
        kernel::sys::SystemDiagnostics::paint_stack();
        (Exception::Stack, 0u32)
    } else {
        (Exception::Fault, unsafe { *frame.add(6) })
    };
    let arena_base = crate::data::arena::arena_base_ptr() as u32;
    let st = fault_state_mut();
    st.active = AppFault {
        pid: current_fault_pid(st),
        kind,
        op: 0,
        _pad: 0,
        pc_off: if fault_pc != 0 {
            fault_pc.wrapping_sub(arena_base) as u16
        } else {
            0
        },
        _pad2: 0,
        addr: fault_pc,
    };
    unsafe {
        // Rewrite stacked PC (Thumb bit cleared per ARMv6-M exception return) & clean xPSR.
        *frame.add(6) = (krx_fault_landing as *const () as usize as u32) & !1;
        *frame.add(7) = 0x0100_0000;
    }
    1
}

/// ARMv6-M Thread-mode unwind landing pad entered via `HardFault` exception return.
/// Restores the faulting nesting level's host `sp` and callee-saved registers `r4..r11`,
/// re-enables IRQs, and returns `KRX_FAULT_SENTINEL` from `invoke_krx_trampoline`.
#[cfg(all(target_arch = "arm", not(test)))]
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn krx_fault_landing() -> ! {
    core::arch::naked_asm!(
        "ldr r5, ={in_flight}",
        "ldrb r4, [r5]",
        "cmp r4, #1",
        "bls 4f",
        "movs r4, #1",
        "4:",
        "lsls r4, r4, #2",
        "ldr r5, ={host_sp}",
        "ldr r4, [r5, r4]",
        "mov sp, r4",
        "ldr r0, ={sentinel}",
        "cpsie i",
        "pop {{r4-r7}}",
        "mov r8, r4",
        "mov r9, r5",
        "mov r10, r6",
        "mov r11, r7",
        "pop {{r4-r7, pc}}",
        in_flight = sym GUEST_IN_FLIGHT,
        host_sp = sym FAULT_HOST_SP,
        sentinel = const KRX_FAULT_SENTINEL,
    );
}

/// ARMv6-M fault-guarded trampoline for invoking a KRX native entry point.
/// Saves host `r4..r11`, `lr`, and per-level `sp` (`depth 0..=1`) so any `HardFault`
/// inside a nested Zone A service unwinds only that service without harming Zone B.
#[cfg(all(target_arch = "arm", not(test)))]
#[unsafe(naked)]
pub unsafe extern "C" fn invoke_krx_trampoline(
    op: u32,
    api_table: *const (),
    param: *const (),
    entry_point: usize,
) -> u32 {
    core::arch::naked_asm!(
        "push {{r4-r7, lr}}",
        "mov r4, r8",
        "mov r5, r9",
        "mov r6, r10",
        "mov r7, r11",
        "push {{r4-r7}}",
        "ldr r5, ={in_flight}",
        "ldrb r4, [r5]",
        "cmp r4, #2",
        "bhs 2f",
        "lsls r6, r4, #2",
        "ldr r7, ={host_sp}",
        "adds r7, r7, r6",
        "mov r6, sp",
        "str r6, [r7]",
        "2:",
        "adds r4, #1",
        "strb r4, [r5]",
        "ldr r5, ={guest_got}",
        "ldr r4, [r5]",
        "mov r9, r4",
        "blx r3",
        "ldr r5, ={in_flight}",
        "ldrb r4, [r5]",
        "cmp r4, #0",
        "beq 3f",
        "subs r4, #1",
        "strb r4, [r5]",
        "3:",
        "pop {{r4-r7}}",
        "mov r8, r4",
        "mov r9, r5",
        "mov r10, r6",
        "mov r11, r7",
        "pop {{r4-r7, pc}}",
        host_sp = sym FAULT_HOST_SP,
        in_flight = sym GUEST_IN_FLIGHT,
        guest_got = sym GUEST_GOT_BASE,
    );
}

#[inline(never)]
fn show_fault_dialog(fault: &AppFault, app_name: &str) {
    // Format into idle `KERNEL_IO_SCRATCH` instead of a 96 B stack buffer so stack-overflow
    // containment never risks a secondary stack overrun while presenting the fault modal.
    let msg_buf = unsafe { &mut *(crate::services::staging_buf().as_mut_ptr() as *mut [u8; 96]) };
    let msg = fault.format_message(app_name, msg_buf);
    #[cfg(not(test))]
    crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Error);
    crate::orchestrator::compositor::active_modal_mut().show_confirm(
        crate::orchestrator::TAG_FAULT_CONFIRM,
        fault.kind.dialog_title(),
        msg,
        "Retry",
        "Close",
    );
    crate::orchestrator::sink_modal_keys();
}

/// Complete post-fault containment in normal Thread mode: quench RF, revoke all resources
/// held by the faulted process, unload the slot, and open the firmware Exception Dialog.
#[inline(never)]
pub fn finish_fault_cleanup() {
    let st = fault_state_mut();
    let fault = st.active;
    st.active = AppFault::NONE;
    if !fault.is_active() {
        return;
    }

    let pid = if fault.pid.0 != 0 {
        fault.pid
    } else {
        current_fault_pid(st)
    };
    let app_name = super::native_runner::active_native_app_name();

    // `.bss` load-time path snapshot is immune to stack overflow into `.uninit` (`NATIVE_SLOT`).
    if !st.loaded_pkg.is_empty() {
        st.fault_pkg = st.loaded_pkg;
    }
    clear_loaded_pkg();

    // 1. Hardware safety & slot teardown (shared with normal exit) + PCB/lease reap.
    // Runs before formatting the 96 B dialog buffer so `reconcile()` never stacks under `msg_buf`.
    if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
        pcb.health.record_fault();
    }
    let _ = crate::orchestrator::reap_pid_resources(pid.0);
    #[cfg(feature = "app_hibernation")]
    {
        let ino = super::native_runner::slot_ref().pkg_ino;
        if ino != 0 {
            super::swap::AppSwapManager::purge_swap(
                (ino as usize) & 0x7F,
                Some(crate::services::storage_mut()),
            );
        }
    }
    super::native_runner::teardown_slot_and_hw(pid, false);
    #[cfg(feature = "filesystem")]
    super::loader::resume_suspended_daemons();
    #[cfg(not(test))]
    crate::system_canvas().clear();

    // 2. Present firmware Exception Dialog ([Retry] / [Close]) with clear category title.
    show_fault_dialog(&fault, app_name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_pkg_snapshot_in_bss_survives_native_slot_corruption() {
        super::super::native_runner::init_native_slot();
        note_loaded_pkg(kernel::proc::Pid(7), "/apps/settings.pkg");
        assert_eq!(loaded_pkg_path(), "/apps/settings.pkg");

        // `.bss` load-time snapshot stays intact far below `_stack_end`.
        let st = fault_state_mut();
        assert_eq!(st.loaded_pid, 7);
        assert_eq!(st.loaded_pkg.as_str(), "/apps/settings.pkg");
        clear_loaded_pkg();
        assert_eq!(loaded_pkg_path(), "");
        super::super::native_runner::init_native_slot();
    }
}
