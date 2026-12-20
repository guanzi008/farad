#![no_std]

//! Farad / Lattice Silicon Calibration Subsystem
//!
//! Models the 512-byte packed factory calibration sector matching
//! Quansheng UV-K1 / UV-K5 EEPROM addresses 0x1E00..0x2000.
//!
//! Memory Geometry:
//! - 0x000..0x0BF (192 B): Squelch thresholds (2 banks x 96 B: UHF and VHF)
//! - 0x0C0..0x0CF ( 16 B): S-meter / RSSI thresholds (2 bands x 4 x u16: UHF and VHF)
//! - 0x0D0..0x13F (112 B): Per-band TX power PA bias (7 bands x 16 B)
//! - 0x140..0x14B ( 12 B): Battery ADC 6-point calibration curve
//! - 0x14C..0x14F (  4 B): Battery reserved padding
//! - 0x150..0x163 ( 20 B): VOX1 thresholds (10 x u16)
//! - 0x164..0x167 (  4 B): VOX1 reserved padding
//! - 0x168..0x17B ( 20 B): VOX0 thresholds (10 x u16)
//! - 0x17C..0x17F (  4 B): VOX0 reserved padding
//! - 0x180..0x184 (  5 B): Mic sensitivity gain dB (5 levels)
//! - 0x185..0x187 (  3 B): Mic sensitivity padding
//! - 0x188..0x18F (  8 B): Calibration Misc (XTAL trim, LNA/Mixer masks, Volume/DAC gains)
//! - 0x190..0x1FF (112 B): Reserved / Alignment padding to 512 bytes

mod active;
mod autosql;
#[cfg(test)]
mod tests;

pub use active::{ActiveCalib, CalibState};
pub use autosql::{
    AutoSqlError, AutoSqlResult, CALIB_REPAIR_AUDIO, CALIB_REPAIR_BATTERY, CALIB_REPAIR_TX_POWER,
    CALIB_REPAIR_UHF_SQL, CALIB_REPAIR_VHF_SQL, CALIB_REPAIR_XTAL, NoiseFloorSample,
    SAFE_TX_PA_BIAS_MAX, calibrate_squelch_from_noise_floor,
};
pub(crate) use autosql::sanitize_squelch_bank;

/// Factory calibration binary layout used by OEM stock firmware in external NOR/EEPROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FactoryCalibFormat {
    /// Canonical 512 B Quansheng UV-K1 / UV-K5v3 layout (`0x000..0x0BF` 2x96 B squelch,
    /// `0x0C0` RSSI, `0x0D0` 7x16 B TX PA, `0x140` 6x u16 battery, `0x188` XTAL).
    QuanshengK1 = 0,
    /// Quansheng UV-K10 Pro 8.0x 512 B layout (`0x000..0x0A7` 7x24 B linear squelch+RSSI,
    /// `0x0A8` 7x16 B TX PA + gain nibble, `0x118` 6x u16 battery, `0x160` XTAL, `0x162` Si4732 REFCLK).
    QuanshengK10Pro = 1,
}

/// Compile-time declarative factory calibration probe location on external flash/EEPROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactoryCalibSlot {
    pub flash_addr: u32,
    pub format: FactoryCalibFormat,
}

/// Validate and normalize a raw 512 B factory sector matching `format` into Farad's canonical
/// 512 B `CalibrationBlock` in-place. Returns `true` if valid factory data was found.
///
/// When called with a compile-time constant `FactoryCalibFormat`, LLVM dead-code eliminates
/// all unused format converters (0 bytes of Flash overhead for other targets).
#[inline(always)]
pub fn normalize_factory_calib(format: FactoryCalibFormat, buf: &mut [u8; 512]) -> bool {
    match format {
        FactoryCalibFormat::QuanshengK1 => {
            if !CalibrationBlock::is_k1_factory_layout(buf) {
                return false;
            }
            let _ = CalibrationBlock::from_bytes_mut(buf).sanitize_in_place();
            true
        }
        FactoryCalibFormat::QuanshengK10Pro => {
            if !CalibrationBlock::is_k10pro_factory_layout(buf) {
                return false;
            }
            let mut tmp = core::mem::MaybeUninit::<CalibrationBlock>::uninit();
            CalibrationBlock::from_k10pro_factory_into(buf, tmp.as_mut_ptr());
            unsafe {
                core::ptr::copy_nonoverlapping(tmp.as_ptr() as *const u8, buf.as_mut_ptr(), 512);
            }
            true
        }
    }
}

