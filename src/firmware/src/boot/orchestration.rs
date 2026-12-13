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

/// Parse a 16-byte `ANIM` header into `(codec, frame_count, frame_ms)`.
fn parse_anim_header(hdr: &[u8; 16]) -> Option<(u8, u16, u32)> {
    if &hdr[0..4] != b"ANIM" || hdr[4] != 1 || hdr[5] > 2 {
        return None;
    }
    let fc = u16::from_le_bytes([hdr[6], hdr[7]]).max(1);
    let fm = u16::from_le_bytes([hdr[8], hdr[9]]).clamp(30, 1000) as u32;
    Some((hdr[5], fc, fm))
}

/// Apply one compressed `ANIM` frame (PackBits full-frame or XOR-Delta onto `dst`).
fn apply_anim_packbits(src: &[u8], dst: &mut [u8], delta_buf: &mut [u8], xor_delta: bool) -> bool {
    if xor_delta {
        let n = utils::codec::packbits_decompress_clamped(src, delta_buf);
        for i in 0..n.min(dst.len()) {
            dst[i] ^= delta_buf[i];
        }
        n > 0
    } else {
        utils::codec::packbits_decompress_clamped(src, dst) > 0
    }
}

#[inline(never)]
fn step_anim_splash_frame(
    hw: &mut SystemHardware,
    canvas: &mut gfx::Canvas,
    splash_path: &str,
    anim_codec: u8,
    anim_idx: u16,
    anim_off: &mut usize,
) -> bool {
    let (scratch, delta_buf) =
        crate::runtime::transient_arena_bytes_mut()[..2048].split_at_mut(1024);
    let drew = if anim_codec != 0 {
        let mut lb = [0u8; 2];
        if hw.filesystem.read_file_at(splash_path, *anim_off, &mut lb) == Ok(2) {
            let flen = (u16::from_le_bytes(lb) as usize).min(1024);
            *anim_off += 2;
            if hw
                .filesystem
                .read_file_at(splash_path, *anim_off, &mut scratch[..flen])
                == Ok(flen)
            {
                *anim_off += flen;
                apply_anim_packbits(
                    &scratch[..flen],
                    canvas.buffer_flat_mut(),
                    delta_buf,
                    anim_codec == 2 && anim_idx > 0,
                )
            } else {
                false
            }
        } else {
            false
        }
    } else {
        let ok_r = hw
            .filesystem
            .read_file_at(splash_path, *anim_off, canvas.buffer_flat_mut())
            == Ok(1024);
        *anim_off += 1024;
        ok_r
    };
    if drew {
        canvas.sync_planes();
    }
    drew
}

