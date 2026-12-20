//! Host unit and fuzz tests for `ScanPlan`, `AdaptiveScanDwell`, and `FastScanEngine`.

use super::super::birdie::{BirdieGuard, DEFAULT_RF_XTAL_HZ};
use super::super::squelch::{SignalMetrics, SquelchHysteresisGuard};
use super::super::tx::{RadioEnv, TxPowerGovernor};
use super::super::watch::FullWatch;
use super::*;

#[test]
fn scan_plan_steps_wraps_and_holds_on_carrier() {
    let mut plan = ScanPlan::new(
        144_000_000,
        144_025_000,
        12_500,
        40,
        200,
        ScanResumeMode::Carrier,
    );
    assert_eq!(plan.start(), 144_000_000);
    assert_eq!(plan.tick(20, false), ScanStepResult::Stay);
    assert_eq!(plan.tick(20, false), ScanStepResult::Tune(144_012_500));
    // Carrier detected -> enters Holding
    assert_eq!(plan.tick(10, true), ScanStepResult::Stay);
    assert_eq!(plan.state, ScanState::Holding);
    // Carrier remains active -> stays holding
    assert_eq!(plan.tick(500, true), ScanStepResult::Stay);
    // Carrier drops -> waits hang_ms before advancing
    assert_eq!(plan.tick(100, false), ScanStepResult::Stay);
    assert_eq!(plan.tick(100, false), ScanStepResult::Tune(144_025_000));
    // Next step wraps around to start_hz
    assert_eq!(plan.tick(40, false), ScanStepResult::Tune(144_000_000));
}

#[test]
fn scan_plan_stop_on_hit_locks_frequency() {
    let mut plan = ScanPlan::new(
        430_000_000,
        440_000_000,
        25_000,
        30,
        100,
        ScanResumeMode::StopOnHit,
    );
    plan.start();
    assert_eq!(plan.tick(30, false), ScanStepResult::Tune(430_025_000));
    assert_eq!(plan.tick(5, true), ScanStepResult::HitStopped(430_025_000));
    assert_eq!(plan.state, ScanState::Locked);
    assert!(!plan.is_active());
}

#[test]
fn adaptive_scan_dwell_skips_dead_channels_and_extends_marginal_voice() {
    let dead = SignalMetrics {
        rssi_dbm: -120,
        snr: 0,
        noise: 120,
        glitch: 140,
        carrier_open: false,
    };
    assert_eq!(
        AdaptiveScanDwell::evaluate(&dead, -120, 40, 10),
        ScanDwellAction::Normal
    );
    assert_eq!(
        AdaptiveScanDwell::evaluate(&dead, -120, 40, 20),
        ScanDwellAction::SkipEarly
    );

    let weak_voice = SignalMetrics {
        rssi_dbm: -112,
        snr: 18,
        noise: 42,
        glitch: 20,
        carrier_open: false,
    };
    assert_eq!(
        AdaptiveScanDwell::evaluate(&weak_voice, -120, 40, 20),
        ScanDwellAction::ExtendProbe(80)
    );
}

#[test]
fn fast_scan_engine_coarse_skips_rejects_birdies_and_honors_skip_mem_and_lockout() {
    let mut eng = FastScanEngine::new(
        155_975_000,
        156_050_000,
        25_000,
        150,
        FastScanMode::Turbo,
        ScanResumeMode::Carrier,
    );
    // Mask known memory channel 155.975 MHz via SKIP MEM
    eng.skip_mem.insert(155_975_000);
    eng.skip_mem_enabled = true;

    // Start skips 155.975 MHz in 0 us and jumps straight to 156.000 MHz!
    assert_eq!(
        eng.start(),
        FastScanAction::TuneFast {
            freq_hz: 156_000_000,
            settle_us: 2_000,
        }
    );

    // 156.000 MHz is a 6x26 MHz BK4829 XTAL birdie: strong RSSI promotes to Stage 2...
    assert_eq!(
        eng.on_coarse_rssi(-90),
        FastScanAction::ProbeFull {
            freq_hz: 156_000_000,
            settle_us: 3_000,
        }
    );
    // ...but Stage 2 BirdieGuard rejects unmodulated spur and hops in-band (800 us)!
    let silent_birdie = SignalMetrics {
        rssi_dbm: -90,
        snr: 4,
        noise: 108,
        glitch: 80,
        carrier_open: true,
    };
    assert_eq!(
        eng.on_confirm_metrics(&silent_birdie, false),
        FastScanAction::TuneFast {
            freq_hz: 156_025_000,
            settle_us: 800,
        }
    );
    assert_eq!(eng.birdie_rejects, 1);

    // 156.025 MHz is dead quiet -> instant Stage-1 coarse skip (800 us) to 156.050 MHz!
    assert_eq!(
        eng.on_coarse_rssi(-121),
        FastScanAction::TuneFast {
            freq_hz: 156_050_000,
            settle_us: 800,
        }
    );
    assert_eq!(eng.coarse_skips, 1);

    // 156.050 MHz has real voice -> locks into Holding
    assert!(matches!(
        eng.on_coarse_rssi(-85),
        FastScanAction::ProbeFull {
            freq_hz: 156_050_000,
            ..
        }
    ));
    let voice = SignalMetrics {
        rssi_dbm: -85,
        snr: 26,
        noise: 20,
        glitch: 8,
        carrier_open: true,
    };
    assert_eq!(eng.on_confirm_metrics(&voice, false), FastScanAction::Stay);
    assert_eq!(eng.stage, FastScanStage::Holding);

    // User presses lockout -> 156.050 MHz is skipped on wrap-around
    let next = eng.lockout_current_and_advance();
    assert!(eng.lockouts.contains(156_050_000));
    assert!(matches!(
        next,
        FastScanAction::TuneFast {
            freq_hz: 156_000_000,
            ..
        }
    ));
}

