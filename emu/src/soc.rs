//! PY32F071xB System-on-Chip memory map & peripheral bus.

use std::collections::VecDeque;
use std::path::Path;

use crate::board::{Bk1080Chip, Bk4829Chip, FlashInitMode, KeypadMatrix, NorChip, SpiNorFlash, St7565Panel};

pub const FLASH_BASE: u32 = 0x0800_0000;
pub const FLASH_LEN: usize = 128 * 1024;
pub const APP_FLASH_OFFSET: usize = 0x2800; // 0x0800_2800 (UV-K1 / UV-K5v3)
pub const K10PRO_APP_FLASH_OFFSET: usize = 0x2000; // 0x0800_2000 (UV-K10 Pro)
pub const SRAM_BASE: u32 = 0x2000_0000;
pub const SRAM_LEN: usize = 16 * 1024;

/// Multi-architecture bootloader profiles supported natively by `farad-emu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootloaderProfile {
    /// Quansheng UV-K1 / UV-K5v3 10 KiB stock 7.0x BL (`0x0518`/`0x0530`/`0x0519`/`0x051A`/`0x05DD`).
    UvK1Stock702,
    /// Quansheng UV-K10 Pro 8 KiB stock 8.0x BL (`0x02C0`/`0x02D8`/`0x02C1`/`0x02C2`, stock LCD bar).
    UvK10ProStock802,
    /// muzkr/moto 10 KiB UF2 MSC bootloader (`VID:PID 36B7:FFFF`, `"Moto"`).
    MotoUf2,
    /// External dumped bootloader ROM (`--bootloader <path>`) executing natively on ARMv6-M.
    ExternalRom,
}

impl BootloaderProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "uv-k1" | "uv-k1-7.02" | "k1" | "7.02" => Some(Self::UvK1Stock702),
            "uv-k10pro" | "uv-k10pro-8.02" | "k10pro" | "8.02" => Some(Self::UvK10ProStock802),
            "moto" | "moto-uf2" | "uf2" => Some(Self::MotoUf2),
            "external" | "rom" => Some(Self::ExternalRom),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::UvK1Stock702 => "uv-k1-7.02",
            Self::UvK10ProStock802 => "uv-k10pro-8.02",
            Self::MotoUf2 => "moto-uf2",
            Self::ExternalRom => "external",
        }
    }

    pub fn app_flash_offset(self) -> usize {
        match self {
            Self::UvK10ProStock802 => K10PRO_APP_FLASH_OFFSET,
            _ => APP_FLASH_OFFSET,
        }
    }
}

#[derive(Clone, Copy, Default)]
pub struct GpioPort {
    pub moder: u32,
    pub otyper: u32,
    pub ospeedr: u32,
    pub pupdr: u32,
    pub odr: u32,
    pub afrl: u32,
    pub afrh: u32,
}

impl GpioPort {
    pub fn read(&self, off: u32, idr: u32) -> u32 {
        match off {
            0x00 => self.moder,
            0x04 => self.otyper,
            0x08 => self.ospeedr,
            0x0C => self.pupdr,
            0x10 => idr,
            0x14 => self.odr & 0xFFFF,
            0x20 => self.afrl,
            0x24 => self.afrh,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) -> Option<(u32, u32)> {
        match off {
            0x00 => {
                self.moder = val;
                None
            }
            0x04 => {
                self.otyper = val & 0xFFFF;
                None
            }
            0x08 => {
                self.ospeedr = val;
                None
            }
            0x0C => {
                self.pupdr = val;
                None
            }
            0x14 => {
                let prev = self.odr;
                self.odr = val & 0xFFFF;
                Some((prev, self.odr))
            }
            0x18 => {
                let prev = self.odr;
                let set = val & 0xFFFF;
                let rst = (val >> 16) & 0xFFFF;
                self.odr = ((self.odr | set) & !rst) & 0xFFFF;
                Some((prev, self.odr))
            }
            0x20 => {
                self.afrl = val;
                None
            }
            0x24 => {
                self.afrh = val;
                None
            }
            0x28 => {
                let prev = self.odr;
                self.odr &= !(val & 0xFFFF);
                Some((prev, self.odr))
            }
            _ => None,
        }
    }

    pub fn pin_out_high(&self, pin: u8) -> bool {
        ((self.odr >> pin) & 1) != 0
    }

    pub fn base_idr(&self) -> u32 {
        // Output pins reflect ODR; input pins with pull-up read 1, pull-down read 0
        let mut idr = 0u32;
        for p in 0..16u32 {
            let mode = (self.moder >> (p * 2)) & 0b11;
            let pull = (self.pupdr >> (p * 2)) & 0b11;
            let high = match mode {
                0b01 | 0b10 => ((self.odr >> p) & 1) != 0,
                0b00 => pull != 0b10, // default high unless pull-down
                _ => false,
            };
            if high {
                idr |= 1 << p;
            }
        }
        idr
    }
}

#[derive(Clone, Copy, Default)]
pub struct DmaChRegs {
    pub ccr: u32,
    pub cndtr: u32,
    pub cpar: u32,
    pub cmar: u32,
    pub init_ndtr: u32,
    pub init_mar: u32,
}

pub struct Py32Soc {
    pub flash: Vec<u8>,
    pub sram: [u8; SRAM_LEN],
    pub uid_rom: [u8; 0x400],

    // Cortex-M0+ System Control Space
    pub syst_csr: u32,
    pub syst_rvr: u32,
    pub syst_cvr: u32,
    pub nvic_iser: u32,
    pub nvic_ispr: u32,
    pub nvic_ipr: [u8; 32],
    pub scb_vtor: u32,
    pub scb_scr: u32,
    pub scb_shpr2: u32,
    pub scb_shpr3: u32,
    pub pendsv_pending: bool,
    pub systick_pending: bool,
    pub warm_reset_requested: bool,

    // Clocks & timing
    pub virtual_cycles: u64,
    pub virtual_us_rem_cycles: u32,
    pub virtual_us: u64,
    pub sysclk_hz: u32,
    pub rcc_cr: u32,
    pub rcc_icscr: u32,
    pub rcc_cfgr: u32,
    pub rcc_pllcfgr: u32,
    pub rcc_iopenr: u32,
    pub rcc_ahbenr: u32,
    pub rcc_apb1enr: u32,
    pub rcc_apb2enr: u32,
    pub rcc_ccipr: u32,
    pub rcc_bdcr: u32,
    pub rcc_csr: u32,
    pub flash_acr: u32,
    pub flash_cr: u32,
    pub flash_sr: u32,
    pub flash_key_step: u8,
    pub has_external_bootloader: bool,
    pub bl_profile: BootloaderProfile,
    pub stock_dfu_active: bool,
    pub stock_dfu_packed_xor: bool,
    pub stock_dfu_last_beacon_us: u64,
    pub stock_dfu_pages_written: u32,
    pub stock_dfu_last_write_us: u64,
    pub stock_dfu_rx: Vec<u8>,
    pub usb_vbus: bool,
    pub charging: bool,
    pub powered: bool,
    pub volume_pct: u8,
    pub battery_mv: u16,
    pub mcu_temp_deci_c: i16,
    pub rssi_dbm: i16,
    pub carrier: bool,

    // TIM2 / TIM3 / TIM14 (PWM backlight & timing) & IWDG watchdog
    pub tim1_arr: u32,
    pub tim1_ccr3: u32,
    pub tim2_cr1: u32,
    pub tim2_psc: u32,
    pub tim2_arr: u32,
    pub tim2_ccr1: u32,
    pub tim2_cnt_base_us: u64,
    pub tim2_cnt_offset: u32,
    pub tim3_arr: u32,
    pub tim3_ccr: [u32; 4],
    pub tim14_arr: u32,
    pub tim14_ccr1: u32,
    pub tim16_cr1: u32,
    pub tim16_arr: u32,
    pub tim16_ccr1: u32,
    pub iwdg_enabled: bool,
    pub iwdg_feeds: u64,

    // CRC32 (MPEG-2 0x04C11DB7) & Hardware 32-bit Divider (`DIV` @ 0x4002_3800)
    pub crc_dr: u32,
    pub crc_idr: u8,
    pub div_dend: u32,
    pub div_sor: u32,
    pub div_quot: u32,
    pub div_rema: u32,
    pub div_sign: u32,
    pub div_stat: u32,

    // DMA1 (7 channels @ 0x4002_0000)
    pub dma_isr: u32,
    pub dma: [DmaChRegs; 7],

    // ADC1 & Battery simulation
    pub adc_sr: u32,
    pub adc_cr1: u32,
    pub adc_cr2: u32,
    pub adc_sqr3: u32,
    pub adc_jsqr: u32,
    pub adc_jdr: [u32; 4],
    pub adc_dr: u32,
    pub adc_ltr: u32,
    pub adc_htr: u32,
    pub battery_adc_raw: u16, // ~2227 => 7.60V (~82%)
    pub temp_adc_raw: u16,    // 895 => 25.0C @ 3.30V VDDA

    // GPIO ports A(0), B(1), C(2), D(3), F(5)
    pub gpio: [GpioPort; 6],
    pub exti_imr: u32,
    pub exti_rtsr: u32,
    pub exti_ftsr: u32,
    pub exti_pr: u32,
    pub syscfg_regs: [u32; 16],

    // SPI1 / SPI2
    pub spi1_cr1: u32,
    pub spi1_cr2: u32,
    pub spi1_rx: u8,
    pub spi1_rxne: bool,
    pub spi2_cr1: u32,
    pub spi2_cr2: u32,
    pub spi2_rx: u8,
    pub spi2_rxne: bool,

    // USART1 (RigWire + boot serial log)
    pub usart1_cr1: u32,
    pub usart1_cr3: u32,
    pub usart1_brr: u32,
    pub usart1_rx_dr: Option<u8>,
    pub uart_rx_fifo: VecDeque<u8>,
    pub uart_tx_fifo: VecDeque<u8>,
    pub serial_line_buf: String,
    pub serial_lines: VecDeque<String>,

    // Backup / RTC / PWR / LPTIM / USBD scratch
    pub rtc_bkp: [u32; 32],
    pub pwr_cr1: u32,
    pub pwr_csr: u32,
    pub lptim_isr: u32,
    pub lptim_ier: u32,
    pub lptim_cr: u32,
    pub lptim_arr: u32,
    pub usbd_regs: [u8; 0x800],

    // Board peripherals
    pub lcd: St7565Panel,
    pub spiflash: SpiNorFlash,
    pub bk4829: Bk4829Chip,
    pub bk1080: Bk1080Chip,
    pub keypad: KeypadMatrix,
    pub boot_vector_base: u32,
    /// True when emulating Quansheng UV-K10 Pro (`0x0800_2000`, `LCD_A0=PF2`, `BK4829=PF5/PF6/PF9`, `PB7` power sense).
    pub is_k10pro: bool,
    /// Hardware SRAM data watchpoints: `(addr, len, mode)` where bit0=read, bit1=write.
    pub watchpoints: Vec<(u32, u32, u8)>,
    /// Latched watchpoint trigger `(addr, value, is_write)`.
    pub watchpoint_hit: Option<(u32, u32, bool)>,
    /// Execution profiling counters for live CPU load %.
    pub active_cycles: u64,
    pub sleep_cycles: u64,
}

impl Py32Soc {
    #[cfg(test)]
    pub fn new(
        firmware_image: &[u8],
        flash_path: Option<&Path>,
        ephemeral_flash: bool,
        flash_mode: FlashInitMode,
    ) -> std::io::Result<Self> {
        Self::new_with_bootloader(firmware_image, None, flash_path, ephemeral_flash, flash_mode)
    }

    pub fn new_with_bootloader(
        firmware_image: &[u8],
        bootloader_image: Option<&[u8]>,
        flash_path: Option<&Path>,
        ephemeral_flash: bool,
        flash_mode: FlashInitMode,
    ) -> std::io::Result<Self> {
        let mut flash = vec![0xFFu8; FLASH_LEN];
        let mut boot_vector_base = load_firmware_into_flash(&mut flash, firmware_image)?;
        let is_k10pro = boot_vector_base == FLASH_BASE + K10PRO_APP_FLASH_OFFSET as u32;
        let (has_external_bootloader, bl_profile) = if let Some(bl) = bootloader_image {
            let max_bl = if is_k10pro { K10PRO_APP_FLASH_OFFSET } else { APP_FLASH_OFFSET };
            let n = bl.len().min(max_bl);
            flash[..n].copy_from_slice(&bl[..n]);
            boot_vector_base = FLASH_BASE;
            (true, BootloaderProfile::ExternalRom)
        } else {
            let prof = if is_k10pro {
                BootloaderProfile::UvK10ProStock802
            } else {
                BootloaderProfile::UvK1Stock702
            };
            populate_bootloader_stub(&mut flash, prof);
            (false, prof)
        };

        let mut uid_rom = [0xFFu8; 0x400];
        // Deterministic 96-bit device UID ("KERN-EMU-001") at 0x1FFF_3000
        uid_rom[0..12].copy_from_slice(b"KERNEMU00001");
        // FLASH_SIZE_REG at 0x1FFF_31FC = 128 KB
        uid_rom[0x1FC..0x1FE].copy_from_slice(&128u16.to_le_bytes());
        // HSI calibration trims at 0x1FFF_3210 (16 MHz) & 0x1FFF_3220 (24 MHz)
        uid_rom[0x210..0x214].copy_from_slice(&0x0000_1000u32.to_le_bytes());
        uid_rom[0x220..0x224].copy_from_slice(&0x0000_1000u32.to_le_bytes());
        // Temperature sensor calibration @ 25.0C (0x1FFF_3228) & 85.0C (0x1FFF_3230) @ 3.30V
        // (PY32F071 verified silicon points, matching `py32_hal::adc::calc_temp_deci_c`).
        uid_rom[0x228..0x22A].copy_from_slice(&895u16.to_le_bytes());
        uid_rom[0x230..0x232].copy_from_slice(&1135u16.to_le_bytes());
        // Factory HSI48 / USB clock trim at 0x1FFF_3340 (read by stock K1 PY32F071 bootloader)
        uid_rom[0x340..0x344].copy_from_slice(&0x0000_0080u32.to_le_bytes());

        let chip = if is_k10pro { NorChip::K10Pro32Mbit } else { NorChip::Py25q16 };
        let spiflash = SpiNorFlash::new(chip, flash_path, ephemeral_flash, flash_mode)?;

        let mut soc = Self {
            flash,
            sram: [0u8; SRAM_LEN],
            uid_rom,
            syst_csr: 0,
            syst_rvr: 47_999,
            syst_cvr: 47_999,
            nvic_iser: 0,
            nvic_ispr: 0,
            nvic_ipr: [0; 32],
            scb_vtor: boot_vector_base,
            scb_scr: 0,
            scb_shpr2: 0,
            scb_shpr3: 0,
            pendsv_pending: false,
            systick_pending: false,
            warm_reset_requested: false,
            virtual_cycles: 0,
            virtual_us_rem_cycles: 0,
            virtual_us: 0,
            sysclk_hz: 48_000_000,
            rcc_cr: (1 << 8) | (1 << 10) | (1 << 24) | (1 << 25),
            rcc_icscr: 2 << 13, // 16 MHz HSI base -> PLL x3 = 48 MHz
            rcc_cfgr: 0x0000_0012,
            rcc_pllcfgr: 0x0000_0006,
            rcc_iopenr: 0,
            rcc_ahbenr: 1 << 8,
            rcc_apb1enr: 0,
            rcc_apb2enr: 0,
            rcc_ccipr: 0,
            rcc_bdcr: 0,
            rcc_csr: 1 << 27, // PWRRSTF on cold boot
            flash_acr: 1,
            flash_cr: 1 << 31, // LOCK set on reset
            flash_sr: 0,
            flash_key_step: 0,
            has_external_bootloader,
            bl_profile,
            stock_dfu_active: false,
            stock_dfu_packed_xor: false,
            stock_dfu_last_beacon_us: 0,
            stock_dfu_pages_written: 0,
            stock_dfu_last_write_us: 0,
            stock_dfu_rx: Vec::new(),
            usb_vbus: false,
            charging: false,
            powered: true,
            volume_pct: 35,
            battery_mv: 7600,
            mcu_temp_deci_c: 250,
            rssi_dbm: -120,
            carrier: false,
            tim1_arr: 2020,
            tim1_ccr3: 0,
            tim2_cr1: 0,
            tim2_psc: 47,
            tim2_arr: 0xFFFF_FFFF,
            tim2_ccr1: 0,
            tim2_cnt_base_us: 0,
            tim2_cnt_offset: 0,
            tim3_arr: 2020,
            tim3_ccr: [0; 4],
            tim14_arr: 1000,
            tim14_ccr1: 0,
            tim16_cr1: 0,
            tim16_arr: 127,
            tim16_ccr1: 0,
            iwdg_enabled: false,
            iwdg_feeds: 0,
            crc_dr: 0xFFFF_FFFF,
            crc_idr: 0,
            div_dend: 0,
            div_sor: 1,
            div_quot: 0,
            div_rema: 0,
            div_sign: 0,
            div_stat: 1,
            dma_isr: 0,
            dma: [DmaChRegs::default(); 7],
            adc_sr: 0,
            adc_cr1: 0,
            adc_cr2: 0,
            adc_sqr3: 8,
            adc_jsqr: 0,
            adc_jdr: [0; 4],
            adc_dr: 2227,
            adc_ltr: 0,
            adc_htr: 0x0FFF,
            battery_adc_raw: 2227,
            temp_adc_raw: 895,
            gpio: [GpioPort::default(); 6],
            exti_imr: 0,
            exti_rtsr: 0,
            exti_ftsr: 0,
            exti_pr: 0,
            syscfg_regs: [0; 16],
            spi1_cr1: 0,
            spi1_cr2: 0,
            spi1_rx: 0,
            spi1_rxne: false,
            spi2_cr1: 0,
            spi2_cr2: 0,
            spi2_rx: 0,
            spi2_rxne: false,
            usart1_cr1: 0,
            usart1_cr3: 0,
            usart1_brr: 417,
            usart1_rx_dr: None,
            uart_rx_fifo: VecDeque::with_capacity(4096),
            uart_tx_fifo: VecDeque::with_capacity(4096),
            serial_line_buf: String::new(),
            serial_lines: VecDeque::with_capacity(64),
            rtc_bkp: [0; 32],
            pwr_cr1: 0,
            pwr_csr: 0,
            lptim_isr: 0,
            lptim_ier: 0,
            lptim_cr: 0,
            lptim_arr: 0,
            usbd_regs: [0; 0x800],
            lcd: St7565Panel::new(),
            spiflash,
            bk4829: Bk4829Chip::new(),
            bk1080: Bk1080Chip::new(),
            keypad: KeypadMatrix::new(),
            boot_vector_base,
            is_k10pro,
            watchpoints: Vec::new(),
            watchpoint_hit: None,
            active_cycles: 0,
            sleep_cycles: 0,
        };
        soc.rtc_bkp[1] = 1 << 5; // RTC CRL_RTOFF ready
        Ok(soc)
    }

