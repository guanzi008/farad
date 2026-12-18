//! Platform-Agnostic Coprocessor Abstraction Traits & Declarative Classes for Farad.
//!
//! Models auxiliary MCUs, wireless SoCs, DSPs, and external serial/SPI smart modules
//! (e.g., `PHY6235SC` RISC-V BLE 5.4 / 2.4 GHz on UV-K10 Pro, external K-plug Bluetooth/TNC
//! dongles on UV-K1/K5, or future ESP32-C3/C6, nRF52, CH582, SX1262 LoRa, or voice-DSP chips)
//! as thin, capability-declared hardware peripherals — never as a second full OS.
//!
//! # Zero Internal-Flash Overhead Architecture
//! The resident microkernel only provides the minimal bus transport (`CoprocLink`).
//! All rich UIs, pairing PIN dialogs, 2.4 GHz scanners, HID remotes, and OTA wizards live
//! in hot-loadable `.mod` daemons and `.krx` userland apps on external SPI NOR Flash.
//! Boards without a coprocessor bind [`NoCoproc`] (a Zero-Sized Type, `0 B` Flash/SRAM).

/// Bitmask of 16 orthogonal functional classes a coprocessor may expose.
///
/// Mirrors `board.toml`'s `[[coproc]].hw_classes` and `stock_classes` lists so `.krx` apps
/// and `.mod` daemons discover capabilities dynamically — and distinguish between what the
/// **silicon can do** (`hw_classes`) vs. what the **currently loaded firmware** provides
/// (`stock_classes` vs. modded `Farad-Coproc` runtime capabilities).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct CoprocClass(pub u32);

impl CoprocClass {
    pub const NONE: Self = Self(0);
    /// Bidirectional byte-stream / packet bearer (BLE NUS/GATT, SPP, Wi-Fi TCP, serial bridge).
    pub const TRANSPORT: Self = Self(1 << 0);
    /// Raw 2.4 GHz ISM packet radio (GFSK mesh, BLE adv/scan observer, 1 dB RSSI sweep).
    pub const RADIO_2G4: Self = Self(1 << 1);
    /// Auxiliary sub-GHz RF coprocessor (LoRa SX1262/SX1278, RNode/Meshtastic, FSK/OOK).
    pub const RADIO_SUBGHZ: Self = Self(1 << 2);
    /// Host/Central peripheral hub (wireless BLE PTT fobs, external sensors, radio auto-discovery).
    pub const PERIPH_HUB: Self = Self(1 << 3);
    /// Wireless HID gadget (radio keypad as Bluetooth keyboard, media, camera shutter, or PTT keyer).
    pub const HID_GADGET: Self = Self(1 << 4);
    /// Voice/baseband audio streaming & codec offload (ULAW/ADPCM/Codec2/M17/AMBE, HFP/SCO).
    pub const AUDIO_DSP: Self = Self(1 << 5);
    /// Hardware cryptography offload (AES-128/256, SHA, ECC, TRNG, bonded key vault).
    pub const CRYPTO: Self = Self(1 << 6);
    /// General compute & loadable tiny coprocessor applets (packet filters, beacons, TNC framing).
    pub const COMPUTE: Self = Self(1 << 7);
    /// IP networking stack offload (Wi-Fi/Thread/6LoWPAN, APRS-IS, M17/DMR reflector, NTP).
    pub const NETWORK_IP: Self = Self(1 << 8);
    /// Auxiliary GNSS positioning, 1 PPS timing, geofencing, or autonomous APRS beaconing.
    pub const GNSS_TIMING: Self = Self(1 << 9);
    /// Auxiliary sensor & I/O bridge (ADC, PWM, IMU/man-down, barometer, external relays).
    pub const SENSOR_IO: Self = Self(1 << 10);
    /// Low-power autonomous mailbox / packet spooler while main MCU sleeps in STOP mode.
    pub const SPOOL: Self = Self(1 << 11);
    /// Native pairing & link security (BLE SMP 6-digit passkey, numeric comparison, OOB, bonding).
    pub const SECURITY_PAIR: Self = Self(1 << 12);
    /// Field update & recovery (BLE OTA hold, UART/SPI bootloader flash, golden rollback).
    pub const DFU: Self = Self(1 << 13);
    /// Compatibility shim for unmodified OEM/legacy modules (stock K10 `0xFF12`, K-plug SPP/TNC).
    pub const BRIDGE_LEGACY: Self = Self(1 << 14);
    /// Smart power management (wake-on-BLE, wake-on-RF, coulomb counting, sleep orchestration).
    pub const POWER_PMU: Self = Self(1 << 15);

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[inline(always)]
    pub const fn missing_from(self, active: Self) -> Self {
        Self(self.0 & !active.0)
    }

