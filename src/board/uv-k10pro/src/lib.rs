//! Quansheng UV-K10 Pro (`PY32F071C1`) Zero-Sized Board Support Package (`UvK10ProBoard`).
//!
//! Zero Flash/SRAM cost on `UV-K1` / `UV-K5v3` builds.
//! Hardware map verified against `UVK10PRO_SCH.pdf` (`docs/silicon-dma-audio-and-k10pro.md §4`):
//! - `LCD_A0 = PF2` (requires Option Byte `NRST_MODE` GPIO)
//! - `PTT = PC13` (active-low, `EXTI13`)
//! - `AUDIO_PA_EN = PA6` (`LN4898`), `APRS_AF = PB1` (`ADC1_IN9` buffered discriminator tap)
//! - RGB PWM Backlight: `PA15` (`LCD_GLED` `AF2 TIM2_CH1`), `PB5` (`LCD_BLED` `AF1 TIM3_CH2`), `PB6` (`LCD_RLED` `AF11 TIM1_CH3`)
//! - Dual `PB8`/`PB9` `I2C1` receivers: `BK1080` (`0x40`) + `Si4732-A10` (`0x11`, HF/SSB)
//! - `USART3` (`PB10`/`PB11`, `115200 8N1`): `PHY6235SC` BLE 5.4 Wireless RigWire (`ble::Phy6235Link`)
//! - `USART1` (`PA9`/`PA10`) + `BL1551B` mux (`BK4829 GPIO5/6`): Kenwood K-plug / `ATGM336H-5N31` GNSS

#![no_std]

pub mod audio_dma;
pub mod ble;

use kern_platform_traits::display::BacklightOutput;
use py32_hal::gpio::Pin;
use py32_pac::gpio;

pub const BOARD_NAME: &str = "Quansheng UV-K10 Pro";
pub const BOOTLOADER_SIZE_BYTES: u32 = 8192;
pub const APP_VTOR_BASE: u32 = 0x0800_2000;

pub const LCD_A0: Pin = Pin::new(gpio::GPIOF_BASE, 2);
pub const PTT: Pin = Pin::new(gpio::GPIOC_BASE, 13);
/// Rotary power-switch sense input (`PB7`, active-high with pull-down; required for BL DFU reset).
pub const POWER_SENSE: Pin = Pin::new(gpio::GPIOB_BASE, 7);
pub const AUDIO_PA_EN: Pin = Pin::new(gpio::GPIOA_BASE, 6);
pub const APRS_AF_PIN: Pin = Pin::new(gpio::GPIOB_BASE, 1);

pub const LCD_GLED: Pin = Pin::new(gpio::GPIOA_BASE, 15);
pub const LCD_BLED: Pin = Pin::new(gpio::GPIOB_BASE, 5);
pub const LCD_RLED: Pin = Pin::new(gpio::GPIOB_BASE, 6);
pub const LCD_RLED_AF: u8 = 11; // TIM1_CH3
pub const LCD_GLED_AF: u8 = 2; // TIM2_CH1
pub const LCD_BLED_AF: u8 = 1; // TIM3_CH2

pub const BK_CSN: Pin = Pin::new(gpio::GPIOF_BASE, 9);
pub const BK_SCL: Pin = Pin::new(gpio::GPIOF_BASE, 5);
pub const BK_SDA: Pin = Pin::new(gpio::GPIOF_BASE, 6);
pub const BK_GPIO_BT_EN: u8 = 5;
pub const BK_GPIO_GPS_EN: u8 = 6;

pub const I2C1_SCL: Pin = Pin::new(gpio::GPIOB_BASE, 8);
pub const I2C1_SDA: Pin = Pin::new(gpio::GPIOB_BASE, 9);
pub const SI4732_I2C_ADDR: u8 = 0x11;
pub const BK1080_I2C_ADDR: u8 = 0x40;

pub const BLE_UART_TX: Pin = Pin::new(gpio::GPIOB_BASE, 10);
pub const BLE_UART_RX: Pin = Pin::new(gpio::GPIOB_BASE, 11);
pub const BLE_UART_BAUD: u32 = 115_200;

