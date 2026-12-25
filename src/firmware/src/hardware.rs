//! System Hardware Abstraction & Dirty Config Synchronization.

use crate::services::PowerServiceConfigExt;
use drivers::audio::AudioAmplifier;
use drivers::backlight::BacklightController;
use drivers::bk4829::Bk4829;
use drivers::keyboard::KeypadScanner;
use drivers::st7565::St7565;
use kernel::event::Event;

#[derive(Clone, Copy, Default)]
pub struct SystemSerialPort {
    pub active_interface: u8, // 0 = UART, 1 = USB CDC
}

impl SystemSerialPort {
    pub const fn new() -> Self {
        Self {
            active_interface: 0,
        }
    }
}

/// Global `SerialCore` port lease & write-fence router
/// (`0 = UsbCdc`, `1 = Uart0`, and `2 = Wireless` BLE on `target_k10pro`).
#[cfg(not(feature = "target_k10pro"))]
pub static mut SERIAL_ROUTER: kernel::service::SerialRouter<2> =
    kernel::service::SerialRouter::new();
#[cfg(feature = "target_k10pro")]
pub static mut SERIAL_ROUTER: kernel::service::SerialRouter<3> =
    kernel::service::SerialRouter::new();

#[cfg(feature = "usb")]
static mut ACTIVE_USB_DRIVER: *mut drivers::usb::UsbDriver<bsp::BspUsbBus> = core::ptr::null_mut();

#[cfg(feature = "usb")]
pub fn register_active_usb_driver(driver: *mut drivers::usb::UsbDriver<bsp::BspUsbBus>) {
    unsafe {
        ACTIVE_USB_DRIVER = driver;
    }
}

#[cfg(feature = "usb")]
#[inline(always)]
pub fn on_usb_irq() {
    let ptr = unsafe { ACTIVE_USB_DRIVER };
    if !ptr.is_null() {
        unsafe {
            (*ptr).handle_irq();
        }
    }
}

#[cfg(feature = "usb")]
fn active_usb_driver() -> Option<&'static drivers::usb::UsbDriver<bsp::BspUsbBus>> {
    let ptr = unsafe { ACTIVE_USB_DRIVER };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &*ptr })
    }
}

#[cfg(feature = "usb")]
pub fn active_usb_driver_mut() -> Option<&'static mut drivers::usb::UsbDriver<bsp::BspUsbBus>> {
    let ptr = unsafe { ACTIVE_USB_DRIVER };
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &mut *ptr })
    }
}

#[cfg(feature = "usb")]
pub fn is_active_usb_connected() -> bool {
    active_usb_driver().is_some_and(|d| d.is_connected())
}

#[cfg(not(feature = "target_k10pro"))]
#[inline(always)]
pub fn serial_router_mut() -> &'static mut kernel::service::SerialRouter<2> {
    unsafe { &mut *core::ptr::addr_of_mut!(SERIAL_ROUTER) }
}

#[cfg(feature = "target_k10pro")]
#[inline(always)]
pub fn serial_router_mut() -> &'static mut kernel::service::SerialRouter<3> {
    unsafe { &mut *core::ptr::addr_of_mut!(SERIAL_ROUTER) }
}

impl kernel::service::SerialPort for SystemSerialPort {
    fn write(&mut self, _data: &[u8]) {
        #[cfg(feature = "usb_cdc")]
        if self.active_interface <= 1 {
            if let Some(usb) = active_usb_driver_mut() {
                if usb.is_configured() {
                    let _ = usb.cdc_write(_data);
                    return;
                }
            }
        }

        #[cfg(feature = "uart")]
        if serial_router_mut().ports[kernel::service::PortId::Uart0 as usize].mode
            == kernel::service::PortMode::RigWire
        {
            bsp::Board::uart_write_bytes(_data);
        }
    }

