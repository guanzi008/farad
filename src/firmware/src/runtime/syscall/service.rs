//! Unified System, Property/Telemetry, Process & IPC System Call Handlers
//! (`Op::Sys*` 0x0, `Op::Proc*` 0x1, `Op::Ipc` 0x2).
//!
//! `op_sys_prop` (`0x00..=0xFE`) serves as the single scalar state/telemetry/control bus
//! shared across KRX packages (`kern_call`) and RigWire (`services::wire`).

#[cfg(feature = "passcode")]
use super::slice_or_empty;
use super::{parse_str, ptr_ref, ptr_ref_mut, ptr_slice, ptr_slice_mut};
use kernel::ipc::{IpcChannel, KrxIpcMessage};
use kernel::proc::abi::{
    KRX_ABI_VERSION, KRX_QS1_INVALID, KRX_QS1_UNVERIFIED, KRX_SYS_INFO_FLAG_CALIB_VALID,
    KRX_SYS_INFO_FLAG_HAS_CERT, KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, KRX_SYS_INFO_FLAG_RDP_PROTECTED,
    KrxProcInfo, KrxSysInfo,
};
pub use kernel::proc::service_registry::ServiceRegistry;
use kernel::service::PowerService;

pub static mut SERVICE_REGISTRY: ServiceRegistry<6> = ServiceRegistry::new();
pub static mut KERNEL_IPC_CHANNEL: IpcChannel<2> = IpcChannel::new();

static mut PENDING_LAUNCH: utils::format::InlineStr<31> = utils::format::InlineStr::new();

pub fn take_pending_launch_path() -> Option<&'static str> {
    unsafe {
        let p = &mut *core::ptr::addr_of_mut!(PENDING_LAUNCH);
        if p.is_empty() {
            return None;
        }
        let s = core::str::from_utf8_unchecked(core::slice::from_raw_parts(
            p.buf.as_ptr(),
            p.len().min(31),
        ));
        p.clear();
        Some(s)
    }
}

pub fn ipc_channel_mut() -> &'static mut IpcChannel<2> {
    unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_IPC_CHANNEL) }
}

pub fn service_registry_mut() -> &'static mut ServiceRegistry<6> {
    unsafe { &mut *core::ptr::addr_of_mut!(SERVICE_REGISTRY) }
}

/// Zero-overhead kernel hook dispatch over the unified `ServiceRegistry`.
/// Returns `None` immediately if no resident driver/module registered `hook_id`.
#[inline(never)]
pub fn dispatch_kernel_hook(hook_id: u16, op: u32, param: *const ()) -> Option<u32> {
    let (pid, fn_ptr) = service_registry_mut().peek_entry(hook_id)?;
    #[cfg(feature = "krx_native")]
    {
        super::super::background::BgManager::invoke_hook_pid(pid, fn_ptr, op, param)
    }
    #[cfg(not(feature = "krx_native"))]
    {
        let _ = (pid, fn_ptr, op, param);
        None
    }
}

pub fn active_caller_pid() -> u8 {
    if let Some(bg) = super::super::background::BgManager::active_bg_slot() {
        return bg.pid.0;
    }
    let slot = super::super::native_runner::slot_ref();
    if slot.is_loaded && slot.pid.0 != 0 {
        slot.pid.0
    } else {
        for p in &crate::orchestrator::proc_table().slots {
            if p.state == kernel::proc::ProcState::Running {
                return p.pid.0;
            }
        }
        1
    }
}

fn post_sys_event(target: u8, command: u8, arg: u16) {
    crate::system::enqueue_event(kernel::event::Event::Sys(kernel::ipc::SysEvent {
        target,
        command,
        arg,
    }));
}

#[inline(always)]
pub(crate) fn post_shortcut(sc: crate::apps::Shortcut) {
    let ev: kernel::ipc::SysEvent = sc.into();
    post_sys_event(ev.target, ev.command, ev.arg);
}

fn active_slot_scan(target: u8) -> (u8, Option<&'static kernel::proc::Pcb>) {
    let mut count = 0u8;
    for slot in crate::orchestrator::proc_table().slots.iter() {
        if !matches!(
            slot.state,
            kernel::proc::ProcState::Dormant | kernel::proc::ProcState::Dead
        ) {
            if count == target {
                return (count, Some(slot));
            }
            count += 1;
        }
    }
    (count, None)
}

#[inline(never)]
fn copy_cstr(dst: &mut [u8], src: &[u8]) {
    let n = src.len().min(dst.len().saturating_sub(1));
    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), n) };
}

