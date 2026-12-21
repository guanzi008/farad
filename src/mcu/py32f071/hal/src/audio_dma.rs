//! Bidirectional `DMA1` Baseband Audio Streaming (`TIM6`/`ADC1` 24 kHz RX + `TIM7`/`DAC1` 12 kHz TX)
//! and the hardware `DAC1` triangle-wave tone voice.
//!
//! Hardware allocation (`docs/active/silicon-dma-audio-and-k10pro.md §3`):
//! - RX: `PA4` (`BK4829 AF_OUT`, `ADC1_IN4`) <- `TIM6` `TRGO` @ `24 kHz` -> `DMA1_Ch1` circular
//!   ping-pong `2 × 128 × u16` (`512 B`, `HTIF1`/`TCIF1` every `5.33 ms`, `< 1.5%` CPU).
//! - TX: `TIM7` `TRGO` @ `12 kHz` -> `DMA1_Ch7` -> `DAC1_DHR12R1` (`PA4` / `PB1`).
//! - Tone: `TIM7` `TRGO` -> `DAC1` hardware triangle generator (zero DMA, zero CPU).
//!
//! `TIM7` and `DAC1` are shared by the TX stream and the tone voice; callers arbitrate ownership.

use crate::pac::{adc, dac, dma, rcc, tim};

pub const AUDIO_RX_HALF_SAMPLES: usize = 128;
pub const AUDIO_RX_BUF_SAMPLES: usize = AUDIO_RX_HALF_SAMPLES * 2;
pub const AUDIO_TX_HALF_SAMPLES: usize = 64;
pub const AUDIO_TX_BUF_SAMPLES: usize = AUDIO_TX_HALF_SAMPLES * 2;

/// `DAC1` mid-rail code (`VDDA / 2`) used as the quiet park level.
const DAC_MID_RAIL: u32 = 2048;
/// Triangle base code: `1792 + 511` peaks just under mid-rail headroom (~410 mVpp swing).
const DAC_TONE_BASE: u32 = 1792;
/// Basic timer master mode `MMS = 010` (update event drives `TRGO`).
const CR2_MMS_UPDATE: u32 = 0b010 << 4;

const TIM6: tim::TimerInstance = tim::TimerInstance(tim::TIM6_BASE);
const TIM7: tim::TimerInstance = tim::TimerInstance(tim::TIM7_BASE);

/// `DMA1_Ch1` circular RX ping-pong buffer (`2 × 128 × u16 = 512 B`).
#[unsafe(link_section = ".uninit")]
static mut AUDIO_RX_PINGPONG: [u16; AUDIO_RX_BUF_SAMPLES] = [0; AUDIO_RX_BUF_SAMPLES];

/// `DMA1_Ch7` circular TX ping-pong buffer (`2 × 64 × u16 = 256 B`).
#[unsafe(link_section = ".uninit")]
static mut AUDIO_TX_PINGPONG: [u16; AUDIO_TX_BUF_SAMPLES] = [0; AUDIO_TX_BUF_SAMPLES];

#[inline(always)]
fn apb1_set(bits: u32) {
    unsafe { rcc::RCC_APB1ENR.write_volatile(rcc::RCC_APB1ENR.read_volatile() | bits) }
}

#[inline(always)]
fn apb1_clear(bits: u32) {
    unsafe { rcc::RCC_APB1ENR.write_volatile(rcc::RCC_APB1ENR.read_volatile() & !bits) }
}

/// Run a basic timer as a free-running `TRGO` pacer with reload `arr` (`PSC = 0`).
fn start_trgo_pacer(t: tim::TimerInstance, arr: u32) {
    unsafe {
        t.cr1().write_volatile(0);
        t.psc().write_volatile(0);
        t.arr().write_volatile(arr);
        t.cr2().write_volatile(CR2_MMS_UPDATE);
        t.egr().write_volatile(tim::EGR_UG);
        t.cr1().write_volatile(tim::CR1_CEN);
    }
}

#[inline(always)]
fn stop_pacer(t: tim::TimerInstance) {
    unsafe { t.cr1().write_volatile(0) }
}

/// Configure one `DMA1` channel as a 16-bit circular ping-pong transfer.
fn arm_circular_dma(ch: u8, periph: u32, mem: u32, len: usize, extra: u32) {
    unsafe {
        dma::ccr(ch).write_volatile(0);
        dma::cndtr(ch).write_volatile(len as u32);
        dma::cpar(ch).write_volatile(periph);
        dma::cmar(ch).write_volatile(mem);
        dma::ccr(ch).write_volatile(
            (1 << dma::CCR_MSIZE_SHIFT)
                | (1 << dma::CCR_PSIZE_SHIFT)
                | dma::CCR_MINC
                | dma::CCR_CIRC
                | dma::CCR_EN
                | extra,
        );
    }
}

