//! Low-level PY32F071 GPIO, SPI, Radio, LCD, and NOR Flash Bus Adapters.

use crate::hw::{InputPin, OutputPin, SpiDevice};
use crate::pins as board_pins;
use kern_platform_traits::spi::SpiSpeed;
use py32_hal as hal;

// --- GPIO Wrappers ---
pub struct Py32OutputPin {
    pub pin: hal::gpio::Pin,
}

impl OutputPin for Py32OutputPin {
    #[inline(always)]
    fn set_high(&mut self) {
        self.pin.set_high();
    }
    #[inline(always)]
    fn set_low(&mut self) {
        self.pin.set_low();
    }
    #[inline(always)]
    fn toggle(&mut self) {
        if self.pin.is_high() {
            self.pin.set_low();
        } else {
            self.pin.set_high();
        }
    }
}

pub struct Py32InputPin {
    pub pin: hal::gpio::Pin,
}

impl InputPin for Py32InputPin {
    #[inline(always)]
    fn is_high(&self) -> bool {
        self.pin.is_high()
    }
    #[inline(always)]
    fn is_low(&self) -> bool {
        self.pin.is_low()
    }
}

// --- SPI Wrappers ---
pub struct Py32Spi1;

impl SpiDevice for Py32Spi1 {
    #[inline(always)]
    fn write_byte(&mut self, byte: u8) {
        let _ = hal::spi::write_byte(byte);
    }
    #[inline(always)]
    fn write_bytes(&mut self, buf: &[u8]) {
        let _ = hal::spi::write_bytes(buf);
    }
    #[inline(always)]
    fn transfer_byte(&mut self, byte: u8) -> u8 {
        hal::spi::transfer_byte(byte).unwrap_or(0)
    }
    #[inline(always)]
    fn wait_idle(&mut self) {
        let _ = hal::spi::wait_idle();
    }
    #[inline(always)]
    fn set_speed(&mut self, speed: SpiSpeed) {
        hal::spi::set_spi1_speed(match speed {
            SpiSpeed::Turbo => hal::spi::Spi1Speed::Turbo,
            SpiSpeed::Standard => hal::spi::Spi1Speed::Standard,
        });
    }
}

pub struct Py32Spi2;

impl SpiDevice for Py32Spi2 {
    #[inline(always)]
    fn write_byte(&mut self, byte: u8) {
        let _ = hal::spi::spi2_write_byte(byte);
    }
    #[inline(always)]
    fn transfer_byte(&mut self, byte: u8) -> u8 {
        hal::spi::spi2_transfer(byte).unwrap_or(0)
    }
    #[inline(always)]
    fn read_bytes(&mut self, buf: &mut [u8]) {
        let _ = hal::spi::spi2_read_bytes(buf);
    }
    #[inline(always)]
    fn write_bytes(&mut self, buf: &[u8]) {
        let _ = hal::spi::spi2_write_bytes(buf);
    }
    #[inline(always)]
    fn wait_idle(&mut self) {
        let _ = hal::spi::spi2_wait_idle();
    }
}

// --- BK4829 Bus Wrapper ---
pub struct RadioBus;

impl RadioBus {
    #[inline(always)]
    fn delay_write() {
        // ~0.9 µs half-period for MCU-driven address/data writes (verified down to 1.0 µs across radios)
        cortex_m::asm::delay(hal::rcc::radio_half_bit_cycles() << 1);
    }

    #[inline(always)]
    fn delay_read() {
        // ~3.1 µs turnaround & falling-edge settle for BK4829 SDATA readback (chip propagation is ~2.25 µs)
        cortex_m::asm::delay(hal::rcc::radio_half_bit_cycles() * 7);
    }

    fn bitbang_write_bits(data: u16, bits: u8) {
        for i in (0..bits).rev() {
            board_pins::BK_SCL.set_low();
            if ((data >> i) & 1) != 0 {
                board_pins::BK_SDA.set_high();
            } else {
                board_pins::BK_SDA.set_low();
            }
            Self::delay_write();
            board_pins::BK_SCL.set_high();
            Self::delay_write();
        }
        board_pins::BK_SCL.set_low();
    }

    fn begin_cmd(cmd: u8) {
        board_pins::BK_CSN.set_high();
        board_pins::BK_SCL.set_low();
        Self::delay_write();

        board_pins::BK_CSN.set_low();
        Self::bitbang_write_bits(cmd as u16, 8);
    }

    fn end_cmd() {
        board_pins::BK_CSN.set_high();

        Self::delay_write();
        board_pins::BK_SCL.set_high();
        board_pins::BK_SDA.set_high();
    }

    #[inline(always)]
    fn bitbang_read_u16(&mut self) -> u16 {
        board_pins::BK_SDA.configure_input(py32_pac::gpio::PULL_UP);
        Self::delay_read();
        let mut val: u16 = 0;
        for _ in 0..16 {
            val <<= 1;
            if board_pins::BK_SDA.is_high() {
                val |= 1;
            }
            board_pins::BK_SCL.set_high();
            Self::delay_write();
            board_pins::BK_SCL.set_low();
            Self::delay_read();
        }
        board_pins::BK_SDA.configure_output(py32_pac::gpio::SPEED_LOW);
        val
    }
}