    fn read(&mut self, _buf: &mut [u8]) -> usize {
        let router = serial_router_mut();

        #[cfg(feature = "usb_cdc")]
        if router.ports[kernel::service::PortId::UsbCdc as usize].mode
            == kernel::service::PortMode::RigWire
        {
            if let Some(usb) = active_usb_driver_mut() {
                let count = usb.cdc_read(_buf);
                if count > 0 {
                    self.active_interface = 1;
                    return count;
                }
                if self.active_interface == 1 && !usb.is_connected() {
                    self.active_interface = 0;
                }
            }
        }

        #[cfg(feature = "uart")]
        if router.ports[kernel::service::PortId::Uart0 as usize].mode
            == kernel::service::PortMode::RigWire
        {
            let count = bsp::Board::uart_read_bytes(_buf);
            if count > 0 {
                self.active_interface = 2;
                return count;
            }
        }

        0
    }

    fn flush(&mut self) {
        #[cfg(feature = "uart")]
        py32_hal::uart::wait_tx_complete();
    }
}

#[repr(C)]
pub struct SystemHardware<'a> {
    // Hot byte-addressed orchestrator & tiny drivers first so Thumb-1 imm5/imm8 offsets reach
    // `orchestrator.lock_mgr`, `backlight`, `audio`, `filesystem`, `lcd` without literal pools;
    // large buffer-bearing engines (`usb`, `wire`) sit at the tail.
    pub orchestrator: crate::orchestrator::Orchestrator,
    pub backlight: BacklightController<bsp::BspBacklight>,
    pub audio: AudioAmplifier<bsp::BspAudioPa>,
    pub filesystem: &'a mut kernfs::KernFS<'a, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    pub lcd: St7565<bsp::LcdBus>,
    pub key_scanner: KeypadScanner<bsp::BspKeyMatrix>,
    pub radio: kernel::service::radio::Radio<Bk4829<'a, bsp::RadioBus>>,
    #[cfg(feature = "usb")]
    pub usb: drivers::usb::UsbDriver<bsp::BspUsbBus>,
    #[cfg(any(feature = "uart", feature = "usb_cdc"))]
    pub wire: kernel::wire::WireEngine<SystemSerialPort>,
}

pub fn apply_audio_hardware(
    audio_cfg: &crate::config::AudioConfig,
    audio: &mut AudioAmplifier<bsp::BspAudioPa>,
    radio: &mut kernel::service::radio::Radio<Bk4829<'_, bsp::RadioBus>>,
) {
    use kernel::service::radio::{AfResponse, CompanderMode, RfAudioPath as _, RfModulation as _};
    audio.set_volume(audio_cfg.volume);
    radio.apply_audio_levels(
        audio_cfg.volume,
        audio_cfg.beep_gain.min(10),
        audio_cfg.mic_gain,
    );
    let comp = match audio_cfg.compander {
        1 => CompanderMode::Both,
        2 => CompanderMode::RxExpander,
        3 => CompanderMode::TxCompressor,
        _ => CompanderMode::Off,
    };
    radio.configure_transceiver(|c| {
        if audio_cfg.audio_profile >= 5 {
            let db = |v: u8| (v.min(8) as i8) - 4;
            c.set_af_response(&AfResponse {
                rx_300: db(audio_cfg.eq_rx_lo),
                rx_3k: db(audio_cfg.eq_rx_hi),
                tx_300: db(audio_cfg.eq_tx_lo),
                tx_3k: db(audio_cfg.eq_tx_hi),
            });
        } else {
            c.set_audio_profile(audio_cfg.audio_profile);
        }
        c.set_af_filter(audio_cfg.af_filter);
        c.set_compander(comp);
    });
    for slot in [
        kernel::service::radio::VfoSlot::VfoA,
        kernel::service::radio::VfoSlot::VfoB,
    ] {
        radio.slot_mut(slot).ste = audio_cfg.squelch_tail;
    }
}

