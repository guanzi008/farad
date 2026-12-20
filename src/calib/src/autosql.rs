//! Auto-Squelch Noise-Floor Calibration & Squelch Bank Sanitization.

use crate::SquelchBandTable;

/// Single live BK4829 receiver noise-floor reading (`REG_67` RSSI, `REG_65` Noise, `REG_63` Glitch).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoiseFloorSample {
    pub rssi: u16,
    pub noise: u8,
    pub glitch: u8,
}

/// Failure reasons for autonomous noise-floor squelch self-calibration (`Auto-SQL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutoSqlError {
    /// Fewer than 8 samples provided (insufficient statistical confidence).
    TooFewSamples,
    /// Active carrier or unstable fading signal detected (refuses to corrupt squelch).
    SignalPresent,
}

/// Result of autonomous noise-floor squelch & S-meter self-calibration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AutoSqlResult {
    pub squelch: SquelchBandTable,
    pub rssi_th: [u16; 4],
    pub floor_rssi: u16,
    pub floor_noise: u8,
    pub floor_glitch: u8,
}

fn insertion_sort<T: Ord + Copy>(slice: &mut [T]) {
    let mut i = 1;
    while i < slice.len() {
        let key = slice[i];
        let mut j = i;
        while j > 0 && slice[j - 1] > key {
            slice[j] = slice[j - 1];
            j -= 1;
        }
        slice[j] = key;
        i += 1;
    }
}

/// Autonomous noise-floor squelch & S-meter self-calibration (`Auto-SQL`).
///
/// Uses order-statistic (trimmed median / IQR) filtering over up to 32 live BK4829 samples so:
/// - Impulsive EMI spikes (up to ~25% of samples) are rejected cleanly.
/// - Strong carriers (`floor_rssi > 150`) or unstable fading signals (`IQR > 24`) are rejected
///   with `Err(AutoSqlError::SignalPresent)` so squelch is never corrupted on an active channel.
/// - Adapts automatically to both 2025 (~74 floor) and 2026 (+8 dB LNA, ~90 floor) PCB revisions.
pub fn calibrate_squelch_from_noise_floor(
    samples: &[NoiseFloorSample],
    default_open0: u8,
) -> Result<AutoSqlResult, AutoSqlError> {
    let n = samples.len().min(32);
    if n < 8 {
        return Err(AutoSqlError::TooFewSamples);
    }
    let mut rssi = [0u16; 32];
    let mut noise = [0u8; 32];
    let mut glitch = [0u8; 32];
    for i in 0..n {
        rssi[i] = samples[i].rssi.min(511);
        noise[i] = samples[i].noise;
        glitch[i] = samples[i].glitch;
    }
    insertion_sort(&mut rssi[..n]);
    insertion_sort(&mut noise[..n]);
    insertion_sort(&mut glitch[..n]);

    let p25 = rssi[n / 4];
    let p75 = rssi[(n * 3) / 4];
    // Reject active carrier or heavy fading (IQR > 12 dB or median > -85 dBm)
    let floor_rssi = rssi[(n * 3) / 8]; // robust lower-median (rejects upward EMI bursts)
    if p75.saturating_sub(p25) > 24 || floor_rssi > 150 {
        return Err(AutoSqlError::SignalPresent);
    }

    let floor_noise = noise[n / 2].clamp(12, 110);
    let floor_glitch = glitch[n / 2].clamp(4, 120);

    let mut sq = SquelchBandTable {
        open_rssi: [0xFF; 16],
        close_rssi: [0xFF; 16],
        open_noise: [0xFF; 16],
        close_noise: [0xFF; 16],
        close_glitch: [0xFF; 16],
        open_glitch: [0xFF; 16],
    };

    // Level 0 = squelch open
    sq.open_rssi[0] = default_open0;
    sq.close_rssi[0] = default_open0.saturating_sub(5);
    sq.open_noise[0] = 90;
    sq.close_noise[0] = 100;
    sq.open_glitch[0] = 90;
    sq.close_glitch[0] = 100;

    let base_rssi = floor_rssi.min(200) as u8;
    for lvl in 1..=9usize {
        let l = lvl as u8;
        // Monotonic +3 count (1.5 dB) per squelch step with guaranteed 3-count open/close hysteresis
        let open_r = base_rssi.saturating_add(4).saturating_add(l * 3).min(245);
        sq.open_rssi[lvl] = open_r;
        sq.close_rssi[lvl] = open_r.saturating_sub(3);

        // Lower noise/glitch threshold = stricter squelch; close threshold slightly higher for hysteresis
        let open_n = floor_noise.saturating_sub(l * 3).max(8);
        sq.open_noise[lvl] = open_n;
        sq.close_noise[lvl] = open_n.saturating_add(4).min(125);

        let open_g = floor_glitch.saturating_sub(l * 2).max(2);
        sq.open_glitch[lvl] = open_g;
        sq.close_glitch[lvl] = open_g.saturating_add(3).min(125);
    }

    let rssi_th = [
        floor_rssi.saturating_add(6),
        floor_rssi.saturating_add(22),
        floor_rssi.saturating_add(46),
        floor_rssi.saturating_add(76),
    ];

    Ok(AutoSqlResult {
        squelch: sq,
        rssi_th,
        floor_rssi,
        floor_noise,
        floor_glitch,
    })
}

