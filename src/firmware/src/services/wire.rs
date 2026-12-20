//! Thin Firmware RigWire v2 Adapter.
//!
//! Delegates framing, `WireCursor`, and `CH_DATA` (`KernFS` `Fd` transfers + sector-hash sync)
//! to `kernel::wire`, routing `CH_CONTROL` over `abi::prop`, `RadioView`, and `MasterConfig`.

use crate::hardware::SystemHardware;
use abi::Status;
use kernel::event::{Event, KeyCode, KeyState};
use kernel::service::{PowerService, SerialPort};
use kernel::wire::*;

pub static mut CURRENT_TRANSFER: ActiveTransfer = ActiveTransfer::empty();
static mut NEXT_TRANSFER_ID: u16 = 0;
pub static mut ACTIVE_SUBSCRIPTION: EventSubscription = EventSubscription::empty();

/// Returns `true` while a RigWire `CH_DATA` write transfer owns `KERNEL_IO_SCRATCH` (`staging_buf()`).
#[inline(always)]
pub fn is_write_transfer_active() -> bool {
    let t = unsafe { &*core::ptr::addr_of!(CURRENT_TRANSFER) };
    t.active && t.mode == TRANSFER_MODE_WRITE
}

/// Wire-ready `CORE::CAPS` reply: `[gen: u32, next_cursor: u16, count: u8, SemanticCap[7]]`.
#[repr(C, packed)]
struct CapsReplyWire {
    generation: u32,
    next_cursor: u16,
    count: u8,
    caps: [SemanticCap; 7],
}

const CAPS_REPLY_WIRE: CapsReplyWire = CapsReplyWire {
    generation: 1,
    next_cursor: 0xFFFF,
    count: 7,
    caps: [
        SemanticCap::new(*b"TUNE", *b"BK48", 0, 1, 0x0001, 0x0000_000F),
        SemanticCap::new(*b"TXPA", *b"BK48", 0, 1, 0x0001, 0x0000_0007),
        SemanticCap::new(*b"AUDI", *b"PA00", 0, 1, 0x0004, 0x0000_0003),
        SemanticCap::new(*b"DISP", *b"ST75", 0, 1, 0x0005, 0x0000_0003),
        SemanticCap::new(*b"INPT", *b"KMAT", 0, 1, 0x0006, 0x0000_0001),
        SemanticCap::new(*b"POWR", *b"ADC0", 0, 1, 0x0007, 0x0000_0003),
        SemanticCap::new(*b"STOR", *b"KF21", 0, 1, 0x0009, 0x0000_0003),
    ],
};

/// Wire-ready `CORE::TABLES` reply: `[count: u8, TableDesc[6]]` (`1 + 6*16 = 97 B`).
#[repr(C, packed)]
struct TablesReplyWire {
    count: u8,
    tables: [TableDesc; 6],
}

