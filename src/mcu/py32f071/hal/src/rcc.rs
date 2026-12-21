//! Clock tree initialization and peripheral clock gating.
//!
//! The K1 bootloader already configures HSI to 48 MHz and sets the flash
//! wait state to 1WS before jumping to user firmware at 0x0800_2800.
//! We confirm the clock state and provide functions to enable peripheral clocks.

use core::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use pac::rcc;

static mut BOOT_ICSCR: u32 = 0;
static SYSCLK_HZ: AtomicU32 = AtomicU32::new(48_000_000);
static RADIO_HALF_BIT_CYCLES: AtomicU32 = AtomicU32::new(11);

#[inline(always)]
fn store_cached_clocks(hz: u32) -> u32 {
    SYSCLK_HZ.store(hz, Ordering::Relaxed);
    RADIO_HALF_BIT_CYCLES.store((hz >> 22).max(2), Ordering::Relaxed);
    hz
}

#[inline(always)]
fn refresh_cached_clocks() -> u32 {
    store_cached_clocks(probe_sysclk_hz())
}

/// Confirm the bootloader's clock configuration and enable GPIO port clocks.
/// Must be called before any GPIO, SPI, UART, or timer initialization.
pub fn init() {
    unsafe {
        if BOOT_ICSCR == 0 {
            BOOT_ICSCR = rcc::RCC_ICSCR.read_volatile();
        }
    }
    refresh_cached_clocks();
    // Enable all GPIO port clocks (A, B, C, F) and AHB hardware 32-bit divider (`DIV`)
    enable_gpio_clocks();
    enable_div();
}

/// Enable the AHB hardware 32÷32 divider (`DIV` @ `0x4002_3800`).
pub fn enable_div() {
    unsafe {
        let val = rcc::RCC_AHBENR.read_volatile();
        rcc::RCC_AHBENR.write_volatile(val | rcc::AHBENR_DIV);
    }
}

/// Enable clocks for all GPIO ports used on the K1 board.
pub fn enable_gpio_clocks() {
    unsafe {
        let val = rcc::RCC_IOPENR.read_volatile();
        rcc::RCC_IOPENR.write_volatile(
            val | rcc::IOPENR_GPIOA | rcc::IOPENR_GPIOB | rcc::IOPENR_GPIOC | rcc::IOPENR_GPIOF,
        );
    }
}

/// Enable the SPI1 peripheral clock (APB2).
pub fn enable_spi1() {
    unsafe {
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_SPI1);
    }
}

/// Enable the USART1 peripheral clock (APB2).
pub fn enable_usart1() {
    unsafe {
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_USART1);
    }
}

/// Enable the USART3 peripheral clock (APB1).
pub fn enable_usart3() {
    unsafe {
        let val = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(val | rcc::APB1ENR_USART3);
    }
}

/// Enable the ADC1 peripheral clock (APB2) and set a clock-safe prescaler (`ADCCLK <= 12 MHz`).
pub fn enable_adc1() {
    resync_adc_prescaler(sysclk_hz());
    unsafe {
        // Enable ADC1 peripheral clock on APB2
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_ADC1);
    }
}

/// Keep `ADCCLK <= 12 MHz` across all system clock speeds (`PCLK/4` for <=48 MHz, `PCLK/6` at 72 MHz).
pub fn resync_adc_prescaler(sysclk_hz: u32) {
    unsafe {
        let div_bits = if sysclk_hz > 48_000_000 { 0b10 } else { 0b01 };
        let cr = rcc::RCC_CR.read_volatile();
        rcc::RCC_CR.write_volatile((cr & !(0b11 << 21)) | (div_bits << 21));
    }
}

/// Enable the TIM1 peripheral clock (APB2).
pub fn enable_tim1() {
    unsafe {
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_TIM1);
    }
}

/// Enable the TIM2 peripheral clock (APB1).
pub fn enable_tim2() {
    unsafe {
        let val = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(val | rcc::APB1ENR_TIM2);
    }
}

/// Enable the TIM3 peripheral clock (APB1).
pub fn enable_tim3() {
    unsafe {
        let val = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(val | rcc::APB1ENR_TIM3);
    }
}

/// Enable the TIM16 peripheral clock (APB2).
pub fn enable_tim16() {
    unsafe {
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_TIM16);
    }
}

