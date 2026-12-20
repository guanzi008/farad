//! Host unit tests for silicon calibration layouts, auto-squelch, and ActiveCalib.

use super::*;

#[test]
fn test_calibration_block_size() {
    assert_eq!(core::mem::size_of::<CalibrationBlock>(), 512);
    assert_eq!(core::mem::size_of::<SquelchBandTable>(), 96);
    assert_eq!(core::mem::size_of::<BandTxPower>(), 16);
}

#[test]
fn test_battery_percentage_interpolation() {
    let curve = [1438, 2050, 2138, 2227, 2314, 2600];
    assert_eq!(calculate_battery_percentage(1400, &curve), 0);
    assert_eq!(calculate_battery_percentage(1438, &curve), 0);
    assert_eq!(calculate_battery_percentage(2050, &curve), 20);
    assert_eq!(calculate_battery_percentage(2227, &curve), 60);
    assert_eq!(calculate_battery_percentage(2600, &curve), 100);
    assert_eq!(calculate_battery_percentage(2700, &curve), 100);
}

#[test]
fn test_tx_power_interpolation() {
    // Band 2: 137..174 MHz, lower 137M, mid 155.5M, upper 174M
    let bias = calculate_tx_power(
        50,
        75,
        100,
        137_000_000,
        155_500_000,
        174_000_000,
        137_000_000,
    );
    assert_eq!(bias, 50);
    let bias = calculate_tx_power(
        50,
        75,
        100,
        137_000_000,
        155_500_000,
        174_000_000,
        155_500_000,
    );
    assert_eq!(bias, 75);
    let bias = calculate_tx_power(
        50,
        75,
        100,
        137_000_000,
        155_500_000,
        174_000_000,
        174_000_000,
    );
    assert_eq!(bias, 100);
}

#[test]
fn test_rssi_and_vox_calibration() {
    let mut cal: CalibrationBlock = unsafe { core::mem::zeroed() };
    cal.rssi_vhf = [50, 100, 150, 200];
    cal.vox0_thresholds[0] = 780;
    cal.vox1_thresholds[0] = 820;

    assert_eq!(cal.get_vox_thresholds(1), (780, 820));
    assert_eq!(cal.get_vox_thresholds(2), (700, 750)); // fallback

    // Below point 0
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 40), -128);
    // At point 0
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 50), -123);
    // At point 1
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 100), -107);
    // Midpoint between 0 and 1
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 75), -115);
    // At point 3
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 200), -73);
}

#[test]
fn test_non_monotonic_and_flat_curves_do_not_underflow() {
    let non_mono_battery = [1400, 2200, 1800, 2300, 2400, 2600];
    assert_eq!(calculate_battery_percentage(1900, &non_mono_battery), 12);
    let flat_battery = [1400, 2000, 2000, 2000, 2400, 2600];
    assert_eq!(calculate_battery_percentage(2200, &flat_battery), 70);

    let mut cal: CalibrationBlock = unsafe { core::mem::zeroed() };
    cal.rssi_vhf = [50, 140, 100, 200];
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 110), -113);
    cal.rssi_vhf = [50, 100, 100, 200];
    assert_eq!(cal.raw_rssi_to_dbm(144_000_000, 150), -78);
}

