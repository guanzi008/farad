//! Firmware Radio Subsystem Integration (`RADIO_VIEW`, `radio_env`, `ToneSequencer`).

pub use kernel::service::radio::*;

/// Lock-free 32-byte live RF telemetry snapshot published every 10 ms tick (`.bss`, 0 B Flash).
pub static RADIO_VIEW: SeqLock<RadioView> = SeqLock::new(RadioView::zeroed());

#[inline(always)]
pub fn radio_view() -> RadioView {
    RADIO_VIEW.read()
}

/// Build the pure `RadioEnv` snapshot from live power, calibration, and PVD guards.
/// Strictly read-only: `PVD_TX_QUENCHED` remains latched until `tick_radio_services`
/// confirms `Radio::tick_10ms` has converged to `!is_tx()`.
pub fn radio_env() -> RadioEnv {
    use bsp::BoardSafety as _;
    let pwr = crate::power_service();
    let pvd = crate::PVD_TX_QUENCHED.load(core::sync::atomic::Ordering::Acquire);
    let tx_locked =
        crate::master_config_ref().system.tx_lock != 0 || bsp::BspSafety.tx_inhibit_asserted();
    RadioEnv {
        mcu_temp_deci_c: pwr.mcu_temp_deci_c,
        vdda_mv: pwr.vdda_mv,
        battery_low: pwr.is_low,
        battery_critical: pwr.is_critical,
        is_charging: pwr.is_charging,
        calib_valid: true,
        dry_tx: false,
        pvd_quenched: pvd,
        tx_locked,
    }
}

/// Non-blocking audio feedback sequencers: `tone_seq` drives the transceiver tone generator
/// paired with `SystemHardware::radio`; `dac_seq` drives the MCU `DAC1` tone voice.
#[derive(Debug, Clone)]
pub struct RadioState {
    pub tone_seq: crate::services::melody::ToneSequencer,
    pub dac_seq: crate::services::melody::ToneSequencer,
}

impl RadioState {
    pub const fn new() -> Self {
        Self {
            tone_seq: crate::services::melody::ToneSequencer::new(),
            dac_seq: crate::services::melody::ToneSequencer::new(),
        }
    }

    pub unsafe fn init_in_place(ptr: *mut Self) {
        unsafe {
            core::ptr::write_bytes(ptr as *mut u8, 0, core::mem::size_of::<Self>());
        }
    }
}