/// Auto-detect and normalize any supported factory calibration layout in-place.
pub fn normalize_any_factory_calib(buf: &mut [u8; 512]) -> Option<FactoryCalibFormat> {
    if normalize_factory_calib(FactoryCalibFormat::QuanshengK10Pro, buf) {
        Some(FactoryCalibFormat::QuanshengK10Pro)
    } else if normalize_factory_calib(FactoryCalibFormat::QuanshengK1, buf) {
        Some(FactoryCalibFormat::QuanshengK1)
    } else {
        None
    }
}

/// Squelch parameter table for one frequency bank (96 bytes).
/// Contains 6 tables of 16 bytes for levels 0..9 (entries 10..15 reserved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SquelchBandTable {
    pub open_rssi: [u8; 16],
    pub close_rssi: [u8; 16],
    pub open_noise: [u8; 16],
    pub close_noise: [u8; 16],
    pub close_glitch: [u8; 16],
    pub open_glitch: [u8; 16],
}

/// Squelch thresholds for BK4819 / BK4829 silicon registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SquelchThresholds {
    pub open_rssi: u16,
    pub close_rssi: u16,
    pub open_noise: u16,
    pub close_noise: u16,
    pub open_glitch: u16,
    pub close_glitch: u16,
}

/// 16-byte TX power calibration record for a single frequency band.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct BandTxPower {
    pub low: [u8; 3],  // Lower, mid, upper frequency points for Low power
    pub mid: [u8; 3],  // Lower, mid, upper frequency points for Mid power
    pub high: [u8; 3], // Lower, mid, upper frequency points for High power
    pub _pad: [u8; 7],
}

impl BandTxPower {
    #[inline(always)]
    pub fn power_slice(&self, power_level: u8) -> [u8; 3] {
        match power_level {
            0 => self.low,
            1 => self.mid,
            _ => self.high,
        }
    }
}

/// Complete 512-byte naturally-aligned calibration layout.
#[derive(Debug, Clone, Copy)]
#[repr(C, align(4))]
pub struct CalibrationBlock {
    pub squelch_uhf: SquelchBandTable, // 0x000..0x05F (96 bytes)
    pub squelch_vhf: SquelchBandTable, // 0x060..0x0BF (96 bytes)
    pub rssi_uhf: [u16; 4],            // 0x0C0..0x0C7 (8 bytes)
    pub rssi_vhf: [u16; 4],            // 0x0C8..0x0CF (8 bytes)
    pub tx_power: [BandTxPower; 7],    // 0x0D0..0x13F (112 bytes)
    pub battery_curve: [u16; 6],       // 0x140..0x14B (12 bytes)
    pub _reserved_bat: [u8; 4],        // 0x14C..0x14F (4 bytes)
    pub vox1_thresholds: [u16; 10],    // 0x150..0x163 (20 bytes)
    pub _reserved_vox1: [u8; 4],       // 0x164..0x167 (4 bytes)
    pub vox0_thresholds: [u16; 10],    // 0x168..0x17B (20 bytes)
    pub _reserved_vox0: [u8; 4],       // 0x17C..0x17F (4 bytes)
    pub mic_sensitivity: [u8; 5],      // 0x180..0x184 (5 bytes)
    pub _reserved_mic: [u8; 3],        // 0x185..0x187 (3 bytes)
    pub xtal_freq_low: i16,            // 0x188..0x189 (2 bytes)
    pub lna_calib: u16,                // 0x18A..0x18B (2 bytes)
    pub mix_calib: u16,                // 0x18C..0x18D (2 bytes)
    pub volume_gain: u8,               // 0x18E (1 byte)
    pub dac_gain: u8,                  // 0x18F (1 byte)
    pub _reserved_end: [u8; 112],      // 0x190..0x1FF (112 bytes)
}

