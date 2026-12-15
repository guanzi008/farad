//! Hardware-Agnostic Internal Clock Spur ("Birdie") Predictor, CPU Beat-Shift Policy,
//! and Weak-Signal Quiet-RX Peripheral Gate.
//!
//! Lives at the microkernel radio-service layer (`src/kernel`) so VFO, memory mode,
//! background scanners, and `.pkg` apps all receive automatic birdie protection without
//! any chip-specific register knowledge.

use super::squelch::SignalMetrics;

/// Classification of an internal self-generated spur ("birdie") at a tuned frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BirdieKind {
    /// No known MCU or RF XTAL harmonic near this frequency.
    None = 0,
    /// Falls on an MCU `SYSCLK` harmonic (e.g. `3×48 = 144.000 MHz`, `9×48 = 432.000 MHz`).
    /// Movable by shifting `ClockGovernor` to `RF_BEAT_SHIFT` (`44.24 MHz`).
    McuClockHarmonic = 1,
    /// Falls on a fixed RF transceiver crystal harmonic (e.g. `5×26 = 130 MHz`, `6×26 = 156 MHz`,
    /// `17×26 = 442 MHz`). Unmovable; handled via voice/tone discrimination in scanner & squelch.
    RfXtalHarmonic = 2,
}

/// Default BK4829 reference crystal frequency in Hz (`26.000 MHz`).
pub const DEFAULT_RF_XTAL_HZ: u32 = 26_000_000;

/// Default half-bandwidth guard window around a harmonic spur (`±15 kHz`).
pub const BIRDIE_WINDOW_HZ: u32 = 15_000;

/// Zero-state harmonic birdie predictor & scanner spur guard.
pub struct BirdieGuard;

impl BirdieGuard {
    /// Returns `true` if `freq_hz` lies within `±window_hz` of an integer multiple `k * clock_hz`.
    #[inline]
    pub const fn near_harmonic(freq_hz: u32, clock_hz: u32, window_hz: u32) -> bool {
        if clock_hz < 1_000_000 || freq_hz < clock_hz {
            return false;
        }
        let rem = freq_hz % clock_hz;
        rem <= window_hz || (clock_hz - rem) <= window_hz
    }

    /// Classify whether `freq_hz` lands on an active MCU `sysclk_hz` harmonic or fixed `xtal_hz` harmonic.
    #[inline]
    pub const fn classify(freq_hz: u32, sysclk_hz: u32, xtal_hz: u32) -> BirdieKind {
        if Self::near_harmonic(freq_hz, sysclk_hz, BIRDIE_WINDOW_HZ) {
            BirdieKind::McuClockHarmonic
        } else if Self::near_harmonic(freq_hz, xtal_hz, BIRDIE_WINDOW_HZ) {
            BirdieKind::RfXtalHarmonic
        } else {
            BirdieKind::None
        }
    }

    /// Returns `true` when the radio is tuned onto a movable MCU clock birdie (at nominal `48/72 MHz`)
    /// and USB is not pinning the PLL to exact `48 MHz`, so `ClockGovernor::acquire(RF_BEAT_SHIFT)`
    /// should shift `SYSCLK` to `44.24 MHz` (`22.12 MHz HSI × 2`).
    #[inline]
    pub const fn needs_beat_shift(freq_hz: u32, nominal_sysclk_hz: u32, usb_active: bool) -> bool {
        if usb_active {
            return false;
        }
        Self::near_harmonic(freq_hz, nominal_sysclk_hz, BIRDIE_WINDOW_HZ)
    }

    /// Filter a scanner carrier hit against internal clock birdies.
    ///
    /// On clean frequencies, any carrier hit is accepted immediately.
    /// On a known unshifted birdie frequency (fixed `26 MHz` XTAL spur, or `48 MHz` MCU spur while
    /// USB locks the PLL), an internal spur is an **unmodulated silent carrier** — so the scanner
    /// requires either a valid CTCSS/DCS `tone_matched` OR `voice_probability() >= 45` to lock,
    /// preventing scans from getting permanently stuck on `144.000`, `156.000`, or `432.000 MHz`.
    #[inline]
    pub fn accept_scan_hit(
        freq_hz: u32,
        active_sysclk_hz: u32,
        xtal_hz: u32,
        metrics: &SignalMetrics,
        tone_matched: bool,
    ) -> bool {
        if !metrics.carrier_open {
            return false;
        }
        match Self::classify(freq_hz, active_sysclk_hz, xtal_hz) {
            BirdieKind::None => true,
            BirdieKind::McuClockHarmonic | BirdieKind::RfXtalHarmonic => {
                tone_matched || metrics.voice_probability() >= 45
            }
        }
    }
}

