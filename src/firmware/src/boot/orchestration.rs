//! Late boot stages: configuration, security gate, services bring-up, splash and the
//! post-boot crash report.

use crate::config::MasterConfig;
use crate::hardware::SystemHardware;
use crate::services::power::PowerServiceConfigExt;
use crate::{CALIBRATION, PASSCODE_STATE, POWER_SERVICE};
use py32_hal::adc::Adc;

use super::backup;

fn init_system_services(
    hw: &mut SystemHardware,
    master_cfg: &MasterConfig,
    passcode_state: &crate::security::PasscodeState,
    adc: &Adc,
) {
    super::storage::ensure_default_files(hw.filesystem);
    #[cfg(feature = "passcode")]
    if !passcode_state.is_locked && !passcode_state.master_key.as_slice().iter().any(|&b| b != 0) {
        let ps = unsafe { &mut *core::ptr::addr_of_mut!(PASSCODE_STATE) };
        crate::security::passcode::init_passcode_state(hw.filesystem, ps);
    }
    #[cfg(not(feature = "passcode"))]
    let _ = passcode_state;
    let mcu_uid = bsp::uid::read_mcu_uid();
    let calibration = unsafe { &mut *core::ptr::addr_of_mut!(CALIBRATION) };
    crate::services::calibration::load_active_calib(calibration, hw.filesystem, &mcu_uid);
    let power_service = unsafe { &mut *core::ptr::addr_of_mut!(POWER_SERVICE) };
    power_service.load_battery_config(&master_cfg.battery);
    power_service
        .battery_driver
        .set_calib_const(calibration.battery_calib_const());
    crate::hardware::set_radio_xtal_trim(&mut hw.radio, calibration.xtal_freq_low());

    hw.key_scanner.configure(master_cfg.keys.hold_delay_ms());
    crate::services::telemetry::sample_battery_and_system(adc, false);
    bsp::pins::FLASHLIGHT.set_low();
    crate::apps::init_all_apps();

    #[cfg(feature = "usb")]
    crate::hardware::SystemHardware::sync_usb_telemetry(&mut hw.usb, master_cfg);
}

#[inline(never)]
pub fn run_boot_splash(hw: &mut SystemHardware, master_cfg: &MasterConfig) {
    let disp_cfg = &master_cfg.display;
    let show_visual = !crate::system::is_headless()
        && disp_cfg.boot_splash_mode != 0
        && disp_cfg.boot_splash_duration != 0;
    if !show_visual && master_cfg.audio.boot_jingle == 0 {
        return;
    }

    // Delegate boot splash (raw/RLE/ANIM, transitions, callsign/model banner) AND boot jingle
    // playback to `/apps/splash.mod` (0 B resident ROM).
    #[cfg(all(feature = "filesystem", feature = "krx_native"))]
    {
        if show_visual {
            hw.lcd.turn_on();
        }
        if crate::runtime::try_launch_boot_module(
            &mut hw.lcd,
            hw.filesystem,
            "/apps/splash.mod",
            usize::from(show_visual),
        )
        .is_ok()
        {
            return;
        }
    }

    if !show_visual {
        return;
    }

    // Minimal static ROM fallback when `/apps/splash.mod` is not provisioned.
    let canvas = crate::system_canvas();
    super::splash::render_default_banner(canvas);
    canvas.mark_all_dirty();
    hw.lcd.blit(canvas);
    hw.lcd.turn_on();
    hw.backlight.wake();
    let start_ms = py32_hal::delay::millis();
    while py32_hal::delay::millis().wrapping_sub(start_ms) < 500 {
        bsp::Board::wdt_feed();
        if let Some((code, kernel::event::KeyState::Pressed)) = hw.key_scanner.scan() {
            crate::orchestrator::sink_key(code);
            break;
        }
        py32_hal::delay::delay_ms(4);
    }
}

