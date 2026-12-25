mod buses;
mod peripherals;

pub use buses::{FlashBus, LcdBus, Py32InputPin, Py32OutputPin, Py32Spi1, Py32Spi2, RadioBus};
pub use peripherals::{BspDacTone, BspKeyMatrix, BspUsbBus, BspVoiceAdc};

use crate::pins as board_pins;
pub use kern_platform_traits::display::{LedPattern, StatusLed};
use py32_hal as hal;

pub struct BspDelay;

impl kern_platform_traits::time::Delay for BspDelay {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        hal::delay::delay_us(us);
    }

    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        hal::delay::delay_ms(ms);
    }
}

#[derive(Clone, Copy, Default)]
pub struct BspTime;

impl kern_platform_traits::time::TimeSource for BspTime {
    #[inline(always)]
    fn now_us(&self) -> u32 {
        hal::time::now_us()
    }

    #[inline(always)]
    fn now_ms(&self) -> u32 {
        hal::delay::millis()
    }
}

#[derive(Clone, Copy, Default)]
pub struct BspWatchdog;

/// Zero-cost ZST board safety adapter implementing `BoardSafety` (Blueprint Rev 2 §D).
///
/// UV-K1 / UV-K5 v3 does not have an independent MCU-controlled RF PA-enable pin;
/// `emergency_tx_off()` immediately drives Audio PA + Flashlight low and issues a
/// bounded BK4829 PA-bias/TX quench over the radio bus.
pub use kern_platform_traits::radio::BoardSafety;

#[derive(Clone, Copy, Default)]
pub struct BspSafety;

impl kern_platform_traits::radio::BoardSafety for BspSafety {
    #[inline(always)]
    fn tx_inhibit_asserted(&self) -> bool {
        false
    }

    #[inline(always)]
    fn ptt_pressed(&self) -> bool {
        board_pins::PTT.is_low()
    }

    #[inline(always)]
    fn emergency_tx_off(&mut self) {
        bk4829_fault_quench();
    }

    #[inline(always)]
    fn is_hardware_tx_off(&self) -> bool {
        !board_pins::AUDIO_PA.is_high()
    }
}

impl kern_platform_traits::wdt::WatchdogDevice for BspWatchdog {
    #[inline(always)]
    fn feed(&mut self) {
        hal::wdt::Watchdog::feed();
    }

    #[inline(always)]
    fn is_watchdog_reset(&self) -> bool {
        matches!(
            hal::wdt::Watchdog::reset_cause(),
            hal::wdt::ResetCause::IndependentWatchdog | hal::wdt::ResetCause::WindowWatchdog
        )
    }
}

