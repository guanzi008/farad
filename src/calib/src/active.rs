//! 64-Byte Active-Band Runtime Calibration Cache (`ActiveCalib`) & `CalibState`.

use crate::{
    ACTIVE_CALIB_BOUND, ACTIVE_CALIB_VALID, CALIB_BAND_LIMITS, CalibrationBlock, SquelchThresholds,
    calculate_tx_power, get_band_index,
};

/// Honest provenance/health state of the active runtime calibration (`ActiveCalib`).
///
/// Inspired by `specs/CALIBRATION.md`: a radio with no factory calibration operates in
/// `Nominal` state (never fabricating a fake factory file on flash), and a factory block
/// that required in-place safety repairs honestly reports `Degraded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CalibState {
    /// Clean, validated device calibration loaded from flash.
    Valid = 0,
    /// Factory calibration loaded, but one or more corrupted/erased fields were repaired.
    Degraded = 1,
    /// No valid device calibration present; running on safe nominal engineering defaults.
    Nominal = 2,
}

impl CalibState {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Valid,
            1 => Self::Degraded,
            _ => Self::Nominal,
        }
    }
}

/// 64-byte (`2^6`) active-band runtime calibration cache resident in SRAM.
///
/// Replaces keeping the full 512-byte `/sys/calib.dat` permanently in RAM (`-448 B` SRAM).
/// Reloaded from `/sys/calib.dat` via `KERNEL_IO_SCRATCH` on boot, band crossing, or commit.
#[derive(Debug, Clone, Copy)]
#[repr(C, align(4))]
pub struct ActiveCalib {
    // ── Hot 1-byte scalars & tables (0..26: 1-insn Thumb-1 ldrb/strb #imm5) ──
    pub flags: u8,               // 0 (1 B: ACTIVE_CALIB_VALID | ACTIVE_CALIB_BOUND)
    pub band_idx: u8,            // 1 (1 B)
    pub squelch_lvl: u8,         // 2 (1 B)
    pub vox_lvl: u8,             // 3 (1 B)
    pub volume_gain: u8,         // 4 (1 B)
    pub dac_gain: u8,            // 5 (1 B)
    pub sql_open_rssi: u8,       // 6 (1 B)
    pub sql_close_rssi: u8,      // 7 (1 B)
    pub sql_open_noise: u8,      // 8 (1 B)
    pub sql_close_noise: u8,     // 9 (1 B)
    pub sql_open_glitch: u8,     // 10 (1 B)
    pub sql_close_glitch: u8,    // 11 (1 B)
    pub mic_gain_table: [u8; 5], // 12..17 (5 B)
    pub tx_power: [[u8; 3]; 3],  // 17..26 (9 B: low/mid/high 3-point PA bias for active band)
    // ── 2-byte scalars & tables (26..56: 1-insn Thumb-1 ldrh/strh #imm5) ────
    pub xtal_trim: i16,          // 26..28 (2 B)
    pub lna_calib: u16,          // 28..30 (2 B)
    pub mix_calib: u16,          // 30..32 (2 B)
    pub vox_open: u16,           // 32..34 (2 B)
    pub vox_close: u16,          // 34..36 (2 B)
    pub rssi_th: [u16; 4],       // 36..44 (8 B)
    pub battery_curve: [u16; 6], // 44..56 (12 B)
    pub state: u8,               // 56 (1 B: CalibState as u8)
    pub repaired_mask: u8,       // 57 (1 B: CALIB_REPAIR_* bitmask)
    pub _pad: [u8; 6],           // 58..64 (6 B)
}

const _: () = {
    assert!(core::mem::size_of::<ActiveCalib>() == 64);
    assert!(core::mem::align_of::<ActiveCalib>() == 4);
};

impl ActiveCalib {
    pub const fn empty() -> Self {
        Self {
            battery_curve: [1438, 2050, 2138, 2227, 2314, 2600],
            rssi_th: [110, 120, 130, 140],
            vox_open: 0,
            vox_close: 0,
            xtal_trim: 0,
            lna_calib: 0,
            mix_calib: 0,
            sql_open_rssi: 0,
            sql_close_rssi: 0,
            sql_open_noise: 127,
            sql_close_noise: 127,
            sql_open_glitch: 255,
            sql_close_glitch: 255,
            tx_power: [[50, 50, 50], [100, 100, 100], [140, 140, 140]],
            mic_gain_table: [8, 14, 19, 24, 30],
            volume_gain: 55,
            dac_gain: 14,
            band_idx: 2,
            squelch_lvl: 3,
            vox_lvl: 0,
            flags: 0,
            state: CalibState::Nominal as u8,
            repaired_mask: 0,
            _pad: [0; 6],
        }
    }

    /// Populate this 64-byte active cache with honest `CalibState::Nominal` defaults
    /// (eliminates the 512 B ROM fallback blob).
    pub fn load_nominal(&mut self, freq_hz: u32, squelch_lvl: u8, vox_lvl: u8) {
        *self = Self::empty();
        self.band_idx = get_band_index(freq_hz) as u8;
        let lvl = squelch_lvl.min(9);
        let sq = self.squelch_thresholds(lvl);
        self.sql_open_rssi = sq.open_rssi as u8;
        self.sql_close_rssi = sq.close_rssi as u8;
        self.sql_open_noise = sq.open_noise as u8;
        self.sql_close_noise = sq.close_noise as u8;
        self.sql_open_glitch = sq.open_glitch as u8;
        self.sql_close_glitch = sq.close_glitch as u8;
        self.squelch_lvl = lvl;
        self.vox_lvl = vox_lvl.min(10);
        self.state = CalibState::Nominal as u8;
        self.flags = ACTIVE_CALIB_VALID;
    }