#[inline(never)]
unsafe fn fill_sys_info(out_info: *mut KrxSysInfo) -> usize {
    let Some(out) = (unsafe { ptr_ref_mut(out_info) }) else {
        return 1;
    };
    unsafe { core::ptr::write_bytes(out as *mut KrxSysInfo, 0, 1) };

    out.flash_kb = py32_hal::uid::SystemInfo::flash_size_kb();
    out.sram_kb = 16;
    if bsp::uid::is_mcu_read_protected() {
        out.flags |= KRX_SYS_INFO_FLAG_RDP_PROTECTED;
    }
    if crate::calibration_mut().is_valid() {
        out.flags |= KRX_SYS_INFO_FLAG_CALIB_VALID;
    }
    // Compile-time constant hardware capability flags (zero runtime branching / Flash overhead).
    const HW_CAP_FLAGS: u16 =
        (if bsp::pins::HAS_FLASHLIGHT { KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT } else { 0 })
        | (if bsp::pins::HAS_RGB_BACKLIGHT { kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_RGB_BL } else { 0 })
        | (if bsp::pins::HAS_VBAT_RTC { kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_SOFT_PWR } else { 0 })
        | (if bsp::pins::HAS_GNSS { kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_GNSS } else { 0 })
        | (if bsp::pins::HAS_COPROC { kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_SI4732 } else { 0 });
    out.flags |= HW_CAP_FLAGS;
    let model = crate::services::config().system.model_str().as_bytes();
    bsp::uid::fill_device_identity(&mut out.mac, &mut out.serial);
    out.mcu_uid = bsp::uid::read_mcu_uid();

    let meta = &crate::build_info::FW_METADATA;
    out.fw_major = meta.version_major;
    out.fw_minor = meta.version_minor;
    out.fw_patch = meta.version_patch;
    out.target_id = meta.target_id;

    copy_cstr(&mut out.model, model);
    copy_cstr(&mut out.mcu, b"PY32F071xB");
    copy_cstr(
        &mut out.boot_ver,
        bsp::uid::bootloader_version_str().as_bytes(),
    );
    copy_cstr(&mut out.git_hash, crate::build_info::GIT_HASH.as_bytes());
    copy_cstr(
        &mut out.build_date,
        crate::build_info::BUILD_DATE.as_bytes(),
    );

    if let Some(cert) = py32_hal::uid::SystemInfo::factory_cert_slice() {
        out.flags |= KRX_SYS_INFO_FLAG_HAS_CERT;
        if let Some(qs1) = bsp::uid::extract_qs1_slice(cert) {
            out.qs1_status = KRX_QS1_UNVERIFIED;
            out.qs1_len = qs1.len() as u8;
            copy_cstr(&mut out.qs1, qs1);
        } else {
            out.qs1_status = KRX_QS1_INVALID;
        }
    }
    0
}

fn post_event_id(event_id: u32) -> usize {
    let ev = kernel::ipc::SysEvent {
        target: (event_id >> 16) as u8,
        command: (event_id & 0xFF) as u8,
        arg: ((event_id >> 8) & 0xFF) as u16,
    };
    usize::from(!crate::services::post_event(ev))
}

