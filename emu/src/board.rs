//! UV-K1 / UV-K5v3 board-level peripheral models:
//! - ST7565 128×64 monochrome/dithered SPI LCD controller
//! - Model-specific SPI NOR Flash with optional persistent file backing
//! - BK4829 / BK4819 3-wire RF transceiver register & telemetry model
//! - 5×4 Keypad Matrix + dedicated PTT pin

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const SECTOR_SIZE: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NorChip {
    Py25q16,
    K10Pro32Mbit,
}

impl NorChip {
    fn jedec(self) -> [u8; 3] {
        match self {
            Self::Py25q16 => [0x85, 0x20, 0x15],
            Self::K10Pro32Mbit => [0x68, 0x40, 0x16],
        }
    }
}

/// RLE-compressed factory radio calibration (512 B) placed at SPI flash `0x010000` in `Normal` mode.
const DEFAULT_CALIB_RLE: [u8; 310] = [
    0x0A, 0x53, 0x55, 0x57, 0x59, 0x5B, 0x5D, 0x5F, 0x62, 0x65, 0xFF, 0x06, 0x05, 0x50, 0x52, 0x54,
    0x56, 0x58, 0x5A, 0x5C, 0x5F, 0x62, 0xFF, 0x06, 0x5A, 0x2D, 0x29, 0x26, 0x23, 0x20, 0x1D, 0x1A,
    0x17, 0x14, 0xFF, 0x06, 0x64, 0x30, 0x2D, 0x29, 0x26, 0x23, 0x20, 0x1D, 0x1A, 0x17, 0xFF, 0x06,
    0x5A, 0x14, 0x11, 0x0E, 0x0B, 0x08, 0x03, 0x02, 0x02, 0x02, 0xFF, 0x06, 0x64, 0x11, 0x0E, 0x0B,
    0x08, 0x05, 0x05, 0x04, 0x04, 0x04, 0xFF, 0x06, 0x32, 0x58, 0x5B, 0x5E, 0x60, 0x63, 0x65, 0x67,
    0x69, 0x6B, 0xFF, 0x06, 0x28, 0x55, 0x58, 0x5B, 0x5D, 0x60, 0x62, 0x64, 0x66, 0x68, 0xFF, 0x06,
    0x41, 0x32, 0x2D, 0x28, 0x24, 0x21, 0x1E, 0x1A, 0x17, 0x16, 0xFF, 0x06, 0x46, 0x37, 0x32, 0x2D,
    0x28, 0x25, 0x22, 0x1E, 0x1B, 0x19, 0xFF, 0x06, 0x5A, 0x19, 0x0F, 0x0A, 0x09, 0x08, 0x07, 0x06,
    0x05, 0x04, 0xFF, 0x06, 0x64, 0x1E, 0x14, 0x0F, 0x0D, 0x0C, 0x0B, 0x0A, 0x09, 0x08, 0xFF, 0x06,
    0x6E, 0x00, 0x78, 0x00, 0x82, 0x00, 0x8C, 0x00, 0xB4, 0x00, 0xBE, 0x00, 0xC8, 0x00, 0xD2, 0x00,
    0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x32, 0x32, 0x32, 0x64, 0x64,
    0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x4B, 0x4B, 0x4B, 0x78, 0x78, 0x78, 0xA0, 0xA0, 0xA0, 0xFF,
    0x07, 0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x8C, 0x8C, 0x8C, 0xFF, 0x07, 0x5A, 0x5A, 0x5A, 0x64,
    0x64, 0x64, 0xA0, 0xA0, 0xA0, 0xFF, 0x07, 0x4B, 0x4B, 0x4B, 0x78, 0x78, 0x78, 0xA0, 0xA0, 0xA0,
    0xFF, 0x07, 0x32, 0x32, 0x32, 0x64, 0x64, 0x64, 0x94, 0x8C, 0x8C, 0xFF, 0x07, 0x9E, 0x05, 0x02,
    0x08, 0x5A, 0x08, 0xB3, 0x08, 0x0A, 0x09, 0x28, 0x0A, 0xFF, 0x04, 0x1E, 0x00, 0x32, 0x00, 0x46,
    0x00, 0x5A, 0x00, 0x6E, 0x00, 0x82, 0x00, 0x96, 0x00, 0xAA, 0x00, 0xC8, 0x00, 0xE6, 0x00, 0xFF,
    0x04, 0x14, 0x00, 0x28, 0x00, 0x3C, 0x00, 0x50, 0x00, 0x64, 0x00, 0x78, 0x00, 0x8C, 0x00, 0xA0,
    0x00, 0xBE, 0x00, 0xDC, 0x00, 0xFF, 0x04, 0x08, 0x0E, 0x13, 0x18, 0x1E, 0xFF, 0x03, 0x04, 0x00,
    0x46, 0x00, 0x50, 0x00, 0x37, 0x0E,
];

