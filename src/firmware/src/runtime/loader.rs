//! KRX Application Package Loader & Binder (KRX-ABI 2.5.0 Appendix C).
//!
//! Provides end-to-end binary package verification, capability token checks,
//! `CapImports` GOT binding, `BlockMap` paged configuration, process table
//! registration, and execution class dispatch for installable packages.

use crate::apps::registry::{AppRegistry, DynamicAppRecord};
use kernel::app::AppMetadata;
use kernel::runtime::KrxClass;
use utils::format::InlineStr;

pub use kernel::runtime::KrxLaunchError;

static mut DYNAMIC_APP_NAME: InlineStr<19> = InlineStr::new();

pub(crate) fn dynamic_app_name() -> &'static str {
    unsafe { (&*core::ptr::addr_of!(DYNAMIC_APP_NAME)).as_str() }
}

fn store_dynamic_app_name(name: &str) -> &'static str {
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(DYNAMIC_APP_NAME);
        slot.set(name);
        slot.as_str()
    }
}

enum LoadedSlot {
    Foreground(::abi::CapabilitySet, &'static str, Option<(u16, u16)>),
    Background(usize),
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn resolve_initial_paged_entry(pending: Option<(u16, u16)>) -> Result<(), KrxLaunchError> {
    if let Some((init_page, init_off)) = pending {
        let resolved = super::native_runner::krx_page_fault(init_page, init_off);
        if resolved == 0 {
            let pid = super::native_runner::slot_ref().pid;
            super::native_runner::slot_mut().is_loaded = false;
            return Err(reap_err(pid, KrxLaunchError::InvalidEntryPoint));
        }
        super::native_runner::slot_mut().entry_point = resolved;
    }
    Ok(())
}

fn reap_err(pid: kernel::proc::Pid, err: KrxLaunchError) -> KrxLaunchError {
    crate::orchestrator::reap_pid_only(pid);
    err
}

#[inline(never)]
fn validate_krx_layout<'a>(
    summary: &'a kernel::runtime::KrxSummary<'_>,
    flags: u8, // bit 0 = enforce_caps, bit 1 = is_bg, bit 2 = user_priv_granted
    zone_a_off: usize,
    device_seal_key: Option<&[u8; 16]>,
) -> Result<
    (
        &'a kernel::runtime::SectionExecution,
        kernel::runtime::KrxProfile,
    ),
    KrxLaunchError,
> {
    use super::background::ZONE_A_MAX_BYTES;
    let enforce_caps = (flags & 1) != 0;
    let is_bg = (flags & 2) != 0;
    let user_priv_granted = (flags & 4) != 0;
    let exec_class = summary
        .preamble
        .execution_class()
        .ok_or(KrxLaunchError::UnsupportedProfile)?;
    if summary.abi != ::abi::VERSION {
        return Err(KrxLaunchError::ImportBindingFailed);
    }
    let required_caps = summary.caps;
    let granted = crate::services::system_caps();
    if enforce_caps && !granted.contains_all(required_caps) {
        return Err(KrxLaunchError::CapabilityDenied(None));
    }
    let exec = summary.exec().ok_or(KrxLaunchError::MissingExecution)?;
    // Explicitly reject deprecated P0 LeafOverlay profile (0x11) so stale images cannot be
    // silently misclassified as P1 transparent paging.
    if exec.reserved[0] == 0x11 {
        return Err(KrxLaunchError::UnsupportedProfile);
    }
    let priv_needed = required_caps.raw() & kernel::runtime::PRIVILEGED_CAP_MASK;
    if enforce_caps
        && !user_priv_granted
        && priv_needed != 0
        && !device_seal_key
            .is_some_and(|k| kernel::runtime::KrxSeal::verify_summary_with_key(summary, exec, k))
    {
        return Err(KrxLaunchError::CapabilityDenied(None));
    }
    if enforce_caps
        && kernel::sys::SystemDiagnostics::stack_margin_bytes()
            < (exec.min_stack_bytes as usize).min(96).saturating_add(32)
    {
        return Err(KrxLaunchError::InsufficientStack);
    }
    let profile = summary.profile(exec);
    let is_paged = matches!(exec_class, KrxClass::Paged);
    let is_p1 = profile == kernel::runtime::KrxProfile::P1TransparentPaged;
    #[cfg(not(feature = "krx_paged"))]
    if is_p1 {
        return Err(KrxLaunchError::UnsupportedProfile);
    }
    if is_bg && is_paged {
        return Err(KrxLaunchError::UnsupportedProfile);
    }
    let arena_cap = if is_bg {
        ZONE_A_MAX_BYTES
    } else {
        crate::data::arena::TRANSIENT_ARENA_BYTES
    };
    let avail = arena_cap.saturating_sub(zone_a_off);
    let load_base = (unsafe { super::native_runner::arena_base_ptr().add(zone_a_off) }) as u32;
    if profile == kernel::runtime::KrxProfile::N0NativeFixed
        && summary.preamble.link_base != load_base
    {
        return Err(KrxLaunchError::RelocationFailed);
    }
    if !is_bg && !exec.can_execute(avail, 64) {
        return Err(KrxLaunchError::InsufficientRam);
    }
    if is_p1 {
        let cache_base = if exec.got_offset > 0 {
            ((exec.got_offset as usize) + 7) & !7
        } else {
            0
        };
        let min_way = if exec.page_size > 0 {
            exec.page_size as usize
        } else {
            512
        };
        if cache_base.saturating_add(min_way) > avail {
            return Err(KrxLaunchError::InsufficientRam);
        }
    }
    let pay_sz = exec.payload_size as usize;
    let max_pay = if is_p1 {
        kernel::runtime::MAX_STREAMED_IMAGE_BYTES as usize
    } else {
        avail
    };
    if pay_sz > max_pay {
        return Err(KrxLaunchError::PayloadTooLarge);
    }
    if (exec.got_offset & 3) != 0 || (!is_p1 && (exec.got_offset as usize) >= avail) {
        return Err(KrxLaunchError::ImportBindingFailed);
    }
    let entry_limit = if is_p1 {
        exec.payload_size.max(2)
    } else if exec.got_offset > 0 {
        (exec.got_offset as u32).min(avail as u32)
    } else {
        exec.payload_size.min(avail as u32)
    };
    if (is_p1 || exec.payload_size > 0) && (exec.entry_point & !1) >= entry_limit {
        return Err(KrxLaunchError::InvalidEntryPoint);
    }
    Ok((exec, profile))
}

#[inline(never)]
fn activate_bg_slot(
    bg_slot_idx: usize,
    dst_cap: usize,
    entry_thumb: usize,
    got_base: u32,
    pid: kernel::proc::Pid,
    start_arg: u32,
) -> Result<LoadedSlot, KrxLaunchError> {
    use super::background::BgManager;
    BgManager::activate(bg_slot_idx, entry_thumb, got_base);
    #[cfg(feature = "app_hibernation")]
    BgManager::restore_slot_tail(bg_slot_idx);
    if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
        pcb.mem_bytes = dst_cap as u16;
        pcb.set_state(kernel::proc::ProcState::ServiceIdle);
    }
    let rc = BgManager::invoke_slot_op(
        bg_slot_idx,
        kernel::proc::abi::KRX_OP_START,
        start_arg as usize as *const (),
    );
    if rc == 0xFFFF_FFFF || rc == kernel::runtime::fault::KRX_FAULT_SENTINEL {
        return Err(KrxLaunchError::ExecutionFailed);
    }
    Ok(LoadedSlot::Background(bg_slot_idx))
}