/// Configure `TIM1_CH3` (PB6 Red, AF11), `TIM2_CH1` (PA15 Green, AF2), and `TIM3_CH2` (PB5 Blue, AF1)
/// with CCR=0 before switching the pins to alternate function to guarantee zero boot glitch.
#[cfg(feature = "target_k10pro")]
fn ensure_k10pro_rgb_pwm_init() {
    use buses::{RGB_ACTIVE_LOW, RGB_PWM_ARR, RGB_PWM_INIT, RGB_PWM_PSC};
    if RGB_PWM_INIT.load(core::sync::atomic::Ordering::Relaxed) {
        return;
    }
    RGB_PWM_INIT.store(true, core::sync::atomic::Ordering::Relaxed);
    #[cfg(all(not(test), target_arch = "arm"))]
    unsafe {
        use py32_pac::{gpio, rcc, tim};
        hal::rcc::enable_tim1();
        hal::rcc::enable_tim2();
        hal::rcc::enable_tim3();
        // Reset TIM1/TIM2/TIM3 cleanly before configuring (matches stock K10 Pro init).
        let r1 = rcc::RCC_APBRSTR1.read_volatile();
        rcc::RCC_APBRSTR1.write_volatile(r1 | rcc::APB1ENR_TIM2 | rcc::APB1ENR_TIM3);
        rcc::RCC_APBRSTR1.write_volatile(r1 & !(rcc::APB1ENR_TIM2 | rcc::APB1ENR_TIM3));
        let r2 = rcc::RCC_APBRSTR2.read_volatile();
        rcc::RCC_APBRSTR2.write_volatile(r2 | rcc::APB2ENR_TIM1);
        rcc::RCC_APBRSTR2.write_volatile(r2 & !rcc::APB2ENR_TIM1);

        let pol = if RGB_ACTIVE_LOW { 1u32 } else { 0u32 };
        let init_tim = |base: u32, ccmr_off: u32, ccmr_val: u32, ccer_val: u32, is_tim1: bool| {
            let t = tim::TimerInstance(base);
            t.cr1().write_volatile(0);
            t.psc().write_volatile(RGB_PWM_PSC);
            t.arr().write_volatile(RGB_PWM_ARR);
            t.ccr1().write_volatile(0);
            t.ccr2().write_volatile(0);
            t.ccr3().write_volatile(0);
            t.ccmr1().write_volatile(0);
            t.ccmr2().write_volatile(0);
            ((base + ccmr_off) as *mut u32).write_volatile(ccmr_val);
            t.ccer().write_volatile(ccer_val);
            if is_tim1 {
                t.bdtr().write_volatile(tim::BDTR_MOE);
            }
            t.egr().write_volatile(tim::EGR_UG);
            t.cr1().write_volatile(tim::CR1_ARPE | tim::CR1_CEN);
        };

        // TIM1_CH3 (Red, PB6 AF11): CCMR2 OC3M=PWM1+PE (0x68), CC3E=bit8, CC3P=bit9
        init_tim(tim::TIM1_BASE, 0x1C, 0x68, (1 << 8) | (pol << 9), true);
        // TIM2_CH1 (Green, PA15 AF2): CCMR1 OC1M=PWM1+PE (0x68), CC1E=bit0, CC1P=bit1
        init_tim(tim::TIM2_BASE, 0x18, 0x68, 1 | (pol << 1), false);
        // TIM3_CH2 (Blue, PB5 AF1): CCMR1 OC2M=PWM1+PE (0x6800), CC2E=bit4, CC2P=bit5
        init_tim(tim::TIM3_BASE, 0x18, 0x6800, (1 << 4) | (pol << 5), false);

        board_pins::LCD_RLED.configure_af(11, gpio::SPEED_MEDIUM);
        board_pins::LCD_GLED.configure_af(2, gpio::SPEED_MEDIUM);
        board_pins::LCD_BLED.configure_af(1, gpio::SPEED_MEDIUM);
    }
}

#[derive(Clone, Copy, Default)]
pub struct BspBacklight;

impl BspBacklight {
    /// Platform-agnostic helper to turn all backlight channels (monochrome or RGB) fully OFF.
    #[inline(always)]
    pub fn force_off() {
        use kern_platform_traits::display::BacklightOutput as _;
        Self.set_pwm(0, [0, 0, 0]);
    }

    /// Platform-agnostic helper to force all backlight channels solidly ON.
    #[inline(always)]
    pub fn force_on() {
        use kern_platform_traits::display::BacklightOutput as _;
        Self.set_pwm(64, [256, 256, 256]);
    }
}

