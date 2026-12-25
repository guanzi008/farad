//! Bidirectional `DMA1` Baseband Audio Streaming (`TIM15`/`ADC1` RX + `TIM7`/`DAC1` TX)
//! and the hardware `DAC1` triangle-wave tone voice.
//!
//! Hardware allocation (silicon-verified against `PY32F071xB`):
//! - RX: `TIM15` `TRGO` (`EXTSEL = 0b101`) -> `ADC1` -> `DMA1_Ch1` (`SYSCFG` req `0x00`)
//!   circular ping-pong `2 × 128 × u16` (`512 B` in `.uninit`, dynamic `1..=100 kHz`).
//! - TX: `TIM7` `TRGO` (`TSEL1 = 0b010`) -> `DAC1` (`CR_DMAEN1`) <- `DMA1_Ch7` (`SYSCFG` req `0x01`)
//!   circular ping-pong `2 × 64 × u16` (`256 B` in `.uninit`, dynamic `1..=100 kHz`).
//! - Tone: `TIM7` `TRGO` -> `DAC1` hardware triangle generator (zero DMA, zero CPU).
//!
//! `TIM7` and `DAC1` are shared by the TX stream and the tone voice; callers arbitrate ownership.

use crate::pac::{adc, dac, dma, rcc, tim};

pub const AUDIO_RX_HALF_SAMPLES: usize = 128;
pub const AUDIO_RX_BUF_SAMPLES: usize = AUDIO_RX_HALF_SAMPLES * 2;
pub const AUDIO_TX_HALF_SAMPLES: usize = 64;
pub const AUDIO_TX_BUF_SAMPLES: usize = AUDIO_TX_HALF_SAMPLES * 2;

/// `DAC1` mid-rail code (`VDDA / 2`) used as the quiet park level.
pub const DAC_MID_RAIL: u16 = 2048;
/// Triangle base code: `1792 + 511` peaks just under mid-rail headroom (~410 mVpp swing).
const DAC_TONE_BASE: u32 = 1792;
/// Timer master mode `MMS = 010` (update event drives `TRGO`).
const CR2_MMS_UPDATE: u32 = 0b010 << 4;

const TIM15: tim::TimerInstance = tim::TimerInstance(tim::TIM15_BASE);
const TIM7: tim::TimerInstance = tim::TimerInstance(tim::TIM7_BASE);

/// `DMA1_Ch1` circular RX ping-pong buffer (`2 × 128 × u16 = 512 B`, zero `.bss` init).
#[unsafe(link_section = ".uninit")]
static mut AUDIO_RX_PINGPONG: [u16; AUDIO_RX_BUF_SAMPLES] = [0; AUDIO_RX_BUF_SAMPLES];

/// `DMA1_Ch7` circular TX ping-pong buffer (`2 × 64 × u16 = 256 B`, zero `.bss` init).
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

#[inline(always)]
fn apb2_set(bits: u32) {
    unsafe { rcc::RCC_APB2ENR.write_volatile(rcc::RCC_APB2ENR.read_volatile() | bits) }
}

#[inline(always)]
fn apb2_clear(bits: u32) {
    unsafe { rcc::RCC_APB2ENR.write_volatile(rcc::RCC_APB2ENR.read_volatile() & !bits) }
}

/// Compute 16-bit timer `ARR` for `rate_hz` (`PSC = 0`) using the hardware 32÷32 divider.
#[inline(always)]
pub fn timer_arr_for_rate(sysclk_hz: u32, rate_hz: u32) -> u32 {
    let rate = rate_hz.clamp(1_000, 100_000);
    crate::div::udiv(sysclk_hz, rate)
        .saturating_sub(1)
        .clamp(1, 0xFFFF)
}

/// Run a timer as a free-running `TRGO` pacer with reload `arr` (`PSC = 0`).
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

