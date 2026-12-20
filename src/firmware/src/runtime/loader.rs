//! KRX Application Package Loader & Binder (KRX-ABI 2.5.0 Appendix C).
//!
//! Provides end-to-end binary package verification, capability token checks,
//! `CapImports` GOT binding, `BlockMap` paged configuration, process table
//! registration, and execution class dispatch for installable packages.

#[cfg(test)]
mod tests;
mod validate;

use crate::apps::registry::{AppRegistry, DynamicAppRecord};
use kernel::app::AppMetadata;
use utils::format::InlineStr;
use validate::validate_and_reclaim;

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

/// Inspect `SEC_TYPE_LIFECYCLE (0x0009)` in the first 88 bytes of a KRX file on the stack
/// so missing files and Zone A background services (regardless of filename extension)
/// never tear down the running foreground app before validation.
#[inline(never)]
fn peek_krx_is_bg(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
) -> Result<bool, KrxLaunchError> {
    let mut peek = [0u8; 88];
    let n = storage
        .read_file_at(path, 0, &mut peek)
        .map_err(|_| KrxLaunchError::FileNotFound)?;
    if n < kernel::runtime::KrxPreamble::SIZE {
        return Err(KrxLaunchError::InvalidPreamble);
    }
    let sec_cnt = u16::from_le_bytes([peek[6], peek[7]]) as usize;
    let hdr_len = (u16::from_le_bytes([peek[8], peek[9]]) as usize).min(n);
    let mut off = kernel::runtime::KrxPreamble::SIZE;
    let mut s = 0usize;
    while s < sec_cnt && off + 4 <= hdr_len {
        let sid = u16::from_le_bytes([peek[off], peek[off + 1]]);
        let slen = u16::from_le_bytes([peek[off + 2], peek[off + 3]]) as usize;
        if slen < 4 || off + slen > hdr_len {
            break;
        }
        if sid == 0x0009 && slen >= 5 {
            return Ok(kernel::runtime::KrxExecType::from_u8(peek[off + 4])
                .is_some_and(|t| t.is_service_or_daemon()));
        }
        off += (slen + 3) & !3;
        s += 1;
    }
    Ok(false)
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
    // Tear down any running foreground app ONLY when launching a foreground package, and BEFORE
    // writing the new header into the arena's scratch tail (protecting >5 KiB apps during
    // KRX_EV_EXIT) and BEFORE sampling `zone_a_off`.
    let is_bg_header = peek_krx_is_bg(storage, path)?;
    if spawn && !is_bg_header && super::native_runner::slot_ref().is_loaded {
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
            let mut alloc =
                BgManager::alloc_slot(pid, summary.exec_type, prio, required_caps, slot_bytes, 100);
            #[cfg(feature = "filesystem")]
            if alloc == Err(super::background::BgError::OutOfArena) && BgManager::is_fragmented() {
                compact_zone_a();
                alloc = BgManager::alloc_slot(
                    pid,
                    summary.exec_type,
                    prio,
                    required_caps,
                    slot_bytes,
                    100,
                );
            }
            let Ok((idx, off)) = alloc else {
                return Err(KrxLaunchError::InsufficientRam);
            };
            BgManager::set_slot_ino(idx, cached_ino);
            bg_slot_idx = idx;
            (off, (slot_bytes + 7) & !7)
        } else {
            // Dual-ended arena: Zone A grows UP from 0, Zone B foreground apps anchor at the TOP
            // of `TRANSIENT_ARENA` so Zone A ALWAYS gets the entire contiguous free span below
            // `fg.arena_off` — even when a large KRX header (`SEC_ASSETS` font/icons) falls back
            // to the arena scratch tail, provided the root payload itself clears `scratch_start`.
            let scratch_start = if hdr_in_arena && (is_paged || has_svc_exports) {
                crate::data::arena::TRANSIENT_ARENA_BYTES - HDR_RESERVE - SUMMARY_RESERVE
            } else {
                crate::data::arena::TRANSIENT_ARENA_BYTES
            };
            let root_end = if is_paged {
                ((exec_copy.got_offset as usize) + 7) & !7
            } else {
                (pay_sz
                    .max((exec_copy.got_offset as usize).saturating_add(16))
                    + 7)
                    & !7
            };
            let extra = if is_paged {
                let ways = exec_copy.cache_blocks.max(1) as usize;
                (exec_copy.page_size as usize).saturating_mul(ways)
            } else {
                0
            };
            let fg_need = root_end
                .saturating_add(extra)
                .saturating_add(exec_copy.min_heap_bytes as usize);
            let cand_off = (crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(fg_need) & !7)
                .max(zone_a_off);
            let load_len = if is_paged { root_end } else { pay_sz };
            let fg_off = if cand_off.saturating_add(load_len) <= scratch_start {
                cand_off
            } else {
                zone_a_off
            };
            let cap_end = if !is_paged && hdr_in_arena && has_svc_exports {
                scratch_start
            } else {
                crate::data::arena::TRANSIENT_ARENA_BYTES
            };
            (fg_off, cap_end.saturating_sub(fg_off))
        };

        if !is_paged && pay_sz > dst_cap {
            return Err(KrxLaunchError::PayloadTooLarge);
        }

        let to_read = if is_paged {
            (((exec_copy.got_offset as usize) + 7) & !7).min(dst_cap)
        } else if pay_sz > 0 {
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
        let scratch_guard = if !is_bg && hdr_in_arena && (is_paged || has_svc_exports) {
            crate::data::arena::TRANSIENT_ARENA_BYTES - HDR_RESERVE - SUMMARY_RESERVE
        } else {
            arena_buf.len()
        };
        let zero_end = (dst_off + dst_cap).min(scratch_guard);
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
                max_bytes: if is_bg {
                    dst_cap
                } else {
                    crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(dst_off)
                },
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

        let fg_avail = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(dst_off);
        #[cfg(feature = "krx_paged")]
        let pending_entry_fault = if is_paged {
            setup_paged_slot(
                summary,
                &exec_copy,
                hdr_base,
                header_len,
                payload_read,
                fg_avail,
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
        slot.code_size = code_size.min(fg_avail as u32) as u16;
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
    // When `inos` is provided, place each filename at its matching index so reloading preserves
    // descending priority order (`Safety` at offset `0`, `Radio` next, `Idle` at top).
    let mut names = [[0u8; 16]; super::background::MAX_BG_SLOTS];
    let mut n = 0usize;
    let _ = crate::services::storage_mut().list_dir("/apps", 0, &mut |name, size, _, is_dir, ino| {
        let b = name.as_bytes();
        if !is_dir && size != 0 && b.len() <= 16 {
            if let Some(filter) = inos {
                if ino != 0
                    && let Some(pos) = filter.iter().position(|&v| v == ino)
                {
                    names[pos][..b.len()].copy_from_slice(b);
                    n += 1;
                }
            } else if b.ends_with(b".dmn") {
                names[n][..b.len()].copy_from_slice(b);
                n += 1;
            }
        }
        n < names.len()
    });
    for name in &names {
        let len = name.iter().position(|&b| b == 0).unwrap_or(16);
        if len == 0 {
            continue;
        }
        let mut path_buf = *b"/apps/\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        path_buf[6..6 + len].copy_from_slice(&name[..len]);
        if let Some(path) = utils::format::ascii_str(&path_buf[..6 + len]) {
            let _ = launch_krx_package(path, 0);
        }
    }
}

/// Compact fragmented Zone A slots down to offset `0` in descending priority order (`Safety`,
/// `Radio`, `Ui`, `Idle`) by cleanly reloading KernFS-backed packages with fresh relocations.
/// Zero-cost no-op when Zone A is contiguous, a foreground app is loaded, or a BG callback runs.
#[cfg(feature = "filesystem")]
pub fn compact_zone_a() {
    #[cfg(not(test))]
    {
        let (inos, count) = super::background::BgManager::prepare_compact_inos();
        if count > 0 {
            spawn_apps_matching(Some(&inos));
        }
    }
    #[cfg(test)]
    {
        super::background::BgManager::compact_in_place_for_test();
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