#[cfg_attr(feature = "passcode", inline(never))]
unsafe fn dispatch_sys_sec(sub: u8, a1: usize, a2: usize) -> usize {
    #[cfg(not(feature = "passcode"))]
    {
        let _ = (sub, a1, a2);
        return if sub == ::abi::sub::sys_sec::STATUS {
            0
        } else {
            1
        };
    }
    #[cfg(feature = "passcode")]
    {
        use crate::security::vault::{
            SecVault, VAULT_FLAG_ARMED, VAULT_FLAG_DIGITS_ONLY, VAULT_FLAG_EXPOSE_LEN,
            VAULT_FLAG_LOCK_BOOT, VAULT_FLAG_STEALTH, commit_next, read_active,
        };
        use ::abi::{SEC_FLAG_AVAILABLE, sub::sys_sec};
        let cur = read_active()
            .map(|(v, _)| v)
            .unwrap_or_else(SecVault::empty);
        match sub {
            sys_sec::STATUS => {
                let is_set = u32::from(cur.is_armed());
                let exp = u32::from((cur.flags & VAULT_FLAG_EXPOSE_LEN) != 0);
                let stl = u32::from((cur.flags & VAULT_FLAG_STEALTH) != 0);
                let dig = u32::from((cur.flags & VAULT_FLAG_DIGITS_ONLY) != 0);
                let plen = (cur.reserved[0] as u32) & 0x1F;
                (SEC_FLAG_AVAILABLE
                    | is_set
                    | (exp << 1)
                    | (stl << 2)
                    | (dig << 3)
                    | (plen << 8)
                    | ((cur.max_tries.max(1) as u32) << 16)
                    | ((cur.failed_attempts as u32) << 24)) as usize
            }
            sys_sec::SET_OPTS => {
                let mut next = cur;
                let opt = (a1 as u8) & 0x0E;
                next.flags = (next.flags & (VAULT_FLAG_ARMED | VAULT_FLAG_LOCK_BOOT))
                    | if (opt & (1 << 1)) != 0 {
                        VAULT_FLAG_EXPOSE_LEN
                    } else {
                        0
                    }
                    | if (opt & (1 << 2)) != 0 {
                        VAULT_FLAG_STEALTH
                    } else {
                        0
                    }
                    | if (opt & (1 << 3)) != 0 {
                        VAULT_FLAG_DIGITS_ONLY
                    } else {
                        0
                    };
                let mt = ((a1 >> 8) as u8).clamp(3, 10);
                next.max_tries = mt;
                usize::from(commit_next(next).is_err())
            }
            sys_sec::VERIFY => {
                let pin = unsafe { slice_or_empty(a1 as *const u8, (a2 as u8) as usize) };
                let uid = bsp::uid::read_mcu_uid();
                if cur.verify_pin(&uid, pin) {
                    if cur.failed_attempts > 0 {
                        let mut next = cur;
                        next.failed_attempts = 0;
                        let _ = commit_next(next);
                    }
                    0
                } else {
                    let mut next = cur;
                    next.failed_attempts = next.failed_attempts.saturating_add(1);
                    let _ = commit_next(next);
                    if next.failed_attempts >= next.max_tries.max(1) {
                        2
                    } else {
                        1
                    }
                }
            }
            sys_sec::SET => {
                let len = (a2 & 0xFF).min(16);
                let pin = unsafe { slice_or_empty(a1 as *const u8, len) };
                let mut next = cur;
                let opt = ((a2 >> 16) as u8) & 0x0E;
                next.flags = if (opt & (1 << 1)) != 0 {
                    VAULT_FLAG_EXPOSE_LEN
                } else {
                    0
                } | if (opt & (1 << 2)) != 0 {
                    VAULT_FLAG_STEALTH
                } else {
                    0
                } | if (opt & (1 << 3)) != 0 {
                    VAULT_FLAG_DIGITS_ONLY
                } else {
                    0
                };
                next.max_tries = ((a2 >> 24) as u8).clamp(3, 10);
                next.failed_attempts = 0;
                if len >= 3 {
                    let uid = bsp::uid::read_mcu_uid();
                    #[cfg(feature = "filesystem")]
                    let Some(mac) = crate::security::vault::compute_fs_mod_mac(
                        crate::services::storage_mut(),
                        &uid,
                    ) else {
                        return 1;
                    };
                    #[cfg(not(feature = "filesystem"))]
                    let mac = [0u8; 16];
                    let t = py32_hal::delay::micros().to_le_bytes();
                    for i in 0..16 {
                        next.salt[i] = uid[i % 12] ^ t[i & 3] ^ (next.mono_counter as u8);
                    }
                    next.mod_mac = mac;
                    next.pin_verifier = SecVault::derive_pin_verifier(&uid, &next.salt, pin);
                    next.reserved[0] = len as u8;
                    next.flags |= VAULT_FLAG_ARMED | VAULT_FLAG_LOCK_BOOT;
                } else if len == 0 {
                    next.reserved[0] = 0;
                    next.pin_verifier = [0; 32];
                } else {
                    return 1;
                }
                usize::from(commit_next(next).is_err())
            }
            _ => 1,
        }
    }
}

// ── Unified Property & Live Telemetry/Control Bus (`0x00..=0xFE`) ─────────────

fn required_live_cap(id: u8) -> Option<::abi::Cap> {
    use ::abi::{Cap, prop};
    match id {
        prop::KEY_F_ACTIVE | prop::KEY_LOCKED => Some(Cap::Keypad),
        prop::AUD_PATH..=prop::AUD_CAPTURING => Some(Cap::AudioOutput),
        prop::MODAL_STATE..=prop::TRAY_ICON => Some(Cap::DisplayDirect),
        prop::RF_FREQ..=0xFE => Some(Cap::RadioRx),
        _ => None,
    }
}

/// Read any live scalar (`0xC0..=0xFE`) without redundant per-domain boilerplate.
#[inline(never)]
pub fn live_prop_get(id: u8) -> usize {
    use ::abi::prop;
    let p = crate::services::power();
    match id {
        prop::OS_VERSION => KRX_ABI_VERSION as usize,
        prop::TICKS_MS => py32_hal::delay::millis() as usize,
        prop::CPU_HZ => py32_hal::rcc::sysclk_hz() as usize,
        prop::STACK_FREE => kernel::sys::SystemDiagnostics::stack_margin_bytes() as u16 as usize,
        prop::RAND32 => {
            let mut x = py32_hal::delay::millis() ^ (py32_hal::delay::micros() << 13);
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as usize
        }
        prop::BATT_MV => p.battery_voltage_mv() as usize,
        prop::BATT_PCT => p.battery_percentage() as usize,
        prop::BATT_MA => p.battery_current_ma() as usize,
        prop::BATT_TYPE => p.battery_type() as usize,
        prop::BATT_ADC => p.raw_battery_adc() as usize,
        prop::MCU_TEMP => p.mcu_temperature_deci_c() as u16 as usize,
        prop::CHARGING => usize::from(p.is_charging),
        prop::BATT_LOW => usize::from(p.is_low()),
        prop::BATT_CRIT => usize::from(p.is_critical()),
        prop::FLASHLIGHT => {
            if bsp::pins::HAS_FLASHLIGHT {
                bsp::pins::FLASHLIGHT.is_high() as usize
            } else {
                0
            }
        }
        prop::KEY_F_ACTIVE => crate::kern_hw().orchestrator.is_f_active() as usize,
        prop::KEY_LOCKED => crate::kern_hw().orchestrator.is_keypad_locked() as usize,
        prop::USB_CONNECTED => {
            #[cfg(feature = "usb")]
            {
                crate::kern_hw().usb.is_connected() as usize
            }
            #[cfg(not(feature = "usb"))]
            0
        }
        prop::AUD_PLAYING => crate::kern_hw().audio.is_active() as usize,
        prop::AUD_MIC_LEVEL | prop::RF_FREQ..=0xFE => super::radio::radio_prop_get(id),
        prop::AUD_CAPTURING => crate::audio_capture_mut().is_capturing() as usize,
        prop::MODAL_STATE => {
            let m = crate::orchestrator::compositor::active_modal_mut();
            (m.is_active() as usize) | ((m.is_animating() as usize) << 1)
        }
        prop::SELF_PID => active_caller_pid() as usize,
        prop::PROC_COUNT => active_slot_scan(u8::MAX).0 as usize,
        prop::FLASH_JEDEC => crate::services::storage_mut().dev.read_jedec_id() as usize,
        _ => 0,
    }
}