#[test]
fn test_sanitize_repairs_corrupted_uhf_sql_and_erased_fields() {
    // 1. Real-world QK1825100500011.dat corruption: 0x000..0x00B clobbered with battery ADC words
    let mut raw = [0xFFu8; 512];
    let mut cal = *CalibrationBlock::from_bytes(&raw);
    cal.squelch_uhf.open_rssi[..12].copy_from_slice(&[
        0xFA, 0x08, 0xFC, 0x08, 0x4C, 0x08, 0xA0, 0x08, 0xFA, 0x08, 0x28, 0x0A,
    ]);
    cal.squelch_uhf.close_rssi[..10]
        .copy_from_slice(&[0x05, 0x50, 0x52, 0x54, 0x56, 0x58, 0x5A, 0x5C, 0x5F, 0x62]);
    cal.squelch_vhf.open_rssi[..10]
        .copy_from_slice(&[0x32, 0x58, 0x5B, 0x5E, 0x60, 0x63, 0x65, 0x67, 0x69, 0x6B]);
    cal.squelch_vhf.close_rssi[..10]
        .copy_from_slice(&[0x28, 0x55, 0x58, 0x5B, 0x5D, 0x60, 0x62, 0x64, 0x66, 0x68]);
    cal.squelch_vhf.open_noise[..10].copy_from_slice(&[64, 58, 54, 50, 46, 42, 38, 34, 30, 26]);
    cal.squelch_vhf.close_noise[..10]
        .copy_from_slice(&[68, 62, 58, 54, 50, 46, 42, 38, 34, 30]);
    cal.battery_curve = [1438, 2037, 2124, 2210, 2298, 2600];
    cal.xtal_freq_low = -1; // erased 0xFFFF as seen on QK1026040008535.dat
    cal.volume_gain = 55;
    cal.dac_gain = 14;

    let mask = cal.sanitize_in_place();
    assert_ne!(mask & CALIB_REPAIR_UHF_SQL, 0);
    assert_eq!(
        mask & CALIB_REPAIR_VHF_SQL,
        0,
        "intact VHF squelch must not be modified"
    );
    assert_ne!(
        mask & CALIB_REPAIR_TX_POWER,
        0,
        "erased 0xFF TX PA bias must be clamped"
    );
    assert_ne!(
        mask & CALIB_REPAIR_XTAL,
        0,
        "erased -1 XTAL must reset to 0"
    );
    assert_eq!(cal.xtal_freq_low, 0);
    // UHF squelch-open reconstructed cleanly from intact close_rssi + 3
    let sq = cal.get_squelch_thresholds(433_500_000, 3);
    assert_eq!(sq.close_rssi, 0x54);
    assert_eq!(sq.open_rssi, 0x57);
    // Safe PA bias ceiling protects 2026 higher-gain PA stages
    assert!(cal.get_tx_power_bias(433_500_000, 2) <= SAFE_TX_PA_BIAS_MAX);

    // 2. Completely blank 0xFF calibration block repairs all subsystems safely
    raw.fill(0xFF);
    let blank = CalibrationBlock::from_bytes_mut(&mut raw);
    let blank_mask = blank.sanitize_in_place();
    assert_eq!(
        blank_mask,
        CALIB_REPAIR_UHF_SQL
            | CALIB_REPAIR_VHF_SQL
            | CALIB_REPAIR_TX_POWER
            | CALIB_REPAIR_BATTERY
            | CALIB_REPAIR_XTAL
            | CALIB_REPAIR_AUDIO
    );
    assert_eq!(blank.battery_curve[3], 2210);
    assert_eq!(blank.volume_gain, 55);
    assert_eq!(blank.dac_gain, 14);
}

#[test]
fn test_vrefint_calibrationless_battery_and_auto_sql_self_calibration() {
    // 1. Calibrationless VREFINT-anchored battery voltage compensates for LDO rail droop
    assert_eq!(calculate_battery_mv_vrefint(2227, 3300), 7600);
    let under_droop = calculate_battery_mv_vrefint(2371, 3100);
    assert!(
        (7595..=7605).contains(&under_droop),
        "expected ~7600 mV, got {under_droop}"
    );
    assert_eq!(calculate_battery_mv_vrefint(0, 3300), 0);

    // 2. Auto-SQL adapts cleanly to both 2025 (~74 floor) and 2026 (+8 dB LNA, ~90 floor) boards
    //    AND rejects 3 huge impulsive EMI spikes out of 16 readings
    let mut samples_2025 = [NoiseFloorSample {
        rssi: 74,
        noise: 48,
        glitch: 22,
    }; 16];
    samples_2025[2].rssi = 230; // EMI spike
    samples_2025[9].rssi = 210; // EMI spike
    samples_2025[14].rssi = 240; // EMI spike
    let res25 = calibrate_squelch_from_noise_floor(&samples_2025, 0x0A).unwrap();
    assert_eq!(res25.floor_rssi, 74);
    assert_eq!(res25.squelch.open_rssi[1], 81);
    assert_eq!(res25.squelch.close_rssi[1], 78);
    assert_eq!(res25.squelch.open_rssi[9], 105);
    assert_eq!(res25.squelch.close_rssi[9], 102);

    let samples_2026 = [NoiseFloorSample {
        rssi: 90,
        noise: 46,
        glitch: 20,
    }; 16];
    let res26 = calibrate_squelch_from_noise_floor(&samples_2026, 0x0A).unwrap();
    assert_eq!(res26.floor_rssi, 90);
    assert_eq!(res26.squelch.open_rssi[1], 97);
    assert_eq!(res26.squelch.open_rssi[9], 121);
    assert!(res26.squelch.open_rssi[5] > res25.squelch.open_rssi[5]);

    // 3. Refuses to calibrate on an active strong carrier or fading signal
    let carrier = [NoiseFloorSample {
        rssi: 180,
        noise: 10,
        glitch: 4,
    }; 16];
    assert_eq!(
        calibrate_squelch_from_noise_floor(&carrier, 0x0A),
        Err(AutoSqlError::SignalPresent)
    );
    let mut fading = [NoiseFloorSample {
        rssi: 70,
        noise: 45,
        glitch: 20,
    }; 16];
    for s in fading.iter_mut().skip(8) {
        s.rssi = 115;
    }
    assert_eq!(
        calibrate_squelch_from_noise_floor(&fading, 0x0A),
        Err(AutoSqlError::SignalPresent)
    );
    assert_eq!(
        calibrate_squelch_from_noise_floor(&samples_2026[..4], 0x0A),
        Err(AutoSqlError::TooFewSamples)
    );
}

