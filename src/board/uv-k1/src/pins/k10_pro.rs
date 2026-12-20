//! Pinout and hardware descriptors for the Quansheng UV-K10 Pro (`PY32F071C1` LQFP48).
//!
//! Verified against `inspo/k10pro/UVK10PRO_SCH.pdf` and `K10PRO_ENG_v8.02.16_publish.bin`.

use py32_hal::gpio::Pin;
use py32_pac::gpio;

// ── Target Feature Descriptor ───────────────────────────────────────────────
pub const HAS_FLASHLIGHT: bool = false;
pub const HAS_RGB_BACKLIGHT: bool = true;
pub const HAS_COPROC: bool = true;
pub const HAS_GNSS: bool = true;
/// On-board RISC-V Bluetooth (BLE/GATT) coprocessor wired over UART.
pub const HAS_BLUETOOTH: bool = true;
pub const HAS_EXTRA_KEY_ROW: bool = true;
/// External `32.768 kHz` LSE crystal (`X400`) + VBAT backup domain retained across power-off.
pub const HAS_VBAT_RTC: bool = true;

/// Ordered external SPI flash locations probed for factory calibration during first-boot format.
/// Native UV-K10 Pro 8.0x factory calibration lives at `0x020000` (512 B); `0x010000` is a fallback
/// for pre-migrated canonical blocks.
pub const FACTORY_CALIB_SLOTS: &[calib::FactoryCalibSlot] = &[
    calib::FactoryCalibSlot {
        flash_addr: 0x02_0000,
        format: calib::FactoryCalibFormat::QuanshengK10Pro,
    },
    calib::FactoryCalibSlot {
        flash_addr: 0x01_0000,
        format: calib::FactoryCalibFormat::QuanshengK1,
    },
];

// ── LCD (ST7565 via HW SPI1) ────────────────────────────────────────────────
pub const LCD_A0: Pin = Pin::new(gpio::GPIOF_BASE, 2);
pub const LCD_CS: Pin = Pin::new(gpio::GPIOB_BASE, 2);

// ── BK4829 RF Transceiver (bit-bang SPI) ────────────────────────────────────
pub const BK_SCL: Pin = Pin::new(gpio::GPIOF_BASE, 5);
pub const BK_SDA: Pin = Pin::new(gpio::GPIOF_BASE, 6);
pub const BK_CSN: Pin = Pin::new(gpio::GPIOF_BASE, 9);

/// BK4829 general-purpose output controlling `PHY6235SC` power gate (`Q800`).
pub const BK_GPIO_BT_EN: u8 = 5;
/// BK4829 general-purpose output controlling `ATGM336H` LDO (`XC6204B332`) and `BL1551B` UART1 mux.
pub const BK_GPIO_GPS_EN: u8 = 6;

// ── Keyboard Matrix (4x5 + Side + PTT) ──────────────────────────────────────
// Note: `KEY_OUT4` shares `PA14` (`SWCLK`); SWD debug builds preserve SWD pins.
pub const KB_COLS: [Pin; 4] = [
    Pin::new(gpio::GPIOF_BASE, 8),
    Pin::new(gpio::GPIOB_BASE, 4),
    Pin::new(gpio::GPIOB_BASE, 3),
    Pin::new(gpio::GPIOA_BASE, 14),
];
pub const KB_ROWS: [Pin; 4] = [
    Pin::new(gpio::GPIOB_BASE, 15),
    Pin::new(gpio::GPIOB_BASE, 14),
    Pin::new(gpio::GPIOB_BASE, 13),
    Pin::new(gpio::GPIOB_BASE, 12),
];
pub const KB_ROW5: Option<Pin> = Some(Pin::new(gpio::GPIOA_BASE, 8));

// ── Misc I/O ────────────────────────────────────────────────────────────────
pub const PTT: Pin = Pin::new(gpio::GPIOC_BASE, 13);
/// Rotary power-switch sense input (`PB7`, active-high with pull-down).
/// Must remain configured as pull-down input so foreground loops can detect power-off
/// and reset into the resident bootloader (`8.01.10`) for PTT DFU recovery.
pub const POWER_SENSE: Pin = Pin::new(gpio::GPIOB_BASE, 7);
pub const AUDIO_PA: Pin = Pin::new(gpio::GPIOA_BASE, 6);
pub const VOICE_DAC: Pin = Pin::new(gpio::GPIOA_BASE, 4);
pub const FLASH_CS: Pin = Pin::new(gpio::GPIOA_BASE, 3);
pub const FLASHLIGHT: Pin = Pin::none();