/// Enable the DMA1 peripheral clock (AHB1).
pub fn enable_dma1() {
    unsafe {
        let val = rcc::RCC_AHBENR.read_volatile();
        rcc::RCC_AHBENR.write_volatile(val | rcc::AHBENR_DMA1);
    }
}

/// Enable the I2C1 peripheral clock (APB1).
pub fn enable_i2c1() {
    unsafe {
        let val = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(val | rcc::APB1ENR_I2C1);
    }
}

/// Enable the SYSCFG peripheral clock (APB2).
pub fn enable_syscfg() {
    unsafe {
        let val = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile(val | rcc::APB2ENR_SYSCFG);
    }
}

/// Enable the CRC peripheral clock (AHB1).
pub fn enable_crc() {
    unsafe {
        let val = rcc::RCC_AHBENR.read_volatile();
        rcc::RCC_AHBENR.write_volatile(val | rcc::AHBENR_CRC);
    }
}

/// Enable the PWR peripheral clock (APB1).
pub fn enable_pwr() {
    unsafe {
        let val = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(val | rcc::APB1ENR_PWR);
    }
}

/// Ensure the internal 32.768 kHz LSI oscillator is enabled and ready.
pub fn enable_lsi() {
    unsafe {
        let csr = rcc::RCC_CSR.read_volatile();
        if (csr & rcc::CSR_LSION) == 0 {
            rcc::RCC_CSR.write_volatile(csr | rcc::CSR_LSION);
        }
        let mut timeout = 50_000u32;
        while (rcc::RCC_CSR.read_volatile() & rcc::CSR_LSIRDY) == 0 && timeout > 0 {
            timeout -= 1;
        }
    }
}

/// Enable LPTIM1 clock gated on LSI (~32.768 kHz).
pub fn enable_lptim1_lsi() {
    enable_lsi();
    unsafe {
        let ccipr = rcc::RCC_CCIPR.read_volatile();
        rcc::RCC_CCIPR
            .write_volatile((ccipr & !rcc::CCIPR_LPTIM1SEL_MASK) | rcc::CCIPR_LPTIM1SEL_LSI);
        let apb1 = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(apb1 | rcc::APB1ENR_LPTIM);
    }
}

/// Enable RTC APB clock, unlock backup domain, and attempt to select the external
/// `32.768 kHz` LSE crystal (`X400` on UV-K10 Pro) without clobbering an already-running
/// VBAT-backed RTC. Returns `true` if LSE locked and is driving RTC, or `false` if no
/// LSE crystal is present (caller should fall back to `enable_rtc_lsi`).
pub fn enable_rtc_lse() -> bool {
    enable_pwr();
    crate::pwr::set_backup_write_enabled(true);
    unsafe {
        let apb1 = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(apb1 | rcc::APB1ENR_RTCAPB);
        let bdcr = rcc::RCC_BDCR.read_volatile();
        let sel = bdcr & rcc::BDCR_RTCSEL_MASK;
        if (bdcr & rcc::BDCR_RTCEN) != 0
            && sel == rcc::BDCR_RTCSEL_LSE
            && (bdcr & rcc::BDCR_LSERDY) != 0
        {
            return true;
        }
        // `RTCSEL` is write-once until backup domain reset (`BDCR_BDRST`).
        if sel != 0 && sel != rcc::BDCR_RTCSEL_LSE {
            rcc::RCC_BDCR.write_volatile(bdcr | rcc::BDCR_BDRST);
            rcc::RCC_BDCR.write_volatile(0);
        }
        let cur0 = rcc::RCC_BDCR.read_volatile();
        rcc::RCC_BDCR.write_volatile(cur0 | rcc::BDCR_LSEON);
        let mut timeout = 2_000_000u32;
        while (rcc::RCC_BDCR.read_volatile() & rcc::BDCR_LSERDY) == 0 {
            timeout -= 1;
            if timeout == 0 {
                // No external 32.768 kHz crystal populated; disable LSE to save current.
                let cur = rcc::RCC_BDCR.read_volatile();
                rcc::RCC_BDCR.write_volatile(cur & !rcc::BDCR_LSEON);
                return false;
            }
        }
        let cur = rcc::RCC_BDCR.read_volatile();
        rcc::RCC_BDCR.write_volatile(
            (cur & !rcc::BDCR_RTCSEL_MASK) | rcc::BDCR_RTCSEL_LSE | rcc::BDCR_RTCEN,
        );
        true
    }
}