#[inline(never)]
pub fn run_boot_splash(hw: &mut SystemHardware, master_cfg: &MasterConfig) {
    let disp_cfg = &master_cfg.display;
    let audio_cfg = &master_cfg.audio;
    const SPLASH_DUR_MS: [u16; 5] = [0, 500, 1000, 2000, 3000];
    let target_splash_ms: u32 = SPLASH_DUR_MS
        .get(disp_cfg.boot_splash_duration as usize)
        .copied()
        .unwrap_or(1000) as u32;
    let show_splash = target_splash_ms > 0 && disp_cfg.boot_splash_mode != 0;

    crate::services::enqueue_jingle_on(
        &mut hw.radio,
        hw.filesystem,
        audio_cfg.boot_jingle,
        audio_cfg.jingle_path_str(),
    );

    if !show_splash {
        return;
    }

    const FRAMES: u32 = 16;
    let first_frame = if disp_cfg.boot_splash_anim != 0 {
        1
    } else {
        FRAMES
    };

    let canvas = crate::system_canvas();
    let mut anim_hdr = [0u8; 16];
    let splash_path = disp_cfg.splash_path_str();
    let anim_meta = if !splash_path.is_empty()
        && hw.filesystem.read_file_at(splash_path, 0, &mut anim_hdr) == Ok(16)
    {
        parse_anim_header(&anim_hdr)
    } else {
        None
    };
    let is_anim = anim_meta.is_some();
    let (anim_codec, anim_frames, anim_ms) = anim_meta.unwrap_or((0, 0, 0));

    let base_vram: &[u8; 1024] = unsafe {
        let slice = &mut crate::runtime::transient_arena_bytes_mut()[..1024];
        if !is_anim {
            super::splash::render_base_logo(canvas, hw.filesystem, disp_cfg);
            slice.copy_from_slice(canvas.buffer_flat());
        }
        &*(slice.as_ptr() as *const [u8; 1024])
    };

    let start_ms = py32_hal::delay::millis();
    let mut cur_frame = first_frame - 1;
    let mut anim_idx = 0u16;
    let mut anim_off = 16usize;
    let mut next_anim_ms = 0u32;
    let mut panel_lit = false;

    loop {
        bsp::Board::wdt_feed();
        let now_ms = py32_hal::delay::millis();
        crate::services::tick_tones_on(&mut hw.radio, now_ms);
        let elapsed = now_ms.wrapping_sub(start_ms);

        let mut drew = false;
        if is_anim {
            if elapsed >= next_anim_ms {
                drew = step_anim_splash_frame(
                    hw,
                    canvas,
                    splash_path,
                    anim_codec,
                    anim_idx,
                    &mut anim_off,
                );
                anim_idx = anim_idx.wrapping_add(1);
                if anim_idx >= anim_frames {
                    anim_idx = 0;
                    anim_off = 16;
                }
                next_anim_ms = elapsed.wrapping_add(anim_ms);
            }
        } else if cur_frame < FRAMES {
            let next_frame_ms = if !panel_lit {
                0
            } else {
                (target_splash_ms * cur_frame) >> 4
            };
            if elapsed >= next_frame_ms {
                cur_frame += 1;
                super::splash::apply_splash_anim(
                    canvas,
                    base_vram,
                    disp_cfg.boot_splash_anim,
                    cur_frame as u8,
                );
                drew = true;
            }
        }
        if drew {
            canvas.mark_all_dirty();
            hw.lcd.blit(canvas);
            if !panel_lit {
                panel_lit = true;
                hw.lcd.turn_on();
                hw.backlight.wake();
            }
        }

        if elapsed >= target_splash_ms {
            break;
        }

        #[cfg(feature = "usb")]
        let _ = hw.usb.poll();
        if let Some((code, kernel::event::KeyState::Pressed)) = hw.key_scanner.scan() {
            crate::orchestrator::sink_key(code);
            crate::services::abort_tones_on(&mut hw.radio);
            break;
        }
        py32_hal::delay::delay_ms(1);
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

#[cfg(test)]
mod tests {
    use super::{apply_anim_packbits, parse_anim_header};

    #[test]
    fn anim_header_parses_and_clamps_timing() {
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(b"ANIM");
        hdr[4] = 1;
        hdr[5] = 2;
        hdr[6..8].copy_from_slice(&12u16.to_le_bytes());
        hdr[8..10].copy_from_slice(&10u16.to_le_bytes()); // below 30ms floor
        assert_eq!(parse_anim_header(&hdr), Some((2, 12, 30)));

        hdr[5] = 9; // invalid codec
        assert_eq!(parse_anim_header(&hdr), None);

        hdr[5] = 1;
        hdr[0] = b'X'; // bad FourCC
        assert_eq!(parse_anim_header(&hdr), None);
    }

    #[test]
    fn anim_packbits_and_xor_delta_roundtrip() {
        let mut fb = [0u8; 1024];
        let mut delta = [0u8; 1024];
        // Frame 0: PackBits repeat 128 x 0xAA (8 times = 1024 B)
        let mut f0 = [0u8; 16];
        for i in 0..8 {
            f0[i * 2] = 0x81; // 257 - 129 = 128 bytes
            f0[i * 2 + 1] = 0xAA;
        }
        assert!(apply_anim_packbits(&f0, &mut fb, &mut delta, false));
        assert!(fb.iter().all(|&b| b == 0xAA));

        // Frame 1 (XOR delta): flip first 4 bytes (0xFF), keep remaining 1020 bytes unchanged (0x00)
        let f1_delta: [u8; 18] = [
            0xFD, 0xFF, // 4 x 0xFF
            0x85, 0x00, // 124 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
            0x81, 0x00, // 128 x 0x00
        ];
        assert!(apply_anim_packbits(&f1_delta, &mut fb, &mut delta, true));
        assert!(fb[..4].iter().all(|&b| b == 0x55));
        assert!(fb[4..].iter().all(|&b| b == 0xAA));
    }
}
