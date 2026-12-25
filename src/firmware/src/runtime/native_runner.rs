//! Native & Demand-Paged ARM Thumb-1 Execution Engine (§6, §7, §11.2 / KRX-ABI 2.5.0).
//!
//! Unifies Class 0 (`Native` single-base PIC) and Class 1 (`Paged` demand-paged
//! fixed-window overlay cache with LR-thunking shadow return stack) in the
//! shared transient SRAM execution arena (`NATIVE_SLOT`), linked against the
//! modular capability VTables (`syscall`) and delta relocation engine (`apply_relocs`).

mod pager;
mod status_bar;

#[cfg(feature = "krx_paged")]
pub(crate) use pager::{invalidate_paged_cache, reset_way_tags};
#[cfg(feature = "krx_paged")]
pub use pager::{
    krx_call_paged, krx_call_vfp, krx_page_fault, krx_paged_hit_fast, krx_return_thunk,
};
pub(crate) use status_bar::{apply_slot_status_icons, decode_status_glyph};
pub use status_bar::{get_slot_status_bar, set_slot_status_bar};

use super::syscall::NATIVE_API_TABLE;
use ::abi::CapabilitySet;
use gfx::Canvas;
use kernel::app::{EventResult, ModalResult, StatusBarConfig};
use kernel::event::{Event, KeyState};
use kernel::proc::abi::*;
#[cfg(test)]
use kernel::proc::memory::{MemoryRegionDescriptor, RegionKind, region_flags};
#[cfg(feature = "krx_paged")]
use kernel::runtime::paged::{PageReturnFrame, ShadowReturnStack, StreamedWindowCache};
use kernel::runtime::reloc::apply_relocs;
use kernel::runtime::{KrxLaunchError, KrxProfile, SectionExecution};

pub const NATIVE_EXEC_BUFFER_WORDS: usize = crate::data::arena::TRANSIENT_ARENA_WORDS;
pub const PAGED_CACHE_MAX_BYTES: usize = 4096; // Up to 8 x 512B or 4 x 1024B streamed cache slots
pub const MICRO_DAEMON_ARENA_BYTES: usize = crate::data::arena::ZONE_A_MAX_BYTES;
pub const TRANSIENT_SCRATCH_OFFSET: usize = crate::data::arena::TRANSIENT_SCRATCH_OFFSET;
pub const INLINE_BMAP_CAP: usize = 8;

#[cfg(feature = "krx_paged")]
#[repr(C)]
pub(crate) struct PagedWindowState {
    pub(crate) cache: StreamedWindowCache<4>,
    pub(crate) shadow_stack: ShadowReturnStack<4, PageReturnFrame>,
}

#[repr(C, align(4))]
pub(crate) struct NativeExecSlot {
    // ── Hot 1-byte / 2-byte scalars (offset 0..16: 1-insn ldrb/ldrh) ────────
    pub(crate) pid: kernel::proc::Pid,
    pub(crate) is_loaded: bool,
    pub(crate) is_paged: bool,
    pub(crate) profile: KrxProfile,
    pub(crate) current_slot: u8,
    pub(crate) status_bar_has_custom: bool,
    pub(crate) inline_bmap_len: u8,
    pub(crate) current_page: u16,
    pub(crate) code_size: u16,
    pub(crate) pkg_ino: u16,
    /// Pinned Zone B starting offset in `TRANSIENT_ARENA` captured at load time (immune to Zone A drift).
    pub(crate) arena_off: u16,
    // ── Hot 4-byte / 8-byte scalars (offset 16..40: 1-insn ldr) ─────────────
    pub(crate) file_size: u32,
    pub(crate) entry_point: usize,
    pub(crate) got_base: u32,
    pub(crate) pending_start_arg: u32,
    pub(crate) caps: CapabilitySet,
    // ── Hot P1 paged window (kept ahead of cold arrays for Thumb-1 imm5 reach) ─
    #[cfg(feature = "krx_paged")]
    pub(crate) window: PagedWindowState,
    // ── Cold arrays & sub-structs at tail ───────────────────────────────────
    #[cfg(feature = "krx_paged")]
    pub(crate) inline_bmap: [kernel::runtime::BlockEntry; INLINE_BMAP_CAP],
    pub(crate) status_bar: kernel::proc::abi::KrxStatusBar,
}