/// Returns `true` if the backup-domain RTC is already enabled and clocked.
#[inline]
pub fn is_rtc_enabled() -> bool {
    unsafe { (rcc::RCC_BDCR.read_volatile() & rcc::BDCR_RTCEN) != 0 }
}

/// Enable RTC APB clock, unlock backup domain, and select LSI as RTC clock source.
pub fn enable_rtc_lsi() {
    enable_pwr();
    crate::pwr::set_backup_write_enabled(true);
    enable_lsi();
    unsafe {
        let apb1 = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile(apb1 | rcc::APB1ENR_RTCAPB);
        let bdcr = rcc::RCC_BDCR.read_volatile();
        if (bdcr & rcc::BDCR_RTCEN) == 0 || (bdcr & rcc::BDCR_RTCSEL_MASK) != rcc::BDCR_RTCSEL_LSI {
            rcc::RCC_BDCR.write_volatile(
                (bdcr & !rcc::BDCR_RTCSEL_MASK) | rcc::BDCR_RTCSEL_LSI | rcc::BDCR_RTCEN,
            );
        }
    }
}

/// Enable or disable hardware CTC auto-trim of 16 MHz HSI (PLL x3 = 48 MHz) locked to `USBD_SOF`.
pub fn set_ctc_usb_sof(enable: bool) {
    unsafe {
        let rcc_b = rcc::RCC_BASE as *mut u32;
        let apb1 = rcc_b.byte_add(0x3C);
        let ctc = rcc::CTC_BASE as *mut u32;
        if enable {
            let en = apb1.read_volatile();
            let ctl0_mask = rcc::CTC_CTL0_AUTOTRIM | rcc::CTC_CTL0_CNTEN;
            if (en & rcc::APB1ENR_CTC) != 0 && (ctc.read_volatile() & ctl0_mask) == ctl0_mask {
                return;
            }
            apb1.write_volatile(en | rcc::APB1ENR_CTC);
            let rstr1 = rcc_b.byte_add(0x2C);
            let r = rstr1.read_volatile();
            rstr1.write_volatile(r | rcc::APBRSTR1_CTCRST);
            rstr1.write_volatile(r & !rcc::APBRSTR1_CTCRST);
            ctc.byte_add(0x04).write_volatile(rcc::CTC_CTL1_USB_SOF_48M);
            ctc.write_volatile(ctc.read_volatile() | ctl0_mask);
        } else if (apb1.read_volatile() & rcc::APB1ENR_CTC) != 0 {
            ctc.write_volatile(
                ctc.read_volatile() & !(rcc::CTC_CTL0_AUTOTRIM | rcc::CTC_CTL0_CNTEN),
            );
        }
    }
}

/// Enable or truly detach the PY32F071 USBD Full-Speed PHY + CTC SOF clock lock.
pub fn set_usbd_enabled(enable: bool) {
    unsafe {
        let rcc_b = rcc::RCC_BASE as *mut u32;
        let rstr1 = rcc_b.byte_add(0x2C);
        let apb1 = rcc_b.byte_add(0x3C);
        if enable {
            enable_syscfg();
            let iop = rcc_b.byte_add(0x34);
            iop.write_volatile(iop.read_volatile() | rcc::IOPENR_GPIOA);
            // Release the D+ discharge clamp (see `else` branch): hand PA11/PA12 back to the PHY.
            crate::gpio::set_pins_analog(
                pac::gpio::GPIOA_BASE,
                pac::gpio::PIN_11 | pac::gpio::PIN_12,
            );
            apb1.write_volatile(apb1.read_volatile() | rcc::APB1ENR_USBD);
            let rst = rstr1.read_volatile();
            rstr1.write_volatile(rst | rcc::APBRSTR1_USBDRST);
            cortex_m::asm::delay(500);
            rstr1.write_volatile(rst & !rcc::APBRSTR1_USBDRST);
            cortex_m::asm::delay(500);
            if sysclk_hz() == 48_000_000 {
                set_ctc_usb_sof(true);
            }
        } else {
            set_ctc_usb_sof(false);
            let rst = rstr1.read_volatile();
            rstr1.write_volatile(rst | rcc::APBRSTR1_USBDRST);
            apb1.write_volatile(apb1.read_volatile() & !rcc::APB1ENR_USBD);
            rstr1.write_volatile(rst & !rcc::APBRSTR1_USBDRST);
            // Electrical detach: actively discharge D+ (PA12) to GND so the host sees an
            // SE0 disconnect immediately. Merely tri-stating the pin lets the 1.5 kΩ pull-up
            // capacitance float and the host never notices the device left the bus, which is
            // why class re-attach (USB Drive) previously required a physical replug. The clamp
            // is held for the caller's non-blocking backoff and released by the enable branch.
            let iop = rcc_b.byte_add(0x34);
            iop.write_volatile(iop.read_volatile() | rcc::IOPENR_GPIOA);
            crate::gpio::set_pins_analog(pac::gpio::GPIOA_BASE, pac::gpio::PIN_11);
            let dp = crate::gpio::Pin::new(pac::gpio::GPIOA_BASE, 12);
            dp.set_low();
            dp.configure_output(pac::gpio::SPEED_LOW);
        }
    }
}

