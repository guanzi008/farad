//! System Telemetry and Periodic ADC Battery / Temperature Sampling.

use py32_hal::adc::Adc;

pub fn sample_battery_and_system(adc: &Adc, audio_active: bool) {
    let (raw_adc, vdda_mv, mcu_temp) = adc.sample_injected_telemetry();
    crate::services::trng::feed(
        crypto::trng::EntropySource::AdcThermal,
        (raw_adc as u32) ^ ((vdda_mv as u32) << 8) ^ ((mcu_temp as u16 as u32) << 16),
        3,
    );

    let radio = crate::services::radio_ref();
    let power_service = crate::power_service();

    let slot = radio.active_vfo;
    let ch = radio.active();
    let periph = drivers::battery::PeripheralState {
        backlight_level: drivers::backlight::current_level_10(),
        tx_active: radio.is_slot_tx(slot),
        tx_power_level: ch.power_level() as u8,
        rx_active: radio.is_slot_rx(slot),
        audio_active,
        keypad_led: false,
    };

    power_service.update_adc(raw_adc, vdda_mv, mcu_temp, &periph);
}
