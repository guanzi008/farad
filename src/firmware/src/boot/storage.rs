//! Boot stage 3 — storage: mount (or guarded re-format), calibration rescue, first-boot
//! provisioning and the crash-log flush.
//!
//! An attended radio with unreadable storage asks for a deliberate hold-to-format; an
//! unattended (headless) node never erases flash on its own and boots unmounted so the
//! fault can be inspected and repaired over RigWire.

use drivers::keyboard::KeypadScanner;
#[cfg(feature = "filesystem")]
use drivers::py25q16::Py25q16FlashDriver;
use drivers::st7565::St7565;
#[cfg(feature = "filesystem")]
use kernel::event::{KeyCode, KeyState};
#[cfg(feature = "filesystem")]
use kernfs::KernFS;

#[cfg(feature = "filesystem")]
use super::backup;

/// Append a valid crash `BootSlot` (128 B) into the `/log/crash.bin` 1 KB ring (`8 x 128 B`).
#[cfg(feature = "filesystem")]
pub fn flush_crash_log_if_pending(fs: &mut KernFS<'_, Py25q16FlashDriver<bsp::FlashBus>>) {
    let mut tag = backup::read();
    if (tag.flags & kernel::boot::BackupCrashTag::FLAG_DIRTY_CRASH) == 0 {
        return;
    }
    let Some(slot) = crate::panic::BOOT_RECORD.get().latest_valid_slot() else {
        return;
    };
    if !slot.is_crash() {
        return;
    }

    let _ = fs.create_dir("/log");
    let ring = &mut crate::data::scratch_tail_bytes_mut()[..1024];
    let existing_len = fs.read_file("/log/crash.bin", ring).unwrap_or(0);
    let slot_bytes = unsafe {
        core::slice::from_raw_parts(
            slot as *const kernel::boot::BootSlot as *const u8,
            core::mem::size_of::<kernel::boot::BootSlot>(),
        )
    };
    let write_len = if existing_len + 128 <= ring.len() {
        ring[existing_len..existing_len + 128].copy_from_slice(slot_bytes);
        existing_len + 128
    } else {
        ring.copy_within(128..1024, 0);
        ring[1024 - 128..1024].copy_from_slice(slot_bytes);
        1024
    };
    let _ = fs.write_file("/log/crash.bin", &ring[..write_len]);

    tag.flags &= !kernel::boot::BackupCrashTag::FLAG_DIRTY_CRASH;
    backup::write(tag);
}

#[cfg(feature = "filesystem")]
utils::static_bytes!(
    static BOOT_STRS = b"\
Storage Corrupt\0Calib safe\0Default calib\0Restoring\0Calibration...\0\
First-Time Setup\0Formatting\0Initializing...\0Safe Mode\0\
Storage unmounted.\nRepair in Kern Dock.\0Default Calib\0\
Factory calib missing.\nRestore in Kern Dock.\0";
);

#[cfg(feature = "filesystem")]
#[inline(never)]
fn bstr(idx: u8) -> &'static str {
    utils::format::nth_cstr(&BOOT_STRS, idx)
}

#[cfg(feature = "filesystem")]
#[inline(never)]
fn show_boot_screen(
    lcd: &mut St7565<bsp::LcdBus>,
    title_idx: u8,
    sub_idx: u8,
    progress_percent: u8,
    flags: u8, // bit 0: hold_prompt, bit 1: init_dialog
) {
    let canvas = crate::system_canvas();
    let title = bstr(title_idx);
    let sub = bstr(sub_idx);
    if (flags & 1) != 0 {
        gfx::views::dialog::draw_dialog_hold_prompt(
            canvas,
            title,
            sub,
            "Hold",
            "Safe",
            progress_percent,
        );
    } else {
        gfx::views::dialog::draw_dialog_progress(canvas, title, sub, progress_percent);
    }
    lcd.blit(canvas);
    if (flags & 2) != 0 {
        drivers::backlight::BACKLIGHT_DUTY.store(10, core::sync::atomic::Ordering::Relaxed);
        bsp::pins::BACKLIGHT.set_high();
        lcd.turn_on();
        bsp::set_status_led(bsp::StatusLed::Orange);
    }
}