    #[inline(always)]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Firmware provenance tier running on a coprocessor.
///
/// Lets `.krx` apps distinguish an unmodified factory module from modded `Farad-Coproc`
/// or third-party homebrew firmware so UIs can cleanly explain upgradeable capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocTier {
    /// No coprocessor detected or powered off.
    Absent = 0,
    /// Unmodified factory OEM firmware (e.g. stock Quansheng `PHY6235SC` `0xFF12` bridge).
    StockOem = 1,
    /// Open-source `Farad-Coproc` (`CPRC`) runtime unlocking full `hw_classes`.
    FaradModded = 2,
    /// Community / custom homebrew coprocessor firmware exposing a subset of `CPRC`.
    Homebrew = 3,
}

/// Coprocessor CPU instruction-set family (for `.kfw` target matching & DFU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocIsa {
    Unknown = 0,
    Rv32Imac = 1,
    Rv32Imacb = 2,
    ArmV6M = 3,
    ArmV7EM = 4,
    Xtensa = 5,
    /// Fixed-function / non-programmable external module (e.g. legacy SPP dongle, KISS TNC).
    FixedFunction = 6,
}

/// Physical interconnect between the host MCU and the coprocessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocBusKind {
    None = 0,
    Uart = 1,
    Spi = 2,
    I2c = 3,
    Sdio = 4,
    /// External pluggable accessory port (e.g. Kenwood K-plug serial or USB-C accessory).
    ExternalPort = 5,
}

/// Native wire protocol spoken by a coprocessor (declared in `board.toml`).
///
/// Native Farad coprocessors reuse **RigWire (`CH_COPROC = 0x05`)** for **0 B** extra
/// framer/CRC overhead on the host MCU. Legacy/stock/third-party modules (`StockOem`,
/// `Nmea`, `Kiss`, `At`, `Raw`) are translated inside 0-internal-Flash `.mod` daemons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocProtocol {
    /// Standard Farad RigWire (`WireHeader` 8 B + `CH_COPROC = 0x05`; 0 B extra MCU framer).
    RigWire = 0,
    /// Unmodified vendor OEM framing (e.g. stock UV-K10 Pro `AB CD ... DC BA` BLE bridge).
    StockOem = 1,
    /// NMEA-0183 / UBX / CASIC GNSS sentence stream.
    Nmea = 2,
    /// Amateur radio KISS TNC framing (AX.25 / APRS / LoRa RNode).
    Kiss = 3,
    /// Hayes AT command modem (legacy BT SPP, LTE/NB-IoT, Wi-Fi AT).
    At = 4,
    /// Raw register/byte stream (SPI DSP, FPGA, custom homebrew).
    Raw = 5,
}

/// 32-byte ($2^5$) `const`-constructible declarative coprocessor descriptor.
///
/// Generated from or kept in lockstep with `board.toml` `[[coproc]]` entries.
/// Explicitly separates `hw_classes` (silicon + PCB capability) from `stock_classes`
/// (factory OEM firmware capability) so userland `.krx` apps know whether a missing feature
/// is absent in hardware or unlockable by flashing `Farad-Coproc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CoprocDescriptor {
    /// FourCC hardware identifier (e.g. `b"P623"` for `PHY6235SC`, `b"SX62"` for LoRa, `b"NONE"`).
    pub chip_id: [u8; 4],
    /// Classes physically supported by the silicon + PCB wiring (`CoprocClass` bitmask).
    pub hw_classes: u32,
    /// Classes exposed by the unmodified factory OEM firmware (`CoprocClass` bitmask).
    pub stock_classes: u32,
    /// Boot / fallback bus speed in bps (e.g. `115_200` or `9_600` for GNSS).
    pub baud_boot: u32,
    /// Negotiated high-speed bus rate in bps when running `Farad-Coproc` (e.g. `921_600`).
    pub baud_fast: u32,
    /// Coprocessor internal Flash capacity in KiB (`0` if OTP/ROM-only or fixed-function).
    pub flash_kb: u16,
    /// Coprocessor SRAM capacity in KiB.
    pub sram_kb: u16,
    /// Instruction-set family (`CoprocIsa as u8`).
    pub isa: u8,
    /// Physical bus type (`CoprocBusKind as u8`).
    pub bus: u8,
    /// Coprocessor slot index (`0..3`).
    pub slot: u8,
    /// Hardware flags (power-gate, hi-Z on off, stock wireless OTA, hotpluggable).
    pub hw_flags: u8,
    /// Preferred wire protocol (`CoprocProtocol as u8`; `RigWire` = 0 B extra MCU framer).
    pub protocol: u8,
    /// Reserved for future expansion (always zeroed).
    pub reserved: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<CoprocDescriptor>() == 32);