pub const CALIB_REPAIR_UHF_SQL: u8 = 1 << 0;
pub const CALIB_REPAIR_VHF_SQL: u8 = 1 << 1;
pub const CALIB_REPAIR_TX_POWER: u8 = 1 << 2;
pub const CALIB_REPAIR_BATTERY: u8 = 1 << 3;
pub const CALIB_REPAIR_XTAL: u8 = 1 << 4;
pub const CALIB_REPAIR_AUDIO: u8 = 1 << 5;

/// Safe maximum BK4829 REG_36 PA bias (conservative ceiling protecting 2026 higher-gain PA stages).
pub const SAFE_TX_PA_BIAS_MAX: u8 = 175;

pub(crate) fn sanitize_squelch_bank(bank: &mut SquelchBandTable, default_open0: u8) -> bool {
    // Detect real-world corruption seen on 3/9 K1/K5v3/K6 factory dumps where `0x000..0x00B`
    // was clobbered with battery ADC words (e.g. `FA 08 FC 08...`), erased `0xFF` pages, or
    // inverted RSSI / noise hysteresis thresholds.
    let mut bad = bank.open_rssi[0] > 0x60;
    for i in 1..=9 {
        if bank.open_rssi[i] == 0xFF
            || bank.close_rssi[i] >= 0xF0
            || bank.open_rssi[i] < bank.close_rssi[i]
            || (i > 1 && bank.open_rssi[i] < bank.open_rssi[i - 1])
            || bank.open_noise[i] > 127
            || bank.close_noise[i] > 127
            || bank.open_noise[i] > bank.close_noise[i]
        {
            bad = true;
            break;
        }
    }
    if !bad {
        return false;
    }
    bank.open_rssi[0] = default_open0;
    bank.close_rssi[0] = default_open0.saturating_sub(3);
    for i in 1..=9 {
        let base = if bank.close_rssi[i] < 0xF0 {
            bank.close_rssi[i]
        } else {
            0x50u8.saturating_add((i as u8) * 2)
        };
        bank.close_rssi[i] = base;
        bank.open_rssi[i] = base.saturating_add(3);

        // Enforce valid 7-bit noise thresholds with open_noise <= close_noise
        let mut on = bank.open_noise[i];
        let mut cn = bank.close_noise[i];
        if on > 127 || cn > 127 || on > cn {
            on = 62u8.saturating_sub((i as u8) * 4);
            cn = on.saturating_add(4).min(127);
        }
        bank.open_noise[i] = on;
        bank.close_noise[i] = cn;
    }
    true
}