impl kern_platform_traits::radio::RadioBus for RadioBus {
    fn read_reg(&mut self, addr: u8) -> u16 {
        cortex_m::interrupt::free(|_| {
            Self::begin_cmd(addr | 0x80);
            let val = self.bitbang_read_u16();
            Self::end_cmd();
            val
        })
    }

    fn write_reg(&mut self, addr: u8, val: u16) {
        cortex_m::interrupt::free(|_| {
            Self::begin_cmd(addr);
            Self::delay_write();
            Self::bitbang_write_bits(val, 16);
            Self::delay_write();
            Self::end_cmd();
        });
    }
}

impl kern_platform_traits::audio::AudioPa for RadioBus {
    #[inline(always)]
    fn set_power(&mut self, on: bool) {
        crate::board::pa_set_power(on);
    }

    #[inline(always)]
    fn is_enabled(&self) -> bool {
        board_pins::AUDIO_PA.is_high()
    }

    #[inline(always)]
    fn claims(&self) -> u8 {
        crate::board::pa_claims()
    }

    #[inline(always)]
    fn set_claims(&mut self, mask: u8) {
        crate::board::pa_set_claims(mask);
    }
}

impl kern_platform_traits::time::Delay for RadioBus {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        hal::delay::delay_us(us);
    }

    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        hal::delay::delay_ms(ms);
    }
}

// --- Zero-Cost ZST Board Adapters ---

#[derive(Clone, Copy, Default)]
pub struct LcdBus;

impl SpiDevice for LcdBus {
    #[inline(always)]
    fn write_byte(&mut self, byte: u8) {
        Py32Spi1.write_byte(byte);
    }
    #[inline(always)]
    fn write_bytes(&mut self, buf: &[u8]) {
        Py32Spi1.write_bytes(buf);
    }
    #[inline(always)]
    fn transfer_byte(&mut self, byte: u8) -> u8 {
        Py32Spi1.transfer_byte(byte)
    }
    #[inline(always)]
    fn wait_idle(&mut self) {
        Py32Spi1.wait_idle();
    }
    #[inline(always)]
    fn set_speed(&mut self, speed: SpiSpeed) {
        Py32Spi1.set_speed(speed);
    }
}

impl kern_platform_traits::time::Delay for LcdBus {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        hal::delay::delay_us(us);
    }
    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        hal::delay::delay_ms(ms);
    }
}

impl kern_platform_traits::display::CommandDisplayBus for LcdBus {
    #[inline(always)]
    fn cs_low(&mut self) {
        board_pins::LCD_CS.set_low();
    }
    #[inline(always)]
    fn cs_high(&mut self) {
        board_pins::LCD_CS.set_high();
    }
    #[inline(always)]
    fn dc_low(&mut self) {
        Py32Spi1.wait_idle();
        board_pins::LCD_A0.set_low();
    }
    #[inline(always)]
    fn dc_high(&mut self) {
        Py32Spi1.wait_idle();
        board_pins::LCD_A0.set_high();
    }
}

#[derive(Clone, Copy, Default)]
pub struct FlashBus;

impl SpiDevice for FlashBus {
    #[inline(always)]
    fn write_byte(&mut self, byte: u8) {
        Py32Spi2.write_byte(byte);
    }
    #[inline(always)]
    fn transfer_byte(&mut self, byte: u8) -> u8 {
        Py32Spi2.transfer_byte(byte)
    }
    #[inline(always)]
    fn read_bytes(&mut self, buf: &mut [u8]) {
        Py32Spi2.read_bytes(buf);
    }
    #[inline(always)]
    fn write_bytes(&mut self, buf: &[u8]) {
        Py32Spi2.write_bytes(buf);
    }
    #[inline(always)]
    fn wait_idle(&mut self) {
        Py32Spi2.wait_idle();
    }
}

impl kern_platform_traits::time::Delay for FlashBus {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        hal::delay::delay_us(us);
    }
    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        hal::delay::delay_ms(ms);
    }
}

impl kern_platform_traits::wdt::WatchdogDevice for FlashBus {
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

impl kern_platform_traits::flash::SpiFlashBus for FlashBus {
    #[inline(always)]
    fn cs_low(&mut self) {
        board_pins::FLASH_CS.set_low();
    }
    #[inline(always)]
    fn cs_high(&mut self) {
        board_pins::FLASH_CS.set_high();
    }
}

/// K10 Pro RGB hardware PWM prescaler & period matching stock K10 Pro (`PSC = 15, ARR = 2500`
/// -> `48 MHz / (16 × 2501) ≈ 1.20 kHz`, clean switching through Q401–Q403 DTC114EE + 100 nF).
#[cfg(feature = "target_k10pro")]
pub(super) const RGB_PWM_PSC: u32 = 15;
#[cfg(feature = "target_k10pro")]
pub(super) const RGB_PWM_ARR: u32 = 2500;

/// K10 Pro RGB LED electrical drive polarity (`false` = active-high into Q401–Q403 DTC114EE).
#[cfg(feature = "target_k10pro")]
pub const RGB_ACTIVE_LOW: bool = false;

#[cfg(feature = "target_k10pro")]
pub(super) static RGB_PWM_INIT: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);