impl NativeExecSlot {
    #[inline(never)]
    pub(crate) fn arena_base(&self) -> usize {
        crate::data::arena::arena_base_ptr() as usize + self.arena_off as usize
    }

    #[cfg(test)]
    pub(crate) fn query_region(&self, rk: RegionKind) -> Option<MemoryRegionDescriptor> {
        let zone_a_off = if self.is_loaded {
            self.arena_off as usize
        } else {
            crate::data::arena::zone_a_used_bytes()
        };
        let load_base = (crate::data::arena::arena_base_ptr() as usize + zone_a_off) as u32;
        let max_arena = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(zone_a_off) as u32;
        let code_size = self.code_size as u32;
        match rk {
            RegionKind::ImmutableCode => Some(MemoryRegionDescriptor::new(
                RegionKind::ImmutableCode,
                region_flags::READ | region_flags::EXEC,
                load_base,
                code_size,
            )),
            RegionKind::VirtualRam => {
                let limit_vma = load_base + max_arena;
                let ram_vma = if !self.is_paged && self.got_base > load_base {
                    self.got_base
                } else {
                    load_base + code_size
                };
                Some(MemoryRegionDescriptor::new(
                    RegionKind::VirtualRam,
                    region_flags::READ | region_flags::WRITE,
                    ram_vma,
                    limit_vma.saturating_sub(ram_vma),
                ))
            }
            _ => None,
        }
    }

    #[cfg(feature = "krx_paged")]
    pub(crate) fn window_mut(&mut self) -> Option<&mut PagedWindowState> {
        if self.is_loaded && self.is_paged {
            Some(&mut self.window)
        } else {
            None
        }
    }
}

pub fn init_native_slot() {
    unsafe {
        core::ptr::write_bytes(
            core::ptr::addr_of_mut!(NATIVE_SLOT) as *mut u8,
            0,
            core::mem::size_of::<NativeExecSlot>(),
        );
    }
}

#[unsafe(link_section = ".uninit")]
static mut NATIVE_SLOT: core::mem::MaybeUninit<NativeExecSlot> = core::mem::MaybeUninit::uninit();

#[inline(always)]
pub fn arena_base_ptr() -> *mut u8 {
    crate::data::arena::arena_base_ptr()
}

#[inline(always)]
pub fn transient_arena_bytes_mut() -> &'static mut [u8; NATIVE_EXEC_BUFFER_WORDS * 4] {
    crate::data::arena::transient_arena_bytes_mut()
}

#[inline(always)]
pub(crate) fn slot_ref() -> &'static NativeExecSlot {
    slot_mut()
}

#[inline(never)]
pub(crate) fn slot_mut() -> &'static mut NativeExecSlot {
    unsafe { (*core::ptr::addr_of_mut!(NATIVE_SLOT)).assume_init_mut() }
}

pub fn active_native_app_name() -> &'static str {
    if slot_ref().is_loaded {
        super::loader::dynamic_app_name()
    } else {
        ""
    }
}

pub fn active_native_caps() -> CapabilitySet {
    if let Some(bg) = super::background::BgManager::active_bg_slot() {
        return bg.caps;
    }
    let slot = slot_ref();
    if slot.is_loaded {
        slot.caps
    } else {
        CapabilitySet::ALL
    }
}

/// Shared instruction-pipeline barrier for Cortex-M0+ SRAM code modification (`DSB; ISB`).
#[inline(always)]
pub(crate) fn flush_instruction_pipeline() {
    #[cfg(target_arch = "arm")]
    {
        cortex_m::asm::dsb();
        cortex_m::asm::isb();
    }
}

pub(crate) fn apply_package_relocs_at(
    base_ptr: *mut u8,
    buffer_bytes: &[u8],
    payload_len: usize,
    exec: &SectionExecution,
    load_delta: u32,
) -> Result<(), KrxLaunchError> {
    if load_delta == 0 {
        return Ok(());
    }
    if exec.reloc_count > 0 && exec.reloc_offset > 0 {
        let r_off = exec.reloc_offset as usize;
        if r_off < payload_len {
            let res = unsafe {
                apply_relocs(
                    base_ptr,
                    r_off,
                    &buffer_bytes[r_off..payload_len],
                    load_delta,
                    exec.reloc_count,
                )
            };
            if res.is_err() {
                return Err(KrxLaunchError::RelocationFailed);
            }
        }
    }
    Ok(())
}