const _: () = {
    assert!(core::mem::size_of::<CalibrationBlock>() == 512);
    assert!(core::mem::offset_of!(CalibrationBlock, squelch_uhf) == 0x000);
    assert!(core::mem::offset_of!(CalibrationBlock, squelch_vhf) == 0x060);
    assert!(core::mem::offset_of!(CalibrationBlock, rssi_uhf) == 0x0C0);
    assert!(core::mem::offset_of!(CalibrationBlock, rssi_vhf) == 0x0C8);
    assert!(core::mem::offset_of!(CalibrationBlock, tx_power) == 0x0D0);
    assert!(core::mem::offset_of!(CalibrationBlock, battery_curve) == 0x140);
    assert!(core::mem::offset_of!(CalibrationBlock, vox1_thresholds) == 0x150);
    assert!(core::mem::offset_of!(CalibrationBlock, vox0_thresholds) == 0x168);
    assert!(core::mem::offset_of!(CalibrationBlock, mic_sensitivity) == 0x180);
    assert!(core::mem::offset_of!(CalibrationBlock, xtal_freq_low) == 0x188);
    assert!(core::mem::offset_of!(CalibrationBlock, lna_calib) == 0x18A);
    assert!(core::mem::offset_of!(CalibrationBlock, mix_calib) == 0x18C);
    assert!(core::mem::offset_of!(CalibrationBlock, volume_gain) == 0x18E);
    assert!(core::mem::offset_of!(CalibrationBlock, dac_gain) == 0x18F);
};

/// Frequency limits (lower, center, upper) in Hz for the 7 factory calibration bands.
pub const CALIB_BAND_LIMITS: [(u32, u32, u32); 7] = [
    (50_000_000, 63_000_000, 76_000_000),    // Band 0: 50 MHz
    (108_000_000, 122_500_000, 137_000_000), // Band 1: 108 MHz
    (137_000_000, 155_500_000, 174_000_000), // Band 2: 137 MHz (VHF)
    (174_000_000, 262_000_000, 350_000_000), // Band 3: 174 MHz
    (350_000_000, 375_000_000, 400_000_000), // Band 4: 350 MHz
    (400_000_000, 435_000_000, 470_000_000), // Band 5: 400 MHz (UHF)
    (470_000_000, 535_000_000, 600_000_000), // Band 6: 470 MHz
];

/// Identify calibration frequency band index (0..6) for a given frequency in Hz.
#[inline]
pub fn get_band_index(freq_hz: u32) -> usize {
    let mut band = 0;
    while band < 6 && freq_hz >= CALIB_BAND_LIMITS[band + 1].0 {
        band += 1;
    }
    band
}

fn lerp_u8(v0: u8, v1: u8, off: u32, span: u32) -> u8 {
    if span == 0 {
        return v0;
    }
    let diff = v1.abs_diff(v0) as u32;
    let delta = (diff * off) / span;
    if v1 >= v0 {
        (v0 as u32 + delta).min(255) as u8
    } else {
        v0.saturating_sub(delta as u8)
    }
}

/// Piecewise linear interpolation for TX power bias across band frequency limits.
pub fn calculate_tx_power(
    txp_low: u8,
    txp_mid: u8,
    txp_high: u8,
    lower: u32,
    middle: u32,
    upper: u32,
    freq: u32,
) -> u8 {
    if freq <= lower {
        return txp_low;
    }
    if freq >= upper {
        return txp_high;
    }
    if freq <= middle {
        lerp_u8(txp_low, txp_mid, freq - lower, middle - lower)
    } else {
        lerp_u8(txp_mid, txp_high, freq - middle, upper - middle)
    }
}