/// Enable the USBD (USB 2.0 Full-Speed Device) peripheral clock (APB1), reset PHY, and arm CTC.
#[inline(always)]
pub fn enable_usbd() {
    set_usbd_enabled(true);
}

/// True PY32F071 hardware USB detach: stops CTC, resets/gates USBD, and clamps D+ (`PA12`) low until the next `enable_usbd`.
#[inline(always)]
pub fn disable_usbd() {
    set_usbd_enabled(false);
}

/// Return cached active system core clock frequency in Hz (`O(1)` single-load fast path).
#[inline(always)]
pub fn sysclk_hz() -> u32 {
    SYSCLK_HZ.load(Ordering::Relaxed)
}

/// Return cached `cortex_m::asm::delay` cycle count for BK4829 half-bit setup/hold (`~0.45 µs`).
#[inline(always)]
pub fn radio_half_bit_cycles() -> u32 {
    RADIO_HALF_BIT_CYCLES.load(Ordering::Relaxed)
}

/// Probe active system core clock frequency in Hz directly from RCC hardware registers.
/// Correctly distinguishes 48 MHz vs 72 MHz (PLL x2 vs x3) or HSI/HSE modes.
pub fn probe_sysclk_hz() -> u32 {
    static HSI_KHZ: [u16; 5] = [4_000, 8_000, 16_000, 22_120, 24_000];
    unsafe {
        let cfgr = rcc::RCC_CFGR.read_volatile();
        let sws = cfgr & 0x00000038;
        let hsifs = ((rcc::RCC_ICSCR.read_volatile() >> 13) & 0x07) as usize;
        let hsi_base = (*HSI_KHZ.get(hsifs).unwrap_or(&4_000) as u32) * 1_000;

        let base_clk = match sws {
            0x00000010 => {
                // PLL used as system clock (PLLSRC[1:0]: 2 = HSI, 3 = HSE)
                let pllcfgr = rcc::RCC_PLLCFGR.read_volatile();
                let pllsrc = pllcfgr & 0x03;
                let pllmul = if ((pllcfgr >> 2) & 0x03) == 1 { 3 } else { 2 };
                let src = if pllsrc == 3 {
                    #[cfg(feature = "target_k10pro")]
                    {
                        16_000_000
                    }
                    #[cfg(not(feature = "target_k10pro"))]
                    {
                        24_000_000
                    }
                } else if hsi_base >= 16_000_000 {
                    hsi_base
                } else {
                    24_000_000
                };
                pllmul * src
            }
            0x00000008 => {
                #[cfg(feature = "target_k10pro")]
                {
                    16_000_000
                }
                #[cfg(not(feature = "target_k10pro"))]
                {
                    24_000_000
                }
            }
            _ => {
                // HSI direct
                let hsidiv_exp = (rcc::RCC_CR.read_volatile() >> 11) & 0x07;
                hsi_base >> hsidiv_exp
            }
        };

        // Apply AHB prescaler (PY32F071 RCC_CFGR.HPRE is bits [11:8])
        let hpre = (cfgr >> 8) & 0x0F;
        let shift = if hpre >= 8 {
            if hpre < 12 { hpre - 7 } else { hpre - 6 }
        } else {
            0
        };
        base_clk >> shift
    }
}