pub(crate) fn register_service_exports_at(
    load_base: u32,
    pid: kernel::proc::Pid,
    exports_body: Option<&[u8]>,
) {
    if let Some(body) = exports_body {
        for chunk in body.chunks_exact(kernel::runtime::ServiceExport::SIZE) {
            if let Some(export) = kernel::runtime::ServiceExport::parse(chunk) {
                super::syscall::service_registry_mut().register(
                    export.interface_id,
                    export.abi_version,
                    pid,
                    (load_base + export.vtable_offset) as usize,
                    export.is_pinned(),
                );
            }
        }
    }
}

pub use kernel::runtime::KrxAuxSections;

pub(crate) struct KrxBindArgs<'a> {
    pub base_off: usize,
    pub max_bytes: usize,
    pub payload_len: usize,
    pub payload_crc32: u32,
    pub link_base: u32,
    pub service_exports: Option<&'a [u8]>,
    pub pid: kernel::proc::Pid,
    pub is_paged: bool,
}

#[inline(never)]
pub(crate) fn bind_krx_payload_at(
    args: &KrxBindArgs<'_>,
    exec: &SectionExecution,
) -> Result<(usize, u32), KrxLaunchError> {
    if args.payload_len == 0 || (!args.is_paged && args.payload_len < (exec.payload_size as usize))
    {
        return Err(KrxLaunchError::TruncatedPackage);
    }
    let base_ptr = unsafe { arena_base_ptr().add(args.base_off) };
    let load_base = base_ptr as u32;
    let buffer_bytes = unsafe { core::slice::from_raw_parts_mut(base_ptr, args.max_bytes) };
    if !args.is_paged
        && args.payload_crc32 != 0
        && crypto::crc::CrcEngine::crc32(&buffer_bytes[..args.payload_len.min(args.max_bytes)])
            != args.payload_crc32
    {
        return Err(KrxLaunchError::CrcMismatch);
    }
    let load_delta = load_base.wrapping_sub(args.link_base);
    apply_package_relocs_at(base_ptr, buffer_bytes, args.payload_len, exec, load_delta)?;
    flush_instruction_pipeline();
    register_service_exports_at(load_base, args.pid, args.service_exports);
    let entry_thumb = (base_ptr as usize).wrapping_add(exec.entry_point as usize) | 1;
    let got_base = load_base.wrapping_add(exec.got_offset as u32);
    Ok((entry_thumb, got_base))
}

/// Active guest API table populated once at package load (avoids per-call stack temporaries).
static mut LIVE_API_TABLE: KrxApiTable = KrxApiTable::with_call(0, super::syscall::kern_call);

#[inline(always)]
pub(crate) fn set_live_api_caps(caps_raw: u32) {
    unsafe {
        LIVE_API_TABLE = KrxApiTable::with_call(caps_raw, super::syscall::kern_call);
    }
}