#[test]
fn fuzz_calib_sanitizer_autosql_and_vrefint() {
    extern crate std;
    let scale: usize = std::env::var("KERN_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .clamp(1, 200);
    let iters = 1_000 * scale;
    let mut rng: u64 = 0xC41B_5AFE_1234_5678;
    let mut next_u64 = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };

    for i in 0..iters {
        // 1. Adversarial 512-byte EEPROM blob -> sanitize_in_place() must NEVER panic and
        // must enforce hardware safety invariants on every field.
        let mut raw = [0u8; 512];
        match i % 5 {
            0 => raw.fill(0xFF),
            1 => raw.fill(0x00),
            2 => {
                for b in raw.iter_mut() {
                    *b = (next_u64() & 0xFF) as u8;
                }
                // Simulate K1 factory battery-ADC clobber on 0x000..0x00B
                for chunk in raw[0..12].chunks_exact_mut(2) {
                    chunk.copy_from_slice(&2150u16.to_le_bytes());
                }
            }
            _ => {
                for b in raw.iter_mut() {
                    *b = (next_u64() & 0xFF) as u8;
                }
            }
        }
        let mut block = *CalibrationBlock::from_bytes(&raw);
        let _report = block.sanitize_in_place();

        // Post-sanitization invariants: strictly monotonic squelch & valid PA/battery/mic
        for lvl in 1..=9 {
            let th_v = block.get_squelch_thresholds(145_000_000, lvl);
            let th_u = block.get_squelch_thresholds(435_000_000, lvl);
            assert!(th_v.open_rssi >= th_v.close_rssi);
            assert!(th_u.open_rssi >= th_u.close_rssi);
            assert!(th_v.open_noise <= th_v.close_noise);
            assert!(th_u.open_noise <= th_u.close_noise);
        }
        let mv = block.battery_mv((next_u64() & 0x0FFF) as u16);
        assert!(mv <= 25_000);
        let freq = (next_u64() % 1_300_000_000) as u32;
        let _ = block.raw_rssi_to_dbm(freq, (next_u64() & 0x01FF) as u16);

        // 2. Adversarial VREFINT battery voltage (never panics on 0/4095/extreme VDDA)
        let _ = calculate_battery_mv_vrefint(
            (next_u64() & 0x0FFF) as u16,
            (next_u64() & 0x1FFF) as u16,
        );

        // 3. Adversarial Auto-SQL order-statistic fuzzer
        let mut samples = [NoiseFloorSample {
            rssi: 0,
            noise: 0,
            glitch: 0,
        }; 16];
        for s in samples.iter_mut() {
            s.rssi = (next_u64() & 0xFF) as u16;
            s.noise = (next_u64() & 0x7F) as u8;
            s.glitch = (next_u64() & 0xFF) as u8;
        }
        if let Ok(res) = calibrate_squelch_from_noise_floor(&samples, (next_u64() & 0x1F) as u8)
        {
            for l in 1..=9 {
                assert!(res.squelch.open_rssi[l] >= res.squelch.close_rssi[l]);
                assert!(res.squelch.open_noise[l] <= res.squelch.close_noise[l]);
            }
        }
    }
}