    /// Warm reset (`SYSRESETREQ`): preserves `SRAM` (for `.uninit` crash BootRecord) and `rtc_bkp`!
    pub fn warm_reset_peripherals(&mut self) {
        self.syst_csr = 0;
        self.syst_rvr = 47_999;
        self.syst_cvr = 47_999;
        self.nvic_iser = 0;
        self.nvic_ispr = 0;
        self.pendsv_pending = false;
        self.systick_pending = false;
        self.warm_reset_requested = false;
        self.scb_vtor = self.boot_vector_base;
        self.rcc_csr = 1 << 28; // SFTRSTF
        self.usart1_rx_dr = None;
        self.flash_cr = 1 << 31;
        self.flash_sr = 0;
        self.flash_key_step = 0;
        self.evaluate_boot_mode();
    }

    /// Evaluate hardware boot chords & `RTC_ALR` reboot tag after cold/warm reset.
    ///
    /// Exact Quansheng hardware rule:
    /// - `PTT` ONLY (`Side1` & `Side2` released) -> Stock Hardware Bootloader DFU Mode
    /// - `PTT + Side2` -> Farad Hooked DFU (`dfu.mod`)
    /// - `PTT + Side1` -> Stage-2 `kboot` / Multiboot
    pub fn evaluate_boot_mode(&mut self) {
        if self.has_external_bootloader {
            self.stock_dfu_active = false;
            return;
        }
        let mask = self.keypad.held_mask;
        let ptt_only = (mask & (1 << 18)) != 0 && (mask & 0b11) == 0;
        // RebootMode::Bootloader = 1 stored in RTC backup register low nibble
        let rtc_bl = (self.rtc_bkp[10] & 0xFFFF_0000) == 0x4B52_0000 && (self.rtc_bkp[10] & 0xFF) == 1;
        if ptt_only || rtc_bl {
            // Consume one-shot RTC bootloader tag so subsequent resets do not stay trapped in DFU!
            if rtc_bl {
                self.rtc_bkp[10] = 0;
            }
            self.enter_stock_dfu();
        } else {
            self.stock_dfu_active = false;
        }
    }

    /// Initialize behavioral stock bootloader DFU mode for the active `bl_profile`
    /// (SRAM state struct at `0x2000_0020`, `PC13` flashlight on UV-K1, or stock LCD box on K10 Pro).
    fn enter_stock_dfu(&mut self) {
        self.stock_dfu_active = true;
        self.stock_dfu_packed_xor = false;
        self.stock_dfu_last_beacon_us = 0;
        self.stock_dfu_pages_written = 0;
        self.stock_dfu_last_write_us = 0;
        self.stock_dfu_rx.clear();
        self.uart_tx_fifo.clear();
        // Mirror stock bootloader SRAM state at 0x2000_0020 (state=1 standby, hs=0, cur=0, tot=0)
        self.sram[0x20..0x28].fill(0);
        self.sram[0x20] = 1;
        match self.bl_profile {
            BootloaderProfile::UvK10ProStock802 => {
                // Draw authentic K10 Pro 8.02.05 startup empty progress-bar box onto ST7565 (0x080011EE..0x0800121E)
                self.lcd.reset();
                self.lcd.display_on = true;
                self.gpio[1].odr |= (1 << 2) | (1 << 5); // PB2 CS=HIGH, PB5 Blue BL ON
                self.lcd.gram[2 * 128 + 3] = 0x80;
                self.lcd.gram[3 * 128 + 3] = 0xFF;
                self.lcd.gram[4 * 128 + 3] = 0x01;
                self.lcd.gram[2 * 128 + 124] = 0x80;
                self.lcd.gram[3 * 128 + 124] = 0xFF;
                self.lcd.gram[4 * 128 + 124] = 0x01;
                for x in 4..124 {
                    self.lcd.gram[2 * 128 + x] = 0x80;
                    self.lcd.gram[4 * 128 + x] = 0x01;
                }
                self.lcd.frame_seq = self.lcd.frame_seq.wrapping_add(1);
                self.serial_lines.push_back("[BL] Quansheng UV-K10 Pro Bootloader 8.02.05 DFU Mode".to_string());
            }
            BootloaderProfile::MotoUf2 => {
                self.lcd.reset();
                self.serial_lines.push_back("[BL] Moto UF2 MSC Bootloader DFU Mode".to_string());
            }
            _ => {
                // Turn on flashlight LED (PC13) just like stock UV-K1 bootloader
                self.gpio[2].odr |= 1 << 13;
                self.lcd.reset();
                self.serial_lines.push_back("[BL] Quansheng Stock Bootloader 7.02.02 DFU Mode".to_string());
            }
        }
    }

    /// Switch simulated bootloader architecture/profile and rewrite the bootloader ROM stub.
    pub fn set_bl_profile(&mut self, profile: BootloaderProfile) {
        self.bl_profile = profile;
        self.has_external_bootloader = profile == BootloaderProfile::ExternalRom;
        if profile != BootloaderProfile::ExternalRom {
            self.is_k10pro = profile == BootloaderProfile::UvK10ProStock802;
            populate_bootloader_stub(&mut self.flash, profile);
        }
    }

    /// Structured DFU + KBHP v1.0 telemetry snapshot for emulator studio / scripts.
    pub fn dfu_telemetry_json(&self) -> String {
        let bl_state = self.sram[0x20];
        let (hs, cur, tot, k10_bar) = if self.bl_profile == BootloaderProfile::UvK10ProStock802 {
            (
                self.sram[0x22],
                u16::from_le_bytes([self.sram[0x24], self.sram[0x25]]),
                u16::from_le_bytes([self.sram[0x26], self.sram[0x27]]),
                self.sram[0x21],
            )
        } else {
            (
                self.sram[0x21],
                u16::from_le_bytes([self.sram[0x22], self.sram[0x23]]),
                u16::from_le_bytes([self.sram[0x24], self.sram[0x25]]),
                0,
            )
        };
        let kbhp_ident = u32::from_le_bytes(self.sram[0x35C0..0x35C4].try_into().unwrap());
        let kbhp_valid = kbhp_ident == 0x5048_424B;
        let kbhp_status = if kbhp_valid { self.sram[0x35F0] } else { 0 };
        let kbhp_pages = if kbhp_valid {
            u16::from_le_bytes([self.sram[0x35F4], self.sram[0x35F5]])
        } else {
            0
        };
        let kbhp_total = if kbhp_valid {
            u16::from_le_bytes([self.sram[0x35F6], self.sram[0x35F7]])
        } else {
            0
        };
        let hook_active = self.scb_vtor == 0x2000_3400 && (self.syst_csr & 1) != 0;
        format!(
            "{{\"bl_profile\":\"{}\",\"stock_dfu\":{},\"hook_active\":{},\"bl_state\":{},\"handshake\":{},\"cur_page\":{},\"tot_pages\":{},\"k10_bar_col\":{},\"kbhp_valid\":{},\"kbhp_status\":{},\"kbhp_pages\":{},\"kbhp_total\":{}}}",
            self.bl_profile.as_str(),
            self.stock_dfu_active,
            hook_active,
            bl_state,
            hs,
            cur,
            tot,
            k10_bar,
            kbhp_valid,
            kbhp_status,
            kbhp_pages,
            kbhp_total,
        )
    }

    /// Deterministically switch emulator boot mode (`"firmware"`, `"bootloader"`, or `"recovery"`).
    /// Always clears stale UART/SRAM/RTC state so mode transitions are instantaneous and reliable.
    pub fn force_boot_mode(&mut self, mode: &str) {
        self.keypad.release_all();
        self.sram.fill(0);
        self.rtc_bkp = [0; 32];
        self.rtc_bkp[1] = 1 << 5;
        self.rcc_csr = 1 << 27;
        self.uart_tx_fifo.clear();
        self.uart_rx_fifo.clear();
        self.stock_dfu_rx.clear();
        self.stock_dfu_pages_written = 0;
        self.stock_dfu_last_write_us = 0;
        self.stock_dfu_packed_xor = false;
        self.lcd.reset();
        self.usart1_rx_dr = None;
        self.nvic_iser = 0;
        self.nvic_ispr = 0;
        self.pendsv_pending = false;
        self.systick_pending = false;
        self.warm_reset_requested = false;
        match mode {
            "bootloader" | "bl" | "dfu" => {
                self.has_external_bootloader = false;
                self.enter_stock_dfu();
            }
            "recovery" | "safe" | "dfu_mod" => {
                self.stock_dfu_active = false;
                self.gpio[2].odr &= !(1 << 13);
                // Arm RTC backup domain tag (`IDENT_BYTE=0xA5`, `FLAG_BOOTLOADER_HOLD=0x08`)
                // so firmware `boot::recovery::run()` boots directly into `/apps/dfu.mod`
                // on both UV-K1 and UV-K10 Pro with zero held physical keys.
                self.rtc_bkp[8] = 0xA500;
                self.rtc_bkp[9] = 0x0800;
                self.scb_vtor = self.boot_vector_base;
                self.serial_lines.push_back("[EMU] Cold boot into Farad DFU (/apps/dfu.mod)".to_string());
            }
            _ => {
                self.stock_dfu_active = false;
                self.gpio[2].odr &= !(1 << 13);
                self.scb_vtor = self.boot_vector_base;
                self.serial_lines.push_back("[EMU] Cold boot into Application Firmware".to_string());
            }
        }
    }

    /// Hot-load a firmware image (ELF, raw `.bin`, or `pack.py` XOR-packed `.bin`) into flash
    /// and reset cleanly into application firmware.
    pub fn load_firmware_bytes(&mut self, img: &[u8]) -> std::io::Result<u32> {
        let mut unpacked: Vec<u8>;
        let src: &[u8] = if img.len() >= 8 && &img[0..4] != b"\x7FELF" && !is_valid_armv6m_vectors(img) {
            let mut probe = [0u8; 16];
            let n = img.len().min(16);
            probe[..n].copy_from_slice(&img[..n]);
            qs_bl_obfuscate(&mut probe[..n]);
            if is_valid_armv6m_vectors(&probe[..n]) {
                unpacked = img.to_vec();
                qs_bl_obfuscate(&mut unpacked);
                &unpacked
            } else {
                img
            }
        } else {
            img
        };

        self.flash[0x2000..FLASH_LEN].fill(0xFF);
        let vtor = load_firmware_into_flash(&mut self.flash, src)?;
        self.boot_vector_base = vtor;
        self.is_k10pro = vtor == FLASH_BASE + K10PRO_APP_FLASH_OFFSET as u32;
        self.spiflash.set_chip(if self.is_k10pro { NorChip::K10Pro32Mbit } else { NorChip::Py25q16 });
        self.has_external_bootloader = false;
        self.bl_profile = if self.is_k10pro {
            BootloaderProfile::UvK10ProStock802
        } else {
            BootloaderProfile::UvK1Stock702
        };
        populate_bootloader_stub(&mut self.flash, self.bl_profile);
        self.force_boot_mode("firmware");
        Ok(vtor)
    }

    /// Safe developer SRAM poke (`0x2000_0000..0x2000_4000`).
    pub fn poke_sram_u8(&mut self, addr: u32, val: u8) -> bool {
        if addr >= SRAM_BASE && ((addr - SRAM_BASE) as usize) < SRAM_LEN {
            self.sram[(addr - SRAM_BASE) as usize] = val;
            true
        } else {
            false
        }
    }

    pub fn boot_mode_str(&self) -> &'static str {
        if self.stock_dfu_active || (!self.has_external_bootloader && self.scb_vtor == 0x2000_3400) {
            "bootloader_dfu"
        } else if self.has_external_bootloader {
            "external_bootloader"
        } else {
            "firmware"
        }
    }

    /// Simulate a VDD brownout below ~2.8 V (`PVDO` bit 2 + `EXTI16` + `NVIC IRQ 1` PVD),
    /// enabling deterministic testing of Farad's instant TX PA quench handler.
    pub fn inject_vdd_brownout(&mut self, below_2v8: bool) {
        if below_2v8 {
            self.pwr_csr |= 1 << 2;
            self.exti_pr |= 1 << 16;
            self.nvic_ispr |= 1 << 1; // IRQ 1 = PVD
        } else {
            self.pwr_csr &= !(1 << 2);
        }
    }

    pub fn set_usb_state(&mut self, connected: bool, charging: bool) {
        self.usb_vbus = connected;
        self.charging = charging;
        // Reflect USB SOF / connection state in USBD peripheral registers & battery ADC
        if connected {
            self.usbd_regs[0x00] |= 1; // FADDR / active marker
            if charging && self.battery_mv < 8200 {
                self.set_battery_mv(self.battery_mv.saturating_add(150).min(8350));
            }
        }
    }

