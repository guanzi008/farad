#![no_std]
#![cfg_attr(not(test), no_main)]

use crate::config::MasterConfig;
#[cfg_attr(test, allow(unused_imports))]
use crate::hardware::SystemHardware;
use crate::services::RadioState;
#[cfg_attr(test, allow(unused_imports))]
use cortex_m_rt::{entry, exception};
use drivers::battery::SystemPower;
#[cfg_attr(test, allow(unused_imports))]
use drivers::bk4829::Bk4829;
#[cfg_attr(test, allow(unused_imports))]
use drivers::st7565::St7565;
use kernel::event::Event;

#[cfg_attr(test, allow(unused_imports))]
use bsp::Board;
use py32_hal as hal;
#[cfg_attr(test, allow(unused_imports))]
use py32_pac as pac;

pub mod apps;
pub mod boot;
pub mod build_info;
pub mod config;
pub mod data;
pub mod hardware;
mod intrinsics;
pub mod orchestrator;
mod panic;
pub mod runtime;
pub mod security;
pub mod services;
pub mod system;

pub use crate::apps::AppRegistry;

/// Global lock-free 8-slot event ring for event-driven microkernel dispatch.
pub static EVENT_QUEUE: kernel::ipc::EventRing<Event, 8> = kernel::ipc::EventRing::new();

#[used]
#[unsafe(link_section = ".uninit")]
pub static BOOT_RECORD: panic::BootRecordCell = panic::BootRecordCell::new();

#[used]
#[unsafe(link_section = ".uninit")]
pub static mut FAULT_EXTRA: kernel::boot::FaultExtraRegs = kernel::boot::FaultExtraRegs::empty();

pub static CONFIG_INITIALIZED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// Lock-free ISR-visible TX state mirror & PVD brownout quench latch.
/// `PVD()` reads `TX_ACTIVE_IRQ` and sets `PVD_TX_QUENCHED` without ever touching `RADIO_STATE`.
pub static TX_ACTIVE_IRQ: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
pub static PVD_TX_QUENCHED: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

#[unsafe(link_section = ".uninit")]
pub static mut MASTER_CONFIG: core::mem::MaybeUninit<MasterConfig> =
    core::mem::MaybeUninit::uninit();
#[cfg(not(test))]
#[unsafe(link_section = ".uninit")]
pub static mut CALIBRATION: calib::ActiveCalib = calib::ActiveCalib::empty();
#[cfg(test)]
pub static mut CALIBRATION: calib::ActiveCalib = calib::ActiveCalib::empty();
pub static mut PASSCODE_STATE: crate::security::PasscodeState =
    crate::security::PasscodeState::empty();
#[unsafe(link_section = ".uninit")]
pub static mut RADIO_STATE: core::mem::MaybeUninit<RadioState> = core::mem::MaybeUninit::uninit();
pub static mut POWER_SERVICE: SystemPower = SystemPower::empty();
pub static mut CANVAS: gfx::Canvas = gfx::Canvas::new();
pub static mut AUDIO_CAPTURE: drivers::audio::AudioCaptureDriver<bsp::BspVoiceAdc> =
    drivers::audio::AudioCaptureDriver::new(bsp::BspVoiceAdc);

#[inline(never)]
pub fn master_config() -> &'static mut MasterConfig {
    unsafe { (*core::ptr::addr_of_mut!(MASTER_CONFIG)).assume_init_mut() }
}

#[inline(always)]
pub fn master_config_ref() -> &'static MasterConfig {
    master_config()
}

pub fn radio_state() -> &'static mut RadioState {
    unsafe { (*core::ptr::addr_of_mut!(RADIO_STATE)).assume_init_mut() }
}

#[inline(never)]
pub fn system_canvas() -> &'static mut gfx::Canvas {
    unsafe { &mut *core::ptr::addr_of_mut!(CANVAS) }
}

#[inline(never)]
pub fn power_service() -> &'static mut SystemPower {
    unsafe { &mut *core::ptr::addr_of_mut!(POWER_SERVICE) }
}