#[cfg(all(feature = "filesystem", feature = "krx_native"))]
#[inline(never)]
fn launch_crash_module(hw: &mut SystemHardware, mode: usize) -> bool {
    // The crash report UI is interactive; an unattended node skips it and keeps booting
    // (the crash log stays in `/log/crash.bin` for the wire client).
    if !crate::system::admits_physical_input() {
        return false;
    }
    hw.lcd.turn_on();
    hw.backlight.wake();
    bsp::set_status_led(bsp::StatusLed::Red);
    let launched =
        crate::runtime::try_launch_boot_module(&mut hw.lcd, hw.filesystem, "/apps/panic.mod", mode)
            .is_ok();
    bsp::set_status_led(bsp::StatusLed::Off);
    launched
}

#[inline(never)]
fn boot_stage_security_check(
    hw: &mut SystemHardware,
    master_cfg: &mut MasterConfig,
    passcode_state: &mut crate::security::PasscodeState,
    adc: &Adc,
) -> bool {
    let _ = (&hw, &master_cfg, &passcode_state, adc);
    #[cfg(feature = "filesystem")]
    super::storage::flush_crash_log_if_pending(hw.filesystem);

    let backup_strikes = backup::read().strikes;
    let crash_slot = crate::panic::BOOT_RECORD.get().latest_valid_slot();
    let crash_count = crash_slot.map_or(0, |s| s.crash_count).max(backup_strikes);

    let panic_mode = if crash_count >= 2 {
        2usize
    } else if crash_slot.is_some_and(|s| s.crash_count > 0 && s.is_crash()) {
        1usize
    } else {
        0usize
    };
    if panic_mode != 0 {
        #[cfg(all(feature = "filesystem", feature = "krx_native"))]
        {
            if panic_mode == 2 {
                hw.lcd.set_contrast(50);
            } else {
                hw.key_scanner.clear();
            }
            if launch_crash_module(hw, panic_mode) && panic_mode == 2 {
                master_cfg.load_into(hw.filesystem);
            }
            if panic_mode == 1 {
                hw.key_scanner.clear();
            }
        }
        super::reset::clear_crash_strikes();
        return true;
    }

    #[cfg(feature = "passcode")]
    super::security::run_boot_unlock_prompt(hw, passcode_state, master_cfg, adc);

    #[cfg(not(feature = "passcode"))]
    {
        let _ = crate::security::sync_filesystem_security(hw.filesystem, passcode_state);
    }
    false
}

#[inline(never)]
pub fn boot_orchestration(hw: &mut SystemHardware) -> Adc {
    let master_cfg = crate::master_config();
    let passcode_state = unsafe { &mut *core::ptr::addr_of_mut!(PASSCODE_STATE) };
    *passcode_state = crate::security::PasscodeState::new();

    let adc = py32_hal::adc::Adc::init();

    master_cfg.load_into(hw.filesystem);

    py32_hal::rcc::set_sysclk_48mhz();
    #[cfg(feature = "usb")]
    {
        hw.usb.init();
    }

    let showed_panic = boot_stage_security_check(hw, master_cfg, passcode_state, &adc);

    crate::hardware::init_radio_and_audio(&mut hw.radio, &mut hw.audio, &master_cfg.audio);

    if !passcode_state.is_locked {
        crate::hardware::apply_display_hardware(
            &master_cfg.display,
            &mut hw.lcd,
            &mut hw.backlight,
        );
    }

    // ── STAGE 3: System Services & Optional Boot Splash ─────────────
    init_system_services(hw, master_cfg, passcode_state, &adc);
    if !showed_panic {
        run_boot_splash(hw, master_cfg);
    }

    #[cfg(feature = "usb")]
    if hw.usb.is_connected() || hw.usb.consecutive_sof() > 0 {
        py32_hal::rcc::set_sysclk_48mhz();
    } else {
        py32_hal::rcc::set_sysclk_index(master_cfg.system.cpu_clock);
    }
    #[cfg(not(feature = "usb"))]
    py32_hal::rcc::set_sysclk_index(master_cfg.system.cpu_clock);

    adc
}