    /// Behavioral Quansheng Stock Bootloader supporting both:
    /// - **UV-K1 / UV-K5v3 (`7.02.02`)**: `0x0518` beacon, `0x0530`/`0x0514` -> `0x0515`,
    ///   `0x0519` -> `0x051A` (app base `0x0800_2800`), `0x05DD` reboot, `PC13` activity blink,
    ///   and live SRAM mirroring at `0x2000_0020..0x2000_0026`.
    /// - **UV-K10 Pro (`8.02.05`)**: `0x02C0` beacon, `0x02D8` handshake, `0x02C1` -> `0x02C2`
    ///   (app base `0x0800_2000`), authentic ST7565 Page-3 progress stripe (`x = 4..123`),
    ///   and live SRAM mirroring at `0x2000_0020..0x2000_0028`.
    ///
    /// Returns `true` when the bootloader requests a CPU reboot into newly flashed firmware.
    pub fn step_stock_bootloader(&mut self, step_us: u64) -> bool {
        self.virtual_us = self.virtual_us.wrapping_add(step_us);
        let is_k10 = self.bl_profile == BootloaderProfile::UvK10ProStock802;
        let app_off = self.bl_profile.app_flash_offset();

        // Emit periodic ready beacon every 200 ms virtual time
        if self.stock_dfu_last_beacon_us == 0
            || self.virtual_us.saturating_sub(self.stock_dfu_last_beacon_us) >= 200_000
        {
            self.stock_dfu_last_beacon_us = self.virtual_us.max(1);
            if is_k10 {
                // Authentic K10 Pro 0x02C0 ready beacon: 4B header + 16B UID + 16B version = 36B body
                let mut body = [0u8; 36];
                body[0] = 0xC0;
                body[1] = 0x02;
                body[2] = 0x20;
                body[3] = 0x00;
                body[4..20].copy_from_slice(b"KERNK10PRO000001");
                body[20..27].copy_from_slice(b"8.02.05");
                self.emit_qs_bl_frame(&body);
            } else {
                // Authentic UV-K1 0x0518 MSG_NOTIFY_DEV_INFO: 4B header + 16B UID + 16B version = 36B body
                let mut body = [0u8; 36];
                body[0] = 0x18;
                body[1] = 0x05;
                body[2] = 0x20;
                body[3] = 0x00;
                body[4..20].copy_from_slice(b"KERNEMU000000001");
                body[20..27].copy_from_slice(b"7.02.02");
                self.emit_qs_bl_frame(&body);
            }
        }

        // Drain incoming UART bytes into stock_dfu_rx and parse AB CD ... DC BA frames
        while let Some(b) = self.uart_rx_fifo.pop_front() {
            self.stock_dfu_rx.push(b);
            if self.stock_dfu_rx.len() > 1024 {
                self.stock_dfu_rx.clear();
            }
        }

        // Parse framed packets: AB CD <len_lo> <len_hi> <body[len]> <crc_lo> <crc_hi> DC BA
        while let Some(start) = self.stock_dfu_rx.windows(2).position(|w| w == [0xAB, 0xCD]) {
            if start > 0 {
                self.stock_dfu_rx.drain(..start);
            }
            if self.stock_dfu_rx.len() < 8 {
                break;
            }
            let plen = u16::from_le_bytes([self.stock_dfu_rx[2], self.stock_dfu_rx[3]]) as usize;
            let total = 4 + plen + 4;
            if plen > 520 {
                self.stock_dfu_rx.drain(..2);
                continue;
            }
            if self.stock_dfu_rx.len() < total {
                break;
            }
            let pkt: Vec<u8> = self.stock_dfu_rx.drain(..total).collect();
            if pkt[total - 2] != 0xDC || pkt[total - 1] != 0xBA || plen < 4 {
                continue;
            }

            // Support both authentic XOR-obfuscated Quansheng frames and raw unobfuscated test frames
            let mut body = pkt[4..4 + plen].to_vec();
            let raw_cmd = u16::from_le_bytes([body[0], body[1]]);
            let is_known_raw = matches!(raw_cmd, 0x0514 | 0x0519 | 0x0530 | 0x05DD | 0x02D8 | 0x02C1);
            if !is_known_raw {
                qs_bl_obfuscate(&mut body);
            }
            let cmd = u16::from_le_bytes([body[0], body[1]]);
            match cmd {
                0x0514 | 0x0530 => {
                    // UV-K1 Handshake / BL version confirmation -> set hs=1 at 0x2000_0021, reply 0x0515
                    self.sram[0x21] = 1;
                    let mut rep = [0u8; 20];
                    rep[0] = 0x15;
                    rep[1] = 0x05;
                    rep[2] = 0x10;
                    rep[3] = 0x00;
                    rep[4..11].copy_from_slice(b"7.02.02");
                    self.emit_qs_bl_frame(&rep);
                }
                0x02D8 => {
                    // UV-K10 Pro 8.0x handshake: matches 4-char prefix ("8.02") or wildcard '*'
                    if body.len() >= 8 && (body[4] == b'*' || &body[4..8] == b"8.02") {
                        self.sram[0x22] = 1; // 0x2000_0022 handshake_ok
                    }
                }
                0x0519 | 0x02C1 if plen >= 16 => {
                    // Program 256-byte page into app flash (0x0800_2800 K1 or 0x0800_2000 K10Pro)
                    let page_idx = u16::from_le_bytes([body[8], body[9]]) as usize;
                    let total_pages = u16::from_le_bytes([body[10], body[11]]);
                    let mut page_buf = body[16..plen].to_vec();
                    if page_idx == 0 {
                        // Erase app flash region before programming page 0 so trailing stale bytes never survive
                        self.flash[app_off..FLASH_LEN].fill(0xFF);
                        self.boot_vector_base = FLASH_BASE + app_off as u32;
                        self.has_external_bootloader = false;
                        // Auto-detect `pack.py` XOR-obfuscated firmware (`firmware_packed.bin`) vs raw binary
                        self.stock_dfu_packed_xor = false;
                        if page_buf.len() >= 8 && !is_valid_armv6m_vectors(&page_buf) {
                            let mut probe = [0u8; 16];
                            let n = page_buf.len().min(16);
                            probe[..n].copy_from_slice(&page_buf[..n]);
                            qs_bl_obfuscate(&mut probe[..n]);
                            if is_valid_armv6m_vectors(&probe[..n]) {
                                self.stock_dfu_packed_xor = true;
                            }
                        }
                    }
                    if self.stock_dfu_packed_xor {
                        qs_bl_obfuscate(&mut page_buf);
                    }
                    let dst = app_off + page_idx * 256;
                    if dst + page_buf.len() <= FLASH_LEN {
                        self.flash[dst..dst + page_buf.len()].copy_from_slice(&page_buf);
                    }
                    self.stock_dfu_pages_written = self.stock_dfu_pages_written.wrapping_add(1);
                    self.stock_dfu_last_write_us = self.virtual_us.max(1);

                    // Update authentic bootloader SRAM state struct at 0x2000_0020
                    let done = total_pages > 0 && (page_idx as u16 + 1) >= total_pages;
                    self.sram[0x20] = if done { 3 } else { 2 };
                    if is_k10 || cmd == 0x02C1 {
                        self.sram[0x24..0x26].copy_from_slice(&(page_idx as u16).to_le_bytes());
                        self.sram[0x26..0x28].copy_from_slice(&total_pages.to_le_bytes());
                        // Authentic K10 Pro stock BL Page-3 progress stripe (0x0800044A..0x0800046A)
                        if total_pages > 0 {
                            let col = ((((page_idx as u32 + 1) * 119) / total_pages as u32) + 4).min(123) as u8;
                            if col != self.sram[0x21] {
                                self.lcd.gram[3 * 128 + col as usize] = 0xFF;
                                self.lcd.frame_seq = self.lcd.frame_seq.wrapping_add(1);
                                self.sram[0x21] = col;
                            }
                        }
                        // Authentic K10 Pro 0x02C2 ACK (<IHB = timestamp, page_idx, err=0)
                        let rep = [
                            0xC2, 0x02, 0x07, 0x00,
                            body[4], body[5], body[6], body[7],
                            body[8], body[9], 0x00,
                        ];
                        self.emit_qs_bl_frame(&rep);
                    } else {
                        self.sram[0x22..0x24].copy_from_slice(&(page_idx as u16).to_le_bytes());
                        self.sram[0x24..0x26].copy_from_slice(&total_pages.to_le_bytes());
                        // Physical UV-K1 bootloader blinks PC13 flashlight during active page writes
                        if (self.stock_dfu_pages_written & 3) == 0 {
                            self.gpio[2].odr ^= 1 << 13;
                        }
                        // Authentic 0x051A MSG_PROG_FW_RESP
                        let rep = [
                            0x1A, 0x05, 0x08, 0x00,
                            body[4], body[5], body[6], body[7],
                            body[8], body[9], 0x00, 0x00,
                        ];
                        self.emit_qs_bl_frame(&rep);
                    }
                }
                0x05DD => {
                    // Clean reboot out of stock DFU into newly flashed application firmware
                    self.force_boot_mode("firmware");
                    self.serial_lines.push_back("[BL] Rebooting into application firmware".to_string());
                    return true;
                }
                _ => {}
            }
        }

        // Restore PC13 solid ON once flash write burst finishes (>300 ms idle) on UV-K1
        if !is_k10
            && self.stock_dfu_last_write_us != 0
            && self.virtual_us.saturating_sub(self.stock_dfu_last_write_us) >= 300_000
        {
            self.gpio[2].odr |= 1 << 13;
            self.stock_dfu_last_write_us = 0;
        }
        false
    }

    fn emit_qs_bl_frame(&mut self, body: &[u8]) {
        self.uart_tx_fifo.push_back(0xAB);
        self.uart_tx_fifo.push_back(0xCD);
        let len = (body.len() as u16).to_le_bytes();
        self.uart_tx_fifo.push_back(len[0]);
        self.uart_tx_fifo.push_back(len[1]);
        let crc = qs_bl_crc16_xmodem(body).to_le_bytes();
        let mut enc = Vec::with_capacity(body.len() + 2);
        enc.extend_from_slice(body);
        enc.extend_from_slice(&crc);
        qs_bl_obfuscate(&mut enc);
        for b in enc {
            self.uart_tx_fifo.push_back(b);
        }
        self.uart_tx_fifo.push_back(0xDC);
        self.uart_tx_fifo.push_back(0xBA);
    }

    pub fn set_battery_mv(&mut self, mv: u16) {
        let clamped = mv.clamp(5800, 8500);
        self.battery_mv = clamped;
        // Linear map around authentic 7600 mV = 2227 ADC counts (~0.293 counts/mV)
        self.battery_adc_raw = (((clamped as u32) * 2227) / 7600).min(4095) as u16;
    }

    /// Inject MCU die temperature in deci-Celsius (e.g. `250` = 25.0 °C, `850` = 85.0 °C).
    /// Maps linearly onto the PY32F071 `TS_CAL1` (895 @ 25.0 °C) / `TS_CAL2` (1135 @ 85.0 °C) curve.
    pub fn set_temp_deci_c(&mut self, deci_c: i16) {
        let clamped = deci_c.clamp(-400, 1300);
        self.mcu_temp_deci_c = clamped;
        let raw = 895i32 + ((clamped as i32 - 250) * 240) / 600;
        self.temp_adc_raw = raw.clamp(100, 4095) as u16;
    }

    /// Directly drive the physical PC13 flashlight pin (works in both Stock Bootloader DFU and firmware).
    pub fn set_flashlight_pin(&mut self, on: bool) {
        if on {
            self.gpio[2].odr |= 1 << 13;
        } else {
            self.gpio[2].odr &= !(1 << 13);
        }
    }

    /// Physical top rotary power-switch + analog volume potentiometer model.
    /// Returns `true` when transitioning `OFF -> ON` so the caller executes a real cold boot
    /// (honoring any currently held physical keys such as `PTT` for Stock Bootloader DFU).
    pub fn set_power_knob(&mut self, powered: bool, volume_pct: u8) -> bool {
        let was_powered = self.powered;
        self.powered = powered;
        if !powered {
            self.volume_pct = 0;
            self.stock_dfu_active = false;
            self.stock_dfu_pages_written = 0;
            self.stock_dfu_last_write_us = 0;
            self.lcd.reset();
            self.gpio[0].odr = 0;
            self.gpio[2].odr = 0;
            self.gpio[5].odr = 0;
            self.uart_tx_fifo.clear();
            self.uart_rx_fifo.clear();
            false
        } else {
            self.volume_pct = volume_pct.min(100);
            !was_powered
        }
    }

    #[inline]
    fn lcd_dc_high(&self) -> bool {
        if self.is_k10pro {
            self.gpio[5].pin_out_high(2) // PF2 on UV-K10 Pro
        } else {
            self.gpio[0].pin_out_high(6) // PA6 on UV-K1 / UV-K5v3
        }
    }

    pub fn rgb_backlight(&self) -> (bool, bool, bool) {
        if self.is_k10pro {
            let af_pb6 = ((self.gpio[1].moder >> 12) & 3) == 2;
            let af_pa15 = ((self.gpio[0].moder >> 30) & 3) == 2;
            let af_pb5 = ((self.gpio[1].moder >> 10) & 3) == 2;
            let r = if af_pb6 { self.tim1_ccr3 > 0 } else { (self.gpio[1].odr & (1 << 6)) != 0 };
            let g = if af_pa15 { self.tim2_ccr1 > 0 } else { (self.gpio[0].odr & (1 << 15)) != 0 };
            let b = if af_pb5 { self.tim3_ccr[1] > 0 } else { (self.gpio[1].odr & (1 << 5)) != 0 };
            (r, g, b)
        } else {
            let on = self.backlight_on();
            (on, on, on)
        }
    }

    pub fn backlight_on(&self) -> bool {
        if self.is_k10pro {
            let (r, g, b) = self.rgb_backlight();
            r || g || b
        } else {
            self.gpio[5].pin_out_high(8) || ((self.tim16_cr1 & 1) != 0 && self.tim16_ccr1 > 0)
        }
    }

    pub fn flashlight_on(&self) -> bool {
        if self.is_k10pro {
            false
        } else {
            self.gpio[2].pin_out_high(13) // PC13
        }
    }

    pub fn audio_pa_on(&self) -> bool {
        if self.is_k10pro {
            self.gpio[0].pin_out_high(6) // PA6 on UV-K10 Pro
        } else {
            self.gpio[0].pin_out_high(8) // PA8 on UV-K1 / UV-K5v3
        }
    }

    #[inline]
    pub fn step_cycles(&mut self, cycles: u32) {
        self.virtual_cycles = self.virtual_cycles.wrapping_add(cycles as u64);

        // Advance microsecond clock from sysclk
        let c_per_us = (self.sysclk_hz / 1_000_000).max(1);
        self.virtual_us_rem_cycles += cycles;
        if self.virtual_us_rem_cycles >= c_per_us {
            let add_us = self.virtual_us_rem_cycles / c_per_us;
            self.virtual_us_rem_cycles %= c_per_us;
            self.virtual_us = self.virtual_us.wrapping_add(add_us as u64);
            if self.bk4829.qsb_fading {
                self.bk4829.tick_fading(self.virtual_us / 1000);
            }
        }


        // Advance SysTick when enabled (bit 0)
        if (self.syst_csr & 1) != 0 {
            let rvr = (self.syst_rvr & 0x00FF_FFFF).max(1);
            if self.syst_cvr > cycles {
                self.syst_cvr -= cycles;
            } else {
                let rem = cycles - self.syst_cvr;
                self.syst_cvr = rvr - (rem % (rvr + 1));
                self.syst_csr |= 1 << 16; // COUNTFLAG
                if (self.syst_csr & 2) != 0 {
                    self.systick_pending = true;
                }
            }
        }

        // Pump incoming RigWire UART bytes either into circular `DMA1_Ch6` (`CR3_DMAR`) or `USART1_DR`
        if (self.usart1_cr1 & (1 << 2)) != 0 {
            if (self.usart1_cr3 & (1 << 6)) != 0
                && (self.dma[5].ccr & 1) != 0
                && self.dma[5].init_ndtr > 0
            {
                while let Some(b) = self.uart_rx_fifo.pop_front() {
                    let dst = self.dma[5].cmar;
                    if (SRAM_BASE..SRAM_BASE + SRAM_LEN as u32).contains(&dst) {
                        self.sram[(dst - SRAM_BASE) as usize] = b;
                    }
                    if (self.dma[5].ccr & (1 << 7)) != 0 {
                        self.dma[5].cmar = self.dma[5].cmar.wrapping_add(1);
                    }
                    self.dma[5].cndtr = self.dma[5].cndtr.saturating_sub(1);
                    if self.dma[5].cndtr == 0 {
                        self.dma_isr |= 0x7 << 20;
                        if (self.dma[5].ccr & (1 << 5)) != 0 {
                            self.dma[5].cmar = self.dma[5].init_mar;
                            self.dma[5].cndtr = self.dma[5].init_ndtr;
                        } else {
                            self.dma[5].ccr &= !1;
                            break;
                        }
                    }
                }
            } else if self.usart1_rx_dr.is_none()
                && let Some(b) = self.uart_rx_fifo.pop_front()
            {
                self.usart1_rx_dr = Some(b);
                if (self.usart1_cr1 & (1 << 5)) != 0 {
                    // RXNEIE -> IRQ 27 (USART1)
                    self.nvic_ispr |= 1 << 27;
                }
            }
        }
        // Pump outgoing RigWire UART bytes from `DMA1_Ch5` (`CR3_DMAT`, req = 0x08)
        if (self.usart1_cr3 & (1 << 7)) != 0
            && (self.dma[4].ccr & 1) != 0
            && self.dma[4].cndtr > 0
        {
            while self.dma[4].cndtr > 0 {
                let src = self.dma[4].cmar;
                let b = self.read_u8(src);
                self.uart_tx_fifo.push_back(b);
                if (self.dma[4].ccr & (1 << 7)) != 0 {
                    self.dma[4].cmar = self.dma[4].cmar.wrapping_add(1);
                }
                self.dma[4].cndtr -= 1;
            }
            self.dma_isr |= 0x3 << 16; // GIF5 | TCIF5
            self.dma[4].ccr &= !1;
        }
    }

    /// Fast-forward idle `WFI` up to the next SysTick boundary (instant sleep wakeup / zero busy-spin).
    pub fn fast_forward_wfi(&mut self) {
        if !self.uart_rx_fifo.is_empty() || self.usart1_rx_dr.is_some() {
            self.step_cycles(8);
            return;
        }
        // If deep sleep armed EXTI15 (PB15 Exit key) and Exit or Side1 is pressed, fire EXTI4_15 (IRQ 7)!
        if (self.exti_imr & (1 << 15)) != 0 && (self.keypad.held_mask & ((1 << 14) | (1 << 0))) != 0 {
            self.exti_pr |= 1 << 15;
            self.nvic_ispr |= 1 << 7;
            return;
        }
        if (self.syst_csr & 1) != 0 && self.syst_cvr > 0 {
            let jump = self.syst_cvr;
            self.step_cycles(jump);
        } else if (self.lptim_cr & 1) != 0 {
            // LPTIM1 wakeup in deep sleep STOP mode
            self.virtual_us = self.virtual_us.wrapping_add(50_000);
            self.lptim_isr |= 1 << 1; // ARRM
            self.exti_pr |= 1 << 29;
            self.nvic_ispr |= 1 << 17; // TIM6_LPTIM1_DAC
        } else {
            self.step_cycles(64);
        }
    }