#[cfg(feature = "filesystem")]
fn is_superblocks_blank(fs: &mut KernFS<Py25q16FlashDriver<bsp::FlashBus>>) -> bool {
    let buf = &mut crate::services::staging_buf()[..64];
    for addr in [0x0000u32, 0x1000u32] {
        if fs.dev.read_data(addr, buf).is_err() || buf.iter().any(|&b| b != 0xFF) {
            return false;
        }
    }
    true
}

#[cfg(feature = "filesystem")]
fn rescue_raw_calibration(
    fs: &mut KernFS<Py25q16FlashDriver<bsp::FlashBus>>,
    raw_calib: &mut [u8; 512],
) -> bool {
    #[cfg(feature = "target_k10pro")]
    {
        if fs.dev.read_data(0x020000, raw_calib).is_ok()
            && calib::CalibrationBlock::is_k10pro_factory_layout(raw_calib)
        {
            let converted = calib::CalibrationBlock::from_k10pro_factory(raw_calib);
            raw_calib.copy_from_slice(converted.to_bytes());
            return true;
        }
    }
    fs.dev.read_data(0x010000, raw_calib).is_ok()
        && crate::services::calibration::is_valid_calibration(raw_calib)
}

#[cfg(feature = "filesystem")]
fn has_valid_calib_file(vfs: &mut KernFS<'_, Py25q16FlashDriver<bsp::FlashBus>>) -> bool {
    crate::services::calibration::read_valid_calib_any(vfs, crate::services::staging_buf())
}

#[cfg(feature = "filesystem")]
fn finish_calib_or_warn(
    vfs: &mut KernFS<'_, Py25q16FlashDriver<bsp::FlashBus>>,
    raw_calib: &[u8; 512],
    has_hw_calib: bool,
) {
    if has_hw_calib {
        let _ = crate::services::calibration::persist_calib_bundle(vfs, raw_calib);
    } else {
        crate::orchestrator::compositor::queue_system_alert(bstr(10), bstr(11));
    }
    bsp::set_status_led(bsp::StatusLed::Off);
}

pub(crate) fn wait_keys_released(key_scanner: &mut KeypadScanner<bsp::BspKeyMatrix>) {
    while key_scanner.poll_matrix().is_some() {
        bsp::Board::wdt_feed();
        py32_hal::delay::delay_ms(10);
    }
    key_scanner.reset_gpio_pins();
    key_scanner.clear();
}

#[cfg(feature = "filesystem")]
fn confirm_corrupt_format(
    lcd: &mut St7565<bsp::LcdBus>,
    key_scanner: &mut KeypadScanner<bsp::BspKeyMatrix>,
    has_hw_calib: bool,
) -> bool {
    let sub_idx = if has_hw_calib { 1 } else { 2 };
    show_boot_screen(lcd, 0, sub_idx, 0, 3);
    wait_keys_released(key_scanner);

    let mut hold_ms = 0u16;
    let mut holding = false;
    let mut last_ms = py32_hal::delay::millis();
    let mut last_pct = 0u8;

    loop {
        bsp::Board::wdt_feed();
        while let Some((code, state)) = key_scanner.scan() {
            match (code, state) {
                (KeyCode::Menu | KeyCode::Key5, KeyState::Pressed | KeyState::Held) => {
                    holding = true;
                }
                (KeyCode::Menu | KeyCode::Key5, KeyState::Released) => {
                    holding = false;
                }
                (KeyCode::Exit, KeyState::Pressed) => {
                    wait_keys_released(key_scanner);
                    bsp::set_status_led(bsp::StatusLed::Off);
                    return false;
                }
                _ => {}
            }
        }

        let now = py32_hal::delay::millis();
        let dt = now.wrapping_sub(last_ms).min(100) as u16;
        last_ms = now;
        if dt > 0 {
            hold_ms = if holding {
                hold_ms.saturating_add(dt)
            } else {
                hold_ms.saturating_sub(dt << 1)
            };
            if hold_ms >= 1500 {
                return true;
            }
            let pct = ((hold_ms as u32 * 17) >> 8).min(100) as u8;
            if pct != last_pct {
                last_pct = pct;
                show_boot_screen(lcd, 0, sub_idx, pct, 1);
            }
        }
        py32_hal::delay::delay_ms(10);
    }
}

