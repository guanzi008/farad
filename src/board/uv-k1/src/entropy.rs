//! Physical Hardware Entropy Collector for PY32F071.
//!
//! Strictly UID-free: harvests only live physical noise across independent silicon domains
//! so RNG outputs can never expose hardware identity or root keys:
//! 1. SysTick sub-microsecond 24-bit countdown (`SYST_CVR`, 48/72 MHz HSI/PLL).
//! 2. TIM2 32-bit microsecond timer (`TIM2_CNT`).
//! 3. ADC1 regular (`ADC_DR`) and injected (`ADC_JDR1..3`: VBAT, VREFINT, MCU die temp)
//!    thermal & quantization noise LSBs.
//! 4. RTC low counter (`RTC_CNTL`) driven by independent 32.768 kHz LSI/LSE oscillator.

use py32_hal as hal;
use py32_pac as pac;

/// Sample live physical noise across timers, ADC1 injected/regular registers, and RTC.
/// Never reads MCU UID or static factory data.
pub fn sample_hardware_noise() -> u32 {
    let mut entropy = unsafe { pac::SYST_CVR.read_volatile() & 0x00FF_FFFF }
        ^ hal::time::now_us().rotate_left(13);

    unsafe {
        if (pac::rcc::RCC_APB2ENR.read_volatile() & pac::rcc::APB2ENR_ADC1) != 0 {
            entropy ^= pac::adc::ADC_DR.read_volatile().rotate_left(7)
                ^ pac::adc::ADC_JDR1.read_volatile()
                ^ pac::adc::ADC_JDR2.read_volatile().rotate_left(11)
                ^ pac::adc::ADC_JDR3.read_volatile().rotate_left(23);
        }
        if (pac::rcc::RCC_APB1ENR.read_volatile() & pac::rcc::APB1ENR_RTCAPB) != 0 {
            entropy ^= pac::rtc::RTC_CNTL.read_volatile().rotate_left(19);
        }
    }
    entropy
}