    fn resync_sysclk(&mut self) {
        const HSI_KHZ: [u32; 5] = [4_000, 8_000, 16_000, 22_120, 24_000];
        let hsifs = ((self.rcc_icscr >> 13) & 0x07) as usize;
        let hsi = HSI_KHZ.get(hsifs).copied().unwrap_or(16_000) * 1_000;
        let sws = self.rcc_cfgr & 0x38;
        let base = match sws {
            0x10 => {
                let mul = if ((self.rcc_pllcfgr >> 2) & 0x03) == 1 { 3 } else { 2 };
                mul * if hsi >= 16_000_000 { hsi } else { 24_000_000 }
            }
            0x08 => 24_000_000,
            _ => {
                let div = (self.rcc_cr >> 11) & 0x07;
                hsi >> div
            }
        };
        let hpre = (self.rcc_cfgr >> 4) & 0x0F;
        let shift = if hpre >= 8 { (hpre - 7).min(9) } else { 0 };
        self.sysclk_hz = (base >> shift).max(1_000_000);
    }

    fn sync_gpio_side_effects(&mut self) {
        // PA3 -> SPI Flash CS
        let flash_cs_low = !self.gpio[0].pin_out_high(3);
        self.spiflash.set_cs(flash_cs_low);

        if self.is_k10pro {
            // UV-K10 Pro: BK4829 = PF9(CSN), PF5(SCL), PF6(SDA); BK1080 = PB8(SCL), PB9(SDA)
            let csn = self.gpio[5].pin_out_high(9);
            let scl = self.gpio[5].pin_out_high(5);
            let sda = self.gpio[5].pin_out_high(6);
            self.bk4829.on_pins(csn, scl, sda);

            let fm_scl = self.gpio[1].pin_out_high(8);
            let fm_sda = self.gpio[1].pin_out_high(9);
            self.bk1080.on_pins(fm_scl, fm_sda);
        } else {
            // UV-K1 / UV-K5v3: BK4829 = PF9(CSN), PB8(SCL), PB9(SDA); BK1080 = PF5(SCL), PF6(SDA)
            let csn = self.gpio[5].pin_out_high(9);
            let scl = self.gpio[1].pin_out_high(8);
            let sda = self.gpio[1].pin_out_high(9);
            self.bk4829.on_pins(csn, scl, sda);

            let fm_scl = self.gpio[5].pin_out_high(5);
            let fm_sda = self.gpio[5].pin_out_high(6);
            self.bk1080.on_pins(fm_scl, fm_sda);
        }
    }

    fn peek_mem_byte(&self, addr: u32) -> u8 {
        match addr {
            0x0000_0000..=0x0001_FFFF => self.flash[addr as usize],
            0x0800_0000..=0x0801_FFFF => self.flash[(addr - FLASH_BASE) as usize],
            0x2000_0000..=0x2000_3FFF => self.sram[(addr - SRAM_BASE) as usize],
            _ => 0xFF,
        }
    }

    /// Realistic 50-ohm RF PA battery voltage sag in mV while transmitting.
    pub fn tx_sag_mv(&self) -> u16 {
        if !self.bk4829.is_tx_active() {
            return 0;
        }
        let bias = self.bk4829.pa_bias() as u32;
        (60 + (bias * 260) / 255) as u16
    }

    /// Live battery voltage seen by ADC1 (nominal voltage minus active PA TX load sag).
    pub fn effective_battery_mv(&self) -> u16 {
        self.battery_mv.saturating_sub(self.tx_sag_mv()).max(5400)
    }

    /// Hardware PWM backlight duty cycle (`0..=100%`) derived from `TIM1/2/3/16/14` or GPIO fallback.
    pub fn backlight_pwm_pct(&self) -> u8 {
        if self.is_k10pro {
            let pct = |ccr: u32, arr: u32| -> u8 {
                if arr > 0 && ccr > 0 {
                    ((ccr.min(arr) * 100) / arr) as u8
                } else {
                    0
                }
            };
            let m = pct(self.tim1_ccr3, self.tim1_arr)
                .max(pct(self.tim2_ccr1, self.tim2_arr))
                .max(pct(self.tim3_ccr[1], self.tim3_arr));
            if m > 0 {
                return m;
            }
        } else if (self.tim16_cr1 & 1) != 0 && self.tim16_arr > 0 && self.tim16_ccr1 > 0 {
            return ((self.tim16_ccr1.min(self.tim16_arr) * 100) / self.tim16_arr) as u8;
        }
        if self.tim3_arr > 0 {
            let max_ccr = self.tim3_ccr.iter().copied().max().unwrap_or(0);
            if max_ccr > 0 {
                return ((max_ccr.min(self.tim3_arr) * 100) / self.tim3_arr) as u8;
            }
        }
        if self.tim14_arr > 0 && self.tim14_ccr1 > 0 {
            return ((self.tim14_ccr1.min(self.tim14_arr) * 100) / self.tim14_arr) as u8;
        }
        if self.backlight_on() { 100 } else { 0 }
    }

    fn adc_sample_channel(&self, ch: u32) -> u32 {
        match ch {
            9 if self.is_k10pro => {
                let eff_mv = self.effective_battery_mv() as u32;
                ((eff_mv * 3000) / 7600).min(4095)
            }
            8 => {
                let eff_mv = self.effective_battery_mv() as u32;
                ((eff_mv * 2227) / 7600).min(4095)
            }
            16 => self.temp_adc_raw as u32,
            17 => 1489, // 1.20V @ 3.30V VDDA
            _ => 2048,
        }
    }

    fn push_usart1_tx_byte(&mut self, b: u8) {
        self.uart_tx_fifo.push_back(b);
        if b == b'\n' {
            let line = self.serial_line_buf.trim_end_matches('\r').to_string();
            if !line.is_empty() {
                if self.serial_lines.len() >= 64 {
                    self.serial_lines.pop_front();
                }
                self.serial_lines.push_back(line);
            }
            self.serial_line_buf.clear();
        } else if (b.is_ascii_graphic() || b == b' ' || b == b'\r')
            && self.serial_line_buf.len() < 160
        {
            self.serial_line_buf.push(b as char);
        } else if b == 0 {
            self.serial_line_buf.clear();
        }
    }

    fn run_dma_bursts(&mut self) {
        // SPI1_TX -> ST7565 LCD. Stock and Farad assign different DMA channels.
        if (self.spi1_cr2 & 2) != 0 && let Some(tx) = self.spi_dma_channel(0x4001_300c, true) {
            let count = self.dma[tx].cndtr;
            let cs_active = !self.gpio[1].pin_out_high(2);
            let dc_high = self.lcd_dc_high();
            for i in 0..count {
                let b = self.peek_mem_byte(Self::dma_memory_address(self.dma[tx], i));
                if cs_active {
                    self.lcd.spi_byte(dc_high, b);
                }
            }
            self.spi1_rx = 0xFF;
            self.spi1_rxne = (self.spi1_cr2 & 1) == 0;
            self.complete_spi_dma(tx);
        }

        if (self.spi2_cr2 & 2) != 0 && let Some(tx) = self.spi_dma_channel(0x4000_380c, true) {
            let count = self.dma[tx].cndtr;
            let rx = self.spi_dma_channel(0x4000_380c, false).filter(|_| (self.spi2_cr2 & 1) != 0);
            for i in 0..count {
                let tx_addr = Self::dma_memory_address(self.dma[tx], i);
                let tx_b = self.peek_mem_byte(tx_addr);
                let rx_b = self.spiflash.transfer(tx_b);
                self.spi2_rx = rx_b;
                self.spi2_rxne = true;
                if let Some(rx) = rx && i < self.dma[rx].cndtr {
                    let rx_addr = Self::dma_memory_address(self.dma[rx], i);
                    if (SRAM_BASE..SRAM_BASE + SRAM_LEN as u32).contains(&rx_addr) {
                        self.sram[(rx_addr - SRAM_BASE) as usize] = rx_b;
                    }
                    self.spi2_rxne = false;
                }
            }
            self.complete_spi_dma(tx);
            if let Some(rx) = rx {
                if count >= self.dma[rx].cndtr {
                    self.complete_spi_dma(rx);
                } else {
                    self.dma[rx].cndtr -= count;
                    self.dma[rx].cmar = Self::dma_memory_address(self.dma[rx], count);
                }
            }
        }

        // Channel 5: USART1_TX (`CR3_DMAT`, bit 7)
        if (self.usart1_cr3 & (1 << 7)) != 0
            && (self.dma[4].ccr & 1) != 0
            && self.dma[4].cndtr > 0
        {
            let count = self.dma[4].cndtr;
            let minc = (self.dma[4].ccr & (1 << 7)) != 0;
            for i in 0..count {
                let src = if minc {
                    self.dma[4].cmar.wrapping_add(i)
                } else {
                    self.dma[4].cmar
                };
                let b = self.peek_mem_byte(src);
                self.push_usart1_tx_byte(b);
            }
            self.dma[4].cndtr = 0;
            self.dma_isr |= 0x7 << 16;
        }
    }

    fn spi_dma_channel(&self, peripheral: u32, tx: bool) -> Option<usize> {
        let enabled_direction = 1 | (u32::from(tx) << 4);
        self.dma.iter().position(|channel| {
            channel.cpar == peripheral && channel.ccr & 0x11 == enabled_direction && channel.cndtr > 0
        })
    }

    fn write_spi1_byte(&mut self, value: u8) {
        if !self.gpio[1].pin_out_high(2) {
            let dc_high = self.lcd_dc_high();
            self.lcd.spi_byte(dc_high, value);
        }
        self.spi1_rx = 0xFF;
        self.spi1_rxne = true;
    }

    fn dma_memory_address(channel: DmaChRegs, index: u32) -> u32 {
        let advance = if channel.ccr & (1 << 7) != 0 { index } else { 0 };
        channel.cmar.wrapping_add(advance << ((channel.ccr >> 10) & 3))
    }

    fn complete_spi_dma(&mut self, index: usize) {
        let channel = &mut self.dma[index];
        self.dma_isr |= 0x7 << (index * 4);
        if channel.ccr & ((1 << 1) | (1 << 2)) != 0 {
            let irq = if index == 0 { 9 } else if index < 3 { 10 } else { 11 };
            self.nvic_ispr |= 1 << irq;
        }
        if channel.ccr & (1 << 5) != 0 {
            channel.cndtr = channel.init_ndtr;
            channel.cmar = channel.init_mar;
        } else {
            channel.cndtr = 0;
        }
    }

    fn read_tim2_cnt(&self) -> u32 {
        if (self.tim2_cr1 & 1) == 0 {
            return self.tim2_cnt_offset;
        }
        let elapsed = self.virtual_us.saturating_sub(self.tim2_cnt_base_us) as u32;
        self.tim2_cnt_offset.wrapping_add(elapsed)
    }

    #[inline]
    fn check_watchpoint(&mut self, addr: u32, size: u32, val: u32, is_write: bool) {
        if self.watchpoints.is_empty() || self.watchpoint_hit.is_some() {
            return;
        }
        let bit = if is_write { 2 } else { 1 };
        let end = addr.saturating_add(size);
        for &(wa, wlen, mode) in &self.watchpoints {
            if (mode & bit) != 0 && addr < wa.saturating_add(wlen) && end > wa {
                self.watchpoint_hit = Some((addr, val, is_write));
                break;
            }
        }
    }

    #[inline]
    pub fn read_u8(&mut self, addr: u32) -> u8 {
        match addr {
            0x0000_0000..=0x0001_FFFF => self.flash[addr as usize],
            0x0800_0000..=0x0801_FFFF => self.flash[(addr - FLASH_BASE) as usize],
            0x2000_0000..=0x2000_3FFF => {
                let v = self.sram[(addr - SRAM_BASE) as usize];
                self.check_watchpoint(addr, 1, v as u32, false);
                v
            }
            0x1FFF_0F04..=0x1FFF_0F05 => {
                let v = 1489u16.to_le_bytes();
                v[(addr & 1) as usize]
            }
            0x1FFF_3000..=0x1FFF_33FF => self.uid_rom[(addr - 0x1FFF_3000) as usize],
            0x4001_300C => {
                self.spi1_rxne = false;
                self.spi1_rx
            }
            0x4000_380C => {
                self.spi2_rxne = false;
                self.spi2_rx
            }
            0x4002_3004 => self.crc_idr,
            0x4000_5C00..=0x4000_63FF => self.usbd_regs[(addr - 0x4000_5C00) as usize],
            0xE000_E400..=0xE000_E41F => self.nvic_ipr[(addr - 0xE000_E400) as usize],
            _ => {
                let w = self.read_u32(addr & !3);
                ((w >> ((addr & 3) * 8)) & 0xFF) as u8
            }
        }
    }

    #[inline]
    pub fn read_u16(&mut self, addr: u32) -> u16 {
        match addr {
            0x0000_0000..=0x0001_FFFE => {
                let i = addr as usize;
                u16::from_le_bytes([self.flash[i], self.flash[i + 1]])
            }
            0x0800_0000..=0x0801_FFFE => {
                let i = (addr - FLASH_BASE) as usize;
                u16::from_le_bytes([self.flash[i], self.flash[i + 1]])
            }
            0x2000_0000..=0x2000_3FFE => {
                let i = (addr - SRAM_BASE) as usize;
                let v = u16::from_le_bytes([self.sram[i], self.sram[i + 1]]);
                self.check_watchpoint(addr, 2, v as u32, false);
                v
            }
            _ => {
                let b0 = self.read_u8(addr);
                let b1 = self.read_u8(addr.wrapping_add(1));
                u16::from_le_bytes([b0, b1])
            }
        }
    }