/// Write any live control (`0xC0..=0xFE`); returns `0` on success (or status value where specified).
#[inline(never)]
pub fn live_prop_set(id: u8, val: usize) -> usize {
    use ::abi::prop;
    match id {
        prop::BL_WAKE => {
            crate::services::wake_display();
            0
        }
        prop::FLASHLIGHT => {
            if !bsp::pins::HAS_FLASHLIGHT {
                return ::abi::Status::Unsupported as usize;
            }
            let high = if val >= 2 {
                !bsp::pins::FLASHLIGHT.is_high()
            } else {
                val != 0
            };
            if high {
                bsp::pins::FLASHLIGHT.set_high();
            } else {
                bsp::pins::FLASHLIGHT.set_low();
            }
            0
        }
        prop::KEY_LOCKED => {
            let orch = &mut crate::kern_hw().orchestrator;
            if val >= 2 || (val != 0) != orch.is_keypad_locked() {
                orch.toggle_keypad_lock();
            }
            0
        }
        prop::AUD_PATH => {
            let aud = &mut crate::kern_hw().audio;
            if val != 0 {
                aud.enable();
            } else {
                aud.disable();
            }
            0
        }
        prop::MODAL_STATE => {
            if val == 0 {
                crate::orchestrator::sink_enter_keys();
                crate::orchestrator::compositor::active_modal_mut().close();
            }
            0
        }
        prop::MODAL_HOLD_MS => {
            crate::orchestrator::compositor::active_modal_mut().set_hold_ms(val as u16);
            0
        }
        prop::TRAY_ICON => super::ui::set_tray_icon(val as u8) as usize,
        prop::RF_FREQ..=0xFE => super::radio::radio_prop_set(id, val),
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}

pub unsafe fn op_sys_prop(a0: usize, a1: usize, _a2: usize) -> usize {
    use ::abi::{prop, sub::sys_prop};
    let id = a0 as u8;
    let mode = (a0 >> 8) as u8;
    if id >= 0xC0 {
        if let Some(cap) = required_live_cap(id)
            && !super::has_cap(cap)
        {
            return ::abi::Status::PermissionDenied.to_raw();
        }
        if mode != sys_prop::GET
            && id == prop::RF_TX
            && a1 != 0
            && !super::has_cap(::abi::Cap::RadioTx)
        {
            return super::radio::RF_TX_DENIED;
        }
        return match mode {
            sys_prop::GET => live_prop_get(id),
            sys_prop::SET => live_prop_set(id, a1),
            _ => ::abi::Status::InvalidArg.to_raw(),
        };
    }

    let cfg = crate::services::config_mut();
    let val = a1 as u8;
    match mode {
        sys_prop::GET => cfg.prop_get(id) as usize,
        sys_prop::SET => {
            let granted = crate::runtime::native_runner::active_native_caps();
            let allowed = prop::CONTROL_CAP
                .get((id >> 5) as usize)
                .is_some_and(|&cap| granted.contains(cap));
            usize::from(!(allowed && cfg.control_set(id, val)))
        }
        sys_prop::PREF => {
            if !super::has_cap(::abi::Cap::Preferences) {
                return ::abi::Status::PermissionDenied.to_raw();
            }
            usize::from(!cfg.prop_set(id, val))
        }
        _ => ::abi::Status::InvalidArg.to_raw(),
    }
}

pub unsafe fn op_sys_query(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::sys_query;
    match a0 as u8 {
        sys_query::INFO => unsafe { fill_sys_info(a1 as *mut KrxSysInfo) },
        sys_query::DEVICE_UID | sys_query::RTC_GET => {
            let is_uid = a0 as u8 == sys_query::DEVICE_UID;
            let n = if is_uid { 12 } else { 7 };
            let Some(dst) = (unsafe { ptr_slice_mut(a1 as *mut u8, n) }) else {
                return 1;
            };
            if is_uid {
                dst.copy_from_slice(&bsp::uid::read_mcu_uid());
            } else {
                dst.copy_from_slice(
                    &crate::services::rtc::now_civil(py32_hal::delay::millis()).to_abi_bytes(),
                );
            }
            0
        }
        sys_query::CRC32 | sys_query::CRC16 => {
            let Some(s) = (unsafe { ptr_slice(a1 as *const u8, (a2 as u16) as usize) }) else {
                return 0;
            };
            if a0 as u8 == sys_query::CRC32 {
                crypto::crc::CrcEngine::crc32(s) as usize
            } else {
                crypto::crc::CrcEngine::crc16_ccitt(s) as usize
            }
        }
        sys_query::RTC_SET => {
            if !super::has_cap(::abi::Cap::RealTimeClock) {
                return 1;
            }
            let now = py32_hal::delay::millis();
            let ok = if a2 == 1 {
                crate::services::rtc::sync_clock(
                    a1 as u32,
                    now,
                    kernel::service::rtc::TimeSource::Manual,
                )
            } else {
                let Some(src) = (unsafe { ptr_slice(a1 as *const u8, 7) }) else {
                    return 1;
                };
                let dt = kernel::service::rtc::CivilDateTime {
                    year: u16::from_le_bytes([src[0], src[1]]),
                    month: src[2],
                    day: src[3],
                    hour: src[4],
                    min: src[5],
                    sec: src[6],
                    weekday: 0,
                };
                crate::services::rtc::set_civil_time(&dt, now)
            };
            usize::from(!ok)
        }
        sys_query::FLUSH | sys_query::RELOAD | sys_query::RESET => {
            let sub = a0 as u8;
            if sub == sys_query::RESET && !super::has_cap(::abi::Cap::Preferences) {
                return 1;
            }
            let cfg = crate::services::config_mut();
            let st = crate::services::storage_mut();
            match sub {
                sys_query::FLUSH => usize::from(cfg.flush_dirty(st).is_err()),
                sys_query::RELOAD => {
                    cfg.reload_from_storage(st);
                    0
                }
                _ => usize::from(cfg.reset_all_to_defaults(st).is_err()),
            }
        }
        _ => 1,
    }
}

pub unsafe fn op_sys_ctl(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::sys_ctl;
    match a0 as u8 {
        sys_ctl::DELAY_MS => {
            let mut rem = a1 as u32;
            while rem > 0 {
                let step = rem.min(8);
                bsp::Board::wdt_feed();
                crate::services::tick_tones_on(
                    crate::services::radio_mut(),
                    py32_hal::delay::millis(),
                );
                py32_hal::delay::delay_ms(step);
                rem -= step;
            }
            0
        }
        sys_ctl::DELAY_US => {
            py32_hal::delay::delay_us(a1 as u32);
            0
        }
        sys_ctl::EVENT => {
            if ((a0 >> 8) & 0xFF) == 0 {
                post_event_id(a1 as u32)
            } else {
                let len = (a1 >> 16) as u8;
                let b0 = if len > 0 {
                    unsafe { ptr_slice(a2 as *const u8, 1) }.map_or(0, |s| s[0] as u32)
                } else {
                    0
                };
                let topic = a1 as u16;
                post_event_id(((topic & 0xFF) as u32) | (b0 << 8) | (((topic >> 8) as u32) << 16))
            }
        }
        sys_ctl::REBOOT => {
            if !super::has_cap(::abi::Cap::PowerManage) {
                return ::abi::Status::PermissionDenied.to_raw();
            }
            kernel::power::PowerControl::reboot_with(kernel::power::RebootMode::from_u8(a1 as u8));
        }
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}

pub unsafe fn op_sys_div(a0: usize, a1: usize, a2: usize) -> usize {
    let (q, r) = py32_hal::div::udivmod(a0 as u32, a1 as u32);
    if let Some(dst) = unsafe { ptr_ref_mut(a2 as *mut u32) } {
        *dst = r;
    }
    q as usize
}

pub unsafe fn op_sys_sec(a0: usize, a1: usize, a2: usize) -> usize {
    unsafe { dispatch_sys_sec(a0 as u8, a1, a2) }
}

// ── Lean Process, Service & Execution Dispatch (`Op::ProcCtl`, `Op::ProcExec`) ──

#[inline(never)]
unsafe fn fill_proc_info(index: u8, out_info: *mut KrxProcInfo) -> usize {
    let Some(info) = (unsafe { ptr_ref_mut(out_info) }) else {
        return 1;
    };
    let (_, Some(slot)) = active_slot_scan(index) else {
        return 1;
    };
    unsafe {
        core::ptr::write_bytes(info as *mut KrxProcInfo, 0, 1);
        info.pid = slot.pid.0;
        info.app_id = slot.app_id;
        info.state = slot.state as u8;
        info.priority = slot.priority as u8;
        info.memory_bytes = slot.mem_bytes;
        let src = slot.name.as_bytes();
        let len = src.len().min(info.name.len());
        core::ptr::copy_nonoverlapping(src.as_ptr(), info.name.as_mut_ptr(), len);
        info.exec_type = slot.exec_type as u8;

        let is_core = slot.app_id as usize == crate::apps::APP_ID_LAUNCHER
            || slot.exec_type == kernel::proc::ExecType::StaticFirmware;
        let mut pflags = if is_core {
            kernel::proc::abi::KRX_PROC_FLAG_PERSISTENT
        } else {
            kernel::proc::abi::KRX_PROC_FLAG_KILLABLE
        };
        if slot.state == kernel::proc::ProcState::Suspended {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_SUSPENDED;
        } else if slot.state == kernel::proc::ProcState::Running {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_FOREGROUND;
        }
        if crate::orchestrator::lease_manager().has_owner(slot.pid) {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_HAS_LEASE;
        }
        info.flags = pflags;
        info.stack_watermark = slot.health.stack_watermark_bytes();
        info.page_faults = slot.health.page_faults.min(255) as u8;
        info.fault_count = slot.health.faults;
    }
    0
}

#[inline(never)]
unsafe fn op_proc_kill_or_launch(is_kill: bool, target: u8, a1: usize) -> usize {
    if !super::has_cap(::abi::Cap::TaskControl) {
        return 2;
    }
    if is_kill {
        let is_fg = crate::orchestrator::proc_table()
            .find(kernel::proc::Pid(target))
            .is_some_and(|p| p.state == kernel::proc::ProcState::Running);
        if !crate::orchestrator::reap_pid_resources(target) {
            return 1;
        }
        if is_fg {
            post_shortcut(crate::apps::Shortcut::CloseApp);
        }
        return 0;
    }
    let plen = target as usize;
    if plen == 0 {
        crate::orchestrator::sink_modal_keys();
        post_shortcut(crate::apps::Shortcut::CloseApp);
        return 0;
    }
    if plen > 31 {
        return 1;
    }
    let Some(path) = (unsafe { parse_str(a1 as *const u8, plen) }) else {
        return 1;
    };
    if !path.starts_with("/apps/") {
        return 1;
    }
    #[cfg(feature = "krx_native")]
    {
        let caller = super::super::native_runner::active_pkg_path();
        if !caller.is_empty() && caller != path {
            let nav = take_ipc_nav_slice();
            crate::orchestrator::push_krx_return(caller, nav);
        }
    }
    crate::orchestrator::sink_modal_keys();
    unsafe { (*core::ptr::addr_of_mut!(PENDING_LAUNCH)).set(path) };
    post_shortcut(crate::apps::Shortcut::LaunchPendingPkg);
    0
}

pub unsafe fn op_proc_ctl(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::proc_ctl;
    use kernel::proc::{LeaseKind, Pid};

    let sub = a0 as u8;
    let target = (a0 >> 8) as u8;
    match sub {
        proc_ctl::INFO => unsafe { fill_proc_info(target, a1 as *mut KrxProcInfo) },
        proc_ctl::MEM => {
            let slot = super::super::native_runner::slot_ref();
            if !slot.is_loaded {
                return 1;
            }
            let Some(out_desc) =
                (unsafe { ptr_ref_mut(a1 as *mut kernel::proc::MemoryRegionDescriptor) })
            else {
                return 1;
            };
            if let Some(rk) = kernel::proc::RegionKind::from_u8(target)
                && let Some(desc) = slot.query_region(rk)
            {
                *out_desc = desc;
                0
            } else {
                1
            }
        }
        proc_ctl::LEASE => {
            let Some(kind) = LeaseKind::from_u8(target & 0x7F) else {
                return 1;
            };
            let pid = Pid(active_caller_pid());
            let mgr = crate::orchestrator::lease_manager_mut();
            let res = if (target & 0x80) != 0 {
                mgr.acquire(pid, kind, a1 as u32, py32_hal::delay::millis())
            } else {
                mgr.release(pid, kind)
            };
            usize::from(res.is_err())
        }
        proc_ctl::FIND => {
            if let Some(name_str) = unsafe { parse_str(a1 as *const u8, (target as usize).min(16)) }
                && let Some(pcb) = crate::orchestrator::proc_table_mut().find_by_name(name_str)
            {
                return pcb.pid.0 as usize;
            }
            0
        }
        proc_ctl::SVC_REG | proc_ctl::SVC_RES | proc_ctl::SVC_REL => {
            let iface = (a0 >> 8) as u16;
            let reg = service_registry_mut();
            match sub {
                proc_ctl::SVC_REG => usize::from(!reg.register(
                    iface,
                    a1 as u16,
                    Pid(active_caller_pid()),
                    a2,
                    false,
                )),
                proc_ctl::SVC_RES => reg.resolve(iface, a1 as u16).unwrap_or(0),
                _ => usize::from(!reg.release(iface)),
            }
        }
        proc_ctl::KILL | proc_ctl::LAUNCH_PKG => unsafe {
            op_proc_kill_or_launch(sub == proc_ctl::KILL, target, a1)
        },
        proc_ctl::WAIT_MASK => {
            let pid = Pid(active_caller_pid());
            usize::from(!super::super::background::BgManager::set_wait_mask(
                pid, target, a1 as u16,
            ))
        }
        _ => 1,
    }
}

pub unsafe fn op_proc_exec(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::proc_exec;
    let sub = a0 as u8;
    #[cfg(feature = "krx_paged")]
    {
        match sub {
            proc_exec::PAGED_CALL => {
                super::super::native_runner::krx_call_paged(a1 as u16, (a1 >> 16) as u16, a2 as u16)
            }
            proc_exec::PAGED_RET => super::super::native_runner::krx_return_thunk(),
            proc_exec::PAGED_FAULT => {
                super::super::native_runner::krx_page_fault(a1 as u16, a2 as u16)
            }
            proc_exec::CALL_VFP => super::super::native_runner::krx_call_vfp(a1 as u32, a2 as u16),
            _ => 0,
        }
    }
    #[cfg(not(feature = "krx_paged"))]
    {
        let _ = (sub, a1, a2);
        0
    }
}

/// Dedicated handoff kind for 16 B caller `NavFrame` bookmarks (isolated from `HANDOFF_REQ`/`RES`).
pub const HANDOFF_KIND_NAV: u8 = 0x4E; // 'N'

#[repr(C)]
struct IpcHandoffState {
    kind: u8,
    len: u8,
    nav_len: u8,
    _pad: u8,
    nav: [u8; 16],
    buf: [u8; 96],
}

static mut IPC_HANDOFF: IpcHandoffState = IpcHandoffState {
    kind: 0,
    len: 0,
    nav_len: 0,
    _pad: 0,
    nav: [0; 16],
    buf: [0; 96],
};

pub fn take_ipc_nav_slice() -> &'static [u8] {
    unsafe {
        let st = &mut *core::ptr::addr_of_mut!(IPC_HANDOFF);
        let n = (st.nav_len as usize).min(16);
        st.nav_len = 0;
        &st.nav[..n]
    }
}

pub fn restore_ipc_nav(nav: &[u8]) {
    let n = nav.len().min(16);
    unsafe {
        let st = &mut *core::ptr::addr_of_mut!(IPC_HANDOFF);
        st.nav[..n].copy_from_slice(&nav[..n]);
        st.nav_len = n as u8;
    }
}

pub unsafe fn op_ipc(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::ipc;
    let sub = a0 as u8;
    match sub {
        ipc::HANDOFF_PUT | ipc::HANDOFF_TAKE => {
            let kind = (a0 >> 8) as u8;
            let is_nav = kind == HANDOFF_KIND_NAV;
            let st = unsafe { &mut *core::ptr::addr_of_mut!(IPC_HANDOFF) };
            let (buf, len_slot): (&mut [u8], &mut u8) = if is_nav {
                (&mut st.nav, &mut st.nav_len)
            } else {
                (&mut st.buf, &mut st.len)
            };
            if sub == ipc::HANDOFF_PUT {
                let n = a2.min(buf.len());
                if n > 0 {
                    let Some(src) = (unsafe { ptr_slice(a1 as *const u8, n) }) else {
                        return 1;
                    };
                    buf[..n].copy_from_slice(src);
                }
                *len_slot = n as u8;
                if !is_nav {
                    st.kind = if n > 0 { kind } else { 0 };
                }
                0
            } else {
                let cur_len = *len_slot as usize;
                if cur_len == 0 || (!is_nav && kind != 0 && st.kind != kind) {
                    return 0;
                }
                if a1 == 0 {
                    return cur_len;
                }
                let n = cur_len.min(a2);
                let Some(dst) = (unsafe { ptr_slice_mut(a1 as *mut u8, n) }) else {
                    return 0;
                };
                dst.copy_from_slice(&buf[..n]);
                *len_slot = 0;
                n
            }
        }
        ipc::SEND | ipc::CALL => {
            let Some(m) = (unsafe { ptr_ref(a1 as *const KrxIpcMessage) }) else {
                return 1;
            };
            let caller = active_caller_pid();
            if sub == ipc::SEND {
                let sender = if m.sender_pid == 0 { caller } else { m.sender_pid };
                if ipc_channel_mut().send_from(m, sender) {
                    super::super::background::BgManager::notify_pid(
                        m.target_pid,
                        ::abi::sub::wake::IPC,
                    );
                    post_sys_event(m.target_pid, (m.msg_type & 0xFF) as u8, m.seq);
                    0
                } else {
                    1
                }
            } else {
                let Some(resp) = (unsafe { ptr_ref_mut(a2 as *mut KrxIpcMessage) }) else {
                    return 1;
                };
                if super::super::background::BgManager::active_bg_slot().is_some()
                    || kernel::sys::SystemDiagnostics::stack_margin_bytes() < 256
                {
                    return 1;
                }
                let Some(slot_idx) =
                    super::super::background::BgManager::find_slot_by_pid(m.target_pid)
                else {
                    return 1;
                };
                if !ipc_channel_mut().send_from(m, caller) {
                    return 1;
                }
                let ev = kernel::proc::abi::KrxEvent {
                    kind: kernel::proc::abi::KRX_EV_TICK,
                    key: 0,
                    flags: ::abi::sub::wake::IPC,
                    reserved: 0,
                    payload: ::abi::sub::wake::IPC as u32,
                };
                let _ = super::super::background::BgManager::invoke_slot_op(
                    slot_idx,
                    kernel::proc::abi::KRX_OP_EVENT,
                    &raw const ev as *const (),
                );
                usize::from(!ipc_channel_mut().poll_into(caller, resp))
            }
        }
        ipc::RECV => {
            let Some(out) = (unsafe { ptr_ref_mut(a1 as *mut KrxIpcMessage) }) else {
                return 1;
            };
            usize::from(!ipc_channel_mut().poll_into(active_caller_pid(), out))
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{Cap, CapabilitySet, Op, sub};

    #[test]
    fn proc_ctl_launch_pkg_bounds_and_prefix() {
        let _ = take_pending_launch_path();
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty().with(Cap::TaskControl);

        // Empty path closes the current app gracefully (returns 0 without queuing a pending launch).
        let empty = b"";
        assert_eq!(
            unsafe {
                op_proc_ctl(
                    sub::proc_ctl::LAUNCH_PKG as usize,
                    empty.as_ptr() as usize,
                    0,
                )
            },
            0
        );
        assert!(take_pending_launch_path().is_none());

        let too_long = b"/apps/abcdefghijklmnopqrstuvwxyz";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (too_long.len() << 8);
        assert_eq!(unsafe { op_proc_ctl(a0, too_long.as_ptr() as usize, 0) }, 1);
        assert!(take_pending_launch_path().is_none());

        let bad_prefix = b"/user/settings.krx";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (bad_prefix.len() << 8);
        assert_eq!(
            unsafe { op_proc_ctl(a0, bad_prefix.as_ptr() as usize, 0) },
            1
        );
        assert!(take_pending_launch_path().is_none());

        let max_valid = b"/apps/abcdefghijklmnopqrstu.krx";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (max_valid.len() << 8);
        assert_eq!(
            unsafe { op_proc_ctl(a0, max_valid.as_ptr() as usize, 0) },
            0
        );
        assert_eq!(
            take_pending_launch_path(),
            Some("/apps/abcdefghijklmnopqrstu.krx")
        );
        assert!(take_pending_launch_path().is_none());
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn sys_query_reset_and_sys_sec_enforce_preferences_cap() {
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty();

        assert_eq!(
            ::abi::missing_caps(Op::SysSec.id(), slot.caps.raw()),
            Some(1u32 << Cap::Preferences.bit())
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::SysQuery.u32_id(),
                    sub::sys_query::RESET as usize,
                    0,
                    0,
                )
            },
            1
        );
        slot.caps = CapabilitySet::empty().with(Cap::Preferences);
        assert_eq!(
            ::abi::missing_caps(Op::SysSec.id(), slot.caps.raw()),
            Some(0)
        );
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn ipc_handoff_fuzz_roundtrip_peek_clear_and_kind_isolation() {
        let mut src = [0u8; 256];
        let mut dst = [0u8; 256];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(73).wrapping_add(19);
        }

        // Fuzz lengths across 0..=255 (verifying 96 B clamp, peek, wrong-kind preservation, atomic take)
        for &len in &[0usize, 1, 6, 37, 95, 96, 128, 220, 255] {
            let kind = ((len & 0x7F) as u8).max(1);
            let put_rc = unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_PUT as usize) | ((kind as usize) << 8),
                    src.as_ptr() as usize,
                    len,
                )
            };
            assert_eq!(put_rc, 0);
            let expected = len.min(96);
            // Wrong kind must NOT consume or return data
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | (((kind ^ 0xFF) as usize) << 8),
                        dst.as_mut_ptr() as usize,
                        dst.len(),
                    )
                },
                0
            );
            // Null dst performs non-destructive peek
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                        0,
                        0,
                    )
                },
                expected
            );
            // Matching take atomically copies and clears mailbox
            dst.fill(0);
            let got = unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                    dst.as_mut_ptr() as usize,
                    dst.len(),
                )
            };
            assert_eq!(got, expected);
            assert_eq!(&dst[..expected], &src[..expected]);
            // Second take must observe empty mailbox
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                        dst.as_mut_ptr() as usize,
                        dst.len(),
                    )
                },
                0
            );
        }
    }

    #[test]
    fn sunk_modal_keys_absorb_held_and_released_exit_without_leaking() {
        use kernel::event::{Event, KeyCode, KeyState};
        crate::orchestrator::clear_sunk_keys();
        crate::orchestrator::sink_modal_keys();
        // Trailing Held and Released on Exit/Menu must be absorbed
        assert!(crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        }));
        assert!(crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        }));
        // Subsequent fresh Pressed on Exit must pass through cleanly
        assert!(!crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        }));
        crate::orchestrator::clear_sunk_keys();
    }
}