pub fn calibration_mut() -> &'static mut calib::ActiveCalib {
    unsafe { &mut *core::ptr::addr_of_mut!(CALIBRATION) }
}

pub fn audio_capture_mut() -> &'static mut drivers::audio::AudioCaptureDriver<bsp::BspVoiceAdc> {
    unsafe { &mut *core::ptr::addr_of_mut!(AUDIO_CAPTURE) }
}

#[inline(never)]
pub fn kern_hw() -> &'static mut SystemHardware<'static> {
    unsafe { (*core::ptr::addr_of_mut!(KERN_HW)).assume_init_mut() }
}

#[inline(never)]
pub fn kern_fs()
-> &'static mut kernfs::KernFS<'static, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>> {
    unsafe { (*core::ptr::addr_of_mut!(KERN_FS)).assume_init_mut() }
}

/// SysTick interrupt handler for system uptime tracking
#[exception]
fn SysTick() {
    hal::delay::on_systick();
    #[cfg(feature = "target_k10pro")]
    crate::system::on_systick_k10pro_power_sense();
}

/// TIM16 interrupt handler (IRQ 21) for flicker-free ~2 kHz hardware-timed PF8 backlight PWM on UV-K1/K5v3.
#[cfg(all(not(feature = "target_k10pro"), not(test), target_arch = "arm"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TIM16() {
    let t16 = pac::tim::TimerInstance(pac::tim::TIM16_BASE);
    let sr = unsafe { t16.sr().read_volatile() };
    unsafe { t16.sr().write_volatile(0) };
    if (sr & pac::tim::SR_UIF) != 0 {
        bsp::pins::BACKLIGHT.set_high();
    } else if (sr & pac::tim::SR_CC1IF) != 0 {
        bsp::pins::BACKLIGHT.set_low();
    }
}

/// EXTI lines 4..=15 interrupt handler (deep-sleep Exit key PB15 & UART RX PA10 wake).
#[cfg(all(not(test), target_arch = "arm"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn EXTI4_15() {
    let pr = unsafe { pac::exti::EXTI_PR.read_volatile() };
    let mask = pr & 0xFFF0;
    if mask != 0 {
        let prev = crate::system::WAKE_EXTI_FLAGS.load(core::sync::atomic::Ordering::Relaxed);
        crate::system::WAKE_EXTI_FLAGS.store(prev | mask, core::sync::atomic::Ordering::Relaxed);
        unsafe {
            pac::exti::EXTI_PR.write_volatile(mask);
        }
    }
}

/// TIM6 / LPTIM1 / DAC interrupt handler (deep-sleep 4s watchdog cadence wakeup).
#[cfg(all(not(test), target_arch = "arm"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn TIM6_LPTIM1_DAC() {
    hal::lptim::LowPowerTimer::clear_expired();
    hal::exti::clear_pending(hal::exti::LINE_LPTIM1);
}

/// PVD (Programmable Voltage Detector) interrupt handler (IRQ 1, EXTI line 16).
/// Immediately quenches BK4829 PA bias if VDD droops below ~2.8V during high-power TX,
/// preventing MCU brownout resets and SPI Flash corruption.
/// Strictly lock-free: never touches `RADIO_STATE` from IRQ context; thread-mode
/// `tick_radio_services` reconciles `PVD_TX_QUENCHED` cleanly on the next cycle.
#[cfg(all(not(test), target_arch = "arm"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn PVD() {
    hal::exti::clear_pending(hal::exti::LINE_PVD);
    if hal::pwr::pvd_below_threshold() {
        #[cfg(feature = "radio")]
        if TX_ACTIVE_IRQ.load(core::sync::atomic::Ordering::Acquire) {
            bsp::bk4829_fault_quench();
            TX_ACTIVE_IRQ.store(false, core::sync::atomic::Ordering::Release);
            PVD_TX_QUENCHED.store(true, core::sync::atomic::Ordering::Release);
        }
    }
}

/// USART1 interrupt handler (IRQ 27) — drains RX bytes into the HAL 128 B SPSC ring buffer.
#[cfg(all(not(test), target_arch = "arm", feature = "uart"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn USART1() {
    hal::uart::on_usart1_irq();
}