/// Weak-Signal Quiet-RX Peripheral Gate.
///
/// Suppresses non-essential SPI1 LCD redraws and SPI2 flash housekeeping bursts while
/// listening to weak DX/airband signals (`rssi_dbm < -110 dBm`) with squelch open,
/// keeping bus switching hash out of the RF front-end.
pub struct QuietRxGate;

impl QuietRxGate {
    pub const WEAK_SIGNAL_THRESHOLD_DBM: i16 = -110;

    #[inline(always)]
    pub const fn should_defer_housekeeping(metrics: &SignalMetrics, squelch_open: bool) -> bool {
        squelch_open && metrics.carrier_open && metrics.rssi_dbm < Self::WEAK_SIGNAL_THRESHOLD_DBM
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn birdie_guard_detects_mcu_and_xtal_harmonics_and_clears_with_beat_shift() {
        // 144.000 MHz (3x48) & 432.000 MHz (9x48) are MCU clock harmonics at 48 MHz
        assert_eq!(
            BirdieGuard::classify(144_000_000, 48_000_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::McuClockHarmonic
        );
        assert_eq!(
            BirdieGuard::classify(432_000_000, 48_000_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::McuClockHarmonic
        );
        // Beat-Shift to 44.24 MHz physically moves those harmonics >10 MHz away!
        assert_eq!(
            BirdieGuard::classify(144_000_000, 44_240_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::None
        );
        assert_eq!(
            BirdieGuard::classify(432_000_000, 44_240_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::None
        );

        // Fixed BK4829 26 MHz XTAL birdies (130 MHz airband, 156 MHz marine, 442 MHz 70cm)
        assert_eq!(
            BirdieGuard::classify(156_000_000, 48_000_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::RfXtalHarmonic
        );
        assert_eq!(
            BirdieGuard::classify(442_000_000, 44_240_000, DEFAULT_RF_XTAL_HZ),
            BirdieKind::RfXtalHarmonic
        );

        // Beat-shift requested only when USB is disconnected
        assert!(BirdieGuard::needs_beat_shift(
            144_000_000,
            48_000_000,
            false
        ));
        assert!(!BirdieGuard::needs_beat_shift(
            144_000_000,
            48_000_000,
            true
        ));
    }

    #[test]
    fn scanner_rejects_unmodulated_birdie_but_accepts_real_voice_or_ctcss() {
        // Silent dead carrier spur on 156.000 MHz (high noise/glitch or low SNR -> low voice_prob)
        let silent_birdie = SignalMetrics {
            rssi_dbm: -92,
            snr: 4,
            noise: 110,
            glitch: 90,
            carrier_open: true,
        };
        assert!(!BirdieGuard::accept_scan_hit(
            156_000_000,
            48_000_000,
            DEFAULT_RF_XTAL_HZ,
            &silent_birdie,
            false
        ));
        // Real CTCSS-coded transmission on the same frequency breaks through
        assert!(BirdieGuard::accept_scan_hit(
            156_000_000,
            48_000_000,
            DEFAULT_RF_XTAL_HZ,
            &silent_birdie,
            true
        ));
        // Real voice transmission on the same frequency breaks through
        let real_voice = SignalMetrics {
            rssi_dbm: -88,
            snr: 24,
            noise: 24,
            glitch: 14,
            carrier_open: true,
        };
        assert!(BirdieGuard::accept_scan_hit(
            156_000_000,
            48_000_000,
            DEFAULT_RF_XTAL_HZ,
            &real_voice,
            false
        ));
    }

    #[test]
    fn quiet_rx_gate_defers_bus_housekeeping_only_on_weak_open_signals() {
        let weak_dx = SignalMetrics {
            rssi_dbm: -116,
            snr: 12,
            noise: 40,
            glitch: 18,
            carrier_open: true,
        };
        let strong_local = SignalMetrics {
            rssi_dbm: -78,
            snr: 30,
            noise: 15,
            glitch: 6,
            carrier_open: true,
        };
        assert!(QuietRxGate::should_defer_housekeeping(&weak_dx, true));
        assert!(!QuietRxGate::should_defer_housekeeping(&weak_dx, false));
        assert!(!QuietRxGate::should_defer_housekeeping(&strong_local, true));
    }
}