// ── RGB LCD & Keypad Backlight ──────────────────────────────────────────────
// LCD_RLED = PB6 (AF11 TIM1_CH3), LCD_GLED = PA15 (AF2 TIM2_CH1), LCD_BLED = PB5 (AF1 TIM3_CH2)
pub const LCD_RLED: Pin = Pin::new(gpio::GPIOB_BASE, 6);
pub const LCD_GLED: Pin = Pin::new(gpio::GPIOA_BASE, 15);
pub const LCD_BLED: Pin = Pin::new(gpio::GPIOB_BASE, 5);
/// Keypad backlight LED transistor (`Q29`) shared with `SWDIO` (`PA13`).
pub const KEY_LED: Pin = Pin::new(gpio::GPIOA_BASE, 13);

// ── Analog / Baseband ───────────────────────────────────────────────────────
pub const VBAT_ADC: Pin = Pin::new(gpio::GPIOB_BASE, 0);
pub const APRS_AF: Pin = Pin::new(gpio::GPIOB_BASE, 1);

// ── BK1080 Broadcast FM Radio & Shared I2C Bus ──────────────────────────────
pub const FM_SCL: Pin = Pin::new(gpio::GPIOB_BASE, 8);
pub const FM_SDA: Pin = Pin::new(gpio::GPIOB_BASE, 9);

// ── Coprocessor Link (`PHY6235SC` over `USART3` AF4) ────────────────────────
pub const BT_UART_TX: Pin = Pin::new(gpio::GPIOB_BASE, 10);
pub const BT_UART_RX: Pin = Pin::new(gpio::GPIOB_BASE, 11);