/// USBD (USB 2.0 Full-Speed Device) interrupt handler (IRQ 31).
/// Services bus resets, EP0 control transfers (`SET_ADDRESS` within 2 ms), and CDC endpoints
/// immediately so LCD blits, flash I/O, and BK4829 PA ramps never starve USB enumeration or I/O.
#[cfg(all(not(test), target_arch = "arm", feature = "usb"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn USB() {
    crate::hardware::on_usb_irq();
}

#[cfg(not(test))]
#[unsafe(export_name = "__pre_init")]
unsafe extern "C" fn pre_init() {
    // Stop SysTick and restore application VTOR before crt0 stack/BSS setup touches upper SRAM,
    // ensuring a hooked DFU session cannot vector into overwritten SRAM during jumpback.
    unsafe {
        (0xE000_E010 as *mut u32).write_volatile(0);
        (0xE000_ED04 as *mut u32).write_volatile(1 << 25);
        pac::SCB_VTOR.write_volatile(hal::flash::FIRMWARE_MIN_ADDR);

        // Keep PF8 backlight solidly lit across warm DFU/Recovery or Crash SYSRESETREQ before crt0 runs.
        // (On UV-K10 Pro, PF8 is KB_COLS[0], not backlight; PB6 drives LCD_RLED.)
        #[cfg(not(feature = "target_k10pro"))]
        {
            let apb1 = 0x4002_103C as *mut u32;
            apb1.write_volatile(apb1.read_volatile() | (1 << 28) | (1 << 10));
            let hi = (0x4000_2820 as *const u32).read_volatile() & 0xFFFF;
            let lo = (0x4000_2824 as *const u32).read_volatile() & 0xFFFF;
            let bkp_flags = (lo >> 8) as u8;
            if ((hi >> 8) as u8) == kernel::boot::BackupCrashTag::IDENT_BYTE
                && ((bkp_flags & 0x48) == 0x48
                    || (bkp_flags & kernel::boot::BackupCrashTag::FLAG_DIRTY_CRASH) != 0)
            {
                let iopenr = 0x4002_1034 as *mut u32;
                iopenr.write_volatile(iopenr.read_volatile() | (1 << 5));
                let gpiof_moder = 0x5000_1400 as *mut u32;
                (0x5000_1418 as *mut u32).write_volatile(1 << 8);
                gpiof_moder.write_volatile((gpiof_moder.read_volatile() & !(3 << 16)) | (1 << 16));
            }
        }
    }
}

/// Bind active 64-byte calibration cache and battery discharge curve to runtime drivers.
/// Boot stage 0 — early hardware: SRAM state in place, VTOR, interrupts, board GPIO and
/// reset-cause classification (stage 1) before any peripheral is driven.
#[cfg(not(test))]
#[inline(never)]
fn early_init() -> Board {
    kernel::sys::SystemDiagnostics::paint_stack();

    unsafe {
        MasterConfig::init_in_place(core::ptr::addr_of_mut!(MASTER_CONFIG) as *mut MasterConfig);
        CONFIG_INITIALIZED.store(true, core::sync::atomic::Ordering::Release);
        RadioState::init_in_place(core::ptr::addr_of_mut!(RADIO_STATE) as *mut RadioState);
        services::calibration::init_active_defaults(calibration_mut());
        pac::SCB_VTOR.write_volatile(hal::flash::FIRMWARE_MIN_ADDR);
        cortex_m::interrupt::enable();
    }

    #[cfg(feature = "krx_native")]
    let warm_dfu_tools = boot::recovery::is_warm_tools_boot();
    #[cfg(not(feature = "krx_native"))]
    let warm_dfu_tools = false;
    let warm_crash =
        (boot::backup::read().flags & kernel::boot::BackupCrashTag::FLAG_DIRTY_CRASH) != 0;
    if warm_dfu_tools || warm_crash {
        drivers::backlight::BACKLIGHT_DUTY.store(
            drivers::backlight::DUTY_MAX,
            core::sync::atomic::Ordering::Relaxed,
        );
    }

    let board = Board::init();
    // Initialize 32.768 kHz LSE hardware RTC on UV-K10 Pro BEFORE `check_reset_cause()` can write
    // `RTC_ALR` (which would otherwise lock write-once `RCC_BDCR.RTCSEL` to LSI on cold battery insert).
    services::rtc::init_clock(hal::delay::millis());
    #[cfg(target_arch = "arm")]
    {
        // Arm hardware PVD at ~2.8V with digital glitch filter for instant TX brownout quench.
        hal::pwr::enable_pvd(4, true);
        unsafe {
            pac::nvic_clear_pending(pac::Interrupt::PVD as u8);
            pac::nvic_enable(pac::Interrupt::PVD as u8);
        }
    }
    boot::reset::check_reset_cause();
    if warm_dfu_tools || warm_crash {
        bsp::BspBacklight::force_on();
        if warm_crash {
            bsp::set_status_led(bsp::StatusLed::Red);
        }
    } else {
        bsp::BspBacklight::force_off();
        let _ = hal::uart::write_bytes(b"Farad OS\r\n");
    }
    board
}