#[cfg(feature = "filesystem")]
fn recover_calibration_to_fs(
    lcd: &mut St7565<bsp::LcdBus>,
    vfs: &mut KernFS<'_, Py25q16FlashDriver<bsp::FlashBus>>,
) {
    let raw_calib = crate::services::staging_buf();
    let from_prov =
        crate::services::calibration::read_valid_calib(vfs, "/prov/calib.dat", raw_calib);
    let has_hw_calib = from_prov || rescue_raw_calibration(vfs, raw_calib);
    if has_hw_calib && crate::system::admits_physical_input() {
        show_boot_screen(lcd, 3, 4, 80, 2);
    }
    finish_calib_or_warn(vfs, raw_calib, has_hw_calib);
}

#[cfg(feature = "filesystem")]
#[inline(never)]
pub fn mount_or_format<'a>(
    lcd: &mut St7565<bsp::LcdBus>,
    key_scanner: &mut KeypadScanner<bsp::BspKeyMatrix>,
    filesystem: &mut KernFS<'a, Py25q16FlashDriver<bsp::FlashBus>>,
) {
    if filesystem.mount().is_err() {
        let blank = is_superblocks_blank(filesystem);
        let raw_calib = crate::services::staging_buf();
        let has_hw_calib = rescue_raw_calibration(filesystem, raw_calib);
        let do_format = if blank {
            true
        } else if crate::system::admits_physical_input() {
            confirm_corrupt_format(lcd, key_scanner, has_hw_calib)
        } else {
            false
        };

        if do_format {
            if crate::system::admits_physical_input() {
                show_boot_screen(lcd, if blank { 5 } else { 6 }, 7, 50, 2);
            }
            bsp::Board::wdt_feed();
            if filesystem.format(None).is_ok() {
                finish_calib_or_warn(filesystem, raw_calib, has_hw_calib);
                return;
            }
            bsp::set_status_led(bsp::StatusLed::Off);
        }

        crate::orchestrator::compositor::queue_system_alert(bstr(8), bstr(9));
    } else if !has_valid_calib_file(filesystem) {
        recover_calibration_to_fs(lcd, filesystem);
    }
}

#[cfg(feature = "filesystem")]
const INIT_MARK_BASE: u8 = 1 << 0;
#[cfg(feature = "filesystem")]
const INIT_MARK_SPLASHES: u8 = if cfg!(feature = "boot_assets") {
    1 << 1
} else {
    0
};
#[cfg(feature = "filesystem")]
const INIT_MARK_JINGLES: u8 = if cfg!(feature = "boot_jingle") {
    1 << 3
} else {
    0
};

#[cfg(feature = "filesystem")]
pub fn ensure_default_files(filesystem: &mut KernFS<'_, Py25q16FlashDriver<bsp::FlashBus>>) {
    let desired: u8 = INIT_MARK_BASE | INIT_MARK_SPLASHES | INIT_MARK_JINGLES;

    let mut init_buf = [0u8; 8];
    let done_mask = match filesystem.read_file("/sys/init.done", &mut init_buf) {
        Ok(n) if n >= 5 && &init_buf[..4] == b"INIT" => init_buf[4],
        Ok(n) if n >= 4 && &init_buf[..4] == b"INIT" => INIT_MARK_BASE,
        _ => 0,
    };

    if (done_mask & desired) != desired {
        if (done_mask & INIT_MARK_BASE) == 0 {
            crate::security::ensure_keychain(filesystem);
            let _ = filesystem.create_dir("/apps");
        }
        #[cfg(feature = "boot_assets")]
        if (done_mask & INIT_MARK_SPLASHES) == 0 {
            super::splash::provision_splashes(filesystem);
        }
        #[cfg(feature = "boot_jingle")]
        if (done_mask & INIT_MARK_JINGLES) == 0 {
            crate::services::melody::provision_jingles(filesystem);
        }

        let updated = [b'I', b'N', b'I', b'T', done_mask | desired];
        let _ = filesystem.write_file("/sys/init.done", &updated);
    }
}