/// Configure one `DMA1` channel as a 16-bit circular ping-pong transfer with `SYSCFG` remap.
fn arm_circular_dma(ch: u8, req_id: u8, periph: u32, mem: u32, len: usize, extra: u32) {
    crate::dma::DmaChannel::new(ch).remap(req_id);
    unsafe {
        dma::ccr(ch).write_volatile(0);
        dma::DMA_IFCR.write_volatile(dma::gif(ch));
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

/// Configure `TIM15` `TRGO` @ `rate_hz` + `ADC1` (`ch`, default `4` = `PA4`) + `DMA1_Ch1` ping-pong RX.
pub fn start_rx_dma(sysclk_hz: u32, rate_hz: u32, channel: u8) {
    let ch = if channel == 0 { 4 } else { channel.min(17) };
    apb2_set(rcc::APB2ENR_TIM15);
    crate::rcc::enable_dma1();
    if ch == 4 {
        // Provide high-Z mid-rail DC bias on PA4 for AC-coupled AF/mic capture.
        crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
        apb1_set(rcc::APB1ENR_DAC);
        unsafe {
            dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
            dac::DAC_CR.write_volatile(dac::CR_EN1 | dac::CR_BOFF1);
        }
    }
    arm_circular_dma(
        crate::dma::CH_ADC1,
        crate::dma::req::ADC1,
        adc::ADC_DR as u32,
        core::ptr::addr_of!(AUDIO_RX_PINGPONG) as u32,
        AUDIO_RX_BUF_SAMPLES,
        0,
    );
    unsafe {
        adc::ADC_SQR1.write_volatile(0);
        adc::ADC_SQR3.write_volatile(ch as u32);
        // Use fast 13.5-cycle sample time (0b010) on the streaming channel (up to ~460 ksps @ 12 MHz
        // ADC clock) instead of the 239.5-cycle telemetry default that caps out at ~47 kHz.
        if ch < 10 {
            let shift = (ch as u32) * 3;
            let v = adc::ADC_SMPR3.read_volatile();
            adc::ADC_SMPR3.write_volatile((v & !(0b111 << shift)) | (0b010 << shift));
        }
        let prev_cr2 = adc::ADC_CR2.read_volatile();
        if (prev_cr2 & adc::CR2_ADON) == 0 {
            adc::ADC_CR2.write_volatile(prev_cr2 | adc::CR2_ADON);
            crate::delay::delay_us(150); // tSTAB after Adc::power_down()
        }
        let cr2 = (adc::ADC_CR2.read_volatile() & !adc::CR2_EXTSEL_MASK)
            | adc::CR2_ADON
            | adc::CR2_DMA
            | adc::CR2_EXTTRIG
            | adc::CR2_EXTSEL_TIM15_TRGO;
        adc::ADC_CR2.write_volatile(cr2);
    }
    start_trgo_pacer(TIM15, timer_arr_for_rate(sysclk_hz, rate_hz));
}

/// Stop `TIM15` + `DMA1_Ch1` RX audio capture and restore `ADC1` to software-triggered telemetry mode.
pub fn stop_rx_dma() {
    stop_pacer(TIM15);
    apb2_clear(rcc::APB2ENR_TIM15);
    unsafe {
        dma::ccr(crate::dma::CH_ADC1).write_volatile(0);
        let cr2 = (adc::ADC_CR2.read_volatile()
            & !(adc::CR2_DMA | adc::CR2_EXTTRIG | adc::CR2_EXTSEL_MASK))
            | adc::CR2_EXTSEL_SWSTART;
        adc::ADC_CR2.write_volatile(cr2);
        adc::ADC_SMPR3.write_volatile(0x3FFF_FFFF); // Restore 239.5-cycle high-Z telemetry sample time
        adc::ADC_SQR3.write_volatile(8); // Restore battery telemetry channel
        // Release high-Z bias only if DAC1 is not running DMA TX or triangle wave.
        if (dac::DAC_CR.read_volatile() & (dac::CR_DMAEN1 | dac::CR_TEN1)) == 0 {
            dac::DAC_CR.write_volatile(0);
            apb1_clear(rcc::APB1ENR_DAC);
        }
    }
}

/// Poll `DMA1_Ch1` half/full transfer flags and return the ready `128`-sample RX slice.
pub fn poll_rx_half() -> Option<&'static [u16; AUDIO_RX_HALF_SAMPLES]> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let base = core::ptr::addr_of!(AUDIO_RX_PINGPONG) as *const u16;
        let half = if (isr & dma::htif(crate::dma::CH_ADC1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::htif(crate::dma::CH_ADC1));
            base
        } else if (isr & dma::tcif(crate::dma::CH_ADC1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::tcif(crate::dma::CH_ADC1));
            base.add(AUDIO_RX_HALF_SAMPLES)
        } else {
            return None;
        };
        Some(&*(half as *const [u16; AUDIO_RX_HALF_SAMPLES]))
    }
}

/// Configure `TIM7` `TRGO` @ `rate_hz` + `DMA1_Ch7` -> `DAC1_DHR12R1` circular ping-pong TX.
pub fn start_tx_dma(sysclk_hz: u32, rate_hz: u32, buffered: bool) {
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
    apb1_set(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    crate::rcc::enable_dma1();
    unsafe {
        // Pre-fill ping-pong ring with mid-rail DC for a pop-free stream start.
        let buf = core::ptr::addr_of_mut!(AUDIO_TX_PINGPONG) as *mut u16;
        for i in 0..AUDIO_TX_BUF_SAMPLES {
            buf.add(i).write_volatile(DAC_MID_RAIL);
        }
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
        let boff = if buffered { 0 } else { dac::CR_BOFF1 };
        // Enable DAC1 at mid-rail and settle tWAKEUP (15 us) before arming TIM7/DMA (zero click/pop).
        dac::DAC_CR.write_volatile(dac::CR_EN1 | boff);
        crate::delay::delay_us(15);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1 | boff | dac::CR_TEN1 | dac::CR_TSEL1_TIM7 | dac::CR_DMAEN1,
        );
    }
    arm_circular_dma(
        crate::dma::CH_DAC1,
        crate::dma::req::DAC1,
        dac::DAC_DHR12R1 as u32,
        core::ptr::addr_of!(AUDIO_TX_PINGPONG) as u32,
        AUDIO_TX_BUF_SAMPLES,
        dma::CCR_DIR,
    );
    start_trgo_pacer(TIM7, timer_arr_for_rate(sysclk_hz, rate_hz));
}

/// Poll `DMA1_Ch7` half/full transfer flags and return the next free `64`-sample TX half-buffer.
pub fn poll_tx_half() -> Option<&'static mut [u16; AUDIO_TX_HALF_SAMPLES]> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let base = core::ptr::addr_of_mut!(AUDIO_TX_PINGPONG) as *mut u16;
        let half = if (isr & dma::htif(crate::dma::CH_DAC1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::htif(crate::dma::CH_DAC1));
            base
        } else if (isr & dma::tcif(crate::dma::CH_DAC1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::tcif(crate::dma::CH_DAC1));
            base.add(AUDIO_TX_HALF_SAMPLES)
        } else {
            return None;
        };
        Some(&mut *(half as *mut [u16; AUDIO_TX_HALF_SAMPLES]))
    }
}

/// Stop `TIM7` + `DMA1_Ch7` + `DAC1` TX stream cleanly, returning `PA4` to high-Z analog.
pub fn stop_tx_dma() {
    stop_pacer(TIM7);
    unsafe {
        dma::ccr(crate::dma::CH_DAC1).write_volatile(0);
        dac::DAC_CR.write_volatile(0);
    }
    apb1_clear(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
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
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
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