#[cfg(feature = "filesystem")]
#[inline(never)]
fn read_app_cap_grant(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
) -> Option<u32> {
    let mut cpath = [0u8; 32];
    let cstr = crate::runtime::syscall::storage::app_pref_path_into(
        crate::apps::launcher::catalog::extract_filename(path),
        b".cap",
        &mut cpath,
    );
    let mut mbuf = [0u8; 4];
    if storage.read_file_at(cstr, 0, &mut mbuf) == Ok(4) {
        Some(u32::from_le_bytes(mbuf))
    } else {
        None
    }
}

#[inline(never)]
fn validate_with_seal<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    summary: &'a kernel::runtime::KrxSummary<'a>,
    vflags: u8,
    zone_a_off: usize,
    need_seal: bool,
) -> Result<(&'a kernel::runtime::SectionExecution, kernel::runtime::KrxProfile), KrxLaunchError> {
    let device_seal_key = if need_seal {
        Some(crate::security::derive_device_domain_key(
            Some(storage),
            b"KERN-KRX-DEVSEAL",
        ))
    } else {
        None
    };
    validate_krx_layout(summary, vflags, zone_a_off, device_seal_key.as_ref())
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn setup_paged_slot(
    summary: &kernel::runtime::KrxSummary<'_>,
    exec: &kernel::runtime::SectionExecution,
    hdr_base: usize,
    header_len: usize,
    payload_read: usize,
    max_arena: usize,
) -> Result<Option<(u16, u16)>, KrxLaunchError> {
    let slot = super::native_runner::slot_mut();
    let pay_size = if exec.payload_size > 0 {
        exec.payload_size
    } else {
        payload_read as u32
    };
    let cache_base_off = if exec.got_offset > 0 {
        (exec.got_offset + 7) & !7
    } else {
        0
    };
    if (cache_base_off as usize) >= max_arena {
        return Err(KrxLaunchError::InsufficientRam);
    }
    let avail_cache = max_arena
        .saturating_sub(cache_base_off as usize)
        .min(super::native_runner::PAGED_CACHE_MAX_BYTES);
    let (bmap_off, bmap_cnt) = summary.aux.block_map.map_or((0, 0), |map| {
        let cnt = map.len() / kernel::runtime::BlockEntry::SIZE;
        let cached = cnt.min(super::native_runner::INLINE_BMAP_CAP);
        for i in 0..cached {
            if let Some(e) =
                kernel::runtime::BlockEntry::parse(&map[i * kernel::runtime::BlockEntry::SIZE..])
            {
                slot.inline_bmap[i] = e;
            }
        }
        slot.inline_bmap_len = cached as u8;
        (
            (map.as_ptr() as usize).saturating_sub(hdr_base) as u32,
            cnt as u16,
        )
    });
    let arena_base = slot.arena_base();
    let win = &mut slot.window;
    win.shadow_stack.clear();
    win.cache.configure(
        exec.page_size,
        exec.cache_blocks,
        avail_cache,
        cache_base_off,
        exec.rt_pin_mask,
        header_len as u32 + cache_base_off as u32,
        pay_size.saturating_sub(cache_base_off as u32),
        bmap_off,
        bmap_cnt,
    );
    if win.cache.active_slots == 0 {
        return Err(KrxLaunchError::InsufficientRam);
    }
    let page_size = win.cache.page_size();
    super::native_runner::reset_way_tags(arena_base + cache_base_off as usize, page_size);
    let pending = if win.cache.page_count > 0 && (exec.entry_point & !1) >= cache_base_off as u32 {
        let rel_ep = (exec.entry_point & !1) - cache_base_off as u32;
        let init_page = (rel_ep >> win.cache.page_shift) as u16;
        let init_off = (rel_ep & ((1u32 << win.cache.page_shift) - 1)) as u16;
        Some((init_page, init_off))
    } else {
        None
    };
    Ok(pending)
}

#[inline(never)]
fn validate_and_reclaim<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    summary: &'a kernel::runtime::KrxSummary<'a>,
    enforce_caps: bool,
    is_bg: bool,
) -> Result<
    (
        &'a kernel::runtime::SectionExecution,
        kernel::runtime::KrxProfile,
        usize,
        ::abi::CapabilitySet,
    ),
    KrxLaunchError,
