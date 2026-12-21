//! Unified Property & Live Telemetry/Control Bus (`0x00..=0xFE`).

use super::{active_caller_pid, active_slot_scan};
use kernel::proc::abi::KRX_ABI_VERSION;
use kernel::service::PowerService;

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
    let power_id = id.wrapping_sub(prop::BATT_MV);
    if power_id <= (prop::BATT_CRIT - prop::BATT_MV) {
        return match id {
            prop::BATT_MV => p.battery_voltage_mv() as usize,
            prop::BATT_PCT => p.battery_percentage() as usize,
            prop::BATT_MA => p.battery_current_ma() as usize,
            prop::BATT_TYPE => p.battery_type() as usize,
            prop::BATT_ADC => p.raw_battery_adc() as usize,
            prop::MCU_TEMP => p.mcu_temperature_deci_c() as u16 as usize,
            prop::CHARGING => usize::from(p.is_charging),
            prop::BATT_LOW => usize::from(p.is_low()),
            prop::BATT_CRIT => usize::from(p.is_critical()),
            _ => 0,
        };
    }
    match id {
        prop::OS_VERSION => KRX_ABI_VERSION as usize,
        prop::TICKS_MS => py32_hal::delay::millis() as usize,
        prop::CPU_HZ => py32_hal::rcc::sysclk_hz() as usize,
        prop::STACK_FREE => kernel::sys::SystemDiagnostics::stack_margin_bytes() as u16 as usize,
        prop::RAND32 => crate::services::trng::next_u32() as usize,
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
        prop::AUD_MIC_LEVEL | prop::RF_FREQ..=0xFE => super::super::radio::radio_prop_get(id),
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
                return ::abi::Status::Unsupported.to_raw();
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
        prop::TRAY_ICON => super::super::ui::set_tray_icon(val as u8) as usize,
        prop::RF_FREQ..=0xFE => super::super::radio::radio_prop_set(id, val),
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}

pub unsafe fn op_sys_prop(a0: usize, a1: usize, _a2: usize) -> usize {
    use ::abi::{prop, sub::sys_prop};
    let id = a0 as u8;
    let mode = (a0 >> 8) as u8;
    if id >= 0xC0 {
        if let Some(cap) = required_live_cap(id)
            && !super::super::has_cap(cap)
        {
            return ::abi::Status::PermissionDenied.to_raw();
        }
        if mode != sys_prop::GET
            && id == prop::RF_TX
            && a1 != 0
            && !super::super::has_cap(::abi::Cap::RadioTx)
        {
            return super::super::radio::RF_TX_DENIED;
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
            if !super::super::has_cap(::abi::Cap::Preferences) {
                return ::abi::Status::PermissionDenied.to_raw();
            }
            usize::from(!cfg.prop_set(id, val))
        }
        _ => ::abi::Status::InvalidArg.to_raw(),
    }
}