pub fn expand_default_calibration() -> [u8; 512] {
    let mut dst = [0xFFu8; 512];
    let mut i = 0;
    let mut o = 0;
    while i < DEFAULT_CALIB_RLE.len() {
        let b = DEFAULT_CALIB_RLE[i];
        i += 1;
        if b == 0xFF {
            o += DEFAULT_CALIB_RLE[i] as usize;
            i += 1;
        } else {
            dst[o] = b;
            o += 1;
        }
    }
    dst
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlashInitMode {
    /// Load from disk (or create blank + factory calib at `0x010000`).
    Normal,
    /// Brand-new blank erased SPI flash (`0xFF`), with factory calib at `0x010000`.
    BlankWithCalib,
    /// Completely blank erased SPI flash (`0xFF` everywhere, no factory calib).
    BlankNoCalib,
    /// Corrupted non-blank superblocks at `0x0000` / `0x1000` (with factory calib at `0x010000`).
    Corrupt,
}

#[derive(Clone)]
pub struct St7565Panel {
    pub gram: [u8; 1024],
    pub display_on: bool,
    pub inverted: bool,
    pub all_points_on: bool,
    pub contrast: u8,
    pub start_line: u8,
    page: u8,
    col: u8,
    awaiting_ev: bool,
    pub frame_seq: u64,
}

impl St7565Panel {
    pub fn new() -> Self {
        Self {
            gram: [0u8; 1024],
            display_on: false,
            inverted: false,
            all_points_on: false,
            contrast: 31,
            start_line: 0,
            page: 0,
            col: 0,
            awaiting_ev: false,
            frame_seq: 0,
        }
    }

    pub fn reset(&mut self) {
        self.display_on = false;
        self.inverted = false;
        self.all_points_on = false;
        self.contrast = 31;
        self.start_line = 0;
        self.page = 0;
        self.col = 0;
        self.awaiting_ev = false;
    }

    pub fn spi_byte(&mut self, dc_high: bool, byte: u8) {
        if !dc_high {
            if self.awaiting_ev {
                self.contrast = byte & 0x3F;
                self.awaiting_ev = false;
                return;
            }
            match byte {
                0x81 => self.awaiting_ev = true,
                0xAE => self.display_on = false,
                0xAF => self.display_on = true,
                0xA4 => self.all_points_on = false,
                0xA5 => self.all_points_on = true,
                0xA6 => self.inverted = false,
                0xA7 => self.inverted = true,
                0xE2 => self.reset(),
                0x40..=0x7F => self.start_line = byte & 0x3F,
                0xB0..=0xB7 => self.page = byte & 0x07,
                0x00..=0x0F => self.col = (self.col & 0xF0) | (byte & 0x0F),
                0x10..=0x1F => self.col = (self.col & 0x0F) | ((byte & 0x0F) << 4),
                _ => {}
            }
        } else {
            self.awaiting_ev = false;
            // UV-K1 / UV-K5v3 ST7565 panel shifts columns by COL_OFFSET = 4
            let panel_col = self.col.wrapping_sub(4);
            if (panel_col as usize) < 128 && (self.page as usize) < 8 {
                let idx = (self.page as usize) * 128 + (panel_col as usize);
                if self.gram[idx] != byte {
                    self.gram[idx] = byte;
                    self.frame_seq = self.frame_seq.wrapping_add(1);
                }
            }
            self.col = self.col.wrapping_add(1);
        }
    }

    pub fn visible_framebuffer(&self) -> [u8; 1024] {
        if !self.display_on {
            return [0u8; 1024];
        }
        if self.all_points_on {
            return [0xFFu8; 1024];
        }
        self.gram
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlashSpiState {
    Idle,
    CmdJEDEC(u8),
    CmdStatus,
    Addr { cmd: u8, step: u8, addr: u32 },
    Reading { addr: u32 },
    Programming { addr: u32 },
}

pub struct SpiNorFlash {
    pub data: Vec<u8>,
    chip: NorChip,
    backing_path: Option<PathBuf>,
    ephemeral: bool,
    pub dirty: bool,
    /// Cumulative 4 KB/32 KB/64 KB/chip erase count for wear-leveling tests.
    pub erases: u64,
    /// Cumulative bytes programmed via SPI `0x02` for write-amplification tests.
    pub program_bytes: u64,
    /// Deterministic power-cut fault injector: drops writes/erases once remaining ops hit `0`.
    pub power_cut_after_writes: Option<u32>,
    pub power_cut_triggered: bool,
    wel: bool,
    power_down: bool,
    cs_low: bool,
    state: FlashSpiState,
}

impl SpiNorFlash {
    pub fn new(chip: NorChip, backing: Option<&Path>, ephemeral: bool, mode: FlashInitMode) -> io::Result<Self> {
        let mut data = vec![0xFFu8; 1 << chip.jedec()[2]];
        match mode {
            FlashInitMode::Normal => {
                if let Some(p) = backing
                    && p.is_file()
                {
                    let raw = fs::read(p)?;
                    let copy_len = raw.len().min(data.len());
                    data[..copy_len].copy_from_slice(&raw[..copy_len]);
                } else {
                    let cal = expand_default_calibration();
                    data[0x010000..0x010200].copy_from_slice(&cal);
                    if !ephemeral && let Some(p) = backing {
                        if let Some(parent) = p.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(p, &data)?;
                    }
                }
            }
            FlashInitMode::BlankWithCalib => {
                let cal = expand_default_calibration();
                data[0x010000..0x010200].copy_from_slice(&cal);
            }
            FlashInitMode::BlankNoCalib => {}
            FlashInitMode::Corrupt => {
                // Non-0xFF garbage in LittleFS superblock pair (0x0000 and 0x1000) + valid factory calib at 0x010000
                for off in [0usize, 0x1000usize] {
                    for i in 0..256 {
                        data[off + i] = ((i as u8).wrapping_mul(37)) ^ 0xA5;
                    }
                }
                let cal = expand_default_calibration();
                data[0x010000..0x010200].copy_from_slice(&cal);
            }
        }

        Ok(Self {
            data,
            chip,
            backing_path: if ephemeral {
                None
            } else {
                backing.map(Path::to_path_buf)
            },
            ephemeral,
            dirty: false,
            erases: 0,
            program_bytes: 0,
            power_cut_after_writes: None,
            power_cut_triggered: false,
            wel: false,
            power_down: false,
            cs_low: false,
            state: FlashSpiState::Idle,
        })
    }

    pub fn set_chip(&mut self, chip: NorChip) {
        if self.chip != chip {
            self.chip = chip;
            self.data.resize(1 << chip.jedec()[2], 0xFF);
            self.state = FlashSpiState::Idle;
            self.wel = false;
        }
    }

    /// Arm deterministic battery-pull simulation after `writes_before_cut` byte programs/erases.
    pub fn arm_power_cut(&mut self, writes_before_cut: u32) {
        self.power_cut_after_writes = Some(writes_before_cut);
        self.power_cut_triggered = false;
    }

    pub fn clear_power_cut(&mut self) {
        self.power_cut_after_writes = None;
        self.power_cut_triggered = false;
    }

    #[inline(always)]
    fn consume_write_budget(&mut self) -> bool {
        if let Some(rem) = self.power_cut_after_writes {
            if rem == 0 {
                self.power_cut_triggered = true;
                return false;
            }
            self.power_cut_after_writes = Some(rem - 1);
        }
        true
    }

    pub fn set_cs(&mut self, low: bool) {
        if self.cs_low && !low {
            // Rising edge completes command
            if matches!(self.state, FlashSpiState::Programming { .. }) {
                self.wel = false;
            }
            self.state = FlashSpiState::Idle;
        }
        self.cs_low = low;
    }

    pub fn transfer(&mut self, tx: u8) -> u8 {
        if !self.cs_low {
            return 0xFF;
        }
        if self.power_down && tx != 0xAB {
            return 0xFF;
        }
        match self.state {
            FlashSpiState::Idle => match tx {
                0xAB => {
                    self.power_down = false;
                    0xFF
                }
                0xB9 => {
                    self.power_down = true;
                    0xFF
                }
                0x06 => {
                    self.wel = true;
                    0xFF
                }
                0x04 => {
                    self.wel = false;
                    0xFF
                }
                0x05 => {
                    self.state = FlashSpiState::CmdStatus;
                    0xFF
                }
                0x9F => {
                    self.state = FlashSpiState::CmdJEDEC(0);
                    0xFF
                }
                0x03 | 0x02 | 0x20 | 0x52 | 0xD8 => {
                    self.state = FlashSpiState::Addr {
                        cmd: tx,
                        step: 0,
                        addr: 0,
                    };
                    0xFF
                }
                0x60 | 0xC7 => {
                    if self.wel {
                        self.data.fill(0xFF);
                        self.dirty = true;
                        self.wel = false;
                    }
                    0xFF
                }
                _ => 0xFF,
            },
            FlashSpiState::CmdStatus => if self.wel { 0x02 } else { 0x00 },
            FlashSpiState::CmdJEDEC(idx) => {
                let out = self.chip.jedec().get(usize::from(idx)).copied().unwrap_or(0xFF);
                self.state = FlashSpiState::CmdJEDEC(idx.saturating_add(1));
                out
            }
            FlashSpiState::Addr { cmd, step, addr } => {
                let next_addr = (addr << 8) | (tx as u32);
                if step < 2 {
                    self.state = FlashSpiState::Addr {
                        cmd,
                        step: step + 1,
                        addr: next_addr,
                    };
                } else {
                    match cmd {
                        0x03 => self.state = FlashSpiState::Reading { addr: next_addr },
                        0x02 => self.state = FlashSpiState::Programming { addr: next_addr },
                        0x20 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(SECTOR_SIZE - 1);
                                if base + SECTOR_SIZE <= self.data.len() {
                                    self.data[base..base + SECTOR_SIZE].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        0x52 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(32768 - 1);
                                let end = (base + 32768).min(self.data.len());
                                if base < end {
                                    self.data[base..end].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        0xD8 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(65536 - 1);
                                let end = (base + 65536).min(self.data.len());
                                if base < end {
                                    self.data[base..end].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        _ => self.state = FlashSpiState::Idle,
                    }
                }
                0xFF
            }
            FlashSpiState::Reading { addr } => {
                let idx = (addr as usize) % self.data.len();
                let b = self.data[idx];
                self.state = FlashSpiState::Reading {
                    addr: addr.wrapping_add(1),
                };
                b
            }
            FlashSpiState::Programming { addr } => {
                if self.wel && self.consume_write_budget() {
                    let idx = addr as usize;
                    if idx < self.data.len() {
                        self.data[idx] &= tx;
                        self.dirty = true;
                        self.program_bytes += 1;
                    }
                    // Page program wraps within 256-byte page
                    let next_in_page = (addr & !0xFF) | (addr.wrapping_add(1) & 0xFF);
                    self.state = FlashSpiState::Programming { addr: next_in_page };
                }
                0xFF
            }
        }
    }

    pub fn flush(&mut self) {
        if !self.dirty || self.ephemeral {
            return;
        }
        if let Some(p) = &self.backing_path {
            let tmp = p.with_extension("img.tmp");
            if fs::write(&tmp, &self.data).is_ok() {
                let _ = fs::rename(&tmp, p);
                self.dirty = false;
            }
        }
    }
}

/// Simulated on-air RF transmitter for realistic VFO, S-meter, spectrum & scanner testing.
#[derive(Clone, Debug)]
pub struct VirtualRfStation {
    pub freq_hz: u32,
    pub rssi_dbm: i16,
    pub ctcss: bool,
    pub ctcss_deci_hz: u16,
    pub dcs: bool,
    pub label: String,
}

/// BK4829 / BK4819 3-wire serial transceiver model (`CSN`, `SCL`, `SDA`) with Virtual RF Air,
/// DTMF decoder (`REG_0B`), FSK 1200/2400 bps FIFO (`REG_5F`), noise/glitch/AF telemetry & PA bias.
#[derive(Clone)]
pub struct Bk4829Chip {
    pub regs: [u16; 128],
    /// Pending hardware interrupt bits latched into `REG_02` on write-0 (per BK4829 silicon).
    pending_irq: u16,
    /// Simulated RF stations present on the virtual airwaves.
    pub stations: Vec<VirtualRfStation>,
    /// Enable realistic slow QSB multipath fading (±6 dB) on virtual air stations.
    pub qsb_fading: bool,
    /// Current QSB multipath fading offset in dB.
    fading_offset_db: i16,
    /// Total 24-bit SPI register transactions clocked into the BK4829.
    pub spi_ops: u64,
    /// Manual RF override (when explicitly forced via `set_rf` RPC with `carrier=true`).
    manual_rf_override: Option<(i16, bool, bool, bool)>,
    /// Hardware 16-bit FSK RX FIFO read by firmware via `REG_5F`.
    pub fsk_rx_fifo: std::collections::VecDeque<u16>,
    /// Hardware 16-bit FSK TX FIFO captured when firmware writes `REG_5F`.
    pub fsk_tx_fifo: Vec<u16>,
    csn: bool,
    scl: bool,
    bit_idx: u8,
    cmd_byte: u8,
    write_val: u16,
    read_val: u16,
    sda_out: bool,
}

impl Bk4829Chip {
    pub fn new() -> Self {
        let mut regs = [0u16; 128];
        regs[0x00] = 0x4829; // Chip ID
        regs[0x33] = 0x9000; // GPIO output latch default (LEDs off)
        regs[0x63] = 0x00C0; // Idle glitch count when squelched
        regs[0x65] = 0x2A18; // High noise/glitch when squelched
        regs[0x67] = 72;     // Quiet noise floor RSSI (~ -124 dBm)
        regs[0x6F] = 0x0004; // Quiet AF amplitude
        let stations = vec![
            VirtualRfStation {
                freq_hz: 145_500_000,
                rssi_dbm: -72,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "2m Calling".to_string(),
            },
            VirtualRfStation {
                freq_hz: 433_500_000,
                rssi_dbm: -68,
                ctcss: true,
                ctcss_deci_hz: 885,
                dcs: false,
                label: "70cm Beacon".to_string(),
            },
            VirtualRfStation {
                freq_hz: 162_550_000,
                rssi_dbm: -64,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "NOAA WX".to_string(),
            },
            VirtualRfStation {
                freq_hz: 446_006_250,
                rssi_dbm: -78,
                ctcss: false,
                ctcss_deci_hz: 0,
                dcs: false,
                label: "PMR446 Ch1".to_string(),
            },
        ];
        Self {
            regs,
            pending_irq: 0,
            stations,
            qsb_fading: false,
            fading_offset_db: 0,
            spi_ops: 0,
            manual_rf_override: None,
            fsk_rx_fifo: std::collections::VecDeque::with_capacity(128),
            fsk_tx_fifo: Vec::new(),
            csn: true,
            scl: true,
            bit_idx: 0,
            cmd_byte: 0,
            write_val: 0,
            read_val: 0,
            sda_out: true,
        }
    }

    pub fn on_pins(&mut self, csn: bool, scl: bool, sda_mosi: bool) {
        if csn {
            self.csn = true;
            self.scl = scl;
            self.bit_idx = 0;
            self.sda_out = true;
            return;
        }
        if self.csn && !csn {
            // Falling edge of CSN starts a new 24-bit frame
            self.csn = false;
            self.bit_idx = 0;
            self.cmd_byte = 0;
            self.write_val = 0;
        }
        // Rising edge of SCL clocks bits
        if !self.scl && scl {
            if self.bit_idx < 8 {
                self.cmd_byte = (self.cmd_byte << 1) | u8::from(sda_mosi);
                self.bit_idx += 1;
                if self.bit_idx == 8 && (self.cmd_byte & 0x80) != 0 {
                    self.spi_ops = self.spi_ops.saturating_add(1);
                    let reg = (self.cmd_byte & 0x7F) as usize;
                    self.read_val = if reg == 0x5F {
                        self.fsk_rx_fifo.pop_front().unwrap_or(0)
                    } else {
                        self.regs[reg]
                    };
                }
            } else if (self.cmd_byte & 0x80) != 0 {
                // Read cycle: present MSB first during SCL high
                let shift = 15u8.saturating_sub(self.bit_idx - 8);
                self.sda_out = ((self.read_val >> shift) & 1) != 0;
                self.bit_idx = self.bit_idx.saturating_add(1);
            } else if self.bit_idx < 24 {
                self.write_val = (self.write_val << 1) | u16::from(sda_mosi);
                self.bit_idx += 1;
                if self.bit_idx == 24 {
                    self.spi_ops = self.spi_ops.saturating_add(1);
                    let reg = (self.cmd_byte & 0x7F) as usize;
                    if reg == 0x02 && self.write_val == 0 {
                        // BK4829 silicon: writing 0 to REG_02 latches pending IRQs for readback
                        // and clears REG_0C[0] interrupt indicator.
                        self.regs[0x02] = self.pending_irq;
                        self.pending_irq = 0;
                        self.regs[0x0C] &= !0x0001;
                    } else if reg == 0x5F {
                        // FSK TX FIFO write
                        if self.fsk_tx_fifo.len() < 256 {
                            self.fsk_tx_fifo.push(self.write_val);
                        }
                        self.regs[0x5F] = self.write_val;
                    } else if reg == 0x59 && (self.write_val & 0x8000) != 0 {
                        // Clear FSK TX FIFO bit
                        self.fsk_tx_fifo.clear();
                        self.regs[reg] = self.write_val;
                    } else if reg == 0x59 && (self.write_val & 0x4000) != 0 {
                        // Clear FSK RX FIFO bit
                        self.fsk_rx_fifo.clear();
                        self.regs[reg] = self.write_val;
                    } else {
                        self.regs[reg] = self.write_val;
                        if reg == 0x38 || reg == 0x39 {
                            self.update_air_reception();
                        }
                    }
                }
            }
        }
        self.scl = scl;
    }

    /// Evaluate virtual RF airwaves at the currently tuned frequency (`REG_38`/`REG_39`)
    /// with a realistic ±25 kHz IF selectivity roll-off curve, `REG_78` squelch hysteresis,
    /// `REG_68` CTCSS frequency detection, and optional QSB multipath fading.
    pub fn update_air_reception(&mut self) {
        if let Some((rssi, carrier, ctcss, dcs)) = self.manual_rf_override {
            self.apply_rf_regs(rssi, carrier, ctcss, dcs, 0);
            return;
        }
        let tuned = self.tuned_freq_hz();
        let was_open = (self.regs[0x0C] & (1 << 1)) != 0;
        // BK4829 REG_78: [15:8] RSSI open threshold, [7:0] RSSI close threshold
        let (sq_open_dbm, sq_close_dbm) = if self.regs[0x78] != 0 {
            let open_raw = ((self.regs[0x78] >> 8) & 0xFF) as i16;
            let close_raw = (self.regs[0x78] & 0xFF) as i16;
            ((open_raw / 2) - 160, (close_raw / 2) - 160)
        } else {
            (-112, -116)
        };
        let sq_thresh = if was_open { sq_close_dbm } else { sq_open_dbm };
        let fade = if self.qsb_fading { self.fading_offset_db } else { 0 };

        let mut best_rssi: i16 = -124;
        let mut best_carrier = false;
        let mut best_ctcss = false;
        let mut best_ctcss_deci_hz: u16 = 0;
        let mut best_dcs = false;

        for st in &self.stations {
            let delta = tuned.abs_diff(st.freq_hz);
            if delta <= 30_000 {
                // Smooth IF passband roll-off: 0 dB at 0 Hz, -16 dB at 12.5 kHz, -42 dB at 25 kHz
                let atten_db = if delta <= 4_000 {
                    0
                } else if delta <= 12_500 {
                    ((delta - 4_000) * 16 / 8_500) as i16
                } else {
                    16 + ((delta - 12_500) * 32 / 17_500) as i16
                };
                let eff_rssi = (st.rssi_dbm - atten_db + fade).clamp(-124, -20);
                if eff_rssi > best_rssi {
                    best_rssi = eff_rssi;
                    best_carrier = eff_rssi > sq_thresh;
                    best_ctcss = best_carrier && (st.ctcss || st.ctcss_deci_hz > 0) && delta <= 6_000;
                    best_ctcss_deci_hz = if best_ctcss {
                        if st.ctcss_deci_hz > 0 { st.ctcss_deci_hz } else { 885 }
                    } else {
                        0
                    };
                    best_dcs = best_carrier && st.dcs && delta <= 6_000;
                }
            }
        }
        self.apply_rf_regs(best_rssi, best_carrier, best_ctcss, best_dcs, best_ctcss_deci_hz);
    }

    /// Advance slow multipath QSB fading (~0.35 Hz triangle wave, ±6 dB) when enabled.
    pub fn tick_fading(&mut self, virtual_ms: u64) {
        if !self.qsb_fading {
            if self.fading_offset_db != 0 {
                self.fading_offset_db = 0;
                self.update_air_reception();
            }
            return;
        }
        // 2800 ms period triangle wave in [-6, +6] dB
        let phase = (virtual_ms % 2800) as i16;
        let next = if phase < 1400 {
            -6 + (phase * 12) / 1400
        } else {
            6 - ((phase - 1400) * 12) / 1400
        };
        if next != self.fading_offset_db {
            self.fading_offset_db = next;
            self.update_air_reception();
        }
    }

    pub fn add_station_full(
        &mut self,
        freq_hz: u32,
        rssi_dbm: i16,
        ctcss_deci_hz: u16,
        dcs: bool,
        label: String,
    ) {
        self.stations.retain(|s| s.freq_hz != freq_hz);
        self.stations.push(VirtualRfStation {
            freq_hz,
            rssi_dbm: rssi_dbm.clamp(-130, -25),
            ctcss: ctcss_deci_hz > 0,
            ctcss_deci_hz,
            dcs,
            label,
        });
        self.manual_rf_override = None;
        self.update_air_reception();
    }

    pub fn remove_station(&mut self, freq_hz: u32) -> bool {
        let before = self.stations.len();
        self.stations.retain(|s| s.freq_hz != freq_hz);
        let removed = self.stations.len() != before;
        if removed {
            self.update_air_reception();
        }
        removed
    }

    pub fn clear_stations(&mut self) {
        self.stations.clear();
        self.manual_rf_override = None;
        self.update_air_reception();
    }

    pub fn modulation_name(&self) -> &'static str {
        let af_mode = (self.regs[0x47] >> 8) & 0x0F;
        if af_mode == 7 {
            "AM"
        } else if af_mode == 5 {
            "USB"
        } else {
            "FM"
        }
    }

    pub fn bandwidth_khz(&self) -> u16 {
        // REG_43[14:12] RF filter BW: >= 4 is wide (25 kHz), < 4 is narrow (12.5 kHz)
        let bw = (self.regs[0x43] >> 12) & 0x07;
        if bw == 0 || bw >= 4 { 25 } else { 12 }
    }

    pub fn tx_power_mw(&self) -> u16 {
        if !self.is_tx_active() {
            return 0;
        }
        let bias = self.pa_bias() as u32;
        if bias == 0 {
            0
        } else {
            ((bias * 5_000) / 255).min(5_500) as u16
        }
    }

    pub fn write_reg_direct(&mut self, reg: u8, val: u16) {
        let idx = (reg & 0x7F) as usize;
        self.regs[idx] = val;
        if idx == 0x38 || idx == 0x39 || idx == 0x78 {
            self.update_air_reception();
        }
    }

    /// Inject a decoded DTMF symbol (`0-9`, `A-D`, `*`, `#`) into `REG_0B[11:8]` + IRQ bit 11.
    pub fn inject_dtmf(&mut self, ch: char) -> bool {
        let code: u16 = match ch.to_ascii_uppercase() {
            '0' => 0x0,
            '1' => 0x1,
            '2' => 0x2,
            '3' => 0x3,
            '4' => 0x4,
            '5' => 0x5,
            '6' => 0x6,
            '7' => 0x7,
            '8' => 0x8,
            '9' => 0x9,
            'A' => 0xA,
            'B' => 0xB,
            'C' => 0xC,
            'D' => 0xD,
            '*' => 0xE,
            '#' => 0xF,
            _ => return false,
        };
        self.regs[0x0B] = (self.regs[0x0B] & !0x0F00) | (code << 8);
        self.raise_irq(1 << 11); // INT_DTMF_5TONE_FOUND
        true
    }

    /// Inject raw FSK packet bytes into the hardware 16-bit FSK RX FIFO (`REG_5F`) + raise FSK RX IRQ.
    pub fn inject_fsk_bytes(&mut self, data: &[u8]) -> usize {
        let mut words = 0usize;
        for chunk in data.chunks(2) {
            let lo = chunk[0] as u16;
            let hi = if chunk.len() > 1 { chunk[1] as u16 } else { 0 };
            self.fsk_rx_fifo.push_back((hi << 8) | lo);
            words += 1;
        }
        if words > 0 {
            self.raise_irq((1 << 6) | (1 << 7)); // FSK RX sync + FIFO almost full
        }
        words
    }

    pub fn drain_fsk_tx_bytes(&mut self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.fsk_tx_fifo.len() * 2);
        for w in self.fsk_tx_fifo.drain(..) {
            out.push((w & 0xFF) as u8);
            out.push((w >> 8) as u8);
        }
        out
    }

    pub fn sda_level(&self) -> bool {
        self.sda_out
    }

    pub fn status_led(&self) -> &'static str {
        match self.regs[0x33] & 0x03 {
            1 => "red",
            2 => "green",
            3 => "orange",
            _ => "off",
        }
    }

    pub fn tuned_freq_hz(&self) -> u32 {
        let lo = self.regs[0x38] as u32;
        let hi = self.regs[0x39] as u32;
        ((hi << 16) | lo) * 10
    }

    pub fn rssi_dbm_live(&self) -> i16 {
        ((self.regs[0x67] & 0x01FF) as i16 / 2) - 160
    }

    pub fn pa_bias(&self) -> u8 {
        (self.regs[0x36] & 0xFF) as u8
    }

    pub fn noise_level(&self) -> u8 {
        (self.regs[0x65] & 0x7F) as u8
    }

    pub fn glitch_level(&self) -> u8 {
        (self.regs[0x63] & 0xFF) as u8
    }

    pub fn af_amplitude(&self) -> u8 {
        (self.regs[0x6F] & 0x7F) as u8
    }

    pub fn last_dtmf_nibble(&self) -> u8 {
        ((self.regs[0x0B] >> 8) & 0x0F) as u8
    }

    /// Physical RF injection: RSSI, carrier/squelch, and CTCSS/DCS subaudible match + IRQ latching.
    pub fn set_rf_signal_full(
        &mut self,
        rssi_dbm: i16,
        carrier: bool,
        ctcss_match: bool,
        dcs_match: bool,
    ) {
        self.manual_rf_override = if carrier || rssi_dbm > -119 {
            Some((rssi_dbm, carrier, ctcss_match, dcs_match))
        } else {
            None
        };
        self.apply_rf_regs(rssi_dbm, carrier, ctcss_match, dcs_match, if ctcss_match { 885 } else { 0 });
    }

    fn apply_rf_regs(
        &mut self,
        rssi_dbm: i16,
        carrier: bool,
        ctcss_match: bool,
        dcs_match: bool,
        ctcss_deci_hz: u16,
    ) {
        // BK4829 RSSI register = (dBm + 160) * 2
        let raw = ((rssi_dbm.clamp(-155, -20) + 160) * 2) as u16;
        self.regs[0x67] = raw & 0x01FF;
        let was_open = (self.regs[0x0C] & (1 << 1)) != 0;
        if carrier {
            self.regs[0x65] = 0x0402;
            self.regs[0x63] = 0x0008;
            self.regs[0x6F] = 0x0038;
            self.regs[0x0C] |= 1 << 1;
            if !was_open {
                self.raise_irq(1 << 2); // INT_SQUELCH_LOST (squelch opened)
            }
        } else {
            self.regs[0x65] = 0x2A18;
            self.regs[0x63] = 0x00C0;
            self.regs[0x6F] = 0x0004;
            self.regs[0x0C] &= !(1 << 1);
            if was_open {
                self.raise_irq(1 << 3); // INT_SQUELCH_FOUND (squelch closed)
            }
        }
        if ctcss_match {
            self.regs[0x0C] |= 1 << 10;
            // BK4829 REG_68[12:0] = detected CTCSS frequency word (hz * 20.64888)
            let word = ((ctcss_deci_hz as u64 * 20_649) / 10_000) as u16;
            self.regs[0x68] = word & 0x1FFF;
            self.raise_irq(1 << 11);
        } else {
            self.regs[0x0C] &= !(1 << 10);
            self.regs[0x68] = 0x8000;
        }
        if dcs_match {
            self.regs[0x0C] |= 1 << 14;
            self.raise_irq(1 << 13);
        } else {
            self.regs[0x0C] &= !(1 << 14);
        }
    }

    pub fn raise_irq(&mut self, mask: u16) {
        self.pending_irq |= mask;
        self.regs[0x0C] |= 0x0001;
    }

    /// True when BK4829 PA + TX DSP are powered on (`REG_30` bits 1 & 9).
    pub fn is_tx_active(&self) -> bool {
        (self.regs[0x30] & 0x0202) == 0x0202
    }

    /// True when `REG_50[15]` master TX audio/tone/FSK mute bit is asserted.
    pub fn is_tx_audio_muted(&self) -> bool {
        (self.regs[0x50] & 0x8000) != 0
    }

    /// Decoded Tone1 DDS frequency in Hz from `REG_71` (`val = hz * 10.3244`).
    pub fn tone1_hz(&self) -> u32 {
        (((self.regs[0x71] & 0x7FFF) as u64 * 10_000) / 103_244) as u32
    }
}

/// BK1080 Broadcast FM Receiver (64–108 MHz) I2C slave on `PF5` (`FM_SCL`) / `PF6` (`FM_SDA`),
/// 7-bit address `0x40` (`0x80` write / `0x81` read) with virtual FM broadcast stations.
#[derive(Clone)]
pub struct Bk1080Chip {
    pub regs: [u16; 32],
    scl: bool,
    sda_in: bool,
    sda_out: bool,
    active: bool,
    bit_idx: u8,
    cur_byte: u8,
    phase: u8, // 0=addr, 1=reg, 2=w_hi, 3=w_lo, 4=r_hi, 5=r_lo
    reg_idx: usize,
    pending_hi: u8,
}

impl Bk1080Chip {
    pub fn new() -> Self {
        let mut regs = [0u16; 32];
        regs[0x00] = 0x1080; // Device ID
        regs[0x01] = 0x1080; // Chip ID
        regs[0x05] = 0x0A1F; // Default 87.5-108 MHz, 100 kHz spacing, max vol
        regs[0x0A] = 0x4012; // STC=1, baseline RSSI
        Self {
            regs,
            scl: true,
            sda_in: true,
            sda_out: true,
            active: false,
            bit_idx: 0,
            cur_byte: 0,
            phase: 0,
            reg_idx: 0,
            pending_hi: 0,
        }
    }

    pub fn sda_level(&self) -> bool {
        self.sda_out
    }

    /// Tuned FM broadcast frequency in kHz (standard 87.5 MHz + `ch * 100 kHz`).
    pub fn tuned_khz(&self) -> u32 {
        let ch = (self.regs[0x03] & 0x03FF) as u32;
        let band = (self.regs[0x05] >> 6) & 0x03;
        let base_khz = match band {
            0 => 87_500,
            1 => 76_000,
            2 => 76_000,
            _ => 64_000,
        };
        let step_khz = match (self.regs[0x05] >> 4) & 0x03 {
            0 => 200,
            1 => 100,
            _ => 50,
        };
        base_khz + ch * step_khz
    }

    pub fn rssi(&self) -> u8 {
        (self.regs[0x0A] & 0x007F) as u8
    }

    pub fn stereo(&self) -> bool {
        (self.regs[0x0A] & 0x0100) != 0
    }

    fn update_fm_status(&mut self) {
        const FM_STATIONS_KHZ: &[u32] = &[88_500, 93_300, 98_100, 101_500, 104_300, 107_700];
        let tuned = self.tuned_khz();
        let mut rssi: u16 = 8;
        let mut stereo = false;
        for &st in FM_STATIONS_KHZ {
            let d = tuned.abs_diff(st);
            if d == 0 {
                rssi = 58;
                stereo = true;
                break;
            } else if d <= 100 {
                rssi = rssi.max(32);
            }
        }
        // REG_0A: bit 14 = STC (Seek/Tune Complete), bit 8 = Stereo, bits [6:0] = RSSI
        self.regs[0x0A] = (1 << 14) | (if stereo { 1 << 8 } else { 0 }) | (rssi & 0x7F);
        self.regs[0x0B] = self.regs[0x03] & 0x03FF; // READCHAN
    }

    pub fn on_pins(&mut self, scl: bool, sda: bool) {
        // I2C START: SDA falling while SCL high
        if self.scl && scl && self.sda_in && !sda {
            self.active = true;
            self.bit_idx = 0;
            self.cur_byte = 0;
            self.phase = 0;
            self.sda_out = true;
        } else if self.scl && scl && !self.sda_in && sda {
            // I2C STOP: SDA rising while SCL high
            self.active = false;
            self.sda_out = true;
        } else if self.active && !self.scl && scl {
            // Rising edge of SCL
            if self.phase == 4 || self.phase == 5 {
                // Master reading from BK1080
                if self.bit_idx < 8 {
                    let val = self.regs[self.reg_idx & 31];
                    let byte = if self.phase == 4 { (val >> 8) as u8 } else { (val & 0xFF) as u8 };
                    self.sda_out = ((byte >> (7 - self.bit_idx)) & 1) != 0;
                    self.bit_idx += 1;
                } else {
                    self.sda_out = true;
                    self.bit_idx = 0;
                    if self.phase == 4 {
                        self.phase = 5;
                    } else {
                        self.reg_idx = (self.reg_idx + 1) & 31;
                        self.phase = 4;
                    }
                }
            } else if self.bit_idx < 8 {
                self.cur_byte = (self.cur_byte << 1) | u8::from(sda);
                self.bit_idx += 1;
                if self.bit_idx == 8 {
                    // ACK bit on 9th clock
                    self.sda_out = match self.phase {
                        0 => (self.cur_byte & 0xFE) != 0x80, // ACK only for 0x80/0x81
                        _ => false,
                    };
                }
            } else {
                // 9th clock completed
                self.sda_out = true;
                self.bit_idx = 0;
                match self.phase {
                    0 => {
                        if (self.cur_byte & 0xFE) == 0x80 {
                            self.phase = if (self.cur_byte & 1) != 0 { 4 } else { 1 };
                        } else {
                            self.active = false;
                        }
                    }
                    1 => {
                        self.reg_idx = ((self.cur_byte >> 1) & 31) as usize;
                        self.phase = if (self.cur_byte & 1) != 0 { 4 } else { 2 };
                    }
                    2 => {
                        self.pending_hi = self.cur_byte;
                        self.phase = 3;
                    }
                    3 => {
                        let v = ((self.pending_hi as u16) << 8) | (self.cur_byte as u16);
                        self.regs[self.reg_idx & 31] = v;
                        if self.reg_idx == 0x03 {
                            self.update_fm_status();
                        }
                        self.reg_idx = (self.reg_idx + 1) & 31;
                        self.phase = 2;
                    }
                    _ => {}
                }
                self.cur_byte = 0;
            }
        }
        self.scl = scl;
        self.sda_in = sda;
    }
}

/// Maps friendly key names to the 19-bit `ALL_KEYS` bit index (`0..=18`).
pub fn key_name_to_bit(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "side1" => Some(0),
        "side2" => Some(1),
        "menu" | "m" | "enter" => Some(2),
        "1" => Some(3),
        "4" => Some(4),
        "7" => Some(5),
        "up" => Some(6),
        "2" => Some(7),
        "5" => Some(8),
        "8" => Some(9),
        "down" => Some(10),
        "3" => Some(11),
        "6" => Some(12),
        "9" => Some(13),
        "exit" | "esc" | "back" => Some(14),
        "star" | "*" => Some(15),
        "0" => Some(16),
        "f" | "fn" | "hash" | "#" => Some(17),
        "ptt" => Some(18),
        "side3" | "sk3" => Some(19),
        "ab" | "a/b" => Some(20),
        "vm" | "v/m" => Some(21),
        "band" => Some(22),
        _ => None,
    }
}

pub struct KeypadMatrix {
    /// Sustainably held key bitmask (cleared by `release_all` or timed release).
    pub held_mask: u32,
    /// Optional scheduled auto-release `(bit_mask, release_at_virtual_ms)`.
    timed_releases: Vec<(u32, u64)>,
}

impl KeypadMatrix {
    pub fn new() -> Self {
        Self {
            held_mask: 0,
            timed_releases: Vec::new(),
        }
    }

    pub fn press_for_ms(&mut self, bit: u8, hold_ms: u64, now_ms: u64) {
        let m = 1u32 << bit;
        self.held_mask |= m;
        self.timed_releases.retain(|(bm, _)| *bm != m);
        self.timed_releases.push((m, now_ms.saturating_add(hold_ms.max(45))));
    }

    pub fn set_held(&mut self, bit: u8, down: bool) {
        let m = 1u32 << bit;
        self.timed_releases.retain(|(bm, _)| *bm != m);
        if down {
            self.held_mask |= m;
        } else {
            self.held_mask &= !m;
        }
    }

    pub fn release_all(&mut self) {
        self.held_mask = 0;
        self.timed_releases.clear();
    }

    pub fn tick_ms(&mut self, now_ms: u64) {
        let mut expired = 0u32;
        self.timed_releases.retain(|&(m, until)| {
            if now_ms >= until {
                expired |= m;
                false
            } else {
                true
            }
        });
        self.held_mask &= !expired;
    }

    /// Synthesize `GPIOB` input levels for rows `PB15..PB12` and `PTT` (`PB10`)
    /// given `GPIOB` `MODER` and `ODR` (columns `PB6..PB3`).
    pub fn overlay_gpiob_idr(&self, base_idr: u32, moder: u32, odr: u32) -> u32 {
        let mut idr = base_idr | (1 << 10) | (0x0F << 12);
        let mask = self.held_mask;
        if mask == 0 {
            return idr;
        }

        // PTT (bit 18) pulls PB10 directly to GND
        if (mask & (1 << 18)) != 0 {
            idr &= !(1 << 10);
        }
        // Side1 (bit 0) -> PB15 to GND; Side2 (bit 1) -> PB14 to GND
        if (mask & (1 << 0)) != 0 {
            idr &= !(1 << 15);
        }
        if (mask & (1 << 1)) != 0 {
            idr &= !(1 << 14);
        }

        // Matrix columns: col 0 = PB6, col 1 = PB5, col 2 = PB4, col 3 = PB3
        for col in 0..4usize {
            let col_pin = 6 - col;
            let col_mode = (moder >> (col_pin * 2)) & 0b11;
            let col_driven_low = col_mode == 0b01 && ((odr >> col_pin) & 1) == 0;
            if !col_driven_low {
                continue;
            }
            let base_bit = 2 + col * 4;
            // row 0 -> PB15, row 1 -> PB14, row 2 -> PB13, row 3 -> PB12
            for row in 0..4usize {
                if (mask & (1 << (base_bit + row))) != 0 {
                    let row_pin = 15 - row;
                    idr &= !(1 << row_pin);
                }
            }
        }
        idr
    }

    /// Overlay UV-K10 Pro keypad rows (`PB15..PB12`) driven by `KB_COLS = [PF8, PB4, PB3, PA14]`.
    /// `col_low_mask` bit `c` is 1 when column `c` is configured as output and driven LOW.
    pub fn overlay_k10pro_gpiob_idr(&self, base_idr: u32, col_low_mask: u8) -> u32 {
        let mut idr = base_idr | (0x0F << 12);
        let mask = self.held_mask;
        if mask == 0 {
            return idr;
        }
        // Direct side keys (Side1 -> PB15, Side2 -> PB14, Side3 -> PB13)
        if (mask & (1 << 0)) != 0 {
            idr &= !(1 << 15);
        }
        if (mask & (1 << 1)) != 0 {
            idr &= !(1 << 14);
        }
        if (mask & (1 << 19)) != 0 {
            idr &= !(1 << 13);
        }
        for col in 0..4usize {
            if (col_low_mask & (1 << col)) == 0 {
                continue;
            }
            let base_bit = 2 + col * 4;
            for row in 0..4usize {
                if (mask & (1 << (base_bit + row))) != 0 {
                    let row_pin = 15 - row;
                    idr &= !(1 << row_pin);
                }
            }
        }
        idr
    }

    /// Overlay UV-K10 Pro extra keypad row 5 (`PA8`) driven by `KB_COLS = [PF8, PB4, PB3, PA14]`.
    /// - Col 0 (`PF8`)  -> A/B  (bit 20)
    /// - Col 1 (`PB4`)  -> V/M  (bit 21)
    /// - Col 3 (`PA14`) -> Band (bit 22)
    pub fn overlay_k10pro_gpioa_idr(&self, base_idr: u32, col_low_mask: u8) -> u32 {
        let mut idr = base_idr | (1 << 8);
        let mask = self.held_mask;
        if ((col_low_mask & (1 << 0)) != 0 && (mask & (1 << 20)) != 0)
            || ((col_low_mask & (1 << 1)) != 0 && (mask & (1 << 21)) != 0)
            || ((col_low_mask & (1 << 3)) != 0 && (mask & (1 << 22)) != 0)
        {
            idr &= !(1 << 8);
        }
        idr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spi_cmd(f: &mut SpiNorFlash, bytes: &[u8]) {
        f.set_cs(true);
        for &b in bytes {
            f.transfer(b);
        }
        f.set_cs(false);
    }

    fn bk_write(bk: &mut Bk4829Chip, reg: u8, val: u16) {
        bk.on_pins(false, false, false);
        let frame = ((reg as u32 & 0x7F) << 16) | (val as u32);
        for bit in (0..24).rev() {
            let sda = ((frame >> bit) & 1) != 0;
            bk.on_pins(false, false, sda);
            bk.on_pins(false, true, sda);
        }
        bk.on_pins(true, true, true);
    }

    #[test]
    fn py25q16_power_cut_drops_writes_deterministically_and_counts_wear() {
        let mut flash = SpiNorFlash::new(NorChip::Py25q16, None, true, FlashInitMode::BlankNoCalib).unwrap();
        // Arm power cut after 2 programmed bytes.
        flash.arm_power_cut(2);
        spi_cmd(&mut flash, &[0x06]); // WREN
        spi_cmd(&mut flash, &[0x02, 0x00, 0x00, 0x00, 0xAA, 0xBB, 0xCC, 0xDD]);
        assert!(flash.power_cut_triggered);
        assert_eq!(flash.program_bytes, 2);
        assert_eq!(&flash.data[0..4], &[0xAA, 0xBB, 0xFF, 0xFF]);

        // Clearing power cut restores normal 4 KB sector erase & wear tracking.
        flash.clear_power_cut();
        spi_cmd(&mut flash, &[0x06]);
        spi_cmd(&mut flash, &[0x20, 0x00, 0x00, 0x00]);
        assert_eq!(flash.erases, 1);
        assert_eq!(&flash.data[0..4], &[0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn bk4829_models_tx_mute_dds_and_reg02_irq_latch() {
        let mut bk = Bk4829Chip::new();
        assert_eq!(bk.regs[0x00], 0x4829);

        // Carrier + CTCSS match raises REG_0C[0] and latches into REG_02 on write-0.
        bk.set_rf_signal_full(-75, true, true, false);
        assert_ne!(bk.regs[0x0C] & 0x0001, 0);
        assert_ne!(bk.regs[0x0C] & (1 << 10), 0);
        bk_write(&mut bk, 0x02, 0x0000);
        assert_eq!(bk.regs[0x0C] & 0x0001, 0);
        assert_ne!(bk.regs[0x02] & (1 << 2), 0);

        // Verify TX active, REG_50[15] mute detection, and REG_71 DDS decode (1750 Hz).
        bk_write(&mut bk, 0x30, 0xC3FA);
        assert!(bk.is_tx_active());
        bk_write(&mut bk, 0x50, 0xBB18);
        assert!(bk.is_tx_audio_muted());
        bk_write(&mut bk, 0x50, 0x3B18);
        assert!(!bk.is_tx_audio_muted());
        bk_write(&mut bk, 0x71, 18_068); // 1750 * 10.3244
        assert!((1748..=1752).contains(&bk.tone1_hz()));
    }

    #[test]
    fn bk4829_virtual_air_selectivity_dtmf_and_fsk_fifo() {
        let mut bk = Bk4829Chip::new();
        // Tune directly onto default 145.500 MHz station (-72 dBm)
        let f_10hz = 145_500_000u32 / 10;
        bk_write(&mut bk, 0x38, (f_10hz & 0xFFFF) as u16);
        bk_write(&mut bk, 0x39, (f_10hz >> 16) as u16);
        assert_eq!(bk.tuned_freq_hz(), 145_500_000);
        assert!(bk.rssi_dbm_live() >= -74, "on-channel RSSI should match virtual station");
        assert_ne!(bk.regs[0x0C] & (1 << 1), 0, "squelch/carrier should open on station");

        // Tune 100 kHz off-channel -> noise floor
        let f_off = 145_600_000u32 / 10;
        bk_write(&mut bk, 0x38, (f_off & 0xFFFF) as u16);
        bk_write(&mut bk, 0x39, (f_off >> 16) as u16);
        assert!(bk.rssi_dbm_live() <= -120);
        assert_eq!(bk.regs[0x0C] & (1 << 1), 0);

        // DTMF injection updates REG_0B[11:8] and raises IRQ bit 11
        assert!(bk.inject_dtmf('#'));
        assert_eq!(bk.last_dtmf_nibble(), 0xF);
        bk_write(&mut bk, 0x02, 0x0000);
        assert_ne!(bk.regs[0x02] & (1 << 11), 0);

        // FSK RX & TX FIFO via REG_5F
        assert_eq!(bk.inject_fsk_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]), 2);
        assert_eq!(bk.fsk_rx_fifo.len(), 2);
        bk_write(&mut bk, 0x5F, 0xCAFE);
        assert_eq!(bk.drain_fsk_tx_bytes(), vec![0xFE, 0xCA]);
    }
}