/// Initialize all GPIO pins for UV-K10 Pro.
pub fn init() {
    use py32_pac as pac;

    #[cfg(all(not(test), target_arch = "arm"))]
    unsafe {
        let ioprstr = (pac::rcc::RCC_BASE + 0x24) as *mut u32;
        ioprstr.write_volatile((1 << 1) | (1 << 2));
        ioprstr.write_volatile(0);
    }

    const CFG_IN_PU: u8 = 1 << 2;
    const CFG_IN_PD: u8 = 1 << 5;
    const CFG_OUT_L: u8 = pac::gpio::SPEED_LOW as u8;
    const CFG_OUT_L_HI: u8 = CFG_OUT_L | (1 << 4);
    const CFG_OUT_M_HI: u8 = (pac::gpio::SPEED_MEDIUM as u8) | (1 << 4);
    const CFG_OUT_H_HI: u8 = (pac::gpio::SPEED_HIGH as u8) | (1 << 4);
    const CFG_OUT_H_PU_HI: u8 = CFG_OUT_H_HI | (1 << 6);
    const CFG_OD_L_PU_HI: u8 = CFG_OUT_L | (1 << 3) | (1 << 4) | (1 << 6);

    static INIT_PINS: [(Pin, u8); 24] = [
        (KB_ROWS[0], CFG_IN_PU),
        (KB_ROWS[1], CFG_IN_PU),
        (KB_ROWS[2], CFG_IN_PU),
        (KB_ROWS[3], CFG_IN_PU),
        (PTT, CFG_IN_PU),
        (Pin::new(gpio::GPIOA_BASE, 8), CFG_IN_PU), // KB_ROW5
        (POWER_SENSE, CFG_IN_PD),
        (KB_COLS[0], CFG_OUT_H_HI),
        (KB_COLS[1], CFG_OUT_H_HI),
        (KB_COLS[2], CFG_OUT_H_HI),
        (AUDIO_PA, CFG_OUT_L),
        (LCD_RLED, CFG_OUT_L),
        (LCD_GLED, CFG_OUT_L),
        (LCD_BLED, CFG_OUT_L),
        // BK1080 / Si4732 (0x11) shared SW I2C: MUST stay SPEED_LOW + PULL_UP.
        (FM_SCL, CFG_OD_L_PU_HI),
        (FM_SDA, CFG_OD_L_PU_HI),
        // LCD_CS (PB2) and LCD_A0 (PF2): ODR=1 + PULL_UP + SPEED_HIGH.
        (LCD_A0, CFG_OUT_H_PU_HI),
        (LCD_CS, CFG_OUT_H_PU_HI),
        (FLASH_CS, CFG_OUT_L_HI),
        (BK_SDA, CFG_OUT_L_HI),
        (BK_CSN, CFG_OUT_L_HI),
        (BK_SCL, CFG_OUT_M_HI),
        (KB_COLS[3], CFG_OUT_H_HI),
        (KEY_LED, CFG_OUT_L),
    ];

    let count = if cfg!(feature = "swd_debug") {
        INIT_PINS.len() - 2
    } else {
        INIT_PINS.len()
    };
    for &(pin, cfg) in &INIT_PINS[..count] {
        if (cfg & (CFG_IN_PU | CFG_IN_PD)) != 0 {
            pin.configure_input(if (cfg & CFG_IN_PD) != 0 {
                pac::gpio::PULL_DOWN
            } else {
                pac::gpio::PULL_UP
            });
        } else {
            if (cfg & (1 << 4)) != 0 {
                pin.set_high();
            } else {
                pin.set_low();
            }
            if (cfg & (1 << 6)) != 0 {
                pin.set_pull(pac::gpio::PULL_UP);
            }
            let speed = (cfg & 0x03) as u32;
            if (cfg & (1 << 3)) != 0 {
                pin.configure_output_od(speed);
            } else {
                pin.configure_output(speed);
            }
        }
    }

    py32_hal::gpio::set_pins_analog(
        pac::gpio::GPIOA_BASE,
        pac::gpio::PIN_0 | pac::gpio::PIN_1 | pac::gpio::PIN_2 | pac::gpio::PIN_4,
    );
    py32_hal::gpio::set_pins_analog(pac::gpio::GPIOB_BASE, pac::gpio::PIN_0 | pac::gpio::PIN_1);
    // Park unused GPIOC (preserving PC13 PTT and PC14/PC15 32.768 kHz LSE crystal)
    // and unused GPIOF (preserving PF0/PF1 HSE crystal, PF2 LCD_A0, PF5/6/9 BK4829, PF8 KB_COL0).
    py32_hal::gpio::set_pins_analog(
        pac::gpio::GPIOC_BASE,
        pac::gpio::PIN_0
            | pac::gpio::PIN_1
            | pac::gpio::PIN_2
            | pac::gpio::PIN_3
            | pac::gpio::PIN_4
            | pac::gpio::PIN_5
            | pac::gpio::PIN_6
            | pac::gpio::PIN_7
            | pac::gpio::PIN_8
            | pac::gpio::PIN_9
            | pac::gpio::PIN_10
            | pac::gpio::PIN_11
            | pac::gpio::PIN_12,
    );
    py32_hal::gpio::set_pins_analog(
        pac::gpio::GPIOF_BASE,
        pac::gpio::PIN_3 | pac::gpio::PIN_4 | pac::gpio::PIN_7,
    );

    // Enable hardware GPIO glitch filters on slow mechanical inputs (PTT PC13, keypad rows
    // PB12..PB15 + PA8) to reject RF pickup during TX; never enable on PA11/PA12 (12 Mbps USB).
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        py32_hal::rcc::enable_syscfg();
        unsafe {
            let pa = pac::syscfg::SYSCFG_PAENS.read_volatile();
            pac::syscfg::SYSCFG_PAENS.write_volatile(pa | pac::gpio::PIN_8);
            let pb = pac::syscfg::SYSCFG_PBENS.read_volatile();
            pac::syscfg::SYSCFG_PBENS.write_volatile(
                pb | pac::gpio::PIN_12 | pac::gpio::PIN_13 | pac::gpio::PIN_14 | pac::gpio::PIN_15,
            );
            let pc = pac::syscfg::SYSCFG_PCENS.read_volatile();
            pac::syscfg::SYSCFG_PCENS.write_volatile(pc | pac::gpio::PIN_13);
        }
    }
}

/// On UV-K10 Pro, `PA14` drives `KEY_OUT4` and `PA13` drives `KEY_LED`, so disabling SWD configures
/// them as keypad outputs rather than placing `PA14` into Analog mode.
pub fn disable_swd() {
    #[cfg(not(feature = "swd_debug"))]
    {
        use py32_pac as pac;
        KB_COLS[3].configure_output(pac::gpio::SPEED_HIGH);
        KB_COLS[3].set_high();
        KEY_LED.configure_output(pac::gpio::SPEED_LOW);
        KEY_LED.set_low();
    }
}

const STOP_PORTS: [u32; 3] = [
    py32_pac::gpio::GPIOA_BASE,
    py32_pac::gpio::GPIOB_BASE,
    py32_pac::gpio::GPIOF_BASE,
];