unsafe fn switch_to_hsi_disable_pll() {
    unsafe {
        // Ensure HSI is powered ON and ready before switching SYSCLK to HSI.
        // Bootloaders running on HSE+PLL (e.g. UV-K10 Pro 8.0x) may hand off with HSION cleared;
        // switching SW=HSI without HSION set deadlocks SWS forever.
        let cr0 = rcc::RCC_CR.read_volatile();
        if (cr0 & rcc::CR_HSION) == 0 || (cr0 & (0b111 << 11)) != 0 {
            rcc::RCC_CR.write_volatile((cr0 & !(0b111 << 11)) | rcc::CR_HSION);
        }
        let mut t = 100_000u32;
        while (rcc::RCC_CR.read_volatile() & rcc::CR_HSIRDY) == 0 && t > 0 {
            t -= 1;
            core::hint::spin_loop();
        }

        let cfgr = rcc::RCC_CFGR.read_volatile();
        rcc::RCC_CFGR.write_volatile((cfgr & !rcc::CFGR_SW_MASK) | rcc::CFGR_SW_HSI);
        let mut t = 100_000u32;
        while (rcc::RCC_CFGR.read_volatile() & rcc::CFGR_SWS_MASK) != rcc::CFGR_SWS_HSI && t > 0 {
            t -= 1;
            core::hint::spin_loop();
        }

        let cr = rcc::RCC_CR.read_volatile();
        rcc::RCC_CR.write_volatile(cr & !rcc::CR_PLLON);
        let mut t = 100_000u32;
        while (rcc::RCC_CR.read_volatile() & rcc::CR_PLLRDY) != 0 && t > 0 {
            t -= 1;
            core::hint::spin_loop();
        }
    }
}

unsafe fn enable_pll_and_switch(pll_mul: u32, ws: u32) {
    unsafe {
        let acr = pac::flash::FLASH_ACR.read_volatile();
        pac::flash::FLASH_ACR.write_volatile((acr & !pac::flash::ACR_LATENCY_MASK) | ws);

        let pllcfgr = rcc::RCC_PLLCFGR.read_volatile();
        let new_pllcfgr = (pllcfgr & !(rcc::PLLCFGR_PLLSRC_MASK | rcc::PLLCFGR_PLLMUL_MASK))
            | rcc::PLLCFGR_PLLSRC_HSI
            | pll_mul;
        rcc::RCC_PLLCFGR.write_volatile(new_pllcfgr);

        rcc::RCC_CR.write_volatile(rcc::RCC_CR.read_volatile() | rcc::CR_PLLON);
        while (rcc::RCC_CR.read_volatile() & rcc::CR_PLLRDY) == 0 {}

        let cfgr = rcc::RCC_CFGR.read_volatile();
        rcc::RCC_CFGR.write_volatile((cfgr & !rcc::CFGR_SW_MASK) | rcc::CFGR_SW_PLL);
        while (rcc::RCC_CFGR.read_volatile() & rcc::CFGR_SWS_MASK) != rcc::CFGR_SWS_PLL {}
    }
}

unsafe fn set_hsi_fs_code(target_fs: u32) {
    unsafe {
        let icscr = rcc::RCC_ICSCR.read_volatile();
        if ((icscr >> 13) & 0x07) == target_fs {
            return;
        }

        let boot_fs = (BOOT_ICSCR >> 13) & 0x07;
        let val = if target_fs == boot_fs && BOOT_ICSCR != 0 {
            BOOT_ICSCR & 0xFFFF
        } else {
            let addr = match target_fs {
                4 => 0x1FFF_3220 as *const u32, // 24.00 MHz factory trim
                3 => 0x1FFF_3218 as *const u32, // 22.12 MHz factory trim (CPU Beat-Shift)
                _ => 0x1FFF_3210 as *const u32, // 16.00 MHz factory trim
            };
            let cal = addr.read_volatile();
            let trim = if cal != 0xFFFF_FFFF && (cal & 0x1FFF) != 0x1FFF && (cal & 0x1FFF) != 0 {
                cal & 0x1FFF
            } else {
                icscr & 0x1FFF
            };
            (target_fs << 13) | trim
        };

        rcc::RCC_ICSCR.write_volatile((icscr & !0xFFFF) | val);

        while (rcc::RCC_CR.read_volatile() & rcc::CR_HSIRDY) == 0 {
            core::hint::spin_loop();
        }
        crate::flash::InternalFlash::sync_timing_for_hsi(target_fs >= 3);
    }
}