impl kern_platform_traits::display::BacklightOutput for BspBacklight {
    #[inline(never)]
    fn set_pwm(&mut self, level: u8, rgb: [u16; 3]) {
        let lvl = level.min(64);
        #[cfg(not(feature = "target_k10pro"))]
        {
            let _ = rgb;
            #[cfg(all(not(test), target_arch = "arm"))]
            unsafe {
                use py32_pac::tim;
                let t16 = tim::TimerInstance(tim::TIM16_BASE);
                if lvl == 0 || lvl >= 64 {
                    py32_pac::nvic_disable(py32_pac::interrupt::Interrupt::TIM16 as u8);
                    t16.cr1().write_volatile(0);
                    t16.dier().write_volatile(0);
                    t16.sr().write_volatile(0);
                    if lvl == 0 {
                        board_pins::BACKLIGHT.set_low();
                    } else {
                        board_pins::BACKLIGHT.set_high();
                    }
                } else {
                    // TIM16 IRQ-edged PWM on PF8 (~2.005 kHz non-harmonic: 48 MHz / 187 / 128).
                    hal::rcc::enable_tim16();
                    let was_on = (t16.cr1().read_volatile() & tim::CR1_CEN) != 0;
                    t16.ccr1().write_volatile((lvl as u32) << 1);
                    if !was_on {
                        t16.psc().write_volatile(186);
                        t16.arr().write_volatile(127);
                        t16.egr().write_volatile(tim::EGR_UG);
                        t16.sr().write_volatile(0);
                        t16.dier().write_volatile(tim::DIER_UIE | tim::DIER_CC1IE);
                        py32_pac::nvic_enable(py32_pac::interrupt::Interrupt::TIM16 as u8);
                        t16.cr1().write_volatile(tim::CR1_ARPE | tim::CR1_CEN);
                    }
                }
            }
            #[cfg(any(test, not(target_arch = "arm")))]
            {
                if lvl == 0 {
                    board_pins::BACKLIGHT.set_low();
                } else {
                    board_pins::BACKLIGHT.set_high();
                }
            }
        }
        #[cfg(feature = "target_k10pro")]
        {
            ensure_k10pro_rgb_pwm_init();
            // level in 0..=64 (2^6), rgb[i] in 0..=256 (2^8) -> >> 14 maps exact 0..=2500 (no div).
            let scale = |ch: u16| -> u32 {
                ((lvl as u32) * (ch.min(256) as u32) * buses::RGB_PWM_ARR) >> 14
            };
            #[cfg(all(not(test), target_arch = "arm"))]
            unsafe {
                use py32_pac::tim;
                tim::TimerInstance(tim::TIM1_BASE)
                    .ccr3()
                    .write_volatile(scale(rgb[0]));
                tim::TimerInstance(tim::TIM2_BASE)
                    .ccr1()
                    .write_volatile(scale(rgb[1]));
                tim::TimerInstance(tim::TIM3_BASE)
                    .ccr2()
                    .write_volatile(scale(rgb[2]));
                #[cfg(not(feature = "swd_debug"))]
                if lvl > 0 {
                    board_pins::KEY_LED.set_high();
                } else {
                    board_pins::KEY_LED.set_low();
                }
            }
            #[cfg(any(test, not(target_arch = "arm")))]
            let _ = (lvl, scale(rgb[0]), scale(rgb[1]), scale(rgb[2]));
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct Uart1Serial;

impl kern_platform_traits::serial::SerialBackend for Uart1Serial {
    #[inline(always)]
    fn write_bytes(&mut self, data: &[u8]) {
        hal::uart::mark_activity();
        let _ = hal::uart::write_bytes(data);
    }

    #[inline(always)]
    fn try_read_byte(&mut self) -> Option<u8> {
        let byte = hal::uart::try_read_byte();
        if byte.is_some() {
            hal::uart::mark_activity();
        }
        byte
    }
}

// --- Board Struct ---
pub struct Board {
    pub spi_lcd: Py32Spi1,
    pub spi_flash: Py32Spi2,
    pub radio_bus: RadioBus,
    pub lcd_cs: Py32OutputPin,
    pub lcd_a0: Py32OutputPin,
    pub flash_cs: Py32OutputPin,
}

impl Board {
    pub fn set_status_led(bus: &mut RadioBus, led: StatusLed) {
        use kern_platform_traits::radio::RadioBus as _;
        board_pins::BK_CSN.configure_output(py32_pac::gpio::SPEED_LOW);
        board_pins::BK_SCL.configure_output(py32_pac::gpio::SPEED_MEDIUM);
        board_pins::BK_SDA.configure_output(py32_pac::gpio::SPEED_LOW);

        let mut reg33 = bus.read_reg(0x33);
        if reg33 == 0xFFFF || (reg33 & 0x9000) != 0x9000 {
            reg33 = 0x9000;
        }
        reg33 = (reg33 & !0x0003) | (led as u16);
        bus.write_reg(0x33, reg33);
    }

    /// Control an individual BK4829 GPIO output pin (0..=6) in Reg 0x33 without altering other bits.
    /// Used on K10 Pro for `BT_EN` (`GPIO5`) and `GPS_EN` + `BL1551B` mux (`GPIO6`).
    pub fn set_bk_gpio(bus: &mut RadioBus, gpio_idx: u8, high: bool) {
        use kern_platform_traits::radio::RadioBus as _;
        if gpio_idx > 6 {
            return;
        }
        let mut reg33 = bus.read_reg(0x33);
        if reg33 == 0xFFFF {
            reg33 = 0x9000;
        }
        // BK4829 Reg 0x33 bits [6:0] are GPIO6..GPIO0 output values (bit (6 - idx) or direct idx?
        // Per Reg 0x33 mapping: bit 0..=2 correspond to GPIO0..GPIO2, GPIO5/6 occupy bits 5/6).
        let mask = 1u16 << gpio_idx;
        if high {
            reg33 |= mask;
        } else {
            reg33 &= !mask;
        }
        bus.write_reg(0x33, reg33);
    }

    pub fn wdt_feed() {
        hal::wdt::Watchdog::feed();
    }

    pub fn uart_write_bytes(data: &[u8]) {
        let _ = hal::uart::write_bytes(data);
    }

    pub fn uart_try_read_byte() -> Option<u8> {
        hal::uart::try_read_byte()
    }

    pub fn uart_read_bytes(buf: &mut [u8]) -> usize {
        hal::uart::read_bytes(buf)
    }

    pub fn uart_set_baud(baud: u32) {
        hal::uart::set_baud(baud);
    }

    pub fn init() -> Self {
        // Disable unused timers & DAC to prevent dynamic clock power leakage
        unsafe {
            let val = py32_pac::rcc::RCC_APB1ENR.read_volatile();
            // Disable TIM3, TIM6
            py32_pac::rcc::RCC_APB1ENR
                .write_volatile(val & !(py32_pac::rcc::APB1ENR_TIM3 | py32_pac::rcc::APB1ENR_TIM6));
        }

        // 1. Clock tree & GPIO clock gating.
        // On UV-K10 Pro, adopt the 8.0x bootloader's already-running 48 MHz clock when present
        // (matching stock hal_early_init); fall back to HSI 48 MHz PLL otherwise.
        hal::rcc::init();
        #[cfg(feature = "target_k10pro")]
        if !hal::rcc::adopt_boot_48mhz_if_ready() {
            hal::rcc::set_sysclk_48mhz();
        }
        #[cfg(not(feature = "target_k10pro"))]
        hal::rcc::set_sysclk_48mhz();

        // 2. Board GPIO initialization
        board_pins::init();
        board_pins::disable_swd();

        // 3. System timing peripheral (SysTick 1ms + sub-ms microsecond counter)
        hal::delay::init();

        // UV-K10 Pro soft power switch (PB7): if powered on (battery inserted or reset) with
        // the rotary knob OFF, enter zero-backfeed STOP immediately before IWDG or peripherals
        // start so the 32.768 kHz LSE RTC runs at ~4 uA until PB7 rises.
        #[cfg(all(
            feature = "target_k10pro",
            not(feature = "swd_debug"),
            not(test),
            target_arch = "arm"
        ))]
        {
            let mut off = 0u8;
            while off < 7 && !board_pins::POWER_SENSE.is_high() {
                off += 1;
                hal::delay::delay_ms(1);
            }
            if off == 7 {
                board_pins::enter_k10pro_soft_off_stop();
            }
        }

        // 4. Peripherals (SPI1 for LCD, SPI2 for Flash, USART1 for serial console)
        hal::spi::init();
        hal::spi::init_spi2();
        hal::uart::init();
        #[cfg(feature = "target_k10pro")]
        hal::uart::init_usart3(115_200);

        // Create the trait wrappers
        Self {
            spi_lcd: Py32Spi1,
            spi_flash: Py32Spi2,
            radio_bus: RadioBus,
            lcd_cs: Py32OutputPin {
                pin: board_pins::LCD_CS,
            },
            lcd_a0: Py32OutputPin {
                pin: board_pins::LCD_A0,
            },
            flash_cs: Py32OutputPin {
                pin: board_pins::FLASH_CS,
            },
        }
    }
}