/// Configure `TIM6` @ `24 kHz` TRGO + `ADC1` (`CH4` = `PA4`) + `DMA1_Ch1` circular ping-pong RX.
pub fn start_rx_dma_24khz(sysclk_hz: u32) {
    apb1_set(rcc::APB1ENR_TIM6);
    unsafe {
        rcc::RCC_AHBENR.write_volatile(rcc::RCC_AHBENR.read_volatile() | rcc::AHBENR_DMA1);
    }
    arm_circular_dma(
        1,
        adc::ADC_DR as u32,
        core::ptr::addr_of!(AUDIO_RX_PINGPONG) as u32,
        AUDIO_RX_BUF_SAMPLES,
        dma::CCR_HTIE | dma::CCR_TCIE,
    );
    unsafe {
        adc::ADC_SQR1.write_volatile(0);
        adc::ADC_SQR3.write_volatile(4);
        let cr2 = adc::ADC_CR2.read_volatile();
        adc::ADC_CR2.write_volatile(cr2 | adc::CR2_DMA | adc::CR2_EXTTRIG);
    }
    start_trgo_pacer(TIM6, (sysclk_hz / 24_000).saturating_sub(1).max(1));
}

/// Stop `TIM6` + `DMA1_Ch1` RX audio capture cleanly.
pub fn stop_rx_dma() {
    stop_pacer(TIM6);
    unsafe { dma::ccr(1).write_volatile(0) }
}

/// Poll `DMA1_Ch1` half/full transfer flags and return the ready `128`-sample RX slice.
pub fn poll_rx_half() -> Option<&'static [u16; AUDIO_RX_HALF_SAMPLES]> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let base = core::ptr::addr_of!(AUDIO_RX_PINGPONG) as *const u16;
        let half = if (isr & dma::htif(1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::htif(1));
            base
        } else if (isr & dma::tcif(1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::tcif(1));
            base.add(AUDIO_RX_HALF_SAMPLES)
        } else {
            return None;
        };
        Some(&*(half as *const [u16; AUDIO_RX_HALF_SAMPLES]))
    }
}

/// Configure `TIM7` @ `12 kHz` TRGO + `DMA1_Ch7` -> `DAC1_DHR12R1` circular ping-pong TX.
pub fn start_tx_dma_12khz(sysclk_hz: u32) {
    apb1_set(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    unsafe {
        rcc::RCC_AHBENR.write_volatile(rcc::RCC_AHBENR.read_volatile() | rcc::AHBENR_DMA1);
    }
    arm_circular_dma(
        7,
        dac::DAC_DHR12R1 as u32,
        core::ptr::addr_of!(AUDIO_TX_PINGPONG) as u32,
        AUDIO_TX_BUF_SAMPLES,
        dma::CCR_DIR,
    );
    start_trgo_pacer(TIM7, (sysclk_hz / 12_000).saturating_sub(1).max(1));
}

pub fn stop_tx_dma() {
    stop_pacer(TIM7);
    unsafe { dma::ccr(7).write_volatile(0) }
}

/// Start (or retune) the hardware `DAC1` (`PA4`) triangle-wave tone paced by `TIM7` `TRGO`.
///
/// Decoupled from the RF transceiver (zero SPI writes, zero DMA, zero CPU). Amplitude `511` LSB
/// gives one triangle period every `2 × 511 ≈ 1024` `TRGO` ticks, so `ARR = sysclk / (hz << 10)`
/// via the hardware 32÷32 divider.
pub fn start_dac_tone_hz(freq_hz: u16, sysclk_hz: u32) {
    let hz = (freq_hz as u32).clamp(120, 4000);
    let arr = crate::div::udiv(sysclk_hz, hz << 10)
        .saturating_sub(1)
        .clamp(1, 0xFFFF);
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
    apb1_set(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_TONE_BASE);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1
                | dac::CR_TEN1
                | dac::CR_TSEL1_TIM7
                | dac::CR_WAVE1_TRIANGLE
                | dac::CR_MAMP1_511,
        );
    }
    start_trgo_pacer(TIM7, arr);
}

/// Silence the `DAC1` tone while parking `PA4` at mid-rail DC to avoid speaker PA pops.
pub fn mute_dac_tone() {
    stop_pacer(TIM7);
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL);
        dac::DAC_CR.write_volatile(dac::CR_EN1);
    }
}

/// Power down `TIM7` and `DAC1`, returning `PA4` to high-Z analog (zero load on `AF_OUT`).
pub fn stop_dac_tone() {
    stop_pacer(TIM7);
    unsafe { dac::DAC_CR.write_volatile(0) }
    apb1_clear(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
}
