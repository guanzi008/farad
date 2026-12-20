//! Modem PHY (RSSI Sweep, FSK Packet, Tone/DTMF Generator) & Transceiver Diagnostics.

use super::super::claims::{Actor, tier};
use super::super::tone::CssTailMode;
use super::super::tx::{RadioEnv, TxPayload, TxRefusal};
use super::super::{RadioService, RfLedState, RfToneGenerator};
use super::Radio;
use utils::units::Frequency;

impl<R: RadioService> Radio<R> {
    /// Gate-checked RSSI sweep; restores converged RX state via `reconcile()`.
    pub fn sweep_rssi(&mut self, start_hz: u32, step_hz: u32, out: &mut [i16]) -> usize {
        if self.is_tx() {
            return 0;
        }
        let count = out.len().min(128);
        self.chip.mute_audio(true);
        self.applied.audio_muted = true;
        let mut freq = start_hz;
        for dst in &mut out[..count] {
            self.chip.set_rx_frequency(Frequency::new(freq));
            *dst = self.chip.get_rssi_dbm();
            freq = freq.saturating_add(step_hz);
        }
        self.commit_rx();
        count
    }

    /// Gate-checked hardware FSK packet transmission (fixes legacy TX bypass bug!).
    pub fn fsk_send(&mut self, actor: Actor, data: &[u8], env: &RadioEnv) -> Result<(), TxRefusal> {
        let perm = self.request_tx_start(actor, tier::FG, TxPayload::Fsk, env);
        if !perm.is_granted() {
            return Err(perm);
        }
        let mut words = [0u16; 64];
        let limit = data.len().div_ceil(2).min(words.len());
        for i in 0..limit {
            let b0 = data[i * 2] as u16;
            let b1 = data.get(i * 2 + 1).copied().unwrap_or(0) as u16;
            words[i] = (b0 << 8) | b1;
        }
        let res = self.chip.send_fsk_packet_with_timeout(&words[..limit], 500);
        self.stop_tx_now();
        if res.is_ok() {
            Ok(())
        } else {
            Err(TxRefusal::ResourceLocked)
        }
    }

    pub fn fsk_arm_rx(&mut self, baud: u16) {
        use super::super::fsk::{FskBaudRate, FskPhyConfig};
        let mut cfg = FskPhyConfig::default();
        cfg.baud_rate = match baud {
            2400 => FskBaudRate::Baud2400,
            4800 => FskBaudRate::Baud4800,
            9600 => FskBaudRate::Baud9600,
            _ => FskBaudRate::Baud1200,
        };
        cfg.raw_length_bytes = 64;
        if self.chip.fsk_configure_phy(&cfg).is_ok() {
            self.chip.fsk_clear_rx_fifo();
            self.chip.fsk_enable_rx(true);
            self.chip.fsk_enable(true);
        }
    }

    pub fn fsk_recv(&mut self, out: &mut [u8]) -> usize {
        let status = self.chip.fsk_read_status();
        let mut words = [0u16; 32];
        let count = if status.rx_words_available > 0 {
            self.chip.fsk_read_fifo(&mut words)
        } else {
            0
        };
        if status.rx_finished {
            self.chip.fsk_rearm_rx();
        }
        let mut n = 0;
        for &w in &words[..count] {
            if n < out.len() {
                out[n] = (w >> 8) as u8;
                n += 1;
            }
            if n < out.len() {
                out[n] = (w & 0xFF) as u8;
                n += 1;
            }
        }
        n
    }

    /// Emit a single tone/FSK frequency word ONLY while a `TxGate`-authorized TX session is active.
    pub fn emit_symbol_word(&mut self, freq_word: u16) -> bool {
        if !self.is_tx() {
            return false;
        }
        self.chip.set_tone1_freq_word(freq_word);
        true
    }

    pub fn set_dual_tones_hz(&mut self, t1: u16, g1: u8, t2: u16, g2: u8) {
        use super::super::tone_gen::calc_tone_word;
        self.chip
            .set_dual_tones_raw(calc_tone_word(t1), g1, calc_tone_word(t2), g2);
    }

    #[inline(always)]
    pub fn set_dual_tones_raw(&mut self, t1: u16, g1: u8, t2: u16, g2: u8) {
        self.chip.set_dual_tones_raw(t1, g1, t2, g2);
    }

    /// Borrow only the tone-generator facet of the transceiver (compile-time TX-gate isolation).
    #[inline(always)]
    pub fn tone_gen_mut(&mut self) -> &mut impl RfToneGenerator {
        &mut self.chip
    }

    #[inline(always)]
    pub fn rssi_dbm(&mut self) -> i16 {
        self.chip.get_rssi_dbm()
    }

    #[inline(always)]
    pub fn is_carrier_open(&mut self) -> bool {
        self.carrier_open || self.chip.is_carrier_open()
    }

    #[inline(always)]
    pub fn set_af_mode_raw(&mut self, mode: u8) {
        self.chip.set_af_mode_raw(mode);
    }

    #[inline(always)]
    pub fn mute_mic(&mut self, mute: bool) {
        self.chip.mute_mic(mute);
    }

    #[inline(always)]
    pub fn set_agc_enabled(&mut self, enabled: bool) {
        self.chip.set_agc_enabled(enabled);
    }

    #[inline(always)]
    pub fn send_css_tail(&mut self, mode: CssTailMode) {
        if self.is_tx() {
            self.chip.send_css_tail(mode);
        }
    }

    #[inline(always)]
    pub fn set_xtal_freq_trim(&mut self, trim: i16) {
        self.chip.set_xtal_freq_trim(trim);
    }

    #[inline(always)]
    pub fn refresh_squelch_hw(&mut self, level: u8) {
        self.chip.set_squelch_level(level);
    }

    #[inline(always)]
    pub fn read_diag_reg(&mut self, reg: u8) -> u16 {
        self.chip.read_diag_reg(reg)
    }

    /// TX-gated diagnostic register write (rejects PA/TX registers when not actively transmitting).
    #[inline(always)]
    pub fn write_diag_reg(&mut self, reg: u8, val: u16) -> bool {
        if matches!(reg, 0x30 | 0x36) && !self.is_tx() {
            return false;
        }
        self.chip.write_diag_reg(reg, val);
        true
    }

    #[inline(always)]
    pub fn read_gpio_state(&mut self) -> u16 {
        self.chip.read_gpio_state()
    }

    pub fn set_dtmf(&mut self, digit: u8, gain: u8) {
        static ROW: [u16; 4] = [7196, 7950, 8796, 9715];
        static COL: [u16; 4] = [12482, 13793, 15249, 16860];
        let norm = if digit.is_ascii_lowercase() {
            digit - 32
        } else {
            digit
        };
        let mut words = (0u16, 0u16);
        for (i, &k) in b"123A456B789C*0#D".iter().enumerate() {
            if k == norm {
                words = (ROW[i >> 2], COL[i & 3]);
                break;
            }
        }
        self.chip.set_dual_tones_raw(words.0, gain, words.1, gain);
    }

    pub fn sleep(&mut self) {
        if self.is_tx() {
            self.stop_tx_now();
        }
        self.chip.sleep();
        self.chip.set_rf_led(RfLedState::Off);
        self.applied.led = RfLedState::Off;
    }

    pub fn wake(&mut self) {
        self.chip.wake();
        self.commit_rx();
    }
}