/// Configurable RGB backlight profile (`0..=255` per channel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const OFF: Self = Self { r: 0, g: 0, b: 0 };
    pub const STANDBY: Self = Self {
        r: 220,
        g: 220,
        b: 255,
    };
    pub const RX_GREEN: Self = Self {
        r: 0,
        g: 255,
        b: 64,
    };
    pub const TX_AMBER: Self = Self {
        r: 255,
        g: 128,
        b: 0,
    };
    pub const PANIC_CRIMSON: Self = Self {
        r: 255,
        g: 16,
        b: 24,
    };
    pub const DFU_CYAN: Self = Self {
        r: 0,
        g: 220,
        b: 255,
    };
    /// 630 nm Night-Vision Red preserving dark-adapted vision.
    pub const NIGHT_RED: Self = Self { r: 180, g: 0, b: 0 };

    /// Perceptual quadratic gamma-scaled RGB duty (`brightness`: `0..=100`%).
    #[inline]
    pub const fn scale_gamma(self, brightness: u8) -> Self {
        let b = if brightness > 100 { 100 } else { brightness } as u32;
        // Quadratic gamma approximation: g = (b * b * 255) / 10000
        let g = (b * b * 255) / 10_000;
        Self {
            r: ((self.r as u32 * g + 127) / 255) as u8,
            g: ((self.g as u32 * g + 127) / 255) as u8,
            b: ((self.b as u32 * g + 127) / 255) as u8,
        }
    }
}

/// Semantic ambient backlight theme mapped to 8-bit gamma-corrected RGB channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AmbientTheme {
    Standby = 0,
    RxEmerald = 1,
    TxAmber = 2,
    PanicCrimson = 3,
    DfuCyan = 4,
    NightVisionRed = 5,
}

impl AmbientTheme {
    #[inline(always)]
    pub const fn color(self) -> RgbColor {
        match self {
            Self::Standby => RgbColor::STANDBY,
            Self::RxEmerald => RgbColor::RX_GREEN,
            Self::TxAmber => RgbColor::TX_AMBER,
            Self::PanicCrimson => RgbColor::PANIC_CRIMSON,
            Self::DfuCyan => RgbColor::DFU_CYAN,
            Self::NightVisionRed => RgbColor::NIGHT_RED,
        }
    }
}

/// `BL1551B` analog/UART mux routing on `USART1` (`PA9`/`PA10`) controlled via `BK4829 GPIO5/6`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PortMuxRoute {
    /// Route `USART1` to external Kenwood K-plug (RigWire / Stock BL DFU).
    Kenwood = 0,
    /// Route `USART1` to internal `ATGM336H-5N31` GNSS receiver (`9600 8N1`).
    Gnss = 1,
}

impl PortMuxRoute {
    /// Required `(bt_en, gps_en)` logic levels for `BK4829` GPIO5/GPIO6.
    #[inline(always)]
    pub const fn bk_gpio_levels(self, ble_enabled: bool) -> (bool, bool) {
        (ble_enabled, matches!(self, Self::Gnss))
    }

    /// Expected `USART1` baud rate for this route.
    #[inline(always)]
    pub const fn baud_rate(self) -> u32 {
        match self {
            Self::Kenwood => 38_400,
            Self::Gnss => 9_600,
        }
    }
}

/// Non-blocking `USART1` + `BL1551B` arbitrator: time-slices `ATGM336H` GNSS when idle
/// and locks exclusively to Kenwood K-plug during RigWire, DFU, or `buddy.pkg` sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortMux {
    kplug_leases: u8,
    gnss_enabled: bool,
    ble_enabled: bool,
}

impl PortMux {
    pub const fn new() -> Self {
        Self {
            kplug_leases: 0,
            gnss_enabled: false,
            ble_enabled: false,
        }
    }

    pub fn set_gnss_enabled(&mut self, enabled: bool) {
        self.gnss_enabled = enabled;
    }

    pub fn set_ble_enabled(&mut self, enabled: bool) {
        self.ble_enabled = enabled;
    }

    pub fn acquire_kplug(&mut self) {
        self.kplug_leases = self.kplug_leases.saturating_add(1);
    }

    pub fn release_kplug(&mut self) {
        self.kplug_leases = self.kplug_leases.saturating_sub(1);
    }

    #[inline(always)]
    pub const fn active_route(&self) -> PortMuxRoute {
        if self.kplug_leases > 0 || !self.gnss_enabled {
            PortMuxRoute::Kenwood
        } else {
            PortMuxRoute::Gnss
        }
    }

    #[inline(always)]
    pub const fn bk_gpio_levels(&self) -> (bool, bool) {
        self.active_route().bk_gpio_levels(self.ble_enabled)
    }
}

/// Zero-Sized Board Specification for `Quansheng UV-K10 Pro`.
#[derive(Clone, Copy, Default)]
pub struct UvK10ProBoard;