impl CoprocDescriptor {
    pub const HW_FLAG_POWER_GATE: u8 = 1 << 0;
    pub const HW_FLAG_HIZ_ON_OFF: u8 = 1 << 1;
    pub const HW_FLAG_STOCK_WIRELESS_OTA: u8 = 1 << 2;
    pub const HW_FLAG_HOTPLUGGABLE: u8 = 1 << 3;

    pub const NONE: Self = Self {
        chip_id: *b"NONE",
        hw_classes: 0,
        stock_classes: 0,
        baud_boot: 0,
        baud_fast: 0,
        flash_kb: 0,
        sram_kb: 0,
        isa: CoprocIsa::Unknown as u8,
        bus: CoprocBusKind::None as u8,
        slot: 0,
        hw_flags: 0,
        protocol: CoprocProtocol::RigWire as u8,
        reserved: [0; 3],
    };

    #[inline(always)]
    pub const fn hw_classes(&self) -> CoprocClass {
        CoprocClass(self.hw_classes)
    }

    #[inline(always)]
    pub const fn stock_classes(&self) -> CoprocClass {
        CoprocClass(self.stock_classes)
    }

    /// Classes that exist in silicon/PCB but require modded `Farad-Coproc` firmware to unlock.
    #[inline(always)]
    pub const fn unlockable_classes(&self) -> CoprocClass {
        CoprocClass(self.hw_classes & !self.stock_classes)
    }

    #[inline(always)]
    pub const fn is_present(&self) -> bool {
        self.bus != CoprocBusKind::None as u8
    }
}

/// Low-level hardware transport contract implemented by a board's BSP.
///
/// Enforces board-specific electrical invariants (such as switching `USART3` TX/RX to hi-Z
/// before cutting `BK4829 GPIO5` / `Q800` `BT_3V` on UV-K10 Pro) so the kernel and `.mod`
/// daemons stay 100% chip-agnostic.
pub trait CoprocLink {
    /// Static hardware metadata for this coprocessor slot.
    const DESC: CoprocDescriptor;

    /// Power the coprocessor rail on or off with safe pin hygiene.
    fn set_power(&mut self, on: bool);

    /// Change the host-side bus clock / baud rate (e.g. `115_200` -> `921_600`).
    fn set_baud(&mut self, baud: u32);

    /// Non-blocking write of raw bytes to the coprocessor bus. Returns bytes accepted.
    fn write(&mut self, data: &[u8]) -> usize;

    /// Non-blocking read of one byte from the coprocessor RX ring.
    fn try_read_byte(&mut self) -> Option<u8>;
}

/// Optional facet: raw 2.4 GHz GFSK packet radio & spectrum sweep (`CoprocClass::RADIO_2G4`).
pub trait CoprocRadio2g4 {
    fn configure_2g4(&mut self, freq_mhz: u16, rate_kbps: u16, tx_dbm: i8) -> Result<(), ()>;
    fn tx_packet_2g4(&mut self, payload: &[u8], encrypted: bool) -> Result<(), ()>;
    fn start_rssi_sweep(&mut self, start_mhz: u16, end_mhz: u16) -> Result<(), ()>;
}

/// Optional facet: BLE Central & HID peripheral hub (`CoprocClass::PERIPH_HUB` / `HID_GADGET`).
pub trait CoprocPeriphHub {
    fn set_scan(&mut self, enable: bool) -> Result<(), ()>;
    fn connect_peer(&mut self, mac: &[u8; 6]) -> Result<(), ()>;
    fn send_hid_report(&mut self, report: &[u8]) -> Result<(), ()>;
}

/// Zero-Sized Type coprocessor for boards without an onboard auxiliary chip
/// (`UV-K1`, `UV-K5v3`, `DP32G030`). Costs `0 B` of Flash and `0 B` of SRAM.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCoproc;

const _: () = assert!(core::mem::size_of::<NoCoproc>() == 0);

impl CoprocLink for NoCoproc {
    const DESC: CoprocDescriptor = CoprocDescriptor::NONE;

    #[inline(always)]
    fn set_power(&mut self, _on: bool) {}

    #[inline(always)]
    fn set_baud(&mut self, _baud: u32) {}

    #[inline(always)]
    fn write(&mut self, _data: &[u8]) -> usize {
        0
    }

    #[inline(always)]
    fn try_read_byte(&mut self) -> Option<u8> {
        None
    }
}