/// Piecewise linear interpolation across the 6 factory battery voltage points.
pub fn calculate_battery_percentage(raw_adc: u16, curve: &[u16; 6]) -> u8 {
    if raw_adc <= curve[0] {
        return 0;
    }
    if raw_adc >= curve[5] {
        return 100;
    }
    for i in 0..5 {
        let low_adc = curve[i];
        let high_adc = curve[i + 1];
        if raw_adc <= high_adc {
            let base = (i as u8) * 20;
            return lerp_u8(
                base,
                base + 20,
                raw_adc.saturating_sub(low_adc) as u32,
                high_adc.saturating_sub(low_adc) as u32,
            );
        }
    }
    100
}

/// Convert raw battery ADC reading to millivolts using the 7.60V baseline calibration constant.
#[inline(always)]
pub fn calculate_battery_mv(raw_adc: u16, calib_const: u16) -> u16 {
    let cal = if calib_const >= 1000 && calib_const <= 3500 {
        calib_const as u32
    } else {
        2227
    };
    ((raw_adc as u32 * 7600) / cal).clamp(0, 15000) as u16
}

/// Calibrationless battery millivolt calculation anchored to silicon `VREFINT` (`vdda_mv`).
/// Compensates automatically for LDO rail droop (`2400..=3600 mV`) even when `/sys/calib.dat` is blank.
#[inline]
pub fn calculate_battery_mv_vrefint(raw_adc: u16, vdda_mv: u16) -> u16 {
    if raw_adc == 0 {
        return 0;
    }
    let vdda = if (2400..=3600).contains(&vdda_mv) {
        vdda_mv as u32
    } else {
        3300
    };
    // 7600 mV @ 2227 counts @ 3300 mV VDDA => divider ratio 4.235 (exact integer 4235 / 4_095_000)
    let num = (raw_adc as u64) * (vdda as u64) * 4235 + 2_047_500;
    (num / 4_095_000).min(15_000) as u16
}

impl CalibrationBlock {
    pub const SIZE: usize = core::mem::size_of::<Self>();