impl UvK10ProBoard {
    pub const HAS_SI4732_SSB: bool = true;
    pub const HAS_BK1080_FM: bool = true;
    pub const HAS_BLE_RIGWIRE: bool = true;
    pub const HAS_GNSS_MUX: bool = true;
    pub const HAS_RGB_BACKLIGHT: bool = true;

    /// Drive RGB backlight channels (`PA15` G, `PB5` B, `PB6` R).
    #[inline(always)]
    pub fn set_rgb(color: RgbColor) {
        if color.r > 0 {
            LCD_RLED.set_high();
        } else {
            LCD_RLED.set_low();
        }
        if color.g > 0 {
            LCD_GLED.set_high();
        } else {
            LCD_GLED.set_low();
        }
        if color.b > 0 {
            LCD_BLED.set_high();
        } else {
            LCD_BLED.set_low();
        }
    }
}

/// RGB PWM `BacklightOutput` adapter for `UvK10ProBoard` (0 B cost on monochrome `UV-K1`).
#[derive(Clone, Copy, Default)]
pub struct K10ProRgbBacklight {
    pub active_color: RgbColor,
}

impl K10ProRgbBacklight {
    pub const fn new() -> Self {
        Self {
            active_color: RgbColor::STANDBY,
        }
    }

    #[inline(always)]
    pub fn set_theme(&mut self, theme: AmbientTheme) {
        self.active_color = theme.color();
    }
}

impl BacklightOutput for K10ProRgbBacklight {
    #[inline(always)]
    fn set_pwm(&mut self, level: u8, rgb: [u16; 3]) {
        if level > 0 && (rgb[0] | rgb[1] | rgb[2]) > 0 {
            UvK10ProBoard::set_rgb(RgbColor {
                r: (rgb[0].min(255)) as u8,
                g: (rgb[1].min(255)) as u8,
                b: (rgb[2].min(255)) as u8,
            });
        } else {
            UvK10ProBoard::set_rgb(RgbColor::OFF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uvk10pro_board_is_zst_with_exact_pin_constants() {
        assert_eq!(core::mem::size_of::<UvK10ProBoard>(), 0);
        assert_eq!(BOOTLOADER_SIZE_BYTES, 8192);
        assert_eq!(APP_VTOR_BASE, 0x0800_2000);
        assert!(UvK10ProBoard::HAS_SI4732_SSB);
        assert!(UvK10ProBoard::HAS_BLE_RIGWIRE);
        assert_eq!(PortMuxRoute::Kenwood.baud_rate(), 38_400);
        assert_eq!(PortMuxRoute::Gnss.baud_rate(), 9_600);
        assert_eq!(PortMuxRoute::Gnss.bk_gpio_levels(true), (true, true));
        assert_eq!(PortMuxRoute::Kenwood.bk_gpio_levels(false), (false, false));
    }

    #[test]
    fn rgb_gamma_scaling_and_ambient_themes_behave_monotonically() {
        let full = AmbientTheme::TxAmber.color().scale_gamma(100);
        let half = AmbientTheme::TxAmber.color().scale_gamma(50);
        let zero = AmbientTheme::TxAmber.color().scale_gamma(0);
        assert_eq!(full, RgbColor::TX_AMBER);
        assert_eq!(zero, RgbColor::OFF);
        assert!(half.r > 0 && half.r < full.r / 2);
        assert_eq!(AmbientTheme::NightVisionRed.color().g, 0);
        assert_eq!(AmbientTheme::NightVisionRed.color().b, 0);
    }

    #[test]
    fn port_mux_prioritizes_kplug_leases_over_background_gnss() {
        let mut mux = PortMux::new();
        assert_eq!(mux.active_route(), PortMuxRoute::Kenwood);
        mux.set_gnss_enabled(true);
        mux.set_ble_enabled(true);
        assert_eq!(mux.active_route(), PortMuxRoute::Gnss);
        assert_eq!(mux.bk_gpio_levels(), (true, true));

        // Active RigWire/Buddy/DFU session locks USART1 to Kenwood K-plug
        mux.acquire_kplug();
        assert_eq!(mux.active_route(), PortMuxRoute::Kenwood);
        assert_eq!(mux.bk_gpio_levels(), (true, false));

        // Releasing lease restores background GNSS time-slicing
        mux.release_kplug();
        assert_eq!(mux.active_route(), PortMuxRoute::Gnss);
    }
}