#[cfg(feature = "target_k10pro")]
pub struct Usart3Serial;

#[cfg(feature = "target_k10pro")]
impl kern_platform_traits::serial::SerialBackend for Usart3Serial {
    fn write_bytes(&mut self, data: &[u8]) {
        let _ = hal::uart::UsartInstance::USART3.write_bytes(data);
    }

    #[inline(always)]
    fn try_read_byte(&mut self) -> Option<u8> {
        hal::uart::UsartInstance::USART3.try_read_byte()
    }
}

#[cfg(feature = "target_k10pro")]
impl kern_platform_traits::serial::SerialControl for Usart3Serial {
    fn set_baud(&mut self, baud: u32) {
        hal::uart::set_usart3_baud(baud);
    }

    fn flush(&mut self) {
        hal::uart::UsartInstance::USART3.wait_tx_complete();
    }
}

/// Standalone zero-cost helper to control board status LEDs via BK4819/BK4829 bus.
pub fn set_status_led(led: StatusLed) {
    #[cfg(target_arch = "arm")]
    {
        let mut bus = RadioBus;
        Board::set_status_led(&mut bus, led);
    }
    #[cfg(not(target_arch = "arm"))]
    {
        let _ = led;
    }
}

/// Immediately quench all RF PA/TX stages, audio amp, and flashlight during a fault.
pub fn bk4829_fault_quench() {
    use kern_platform_traits::radio::RadioBus as _;
    pa_set_claims(0);
    board_pins::AUDIO_PA.set_low();
    board_pins::FLASHLIGHT.set_low();
    board_pins::BK_CSN.configure_output(py32_pac::gpio::SPEED_LOW);
    board_pins::BK_SCL.configure_output(py32_pac::gpio::SPEED_MEDIUM);
    board_pins::BK_SDA.configure_output(py32_pac::gpio::SPEED_LOW);
    let mut bus = RadioBus;
    bus.write_reg(0x36, 0x0022); // PA bias off
    bus.write_reg(0x30, 0x0000); // Disable TX, RX, VCO, PLL, AF, DSP
}