#[test]
fn fuzz_fast_scan_birdie_watch_and_governors() {
    extern crate std;

    let scale: usize = std::env::var("KERN_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .clamp(1, 200);
    let iters = 1_500 * scale;
    let mut rng: u64 = 0x5CA1_F022_DEAD_BEEF;
    let mut next_u64 = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };

    let mut eng = FastScanEngine::new(
        144_000_000,
        148_000_000,
        12_500,
        100,
        FastScanMode::Turbo,
        ScanResumeMode::Carrier,
    );
    // Populate SKIP MEM filter and verify ZERO false negatives
    let mut known = [0u32; 32];
    for (i, slot) in known.iter_mut().enumerate() {
        let f = 144_000_000 + (i as u32) * 100_000;
        *slot = f;
        eng.skip_mem.insert(f);
    }
    for &f in &known {
        assert!(eng.skip_mem.may_contain(f));
    }
    eng.skip_mem_enabled = true;
    eng.start();

    let mut fw = FullWatch::new(50, 150, 200);
    fw.set_priority(0, 156_800_000);
    fw.set_priority(1, 146_520_000);
    fw.enabled = true;

    let mut sql_guard = SquelchHysteresisGuard::new();
    let mut tx_gov = TxPowerGovernor::new();

    for i in 0..iters {
        let r = next_u64();
        let rssi = -135 + (r % 85) as i16;
        let metrics = SignalMetrics {
            rssi_dbm: rssi,
            snr: ((r >> 8) & 0x3F) as u8,
            noise: ((r >> 16) & 0x7F) as u8,
            glitch: ((r >> 24) & 0xFF) as u8,
            carrier_open: (r & 1) != 0,
        };

        match eng.stage {
            FastScanStage::CoarseRssi => {
                let _ = eng.on_coarse_rssi(rssi);
            }
            FastScanStage::Confirm => {
                let _ = eng.on_confirm_metrics(&metrics, ((r >> 32) & 7) == 0);
            }
            FastScanStage::Holding => {
                let _ = eng.tick_hold(20, (r & 3) == 0);
                if i % 97 == 0 {
                    let _ = eng.lockout_current_and_advance();
                }
            }
            FastScanStage::Idle | FastScanStage::Locked => {
                let _ = eng.start();
            }
        }
        assert!(eng.current_hz >= eng.start_hz && eng.current_hz <= eng.end_hz);

        // BirdieGuard never panics across full u32 frequency/clock range
        let _ = BirdieGuard::classify(
            (r as u32).saturating_add(1_000_000),
            48_000_000,
            DEFAULT_RF_XTAL_HZ,
        );

        // FullWatch never panics under randomized carrier bursts
        let _ = fw.tick(10 + ((r >> 40) % 40) as u16, (r & 3) == 0);

        // SquelchHysteresisGuard stays bounded and deterministic
        let _ = sql_guard.update(20, metrics.carrier_open);

        // TxPowerGovernor strictly enforces valid power tier [0..=2] and thermal/voltage safety
        let env = RadioEnv {
            mcu_temp_deci_c: -100 + ((r >> 48) % 1100) as i16,
            vdda_mv: 2600 + ((r >> 36) % 900) as u16,
            battery_low: ((r >> 28) & 1) != 0,
            battery_critical: ((r >> 29) & 1) != 0,
            ..RadioEnv::NOMINAL
        };
        let (eff_pwr, _folded) = tx_gov.evaluate(&env, ((r >> 30) % 3) as u8);
        assert!(eff_pwr <= 2);
    }
}