    /// Populate this 64-byte active cache from a transient 512-byte `CalibrationBlock`.
    pub fn load_from_block(
        &mut self,
        block: &CalibrationBlock,
        freq_hz: u32,
        squelch_lvl: u8,
        vox_lvl: u8,
        bound: bool,
        repaired_mask: u8,
    ) {
        let band = get_band_index(freq_hz);
        let sq = block.get_squelch_thresholds(freq_hz, squelch_lvl);
        let (v0, v1) = block.get_vox_thresholds(vox_lvl);
        let tp = block.tx_power[band];
        self.battery_curve = block.battery_curve;
        self.rssi_th = block.get_rssi_thresholds(freq_hz);
        self.vox_close = v0;
        self.vox_open = v1;
        self.xtal_trim = block.xtal_freq_low();
        self.lna_calib = block.lna_calib();
        self.mix_calib = block.mix_calib();
        self.sql_open_rssi = sq.open_rssi as u8;
        self.sql_close_rssi = sq.close_rssi as u8;
        self.sql_open_noise = sq.open_noise as u8;
        self.sql_close_noise = sq.close_noise as u8;
        self.sql_open_glitch = sq.open_glitch as u8;
        self.sql_close_glitch = sq.close_glitch as u8;
        self.tx_power = [tp.low, tp.mid, tp.high];
        self.mic_gain_table = block.mic_sensitivity;
        self.volume_gain = block.volume_gain();
        self.dac_gain = block.dac_gain();
        self.band_idx = band as u8;
        self.squelch_lvl = squelch_lvl.min(9);
        self.vox_lvl = vox_lvl.min(10);
        self.repaired_mask = repaired_mask;
        self.state = if repaired_mask != 0 {
            CalibState::Degraded as u8
        } else {
            CalibState::Valid as u8
        };
        self.flags = ACTIVE_CALIB_VALID | if bound { ACTIVE_CALIB_BOUND } else { 0 };
    }

    #[inline(always)]
    pub const fn state(&self) -> CalibState {
        CalibState::from_u8(self.state)
    }

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        (self.flags & ACTIVE_CALIB_VALID) != 0
    }

    #[inline(always)]
    pub const fn is_device_bound(&self) -> bool {
        (self.flags & ACTIVE_CALIB_BOUND) != 0
    }

    #[inline(always)]
    pub const fn battery_calib_const(&self) -> u16 {
        self.battery_curve[3]
    }

    #[inline(always)]
    pub const fn battery_curve(&self) -> [u16; 6] {
        self.battery_curve
    }

    #[inline(always)]
    pub const fn xtal_freq_low(&self) -> i16 {
        self.xtal_trim
    }

    #[inline(always)]
    pub const fn volume_gain(&self) -> u8 {
        if self.volume_gain < 64 {
            self.volume_gain
        } else {
            58
        }
    }

    #[inline(always)]
    pub const fn dac_gain(&self) -> u8 {
        if self.dac_gain <= 15 {
            self.dac_gain
        } else {
            15
        }
    }

    #[inline(always)]
    pub const fn mic_gain_db(&self, level: u8) -> u8 {
        let idx = if level < 5 { level as usize } else { 4 };
        self.mic_gain_table[idx]
    }

    pub fn squelch_thresholds(&self, level: u8) -> SquelchThresholds {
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
        if level == self.squelch_lvl && self.is_valid() {
            return SquelchThresholds {
                open_rssi: self.sql_open_rssi as u16,
                close_rssi: self.sql_close_rssi as u16,
                open_noise: self.sql_open_noise as u16,
                close_noise: self.sql_close_noise as u16,
                open_glitch: self.sql_open_glitch as u16,
                close_glitch: self.sql_close_glitch as u16,
            };
        }
        // Fallback linear curve when level differs from cached level.
        let lvl = level.min(9) as u16;
        let open_rssi = 70 + lvl * 10;
        SquelchThresholds {
            open_rssi,
            close_rssi: open_rssi.saturating_sub(6),
            open_noise: 65u16.saturating_sub(lvl * 4),
            close_noise: 75u16.saturating_sub(lvl * 4),
            open_glitch: 40u16.saturating_sub(lvl * 3),
            close_glitch: 55u16.saturating_sub(lvl * 3),
        }
    }

    pub fn tx_power_bias(&self, freq_hz: u32, power_level: u8) -> u8 {
        let band = (self.band_idx as usize).min(6);
        let (lower, middle, upper) = CALIB_BAND_LIMITS[band];
        let p = (power_level as usize).min(2);
        let txp = self.tx_power[p];
        calculate_tx_power(txp[0], txp[1], txp[2], lower, middle, upper, freq_hz)
    }

    #[inline(always)]
    pub fn raw_rssi_to_dbm(&self, raw: u16) -> i16 {
        CalibrationBlock::rssi_to_dbm_with_table(self.rssi_th, raw)
    }
}