/// Park active peripheral and matrix GPIO pins before entering `PWR Stop`.
pub fn park_for_stop(uart_rx_wake: bool) -> [u32; 6] {
    use py32_pac::gpio as g;

    let mut saved = [0u32; 6];
    for (idx, &base) in STOP_PORTS.iter().enumerate() {
        unsafe {
            saved[idx * 2] = ((base + g::MODER_OFFSET) as *const u32).read_volatile();
            saved[idx * 2 + 1] = ((base + g::PUPDR_OFFSET) as *const u32).read_volatile();
        }
    }

    AUDIO_PA.set_low();
    // Quench RGB hardware PWM channels before parking pins for STOP.
    unsafe {
        py32_pac::tim::TimerInstance(py32_pac::tim::TIM1_BASE)
            .ccr3()
            .write_volatile(0);
        py32_pac::tim::TimerInstance(py32_pac::tim::TIM2_BASE)
            .ccr1()
            .write_volatile(0);
        py32_pac::tim::TimerInstance(py32_pac::tim::TIM3_BASE)
            .ccr2()
            .write_volatile(0);
    }
    LCD_RLED.set_low();
    LCD_GLED.set_low();
    LCD_BLED.set_low();
    #[cfg(not(feature = "swd_debug"))]
    KEY_LED.set_low();
    FLASH_CS.set_high();
    LCD_CS.set_high();
    BK_CSN.set_high();

    let mut gpioa_analog =
        g::PIN_0 | g::PIN_1 | g::PIN_2 | g::PIN_5 | g::PIN_6 | g::PIN_7 | g::PIN_8 | g::PIN_9;
    if !uart_rx_wake {
        gpioa_analog |= g::PIN_10;
    } else {
        Pin::new(g::GPIOA_BASE, 10).configure_input(g::PULL_UP);
    }
    py32_hal::gpio::set_pins_analog(g::GPIOA_BASE, gpioa_analog);
    py32_hal::gpio::set_pins_analog(
        g::GPIOB_BASE,
        g::PIN_3
            | g::PIN_4
            | g::PIN_8
            | g::PIN_9
            | g::PIN_10
            | g::PIN_11
            | g::PIN_12
            | g::PIN_13
            | g::PIN_14,
    );
    py32_hal::gpio::set_pins_analog(g::GPIOF_BASE, g::PIN_5 | g::PIN_6 | g::PIN_8);

    // Arm Exit column + Row 0 (PB15 pull-up) for wake.
    #[cfg(not(feature = "swd_debug"))]
    {
        KB_COLS[3].configure_output(g::SPEED_LOW);
        KB_COLS[3].set_low();
    }
    KB_ROWS[0].configure_input(g::PULL_UP);

    saved
}

/// Checks whether `KeyCode::Exit` (`KB_COLS[3]` -> `KB_ROWS[0]`) is held while parked for STOP.
pub fn is_exit_held_parked() -> bool {
    use py32_pac::gpio as g;

    #[cfg(feature = "swd_debug")]
    return false;

    #[cfg(not(feature = "swd_debug"))]
    {
        KB_COLS[3].configure_output(g::SPEED_LOW);
        KB_COLS[3].set_low();
        cortex_m::asm::delay(160);
        if KB_ROWS[0].is_high() {
            return false;
        }
        KB_COLS[3].configure_input(g::PULL_NONE);
        cortex_m::asm::delay(800);
        let released_high = KB_ROWS[0].is_high();
        KB_COLS[3].configure_output(g::SPEED_LOW);
        KB_COLS[3].set_low();
        cortex_m::asm::delay(32);
        released_high
    }
}

/// Restore GPIO `MODER`/`PUPDR` registers and keypad idle outputs after waking from `PWR Stop`.
pub fn restore_from_stop(saved: &[u32; 6]) {
    use py32_pac::gpio as g;
    cortex_m::interrupt::free(|_| unsafe {
        for (idx, &base) in STOP_PORTS.iter().enumerate() {
            ((base + g::MODER_OFFSET) as *mut u32).write_volatile(saved[idx * 2]);
            ((base + g::PUPDR_OFFSET) as *mut u32).write_volatile(saved[idx * 2 + 1]);
        }
    });
    for (idx, &col) in KB_COLS.iter().enumerate() {
        #[cfg(feature = "swd_debug")]
        if idx == 3 {
            continue;
        }
        let _ = idx;
        col.set_high();
    }
}

