//! RigWire v2 `CH_CONTROL` (`0x01`): Universal Resource Handle RPC (`GET`, `SET`, `INVOKE`, `STREAM`).

use super::{dispatch_wire_hook, require_write_auth};
use crate::hardware::SystemHardware;
use abi::Status;
use kernel::event::{Event, KeyCode, KeyState};
use kernel::service::{PowerService, SerialPort};
use kernel::wire::*;

fn active_radio_slot<'a>(
    hw: &'a SystemHardware<'_>,
    instance: u8,
) -> (
    kernel::service::radio::VfoSlot,
    &'a kernel::service::radio::ChannelRecord,
) {
    use kernel::service::radio::VfoSlot;
    let slot = match instance {
        RADIO_INSTANCE_VFO_A => VfoSlot::VfoA,
        RADIO_INSTANCE_VFO_B => VfoSlot::VfoB,
        _ => hw.radio.active_vfo,
    };
    (slot, hw.radio.slot(slot))
}

/// Universal authenticated debug peek/poke (`DOMAIN_SYSTEM`, `instance = space`, `FACET_SYS_DEBUG`).
#[cfg(feature = "debug_wire")]
#[inline(never)]
fn handle_sys_debug(
    space: u8,
    is_write: bool,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
) -> Result<(), Status> {
    if !hw.wire.session.is_active() {
        return Err(Status::BadSession);
    }
    if !hw.wire.session.is_authenticated {
        return Err(Status::PermissionDenied);
    }
    require_write_auth(hw)?;
    let addr = c.rd_u32()?;
    let len = if is_write {
        c.inp.len()
    } else {
        (c.rd_u16()? as usize).min(c.max_out.saturating_sub(c.pos))
    };
    match space {
        0 => {
            #[cfg(target_arch = "arm")]
            {
                const RANGES: [(u32, u32); 5] = [
                    (0x0800_0000, 0x0802_0000),
                    (0x1FFF_0000, 0x1FFF_4000),
                    (0x2000_0000, 0x2000_4000),
                    (0x4000_0000, 0x6000_0000),
                    (0xE000_0000, 0xE001_0000),
                ];
                let allowed = if is_write { &RANGES[2..] } else { &RANGES[..] };
                let end = addr.checked_add(len as u32).ok_or(Status::InvalidArg)?;
                if !allowed.iter().any(|&(lo, hi)| addr >= lo && end <= hi) {
                    return Err(Status::SafetyBlocked);
                }
                let step = if ((addr | len as u32) & 3) == 0 { 4 } else { 1 };
                let mut off = 0usize;
                while off < len {
                    let p = (addr as usize) + off;
                    if is_write {
                        let v = c.rd_le(step)?;
                        unsafe {
                            if step == 4 {
                                (p as *mut u32).write_volatile(v);
                            } else {
                                (p as *mut u8).write_volatile(v as u8);
                            }
                        }
                    } else {
                        let v = unsafe {
                            if step == 4 {
                                (p as *const u32).read_volatile()
                            } else {
                                (p as *const u8).read_volatile() as u32
                            }
                        };
                        c.wr_le(v, step);
                    }
                    off += step;
                }
            }
            #[cfg(not(target_arch = "arm"))]
            {
                let _ = (addr, len);
                return Err(Status::Unsupported);
            }
        }
        1 => {
            if is_write {
                return Err(Status::SafetyBlocked);
            }
            if addr == 0xFFFF_FFFF {
                c.wr_u32(hw.filesystem.dev.read_jedec_id());
            } else {
                let dst = c.out_slice_mut(len);
                let n = dst.len();
                hw.filesystem
                    .dev
                    .read_data(addr, dst)
                    .map_err(|_| Status::IoError)?;
                c.pos += n;
            }
        }
        #[cfg(feature = "radio")]
        2 => {
            let count = (len >> 1).min(128usize.saturating_sub(addr as usize));
            for i in 0..count {
                let reg = (addr as u8) + (i as u8);
                if is_write {
                    if !hw.radio.write_diag_reg(reg, c.rd_u16()?) {
                        return Err(Status::SafetyBlocked);
                    }
                } else {
                    c.wr_u16(hw.radio.read_diag_reg(reg));
                }
            }
        }
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}

#[inline(always)]
fn put_packed<T>(c: &mut WireCursor<'_>, v: &T) {
    c.put(unsafe {
        core::slice::from_raw_parts((v as *const T).cast::<u8>(), core::mem::size_of::<T>())
    });
}

#[inline(never)]
fn on_handle_get(
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
) -> Result<(), Status> {
    match handle.domain {
        DOMAIN_SYSTEM => match handle.facet {
            FACET_SYS_IDENTITY => {
                #[repr(C, packed)]
                struct SysIdentityWire {
                    serial: u64,
                    mac: [u8; 6],
                    cf: [u8; 14],
                    is_auth: u8,
                    uid: [u8; 12],
                }
                let mut cf = [0u8; 15];
                let mut mac = [0u8; 6];
                let serial = bsp::uid::fill_device_identity(&mut mac, &mut cf);
                let is_auth = hw.wire.session.is_authenticated;
                let mut out = SysIdentityWire {
                    serial,
                    mac,
                    cf: [0u8; 14],
                    is_auth: is_auth as u8,
                    uid: [0u8; 12],
                };
                out.cf.copy_from_slice(&cf[..14]);
                if is_auth {
                    out.uid = bsp::uid::read_mcu_uid();
                }
                put_packed(c, &out);
            }
            FACET_SYS_METRICS => {
                #[repr(C, packed)]
                struct SysMetricsWire {
                    uptime_ms: u32,
                    sysclk_hz: u32,
                    batt_mv: u16,
                    fields: [u8; 14],
                }
                let bk_gpio = hw.radio.read_gpio_state();
                let status_led = if bk_gpio == 0xFFFF {
                    0
                } else {
                    (bk_gpio & 3) as u8
                };
                let disp = &crate::master_config_ref().display;
                let pwr = crate::services::power();
                let rgb = drivers::backlight::current_rgb_bytes();
                let bk = bk_gpio.to_le_bytes();
                let m = SysMetricsWire {
                    uptime_ms: now,
                    sysclk_hz: py32_hal::rcc::sysclk_hz(),
                    batt_mv: pwr.battery_voltage_mv(),
                    fields: [
                        pwr.battery_percentage(),
                        hw.orchestrator.active_app_id() as u8,
                        hw.orchestrator.is_keypad_locked() as u8,
                        bsp::pins::FLASHLIGHT.is_high() as u8,
                        status_led,
                        bk[0],
                        bk[1],
                        crate::system::is_headless() as u8,
                        drivers::backlight::current_level_10(),
                        disp.contrast,
                        disp.inverted,
                        rgb[0],
                        rgb[1],
                        rgb[2],
                    ],
                };
                put_packed(c, &m);
            }
            FACET_SYS_CALIBRATION => {
                #[repr(C, packed)]
                struct SysCalibWire {
                    valid: u8,
                    xtal_low: u16,
                    batt_calib: u16,
                }
                let calib = crate::calibration_mut();
                let out = SysCalibWire {
                    valid: (calib.is_valid() && calib.is_device_bound()) as u8,
                    xtal_low: calib.xtal_freq_low() as u16,
                    batt_calib: calib.battery_calib_const(),
                };
                put_packed(c, &out);
            }
            FACET_SYS_AUDIO => {
                let dst = c.out_slice_mut(64);
                c.pos += crate::system::drain_headless_notes(dst);
            }
            #[cfg(feature = "debug_wire")]
            FACET_SYS_DEBUG => handle_sys_debug(handle.instance, false, c, hw)?,
            _ => return Err(Status::Unsupported),
        },
        DOMAIN_RADIO => {
            let (slot, ch) = active_radio_slot(hw, handle.instance);
            match handle.facet {
                FACET_RADIO_TUNING => {
                    #[repr(C, packed)]
                    struct RadioTuningWire {
                        freq_hz: u32,
                        step_hz: u32,
                        active_vfo: u8,
                    }
                    let out = RadioTuningWire {
                        freq_hz: ch.effective_rx_freq().raw(),
                        step_hz: ch.step_setting().in_hz(),
                        active_vfo: hw.radio.active_vfo as u8,
                    };
                    put_packed(c, &out);
                }
                FACET_RADIO_MODULATION => {
                    #[repr(C, packed)]
                    struct RadioModWire {
                        modulation: u8,
                        bw_hz: u32,
                    }
                    let out = RadioModWire {
                        modulation: ch.modulation,
                        bw_hz: ch.bandwidth().in_hz(),
                    };
                    put_packed(c, &out);
                }
                FACET_RADIO_SQUELCH => {
                    let rv = crate::services::radio::radio_view();
                    let r = rv.raw_rssi.to_le_bytes();
                    c.put(&[ch.squelch_level, r[0], r[1], rv.is_rx_open() as u8]);
                }
                FACET_RADIO_TRANSMIT => {
                    c.put(&[hw.radio.is_slot_tx(slot) as u8, ch.power_level() as u8]);
                }
                FACET_RADIO_DIGITAL => c.zeroes(2),
                _ => return Err(Status::Unsupported),
            }
        }
        DOMAIN_UI => match handle.facet {
            FACET_UI_SURFACE => c.put(&[128, 0, 64, 0, 1, 0, 4]),
            FACET_UI_MODAL => {
                let modal = crate::orchestrator::compositor::active_modal_mut();
                c.put(&[modal.is_active() as u8, modal.tag]);
            }
            FACET_UI_VIEW => c.wr_u8(hw.orchestrator.active_app_id() as u8),
            _ => return Err(Status::Unsupported),
        },
        DOMAIN_APP => match handle.facet {
            FACET_APP_LIFECYCLE => c.wr_u8(hw.orchestrator.active_app_id() as u8),
            FACET_APP_REGISTRY => c.wr_u8(crate::AppRegistry::app_count() as u8),
            _ => return Err(Status::Unsupported),
        },
        DOMAIN_INPUT if handle.facet == FACET_INPUT_LOCK => {
            c.wr_u8(hw.orchestrator.is_keypad_locked() as u8);
        }
        DOMAIN_CONFIG => {
            if handle.instance > 5 {
                return Err(Status::InvalidArg);
            }
            c.put(crate::master_config_ref().config_bytes(handle.instance as usize));
        }
        DOMAIN_STORAGE => {
            #[repr(C, packed)]
            struct StorageStatsWire {
                active_files: u16,
                used_sectors: u16,
                free_sectors: u16,
                deleted_sectors: u16,
                wear_cycles: u32,
                total_sectors: u16,
            }
            let s = hw.filesystem.stats();
            let out = StorageStatsWire {
                active_files: s.active_files,
                used_sectors: s.used_sectors,
                free_sectors: s.free_sectors,
                deleted_sectors: s.deleted_sectors,
                wear_cycles: s.wear_cycles,
                total_sectors: s.total_sectors,
            };
            put_packed(c, &out);
        }
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}

#[inline(never)]
fn handle_resource_set(
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
) -> Result<(), Status> {
    #[cfg(feature = "debug_wire")]
    if handle.domain == DOMAIN_SYSTEM && handle.facet == FACET_SYS_DEBUG {
        return handle_sys_debug(handle.instance, true, c, hw);
    }
    #[cfg(feature = "krx_native")]
    if handle.domain == DOMAIN_SYSTEM && handle.facet == FACET_SYS_NOTIFY {
        let (op, arg) = if c.inp.len() == core::mem::size_of::<::abi::KrxNotify>() {
            (::abi::NOTIFY_OP_POST, c.inp.as_ptr() as *const ())
        } else if c.inp.len() == 2 {
            (
                ::abi::NOTIFY_OP_DISMISS,
                u16::from_le_bytes([c.inp[0], c.inp[1]]) as usize as *const (),
            )
        } else {
            return Err(Status::BadLength);
        };
        let _ = crate::runtime::syscall::service::dispatch_kernel_hook(::abi::SVC_NOTIFY, op, arg);
        return Ok(());
    }
    if (handle.domain == DOMAIN_SYSTEM && handle.facet == FACET_SYS_METRICS)
        || (handle.domain == DOMAIN_INPUT && handle.facet == FACET_INPUT_LOCK)
    {
        if handle.domain == DOMAIN_INPUT || !c.inp.is_empty() {
            let locked = c.rd_u8()? != 0;
            let _ = crate::runtime::syscall::service::live_prop_set(
                ::abi::prop::KEY_LOCKED,
                locked as usize,
            );
        }
        return Ok(());
    }
    match handle.domain {
        DOMAIN_RADIO => {
            let (slot, _) = active_radio_slot(hw, handle.instance);
            match handle.facet {
                FACET_RADIO_TUNING => {
                    if c.inp.is_empty() {
                        hw.radio.select_vfo(slot);
                    } else {
                        let freq_hz = c.rd_u32()?;
                        if !(18_000_000..=1_300_000_000).contains(&freq_hz) {
                            return Err(Status::InvalidArg);
                        }
                        hw.radio.tune(slot, freq_hz, None, None);
                    }
                }
                FACET_RADIO_MODULATION | FACET_RADIO_SQUELCH => {
                    let v = c.rd_u8()?;
                    if handle.facet == FACET_RADIO_MODULATION {
                        hw.radio.set_modulation(
                            slot,
                            kernel::service::radio::ModulationMode::from_u8(v),
                        );
                    } else {
                        hw.radio.set_squelch(slot, v);
                    }
                }
                FACET_RADIO_TRANSMIT => {
                    let tx = c.rd_u8()? != 0;
                    if crate::runtime::syscall::radio::radio_prop_set(
                        ::abi::prop::RF_TX,
                        usize::from(tx),
                    ) != 0
                    {
                        return Err(Status::SafetyBlocked);
                    }
                    crate::system::set_wire_tx(hw.radio.is_tx());
                }
                FACET_RADIO_DIGITAL => {
                    let offset_dhz = c.rd_u16()? as i16;
                    hw.radio.set_fine_offset(slot, offset_dhz);
                }
                _ => return Err(Status::Unsupported),
            }
            Ok(())
        }
        DOMAIN_INPUT => match handle.facet {
            FACET_INPUT_KEY => {
                let code = KeyCode::from_u8(c.rd_u8()?).ok_or(Status::InvalidArg)?;
                let state = [KeyState::Pressed, KeyState::Held, KeyState::Released]
                    [c.inp.first().copied().unwrap_or(0).min(2) as usize];
                crate::system::enqueue_event(Event::Key { code, state });
                Ok(())
            }
            FACET_INPUT_TEXT => {
                let lim = c.inp.len().min(32);
                let bytes = &c.inp[..lim];
                let mut i = 0usize;
                while i < lim {
                    let (cp, step) = gfx::text::decode_utf8_at(bytes, i);
                    i += step;
                    if (cp >= 0x20 || matches!(cp, 0x08 | 0x09 | 0x0A | 0x0D | 0x1B | 0x7F))
                        && let Some(ch) = char::from_u32(cp)
                    {
                        crate::system::enqueue_event(Event::Char(ch));
                    }
                }
                Ok(())
            }
            FACET_INPUT_ENCODER => {
                let delta = c.rd_u8()? as i8;
                if delta != 0 {
                    crate::system::enqueue_event(Event::Encoder(delta));
                }
                Ok(())
            }
            _ => Err(Status::Unsupported),
        },
        DOMAIN_CONFIG => {
            if handle.instance > 5 {
                return Err(Status::InvalidArg);
            }
            let idx = handle.instance as usize;
            let mcfg = crate::master_config();
            let dest = mcfg.config_bytes_mut(idx);
            if c.inp.len() != dest.len() {
                return Err(Status::BadLength);
            }
            if c.inp[0] != crate::config::MasterConfig::domain_version(idx) {
                return Err(Status::IncompatibleAbi);
            }
            dest.copy_from_slice(c.inp);
            mcfg.mark_domain_dirty(idx);
            mcfg.sanitize();
            let _ = mcfg.flush_dirty(hw.filesystem);
            Ok(())
        }
        _ => Err(Status::Unsupported),
    }
}

#[inline(never)]
fn handle_resource_invoke(
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
) -> Result<(), Status> {
    let action_id = c.rd_u16()?;
    c.wr_u16(action_id);
    let arg = c.inp.first().copied().unwrap_or(0);
    let toggle_mode = c.inp.first().copied().unwrap_or(2);
    match (handle.domain, action_id) {
        (DOMAIN_SYSTEM, ACTION_SYS_REBOOT) => {
            hw.wire.port.flush();
            kernel::power::PowerControl::reboot_with(kernel::power::RebootMode::from_u8(arg));
        }
        (DOMAIN_SYSTEM, ACTION_SYS_FLASHLIGHT) | (DOMAIN_INPUT, ACTION_INPUT_LOCK_TOGGLE) => {
            let (prop_id, mode) = if handle.domain == DOMAIN_SYSTEM {
                (::abi::prop::FLASHLIGHT, toggle_mode)
            } else {
                (::abi::prop::KEY_LOCKED, 2)
            };
            let _ = crate::runtime::syscall::service::live_prop_set(prop_id, mode as usize);
        }
        (DOMAIN_SYSTEM, ACTION_SYS_HEADLESS) => {
            let enable = match toggle_mode {
                0 => false,
                1 => true,
                _ => !crate::system::is_headless(),
            };
            crate::system::set_headless(hw, enable);
            c.wr_u8(enable as u8);
        }
        (DOMAIN_RADIO, ACTION_RADIO_VFO_TOGGLE) => {
            hw.radio.toggle_vfo();
        }
        (DOMAIN_UI, ACTION_MODAL_DISMISS) => {
            crate::orchestrator::compositor::active_modal_mut().dismiss();
        }
        (DOMAIN_UI, ACTION_MODAL_CONFIRM | ACTION_MODAL_CANCEL | ACTION_VIEW_LAUNCHER)
        | (DOMAIN_APP, ACTION_APP_KILL) => {
            let (code, state) = match (handle.domain, action_id) {
                (DOMAIN_UI, ACTION_MODAL_CONFIRM) => (KeyCode::Menu, KeyState::Pressed),
                (DOMAIN_UI, ACTION_MODAL_CANCEL) => (KeyCode::Exit, KeyState::Pressed),
                _ => (KeyCode::Exit, KeyState::Held),
            };
            crate::system::enqueue_event(Event::Key { code, state });
        }
        (DOMAIN_APP, ACTION_APP_LAUNCH) => {
            if (arg as usize) >= crate::AppRegistry::app_count() {
                return Err(Status::InvalidArg);
            }
            crate::system::enqueue_event(Event::Sys(crate::apps::Shortcut::LaunchApp(arg).into()));
        }
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}

#[inline(never)]
pub(super) fn handle_control_service(
    opcode: u8,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
) -> Option<Status> {
    if opcode.wrapping_sub(OP_HANDLE_GET) > (OP_HANDLE_STREAM - OP_HANDLE_GET) {
        return None;
    }
    let Ok(hdr) = c.take(4) else {
        return Some(Status::BadLength);
    };
    let handle = ResourceHandle {
        domain: hdr[0],
        instance: hdr[1],
        facet: u16::from_le_bytes([hdr[2], hdr[3]]),
    };
    c.put(hdr);

    let res = match opcode {
        OP_HANDLE_SET | OP_HANDLE_INVOKE => require_write_auth(hw).and_then(|()| {
            if opcode == OP_HANDLE_SET {
                handle_resource_set(handle, c, hw)
            } else {
                handle_resource_invoke(handle, c, hw)
            }
        }),
        OP_HANDLE_GET => on_handle_get(handle, c, hw, now),
        OP_HANDLE_STREAM if handle.domain == DOMAIN_UI && handle.facet == FACET_UI_SURFACE => {
            stream_framebuffer(crate::system_canvas().buffer_flat(), c)
        }
        OP_HANDLE_STREAM => Err(Status::Unsupported),
        _ => return None,
    };
    let final_st = match res {
        Ok(()) => Status::Ok,
        Err(Status::Unsupported) => dispatch_wire_hook(
            if opcode == OP_HANDLE_STREAM {
                ::abi::hook::WIRE_STREAM
            } else {
                ::abi::hook::WIRE_CONTROL
            },
            ((CH_CONTROL as u16) << 8) | (opcode as u16),
            handle,
            c,
        )
        .unwrap_or(Status::Unsupported),
        Err(e) => e,
    };
    Some(final_st)
}