#[test]
fn active_calib_nominal_valid_and_degraded_states() {
    let mut active = ActiveCalib::empty();
    active.load_nominal(435_000_000, 4, 0);
    assert!(active.is_valid());
    assert!(!active.is_device_bound());
    assert_eq!(active.state(), CalibState::Nominal);
    assert!(active.sql_open_rssi > active.sql_close_rssi);
    assert!(active.sql_open_noise < active.sql_close_noise);

    #[repr(align(4))]
    struct Aligned512([u8; 512]);
    let mut raw = Aligned512([0xFFu8; 512]);
    let block = CalibrationBlock::from_bytes_mut(&mut raw.0);
    let repaired = block.sanitize_in_place();
    assert_ne!(repaired, 0);
    active.load_from_block(block, 145_500_000, 3, 0, true, repaired);
    assert_eq!(active.state(), CalibState::Degraded);
    assert_eq!(active.repaired_mask, repaired);

    let clean = block.sanitize_in_place();
    assert_eq!(clean, 0);
    active.load_from_block(block, 145_500_000, 3, 0, true, clean);
    assert_eq!(active.state(), CalibState::Valid);
}

#[test]
fn k10pro_factory_calibration_detection_and_translation() {
    let mut raw = [0xFFu8; 512];
    // Real K10 Pro factory battery curve from stock 8.02 snapshot (0x20118)
    let batt: [u16; 6] = [1500, 2129, 2293, 2458, 2628, 2800];
    for (i, &v) in batt.iter().enumerate() {
        raw[0x118 + i * 2..0x11A + i * 2].copy_from_slice(&v.to_le_bytes());
    }
    // Band 2 (VHF) & Band 5 (UHF) linear (base, step) squelch pairs + RSSI S-meter
    for band in [2usize, 5usize] {
        let o = band * 24;
        // open_rssi(100,+8), close_rssi(90,+8), open_noise(60,-3), close_noise(70,-3), close_glitch(20,0), open_glitch(10,0)
        raw[o..o + 12].copy_from_slice(&[100, 8, 90, 8, 60, 253, 70, 253, 20, 0, 10, 0]);
        for (i, &r) in [140u16, 170, 210, 250].iter().enumerate() {
            raw[o + 16 + i * 2..o + 18 + i * 2].copy_from_slice(&r.to_le_bytes());
        }
    }
    // TX PA bias at 0x0A8 + band*16 with bank[9] PA gain nibble = 0x3A (58)
    for band in 0..7usize {
        let o = 0x0A8 + band * 16;
        raw[o..o + 9].copy_from_slice(&[30, 32, 34, 60, 62, 64, 110, 114, 118]);
        raw[o + 9] = 58;
    }
    // Mic gain (0x158), XTAL trim = -42 (0x160), Si4732 REFCLK = 32772 Hz (0x162)
    raw[0x158..0x15D].copy_from_slice(&[4, 8, 12, 16, 20]);
    raw[0x160..0x162].copy_from_slice(&(-42i16).to_le_bytes());
    raw[0x162..0x164].copy_from_slice(&32772u16.to_le_bytes());

    assert!(CalibrationBlock::is_k10pro_factory_layout(&raw));
    let blk = CalibrationBlock::from_k10pro_factory(&raw);
    assert_eq!(blk.battery_curve, batt);
    assert_eq!(blk.xtal_freq_low, -42);
    assert_eq!(blk.si4732_refclk_hz(), 32772);
    assert_eq!(blk.pa_gain_nibble(145_500_000), Some(58));
    assert_eq!(blk.pa_gain_nibble(435_000_000), Some(58));
    assert_eq!(blk.mic_sensitivity, [4, 8, 12, 16, 20]);
    let sql_v = blk.get_squelch_thresholds(145_500_000, 3);
    assert_eq!(sql_v.open_rssi, 116); // 100 + 2*8
    assert_eq!(sql_v.close_rssi, 106); // 90 + 2*8
    assert_eq!(sql_v.open_noise, 54); // 60 - 2*3
    assert_eq!(sql_v.close_noise, 64); // 70 - 2*3

    // Declarative normalize_factory_calib & auto-detect round-trip
    let mut k10_buf = raw;
    assert_eq!(
        normalize_any_factory_calib(&mut k10_buf),
        Some(FactoryCalibFormat::QuanshengK10Pro)
    );
    assert!(CalibrationBlock::is_k1_factory_layout(&k10_buf));
    assert_eq!(
        u16::from_le_bytes([k10_buf[0x146], k10_buf[0x147]]),
        batt[3]
    );

    // Erased flash sector must be rejected by both formats
    let mut blank = [0xFFu8; 512];
    assert_eq!(normalize_any_factory_calib(&mut blank), None);
}