    pub fn read_u32(&mut self, addr: u32) -> u32 {
        match addr {
            0x0000_0000..=0x0001_FFFC => {
                let i = addr as usize;
                u32::from_le_bytes(self.flash[i..i + 4].try_into().unwrap())
            }
            0x0800_0000..=0x0801_FFFC => {
                let i = (addr - FLASH_BASE) as usize;
                u32::from_le_bytes(self.flash[i..i + 4].try_into().unwrap())
            }
            0x2000_0000..=0x2000_3FFC => {
                let i = (addr - SRAM_BASE) as usize;
                let v = u32::from_le_bytes(self.sram[i..i + 4].try_into().unwrap());
                self.check_watchpoint(addr, 4, v, false);
                v
            }
            0x1FFF_3000..=0x1FFF_33FC => {
                let i = (addr - 0x1FFF_3000) as usize;
                u32::from_le_bytes(self.uid_rom[i..i + 4].try_into().unwrap())
            }
            // TIM2
            0x4000_0000 => self.tim2_cr1,
            0x4000_0024 => self.read_tim2_cnt(),
            0x4000_0028 => self.tim2_psc,
            0x4000_002C => self.tim2_arr,
            0x4000_0034 => self.tim2_ccr1,
            // TIM3 (PWM backlight / RGB @ 0x4000_0400)
            0x4000_042C => self.tim3_arr,
            0x4000_0434 => self.tim3_ccr[0],
            0x4000_0438 => self.tim3_ccr[1],
            0x4000_043C => self.tim3_ccr[2],
            0x4000_0440 => self.tim3_ccr[3],
            // TIM1 (RGB Red @ 0x4001_2C00)
            0x4001_2C2C => self.tim1_arr,
            0x4001_2C3C => self.tim1_ccr3,
            // TIM16 (K1 PF8 PWM @ 0x4001_4400)
            0x4001_4400 => self.tim16_cr1,
            0x4001_442C => self.tim16_arr,
            0x4001_4434 => self.tim16_ccr1,
            // TIM14 (PWM @ 0x4000_2000)
            0x4000_202C => self.tim14_arr,
            0x4000_2034 => self.tim14_ccr1,
            // RTC / Backup domain (0x4000_2800..0x4000_287C)
            0x4000_2800..=0x4000_287C => {
                let idx = ((addr - 0x4000_2800) >> 2) as usize;
                self.rtc_bkp.get(idx).copied().unwrap_or(0)
            }
            // IWDG (SR always 0 = not busy updating)
            0x4000_3000..=0x4000_3010 => 0,
            // SPI2
            0x4000_3800 => self.spi2_cr1,
            0x4000_3804 => self.spi2_cr2,
            0x4000_3808 => (1 << 1) | u32::from(self.spi2_rxne), // SR_TXE | SR_RXNE
            0x4000_380C => {
                self.spi2_rxne = false;
                self.spi2_rx as u32
            }
            // PWR
            0x4000_7000 => self.pwr_cr1,
            0x4000_7004 => self.pwr_csr, // PVDO bit 2 = 0 (VDD healthy > 2.8V)
            // LPTIM1
            0x4000_7C00 => self.lptim_isr | (1 << 4), // ARROK ready
            0x4000_7C08 => self.lptim_ier,
            0x4000_7C10 => self.lptim_cr,
            0x4000_7C18 => self.lptim_arr,
            // SYSCFG
            0x4001_0000..=0x4001_003C => self.syscfg_regs[((addr - 0x4001_0000) >> 2) as usize],
            // ADC1
            0x4001_2400 => self.adc_sr,
            0x4001_2404 => self.adc_cr1,
            0x4001_2408 => self.adc_cr2,
            0x4001_2428 => self.adc_htr,
            0x4001_242C => self.adc_ltr,
            0x4001_2438 => self.adc_sqr3,
            0x4001_243C => self.adc_jsqr,
            0x4001_2440..=0x4001_244C => self.adc_jdr[((addr - 0x4001_2440) >> 2) as usize],
            0x4001_2450 => {
                self.adc_sr &= !(1 << 1); // reading DR clears EOC
                self.adc_dr
            }
            // SPI1
            0x4001_3000 => self.spi1_cr1,
            0x4001_3004 => self.spi1_cr2,
            0x4001_3008 => (1 << 1) | u32::from(self.spi1_rxne),
            0x4001_300C => {
                self.spi1_rxne = false;
                self.spi1_rx as u32
            }
            // USART1
            0x4001_3800 => {
                let mut sr = (1 << 7) | (1 << 6); // TXE | TC
                if self.usart1_rx_dr.is_some() {
                    sr |= 1 << 5; // RXNE
                }
                sr
            }
            0x4001_3804 => self.usart1_rx_dr.take().unwrap_or(0) as u32,
            0x4001_3808 => self.usart1_brr,
            0x4001_380C => self.usart1_cr1,
            0x4001_3814 => self.usart1_cr3,
            // USART3 (K10Pro stub)
            0x4000_4800 => (1 << 7) | (1 << 6),
            // DMA1 (0x4002_0000 ..= 0x4002_0093)
            0x4002_0000 => self.dma_isr,
            0x4002_0008..=0x4002_0093 => {
                let off = addr - 0x4002_0008;
                let ch = (off / 0x14) as usize;
                let reg = off % 0x14;
                if ch < 7 {
                    match reg {
                        0x00 => self.dma[ch].ccr,
                        0x04 => self.dma[ch].cndtr,
                        0x08 => self.dma[ch].cpar,
                        0x0C => self.dma[ch].cmar,
                        _ => 0,
                    }
                } else {
                    0
                }
            }
            // RCC
            0x4002_1000 => self.rcc_cr,
            0x4002_1004 => self.rcc_icscr,
            0x4002_1008 => self.rcc_cfgr,
            0x4002_100C => self.rcc_pllcfgr,
            0x4002_1034 => self.rcc_iopenr,
            0x4002_1038 => self.rcc_ahbenr,
            0x4002_103C => self.rcc_apb1enr,
            0x4002_1040 => self.rcc_apb2enr,
            0x4002_1054 => self.rcc_ccipr,
            0x4002_105C => self.rcc_bdcr,
            0x4002_1060 => self.rcc_csr,
            // EXTI
            0x4002_1800 => self.exti_rtsr,
            0x4002_1804 => self.exti_ftsr,
            0x4002_180C => self.exti_pr,
            0x4002_1880 => self.exti_imr,
            // FLASH controller (SR bit 16 BSY = 0)
            0x4002_2000 => self.flash_acr,
            0x4002_2010 => self.flash_sr,
            0x4002_2014 => self.flash_cr,
            // CRC32
            0x4002_3000 => self.crc_dr,
            0x4002_3004 => self.crc_idr as u32,
            // DIV (Hardware 32-bit Divider @ 0x4002_3800)
            0x4002_3800 => self.div_dend,
            0x4002_3804 => self.div_sor,
            0x4002_3808 => self.div_quot,
            0x4002_380C => self.div_rema,
            0x4002_3810 => self.div_sign,
            0x4002_3814 => self.div_stat,
            // GPIO Ports (0x5000_0000 .. 0x5000_17FF)
            0x5000_0000..=0x5000_17FF => {
                let port_idx = ((addr - 0x5000_0000) >> 10) as usize;
                let off = addr & 0x3FF;
                if port_idx >= self.gpio.len() {
                    return 0;
                }
                let p = &self.gpio[port_idx];
                let mut idr = p.base_idr();
                let k10_col_low = |gpio: &[GpioPort; 6]| -> u8 {
                    let pin_low = |port: &GpioPort, pin: u32| -> bool {
                        ((port.moder >> (pin * 2)) & 0b11) == 0b01 && ((port.odr >> pin) & 1) == 0
                    };
                    let mut col_low = 0u8;
                    if pin_low(&gpio[5], 8) { col_low |= 1 << 0; } // PF8
                    if pin_low(&gpio[1], 4) { col_low |= 1 << 1; } // PB4
                    if pin_low(&gpio[1], 3) { col_low |= 1 << 2; } // PB3
                    if pin_low(&gpio[0], 14) { col_low |= 1 << 3; } // PA14
                    col_low
                };
                if port_idx == 0 && self.is_k10pro {
                    // GPIOA: overlay PA8 (KB_ROW5: A/B, V/M, Band) on UV-K10 Pro
                    idr = self.keypad.overlay_k10pro_gpioa_idr(idr, k10_col_low(&self.gpio));
                } else if port_idx == 1 {
                    // GPIOB: overlay keypad rows/PTT, PB7 power sense (K10 Pro), and PB9 SDA
                    if self.is_k10pro {
                        idr = self.keypad.overlay_k10pro_gpiob_idr(idr, k10_col_low(&self.gpio));
                        if self.powered {
                            idr |= 1 << 7; // PB7 POWER_SENSE = HIGH when knob ON
                        } else {
                            idr &= !(1 << 7);
                        }
                        if ((p.moder >> 18) & 0b11) == 0b00 {
                            if self.bk1080.sda_level() {
                                idr |= 1 << 9;
                            } else {
                                idr &= !(1 << 9);
                            }
                        }
                    } else {
                        idr = self.keypad.overlay_gpiob_idr(idr, p.moder, p.odr);
                        if ((p.moder >> 18) & 0b11) == 0b00 {
                            if self.bk4829.sda_level() {
                                idr |= 1 << 9;
                            } else {
                                idr &= !(1 << 9);
                            }
                        }
                    }
                } else if port_idx == 2 && self.is_k10pro {
                    // GPIOC: PC13 = active-low PTT (bit 18) on UV-K10 Pro
                    if (self.keypad.held_mask & (1 << 18)) != 0 {
                        idr &= !(1 << 13);
                    } else {
                        idr |= 1 << 13;
                    }
                } else if port_idx == 5 {
                    // GPIOF: PF6 = BK4829 SDA (K10 Pro) or BK1080 SDA (K1/K5)
                    if ((p.moder >> 12) & 0b11) == 0b00 {
                        let sda = if self.is_k10pro {
                            self.bk4829.sda_level()
                        } else {
                            self.bk1080.sda_level()
                        };
                        if sda {
                            idr |= 1 << 6;
                        } else {
                            idr &= !(1 << 6);
                        }
                    }
                }
                p.read(off, idr)
            }
            // Cortex-M0+ System Control Space
            0xE000_E010 => {
                let v = self.syst_csr;
                self.syst_csr &= !(1 << 16); // reading CSR clears COUNTFLAG
                v
            }
            0xE000_E014 => self.syst_rvr,
            0xE000_E018 => {
                // Guarantee forward progress on tight polling loops (`delay_us`)
                self.step_cycles(4);
                self.syst_cvr & 0x00FF_FFFF
            }
            0xE000_E100 | 0xE000_E180 => self.nvic_iser,
            0xE000_E200 | 0xE000_E280 => self.nvic_ispr,
            0xE000_E400..=0xE000_E41C => {
                let i = (addr - 0xE000_E400) as usize;
                u32::from_le_bytes(self.nvic_ipr[i..i + 4].try_into().unwrap())
            }
            0xE000_ED00 => 0x410C_C601, // Cortex-M0+ r0p1 CPUID
            0xE000_ED04 => {
                let mut icsr = 0u32;
                if self.pendsv_pending {
                    icsr |= 1 << 28;
                }
                if self.systick_pending {
                    icsr |= 1 << 26;
                }
                icsr
            }
            0xE000_ED08 => self.scb_vtor,
            0xE000_ED0C => 0xFA05_0000,
            0xE000_ED10 => self.scb_scr,
            0xE000_ED1C => self.scb_shpr2,
            0xE000_ED20 => self.scb_shpr3,
            0xE000_EDF0 => 0, // DHCSR: no debugger attached
            _ => 0,
        }
    }

    #[inline]
    pub fn write_u8(&mut self, addr: u32, val: u8) {
        match addr {
            0x2000_0000..=0x2000_3FFF => {
                self.sram[(addr - SRAM_BASE) as usize] = val;
                self.check_watchpoint(addr, 1, val as u32, true);
            }
            0x4001_300C => self.write_spi1_byte(val),
            0x4000_380C => {
                // SPI2 8-bit TX -> PY25Q16 Flash
                self.spi2_rx = self.spiflash.transfer(val);
                self.spi2_rxne = true;
            }
            0x4002_3004 => self.crc_idr = val,
            0x4000_5C00..=0x4000_63FF => self.usbd_regs[(addr - 0x4000_5C00) as usize] = val,
            0xE000_E400..=0xE000_E41F => self.nvic_ipr[(addr - 0xE000_E400) as usize] = val,
            _ => {
                let shift = (addr & 3) * 8;
                let cur = self.read_u32(addr & !3);
                let next = (cur & !(0xFF << shift)) | ((val as u32) << shift);
                self.write_u32(addr & !3, next);
            }
        }
    }

    #[inline]
    pub fn write_u16(&mut self, addr: u32, val: u16) {
        if matches!(addr, 0x4001_300C | 0x4000_380C) {
            self.write_u8(addr, val as u8);
            return;
        }
        if (0x2000_0000..=0x2000_3FFE).contains(&addr) {
            let i = (addr - SRAM_BASE) as usize;
            let b = val.to_le_bytes();
            self.sram[i] = b[0];
            self.sram[i + 1] = b[1];
            self.check_watchpoint(addr, 2, val as u32, true);
            return;
        }
        let b = val.to_le_bytes();
        self.write_u8(addr, b[0]);
        self.write_u8(addr.wrapping_add(1), b[1]);
    }