const TABLES_REPLY_WIRE: TablesReplyWire = TablesReplyWire {
    count: 6,
    tables: [
        TableDesc::new(
            *b"CHAN",
            64,
            512,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            0,
        ),
        TableDesc::new(
            *b"CONT",
            32,
            256,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            2,
        ),
        TableDesc::new(
            *b"BNDP",
            32,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
        TableDesc::new(
            *b"ZONE",
            32,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            0,
        ),
        TableDesc::new(
            *b"HITS",
            32,
            128,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
        TableDesc::new(
            *b"FMBC",
            16,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
    ],
};

#[inline(always)]
const fn as_raw_bytes<T>(val: &T) -> &[u8] {
    unsafe { core::slice::from_raw_parts(val as *const T as *const u8, core::mem::size_of::<T>()) }
}

#[inline(always)]
fn require_write_auth(hw: &SystemHardware<'_>) -> Result<(), Status> {
    let s = &hw.wire.session;
    if s.require_auth_writes && !s.is_authenticated {
        Err(Status::PermissionDenied)
    } else {
        Ok(())
    }
}

struct FirmwareDataHost<'a, 'b> {
    hw: &'a mut SystemHardware<'b>,
}

impl<'a, 'b> WireDataHost for FirmwareDataHost<'a, 'b> {
    fn is_authenticated(&self) -> bool {
        self.hw.wire.session.is_authenticated
    }

    fn require_write_auth(&self) -> Result<(), Status> {
        require_write_auth(self.hw)
    }

    fn staging_buf(&mut self) -> &mut [u8; 512] {
        crate::data::arena::staging_buf()
    }

    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status> {
        let staging = crate::data::arena::staging_buf();
        let calib = crate::calibration_mut();
        crate::services::calibration::commit_calib_slice(calib, fs, staging)
            .map_err(|_| Status::SafetyBlocked)?;
        crate::hardware::apply_active_calibration(&mut self.hw.radio);
        self.hw.radio.set_xtal_freq_trim(calib.xtal_freq_low());
        Ok(crypto::crc::CrcEngine::crc32(staging))
    }

    fn on_path_mutated(&mut self, path: &str) {
        if path.starts_with("/apps/") {
            #[cfg(all(feature = "krx_native", not(test)))]
            if self.hw.orchestrator.active_app_id() >= crate::AppRegistry::count()
                && crate::runtime::native_runner::active_pkg_matches(path)
            {
                self.hw.orchestrator.force_close_active_app();
            }
            #[cfg(not(test))]
            if self.hw.orchestrator.active_app_id() == crate::apps::APP_ID_LAUNCHER {
                crate::apps::launcher::reload_launcher(crate::kern_fs());
            } else {
                crate::apps::launcher::catalog::get_catalog().mark_dirty();
            }
            #[cfg(test)]
            crate::apps::launcher::catalog::get_catalog().mark_dirty();
        }
    }
}

#[inline(never)]
fn handle_core_service(
    op: u8,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
    reboot_mode: &mut u8,
) -> Result<(), Status> {
    match op {
        OP_CORE_HELLO => {
            let _ = c.take(2)?;
            let epoch = c.rd_u32()?;
            let req_mtu = c.rd_u16()?;
            if epoch == 0 {
                return Err(Status::InvalidArg);
            }
            // Full 264 B MTU (256 B page-aligned chunks) across both USB CDC and DMA1_Ch6 UART
            // (half-duplex request/reply + 64 B bulk RX drain keep both rings well below capacity).
            let mtu = req_mtu.clamp(32, MAX_PAYLOAD_LEN as u16);
            let tp = hw.wire.transport_profile.to_le_bytes();
            let mb = mtu.to_le_bytes();
            hw.wire.session.begin_session(epoch, mtu);
            let hw_prof: u8 = if cfg!(feature = "target_k10pro") { 0x10 } else { 0x01 };
            c.put(&[
                0, mb[0], mb[1], 1, 0, 0, 0, tp[0], tp[1], hw_prof, 0, 0, 0, 2, 0, 0, 0,
            ]);
        }
        OP_CORE_AUTH => {
            let inp = c.inp;
            let auth_out = unsafe { &mut *(c.out.as_mut_ptr() as *mut [u8; 20]) };
            c.pos = hw
                .wire
                .session
                .handle_auth_step(inp, crate::services::trng::next_u32(), auth_out)?;
        }
        OP_CORE_PING | OP_CORE_TIME_SYNC | OP_CORE_GET_TIME => {
            if op != OP_CORE_GET_TIME {
                let tok = c.rd_u32()?;
                c.wr_u32(tok);
                if op == OP_CORE_TIME_SYNC {
                    if let Ok(unix_secs) = c.rd_u32() {
                        if unix_secs >= kernel::service::rtc::MIN_VALID_UNIX {
                            let _ = crate::services::rtc::sync_clock(
                                unix_secs,
                                now,
                                kernel::service::rtc::TimeSource::RigWire,
                            );
                        }
                    }
                }
            }
            if op != OP_CORE_PING {
                let us = py32_hal::delay::micros();
                c.wr_u32(us);
                if op == OP_CORE_TIME_SYNC {
                    c.wr_u32(us);
                }
            }
            c.wr_u32(now);
        }
        OP_CORE_RUNLEVEL => {
            if !hw.wire.session.is_active() {
                return Err(Status::BadSession);
            }
            *reboot_mode = c.inp.first().copied().unwrap_or(0);
        }
        OP_CORE_CAPS => c.put(as_raw_bytes(&CAPS_REPLY_WIRE)),
        OP_CORE_TABLES => c.put(as_raw_bytes(&TABLES_REPLY_WIRE)),
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}

/// Main entry point for all RigWire v2 records routed from `WireEngine`.
///
/// Reuses `hw.wire.rx_buf` for whichever side (request or response) exceeds 48 bytes,
/// saving 248 bytes of Cortex-M0+ call stack across `KernFS` / calibration commits.
#[inline(never)]
pub fn dispatch_wire_record(header: &WireHeader, hw: &mut SystemHardware, now: u32) -> bool {
    const SPLIT_SCRATCH: usize = 48;
    let raw = hw.wire.current_payload(header);
    let plen = raw.len().min(MAX_PAYLOAD_LEN);
    let max_out = (hw.wire.session.negotiated_max_payload as usize).clamp(32, MAX_PAYLOAD_LEN);
    let small_req = plen <= SPLIT_SCRATCH;
    let mut scratch = core::mem::MaybeUninit::<[u8; SPLIT_SCRATCH]>::uninit();
    let scratch_ptr = scratch.as_mut_ptr() as *mut u8;
    let (inp, out, out_cap) = if small_req {
        unsafe {
            core::ptr::copy_nonoverlapping(raw.as_ptr(), scratch_ptr, plen);
        }
        let out_ptr = hw.wire.rx_payload_out_ptr();
        (
            unsafe { core::slice::from_raw_parts(scratch_ptr, plen) },
            unsafe { core::slice::from_raw_parts_mut(out_ptr, MAX_PAYLOAD_LEN) },
            max_out,
        )
    } else {
        (
            unsafe { core::slice::from_raw_parts(raw.as_ptr(), plen) },
            unsafe { core::slice::from_raw_parts_mut(scratch_ptr, SPLIT_SCRATCH) },
            max_out.min(SPLIT_SCRATCH),
        )
    };
    let mut reboot_mode = 0xFFu8;

    let res = {
        let mut c = WireCursor::new(inp, out, out_cap);
        let status_opt = match header.channel {
            CH_CORE => Some(
                handle_core_service(header.op, &mut c, hw, now, &mut reboot_mode)
                    .err()
                    .unwrap_or(Status::Ok),
            ),
            CH_CONTROL => handle_control_service(header.op, &mut c, hw, now),
            CH_DATA => {
                let t = unsafe { &mut *core::ptr::addr_of_mut!(CURRENT_TRANSFER) };
                let next_tid = unsafe { &mut *core::ptr::addr_of_mut!(NEXT_TRANSFER_ID) };
                #[cfg(not(test))]
                let fs = crate::kern_fs();
                #[cfg(test)]
                let fs = unsafe {
                    &mut *(hw.filesystem
                        as *mut kernfs::KernFS<
                            '_,
                            drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>,
                        >)
                };
                let mut host = FirmwareDataHost { hw };
                dispatch_data_op(header.op, &mut c, fs, t, next_tid, now, &mut host)
            }
            CH_EVENTS => {
                let sub = unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE_SUBSCRIPTION) };
                sub.handle_op(header.op, &mut c)
            }
            _ => {
                // Extensible custom RigWire channels (e.g. real-time audio/telemetry modules).
                if let Some(st) = dispatch_wire_hook(
                    ::abi::hook::WIRE_CHANNEL,
                    ((header.channel as u16) << 8) | (header.op as u16),
                    ResourceHandle {
                        domain: 0,
                        instance: 0,
                        facet: 0,
                    },
                    &mut c,
                ) {
                    Some(st)
                } else {
                    return false;
                }
            }
        };
        status_opt.map(|st| (st, c.pos))
    };
    let Some((status, resp_len)) = res else {
        return false;
    };
    if !small_req && status.is_ok() {
        let n = resp_len.min(SPLIT_SCRATCH);
        unsafe {
            core::ptr::copy_nonoverlapping(scratch_ptr, hw.wire.rx_payload_out_ptr(), n);
        }
    }
    let _ = hw.wire.send_response_from_rx(header, status, resp_len);
    if reboot_mode != 0xFF {
        hw.wire.port.flush();
        kernel::power::PowerControl::reboot_with(kernel::power::RebootMode::from_u8(reboot_mode));
    }
    true
}

// ── CH_CONTROL (0x01): Universal Resource Handle RPC ────────────────────────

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
///
/// Spaces: `0` = MCU Flash/OTP (RO) + SRAM/MMIO/PPB (RW), `1` = External SPI Flash (RO;
/// `0xFFFF_FFFF` = JEDEC ID), `2` = BK4829 16-bit RF registers (RW).
/// Enforces active RigWire session + write-auth policy (`OP_CORE_AUTH` when passcode is set).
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
                // [0..2]: RO (Flash, OTP); [2..5]: RW (SRAM, APB/AHB/IOPORT MMIO, Cortex-M0+ PPB).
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

#[inline(never)]
fn on_handle_get(
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
) -> Result<(), Status> {
    match (handle.domain, handle.facet) {
        (DOMAIN_SYSTEM, FACET_SYS_IDENTITY) => {
            let mut mac = core::mem::MaybeUninit::<[u8; 6]>::uninit();
            let mut cf = core::mem::MaybeUninit::<[u8; 15]>::uninit();
            let (mac, cf) = unsafe { (&mut *mac.as_mut_ptr(), &mut *cf.as_mut_ptr()) };
            let serial = bsp::uid::fill_device_identity(mac, cf);
            c.put(&serial.to_le_bytes());
            c.put(mac);
            c.put(&cf[..14]);
            let is_auth = hw.wire.session.is_authenticated;
            c.wr_u8(is_auth as u8);
            if is_auth {
                c.put(&bsp::uid::read_mcu_uid());
            } else {
                c.zeroes(12);
            }
        }
        (DOMAIN_SYSTEM, FACET_SYS_METRICS) => {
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
            c.put_u32s(&[now, py32_hal::rcc::sysclk_hz()]);
            c.wr_u16(pwr.battery_voltage_mv());
            c.put(&[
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
            ]);
        }
        (DOMAIN_SYSTEM, FACET_SYS_CALIBRATION) => {
            let calib = crate::calibration_mut();
            c.wr_u8((calib.is_valid() && calib.is_device_bound()) as u8);
            c.put_u16s(&[calib.xtal_freq_low() as u16, calib.battery_calib_const()]);
        }
        (DOMAIN_SYSTEM, FACET_SYS_AUDIO) => {
            let dst = c.out_slice_mut(64);
            c.pos += crate::system::drain_headless_notes(dst);
        }
        #[cfg(feature = "debug_wire")]
        (DOMAIN_SYSTEM, FACET_SYS_DEBUG) => handle_sys_debug(handle.instance, false, c, hw)?,
        (DOMAIN_RADIO, facet) => {
            let (slot, ch) = active_radio_slot(hw, handle.instance);
            match facet {
                FACET_RADIO_TUNING => {
                    c.put_u32s(&[
                        ch.effective_rx_freq().raw(),
                        ch.step_setting().in_hz(),
                    ]);
                    c.wr_u8(hw.radio.active_vfo as u8);
                }
                FACET_RADIO_MODULATION => {
                    c.wr_u8(ch.modulation);
                    c.wr_u32(ch.bandwidth().in_hz());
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
        (DOMAIN_UI, FACET_UI_SURFACE) => c.put(&[128, 0, 64, 0, 1, 0, 4]),
        (DOMAIN_UI, FACET_UI_MODAL) => {
            let modal = crate::orchestrator::compositor::active_modal_mut();
            c.put(&[modal.is_active() as u8, modal.tag]);
        }
        (DOMAIN_UI, FACET_UI_VIEW)
        | (DOMAIN_APP, FACET_APP_LIFECYCLE)
        | (DOMAIN_INPUT, FACET_INPUT_LOCK)
        | (DOMAIN_APP, FACET_APP_REGISTRY) => {
            let v = match (handle.domain, handle.facet) {
                (DOMAIN_INPUT, _) => hw.orchestrator.is_keypad_locked() as u8,
                (DOMAIN_APP, FACET_APP_REGISTRY) => crate::AppRegistry::app_count() as u8,
                _ => hw.orchestrator.active_app_id() as u8,
            };
            c.wr_u8(v);
        }
        (DOMAIN_CONFIG, _) => {
            if handle.instance > 5 {
                return Err(Status::InvalidArg);
            }
            c.put(crate::master_config_ref().config_bytes(handle.instance as usize));
        }
        (DOMAIN_STORAGE, _) => {
            let s = hw.filesystem.stats();
            c.put_u16s(&[
                s.active_files,
                s.used_sectors,
                s.free_sectors,
                s.deleted_sectors,
            ]);
            c.wr_u32(s.wear_cycles);
            c.wr_u16(s.total_sectors);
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
        if c.inp.len() == core::mem::size_of::<::abi::KrxNotify>() {
            let _ = crate::runtime::syscall::service::dispatch_kernel_hook(
                ::abi::SVC_NOTIFY,
                ::abi::NOTIFY_OP_POST,
                c.inp.as_ptr() as *const (),
            );
            return Ok(());
        }
        if c.inp.len() == 2 {
            let tag = u16::from_le_bytes([c.inp[0], c.inp[1]]) as usize;
            let _ = crate::runtime::syscall::service::dispatch_kernel_hook(
                ::abi::SVC_NOTIFY,
                ::abi::NOTIFY_OP_DISMISS,
                tag as *const (),
            );
            return Ok(());
        }
        return Err(Status::BadLength);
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
                        hw.radio
                            .set_modulation(slot, kernel::service::radio::ModulationMode::from_u8(v));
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
                // Zero-table UTF-8 decoder (avoids core::str::from_utf8 .rodata bloat on Cortex-M0+)
                let inp = c.inp;
                let mut i = 0usize;
                let lim = inp.len().min(32);
                while i < lim {
                    let b0 = inp[i];
                    let (cp, step) = if b0 < 0x80 {
                        (b0 as u32, 1)
                    } else if (b0 & 0xE0) == 0xC0 && i + 1 < lim {
                        ((((b0 & 0x1F) as u32) << 6) | ((inp[i + 1] & 0x3F) as u32), 2)
                    } else if (b0 & 0xF0) == 0xE0 && i + 2 < lim {
                        (
                            (((b0 & 0x0F) as u32) << 12)
                                | (((inp[i + 1] & 0x3F) as u32) << 6)
                                | ((inp[i + 2] & 0x3F) as u32),
                            3,
                        )
                    } else {
                        (0, 1)
                    };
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
fn dispatch_wire_hook(
    hook_id: u16,
    ch_op: u16,
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
) -> Option<Status> {
    let channel = (ch_op >> 8) as u8;
    let op = (ch_op & 0xFF) as u8;
    let out_cap = c.max_out.saturating_sub(c.pos) as u16;
    let mut args = ::abi::KrxWireHookArgs {
        domain: handle.domain,
        instance: handle.instance,
        facet: handle.facet,
        op,
        channel,
        out_cap,
        inp_ptr: c.inp.as_ptr(),
        inp_len: c.inp.len() as u16,
        out_len: 0,
        out_ptr: unsafe { c.out.as_mut_ptr().add(c.pos) },
    };
    let raw = crate::runtime::syscall::service::dispatch_kernel_hook(
        hook_id,
        op as u32,
        &raw mut args as *const (),
    )?;
    let st = Status::from_raw(raw as usize).err().unwrap_or(Status::Ok);
    if st.is_ok() {
        c.pos += (args.out_len as usize).min(out_cap as usize);
    }
    Some(st)
}

#[inline(never)]
fn handle_control_service(
    opcode: u8,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
) -> Option<Status> {
    if !(OP_HANDLE_GET..=OP_HANDLE_STREAM).contains(&opcode) {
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

    let res = if opcode == OP_HANDLE_SET || opcode == OP_HANDLE_INVOKE {
        require_write_auth(hw).and_then(|()| {
            if opcode == OP_HANDLE_SET {
                handle_resource_set(handle, c, hw)
            } else {
                handle_resource_invoke(handle, c, hw)
            }
        })
    } else if opcode == OP_HANDLE_GET {
        on_handle_get(handle, c, hw, now)
    } else if opcode == OP_HANDLE_STREAM {
        if handle.domain == DOMAIN_UI && handle.facet == FACET_UI_SURFACE {
            stream_framebuffer(crate::system_canvas().buffer_flat(), c)
        } else {
            Err(Status::Unsupported)
        }
    } else {
        return None;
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