    /// Safe zero-copy transmutation from a 512-byte slice.
    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 512]) -> &Self {
        unsafe { &*(bytes.as_ptr() as *const Self) }
    }

    /// Safe zero-copy mutable view of a 512-byte staging buffer.
    #[inline(always)]
    pub fn from_bytes_mut(bytes: &mut [u8; 512]) -> &mut Self {
        unsafe { &mut *(bytes.as_mut_ptr() as *mut Self) }
    }

    /// OpenRTX-inspired hardware-safety sanitizer: detects and repairs corrupted or erased
    /// factory calibration fields in-place before loading into `ActiveCalib`.
    /// Returns a `CALIB_REPAIR_*` bitmask (0 = factory block was completely clean).
    #[inline(never)]
    pub fn sanitize_in_place(&mut self) -> u8 {
        let mut repaired = 0u8;

        if sanitize_squelch_bank(&mut self.squelch_uhf, 0x0A) {
            repaired |= CALIB_REPAIR_UHF_SQL;
        }
        if sanitize_squelch_bank(&mut self.squelch_vhf, 0x32) {
            repaired |= CALIB_REPAIR_VHF_SQL;
        }

        // PA bias safety clamp: erased 0xFF or runaway values can overdrive 2026 higher-gain PAs
        let mut tx_bad = false;
        const PA_FALLBACKS: [u8; 3] = [50, 100, 120];
        for band in &mut self.tx_power {
            let slices = [&mut band.low, &mut band.mid, &mut band.high];
            let mut p = 0;
            while p < 3 {
                let fb = PA_FALLBACKS[p];
                for v in slices[p].iter_mut() {
                    if *v == 0xFF || *v == 0 {
                        *v = fb;
                        tx_bad = true;
                    } else if *v > SAFE_TX_PA_BIAS_MAX {
                        *v = SAFE_TX_PA_BIAS_MAX;
                        tx_bad = true;
                    }
                }
                p += 1;
            }
        }
        if tx_bad {
            repaired |= CALIB_REPAIR_TX_POWER;
        }

        // Battery 6-point curve monotonicity & bounds check (1000..=3500 ADC counts)
        let mut bat_bad = self.battery_curve[0] < 1000 || self.battery_curve[5] > 3500;
        for i in 0..5 {
            if self.battery_curve[i] >= self.battery_curve[i + 1] {
                bat_bad = true;
                break;
            }
        }
        if bat_bad {
            self.battery_curve = [1438, 2037, 2124, 2210, 2298, 2600];
            repaired |= CALIB_REPAIR_BATTERY;
        }

        // Erased 0xFFFF (-1) or out-of-range XTAL trim -> neutral 0
        if self.xtal_freq_low == -1 || self.xtal_freq_low.abs() > 100 {
            self.xtal_freq_low = 0;
            repaired |= CALIB_REPAIR_XTAL;
        }

        if self.volume_gain >= 64 || self.dac_gain > 15 {
            if self.volume_gain >= 64 {
                self.volume_gain = 55;
            }
            if self.dac_gain > 15 {
                self.dac_gain = 14;
            }
            repaired |= CALIB_REPAIR_AUDIO;
        }

        repaired
    }

    /// Extract calibrated squelch thresholds for a given frequency and squelch level (0..9).
    pub fn get_squelch_thresholds(&self, freq_hz: u32, level: u8) -> SquelchThresholds {
        if level == 0 {
            return SquelchThresholds {
                open_rssi: 0,
                close_rssi: 0,
                open_noise: 127,
                close_noise: 127,
                open_glitch: 255,
                close_glitch: 255,
            };
        }

        let idx = (level.min(9)) as usize;
        let table = if freq_hz < 174_000_000 {
            &self.squelch_vhf
        } else {
            &self.squelch_uhf
        };
        SquelchThresholds {
            open_rssi: table.open_rssi[idx] as u16,
            close_rssi: table.close_rssi[idx] as u16,
            open_noise: table.open_noise[idx] as u16,
            close_noise: table.close_noise[idx] as u16,
            close_glitch: table.close_glitch[idx] as u16,
            open_glitch: table.open_glitch[idx] as u16,
        }
    }

    /// Calculate calibrated TX power PA bias value for REG_36.
    pub fn get_tx_power_bias(&self, freq_hz: u32, power_level: u8) -> u8 {
        let band = get_band_index(freq_hz);
        let (lower, middle, upper) = CALIB_BAND_LIMITS[band];
        let txp_band = self.tx_power[band];
        let txp = txp_band.power_slice(power_level);
        calculate_tx_power(txp[0], txp[1], txp[2], lower, middle, upper, freq_hz)
    }

    /// Retrieve the 4-level RSSI thresholds for S-meter evaluation.
    pub fn get_rssi_thresholds(&self, freq_hz: u32) -> [u16; 4] {
        if freq_hz < 174_000_000 {
            self.rssi_vhf
        } else {
            self.rssi_uhf
        }
    }

    /// Evaluate S-meter signal level (0..4) based on calibrated RSSI thresholds.
    pub fn get_s_meter_level(&self, freq_hz: u32, raw_rssi: u16) -> u8 {
        let th = self.get_rssi_thresholds(freq_hz);
        if raw_rssi >= th[3] {
            4
        } else if raw_rssi >= th[2] {
            3
        } else if raw_rssi >= th[1] {
            2
        } else if raw_rssi >= th[0] {
            1
        } else {
            0
        }
    }

    /// Convert raw register 0x67 RSSI count into calibrated dBm using a 4-point RSSI table.
    pub fn rssi_to_dbm_with_table(th: [u16; 4], raw: u16) -> i16 {
        if th[0] == 0 || th[3] == 0 || th[3] <= th[0] {
            return (raw >> 1) as i16 - 160;
        }
        if raw <= th[0] {
            let diff = th[0].saturating_sub(raw);
            return -123 - (diff >> 1) as i16;
        }
        if raw >= th[3] {
            let diff = raw.saturating_sub(th[3]);
            return (-73 + (diff >> 1) as i16).min(-10);
        }
        const DBM_POINTS: [i16; 4] = [-123, -107, -83, -73];
        for i in 0..3 {
            if raw <= th[i + 1] {
                let span = th[i + 1].saturating_sub(th[i]) as u32;
                let offset = raw.saturating_sub(th[i]) as u32;
                let delta_dbm = (DBM_POINTS[i + 1] - DBM_POINTS[i]) as u8;
                return DBM_POINTS[i] + lerp_u8(0, delta_dbm, offset, span) as i16;
            }
        }
        -73
    }

    /// Convert raw register 0x67 RSSI count into calibrated dBm using 4-point calibration curve.
    #[inline(always)]
    pub fn raw_rssi_to_dbm(&self, freq_hz: u32, raw: u16) -> i16 {
        Self::rssi_to_dbm_with_table(self.get_rssi_thresholds(freq_hz), raw)
    }

    /// Zero-copy view of this 512-byte calibration block as raw bytes.
    #[inline(always)]
    pub fn to_bytes(&self) -> &[u8; 512] {
        unsafe { &*(self as *const Self as *const [u8; 512]) }
    }

    /// Retrieve calibrated Si4732 reference clock (Hz) imported from UV-K10 Pro `0x20162`
    /// (stored in `_reserved_end[0..2]`), validated against stock bounds `31,130..=34,406 Hz`.
    #[inline]
    pub fn si4732_refclk_hz(&self) -> u16 {
        let hz = u16::from_le_bytes([self._reserved_end[0], self._reserved_end[1]]);
        if (31_130..=34_406).contains(&hz) {
            hz
        } else {
            32_768
        }
    }

    /// Retrieve per-band K10 Pro PA gain nibble (`0..=63`, `bank[9]` in `REG_36 = (bias<<8)|0x80|nibble`),
    /// returning `None` when not populated (`0` or `> 63`).
    #[inline]
    pub fn pa_gain_nibble(&self, freq_hz: u32) -> Option<u8> {
        let g = self.tx_power[get_band_index(freq_hz)]._pad[0];
        if g > 0 && g <= 63 { Some(g) } else { None }
    }

    /// Fast structural validation of a canonical 512 B Quansheng UV-K1 / UV-K5v3 calibration block
    /// (rejects erased `0x00`/`0xFF` pages and non-monotonic / out-of-range battery curves).
    pub fn is_k1_factory_layout(raw: &[u8; 512]) -> bool {
        let first = raw[0];
        if (first == 0x00 || first == 0xFF) && raw[1..64].iter().all(|&b| b == first) {
            return false;
        }
        let mut batt = [0u16; 6];
        let mut i = 0;
        while i < 6 {
            batt[i] = u16::from_le_bytes([raw[0x140 + i * 2], raw[0x141 + i * 2]]);
            i += 1;
        }
        if batt[3].wrapping_sub(1800) > 800 {
            return false;
        }
        i = 0;
        while i < 5 {
            if batt[i + 1] <= batt[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    /// Detect whether a raw 512 B factory flash block uses the Quansheng UV-K10 Pro (`0x020000`) layout:
    /// - `0x000..0x0A7`: 7 bands x 24 B (12 B linear `(base, step)` squelch + 4 B pad + 8 B `4 x u16` RSSI)
    /// - `0x0A8..0x117`: 7 bands x 16 B TX PA bias (`[+9]` = PA gain nibble `0..63`)
    /// - `0x118..0x123`: 6 x u16 monotonic battery ADC curve (e.g. `[1500, 2129, 2293, 2458, 2628, 2800]`)
    /// - `0x128..0x13B`: VOX1 open (`10 x u16`), `0x140..0x153`: VOX0 close (`10 x u16`)
    /// - `0x158..0x15C`: 5 B mic gain, `0x160..0x161`: XTAL trim (`i16`), `0x162..0x163`: Si4732 REFCLK (`u16`)
    pub fn is_k10pro_factory_layout(raw: &[u8; 512]) -> bool {
        let mut batt = [0u16; 6];
        for i in 0..6 {
            batt[i] = u16::from_le_bytes([raw[0x118 + i * 2], raw[0x119 + i * 2]]);
        }
        let k10_batt_ok = batt[0] >= 400
            && batt[5] <= 4095
            && (0..5).all(|i| batt[i] < batt[i + 1]);
        if !k10_batt_ok {
            return false;
        }
        // Distinguish from UV-K1: K10Pro TX PA band 2 (VHF) & band 5 (UHF) live at 0x0A8 + band*16
        // with PA gain nibble bank[9] <= 63 and non-erased bias bytes.
        let vhf = &raw[0x0A8 + 2 * 16..0x0A8 + 3 * 16];
        let uhf = &raw[0x0A8 + 5 * 16..0x0A8 + 6 * 16];
        let pa_ok = |b: &[u8]| {
            b[9] <= 63 && b[..9].iter().all(|&v| v > 0 && v < 0xFF)
        };
        pa_ok(vhf) && pa_ok(uhf)
    }

    /// Translate a hardware-verified 512 B Quansheng UV-K10 Pro (`0x020000`) factory calibration
    /// sector into `out` in-place (avoiding a 512 B by-value stack return) and run `sanitize_in_place()`.
    pub fn from_k10pro_factory_into(raw: &[u8; 512], out: *mut Self) {
        #[inline(never)]
        fn copy_le_u16s(src: &[u8], dst: &mut [u16]) {
            for (i, slot) in dst.iter_mut().enumerate() {
                *slot = u16::from_le_bytes([src[i * 2], src[i * 2 + 1]]);
            }
        }
        #[inline(never)]
        fn expand_sql(pairs: &[u8], dst: &mut SquelchBandTable) {
            if pairs.iter().all(|&b| b == 0xFF) {
                return;
            }
            let tables: [&mut [u8; 16]; 6] = [
                &mut dst.open_rssi,
                &mut dst.close_rssi,
                &mut dst.open_noise,
                &mut dst.close_noise,
                &mut dst.close_glitch,
                &mut dst.open_glitch,
            ];
            const LVL0: [u8; 6] = [0, 0, 127, 127, 255, 255];
            for (i, tbl) in tables.into_iter().enumerate() {
                tbl[0] = LVL0[i];
                let clamp7 = i == 2 || i == 3;
                let base = pairs[2 * i];
                let step = pairs[2 * i + 1];
                for lvl in 1usize..=9 {
                    let v = base.wrapping_add(((lvl - 1) as u8).wrapping_mul(step));
                    tbl[lvl] = if clamp7 && v > 127 { 127 } else { v };
                }
            }
        }

        let block = unsafe {
            core::ptr::write_bytes(out as *mut u8, 0, 512);
            &mut *out
        };
        expand_sql(&raw[5 * 24..5 * 24 + 12], &mut block.squelch_uhf);
        expand_sql(&raw[2 * 24..2 * 24 + 12], &mut block.squelch_vhf);

        copy_le_u16s(&raw[5 * 24 + 16..], &mut block.rssi_uhf);
        copy_le_u16s(&raw[2 * 24 + 16..], &mut block.rssi_vhf);

        for b in 0..7 {
            let o = 0x0A8 + b * 16;
            block.tx_power[b].low.copy_from_slice(&raw[o..o + 3]);
            block.tx_power[b].mid.copy_from_slice(&raw[o + 3..o + 6]);
            block.tx_power[b].high.copy_from_slice(&raw[o + 6..o + 9]);
            block.tx_power[b]._pad[0] = raw[o + 9];
        }

        copy_le_u16s(&raw[0x118..], &mut block.battery_curve);
        copy_le_u16s(&raw[0x128..], &mut block.vox1_thresholds);
        copy_le_u16s(&raw[0x140..], &mut block.vox0_thresholds);

        block.mic_sensitivity.copy_from_slice(&raw[0x158..0x15D]);
        let xtal = i16::from_le_bytes([raw[0x160], raw[0x161]]);
        if xtal != -1 && xtal.unsigned_abs() <= 1000 {
            block.xtal_freq_low = xtal;
        }
        block._reserved_end[0] = raw[0x162];
        block._reserved_end[1] = raw[0x163];

        let _ = block.sanitize_in_place();
    }

    /// Translate a hardware-verified 512 B Quansheng UV-K10 Pro (`0x020000`) factory calibration
    /// sector into Farad's canonical 512 B `CalibrationBlock` and run `sanitize_in_place()`.
    pub fn from_k10pro_factory(raw: &[u8; 512]) -> Self {
        let mut out = core::mem::MaybeUninit::<Self>::uninit();
        Self::from_k10pro_factory_into(raw, out.as_mut_ptr());
        unsafe { out.assume_init() }
    }

    /// Battery calibration baseline constant at 7.60V (word 3).
    #[inline(always)]
    pub fn battery_calib_const(&self) -> u16 {
        self.battery_curve[3]
    }

    /// Battery voltage in millivolts calculated from raw ADC.
    #[inline(always)]
    pub fn battery_mv(&self, raw_adc: u16) -> u16 {
        calculate_battery_mv(raw_adc, self.battery_calib_const())
    }

    /// Battery remaining percentage (0..100) using 6-point curve interpolation.
    #[inline(always)]
    pub fn battery_percentage(&self, raw_adc: u16) -> u8 {
        let curve = self.battery_curve;
        calculate_battery_percentage(raw_adc, &curve)
    }

    /// Get calibrated VOX thresholds (VOX0 close threshold, VOX1 open threshold) for levels 1..10.
    pub fn get_vox_thresholds(&self, level: u8) -> (u16, u16) {
        if level == 0 {
            return (0, 0);
        }
        let idx = (level - 1).min(9) as usize;
        let v0 = self.vox0_thresholds[idx];
        let v1 = self.vox1_thresholds[idx];
        if v0 != 0 && v1 != 0 {
            (v0, v1)
        } else {
            const VOX0_X10: [u8; 10] = [80, 70, 60, 50, 40, 30, 22, 15, 10, 5];
            const VOX1_X10: [u8; 10] = [85, 75, 65, 55, 45, 35, 26, 18, 12, 7];
            ((VOX0_X10[idx] as u16) * 10, (VOX1_X10[idx] as u16) * 10)
        }
    }

    /// Get calibrated microphone gain in dB for levels 0..4 (or 1..5).
    pub fn get_mic_gain_db(&self, level: u8) -> u8 {
        let idx = level.min(4) as usize;
        self.mic_sensitivity[idx]
    }

    #[inline(always)]
    pub fn xtal_freq_low(&self) -> i16 {
        self.xtal_freq_low
    }

    #[inline(always)]
    pub fn lna_calib(&self) -> u16 {
        self.lna_calib & 0x01FF
    }

    #[inline(always)]
    pub fn mix_calib(&self) -> u16 {
        self.mix_calib & 0x01FF
    }

    #[inline(always)]
    pub fn volume_gain(&self) -> u8 {
        if self.volume_gain < 64 {
            self.volume_gain
        } else {
            58
        }
    }

    #[inline(always)]
    pub fn dac_gain(&self) -> u8 {
        self.dac_gain.min(15)
    }
}

pub const ACTIVE_CALIB_VALID: u8 = 1 << 0;
pub const ACTIVE_CALIB_BOUND: u8 = 1 << 1;