    pub fn write_u32(&mut self, addr: u32, val: u32) {
        match addr {
            // Internal Flash programming & page/sector erase (0x0800_2800..=0x0801_FFFC)
            0x0800_0000..=0x0801_FFFC => {
                let off = (addr - FLASH_BASE) as usize;
                if (self.flash_cr & (1 << 31)) != 0 || off < APP_FLASH_OFFSET {
                    self.flash_sr |= 1 << 4; // WRPERR: locked or bootloader region protected
                } else if (self.flash_cr & (1 << 11)) != 0 {
                    // SER: 4 KB sector erase
                    let base = off & !0xFFF;
                    let end = (base + 4096).min(FLASH_LEN);
                    self.flash[base..end].fill(0xFF);
                    self.flash_sr |= 1 << 0; // EOP
                } else if (self.flash_cr & (1 << 1)) != 0 {
                    // PER: 128 B page erase
                    let base = off & !0x7F;
                    let end = (base + 128).min(FLASH_LEN);
                    self.flash[base..end].fill(0xFF);
                    self.flash_sr |= 1 << 0; // EOP
                } else if (self.flash_cr & (1 << 0)) != 0 {
                    // PG: 32-bit word program (NOR bitwise AND)
                    let bytes = val.to_le_bytes();
                    for i in 0..4 {
                        self.flash[off + i] &= bytes[i];
                    }
                    self.flash_sr |= 1 << 0; // EOP
                }
            }
            0x2000_0000..=0x2000_3FFC => {
                let i = (addr - SRAM_BASE) as usize;
                self.sram[i..i + 4].copy_from_slice(&val.to_le_bytes());
                self.check_watchpoint(addr, 4, val, true);
            }
            // TIM2
            0x4000_0000 => {
                let was_en = (self.tim2_cr1 & 1) != 0;
                let now_en = (val & 1) != 0;
                if was_en && !now_en {
                    self.tim2_cnt_offset = self.read_tim2_cnt();
                } else if !was_en && now_en {
                    self.tim2_cnt_base_us = self.virtual_us;
                }
                self.tim2_cr1 = val;
            }
            0x4000_0014 => {
                if (val & 1) != 0 {
                    // EGR_UG resets counter
                    self.tim2_cnt_offset = 0;
                    self.tim2_cnt_base_us = self.virtual_us;
                }
            }
            0x4000_0024 => {
                self.tim2_cnt_offset = val;
                self.tim2_cnt_base_us = self.virtual_us;
            }
            0x4000_0028 => self.tim2_psc = val,
            0x4000_002C => self.tim2_arr = val,
            0x4000_0034 => self.tim2_ccr1 = val,
            // TIM1 (RGB Red)
            0x4001_2C2C => self.tim1_arr = val.max(1),
            0x4001_2C3C => self.tim1_ccr3 = val,
            // TIM16 (K1 PF8 PWM)
            0x4001_4400 => self.tim16_cr1 = val,
            0x4001_442C => self.tim16_arr = val.max(1),
            0x4001_4434 => self.tim16_ccr1 = val,
            // RTC / Backup domain
            0x4000_2800..=0x4000_287C => {
                let idx = ((addr - 0x4000_2800) >> 2) as usize;
                if idx < self.rtc_bkp.len() {
                    if idx == 1 {
                        self.rtc_bkp[1] = (val | (1 << 5) | (1 << 3)) & !0; // RTOFF | RSF always ready
                    } else {
                        self.rtc_bkp[idx] = val;
                    }
                }
            }
            // SPI2
            0x4000_3800 => self.spi2_cr1 = val,
            0x4000_3804 => {
                self.spi2_cr2 = val;
                self.run_dma_bursts();
            }
            0x4000_380C => {
                self.spi2_rx = self.spiflash.transfer((val & 0xFF) as u8);
                self.spi2_rxne = true;
            }
            // PWR
            0x4000_7000 => self.pwr_cr1 = val,
            // LPTIM1
            0x4000_7C04 => self.lptim_isr &= !val, // ICR
            0x4000_7C08 => self.lptim_ier = val,
            0x4000_7C10 => self.lptim_cr = val,
            0x4000_7C18 => self.lptim_arr = val,
            // SYSCFG
            0x4001_0000..=0x4001_003C => {
                self.syscfg_regs[((addr - 0x4001_0000) >> 2) as usize] = val;
            }
            // ADC1
            0x4001_2400 => self.adc_sr &= val, // rc_w0
            0x4001_2404 => self.adc_cr1 = val,
            0x4001_2408 => {
                // Clear CAL (bit 31), SWSTART (bit 22), & JSWSTART (bit 21) immediately
                self.adc_cr2 = val & !((1 << 31) | (1 << 22) | (1 << 21));
                // K10 Pro stock polls the legacy calibration bit until hardware clears it.
                if self.is_k10pro {
                    self.adc_cr2 &= !(1 << 2);
                }
                if (val & (1 << 22)) != 0 || (self.is_k10pro && (val & (1 << 20)) != 0) {
                    let ch = self.adc_sqr3 & 0x1F;
                    self.adc_dr = self.adc_sample_channel(ch);
                    self.adc_sr |= 1 << 1; // SR_EOC
                }
                if (val & (1 << 21)) != 0 {
                    let jl = (self.adc_jsqr >> 20) & 0x03;
                    for i in 0..=jl {
                        let shift = (3 - jl + i) * 5;
                        let ch = (self.adc_jsqr >> shift) & 0x1F;
                        self.adc_jdr[i as usize] = self.adc_sample_channel(ch);
                    }
                    self.adc_sr |= 1 << 2; // SR_JEOC
                }
            }
            0x4001_2428 => self.adc_htr = val & 0x0FFF,
            0x4001_242C => self.adc_ltr = val & 0x0FFF,
            0x4001_2438 => self.adc_sqr3 = val & 0x1F,
            0x4001_243C => self.adc_jsqr = val & 0x003F_FFFF,
            // TIM3 & TIM14 PWM ARR/CCR writes
            0x4000_042C => self.tim3_arr = val.max(1),
            0x4000_0434 => self.tim3_ccr[0] = val,
            0x4000_0438 => self.tim3_ccr[1] = val,
            0x4000_043C => self.tim3_ccr[2] = val,
            0x4000_0440 => self.tim3_ccr[3] = val,
            0x4000_202C => self.tim14_arr = val.max(1),
            0x4000_2034 => self.tim14_ccr1 = val,
            // IWDG (Independent Watchdog @ 0x4000_3000)
            0x4000_3000 => {
                match val & 0xFFFF {
                    0xCCCC => self.iwdg_enabled = true,
                    0xAAAA => self.iwdg_feeds = self.iwdg_feeds.wrapping_add(1),
                    _ => {}
                }
            }
            // SPI1
            0x4001_3000 => self.spi1_cr1 = val,
            0x4001_3004 => {
                self.spi1_cr2 = val;
                self.run_dma_bursts();
            }
            0x4001_300C => self.write_spi1_byte(val as u8),
            // USART1
            0x4001_3804 => {
                let b = (val & 0xFF) as u8;
                self.push_usart1_tx_byte(b);
            }
            0x4001_3808 => self.usart1_brr = val,
            0x4001_380C => self.usart1_cr1 = val,
            0x4001_3814 => {
                self.usart1_cr3 = val;
                if (val & (1 << 7)) != 0 {
                    self.run_dma_bursts();
                }
            }
            // DMA1 (0x4002_0000 ..= 0x4002_0093)
            0x4002_0004 => {
                // DMA_IFCR: GIFx clears GIFx | TCIFx | HTIFx | TEIFx for channel x
                let mut clr = val;
                for ch in 0..7 {
                    if (val & (1 << (ch * 4))) != 0 {
                        clr |= 0xF << (ch * 4);
                    }
                }
                self.dma_isr &= !clr;
            }
            0x4002_0008..=0x4002_0093 => {
                let off = addr - 0x4002_0008;
                let ch = (off / 0x14) as usize;
                let reg = off % 0x14;
                if ch < 7 {
                    match reg {
                        0x00 => {
                            self.dma[ch].ccr = val;
                            if (val & 1) != 0 {
                                self.run_dma_bursts();
                            }
                        }
                        0x04 => {
                            self.dma[ch].cndtr = val & 0xFFFF;
                            self.dma[ch].init_ndtr = val & 0xFFFF;
                        }
                        0x08 => self.dma[ch].cpar = val,
                        0x0C => {
                            self.dma[ch].cmar = val;
                            self.dma[ch].init_mar = val;
                        }
                        _ => {}
                    }
                }
            }
            // RCC
            0x4002_1000 => {
                let mut cr = val | (1 << 8) | (1 << 10); // HSION + HSIRDY
                cr = (cr & !(1 << 17)) | ((val & (1 << 16)) << 1); // HSERDY follows HSEON
                if (val & (1 << 24)) != 0 {
                    cr |= 1 << 25; // PLLRDY mirrors PLLON immediately
                } else {
                    cr &= !(1 << 25);
                }
                self.rcc_cr = cr;
                self.resync_sysclk();
            }
            0x4002_1004 => {
                self.rcc_icscr = val;
                self.resync_sysclk();
            }
            0x4002_1008 => {
                let sw = val & 0x07;
                self.rcc_cfgr = (val & !0x38) | (sw << 3);
                self.resync_sysclk();
            }
            0x4002_100C => {
                self.rcc_pllcfgr = val;
                self.resync_sysclk();
            }
            0x4002_1034 => self.rcc_iopenr = val,
            0x4002_1038 => self.rcc_ahbenr = val,
            0x4002_103C => self.rcc_apb1enr = val,
            0x4002_1040 => self.rcc_apb2enr = val,
            0x4002_1054 => self.rcc_ccipr = val,
            0x4002_105C => {
                let mut bd = val;
                if (val & 1) != 0 {
                    bd |= 2; // LSERDY
                }
                self.rcc_bdcr = bd;
            }
            0x4002_1060 => {
                if (val & (1 << 23)) != 0 {
                    // RMVF clears reset cause flags
                    self.rcc_csr &= 0x00FF_FFFF;
                }
                if (val & 1) != 0 {
                    self.rcc_csr |= 1 | 2; // LSION + LSIRDY
                } else {
                    self.rcc_csr &= !(1 | 2);
                }
            }
            // EXTI
            0x4002_1800 => self.exti_rtsr = val,
            0x4002_1804 => self.exti_ftsr = val,
            0x4002_180C => self.exti_pr &= !val, // W1C
            0x4002_1880 => self.exti_imr = val,
            // FLASH controller (ACR, KEYR, SR, CR)
            0x4002_2000 => self.flash_acr = val,
            0x4002_2008 => {
                if val == 0x4567_0123 {
                    self.flash_key_step = 1;
                } else if val == 0xCDEF_89AB && self.flash_key_step == 1 {
                    self.flash_cr &= !(1 << 31); // Unlock FLASH_CR
                    self.flash_key_step = 0;
                } else {
                    self.flash_key_step = 0;
                }
            }
            0x4002_2010 => self.flash_sr &= !val, // W1C
            0x4002_2014 => {
                if (self.flash_cr & (1 << 31)) == 0 {
                    self.flash_cr = val;
                }
            }
            // CRC32
            0x4002_3000 => {
                self.crc_dr = crc32_mpeg2_word(self.crc_dr, val);
            }
            0x4002_3004 => self.crc_idr = (val & 0xFF) as u8,
            0x4002_3008 => {
                if (val & 1) != 0 {
                    self.crc_dr = 0xFFFF_FFFF;
                }
            }
            // DIV (Hardware 32-bit Divider @ 0x4002_3800)
            0x4002_3800 => self.div_dend = val,
            0x4002_3804 => {
                self.div_sor = val;
                if val == 0 {
                    self.div_quot = 0;
                    self.div_rema = self.div_dend;
                    self.div_stat = 3; // STAT_DIV_END | STAT_DIV_ZERO
                } else if (self.div_sign & 1) != 0 {
                    let n = self.div_dend as i32;
                    let d = val as i32;
                    let (q, r) = if n == i32::MIN && d == -1 {
                        (i32::MIN, 0)
                    } else {
                        (n / d, n % d)
                    };
                    self.div_quot = q as u32;
                    self.div_rema = r as u32;
                    self.div_stat = 1; // STAT_DIV_END
                } else {
                    self.div_quot = self.div_dend / val;
                    self.div_rema = self.div_dend % val;
                    self.div_stat = 1; // STAT_DIV_END
                }
            }
            0x4002_3810 => self.div_sign = val & 1,
            // GPIO
            0x5000_0000..=0x5000_17FF => {
                let port_idx = ((addr - 0x5000_0000) >> 10) as usize;
                let off = addr & 0x3FF;
                if port_idx < self.gpio.len()
                    && self.gpio[port_idx].write(off, val).is_some()
                    && matches!(port_idx, 0 | 1 | 5)
                {
                    self.sync_gpio_side_effects();
                }
            }
            // Cortex-M0+ System Control Space
            0xE000_E010 => self.syst_csr = (self.syst_csr & (1 << 16)) | (val & 0x07),
            0xE000_E014 => self.syst_rvr = val & 0x00FF_FFFF,
            0xE000_E018 => {
                self.syst_cvr = self.syst_rvr & 0x00FF_FFFF;
                self.syst_csr &= !(1 << 16);
            }
            0xE000_E100 => self.nvic_iser |= val,
            0xE000_E180 => self.nvic_iser &= !val,
            0xE000_E200 => self.nvic_ispr |= val,
            0xE000_E280 => self.nvic_ispr &= !val,
            0xE000_E400..=0xE000_E41C => {
                let i = (addr - 0xE000_E400) as usize;
                self.nvic_ipr[i..i + 4].copy_from_slice(&val.to_le_bytes());
            }
            0xE000_ED04 => {
                if (val & (1 << 28)) != 0 {
                    self.pendsv_pending = true;
                }
                if (val & (1 << 27)) != 0 {
                    self.pendsv_pending = false;
                }
                if (val & (1 << 26)) != 0 {
                    self.systick_pending = true;
                }
                if (val & (1 << 25)) != 0 {
                    self.systick_pending = false;
                }
            }
            0xE000_ED08 => self.scb_vtor = val & !0x7F,
            0xE000_ED0C => {
                if (val >> 16) == 0x05FA && (val & (1 << 2)) != 0 {
                    self.warm_reset_requested = true;
                }
            }
            0xE000_ED10 => self.scb_scr = val,
            0xE000_ED1C => self.scb_shpr2 = val,
            0xE000_ED20 => self.scb_shpr3 = val,
            _ => {}
        }
    }
}

fn crc32_mpeg2_word(mut crc: u32, word: u32) -> u32 {
    crc ^= word;
    for _ in 0..32 {
        if (crc & 0x8000_0000) != 0 {
            crc = (crc << 1) ^ 0x04C1_1DB7;
        } else {
            crc <<= 1;
        }
    }
    crc
}

const QS_BL_OBFUS: [u8; 16] = [
    0x16, 0x6c, 0x14, 0xe6, 0x2e, 0x91, 0x0d, 0x40,
    0x21, 0x35, 0xd5, 0x40, 0x13, 0x03, 0xe9, 0x80,
];

fn is_valid_armv6m_vectors(img: &[u8]) -> bool {
    if img.len() < 8 {
        return false;
    }
    let sp = u32::from_le_bytes(img[0..4].try_into().unwrap());
    let rst = u32::from_le_bytes(img[4..8].try_into().unwrap());
    (SRAM_BASE..=SRAM_BASE + SRAM_LEN as u32).contains(&sp)
        && (sp & 3) == 0
        && (rst & 1) == 1
        && (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&(rst & !1))
}

fn qs_bl_obfuscate(buf: &mut [u8]) {
    for (i, b) in buf.iter_mut().enumerate() {
        *b ^= QS_BL_OBFUS[i & 15];
    }
}