pub fn init_radio_and_audio(
    radio: &mut kernel::service::radio::Radio<Bk4829<'_, bsp::RadioBus>>,
    audio: &mut AudioAmplifier<bsp::BspAudioPa>,
    audio_cfg: &crate::config::AudioConfig,
) {
    radio.configure_transceiver(|c| {
        let _ = c.init();
    });
    audio.init();
    apply_audio_hardware(audio_cfg, audio, radio);
}

pub fn set_radio_xtal_trim(
    radio: &mut kernel::service::radio::Radio<Bk4829<'_, bsp::RadioBus>>,
    trim: i16,
) {
    radio.set_xtal_freq_trim(trim);
}

pub fn apply_active_calibration(
    radio: &mut kernel::service::radio::Radio<Bk4829<'_, bsp::RadioBus>>,
) {
    let calib = crate::calibration_mut();
    radio.configure_transceiver(|c| c.attach_calibration(calib));
    crate::power_service()
        .battery_driver
        .load_calibration_curve(calib.battery_curve());
}

pub const HAS_FLASHLIGHT: bool = bsp::pins::HAS_FLASHLIGHT;

#[inline(always)]
pub fn is_torch_on() -> bool {
    #[cfg(target_arch = "arm")]
    {
        bsp::pins::HAS_FLASHLIGHT && bsp::pins::FLASHLIGHT.is_high()
    }
    #[cfg(not(target_arch = "arm"))]
    {
        false
    }
}

#[inline(always)]
pub fn apply_lcd_hardware(disp_cfg: &crate::config::DisplayConfig, lcd: &mut St7565<bsp::LcdBus>) {
    lcd.set_contrast(disp_cfg.contrast);
    lcd.set_inverted(disp_cfg.inverted != 0);
    lcd.shading_mode = disp_cfg.shading_mode;
}

pub fn apply_display_hardware(
    disp_cfg: &crate::config::DisplayConfig,
    lcd: &mut St7565<bsp::LcdBus>,
    backlight: &mut BacklightController<bsp::BspBacklight>,
) {
    apply_lcd_hardware(disp_cfg, lcd);
    disp_cfg.apply_to_backlight(backlight);
}

impl<'a> SystemHardware<'a> {
    #[inline(never)]
    pub fn apply_dirty_configs(&mut self) {
        let config = crate::master_config();
        if config.hw_dirty == 0 {
            return;
        }
        if (config.hw_dirty & crate::config::HW_DIRTY_KEYS) != 0 {
            self.key_scanner.configure(config.keys.hold_delay_ms());
            config.hw_dirty &= !crate::config::HW_DIRTY_KEYS;
        }
        if (config.hw_dirty & crate::config::HW_DIRTY_AUDIO) != 0 {
            apply_audio_hardware(&config.audio, &mut self.audio, &mut self.radio);
            config.hw_dirty &= !crate::config::HW_DIRTY_AUDIO;
        }
        if (config.hw_dirty & crate::config::HW_DIRTY_DISPLAY) != 0 {
            apply_display_hardware(&config.display, &mut self.lcd, &mut self.backlight);
            config.hw_dirty &= !crate::config::HW_DIRTY_DISPLAY;
        }
        if (config.hw_dirty & crate::config::HW_DIRTY_BATTERY) != 0 {
            crate::power_service().load_battery_config(&config.battery);
            config.hw_dirty &= !crate::config::HW_DIRTY_BATTERY;
        }
        if (config.hw_dirty & crate::config::HW_DIRTY_SYSTEM) != 0 {
            let clk_idx = if cfg!(feature = "overclock_72mhz") {
                config.system.cpu_clock
            } else {
                config.system.cpu_clock.min(3)
            };
            #[cfg(feature = "usb")]
            if self.usb.is_connected() {
                py32_hal::rcc::set_sysclk_48mhz();
            } else {
                py32_hal::rcc::set_sysclk_index(clk_idx);
            }
            #[cfg(not(feature = "usb"))]
            py32_hal::rcc::set_sysclk_index(clk_idx);

            bsp::Board::uart_set_baud(config.system.baud_rate());
            crate::services::rtc::set_tz_offset_min(config.system.tz_offset_min());
            #[cfg(all(not(test), feature = "filesystem"))]
            crate::services::lang::reload_os(crate::kern_fs(), &config.system);
            #[cfg(feature = "usb")]
            self.usb
                .update_device_identity(config.system.model_str(), config.system.tag_str());
            if config.system.tx_lock == 0 {
                crate::orchestrator::clear_tx_lock_icon();
            } else {
                #[cfg(feature = "radio")]
                if self.radio.is_tx() {
                    self.radio.stop_tx_now();
                    crate::TX_ACTIVE_IRQ.store(false, core::sync::atomic::Ordering::Release);
                }
            }
            config.hw_dirty &= !crate::config::HW_DIRTY_SYSTEM;
        }
    }