> {
    use super::background::BgManager;
    let mut zone_a_off = crate::data::arena::zone_a_used_bytes();
    let mut user_grant = 0u32;
    let mut cap_mask = u32::MAX;
    #[cfg(feature = "filesystem")]
    if enforce_caps && let Some(g) = read_app_cap_grant(storage, path) {
        user_grant = g;
        cap_mask = g;
    }
    let priv_missing = (summary.caps.raw() & kernel::runtime::PRIVILEGED_CAP_MASK) & !user_grant;
    let vflags =
        u8::from(enforce_caps) | (u8::from(is_bg) << 1) | (u8::from(priv_missing == 0) << 2);
    let (exec, profile) = match validate_with_seal(
        storage,
        summary,
        vflags,
        zone_a_off,
        enforce_caps && priv_missing != 0,
    ) {
        Ok(ok) => ok,
        Err(KrxLaunchError::InsufficientRam | KrxLaunchError::PayloadTooLarge)
            if !is_bg && zone_a_off > 0 =>
        {
            // Dynamically reclaim evictable Zone A daemons/caches to satisfy foreground RAM demand.
            let needed = summary.exec().map_or(crate::data::arena::TRANSIENT_ARENA_BYTES, |e| {
                let base = if e.page_size > 0 {
                    (((e.got_offset as usize) + 7) & !7).saturating_add(e.page_size as usize)
                } else {
                    e.payload_size as usize
                };
                base.max(
                    (e.min_stack_bytes as usize)
                        .saturating_add(e.min_heap_bytes as usize)
                        .saturating_add(64),
                )
            });
            zone_a_off = BgManager::reclaim_for_foreground(needed);
            validate_with_seal(
                storage,
                summary,
                vflags,
                zone_a_off,
                enforce_caps && priv_missing != 0,
            )?
        }
        Err(e) => return Err(e),
    };
    let required_caps = ::abi::CapabilitySet::from_raw(summary.caps.raw() & cap_mask);
    Ok((exec, profile, zone_a_off, required_caps))
}