/// Invokes a Native or Paged Thumb-1 entry point with the guest GOT base register (r9) bound.
/// Validates Thumb alignment, arena memory bounds, and stack margin before branching.
/// Returns `0xFFFF_FFFF` on pre-flight validation failure.
#[inline(never)]
pub unsafe fn invoke_krx_native(
    entry_point: usize,
    got_base: u32,
    op: u32,
    api_table: *const KrxApiTable,
    param: *const (),
) -> u32 {
    let slot_start = arena_base_ptr() as usize;
    let slot_end = slot_start + (NATIVE_EXEC_BUFFER_WORDS * 4);

    // 1. Fast Thumb-1 mode bit and code bounds guard (prevent wild branches)
    let code_addr = entry_point & !1;
    if (entry_point & 1) == 0 || code_addr < slot_start || code_addr >= slot_end {
        return 0xFFFF_FFFF;
    }

    // 2. Fast stack margin guard (prevent Cortex-M0+ stack exhaustion before touching guard canary)
    if kernel::sys::SystemDiagnostics::stack_margin_bytes() < 256 {
        super::fault::raise_contract_fault(kernel::runtime::fault::Exception::Stack, op as u8, 0);
        return kernel::runtime::fault::KRX_FAULT_SENTINEL;
    }

    let effective_api = if core::ptr::eq(api_table, &raw const NATIVE_API_TABLE) {
        &raw const LIVE_API_TABLE
    } else {
        api_table
    };

    #[cfg(all(target_arch = "arm", not(test)))]
    {
        unsafe {
            super::fault::GUEST_GOT_BASE = got_base;
            super::fault::invoke_krx_trampoline(op, effective_api as *const (), param, entry_point)
        }
    }
    #[cfg(not(all(target_arch = "arm", not(test))))]
    {
        let _ = got_base;
        let entry: KrxNativeEntryFn = unsafe {
            let ptr = (entry_point & !1) as *const u8;
            if *ptr == 0x00 && *ptr.add(1) == 0x4b && *ptr.add(2) == 0x18 && *ptr.add(3) == 0x47 {
                let target_fn_ptr = core::ptr::read_unaligned(ptr.add(4) as *const usize);
                core::mem::transmute(target_fn_ptr)
            } else {
                core::mem::transmute(entry_point)
            }
        };
        unsafe { entry(op, effective_api, param) }
    }
}

#[inline(never)]
unsafe fn invoke_guest(op: u32, param: *const ()) -> u32 {
    let slot = slot_ref();
    if !slot.is_loaded || slot.entry_point == 0 {
        return 0xFFFF_FFFF;
    }
    unsafe {
        // Ensure any earlier host-side stack spike cannot leave a stale canary breach
        // that would falsely accuse an innocent KRX guest upon return.
        if !kernel::sys::SystemDiagnostics::is_stack_guard_intact() {
            kernel::sys::SystemDiagnostics::paint_stack();
        }
        let res = invoke_krx_native(
            slot.entry_point,
            slot.got_base,
            op,
            &raw const NATIVE_API_TABLE,
            param,
        );
        if !kernel::sys::SystemDiagnostics::is_stack_guard_intact() {
            kernel::sys::SystemDiagnostics::paint_stack();
            super::fault::raise_contract_fault(
                kernel::runtime::fault::Exception::Stack,
                op as u8,
                0,
            );
        }
        if res == kernel::runtime::fault::KRX_FAULT_SENTINEL || super::fault::has_pending_fault() {
            super::fault::finish_fault_cleanup();
            return 0xFFFF_FFFF;
        }
        res
    }
}

pub unsafe fn invoke_boot_start(param: usize) -> u32 {
    let slot = slot_ref();
    if !slot.is_loaded {
        return 0xFFFF_FFFF;
    }
    unsafe {
        invoke_krx_native(
            slot.entry_point,
            slot.got_base,
            KRX_OP_START,
            &raw const NATIVE_API_TABLE,
            param as *const (),
        )
    }
}

#[inline(always)]
pub fn set_pending_start_arg(arg: u32) {
    slot_mut().pending_start_arg = arg;
}

#[inline(always)]
fn take_pending_start_arg() -> u32 {
    let slot = slot_mut();
    let a = slot.pending_start_arg;
    slot.pending_start_arg = 0;
    a
}

#[inline(always)]
pub fn active_pkg_matches(path: &str) -> bool {
    slot_ref().is_loaded && super::fault::loaded_pkg_path().as_bytes() == path.as_bytes()
}

#[inline(always)]
pub fn active_pkg_path() -> &'static str {
    if slot_ref().is_loaded {
        super::fault::loaded_pkg_path()
    } else {
        ""
    }
}

pub fn dispatch_action(action_id: u16) -> EventResult {
    dispatch_krx_event(
        kernel::proc::abi::KRX_EV_IPC,
        0,
        kernel::proc::abi::KRX_IPC_ACTION_FLAG,
        action_id as u32,
    )
}