/// UV-K10 Pro true soft-off STOP mode (`PB7` potentiometer switch does not cut VBAT).
///
/// Parks all GPIOs to zero-backfeed Analog No-Pull (keeping audio PA `PA6`, key LED `PA13`, and
/// RGB backlight `PA15`/`PB5`/`PB6` driven LOW, `PB7` as input pull-down, and **`PC14`/`PC15`
/// `32.768 kHz` LSE crystal untouched**), resets non-essential peripherals while preserving `RTC`
/// and `PWR`, and sleeps in `PWR_CR1_LPR | PWR_CR1_VOS_1V0` STOP via `EXTI7` rising-edge `WFE`.
/// Once `PB7` debounces HIGH for `7 x 10 ms`, resets cleanly through the `8.0x` stock bootloader.
#[cfg(all(target_arch = "arm", not(test)))]
#[inline(never)]
pub fn enter_k10pro_soft_off_stop() -> ! {
    use py32_pac::{gpio as g, rcc};

    cortex_m::interrupt::disable();

    unsafe {
        // Drive PA6 (audio PA), PA13 (key LED), PA15/PB5/PB6 (RGB backlight) LOW before parking.
        ((g::GPIOA_BASE + g::BSRR_OFFSET) as *mut u32)
            .write_volatile((g::PIN_6 | g::PIN_13 | g::PIN_15) << 16);
        ((g::GPIOB_BASE + g::BSRR_OFFSET) as *mut u32)
            .write_volatile((g::PIN_5 | g::PIN_6) << 16);

        // Hold non-essential peripherals in reset while keeping RTC, PWR, SYSCFG, and DBG alive.
        let keep_apb1 = rcc::APB1ENR_RTCAPB | rcc::APB1ENR_PWR;
        let keep_apb2 = rcc::APB2ENR_SYSCFG | (1 << 27); // SYSCFGEN | DBGEN
        rcc::RCC_AHBRSTR.write_volatile(rcc::AHBENR_DMA1);
        rcc::RCC_APBRSTR1.write_volatile(!keep_apb1);
        rcc::RCC_APBRSTR2.write_volatile(!keep_apb2);

        // Zero-backfeed GPIO parking: Analog No-Pull everywhere except PA6/PA13/PA15/PB5/PB6
        // outputs driven LOW, PB7 pull-down switch input, and PC14/PC15 (LSE crystal) untouched.
        const fn out_clear(pin: u32) -> u32 {
            2u32 << (pin * 2) // 0b11 (analog) & ~0b10 -> 0b01 (output)
        }
        ((g::GPIOA_BASE + g::PUPDR_OFFSET) as *mut u32).write_volatile(0);
        ((g::GPIOA_BASE + g::MODER_OFFSET) as *mut u32)
            .write_volatile(0xFFFF_FFFFu32 & !(out_clear(6) | out_clear(13) | out_clear(15)));
        ((g::GPIOB_BASE + g::PUPDR_OFFSET) as *mut u32)
            .write_volatile((g::PULL_DOWN as u32) << (7 * 2));
        ((g::GPIOB_BASE + g::MODER_OFFSET) as *mut u32)
            .write_volatile(0xFFFF_FFFFu32 & !(out_clear(5) | out_clear(6) | (3u32 << (7 * 2))));
        // Park PC13 (PTT) analog no-pull; leave PC14/PC15 (32.768 kHz LSE) untouched.
        let gpioc_pupdr = (g::GPIOC_BASE + g::PUPDR_OFFSET) as *mut u32;
        let gpioc_moder = (g::GPIOC_BASE + g::MODER_OFFSET) as *mut u32;
        gpioc_pupdr.write_volatile(gpioc_pupdr.read_volatile() & !(3u32 << (13 * 2)));
        gpioc_moder.write_volatile(gpioc_moder.read_volatile() | (3u32 << (13 * 2)));
        ((g::GPIOF_BASE + g::PUPDR_OFFSET) as *mut u32).write_volatile(0);
        ((g::GPIOF_BASE + g::MODER_OFFSET) as *mut u32).write_volatile(0xFFFF_FFFFu32);
    }

    py32_hal::rcc::enable_pwr();
    py32_hal::rcc::enable_syscfg();
    py32_hal::exti::select_port(7, py32_hal::exti::Port::GpioB);
    py32_hal::exti::enable_event_line(7, py32_hal::exti::TriggerEdge::Rising);

    loop {
        let mut on = 0u8;
        while on < 7 && POWER_SENSE.is_high() {
            on += 1;
            // Pure CPU loop (~10 ms on post-STOP HSI) so TIM2/SysTick stay held in reset.
            cortex_m::asm::delay(80_000);
        }
        if on == 7 {
            cortex_m::peripheral::SCB::sys_reset();
        }
        py32_hal::exti::clear_pending(7);
        if POWER_SENSE.is_high() {
            continue;
        }
        py32_hal::pwr::enter_stop_wfe();
    }
}