    #[cfg(feature = "usb")]
    pub fn sync_usb_telemetry(
        usb: &mut drivers::usb::UsbDriver<bsp::BspUsbBus>,
        cfg: &crate::config::MasterConfig,
    ) {
        usb.update_device_identity(cfg.system.model_str(), cfg.system.tag_str());
    }

    #[cfg(feature = "krx_native")]
    pub fn contain_app_fault(&mut self) {
        crate::runtime::fault::finish_fault_cleanup();
    }

    #[inline(never)]
    pub fn dispatch_event_and_actions(&mut self, ev: &Event) -> bool {
        let consumed = self.orchestrator.dispatch_event(*ev);
        self.apply_dirty_configs();
        consumed
    }

    #[cfg(all(feature = "radio", feature = "filesystem"))]
    #[inline(never)]
    pub fn sync_radio_calibration(&mut self) {
        let target = if self.radio.is_tx() {
            self.radio.slot(self.radio.tx_slot)
        } else {
            self.radio.listening()
        };
        let freq_hz = target.rx_frequency_hz;
        let sql = target.squelch_level;
        let cal = crate::calibration_mut();
        let prev_band = cal.band_idx;
        let prev_sql = cal.squelch_lvl;
        crate::services::calibration::refresh_active_band(cal, self.filesystem, freq_hz, sql);
        if cal.band_idx != prev_band || cal.squelch_lvl != prev_sql {
            self.radio.refresh_squelch_hw(sql);
        }
    }

    #[inline(never)]
    pub fn tick_radio_services(&mut self) {
        #[cfg(feature = "radio")]
        {
            #[cfg(feature = "filesystem")]
            self.sync_radio_calibration();
            let env = crate::services::radio::radio_env();
            let (radio_ev, view) = self.radio.tick_10ms(&env);
            crate::services::trng::feed(
                crypto::trng::EntropySource::RfNoise,
                view.raw_rssi as u32,
                1,
            );
            let tx_now = self.radio.is_tx();
            crate::TX_ACTIVE_IRQ.store(tx_now, core::sync::atomic::Ordering::Release);
            if env.pvd_quenched && !tx_now {
                crate::PVD_TX_QUENCHED.store(false, core::sync::atomic::Ordering::Release);
            }
            crate::services::radio::RADIO_VIEW.write(view);
            if let Some(bus_ev) = radio_ev.to_bus_event(2) {
                crate::system::enqueue_event(kernel::event::Event::Bus(bus_ev));
            }
        }
    }

    pub fn init_startup_app(&mut self) {
        crate::AppRegistry::on_start(self.orchestrator.active_app_id());
    }

    #[inline(never)]
    pub fn render_frame(&mut self) {
        self.orchestrator.render(crate::system_canvas());
        if crate::system::is_headless() {
            return;
        }
        self.lcd.blit(crate::system_canvas());
    }

    #[inline(always)]
    pub fn refresh_subframe(&mut self) {
        #[cfg(feature = "grayscale")]
        {
            if crate::system::is_headless() || self.lcd.shading_mode != 0 {
                return;
            }

            let canvas = crate::system_canvas();
            canvas.mark_all_dirty();
            self.lcd.blit(canvas);
        }
    }
}