pub unsafe fn native_on_start() {
    let arg = take_pending_start_arg();
    let res = unsafe { invoke_guest(KRX_OP_START, arg as usize as *const ()) };
    if res == 0xFFFF_FFFF {
        slot_mut().is_loaded = false;
    } else if res == 0 && arg != 0 {
        super::syscall::service::post_shortcut(crate::apps::Shortcut::CloseApp);
    }
}

pub unsafe fn native_on_event(ev: &Event) -> EventResult {
    let (kind, key, flags, payload) = match ev {
        Event::Key { code, state } => {
            let s_val = match state {
                KeyState::Pressed => 0u32,
                KeyState::Released => 1u32,
                KeyState::Held => 2u32,
            };
            (KRX_EV_KEY, *code as u8, 0, s_val)
        }
        Event::Encoder(dir) => (KRX_EV_ENCODER, 0, 0, *dir as u32),
        Event::Tick => (KRX_EV_TICK, 0, 0, gfx::views::repeater::tick_dt_ms() as u32),
        Event::Bus(bus_ev) => (
            KRX_EV_BUS,
            bus_ev.event_id,
            (bus_ev.topic.0 & 0xFF) as u8,
            bus_ev.data,
        ),
        Event::Usb(usb_ev) => (KRX_EV_USB, *usb_ev as u8, 0, 0),
        Event::Charging(chg) => (KRX_EV_POWER, *chg as u8, 0, 0),
        Event::Sys(sys_ev) => (
            kernel::proc::abi::KRX_EV_IPC,
            sys_ev.target,
            sys_ev.command,
            sys_ev.arg as u32,
        ),
        Event::Char(ch) => (kernel::proc::abi::KRX_EV_CHAR, 0, 0, *ch as u32),
        _ => return EventResult::Ignored,
    };
    dispatch_krx_event(kind, key, flags, payload)
}

fn dispatch_krx_event(kind: u8, key: u8, flags: u8, payload: u32) -> EventResult {
    let krx_ev = KrxEvent {
        kind,
        key,
        flags,
        reserved: 0,
        payload,
    };
    let res = unsafe { invoke_guest(KRX_OP_EVENT, &krx_ev as *const _ as *const ()) };
    if res != 0 && res != 0xFFFF_FFFF {
        EventResult::Consumed
    } else {
        EventResult::Ignored
    }
}

pub unsafe fn native_on_modal_result(r: &ModalResult<'_>) -> EventResult {
    let (tag, flags, payload) = match r {
        ModalResult::Dismissed(tag) => (*tag, kernel::proc::abi::MODAL_RESULT_DISMISSED, 0),
        ModalResult::Confirmed(tag) => (*tag, kernel::proc::abi::MODAL_RESULT_CONFIRMED, 0),
        ModalResult::TextInputDone { tag, .. } => {
            (*tag, kernel::proc::abi::MODAL_RESULT_CANCELED, 0)
        }
        ModalResult::SheetSelected { tag, index } => (
            *tag,
            kernel::proc::abi::MODAL_RESULT_SHEET_SELECTED,
            *index as u32,
        ),
        ModalResult::Canceled(tag) => (*tag, kernel::proc::abi::MODAL_RESULT_CANCELED, 0),
    };
    dispatch_krx_event(kernel::proc::abi::KRX_EV_MODAL, tag, flags, payload)
}

pub unsafe fn native_on_render(_canvas: &mut Canvas, status_bar: &mut StatusBarConfig<'_>) {
    unsafe { invoke_guest(KRX_OP_RENDER, core::ptr::null()) };
    status_bar::apply_slot_status_bar(slot_ref(), status_bar);
}