fn qs_bl_crc16_xmodem(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

fn populate_bootloader_stub(flash: &mut [u8], profile: BootloaderProfile) {
    let bl_len = profile.app_flash_offset();
    flash[..bl_len].fill(0xFF);

    // Authentic ARMv6-M RVCT vector table + trampoline at 0x0800_0000:
    //   Reset (0x0800_00D4): ldr r0, [pc, #16] (SystemInit); blx r0; ldr r0, [pc, #16] (__main); bx r0
    //   SystemInit (0x0800_0100): bx lr
    //   __main     (0x0800_0104): wfi; b .-2
    let msp: u32 = match profile {
        BootloaderProfile::UvK10ProStock802 => 0x2000_2D80,
        _ => 0x2000_2C00,
    };
    flash[0x00..0x04].copy_from_slice(&msp.to_le_bytes());
    flash[0x04..0x08].copy_from_slice(&0x0800_00D5u32.to_le_bytes());
    // Default infinite-loop vectors for NMI..SysTick
    for i in 2..16 {
        flash[i * 4..i * 4 + 4].copy_from_slice(&0x0800_00DDu32.to_le_bytes());
    }
    if profile != BootloaderProfile::MotoUf2 {
        // RVCT trampoline at 0x0800_00D4
        let tramp: [u16; 6] = [0x4804, 0x4780, 0x4804, 0x4700, 0xE7FE, 0xE7FE];
        for (idx, w) in tramp.iter().enumerate() {
            flash[0xD4 + idx * 2..0xD6 + idx * 2].copy_from_slice(&w.to_le_bytes());
        }
        flash[0xE8..0xEC].copy_from_slice(&0x0800_0101u32.to_le_bytes()); // SystemInit
        flash[0xEC..0xF0].copy_from_slice(&0x0800_0105u32.to_le_bytes()); // __main
        flash[0x100..0x102].copy_from_slice(&0x4770u16.to_le_bytes()); // bx lr
        flash[0x104..0x106].copy_from_slice(&0xBF30u16.to_le_bytes()); // wfi
        flash[0x106..0x108].copy_from_slice(&0xE7FDu16.to_le_bytes()); // b 0x104
    } else {
        // Moto UF2 non-RVCT reset loop + "Moto" tag
        flash[0xD4..0xD6].copy_from_slice(&0xE7FEu16.to_le_bytes());
        flash[0x120..0x124].copy_from_slice(b"Moto");
    }

    // Authentic USB Device Descriptor (18 B: bLength=0x12, bDescriptorType=0x01, bcdUSB=0x0200, bMaxPacket=0x40)
    let (vid, pid): (u16, u16) = match profile {
        BootloaderProfile::MotoUf2 => (0x36B7, 0xFFFF),
        _ => (0x36B7, 0x0001),
    };
    let usb_desc_off = match profile {
        BootloaderProfile::UvK10ProStock802 => 0x1E00,
        _ => 0x1F20,
    };
    let usb_desc: [u8; 18] = [
        0x12, 0x01, 0x00, 0x02, 0x00, 0x00, 0x00, 0x40,
        (vid & 0xFF) as u8, (vid >> 8) as u8,
        (pid & 0xFF) as u8, (pid >> 8) as u8,
        0x00, 0x01, 0x01, 0x02, 0x03, 0x01,
    ];
    flash[usb_desc_off..usb_desc_off + 18].copy_from_slice(&usb_desc);

    match profile {
        BootloaderProfile::UvK10ProStock802 => {
            // Version "8.02.05\0" at 0x1EBA + synthetic factory cert at 0x1F00
            flash[0x1EBA..0x1EC2].copy_from_slice(b"8.02.05\0");
            flash[0x1F00..0x1F10].copy_from_slice(&[
                0x2C, 0x40, 0xC8, 0x9B, 0x27, 0x88, 0xF2, 0xDE,
                0x48, 0x11, 0x51, 0x34, 0x73, 0x26, 0xFC, 0xEE,
            ]);
            flash[0x1F55..0x1F64].copy_from_slice(b"888620240115461");
        }
        BootloaderProfile::UvK1Stock702 | BootloaderProfile::MotoUf2 | BootloaderProfile::ExternalRom => {
            // Version "7.02.02\0" at 0x1F80, 16 B XOR key at 0x1FA0, factory cert ("1-sq") at 0x2700
            if profile == BootloaderProfile::UvK1Stock702 {
                flash[0x1F80..0x1F88].copy_from_slice(b"7.02.02\0");
                let mut xor_key = [0u8; 16];
                qs_bl_obfuscate(&mut xor_key);
                flash[0x1FA0..0x1FB0].copy_from_slice(&xor_key);
            }
            let cert: [u8; 104] = [
                0x2C, 0x40, 0xC8, 0x9B, 0x27, 0x88, 0xF2, 0xDE, 0x48, 0x11, 0x51, 0x34, 0x73, 0x26, 0xFC,
                0xEE, 0x8C, 0xC4, 0xF8, 0xB4, 0x44, 0xB9, 0xAD, 0xA1, 0x8B, 0x1D, 0x6D, 0x34, 0xBD, 0xC0,
                0xBB, 0xC6, 0x32, 0x14, 0x3F, 0x19, 0x81, 0x26, 0x17, 0xFC, 0x4A, 0x33, 0xF1, 0x49, 0x30,
                0x1F, 0xEF, 0x7C, 0x6A, 0xB1, 0xEC, 0x90, 0x45, 0x30, 0xEB, 0x0C, 0xC2, 0xD3, 0x10, 0x05,
                0xF4, 0x56, 0x15, 0x73, 0x02, 0xC7, 0xC6, 0x9B, 0x5F, 0xBC, 0xFD, 0xAB, 0x40, 0x76, 0x87,
                0x9F, 0xFE, 0x24, 0x78, 0x0F, 0x31, 0x2D, 0x73, 0x71, 0x43, 0x31, 0x31, 0x31, 0x35, 0x32,
                0x30, 0x32, 0x32, 0x32, 0x39, 0x30, 0x39, 0x31, 0x36, 0x31, 0x40, 0xA4, 0x38, 0x34,
            ];
            flash[0x2700..0x2700 + cert.len()].copy_from_slice(&cert);
        }
    }
}

/// Load either a 32-bit Little-Endian ARM ELF (`\x7FELF`) or a raw `.bin` image into internal Flash.
/// Returns the vector-table base address (`0x0800_2800` or `0x0800_0000`).
fn load_firmware_into_flash(flash: &mut [u8], img: &[u8]) -> std::io::Result<u32> {
    if img.len() >= 52 && &img[0..4] == b"\x7FELF" {
        if img[4] != 1 || img[5] != 1 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "Expected 32-bit little-endian ARM ELF",
            ));
        }
        let phoff = u32::from_le_bytes(img[28..32].try_into().unwrap()) as usize;
        let phentsize = u16::from_le_bytes(img[42..44].try_into().unwrap()) as usize;
        let phnum = u16::from_le_bytes(img[44..46].try_into().unwrap()) as usize;
        let mut vtor_cand: Option<u32> = None;

        for i in 0..phnum {
            let off = phoff + i * phentsize;
            if off + 32 > img.len() {
                break;
            }
            let p_type = u32::from_le_bytes(img[off..off + 4].try_into().unwrap());
            if p_type != 1 {
                continue; // PT_LOAD == 1
            }
            let p_offset = u32::from_le_bytes(img[off + 4..off + 8].try_into().unwrap()) as usize;
            let p_paddr = u32::from_le_bytes(img[off + 12..off + 16].try_into().unwrap());
            let p_filesz = u32::from_le_bytes(img[off + 16..off + 20].try_into().unwrap()) as usize;
            if p_filesz == 0 || p_offset + p_filesz > img.len() {
                continue;
            }
            // Skip rust-lld's synthetic PT_LOAD covering the ELF header itself at p_offset == 0
            if p_offset == 0 && img.starts_with(b"\x7FELF") && p_paddr < FLASH_BASE + APP_FLASH_OFFSET as u32 {
                continue;
            }
            if (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&p_paddr) {
                let dst = (p_paddr - FLASH_BASE) as usize;
                let n = p_filesz.min(FLASH_LEN.saturating_sub(dst));
                flash[dst..dst + n].copy_from_slice(&img[p_offset..p_offset + n]);
                if vtor_cand.is_none() && n >= 8 {
                    let sp = u32::from_le_bytes(flash[dst..dst + 4].try_into().unwrap());
                    let rst = u32::from_le_bytes(flash[dst + 4..dst + 8].try_into().unwrap());
                    if (SRAM_BASE..=SRAM_BASE + SRAM_LEN as u32).contains(&sp)
                        && (FLASH_BASE..FLASH_BASE + FLASH_LEN as u32).contains(&(rst & !1))
                        && (rst & 1) == 1
                    {
                        vtor_cand = Some(p_paddr);
                    }
                }
            }
        }
        Ok(vtor_cand.unwrap_or(FLASH_BASE + APP_FLASH_OFFSET as u32))
    } else {
        // Raw firmware.bin linked at 0x0800_2800 (unless full 128 KB dump starting with SP @ 0x2000xxxx and reset @ 0x08000xxx)
        let rst_vec = if img.len() >= 8 {
            u32::from_le_bytes(img[4..8].try_into().unwrap())
        } else {
            0
        };
        let dst_off = if (0x0800_0000..0x0800_2000).contains(&rst_vec) {
            0
        } else if (0x0800_2000..0x0800_2800).contains(&rst_vec) {
            0x2000
        } else {
            APP_FLASH_OFFSET
        };
        let n = img.len().min(FLASH_LEN.saturating_sub(dst_off));
        flash[dst_off..dst_off + n].copy_from_slice(&img[..n]);
        Ok(FLASH_BASE + dst_off as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_fw() -> Vec<u8> {
        let mut fw = vec![0xFFu8; 512];
        fw[0..4].copy_from_slice(&0x2000_4000u32.to_le_bytes());
        fw[4..8].copy_from_slice(&0x0800_2841u32.to_le_bytes());
        fw
    }

    #[test]
    fn stock_bootloader_chord_and_dfu_protocol() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // PTT + Side2 must NOT enter stock bootloader (reserved for Farad hooked DFU)
        soc.keypad.set_held(18, true); // PTT
        soc.keypad.set_held(1, true); // Side2
        soc.evaluate_boot_mode();
        assert!(!soc.stock_dfu_active);
        assert_eq!(soc.boot_mode_str(), "firmware");

        // PTT ONLY enters Stock Bootloader DFU mode, turns on flashlight, emits 0x0518 beacon
        soc.keypad.release_all();
        soc.keypad.set_held(18, true);
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.boot_mode_str(), "bootloader_dfu");
        assert!(soc.flashlight_on());
        assert!(!soc.step_stock_bootloader(1000));
        assert!(soc.uart_tx_fifo.len() >= 44);
        assert_eq!(soc.uart_tx_fifo[0], 0xAB);
        assert_eq!(soc.uart_tx_fifo[1], 0xCD);
        // Body is XOR-obfuscated with QS_BL_OBFUS (0x18 ^ 0x16 = 0x0E, 0x05 ^ 0x6C = 0x69)
        assert_eq!(soc.uart_tx_fifo[4] ^ QS_BL_OBFUS[0], 0x18);
        assert_eq!(soc.uart_tx_fifo[5] ^ QS_BL_OBFUS[1], 0x05);
        soc.uart_tx_fifo.clear();

        // Send authentic obfuscated 0x0519 page write for page 1 and verify 0x051A ACK + flash write
        let mut body = vec![0u8; 4 + 12 + 256];
        body[0..2].copy_from_slice(&0x0519u16.to_le_bytes());
        body[2..4].copy_from_slice(&268u16.to_le_bytes());
        body[4..8].copy_from_slice(&0x1122_3344u32.to_le_bytes()); // timestamp
        body[8..10].copy_from_slice(&1u16.to_le_bytes()); // page 1
        body[10..12].copy_from_slice(&2u16.to_le_bytes()); // total 2
        body[16] = 0xA5;
        body[17] = 0x5A;
        let crc = qs_bl_crc16_xmodem(&body).to_le_bytes();
        let mut enc = body.clone();
        enc.extend_from_slice(&crc);
        qs_bl_obfuscate(&mut enc);
        let mut wire = vec![0xAB, 0xCD];
        wire.extend_from_slice(&(body.len() as u16).to_le_bytes());
        wire.extend_from_slice(&enc);
        wire.extend_from_slice(&[0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(wire);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(soc.flash[APP_FLASH_OFFSET + 256], 0xA5);
        assert_eq!(soc.flash[APP_FLASH_OFFSET + 257], 0x5A);
        // Decode 0x051A ACK and check page index at payload[4..6] (= body[8..10])
        let ack: Vec<u8> = soc.uart_tx_fifo.drain(..).collect();
        assert_eq!(&ack[0..2], &[0xAB, 0xCD]);
        let mut ack_body = ack[4..ack.len() - 4].to_vec();
        qs_bl_obfuscate(&mut ack_body);
        assert_eq!(u16::from_le_bytes([ack_body[0], ack_body[1]]), 0x051A);
        assert_eq!(u16::from_le_bytes([ack_body[8], ack_body[9]]), 1);
        assert_eq!(u16::from_le_bytes([ack_body[10], ack_body[11]]), 0);

        // Send 0x05DD reboot command -> exits stock DFU cleanly
        let reboot_pkt: [u8; 12] = [0xAB, 0xCD, 0x04, 0x00, 0xDD, 0x05, 0x00, 0x00, 0xFF, 0xFF, 0xDC, 0xBA];
        soc.uart_rx_fifo.extend(reboot_pkt);
        assert!(soc.step_stock_bootloader(1000));
        assert!(!soc.stock_dfu_active);
        assert!(!soc.flashlight_on());
    }

    #[test]
    fn internal_flash_controller_unlock_erase_program_and_bl_protect() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // Locked by default -> write sets WRPERR
        soc.write_u32(0x0800_3000, 0x1234_5678);
        assert_ne!(soc.flash_sr & (1 << 4), 0);
        soc.write_u32(0x4002_2010, 1 << 4); // W1C

        // Unlock FLASH_CR via KEYR
        soc.write_u32(0x4002_2008, 0x4567_0123);
        soc.write_u32(0x4002_2008, 0xCDEF_89AB);
        assert_eq!(soc.flash_cr & (1 << 31), 0);

        // Bootloader region (< 0x0800_2800) remains write-protected even when unlocked
        soc.write_u32(0x4002_2014, 1 << 0); // PG
        soc.write_u32(0x0800_1000, 0xDEAD_BEEF);
        assert_ne!(soc.flash_sr & (1 << 4), 0);

        // Program + 128 B page erase in app region (>= 0x0800_2800)
        soc.write_u32(0x0800_3000, 0xCAFE_BABE);
        assert_eq!(soc.read_u32(0x0800_3000), 0xCAFE_BABE);
        soc.write_u32(0x4002_2014, 1 << 1); // PER
        soc.write_u32(0x0800_3000, 0);
        assert_eq!(soc.read_u32(0x0800_3000), 0xFFFF_FFFF);
    }

    #[test]
    fn stock_bootloader_flashlight_blink_temp_and_brownout_injection() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // Enter Stock Bootloader via PTT hold -> PC13 solid ON
        soc.keypad.set_held(18, true);
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert!(soc.flashlight_on());

        // Direct flashlight toggle works even while in stock bootloader
        soc.set_flashlight_pin(false);
        assert!(!soc.flashlight_on());
        soc.set_flashlight_pin(true);
        assert!(soc.flashlight_on());

        // 4 x 0x0519 page writes toggle PC13 (activity blink), then >300ms idle restores solid ON
        let mut page_pkt = [0u8; 24];
        page_pkt[0..4].copy_from_slice(&[0xAB, 0xCD, 0x10, 0x00]); // plen=16
        page_pkt[4..6].copy_from_slice(&[0x19, 0x05]); // cmd=0x0519
        page_pkt[20..24].copy_from_slice(&[0xFF, 0xFF, 0xDC, 0xBA]);
        for i in 0u16..4 {
            page_pkt[12..14].copy_from_slice(&i.to_le_bytes());
            soc.uart_rx_fifo.extend(page_pkt);
            assert!(!soc.step_stock_bootloader(10_000));
        }
        assert!(!soc.flashlight_on(), "PC13 should blink OFF on 4th DFU page write");
        assert!(!soc.step_stock_bootloader(350_000));
        assert!(soc.flashlight_on(), "PC13 should restore solid ON after idle");

        // Die temperature injection aligns to TS_CAL1 (895 @ 25C) and TS_CAL2 (1135 @ 85C)
        soc.set_temp_deci_c(250);
        assert_eq!(soc.temp_adc_raw, 895);
        soc.set_temp_deci_c(850);
        assert_eq!(soc.temp_adc_raw, 1135);

        // PVD brownout injection sets PWR_CSR.PVDO (bit 2)
        assert_eq!(soc.read_u32(0x4000_7004) & (1 << 2), 0);
        soc.inject_vdd_brownout(true);
        assert_ne!(soc.read_u32(0x4000_7004) & (1 << 2), 0);
        soc.inject_vdd_brownout(false);
        assert_eq!(soc.read_u32(0x4000_7004) & (1 << 2), 0);

        // Physical power/volume potentiometer: click OFF blanks hardware, click ON triggers cold boot
        assert!(!soc.set_power_knob(false, 0));
        assert!(!soc.powered);
        assert_eq!(soc.volume_pct, 0);
        assert!(!soc.flashlight_on());
        assert!(!soc.stock_dfu_active);
        assert!(soc.set_power_knob(true, 62));
        assert!(soc.powered);
        assert_eq!(soc.volume_pct, 62);
    }

    #[test]
    fn stock_bootloader_xor_packed_flash_and_no_boot_loop() {
        let mut init_img = vec![0u8; 256];
        init_img[0..4].copy_from_slice(&0x2000_4000u32.to_le_bytes());
        init_img[4..8].copy_from_slice(&0x0800_2809u32.to_le_bytes());
        let mut soc = Py32Soc::new(&init_img, None, true, FlashInitMode::BlankWithCalib).unwrap();

        // One-shot RTC bootloader tag must enter DFU once and NOT loop on subsequent warm reset
        soc.rtc_bkp[10] = 0x4B52_0001;
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.rtc_bkp[10], 0);
        soc.warm_reset_peripherals();
        assert!(!soc.stock_dfu_active, "must not stay stuck in bootloader after one-shot RTC tag");

        // Force bootloader mode and flash an XOR-packed (`pack.py`) firmware page 0
        soc.force_boot_mode("bootloader");
        assert!(soc.stock_dfu_active);
        let mut raw_page = vec![0xA5u8; 256];
        raw_page[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        raw_page[4..8].copy_from_slice(&0x0800_2901u32.to_le_bytes());
        let mut packed_page = raw_page.clone();
        qs_bl_obfuscate(&mut packed_page);

        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01]; // plen = 272 (4 + 12 + 256)
        pkt.extend_from_slice(&[0x19, 0x05, 0x0C, 0x01]);
        pkt.extend_from_slice(&[0u8; 12]); // ts=0, page=0, total=0, pad=0
        pkt.extend_from_slice(&packed_page);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert!(soc.stock_dfu_packed_xor, "must auto-detect pack.py XOR-obfuscated image");
        assert_eq!(
            &soc.flash[APP_FLASH_OFFSET..APP_FLASH_OFFSET + 8],
            &raw_page[0..8],
            "unpacked ARMv6-M vectors must be written cleanly to app flash"
        );

        // Reboot command cleanly exits bootloader and wipes stale UART/SRAM
        soc.sram[0] = 0xEE;
        soc.uart_rx_fifo.extend([0xAB, 0xCD, 0x04, 0x00, 0xDD, 0x05, 0x00, 0x00, 0x00, 0x00, 0xDC, 0xBA]);
        assert!(soc.step_stock_bootloader(1000));
        assert!(!soc.stock_dfu_active);
        assert_eq!(soc.sram[0], 0);
        assert!(soc.uart_tx_fifo.is_empty());

        // Hot-load helper + SRAM poke
        assert!(soc.poke_sram_u8(0x2000_0010, 0x5A));
        assert_eq!(soc.read_u8(0x2000_0010), 0x5A);
        let vtor = soc.load_firmware_bytes(&packed_page).unwrap();
        assert_eq!(vtor, FLASH_BASE + APP_FLASH_OFFSET as u32);
        assert!(!soc.stock_dfu_active);
    }

    #[test]
    fn k10pro_board_autodetect_lcd_a0_rgb_and_power_sense() {
        // Raw UV-K10 Pro firmware image with vector table at 0x0800_2000 (8 KiB 8.0x bootloader)
        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::Normal).unwrap();
        let vtor = soc.load_firmware_bytes(&k10_img).unwrap();
        assert_eq!(vtor, 0x0800_2000, "K10 Pro raw binary must load at 0x0800_2000");
        assert!(soc.is_k10pro, "K10 Pro board profile must auto-detect from 0x0800_2000 VTOR");

        // Check the physical capacity reported via SPI and independent data in the upper half.
        assert_eq!(soc.spiflash.data.len(), 4 * 1024 * 1024);
        soc.spiflash.set_cs(true);
        soc.spiflash.transfer(0x9F);
        assert_eq!((0..3).map(|_| soc.spiflash.transfer(0)).collect::<Vec<_>>(), [0x68, 0x40, 0x16]);
        soc.spiflash.set_cs(false);
        soc.spiflash.data[0x304000] = 0xA6;
        soc.spiflash.set_cs(true);
        for byte in [0x03, 0x30, 0x40, 0] { soc.spiflash.transfer(byte); }
        assert_eq!(soc.spiflash.transfer(0), 0xA6);
        soc.spiflash.set_cs(false);

        soc.write_u32(0x4001_2408, 1 << 2);
        assert_eq!(soc.read_u32(0x4001_2408) & (1 << 2), 0);

        // PF2 drives LCD_A0 on K10 Pro (not PA6)
        soc.gpio[5].odr &= !(1 << 2);
        assert!(!soc.lcd_dc_high());
        soc.gpio[5].odr |= 1 << 2;
        assert!(soc.lcd_dc_high());

        // RGB backlight (PB6 / PA15 / PB5)
        soc.gpio[1].odr &= !((1 << 6) | (1 << 5));
        soc.gpio[0].odr &= !(1 << 15);
        assert!(!soc.backlight_on());
        soc.gpio[1].odr |= 1 << 6;
        assert!(soc.backlight_on());

        // PB7 POWER_SENSE reflects powered state
        soc.powered = true;
        let idr_on = soc.read_u32(0x5000_0410);
        assert_ne!(idr_on & (1 << 7), 0, "PB7 must read HIGH when powered");
        soc.powered = false;
        let idr_off = soc.read_u32(0x5000_0410);
        assert_eq!(idr_off & (1 << 7), 0, "PB7 must read LOW when power knob is OFF");

        // PC13 active-low PTT (bit 18) and PF8/PB15 K10 Pro matrix column 0 (Menu = bit 2)
        soc.keypad.set_held(18, true);
        assert_eq!(soc.read_u32(0x5000_0810) & (1 << 13), 0, "PC13 must read LOW when PTT held");
        soc.keypad.set_held(18, false);
        assert_ne!(soc.read_u32(0x5000_0810) & (1 << 13), 0, "PC13 must read HIGH when PTT released");

        // Drive PF8 LOW (col 0 output) and hold Menu (bit 2 -> row 0 = PB15)
        soc.gpio[5].moder = (soc.gpio[5].moder & !(0b11 << 16)) | (0b01 << 16);
        soc.gpio[5].odr &= !(1 << 8);
        soc.keypad.set_held(2, true);
        assert_eq!(soc.read_u32(0x5000_0410) & (1 << 15), 0, "PB15 must read LOW when PF8=0 and Menu held");
        soc.keypad.set_held(2, false);
        assert_ne!(soc.read_u32(0x5000_0410) & (1 << 15), 0, "PB15 must read HIGH when Menu released");

        // K10 Pro extra row PA8: A/B (PF8=0 + bit 20), V/M (PB4=0 + bit 21), Band (PA14=0 + bit 22), Side3 (PB13 + bit 19)
        soc.keypad.set_held(20, true);
        assert_eq!(soc.read_u32(0x5000_0010) & (1 << 8), 0, "PA8 must read LOW when PF8=0 and A/B held");
        soc.keypad.set_held(20, false);
        assert_ne!(soc.read_u32(0x5000_0010) & (1 << 8), 0, "PA8 must read HIGH when A/B released");
        soc.gpio[5].odr |= 1 << 8;

        soc.gpio[1].moder = (soc.gpio[1].moder & !(0b11 << 8)) | (0b01 << 8);
        soc.gpio[1].odr &= !(1 << 4);
        soc.keypad.set_held(21, true);
        assert_eq!(soc.read_u32(0x5000_0010) & (1 << 8), 0, "PA8 must read LOW when PB4=0 and V/M held");
        soc.keypad.set_held(21, false);
        soc.gpio[1].odr |= 1 << 4;

        soc.gpio[0].moder = (soc.gpio[0].moder & !(0b11 << 28)) | (0b01 << 28);
        soc.gpio[0].odr &= !(1 << 14);
        soc.keypad.set_held(22, true);
        assert_eq!(soc.read_u32(0x5000_0010) & (1 << 8), 0, "PA8 must read LOW when PA14=0 and Band held");
        soc.keypad.set_held(22, false);
        soc.gpio[0].odr |= 1 << 14;

        soc.keypad.set_held(19, true);
        assert_eq!(soc.read_u32(0x5000_0410) & (1 << 13), 0, "PB13 must read LOW when Side3 held");
        soc.keypad.set_held(19, false);

        // dfu_hook VTOR (0x2000_3400) reports bootloader_dfu mode
        soc.scb_vtor = 0x2000_3400;
        assert_eq!(soc.boot_mode_str(), "bootloader_dfu");
    }

    #[test]
    fn k10pro_stock_bootloader_02c0_protocol_lcd_bar_and_moto_profile() {
        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::BlankWithCalib).unwrap();
        assert_eq!(soc.bl_profile, BootloaderProfile::UvK10ProStock802);

        // Force DFU -> authentic K10 Pro startup box on ST7565 & state=1 at 0x2000_0020
        soc.force_boot_mode("bootloader");
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.sram[0x20], 1);
        assert_eq!(soc.lcd.gram[2 * 128 + 4], 0x80, "stock K10Pro startup box top edge");
        assert_eq!(soc.lcd.gram[4 * 128 + 4], 0x01, "stock K10Pro startup box bottom edge");

        // Beacon emits 0x02C0 with "8.02.05"
        assert!(!soc.step_stock_bootloader(1000));
        let beacon: Vec<u8> = soc.uart_tx_fifo.drain(..).collect();
        assert!(beacon.len() >= 44 && beacon[0] == 0xAB && beacon[1] == 0xCD);
        let mut body = beacon[4..40].to_vec();
        qs_bl_obfuscate(&mut body);
        assert_eq!(u16::from_le_bytes([body[0], body[1]]), 0x02C0);
        assert_eq!(&body[20..27], b"8.02.05");

        // 0x02D8 handshake sets 0x2000_0022 = 1
        let mut hs_pkt = vec![0xAB, 0xCD, 0x08, 0x00, 0xD8, 0x02, 0x04, 0x00];
        hs_pkt.extend_from_slice(b"8.02");
        hs_pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(hs_pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(soc.sram[0x22], 1, "K10Pro 0x02D8 handshake must set 0x2000_0022 = 1");

        // 0x02C1 page 0 of 4 writes to 0x0800_2000, emits 0x02C2 ACK, and draws Page-3 progress stripe
        let mut pg0 = vec![0x5Au8; 256];
        pg0[0..4].copy_from_slice(&0x2000_3E00u32.to_le_bytes());
        pg0[4..8].copy_from_slice(&0x0800_20D5u32.to_le_bytes());
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt.extend_from_slice(&0x1122_3344u32.to_le_bytes()); // ts
        pkt.extend_from_slice(&0u16.to_le_bytes()); // page 0
        pkt.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt.extend_from_slice(&0u32.to_le_bytes()); // pad
        pkt.extend_from_slice(&pg0);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(soc.sram[0x20], 2, "state=2 while flashing");
        assert_eq!(u16::from_le_bytes([soc.sram[0x26], soc.sram[0x27]]), 4);
        assert_eq!(&soc.flash[K10PRO_APP_FLASH_OFFSET..K10PRO_APP_FLASH_OFFSET + 8], &pg0[0..8]);
        let bar_col = soc.sram[0x21] as usize;
        assert!((4..=123).contains(&bar_col));
        assert_eq!(soc.lcd.gram[3 * 128 + bar_col], 0xFF, "stock BL drew Page-3 progress stripe");

        // Verify Moto UF2 profile switches bootloader ROM cleanly
        soc.set_bl_profile(BootloaderProfile::MotoUf2);
        assert_eq!(soc.bl_profile, BootloaderProfile::MotoUf2);
        assert_eq!(&soc.flash[0x120..0x124], b"Moto");
    }

    #[test]
    fn real_compiled_dfu_hook_overwrites_k10pro_stock_lcd_and_tracks_progress() {
        let hook_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/packages/sys/dfu/dfu_hook.bin");
        let Ok(hook_bin) = std::fs::read(&hook_path) else {
            // Skip gracefully if `dfu.mod` has not been built yet in a clean checkout
            return;
        };
        assert!(hook_bin.len() <= 2560, "dfu_hook.bin must fit in 2560 B window");

        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::BlankWithCalib).unwrap();
        soc.force_boot_mode("bootloader");
        // Verify stock K10Pro startup box is currently on LCD
        assert_eq!(soc.lcd.gram[2 * 128 + 4], 0x80);

        // Stage DFU hook runtime in Upper SRAM exactly as `dfu.c::handoff_to_bootloader` does:
        // - DFU_SRAM_SPLASH (0x2000_2E00): PackBits RLE for 1024 B of 0x55 (8 x (0x81, 0x55))
        for p in 0..8 {
            soc.sram[0x2E00 + p * 2] = 129; // 257 - 129 = 128 copies
            soc.sram[0x2E00 + p * 2 + 1] = 0x55;
        }
        // - DFU_SRAM_VTOR (0x2000_3400): vector[15] = 0x2000_3601 (dfu_systick_isr)
        soc.sram[0x3400..0x3404].copy_from_slice(&0x2000_2D80u32.to_le_bytes());
        soc.sram[0x3404..0x3408].copy_from_slice(&0x0800_0105u32.to_le_bytes()); // __main wfi loop
        soc.sram[0x343C..0x3440].copy_from_slice(&0x2000_3601u32.to_le_bytes()); // SysTick
        // - KBHP_SRAM_ADDR (0x2000_35C0): valid KBHP envelope for UV-K10 Pro
        soc.sram[0x35C0..0x35C4].copy_from_slice(&0x5048_424Bu32.to_le_bytes()); // "KBHP"
        soc.sram[0x35CC..0x35D0].copy_from_slice(&0x5153_0102u32.to_le_bytes()); // UV-K10 Pro
        soc.sram[0x35E8..0x35EC].copy_from_slice(&0x0800_2000u32.to_le_bytes()); // app_flash_base
        // - DFU_SRAM_STATE (0x2000_34C0): FLAG_STOCK_K1(1) | FLAG_ARROW_VIS(0x10) | FLAG_KBHP_VALID(0x80) | FLAG_K10PRO(0x200)
        let flags: u32 = 0x01 | 0x10 | 0x80 | 0x200;
        soc.sram[0x34C0..0x34C4].copy_from_slice(&flags.to_le_bytes());
        soc.sram[0x34CC..0x34D0].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // last_capsule
        soc.sram[0x34D4..0x34D8].copy_from_slice(&0x2000_35C0u32.to_le_bytes()); // kbhp_addr
        soc.sram[0x34DC..0x34E0].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes()); // last_banner/led
        soc.sram[0x34E4..0x34E8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // elapsed/cutout
        // - DFU_SRAM_CODE (0x2000_3600): actual compiled dfu_hook.bin
        soc.sram[0x3600..0x3600 + hook_bin.len()].copy_from_slice(&hook_bin);

        // Configure hardware state as after `SystemInit()` + `SCB->VTOR = DFU_SRAM_VTOR`
        soc.scb_vtor = 0x2000_3400;
        soc.rcc_apb2enr |= 1 << 12; // SPI1EN
        soc.gpio[1].odr = (1 << 2) | (1 << 6) | (1 << 8) | (1 << 9); // PB2 CS=HI, PB6 RLED, PB8/PB9 I2C1
        soc.gpio[1].moder = (1 << 12) | (2 << 16) | (2 << 18); // sentinel MODER for PB6/PB8/PB9
        let saved_pb_moder = soc.gpio[1].moder;
        let saved_pb_i2c_rled = soc.gpio[1].odr & ((1 << 6) | (1 << 8) | (1 << 9));

        let mut cpu = crate::cpu::CortexM0Plus::new(&mut soc);
        // Simulate `handoff_to_bootloader()` jumping into __main with VTOR relocated to DFU_SRAM_VTOR
        soc.scb_vtor = 0x2000_3400;
        cpu.msp = 0x2000_2D80;
        cpu.pc = 0x0800_0104; // __main wfi loop
        cpu.primask = 0;

        let fire_systick = |cpu: &mut crate::cpu::CortexM0Plus, soc: &mut Py32Soc| {
            soc.systick_pending = true;
            cpu.halted_wfi = false;
            for _ in 0..80_000 {
                cpu.step(soc, true);
                if (cpu.xpsr & 0x3F) == 0 && cpu.halted_wfi {
                    break;
                }
            }
            assert_eq!(cpu.hardfault_count, 0, "dfu_hook.bin must execute with zero HardFaults");
        };

        // Fire 16 SysTick ticks -> at tick 15, hook overwrites stock K10Pro startup box with Farad RLE screen!
        let feeds_before = soc.iwdg_feeds;
        for _ in 0..16 {
            fire_systick(&mut cpu, &mut soc);
        }
        assert!(soc.iwdg_feeds >= feeds_before + 16, "dfu_hook.bin must feed IWDG on every 30 Hz tick");
        let latched_flags = u32::from_le_bytes(soc.sram[0x34C0..0x34C4].try_into().unwrap());
        assert_ne!(latched_flags & 0x400, 0, "FLAG_K10_SPLASH must latch once stock box is overwritten");
        assert_eq!(soc.lcd.gram[2 * 128 + 4], 0x55, "stock startup box must be completely overwritten");
        assert_eq!(soc.lcd.gram[7 * 128 + 120], 0x55, "full 8-page Farad DFU screen restored via PF2 A0");

        // Now simulate stock K10Pro BL flashing page 1 of 4 via 0x02C1 -> draws stock 0xFF stripe on Page 3!
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        pkt.extend_from_slice(&1u16.to_le_bytes()); // page 1 (2nd page, 50%)
        pkt.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt.extend_from_slice(&0u32.to_le_bytes());
        pkt.extend_from_slice(&[0xCCu8; 256]);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        let bar_col = soc.sram[0x21] as usize;
        assert_eq!(soc.lcd.gram[3 * 128 + bar_col], 0xFF, "stock BL wrote Page-3 stripe");

        // Fire 1 more SysTick -> hook immediately scrubs stock Page-3 stripe, draws Farad Page-4 bar, and mirrors KBHP!
        fire_systick(&mut cpu, &mut soc);
        assert_eq!(
            soc.lcd.gram[3 * 128 + bar_col],
            0x55,
            "dfu_hook.bin must immediately scrub stock BL Page-3 progress stripe"
        );
        assert_eq!(
            soc.lcd.gram[4 * 128 + 12],
            0x78,
            "dfu_hook.bin must render Farad Page-4 rounded progress bar cap at col 12"
        );
        assert_eq!(soc.sram[0x35F0], 4, "KBHP live status must report 4 (Flashing)");
        assert_eq!(soc.sram[0x35F1], 0, "KBHP live_err must be 0 when healthy");
        assert_ne!(soc.sram[0x35F3] & 0x04, 0, "KBHP live_flags must set FLASH_DIRTY (0x04)");
        assert_eq!(u16::from_le_bytes([soc.sram[0x35F4], soc.sram[0x35F5]]), 2, "KBHP flashed_pages = 2");
        assert_eq!(u16::from_le_bytes([soc.sram[0x35F6], soc.sram[0x35F7]]), 4, "KBHP total_pages = 4");
        assert_eq!(soc.gpio[1].moder, saved_pb_moder, "K10Pro PB6/PB8/PB9 MODER must never be clobbered");
        assert_eq!(
            soc.gpio[1].odr & ((1 << 6) | (1 << 8) | (1 << 9)),
            saved_pb_i2c_rled,
            "K10Pro PB6 RLED & PB8/PB9 I2C1 must never be clobbered"
        );

        // Flash final page (page 3 of 4) -> state=3 (Done) -> KBHP live_flags sets VERIFY_OK (0x08)
        let mut pkt_done = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt_done.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        pkt_done.extend_from_slice(&3u16.to_le_bytes()); // page 3 (4th of 4)
        pkt_done.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt_done.extend_from_slice(&0u32.to_le_bytes());
        pkt_done.extend_from_slice(&[0xDDu8; 256]);
        pkt_done.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt_done);
        let _ = soc.step_stock_bootloader(1000);
        fire_systick(&mut cpu, &mut soc);
        assert_eq!(soc.sram[0x35F0], 5, "KBHP live status must report 5 (Done)");
        assert_eq!(soc.sram[0x35F3] & 0x0C, 0x08, "KBHP live_flags must set VERIFY_OK (0x08) and clear FLASH_DIRTY on Done");
    }

    #[test]
    fn real_compiled_dfu_hook_tracks_uv_k1_0519_flashing_and_kbhp() {
        let hook_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/packages/sys/dfu/dfu_hook.bin");
        let Ok(hook_bin) = std::fs::read(&hook_path) else {
            return;
        };

        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        assert_eq!(soc.bl_profile, BootloaderProfile::UvK1Stock702);
        soc.force_boot_mode("bootloader");
        soc.lcd.display_on = true;

        // Stage DFU hook for UV-K1 (FLAG_K10PRO = 0, PA6 LCD_A0, 0x0800_2800 app base)
        soc.sram[0x3400..0x3404].copy_from_slice(&0x2000_2C00u32.to_le_bytes());
        soc.sram[0x3404..0x3408].copy_from_slice(&0x0800_0105u32.to_le_bytes());
        soc.sram[0x343C..0x3440].copy_from_slice(&0x2000_3601u32.to_le_bytes());
        soc.sram[0x35C0..0x35C4].copy_from_slice(&0x5048_424Bu32.to_le_bytes());
        soc.sram[0x35CC..0x35D0].copy_from_slice(&0x5153_0101u32.to_le_bytes()); // UV-K1
        soc.sram[0x35E8..0x35EC].copy_from_slice(&0x0800_2800u32.to_le_bytes());
        let flags: u32 = 0x01 | 0x10 | 0x80; // FLAG_STOCK_K1 | FLAG_ARROW_VIS | FLAG_KBHP_VALID
        soc.sram[0x34C0..0x34C4].copy_from_slice(&flags.to_le_bytes());
        soc.sram[0x34CC..0x34D0].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        soc.sram[0x34D4..0x34D8].copy_from_slice(&0x2000_35C0u32.to_le_bytes());
        soc.sram[0x34DC..0x34E0].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        soc.sram[0x34E4..0x34E8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        soc.sram[0x3600..0x3600 + hook_bin.len()].copy_from_slice(&hook_bin);

        soc.rcc_apb2enr |= 1 << 12; // SPI1EN
        soc.gpio[1].odr |= 1 << 2;  // PB2 CS=HI
        let mut cpu = crate::cpu::CortexM0Plus::new(&mut soc);
        soc.scb_vtor = 0x2000_3400;
        cpu.msp = 0x2000_2C00;
        cpu.pc = 0x0800_0104;
        cpu.primask = 0;

        // Flash UV-K1 page 2 of 8 via 0x0519
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0x19, 0x05, 0x0C, 0x01];
        pkt.extend_from_slice(&0x5566_7788u32.to_le_bytes());
        pkt.extend_from_slice(&2u16.to_le_bytes()); // page 2 (3rd page)
        pkt.extend_from_slice(&8u16.to_le_bytes()); // total 8
        pkt.extend_from_slice(&0u32.to_le_bytes());
        pkt.extend_from_slice(&[0xBBu8; 256]);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));

        // Fire SysTick -> UV-K1 hook renders Page-4 bar via PA6 A0 and updates KBHP telemetry
        soc.systick_pending = true;
        cpu.halted_wfi = false;
        for _ in 0..80_000 {
            cpu.step(&mut soc, true);
            if (cpu.xpsr & 0x3F) == 0 && cpu.halted_wfi {
                break;
            }
        }
        assert_eq!(cpu.hardfault_count, 0);
        assert_eq!(soc.lcd.gram[4 * 128 + 12], 0x78, "UV-K1 hook must render Page-4 progress bar via PA6 A0");
        assert_eq!(soc.sram[0x35F0], 4, "UV-K1 KBHP status = Flashing");
        assert_eq!(soc.sram[0x35F1], 0, "UV-K1 KBHP live_err = 0");
        assert_ne!(soc.sram[0x35F3] & 0x04, 0, "UV-K1 KBHP live_flags must set FLASH_DIRTY (0x04)");
        assert_eq!(u16::from_le_bytes([soc.sram[0x35F4], soc.sram[0x35F5]]), 3, "UV-K1 KBHP flashed_pages = 3");
        assert_eq!(u16::from_le_bytes([soc.sram[0x35F6], soc.sram[0x35F7]]), 8, "UV-K1 KBHP total_pages = 8");
        assert!(soc.dfu_telemetry_json().contains("\"bl_profile\":\"uv-k1-7.02\""));
    }
}