/// Final boot stage — handoff: bind calibration, apply the durable headless choice, select
/// the startup app and cache the package catalogue before the system loop takes over.
#[cfg(not(test))]
#[inline(never)]
fn handoff(hw: &mut SystemHardware) {
    hardware::apply_active_calibration(&mut hw.radio);
    system::restore_from_config(hw);
    #[cfg(all(feature = "radio", feature = "filesystem"))]
    hw.sync_radio_calibration();
    hw.radio.reconcile();

    #[cfg(any(feature = "uart", feature = "usb_cdc"))]
    {
        #[cfg(feature = "filesystem")]
        let wire_key =
            crate::security::derive_device_domain_key(Some(hw.filesystem), b"RIGWIRE-V2-UID-K");
        #[cfg(not(feature = "filesystem"))]
        let wire_key = crate::security::derive_device_domain_key(None, b"RIGWIRE-V2-UID-K");
        #[cfg(feature = "filesystem")]
        let require_writes = crate::security::passcode::is_passcode_set(hw.filesystem);
        #[cfg(not(feature = "filesystem"))]
        let require_writes = false;
        hw.wire.session.set_auth_key(wire_key, require_writes);
    }

    hw.orchestrator
        .set_startup_app(crate::apps::APP_ID_LAUNCHER);

    #[cfg(feature = "uart")]
    bsp::Board::uart_set_baud(master_config_ref().system.baud_rate());

    #[cfg(feature = "filesystem")]
    let launch_vfo = {
        crate::runtime::syscall::display::bind_external_icon_pack(hw.filesystem);
        let cat = crate::apps::launcher::catalog::get_catalog();
        cat.scan(hw.filesystem);
        #[cfg(feature = "krx_native")]
        crate::runtime::autostart_daemons();
        if !cat.has_any_apps() {
            crate::orchestrator::compositor::queue_system_alert_if_empty(
                "Welcome to Farad",
                "Sync apps in Farad Dock.",
            );
        }
        master_config_ref().apps.startup_app == 1 && cat.has_vfo_krx
    };
    #[cfg(not(feature = "filesystem"))]
    let launch_vfo = false;

    hw.init_startup_app();
    if launch_vfo {
        crate::system::enqueue_event(kernel::event::Event::Sys(
            crate::apps::Shortcut::LaunchApp(crate::apps::APP_ID_VFO as u8).into(),
        ));
    } else {
        #[cfg(all(feature = "filesystem", feature = "krx_native"))]
        if hw.filesystem.file_size("/apps/home.pkg").is_ok() {
            crate::system::enqueue_event(kernel::event::Event::Sys(
                crate::apps::Shortcut::LaunchApp(crate::apps::APP_ID_LAUNCHER as u8).into(),
            ));
        }
    }

    // Re-paint stack watermark after boot provisioning so steady-state introspection is clean
    kernel::sys::SystemDiagnostics::paint_stack();
}