pub(crate) fn teardown_slot_and_hw(pid: kernel::proc::Pid, persist_tray: bool) {
    crate::audio_capture_mut().stop_capture();
    crate::runtime::syscall::audio::stop_all_dma_streams();
    #[cfg(feature = "usb")]
    if let Some(usb) = crate::hardware::active_usb_driver_mut() {
        usb.ext_ctl(::abi::sub::io_serial::USB_ATTACH as usize, 0, 0);
    }
    let cfg = crate::master_config();
    cfg.release_controls();
    if pid.0 != 0 {
        super::syscall::ipc_channel_mut().purge_pid(pid.0);
        super::syscall::service_registry_mut().unbind_provider(pid);
        if !persist_tray {
            crate::orchestrator::status_tray_mut().clear_icon(pid);
        }
        #[cfg(not(test))]
        crate::services::radio_mut().revoke_actor(kernel::service::radio::Actor::Proc(pid.0));
    }
    #[cfg(not(test))]
    {
        let radio = crate::services::radio_mut();
        if radio.is_tx() {
            radio.request_tx_stop();
        }
    }
    init_native_slot();
    #[cfg(feature = "krx_paged")]
    reset_way_tags(0, 512);
    set_live_api_caps(0);
    #[cfg(feature = "filesystem")]
    crate::services::lang::unbind_app();
    super::fault::clear_loaded_pkg();
}

pub(crate) unsafe fn native_on_exit_inner(resume_bg: bool) {
    let slot = slot_mut();
    let pid = slot.pid;
    if slot.is_loaded && slot.entry_point != 0 {
        unsafe { invoke_guest(KRX_OP_EXIT, core::ptr::null()) };
    }
    let persist_tray = slot.status_bar_has_custom
        && (slot.status_bar.custom_flags & kernel::proc::abi::KRX_CUSTOM_TRAY_PERSIST) != 0;
    teardown_slot_and_hw(pid, persist_tray);
    #[cfg(feature = "filesystem")]
    if resume_bg {
        super::loader::resume_suspended_daemons();
    }
    #[cfg(not(feature = "filesystem"))]
    let _ = resume_bg;
}

pub unsafe fn native_on_exit() {
    unsafe { native_on_exit_inner(true) };
}

/// Safely tear down the active native slot after its backing `/apps/*.pkg` file
/// was overwritten or deleted, WITHOUT executing guest `KRX_OP_EXIT` (which could
/// fault against stale/replaced flash extents).
#[cfg_attr(test, allow(dead_code))]
pub(crate) unsafe fn force_teardown_stale_slot() {
    let slot = slot_mut();
    let pid = slot.pid;
    slot.is_loaded = false;
    slot.entry_point = 0;
    #[cfg(feature = "krx_paged")]
    pager::invalidate_paged_cache();
    teardown_slot_and_hw(pid, false);
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::proc::memory::MemoryMapLayout;

    #[test]
    fn query_region_matches_memory_map_layout_for_native_and_p0() {
        let _bg_guard = super::super::background::tests::BgTestGuard::lock();
        let overlay_size = 1024u32;

        for (profile, is_paged, code_size, got_off) in [
            (KrxProfile::N1NativePic, false, 1200u16, 1200u32),
            (KrxProfile::N1NativePic, false, 900u16, 0u32),
            (KrxProfile::P1TransparentPaged, true, 4096u16, 0u32),
        ] {
            super::super::background::BgManager::reset();
            let load_base = crate::data::arena::zone_b_base_ptr() as u32;
            let max_arena = crate::data::arena::TRANSIENT_ARENA_BYTES
                .saturating_sub(crate::data::arena::zone_a_used_bytes())
                as u32;
            let overlay_vma = load_base + max_arena - overlay_size;
            init_native_slot();
            let slot = slot_mut();
            slot.profile = profile;
            slot.is_paged = is_paged;
            slot.code_size = code_size;
            slot.got_base = load_base.wrapping_add(got_off);

            let code_limit = max_arena;
            let ram_vma = if !is_paged && got_off > 0 {
                slot.got_base
            } else {
                load_base + code_size as u32
            };
            let ram_size = (load_base + code_limit).saturating_sub(ram_vma);
            let mut layout = MemoryMapLayout::<4>::new();
            layout.init_regions(
                load_base,
                code_size as u32,
                overlay_vma,
                0,
                ram_vma,
                ram_size,
            );

            for rk in [
                RegionKind::ImmutableCode,
                RegionKind::OverlayWindow,
                RegionKind::VirtualRam,
                RegionKind::PersistentState,
                RegionKind::IoBuffer,
            ] {
                assert_eq!(
                    slot.query_region(rk),
                    layout.find_region_by_kind(rk).copied(),
                    "mismatch for profile={profile:?} rk={rk:?}"
                );
            }
        }
    }
}