/// Shared header validation, capability/RAM check, and 3-Zone package loader.
#[inline(never)]
fn load_krx_into_slot(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    enforce_caps: bool,
    spawn: bool,
    start_arg: u32,
) -> Result<LoadedSlot, KrxLaunchError> {
    use super::background::BgManager;
    const HDR_RESERVE: usize = kernel::runtime::KrxPreamble::MAX_HEADER_SIZE;
    const SUMMARY_RESERVE: usize =
        (core::mem::size_of::<kernel::runtime::KrxSummary<'static>>() + 7) & !7;
    // Tear down any running foreground app BEFORE writing the new header into the arena's
    // scratch tail (protecting >5 KiB apps during KRX_EV_EXIT) and BEFORE sampling `zone_a_off`
    // (preventing `lang::unbind_app()` from allocating `LangArenaCache` under the new app).
    let is_bg_path = path.as_bytes().last().is_some_and(|&b| matches!(b, b'n' | b'c' | b'v'));
    if spawn && !is_bg_path && super::native_runner::slot_ref().is_loaded {
        let old_pid = super::native_runner::slot_ref().pid;
        unsafe { super::native_runner::native_on_exit_inner(false) };
        if old_pid.0 != 0 {
            crate::orchestrator::reap_pid_only(old_pid);
        }
    }
    let (hdr_buf, summary) = super::read_krx_summary_in_scratch(storage, path)?;
    // Capture inode + file size right after summary read (0 extra path walks on flash).
    let (cached_ino, cached_fsz) = storage
        .cur_inode_extents(&mut [])
        .map_or((0, 0), |e| (e.0, e.2));
    let header_len = summary.preamble.header_len as usize;
    let is_bg = spawn && summary.exec_type.is_service_or_daemon();
    if is_bg && let Some(existing_idx) = BgManager::find_slot_by_ino(cached_ino) {
        return Ok(LoadedSlot::Background(existing_idx));
    }
    let (exec, profile, mut zone_a_off, required_caps) =
        validate_and_reclaim(storage, path, summary, enforce_caps, is_bg)?;
    let pay_sz = exec.payload_size as usize;

    let raw_name = summary.title.unwrap_or("App");

    let (app_name, app_id, prio) = if is_bg {
        (
            raw_name,
            0xE0 + BgManager::active_count(),
            summary.exec_type.default_priority(),
        )
    } else {
        (
            store_dynamic_app_name(raw_name),
            AppRegistry::count(),
            kernel::sched::Priority::Ui,
        )
    };

    let pid = if spawn {
        let mut spawned = crate::orchestrator::proc_table_mut().spawn_or_recycle(
            app_name,
            app_id,
            prio,
            kernel::proc::ExecType::RelocatableNative,
            required_caps,
        );
        if spawned.is_err() && !is_bg && BgManager::reclaim_one_slot() {
            zone_a_off = crate::data::arena::zone_a_used_bytes();
            spawned = crate::orchestrator::proc_table_mut().spawn_or_recycle(
                app_name,
                app_id,
                prio,
                kernel::proc::ExecType::RelocatableNative,
                required_caps,
            );
        }
        spawned.map_err(|_| KrxLaunchError::InsufficientRam)?
    } else {
        kernel::proc::Pid(0)
    };

    let max_arena = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(zone_a_off);
    let is_paged = profile == kernel::runtime::KrxProfile::P1TransparentPaged;
    let exec_copy = *exec;
    let payload_crc32 = summary.preamble.payload_crc32;
    let link_base = summary.preamble.link_base;
    let has_svc_exports = summary.aux.service_exports.is_some_and(|s| !s.is_empty());
    let arena_start = crate::data::arena::arena_base_ptr() as usize;
    let hdr_ptr = hdr_buf.as_ptr() as usize;
    let hdr_in_arena = hdr_ptr >= arena_start
        && hdr_ptr < arena_start + crate::data::arena::TRANSIENT_ARENA_BYTES;
    (|| -> Result<LoadedSlot, KrxLaunchError> {
        let mut bg_slot_idx = 0usize;
        let (dst_off, dst_cap) = if is_bg {
            let slot_bytes = pay_sz
                .max((exec_copy.got_offset as usize).saturating_add(16))
                .saturating_add(exec_copy.min_heap_bytes as usize);
            let Ok((idx, off)) =
                BgManager::alloc_slot(pid, summary.exec_type, prio, required_caps, slot_bytes, 100)
            else {
                return Err(KrxLaunchError::InsufficientRam);
            };
            BgManager::set_slot_ino(idx, cached_ino);
            bg_slot_idx = idx;
            (off, (slot_bytes + 7) & !7)
        } else if !hdr_in_arena || (!is_paged && !has_svc_exports) {
            // Header is in disjoint `KERNEL_IO_SCRATCH` (or already copied onto the stack),
            // unlocking the full Zone B arena without artificial scratch-tail truncation.
            (zone_a_off, max_arena)
        } else {
            let scratch_start =
                crate::data::arena::TRANSIENT_ARENA_BYTES - HDR_RESERVE - SUMMARY_RESERVE;
            (zone_a_off, scratch_start.saturating_sub(zone_a_off))
        };

        if !is_paged && pay_sz > dst_cap {
            return Err(KrxLaunchError::PayloadTooLarge);
        }

        let to_read = if pay_sz > 0 {
            pay_sz.min(dst_cap)
        } else {
            dst_cap
        };
        let arena_buf = super::native_runner::transient_arena_bytes_mut();
        let Ok(payload_read) = storage.read_ino_at(
            cached_ino,
            header_len,
            &mut arena_buf[dst_off..dst_off + to_read],
        ) else {
            return Err(KrxLaunchError::ReadFailed);
        };
        let zero_end = (dst_off + dst_cap).min(arena_buf.len());
        if dst_off + payload_read < zero_end {
            arena_buf[dst_off + payload_read..zero_end].fill(0);
        }

        let hdr_base = hdr_buf.as_ptr() as usize;
        let svc_exports: Option<&[u8]> = if has_svc_exports {
            summary.aux.service_exports
        } else {
            None
        };

        if !is_bg {
            super::native_runner::init_native_slot();
        }
        let (entry_thumb, got_base) = super::native_runner::bind_krx_payload_at(
            &super::native_runner::KrxBindArgs {
                base_off: dst_off,
                max_bytes: if is_bg { dst_cap } else { max_arena },
                payload_len: payload_read,
                payload_crc32,
                link_base,
                service_exports: svc_exports,
                pid,
                is_paged: !is_bg && is_paged,
            },
            &exec_copy,
        )?;

        if is_bg {
            return activate_bg_slot(
                bg_slot_idx,
                dst_cap,
                entry_thumb,
                got_base,
                pid,
                start_arg,
            );
        }

        let slot = super::native_runner::slot_mut();
        slot.pid = pid;
        slot.is_paged = is_paged;
        slot.profile = profile;
        slot.got_base = got_base;
        slot.caps = required_caps;
        slot.inline_bmap_len = 0;
        slot.pkg_ino = cached_ino;
        slot.arena_off = dst_off as u16;
        slot.file_size = cached_fsz;

        #[cfg(feature = "krx_paged")]
        let pending_entry_fault = if is_paged {
            setup_paged_slot(
                summary,
                &exec_copy,
                hdr_base,
                header_len,
                payload_read,
                max_arena,
            )?
        } else {
            None
        };
        #[cfg(not(feature = "krx_paged"))]
        let pending_entry_fault: Option<(u16, u16)> = {
            let _ = hdr_base;
            None
        };

        let mut code_size = if exec_copy.got_offset > 0 {
            exec_copy.got_offset as u32
        } else {
            payload_read as u32
        };
        #[cfg(feature = "krx_paged")]
        if is_paged {
            let win = &slot.window;
            code_size = (win.cache.cache_base_off as u32)
                + (win.cache.active_slots as u32 * win.cache.page_size() as u32);
        }
        slot.code_size = code_size.min(max_arena as u32) as u16;
        slot.entry_point = entry_thumb;
        super::native_runner::set_live_api_caps(required_caps.raw());
        slot.is_loaded = true;
        super::fault::note_loaded_pkg(pid, path);

        Ok(LoadedSlot::Foreground(
            required_caps,
            app_name,
            pending_entry_fault,
        ))
    })()
    .map_err(|e| reap_err(pid, e))
}

/// Load a verified KRX package into Zone A (background daemon/service) or Zone B (foreground app).
///
/// `start_arg` reaches the package's `on_start` (shortcut action ID; `0` for a plain launch).
pub fn launch_krx_package(path: &str, start_arg: u32) -> Result<usize, KrxLaunchError> {
    match load_krx_into_slot(crate::services::storage_mut(), path, true, true, start_arg)? {
        LoadedSlot::Background(slot_idx) => Ok(0xE0 + slot_idx),
        LoadedSlot::Foreground(required_caps, app_name, pending_entry) => {
            #[cfg(feature = "krx_paged")]
            resolve_initial_paged_entry(pending_entry)?;
            #[cfg(not(feature = "krx_paged"))]
            let _ = pending_entry;
            #[cfg(feature = "filesystem")]
            crate::services::lang::bind_app(crate::services::storage_mut(), path);
            super::native_runner::set_pending_start_arg(start_arg);
            let dyn_id = AppRegistry::register_dynamic(DynamicAppRecord {
                metadata: AppMetadata { name: app_name },
                required_capabilities: required_caps,
            });
            let _ =
                crate::services::post_event(crate::apps::Shortcut::LaunchApp(dyn_id as u8).into());
            Ok(dyn_id)
        }
    }
}

/// Load and execute a standalone KRX module directly during early boot.
pub fn try_launch_boot_module(
    _lcd: &mut drivers::st7565::St7565<bsp::LcdBus>,
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    param: usize,
) -> Result<u32, KrxLaunchError> {
    if let LoadedSlot::Foreground(_, _, pending_entry) =
        load_krx_into_slot(storage, path, false, false, 0)?
    {
        #[cfg(feature = "krx_paged")]
        resolve_initial_paged_entry(pending_entry)?;
        #[cfg(not(feature = "krx_paged"))]
        let _ = pending_entry;
    }

    let res = unsafe {
        let rc = super::native_runner::invoke_boot_start(param);
        super::native_runner::slot_mut().is_loaded = false;
        rc
    };
    Ok(res)
}

#[cfg(feature = "filesystem")]
fn spawn_apps_matching(inos: Option<&[u16; super::background::MAX_BG_SLOTS]>) {
    // Store bare <= 16 B filenames (`96 B` instead of `144 B` full paths) to keep boot/resume stack lean.
    let mut names = [[0u8; 16]; super::background::MAX_BG_SLOTS];
    let mut n = 0usize;
    let _ = crate::services::storage_mut().list_dir("/apps", 0, &mut |name, size, _, is_dir, ino| {
        let b = name.as_bytes();
        let matched = if let Some(filter) = inos {
            ino != 0 && filter.contains(&ino)
        } else {
            b.ends_with(b".dmn")
        };
        if !is_dir && size != 0 && b.len() <= 16 && matched {
            names[n][..b.len()].copy_from_slice(b);
            n += 1;
        }
        n < names.len()
    });
    for name in &names[..n] {
        let len = name.iter().position(|&b| b == 0).unwrap_or(16);
        let mut path_buf = *b"/apps/\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        path_buf[6..6 + len].copy_from_slice(&name[..len]);
        if let Some(path) = utils::format::ascii_str(&path_buf[..6 + len]) {
            let _ = launch_krx_package(path, 0);
        }
    }
}

/// Boot-start every installed `/apps/*.dmn` daemon into Zone A (`notifyd`, BLE, codecs, …).
///
/// Daemons are opt-in by installation: no registry, no config, `0 B` resident cost when none are
/// installed. Names are collected first (the walk borrows KernFS), then each is launched; a daemon
/// that fails to load (caps, arena) is skipped so one bad image never blocks boot.
#[cfg(feature = "filesystem")]
pub fn autostart_daemons() {
    spawn_apps_matching(None);
}

/// Automatically respawn Zone A daemons that were temporarily suspended to satisfy a heavy
/// foreground app's RAM demand once Zone B returns to idle.
#[cfg(feature = "filesystem")]
pub fn resume_suspended_daemons() {
    if !super::background::BgManager::has_suspended() || super::native_runner::slot_ref().is_loaded
    {
        return;
    }
    let inos = super::background::BgManager::take_suspended_inos();
    spawn_apps_matching(Some(&inos));
}

/// Display a concise, actionable error popup for KRX package launch failures.
pub fn show_launch_error_dialog(path: &str, err: KrxLaunchError) {
    crate::services::show_confirm(
        crate::orchestrator::compositor::TAG_SYSTEM_ALERT,
        crate::apps::launcher::catalog::extract_filename(path),
        err.describe(),
        "OK",
        "",
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::background::BgManager;
    use kernel::runtime::{
        KrxClass, KrxExecType, KrxPreamble, SECTION_EXECUTION, SECTION_IDENTITY,
        SECTION_TYPE_LIFECYCLE, SectionExecution, SectionHeader,
    };

    extern "C" fn dummy_bg_entry(
        op: u32,
        _api: *const kernel::proc::abi::KrxApiTable,
        arg: *const (),
    ) -> u32 {
        if op == kernel::proc::abi::KRX_OP_START {
            let pid = crate::runtime::syscall::service::active_caller_pid();
            let caps = crate::runtime::native_runner::active_native_caps();
            assert!(pid > 0, "Zone A bg task must report its own PID");
            assert!(caps.contains(::abi::Cap::ServiceRegistry));
            return (arg as usize as u32).wrapping_add(1);
        }
        0
    }

    fn build_bg_krx_package(
        exec_type: KrxExecType,
        caps: ::abi::CapabilitySet,
    ) -> heapless::Vec<u8, 512> {
        let mut payload = [0u8; 16];
        // Host test trampoline pattern recognized by `invoke_krx_native` on x86_64:
        // [0x00, 0x4b, 0x18, 0x47, <usize fn_ptr>]
        payload[0..4].copy_from_slice(&[0x00, 0x4b, 0x18, 0x47]);
        let fn_addr = dummy_bg_entry as *const () as usize;
        let fn_bytes = fn_addr.to_ne_bytes();
        payload[4..4 + fn_bytes.len()].copy_from_slice(&fn_bytes);

        let mut secs = heapless::Vec::<u8, 256>::new();
        let push_sec = |out: &mut heapless::Vec<u8, 256>, id: u16, body: &[u8]| {
            let hdr = SectionHeader {
                id,
                length: (SectionHeader::SIZE + body.len()) as u16,
            };
            let _ = out.extend_from_slice(&hdr.id.to_le_bytes());
            let _ = out.extend_from_slice(&hdr.length.to_le_bytes());
            let _ = out.extend_from_slice(body);
            while (out.len() & 3) != 0 {
                let _ = out.push(0);
            }
        };

        let mut id_body = [0u8; 40];
        id_body[5..7].copy_from_slice(&::abi::VERSION.to_le_bytes());
        push_sec(&mut secs, SECTION_IDENTITY, &id_body);

        let mut type_body = [0u8; 12];
        type_body[0] = exec_type as u8;
        type_body[8..12].copy_from_slice(&caps.raw().to_le_bytes());
        push_sec(&mut secs, SECTION_TYPE_LIFECYCLE, &type_body);

        let exec = SectionExecution {
            min_stack_bytes: 64,
            min_heap_bytes: 0,
            page_size: 0,
            cache_blocks: 0,
            dma_burst_size: 0,
            entry_point: 0,
            payload_size: payload.len() as u32,
            reloc_offset: 0,
            reloc_count: 0,
            got_offset: 0,
            rt_pin_mask: 0,
            max_fault_latency_us: 0,
            reserved: [0; 2],
        };
        push_sec(&mut secs, SECTION_EXECUTION, unsafe {
            core::slice::from_raw_parts(&exec as *const _ as *const u8, SectionExecution::SIZE)
        });

        let header_len = (KrxPreamble::SIZE + secs.len()) as u16;
        let payload_crc = crypto::crc::CrcEngine::crc32(&payload);
        let mut preamble = KrxPreamble {
            ident: kernel::runtime::KRX_IDENT,
            app_type: KrxClass::Native as u8,
            format_version: 2,
            section_count: 3,
            header_len,
            flags: 0,
            payload_crc32: payload_crc,
            header_crc32: 0,
            link_base: 0,
        };

        let mut pkg = heapless::Vec::<u8, 512>::new();
        let _ = pkg.extend_from_slice(unsafe {
            core::slice::from_raw_parts(&preamble as *const _ as *const u8, KrxPreamble::SIZE)
        });
        let _ = pkg.extend_from_slice(&secs);
        preamble.header_crc32 = crypto::crc::CrcEngine::crc32(&pkg[KrxPreamble::SIZE..]);
        let pre_bytes = unsafe {
            core::slice::from_raw_parts(&preamble as *const _ as *const u8, KrxPreamble::SIZE)
        };
        pkg[..KrxPreamble::SIZE].copy_from_slice(pre_bytes);
        let _ = pkg.extend_from_slice(&payload);
        pkg
    }

    #[test]
    fn zone_a_daemon_loads_with_own_pid_and_caps_and_coexists_with_zone_b() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        crate::orchestrator::init_proc_table();
        BgManager::reset();
        crate::runtime::native_runner::init_native_slot();

        let caps = ::abi::CapabilitySet::empty().with(::abi::Cap::ServiceRegistry);
        let pkg = build_bg_krx_package(KrxExecType::Daemon, caps);
        let summary = kernel::runtime::KrxPreamble::summarize(&pkg).expect("valid KRX summary");
        let (exec, _) =
            validate_krx_layout(&summary, 3, 0, None).expect("Zone A daemon layout must validate");

        let pid = crate::orchestrator::proc_table_mut()
            .spawn_or_recycle(
                "BgTest",
                0xE0,
                summary.exec_type.default_priority(),
                kernel::proc::ExecType::RelocatableNative,
                caps,
            )
            .expect("spawn daemon PCB");
        let payload = &pkg[summary.preamble.header_len as usize..];
        let (slot_idx, dst_off) = BgManager::alloc_slot(
            pid,
            summary.exec_type,
            summary.exec_type.default_priority(),
            caps,
            payload.len(),
            100,
        )
        .expect("alloc Zone A slot");
        let dst_cap = (payload.len() + 7) & !7;
        let arena = super::super::native_runner::transient_arena_bytes_mut();
        arena[dst_off..dst_off + payload.len()].copy_from_slice(payload);

        let (entry_thumb, got_base) = super::super::native_runner::bind_krx_payload_at(
            &super::super::native_runner::KrxBindArgs {
                base_off: dst_off,
                max_bytes: dst_cap,
                payload_len: payload.len(),
                payload_crc32: summary.preamble.payload_crc32,
                link_base: summary.preamble.link_base,
                service_exports: summary.aux.service_exports,
                pid,
                is_paged: false,
            },
            exec,
        )
        .expect("Zone A daemon must bind");
        let loaded = activate_bg_slot(slot_idx, dst_cap, entry_thumb, got_base, pid, 41)
            .expect("Zone A daemon must run KRX_OP_START");

        assert!(matches!(loaded, LoadedSlot::Background(idx) if idx == slot_idx));
        assert_eq!(BgManager::active_count(), 1);
        let zone_a_bytes = crate::data::arena::zone_a_used_bytes();
        assert!(zone_a_bytes > 0);
        assert_eq!(
            crate::data::arena::zone_b_base_ptr() as usize,
            crate::data::arena::arena_base_ptr() as usize + zone_a_bytes
        );

        let pcb = crate::orchestrator::proc_table()
            .find(pid)
            .expect("daemon PCB must exist");
        assert_eq!(pcb.state, kernel::proc::ProcState::ServiceIdle);

        assert!(BgManager::stop_pid(pid));
        assert_eq!(BgManager::active_count(), 0);
        assert_eq!(crate::data::arena::zone_a_used_bytes(), 0);
        crate::orchestrator::reap_pid_only(pid);
    }

    #[test]
    fn pkgman_mod_validates_layout_and_binds_cleanly() {
        const PKG: &[u8] = include_bytes!("../../../../packages/sys/pkgman/pkgman.mod");
        let summary = kernel::runtime::KrxPreamble::summarize(PKG).expect("valid pkgman summary");
        let (exec, _profile) =
            validate_krx_layout(&summary, 0, 0, None).expect("pkgman layout must validate");
        let hlen = summary.preamble.header_len as usize;
        let root_len = exec.payload_size as usize;
        let payload = &PKG[hlen..hlen + root_len];
        let arena = super::super::native_runner::transient_arena_bytes_mut();
        arena[..payload.len()].copy_from_slice(payload);
        let res = super::super::native_runner::bind_krx_payload_at(
            &super::super::native_runner::KrxBindArgs {
                base_off: 0,
                max_bytes: crate::data::arena::TRANSIENT_ARENA_BYTES,
                payload_len: payload.len(),
                payload_crc32: summary.preamble.payload_crc32,
                link_base: summary.preamble.link_base,
                service_exports: summary.aux.service_exports,
                pid: kernel::proc::Pid(1),
                is_paged: true,
            },
            exec,
        );
        assert!(res.is_ok(), "pkgman bind failed: {:?}", res);

        const DFU: &[u8] = include_bytes!("../../../../packages/sys/dfu/dfu.mod");
        let dfu_sum = kernel::runtime::KrxPreamble::summarize(DFU).expect("valid dfu summary");
        let dfu_res = validate_krx_layout(&dfu_sum, 0, 0, None);
        assert!(dfu_res.is_ok(), "dfu layout failed: {:?}", dfu_res);
    }

    #[test]
    fn privileged_capabilities_require_valid_section_seal() {
        let priv_caps = ::abi::CapabilitySet::empty()
            .with(::abi::Cap::DisplayDirect)
            .with(::abi::Cap::StorageAdmin);
        let unsigned_pkg = build_bg_krx_package(KrxExecType::App, priv_caps);
        let summary =
            kernel::runtime::KrxPreamble::summarize(&unsigned_pkg).expect("valid summary");
        let test_key = [0xA5u8; 16];
        assert!(matches!(
            validate_krx_layout(&summary, 1, 0, Some(&test_key)),
            Err(KrxLaunchError::CapabilityDenied(_))
        ));
        assert!(validate_krx_layout(&summary, 5, 0, Some(&test_key)).is_ok());
    }

    #[test]
    fn resident_arena_bounds_match_loader_without_false_truncation() {
        let make_resident = |payload_len: usize, buf: &mut [u8; 6400]| -> usize {
            let base = build_bg_krx_package(KrxExecType::App, ::abi::CapabilitySet::NONE);
            let hlen = u16::from_le_bytes([base[8], base[9]]) as usize;
            let total = hlen + payload_len;
            buf[..total].fill(0);
            buf[..hlen].copy_from_slice(&base[..hlen]);
            // Thumb `bx lr` at entry offset 0
            buf[hlen] = 0x70;
            buf[hlen + 1] = 0x47;
            // Patch SEC_EXECUTION payload_size and got_offset
            let mut off = 24usize;
            while off + 4 <= hlen {
                let sid = u16::from_le_bytes([buf[off], buf[off + 1]]);
                let slen = u16::from_le_bytes([buf[off + 2], buf[off + 3]]) as usize;
                if sid == 0x0002 && slen >= 32 {
                    let body = off + 4;
                    buf[body + 12..body + 16].copy_from_slice(&(payload_len as u32).to_le_bytes());
                    let got_off = ((payload_len + 3) & !3).min(u16::MAX as usize) as u16;
                    buf[body + 20..body + 22].copy_from_slice(&got_off.to_le_bytes());
                    break;
                }
                off += (slen + 3) & !3;
            }
            let pcrc = crypto::crc::CrcEngine::crc32(&buf[hlen..total]);
            let hcrc = crypto::crc::CrcEngine::crc32(&buf[24..hlen]);
            buf[12..16].copy_from_slice(&pcrc.to_le_bytes());
            buf[16..20].copy_from_slice(&hcrc.to_le_bytes());
            total
        };

        let mut buf = [0u8; 6400];

        // 5792 B and 6032 B resident apps previously failed with false TruncatedPackage
        // due to the 656 B scratch tail; both must now validate and bind cleanly in 6144 B.
        for sz in [5792usize, 6032usize] {
            let total = make_resident(sz, &mut buf);
            let pkg = &buf[..total];
            let summary = kernel::runtime::KrxPreamble::summarize(pkg).expect("valid summary");
            let (exec, _prof) =
                validate_krx_layout(&summary, 0, 0, None).expect("must fit in 6144 B arena");
            let hlen = summary.preamble.header_len as usize;
            let payload = &pkg[hlen..];
            let arena = super::super::native_runner::transient_arena_bytes_mut();
            arena[..payload.len()].copy_from_slice(payload);
            let res = super::super::native_runner::bind_krx_payload_at(
                &super::super::native_runner::KrxBindArgs {
                    base_off: 0,
                    max_bytes: crate::data::arena::TRANSIENT_ARENA_BYTES,
                    payload_len: payload.len(),
                    payload_crc32: summary.preamble.payload_crc32,
                    link_base: summary.preamble.link_base,
                    service_exports: None,
                    pid: kernel::proc::Pid(2),
                    is_paged: false,
                },
                exec,
            );
            assert!(res.is_ok(), "resident {sz} B bind failed: {:?}", res);
        }

        // >6144 B must fail with PayloadTooLarge (never TruncatedPackage).
        let big_len = make_resident(6152, &mut buf);
        let big_sum = kernel::runtime::KrxPreamble::summarize(&buf[..big_len]).expect("valid summary");
        assert!(matches!(
            validate_krx_layout(&big_sum, 0, 0, None),
            Err(KrxLaunchError::PayloadTooLarge)
        ));

        // With 512 B Zone A active (avail = 5632 B), 5792 B must fail with PayloadTooLarge.
        let med_len = make_resident(5792, &mut buf);
        let med_sum = kernel::runtime::KrxPreamble::summarize(&buf[..med_len]).expect("valid summary");
        assert!(matches!(
            validate_krx_layout(&med_sum, 0, 512, None),
            Err(KrxLaunchError::PayloadTooLarge)
        ));
    }
}