#[cfg(not(test))]
#[unsafe(link_section = ".uninit")]
static mut KERN_BOARD: core::mem::MaybeUninit<Board> = core::mem::MaybeUninit::uninit();

#[cfg(all(not(test), feature = "filesystem"))]
#[unsafe(link_section = ".uninit")]
static mut KERN_FLASH: core::mem::MaybeUninit<drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>> =
    core::mem::MaybeUninit::uninit();

#[unsafe(link_section = ".uninit")]
static mut KERN_FS: core::mem::MaybeUninit<
    kernfs::KernFS<'static, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
> = core::mem::MaybeUninit::uninit();

#[unsafe(link_section = ".uninit")]
static mut KERN_HW: core::mem::MaybeUninit<SystemHardware<'static>> =
    core::mem::MaybeUninit::uninit();

/// One-time static hardware and subsystem initialization isolated in its own stack frame
/// so temporary constructors are popped before `boot::run` and `run_system_loop` execute.
#[cfg(not(test))]
#[inline(never)]
fn init_subsystems() -> (&'static mut SystemHardware<'static>, u32) {
    let _board = unsafe {
        let p = core::ptr::addr_of_mut!(KERN_BOARD) as *mut Board;
        core::ptr::write(p, early_init());
        &mut *p
    };
    let boot_start_ms = hal::delay::millis();

    let filesystem = unsafe {
        let flash_p = core::ptr::addr_of_mut!(KERN_FLASH)
            as *mut drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>;
        core::ptr::write(
            flash_p,
            drivers::py25q16::Py25q16FlashDriver::new(bsp::FlashBus),
        );
        let flash = &mut *flash_p;
        flash.init();
        let fs_p = core::ptr::addr_of_mut!(KERN_FS)
            as *mut kernfs::KernFS<'static, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>;
        kernfs::KernFS::init_in_place(fs_p, flash);
        &mut *fs_p
    };

    let hw = unsafe {
        let p = core::ptr::addr_of_mut!(KERN_HW) as *mut SystemHardware<'static>;
        core::ptr::write_bytes(p as *mut u8, 0, core::mem::size_of::<SystemHardware>());
        orchestrator::Orchestrator::init_in_place(
            core::ptr::addr_of_mut!((*p).orchestrator),
            crate::apps::APP_ID_LAUNCHER,
        );
        St7565::init_zeroed(core::ptr::addr_of_mut!((*p).lcd), bsp::LcdBus);
        drivers::backlight::BacklightController::init_zeroed(
            core::ptr::addr_of_mut!((*p).backlight),
            bsp::BspBacklight,
        );
        drivers::keyboard::KeypadScanner::init_zeroed(
            core::ptr::addr_of_mut!((*p).key_scanner),
            bsp::BspKeyMatrix,
        );
        drivers::audio::AudioAmplifier::init_zeroed(
            core::ptr::addr_of_mut!((*p).audio),
            bsp::BspAudioPa,
        );
        kernel::service::radio::Radio::init_zeroed_with(core::ptr::addr_of_mut!((*p).radio), |c| {
            Bk4829::init_zeroed(c, bsp::RadioBus)
        });
        core::ptr::write(core::ptr::addr_of_mut!((*p).filesystem), filesystem);
        #[cfg(feature = "usb")]
        (*p).usb.init_zeroed();
        #[cfg(any(feature = "uart", feature = "usb_cdc"))]
        kernel::wire::WireEngine::init_zeroed(
            core::ptr::addr_of_mut!((*p).wire),
            hardware::SystemSerialPort::new(),
        );
        &mut *p
    };

    #[cfg(feature = "usb")]
    crate::hardware::register_active_usb_driver(&mut hw.usb as *mut _);

    (hw, boot_start_ms)
}

#[cfg(not(test))]
#[entry]
fn main() -> ! {
    let (hw, boot_start_ms) = init_subsystems();
    let adc = boot::run(hw);
    handoff(hw);

    system::run_system_loop(hw, adc, boot_start_ms);
}