/// Switch system clock to one of the 6 discrete hardware speeds:
/// 0: 16 MHz (Direct HSI, PLL OFF, 0WS)
/// 1: 24 MHz (Direct HSI, PLL OFF, 0WS)
/// 2: 32 MHz (HSI 16 MHz * PLL 2X, 1WS) - RF Sweet Spot
/// 3: 48 MHz (HSI 16 MHz * PLL 3X, 1WS) - Default / USB Full-Speed (CTC SOF-lockable)
/// 4: 72 MHz (HSI 24 MHz * PLL 3X, 2WS) - High Performance
/// 5: 44.24 MHz (HSI 22.12 MHz * PLL 2X, 1WS) - CPU Beat-Shift (clears 144/432 MHz birdies)
static CURRENT_SYSCLK_IDX: AtomicU8 = AtomicU8::new(0xFF);

pub fn set_sysclk_index(idx: u8) {
    // (fs_code, flash_ws, pll_mul_code_or_0xFF_for_direct, sysclk_10khz)
    static PROFILES: [(u8, u8, u8, u16); 6] = [
        (2, 0, 0xFF, 1_600), // 0: 16 MHz HSI
        (4, 0, 0xFF, 2_400), // 1: 24 MHz HSI
        (2, 1, 0, 3_200),    // 2: 32 MHz (16 * PLL 2X)
        (2, 1, 1, 4_800),    // 3: 48 MHz (16 * PLL 3X)
        (4, 2, 1, 7_200),    // 4: 72 MHz (24 * PLL 3X)
        (3, 1, 0, 4_424),    // 5: 44.24 MHz Beat-Shift (22.12 * PLL 2X)
    ];
    let idx = if idx > 5 { 3 } else { idx };
    let usb_ctc_ready =
        || unsafe { idx == 3 && (rcc::RCC_APB1ENR.read_volatile() & rcc::APB1ENR_USBD) != 0 };
    if CURRENT_SYSCLK_IDX.load(Ordering::Relaxed) == idx {
        if usb_ctc_ready() {
            set_ctc_usb_sof(true);
        }
        return;
    }
    CURRENT_SYSCLK_IDX.store(idx, Ordering::Relaxed);
    let (fs, ws, pll_code, clk10k) = PROFILES[idx as usize];
    cortex_m::interrupt::free(|_| {
        set_ctc_usb_sof(false);
        unsafe {
            switch_to_hsi_disable_pll();
            set_hsi_fs_code(fs as u32);
            if pll_code != 0xFF {
                let mul = if pll_code != 0 {
                    rcc::PLLCFGR_PLLMUL_3X
                } else {
                    rcc::PLLCFGR_PLLMUL_2X
                };
                enable_pll_and_switch(mul, ws as u32);
            } else {
                let acr = pac::flash::FLASH_ACR.read_volatile();
                pac::flash::FLASH_ACR
                    .write_volatile((acr & !pac::flash::ACR_LATENCY_MASK) | ws as u32);
            }
            if usb_ctc_ready() {
                set_ctc_usb_sof(true);
            }
        }
    });
    let hz = store_cached_clocks((clk10k as u32) * 10_000);
    resync_adc_prescaler(hz);
    crate::delay::update_systick_freq(hz);
    crate::spi::resync_clock(hz);
    crate::uart::resync_clock(hz);
    #[cfg(feature = "target_k10pro")]
    crate::uart::resync_usart3_clock(hz);
}

#[inline]
pub fn set_sysclk_16mhz() {
    set_sysclk_index(0);
}

#[inline]
pub fn set_sysclk_24mhz() {
    set_sysclk_index(1);
}

#[inline]
pub fn set_sysclk_32mhz() {
    set_sysclk_index(2);
}

/// Adopt an already-configured 48 MHz bootloader clock (used on UV-K10 Pro 8.0x) without
/// tearing down the active PLL/oscillator during early boot.
pub fn adopt_boot_48mhz_if_ready() -> bool {
    if sysclk_hz() == 48_000_000 {
        CURRENT_SYSCLK_IDX.store(3, Ordering::Relaxed);
        resync_adc_prescaler(48_000_000);
        return true;
    }
    false
}

#[inline]
pub fn set_sysclk_48mhz() {
    set_sysclk_index(3);
}

#[inline]
pub fn set_sysclk_72mhz() {
    set_sysclk_index(4);
}

/// CPU Beat-Shift clock (`44.24 MHz` = `22.12 MHz` HSI × `PLL 2X`, `1WS`):
/// physically moves 48/72 MHz MCU harmonics >10 MHz away from 144.000 & 432.000 MHz.
#[inline]
pub fn set_sysclk_44mhz_beat_shift() {
    set_sysclk_index(5);
}

#[inline]
pub fn set_sysclk_24mhz_no_pll() {
    set_sysclk_index(1);
}