/// Board-level owner claim register for the single LN4898 speaker amplifier (`PA8`).
/// Shared by every [`AudioPa`](kern_platform_traits::audio::AudioPa) handle (`RadioBus`,
/// `BspAudioPa`) so RX, tone, DAC and external owners arbitrate against one mask.
static PA_CLAIMS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

#[inline(always)]
pub(crate) fn pa_claims() -> u8 {
    PA_CLAIMS.load(core::sync::atomic::Ordering::Relaxed)
}

#[inline(always)]
pub(crate) fn pa_set_claims(mask: u8) {
    PA_CLAIMS.store(mask, core::sync::atomic::Ordering::Relaxed);
}

#[inline(always)]
pub(crate) fn pa_set_power(on: bool) {
    if on {
        board_pins::AUDIO_PA.set_high();
    } else {
        board_pins::AUDIO_PA.set_low();
    }
}

#[derive(Clone, Copy, Default)]
pub struct BspAudioPa;

impl kern_platform_traits::audio::AudioPa for BspAudioPa {
    #[inline(always)]
    fn set_power(&mut self, on: bool) {
        pa_set_power(on);
    }

    #[inline(always)]
    fn is_enabled(&self) -> bool {
        board_pins::AUDIO_PA.is_high()
    }

    #[inline(always)]
    fn claims(&self) -> u8 {
        pa_claims()
    }

    #[inline(always)]
    fn set_claims(&mut self, mask: u8) {
        pa_set_claims(mask);
    }
}
