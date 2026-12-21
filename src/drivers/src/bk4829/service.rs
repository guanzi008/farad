//! Kernel `RadioService` & Facet Trait Implementations for the BK4829 Transceiver.

use super::registers::*;
use super::{
    AM_AGC_PACKED, AfType, Bk4829, Bk4829Bus, FM_AGC_PACKED, fsk, r3, squelch, subaudible,
};
use kern_platform_traits::display::StatusLed;
use utils::units::{Frequency, Hertz};

// ── Kernel Facet Trait Implementations ──────────────────────────────────────

impl<'a, B: Bk4829Bus> kernel::service::radio::RfChannel for Bk4829<'a, B> {
    #[inline(never)]
    fn configure_channel(&mut self, config: &kernel::service::radio::ChannelRecord) {
        let was_rx_active = self.rx_demod_active;
        if was_rx_active {
            if !crate::audio::AudioAmplifier::<B>::is_hangover_active()
                && !crate::audio::AudioAmplifier::<B>::is_ext_path_held()
            {
                self.bus.disable();
            }
            self.set_af(AfType::Mute);
        }
        self.silent_pa = false;
        self.write_reg(0x2B, 0x0000);
        self.rmw_reg_bit(REG_AFC, 1 << 4, false);
        self.write_reg(REG_IF_COEFF, 0x2AAB);
        self.set_rx_frequency(config.effective_rx_freq());
        <Self as kernel::service::radio::RfModulation>::set_bandwidth(self, config.bandwidth());
        <Self as kernel::service::radio::RfModulation>::set_modulation(
            self,
            config.modulation_mode(),
        );
        self.set_power_level(config.power_level());
        <Self as kernel::service::radio::RfSubaudible>::set_rx_subaudible(
            self,
            config.effective_rx_subaudible(),
        );
        <Self as kernel::service::radio::RfSubaudible>::set_tx_subaudible(
            self,
            config.effective_tx_subaudible(),
        );
        <Self as kernel::service::radio::RfSquelch>::set_squelch_level(self, config.squelch_level);
        <Self as kernel::service::radio::RfAudioPath>::set_af_response(
            self,
            &kernel::service::radio::AfResponse::default(),
        );
        if was_rx_active {
            if self.is_squelch_open() {
                self.set_af(self.active_demod_af);
                self.bus.enable();
            } else {
                self.rx_demod_active = false;
            }
        }
    }

    fn set_rx_frequency(&mut self, freq: Frequency<Hertz>) {
        self.set_frequency(freq);
    }

    fn set_tx_frequency(&mut self, freq: Frequency<Hertz>) {
        self.set_frequency(freq);
    }

    fn set_power_level(&mut self, _level: kernel::service::radio::RfPowerLevel) {
        // PA bias is only applied during TX (RfPowerSequencer::tx_ramp_up).
        // Writing it here would energize the PA while receiving.
    }

    fn apply_precomputed_tune(&mut self, state: &kernel::service::radio::PrecomputedTuneState) {
        self.finish_freq_tune(state.freq_hz, state.uhf_path, state.pll_low, state.pll_high);
    }

    fn wait_pll_lock(&mut self, max_wait_us: u16) -> bool {
        // Poll RSSI/synth stability in 25us increments; return `false` on timeout.
        let steps = (((max_wait_us as u32) * 41_944) >> 20).max(1);
        let mut prev_rssi = self.read_reg(REG_RSSI_VAL);
        for _ in 0..steps {
            self.bus.delay_us(25);
            let cur_rssi = self.read_reg(REG_RSSI_VAL);
            if cur_rssi > 0 && cur_rssi.abs_diff(prev_rssi) <= 2 {
                return true;
            }
            prev_rssi = cur_rssi;
        }
        false
    }

    fn get_adjacent_channel_power(&mut self) -> (u8, u8) {
        self.get_adjacent_channel_power()
    }

    fn get_lna_peak_rssi(&mut self) -> u8 {
        self.get_lna_peak_rssi()
    }
}

// Packed per-mode profile bits (2 bytes per mode, 12 bytes total vs 72 bytes):
// [2:0] AfType (0=Fm,1=Am,2=Bb2,3=Bb1,4=Byp), [3] skip_if, [4] if_zero,
// [5] skip_filt_agc, [6] am_agc, [7] afc_en, [8] mod_set_12, [9] mod_clr_bw,
// [10] filt_clr_8, [11] filt_set_8, [12] filt_set_0.
const MP_SKIP_IF: u16 = 1 << 3;
const MP_IF_ZERO: u16 = 1 << 4;
const MP_SKIP_FA: u16 = 1 << 5;
const MP_AM_AGC: u16 = 1 << 6;
const MP_AFC_EN: u16 = 1 << 7;
const MP_MOD_S12: u16 = 1 << 8;
const MP_MOD_CBW: u16 = 1 << 9;
const MP_FLT_C8: u16 = 1 << 10;
const MP_FLT_S8: u16 = 1 << 11;
const MP_FLT_S0: u16 = 1 << 12;

static MOD_PROFILES: [u16; 6] = [
    // 0: FM / WFM (AfType::Fm = 0, bit 12 = 1 enables TX FM deviation!)
    MP_MOD_S12 | MP_FLT_C8,
    // 1: AM / AmB (AfType::Am = 1, RX-only)
    1 | MP_AM_AGC | MP_AFC_EN | MP_FLT_S8,
    // 2: USB / DSB / CW (AfType::Baseband2 = 2, RX-only)
    2 | MP_IF_ZERO | MP_AFC_EN | MP_FLT_S8,
    // 3: PktFm / Dig (AfType::Fm = 0, bit 12 = 1 enables TX FM deviation!)
    MP_MOD_S12 | MP_MOD_CBW | MP_FLT_S8 | MP_FLT_S0,
    // 4: Raw (AfType::Baseband1 = 3)
    3 | MP_SKIP_FA,
    // 5: Byp (AfType::Byp = 4)
    4 | MP_SKIP_IF | MP_SKIP_FA,
];

static MOD_AF_MAP: [AfType; 5] = [
    AfType::Fm,
    AfType::Am,
    AfType::Baseband2,
    AfType::Baseband1,
    AfType::Byp,
];

impl<'a, B: Bk4829Bus> Bk4829<'a, B> {
    #[inline(never)]
    fn set_if_mode(&mut self, zero_if: bool) {
        // BK4829 real IF/NCO register is REG_1D (0xE555 = 4232 Hz IF, 0x0000 = Zero-IF).
        self.write_reg(REG_IF_COEFF, if zero_if { 0x0000 } else { 0xE555 });
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfModulation for Bk4829<'a, B> {
    #[inline(never)]
    fn set_modulation(&mut self, mode: kernel::service::radio::ModulationMode) {
        const MODE_IDX: [u8; 11] = [0, 1, 1, 2, 2, 2, 0, 3, 3, 4, 5];
        let idx = MODE_IDX[(mode as usize).min(10)] as usize;
        let p = MOD_PROFILES[idx];
        let mod_set = if (p & MP_MOD_S12) != 0 { 0x1000 } else { 0 };
        self.update_reg_bits(REG_MODULATION, 0x1000, mod_set);
        if (p & MP_SKIP_IF) == 0 {
            self.set_if_mode((p & MP_IF_ZERO) != 0);
        }
        // Configure BK4829 hardware AM envelope demodulator vs FM discriminator
        // (`REG_31[0]`, `REG_42`, `REG_2A`, `REG_2B` verified against stock K1 firmware).
        const AM_REGS: [[u8; 3]; 4] = [
            r3(0x42, 0x6F5C),
            r3(0x2A, 0x7434),
            r3(0x2B, 0x0400),
            r3(REG_FILTER_BW, 0x345C),
        ];
        const FM_REGS: [[u8; 3]; 3] = [r3(0x42, 0x6B5A), r3(0x2A, 0x6600), r3(0x2B, 0x0000)];
        let is_am = idx == 1;
        self.rmw_reg_bit(REG_MOD_CTRL, 1 << 0, is_am);
        self.apply_reg_vals_packed(if is_am { &AM_REGS } else { &FM_REGS });
        let af = MOD_AF_MAP[(p & 7) as usize];
        self.active_demod_af = af;
        if self.rx_demod_active {
            self.set_af(af);
        }
        if (p & MP_SKIP_FA) == 0 {
            let afc_set = if (p & MP_AFC_EN) != 0 { 1 << 4 } else { 0 };
            self.update_reg_bits(REG_AFC, 1 << 4, afc_set);
            let filt_clr = if (p & MP_FLT_C8) != 0 { 1 << 8 } else { 0 };
            let mut filt_set = if (p & MP_FLT_S8) != 0 { 1 << 8 } else { 0 };
            if (p & MP_FLT_S0) != 0 {
                filt_set |= 1 << 0;
            }
            self.update_reg_bits(REG_FILTERS, filt_clr, filt_set);
            let agc = if (p & MP_AM_AGC) != 0 {
                kernel::service::radio::AgcListeningMode::AmListening
            } else if (p & MP_IF_ZERO) != 0 {
                kernel::service::radio::AgcListeningMode::Ssb
            } else {
                kernel::service::radio::AgcListeningMode::Fm
            };
            <Self as kernel::service::radio::RfAgc>::set_agc_mode(self, agc, false);
        }
    }

    fn set_bandwidth(&mut self, bw: kernel::service::radio::Bandwidth) {
        self.set_filter_bandwidth_raw(bw as u8);
    }

    #[inline(never)]
    fn apply_rf_profile(&mut self, p: &::abi::KrxRfProfile) {
        use kernel::service::radio::{AgcListeningMode, ModulationMode};
        if p.mode != ::abi::RF_MODE_KEEP {
            self.set_modulation(ModulationMode::from_u8(p.mode));
        }
        if p.bandwidth != ::abi::RF_BW_DEFAULT {
            self.set_filter_bandwidth_raw(p.bandwidth - 1);
        }
        if p.agc != ::abi::RF_AGC_DEFAULT {
            const AGC_M: [AgcListeningMode; 3] = [
                AgcListeningMode::Fm,
                AgcListeningMode::AmListening,
                AgcListeningMode::Ssb,
            ];
            let disable = p.agc > ::abi::RF_AGC_AUTO_SSB;
            let m = AGC_M[(p.agc - 1).min(2) as usize];
            <Self as kernel::service::radio::RfAgc>::set_agc_mode(self, m, disable);
            if p.agc >= ::abi::RF_AGC_MANUAL_0 {
                // Monotonic front-end attenuation ladder (REG_13 [9:0]):
                // 0 = -70 dB (LNA+LNAs cut), 1 = -36 dB, 2 = -27 dB, 3 = -15 dB, 4 = 0 dB default.
                const ATT_REG13: [u16; 5] = [0x0139, 0x0379, 0x03D9, 0x03DB, 0x03DF];
                let step = (p.agc - ::abi::RF_AGC_MANUAL_0).min(4) as usize;
                self.update_reg_bits(REG_AGC_TABLE_3, 0x03FF, ATT_REG13[step]);
                self.update_reg_bits(REG_AGC_CONFIG, 0x7000, (step as u16) << 12);
            }
        }
        if p.af_filter == ::abi::RF_AF_FILT_BYPASS_ALL {
            self.write_reg(0x2B, 0x0700);
        }
        if (p.flags & (::abi::RF_PROF_AFC_OFF | ::abi::RF_PROF_AFC_ON)) != 0 {
            self.rmw_reg_bit(REG_AFC, 1 << 4, (p.flags & ::abi::RF_PROF_AFC_OFF) != 0);
        }
        if p.bfo_offset_hz != 0 {
            // Live Zero-IF NCO passband shift on REG_1D: f_s/8192 = 3.0994 Hz/LSB (b = 0).
            let n = (((p.bfo_offset_hz as i32) * 21_146) >> 16) as u16 & 0x1FFF;
            self.write_reg(REG_IF_COEFF, n);
        } else if (p.flags & ::abi::RF_PROF_ZERO_IF) != 0 {
            self.set_if_mode(true);
        }
        let mod_ctrl = ((p.compander != 0) as u16) << 3 | ((p.scrambler != 0) as u16) << 1;
        if mod_ctrl != 0 {
            self.update_reg_bits(REG_MOD_CTRL, 0, mod_ctrl);
        }
        let flt = ((p.af_filter == ::abi::RF_AF_FILT_FLAT_DATA) as u16) * 0x0101
            | ((p.scrambler != 0) as u16);
        if flt != 0 {
            self.update_reg_bits(REG_FILTERS, 0, flt);
        }
        if p.scrambler != 0 {
            self.write_reg(
                REG_TONE1_FREQ,
                0x68DCu16.wrapping_add((p.scrambler as u16) * 1032),
            );
        }
        if p.deviation_hz != 0 {
            self.update_reg_bits(REG_MODULATION, 0x0FFF, p.deviation_hz / 100);
        }
        if p.squelch_mode == ::abi::RF_SQL_RSSI_ONLY {
            self.write_reg(REG_SQL_GLITCH_CLOSE, 0x00FF);
            self.write_reg(REG_SQL_GLITCH_OPEN, 0x00FF);
            self.write_reg(REG_SQL_NOISE, 0x7F7F);
        }
        self.silent_pa = (p.flags & ::abi::RF_PROF_SILENT_PA) != 0;
        if self.silent_pa {
            self.bus.disable();
        }
        let tap = if p.demod_tap != 0 {
            Some(p.demod_tap - 1)
        } else {
            match p.audio_route {
                ::abi::RF_ROUTE_DISCRIMINATOR => Some(AfType::Byp as u8),
                ::abi::RF_ROUTE_BASEBAND => Some(if p.mode == ::abi::RF_MODE_AM {
                    AfType::Am as u8
                } else {
                    AfType::Byp as u8
                }),
                ::abi::RF_ROUTE_MUTED => Some(AfType::Mute as u8),
                _ => None,
            }
        };
        if let Some(m) = tap {
            if m == AfType::Mute as u8 {
                self.active_demod_af = AfType::Mute;
            }
            <Self as kernel::service::RadioService>::set_af_mode_raw(self, m);
        }
    }

    fn set_deviation(&mut self, dev: kernel::service::radio::DeviationLimit) {
        self.set_deviation(dev.in_hz());
    }

    fn set_compander(&mut self, compander: kernel::service::radio::CompanderMode) {
        // On BK4829 (per BK4829 Registers Table & Falcon), compander is controlled via REG_31 bit 3;
        // REG_28/REG_29 hold the RX/TX AF noise gate + HPF1 and must NOT be overwritten.
        self.rmw_reg_bit(
            REG_MOD_CTRL,
            1 << 3,
            compander != kernel::service::radio::CompanderMode::Off,
        );
    }

    fn set_scrambler(&mut self, scrambler: kernel::service::radio::ScramblerMode) {
        match scrambler {
            kernel::service::radio::ScramblerMode::Off => {
                self.rmw_reg_bit(REG_MOD_CTRL, 1 << 1, false);
            }
            kernel::service::radio::ScramblerMode::InvertFrequency(p) => {
                self.rmw_reg_bit(REG_MOD_CTRL, 1 << 1, true);
                self.write_reg(REG_TONE1_FREQ, 0x68DCu16.wrapping_add((p as u16) * 1032));
                self.rmw_reg_bit(REG_FILTERS, 1 << 0, true);
            }
        }
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfSquelch for Bk4829<'a, B> {
    fn set_squelch_level(&mut self, level: u8) {
        self.squelch_level = level;
        let th = if let Some(calib) = self.calib {
            let t = calib.squelch_thresholds(level);
            kernel::service::radio::squelch::SquelchThresholds {
                open_rssi: t.open_rssi,
                close_rssi: t.close_rssi,
                open_noise: t.open_noise,
                close_noise: t.close_noise,
                open_glitch: t.open_glitch,
                close_glitch: t.close_glitch,
            }
        } else {
            squelch::squelch_level_to_thresholds(level)
        };
        self.set_squelch_profile(&th);
    }

    fn set_squelch_thresholds(&mut self, th: &kernel::service::radio::squelch::SquelchThresholds) {
        self.set_squelch_profile(th);
    }

    fn get_signal_metrics(&mut self) -> kernel::service::radio::squelch::SignalMetrics {
        kernel::service::radio::squelch::SignalMetrics {
            rssi_dbm: self.get_rssi_dbm(),
            snr: self.get_snr(),
            noise: self.get_noise(),
            glitch: self.get_glitch(),
            carrier_open: self.is_carrier_open(),
        }
    }

    fn is_carrier_open(&mut self) -> bool {
        self.is_squelch_open()
    }

    fn get_rssi_dbm(&mut self) -> i16 {
        self.get_rssi_dbm()
    }

    fn get_snr(&mut self) -> u8 {
        self.get_snr()
    }

    fn get_glitch(&mut self) -> u8 {
        self.get_glitch()
    }

    fn get_noise(&mut self) -> u8 {
        self.get_noise()
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfSubaudible for Bk4829<'a, B> {
    fn set_rx_subaudible(&mut self, tone: kernel::service::radio::SubaudibleTone) {
        self.rx_subaudible = tone;
        self.subaudible_matched = false;
        self.tail_burst_latched = false;
        self.apply_subaudible_hw(tone, false);
    }

    fn set_tx_subaudible(&mut self, tone: kernel::service::radio::SubaudibleTone) {
        self.tx_subaudible = tone;
    }

    fn is_subaudible_matched(&mut self) -> bool {
        self.is_subaudible_matched()
    }

    fn has_tail_burst_detected(&mut self) -> bool {
        self.has_tail_burst_detected()
    }

    fn send_css_tail(&mut self, mode: kernel::service::radio::CssTailMode) {
        use kernel::service::radio::CssTailMode;
        if mode == CssTailMode::Tone55Hz {
            self.apply_reg_vals_packed(&[
                r3(REG_CXCSS_FREQ, subaudible::CSS_TAIL_55HZ_REG),
                r3(REG_CXCSS_TAIL, subaudible::CXCSS_TAIL_NORMAL),
                r3(REG_CXCSS_CTRL, subaudible::CXCSS_CTRL_CTCSS),
            ]);
            return;
        }
        const TAIL_VALS: [u16; 5] = [
            subaudible::CXCSS_TAIL_NORMAL,
            subaudible::CXCSS_TAIL_NORMAL,
            subaudible::CXCSS_TAIL_SHIFT_120,
            subaudible::CXCSS_TAIL_SHIFT_180,
            subaudible::CXCSS_TAIL_SHIFT_240,
        ];
        self.write_reg(REG_CXCSS_TAIL, TAIL_VALS[mode as usize]);
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfFskPhy for Bk4829<'a, B> {
    fn fsk_configure_phy(
        &mut self,
        config: &kernel::service::radio::FskPhyConfig,
    ) -> Result<(), ()> {
        // Stop FSK first (per BK4819 Application Note Section 14)
        self.write_reg(REG_FSK_CTRL, 0x0000);

        // Clear TX and RX FIFO
        self.write_reg(REG_FSK_FIFO_CTRL, (1 << 15) | (1 << 14));
        self.bus.delay_ms(1);
        self.write_reg(REG_FSK_FIFO_CTRL, 0x0000);

        // Deviation (Reg 0x40), then Tone2 gain + baud divider
        self.set_deviation(config.deviation_hz as u32);

        let s = config.sync.bytes;
        let th = ((config.thresholds.almost_empty_words as u16) << 3)
            | (config.thresholds.almost_full_words as u16 & 0x07);
        self.apply_reg_vals_packed(&[
            r3(REG_TONE_GAIN, 0x00E0),
            r3(REG_TONE2_FREQ, fsk::build_baud_divider(config.baud_rate)),
            r3(REG_FSK_CTRL, fsk::build_fsk_ctrl_from_phy(config)),
            r3(REG_FSK_SYNC_0_1, ((s[0] as u16) << 8) | (s[1] as u16)),
            r3(REG_FSK_SYNC_2_3, ((s[2] as u16) << 8) | (s[3] as u16)),
            r3(REG_FSK_CRC, fsk::REG_FSK_CRC_TRANSPARENT),
            r3(
                REG_FSK_PACKET_LEN,
                fsk::build_packet_length_reg(config.raw_length_bytes),
            ),
            r3(REG_FSK_FIFO_STATUS, th),
            r3(REG_FSK_FIFO_CTRL, fsk::build_fsk_fifo_ctrl_from_phy(config)),
        ]);

        // Clear interrupt status
        self.clear_interrupts();
        Ok(())
    }

    fn fsk_enable(&mut self, enable: bool) {
        self.rmw_reg_bit(REG_FSK_CTRL, 0x0001, enable);
    }

    fn fsk_enable_rx(&mut self, enable: bool) {
        if enable {
            let cur_irq = self.read_reg(REG_INT_ENABLE);
            self.write_reg(
                REG_INT_ENABLE,
                cur_irq | INT_FSK_RX_SYNC | INT_FSK_RX_FINISHED | INT_FSK_FIFO_ALMOST_FULL,
            );
        }
        self.rmw_reg_bit(REG_FSK_FIFO_CTRL, 1 << 12, enable);
    }

    fn fsk_enable_tx(&mut self, enable: bool) {
        if enable {
            self.write_reg(REG_INT_ENABLE, INT_FSK_TX_FINISHED);
        }
        self.rmw_reg_bit(REG_FSK_FIFO_CTRL, 1 << 11, enable);
    }

    fn fsk_clear_rx_fifo(&mut self) {
        self.pulse_fifo_bit(1 << 14);
    }

    fn fsk_clear_tx_fifo(&mut self) {
        self.pulse_fifo_bit(1 << 15);
    }

    fn fsk_read_status(&mut self) -> kernel::service::radio::FskPhyStatus {
        let reg0b = self.read_reg(REG_STATUS_LIVE);
        let reg0c = self.read_reg(REG_STATUS);
        let reg5e = self.read_reg(REG_FSK_FIFO_STATUS);
        fsk::parse_fsk_status(reg0b, reg0c, reg5e)
    }

    fn fsk_read_fifo(&mut self, out_words: &mut [u16]) -> usize {
        let reg5e = self.read_reg(REG_FSK_FIFO_STATUS);
        let avail = (reg5e & 0x7F) as usize;
        let count = avail.min(out_words.len());
        for i in 0..count {
            out_words[i] = self.read_reg(REG_FSK_FIFO_DATA);
        }
        count
    }

    fn fsk_write_fifo(&mut self, words: &[u16]) -> usize {
        let count = words.len().min(64);
        for &w in &words[..count] {
            self.write_reg(REG_FSK_FIFO_DATA, w);
        }
        count
    }

    fn fsk_set_tone_gain(&mut self, gain: u8) {
        let g = ((gain as u16) << 8) | (gain as u16);
        self.write_reg(REG_TONE_GAIN, g);
    }

    fn fsk_set_baud_divider(&mut self, divider: u16) {
        self.write_reg(REG_TONE2_FREQ, divider);
    }

    fn fsk_set_deviation(&mut self, deviation_hz: u16) {
        self.set_deviation(deviation_hz as u32);
    }

    fn fsk_rearm_rx(&mut self) {
        let cur = self.read_reg(REG_FSK_FIFO_CTRL);
        self.write_reg(REG_FSK_FIFO_CTRL, cur & !(1 << 12));
        self.write_reg(REG_FSK_FIFO_CTRL, cur | (1 << 14));
        self.write_reg(REG_FSK_FIFO_CTRL, cur | (1 << 12));
    }

    fn send_fsk_packet_with_timeout(&mut self, words: &[u16], timeout_ms: u16) -> Result<(), ()> {
        self.fsk_clear_tx_fifo();
        self.fsk_write_fifo(words);
        self.bus.delay_ms(20); // Settling delay
        self.fsk_enable_tx(true);

        // Reciprocal multiply by 1/5 ≈ 0xCCCD / 2^18 avoids Cortex-M0+ software division.
        let loops = (((timeout_ms as u32) * 0xCCCD) >> 18).max(1);
        let mut finished = false;
        for _ in 0..loops {
            self.bus.delay_ms(5);
            let reg0c = self.read_reg(REG_STATUS);
            if (reg0c & 0x0001) != 0 {
                self.write_reg(REG_INT_STATUS, 0);
                let irq = self.read_reg(REG_INT_STATUS);
                if (irq & INT_FSK_TX_FINISHED) != 0 {
                    finished = true;
                    break;
                }
            }
        }

        // Clear interrupt flag, wait 25 ms for final FSK tail bits to leave modulator before PA drop,
        // and drop TX enable (verified on physical UV-K1 / UV-K5v3 BK4829 silicon).
        self.clear_interrupts();
        self.bus.delay_ms(25);
        self.fsk_enable_tx(false);

        if finished { Ok(()) } else { Err(()) }
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfAudioPath for Bk4829<'a, B> {
    fn set_af_response(&mut self, response: &kernel::service::radio::af::AfResponse) {
        static TBL_3K: [u16; 9] = [
            0xDA00, 0xE800, 0xF200, 0xFA02, 0xF50B, 0xE61C, 0xDF22, 0xD42D, 0xCC35,
        ];
        static TBL_300_D1: [u16; 9] = [
            0x94A9, 0x935A, 0x920B, 0x91C1, 0x9009, 0x8F90, 0x8F46, 0x8ED8, 0x8D8F,
        ];
        static TBL_300_D2: [u16; 9] = [
            0x2EEE, 0x2EFF, 0x3010, 0x3040, 0x31A9, 0x31F3, 0x31E7, 0x3232, 0x3359,
        ];

        let rx_3k = (response.rx_3k + 4).clamp(0, 8) as usize;
        let tx_3k = (response.tx_3k + 4).clamp(0, 8) as usize;
        let rx_300 = (response.rx_300 + 4).clamp(0, 8) as usize;
        let tx_300 = (response.tx_300 + 4).clamp(0, 8) as usize;
        let pairs = unsafe {
            [
                r3(0x75, *TBL_3K.get_unchecked(rx_3k)),
                r3(0x74, *TBL_3K.get_unchecked(tx_3k)),
                r3(0x54, *TBL_300_D1.get_unchecked(rx_300)),
                r3(0x55, *TBL_300_D2.get_unchecked(rx_300)),
                r3(0x44, *TBL_300_D1.get_unchecked(tx_300)),
                r3(0x45, *TBL_300_D2.get_unchecked(tx_300)),
            ]
        };
        self.apply_reg_vals_packed(&pairs);
    }

    fn set_mic_gain(&mut self, gain_db: u8) {
        self.set_mic_gain(gain_db);
    }

    fn set_rf_volume(&mut self, level: u8) {
        self.set_volume_level(level);
    }

    fn set_tone_gain(&mut self, gain: u8) {
        self.set_tone_gain(gain);
    }

    fn mute_audio(&mut self, mute: bool) {
        self.rx_demod_active = !mute;
        self.apply_demod_af(!mute);
        if mute {
            if !crate::audio::AudioAmplifier::<B>::is_hangover_active()
                && !crate::audio::AudioAmplifier::<B>::is_ext_path_held()
            {
                self.bus.disable();
            }
        } else if !self.silent_pa && (self.read_reg(REG_AF_LEVEL) & 0x000F) != 0 {
            crate::audio::AudioAmplifier::<B>::clear_hangover();
            self.bus.enable();
        }
    }

    fn mute_mic(&mut self, mute: bool) {
        self.mute_mic(mute);
    }

    fn get_voice_amplitude(&mut self) -> u16 {
        self.get_voice_amplitude()
    }

    fn get_af_amplitude_db(&mut self) -> u8 {
        self.get_af_amplitude_db()
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfAgc for Bk4829<'a, B> {
    fn set_agc_table(&mut self, table: &[u16; 5]) {
        self.set_agc_table(table);
    }

    #[inline(never)]
    fn set_agc_mode(&mut self, mode: kernel::service::radio::AgcListeningMode, disable: bool) {
        use kernel::service::radio::AgcListeningMode;
        if !disable {
            if mode != AgcListeningMode::AmListening {
                self.am_tracker.reset();
            }
            self.apply_reg_vals_packed(if mode == AgcListeningMode::Fm {
                &FM_AGC_PACKED
            } else {
                &AM_AGC_PACKED
            });
            if mode == AgcListeningMode::Ssb {
                self.write_reg(REG_AGC_TARGET, (1 << 14) | (44 << 7) | 28);
            }
        }
        self.set_agc(!disable);
    }

    fn set_agc_speed(&mut self, speed: kernel::service::radio::AgcSpeed) {
        const AGC_SPEED_REGS: [u16; 4] = [
            (56 << 7) | 40,
            0x2AB2,
            (2 << 14) | (48 << 7) | 32,
            (3 << 14) | (42 << 7) | 24,
        ];
        self.write_reg(REG_AGC_TARGET, AGC_SPEED_REGS[speed as usize]);
    }

    fn compensate_am_linearity(&mut self, rssi_dbm: i16) {
        if let Some(reg13_val) = self.am_tracker.update_10ms(rssi_dbm) {
            self.write_reg(REG_AGC_TABLE_3, reg13_val);
        }
    }

    fn get_agc_rssi(&mut self) -> u8 {
        self.get_agc_rssi()
    }

    fn get_agc_index(&mut self) -> i8 {
        self.get_agc_index()
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfFineTuning for Bk4829<'a, B> {
    fn set_crystal_trim(&mut self, trim: i16) {
        self.set_crystal_trim(trim);
    }

    fn set_pll_offset_10hz(&mut self, offset_10hz: i16) {
        let cur_low = self.read_reg(REG_PLL_LOW);
        let adjusted = (cur_low as i32 + offset_10hz as i32).clamp(0, 0xFFFF) as u16;
        self.write_reg(REG_PLL_LOW, adjusted);
    }

    fn get_crystal_trim(&mut self) -> i16 {
        self.cur_xtal_trim
    }

    fn set_sub_hz_offset(&mut self, carrier_hz: u32, offset_dhz: i16) {
        let (nominal_10hz, _) = utils::div10_u32(carrier_hz);
        let (trim, adjusted_10hz) = if offset_dhz == 0 {
            (self.baseline_xtal_trim, nominal_10hz as i32)
        } else {
            let res = kernel::service::radio::vernier::solve_vernier(carrier_hz, offset_dhz);
            let final_trim = (self.baseline_xtal_trim as i32 + res.xtal_trim_offset as i32)
                .clamp(-300, 300) as i16;
            (final_trim, nominal_10hz as i32 + res.pll_comp_10hz as i32)
        };
        self.set_crystal_trim(trim);

        let low = (adjusted_10hz & 0xFFFF) as u16;
        let high = ((adjusted_10hz >> 16) & 0xFFFF) as u16;
        self.write_pll_words(low, high);

        if offset_dhz != 0 {
            // Toggle REG_SYS_POWER to re-sync PLL lock across trim changes (PR 271)
            let reg30 = self.read_reg(REG_SYS_POWER);
            self.write_reg(REG_SYS_POWER, 0);
            self.write_reg(REG_SYS_POWER, reg30);
        }
    }

    fn get_afc_offset(&mut self) -> i16 {
        self.get_afc_offset()
    }
}

impl<'a, B: Bk4829Bus> Bk4829<'a, B> {
    /// Clamp `REG_MODULATION` (`0x40`) deviation bits `[11:0]` to `0x043C` while the internal
    /// tone DDS is active so `1750 Hz` / DTMF / roger bursts never over-deviate narrowband repeaters.
    pub(super) fn clamp_tone_mod_dev(&mut self) {
        if self.saved_mod_dev == 0 {
            let cur = self.read_reg(REG_MODULATION);
            if cur != 0xFFFF {
                self.saved_mod_dev = 0x8000 | (cur & 0x0FFF);
                self.write_reg(REG_MODULATION, (cur & 0xF000) | 0x043C);
            }
        }
    }

    pub(super) fn restore_tone_mod_dev(&mut self) {
        if self.saved_mod_dev != 0 {
            let dev = self.saved_mod_dev & 0x0FFF;
            self.saved_mod_dev = 0;
            self.update_reg_bits(REG_MODULATION, 0x0FFF, dev);
        }
    }

    fn set_tone_raw(&mut self, tone2_and_enabled: u8, freq_word: u16, gain: u8) {
        let is_tone2 = (tone2_and_enabled & 2) != 0;
        let enabled = (tone2_and_enabled & 1) != 0;
        if enabled && freq_word != 0 {
            self.clamp_tone_mod_dev();
        }
        self.write_reg(
            if is_tone2 {
                REG_TONE2_FREQ
            } else {
                REG_TONE1_FREQ
            },
            freq_word,
        );
        let shift = if is_tone2 { 0 } else { 8 };
        let field = (((enabled as u16) << 7) | (gain as u16 & 0x7F)) << shift;
        self.update_reg_bits(REG_TONE_GAIN, 0x00FFu16 << shift, field);
    }

    fn set_tone_gain_field(&mut self, shift: u8, gain: u8) {
        self.update_reg_bits(
            REG_TONE_GAIN,
            0x7Fu16 << shift,
            (gain as u16 & 0x7F) << shift,
        );
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfToneGenerator for Bk4829<'a, B> {
    fn set_tone1_raw(&mut self, freq_word: u16, gain: u8, enabled: bool) {
        self.set_tone_raw(enabled as u8, freq_word, gain);
    }

    fn set_tone2_raw(&mut self, freq_word: u16, gain: u8, enabled: bool) {
        self.set_tone_raw(2 | (enabled as u8), freq_word, gain);
    }

    #[inline(always)]
    fn set_tone1_freq_word(&mut self, freq_word: u16) {
        self.write_reg(REG_TONE1_FREQ, freq_word);
    }

    #[inline(always)]
    fn set_tone2_freq_word(&mut self, freq_word: u16) {
        self.write_reg(REG_TONE2_FREQ, freq_word);
    }

    fn set_tone1_gain(&mut self, gain: u8) {
        self.set_tone_gain_field(8, gain);
    }

    fn set_tone2_gain(&mut self, gain: u8) {
        self.set_tone_gain_field(0, gain);
    }

    fn enable_tone1(&mut self, enable: bool) {
        if enable {
            self.clamp_tone_mod_dev();
        }
        self.rmw_reg_bit(REG_TONE_GAIN, 1 << 15, enable);
    }

    fn enable_tone2(&mut self, enable: bool) {
        if enable {
            self.clamp_tone_mod_dev();
        }
        self.rmw_reg_bit(REG_TONE_GAIN, 1 << 7, enable);
    }

    fn mute_tones(&mut self) {
        self.write_reg(REG_TONE_GAIN, 0x0000);
        self.restore_tone_mod_dev();
    }

    #[inline(always)]
    fn seq_tone_gain(&self) -> u8 {
        self.tone_gain()
    }
    #[inline(always)]
    fn seq_capture_rx_pwr(&mut self) -> u16 {
        self.capture_rx_pwr()
    }
    #[inline(always)]
    fn seq_begin_sequence(&mut self) -> bool {
        self.begin_tone_sequence()
    }
    #[inline(always)]
    fn seq_step_note(&mut self, freq_hz: u16) {
        self.step_tone_note(freq_hz);
    }
    #[inline(always)]
    fn seq_mute_note(&mut self) {
        self.mute_tone_note();
    }
    #[inline(always)]
    fn seq_prepare_teardown(&mut self) {
        self.prepare_tone_teardown();
    }
    #[inline(always)]
    fn seq_finish_teardown(&mut self, rx_pwr: u16) {
        self.finish_tone_teardown(rx_pwr);
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RfPowerSequencer for Bk4829<'a, B> {
    fn tx_prepare(&mut self) {
        let cur_af = self.read_reg(REG_AF_LEVEL);
        if (cur_af & 0x000F) != 0 {
            self.saved_tx_af_level = cur_af;
        }
        self.set_volume_level(0);
        self.set_gpio_pin(0, false); // RX path off
        self.write_reg(REG_POWER_CTRL, POWER_CTRL_TX);
        // Apply TX subaudible tone configuration into REG_07/08/51/52 (with TX enable bit 15)
        self.apply_subaudible_hw(self.tx_subaudible, true);
    }

    fn tx_ramp_up(&mut self, target_power_level: u8) {
        let bias = if let Some(calib) = self.calib {
            calib.tx_power_bias(self.current_freq_hz, target_power_level)
        } else {
            (target_power_level.min(2) << 6) | 0x20
        };
        self.tx_ramp_up_bias(bias);
    }

    fn tx_unmute(&mut self) {
        self.tx_unmute_source(false);
    }

    fn tx_unmute_source(&mut self, tone_or_data: bool) {
        self.write_reg(REG_SYS_POWER, 0x0000);
        self.write_reg(
            REG_SYS_POWER,
            if tone_or_data {
                SYS_POWER_TX_TONE
            } else {
                SYS_POWER_TX
            },
        );
    }

    fn tx_mute(&mut self) {
        self.update_reg_bits(REG_SYS_POWER, 0x000A, 0);
    }

    fn tx_ramp_down(&mut self) {
        self.rf_power_off();
        self.bus.delay_ms(3);
        self.set_gpio_pin(1, false); // PA disable
    }

    fn tx_conclude(&mut self) {
        self.set_gpio_pin(0, true); // RX enable
        self.apply_reg_vals_packed(&[
            r3(REG_POWER_CTRL, POWER_CTRL_RX), // Restore 2.7V RX RF LDO for full sensitivity!
            r3(REG_SYS_POWER, 0x0000),
            r3(REG_SYS_POWER, SYS_POWER_RX),
        ]);
        self.apply_subaudible_hw(self.rx_subaudible, false);
        if self.saved_tx_af_level != 0 {
            self.write_reg(REG_AF_LEVEL, self.saved_tx_af_level);
        }
    }

    fn tx_state(&self) -> kernel::service::radio::TransceiverTxState {
        kernel::service::radio::TransceiverTxState::IdleRx
    }
}

impl<'a, B: Bk4829Bus> kernel::service::radio::RadioService for Bk4829<'a, B> {
    fn sleep(&mut self) {
        self.sleep();
    }

    fn wake(&mut self) {
        self.wake();
    }

    fn set_xtal_freq_trim(&mut self, trim: i16) {
        self.set_xtal_freq_trim(trim);
    }

    fn set_rf_led(&mut self, led: kernel::service::radio::RfLedState) {
        let hw = match led {
            kernel::service::radio::RfLedState::Off => StatusLed::Off,
            kernel::service::radio::RfLedState::RxGreen => StatusLed::Green,
            kernel::service::radio::RfLedState::TxRed => StatusLed::Red,
        };
        self.set_status_led(hw);
    }

    fn set_internal_loopback(&mut self, enabled: bool) {
        self.set_internal_loopback(enabled);
    }

    fn is_internal_loopback(&self) -> bool {
        self.loopback_active
    }

    fn set_af_mode_raw(&mut self, mode: u8) {
        const AF_LUT: [AfType; 10] = [
            AfType::Mute,
            AfType::Fm,
            AfType::Alarm,
            AfType::Beep,
            AfType::Baseband1,
            AfType::Baseband2,
            AfType::Ctco,
            AfType::Am,
            AfType::Fsko,
            AfType::Byp,
        ];
        let af = AF_LUT.get(mode as usize).copied().unwrap_or(AfType::Mute);
        if af != AfType::Mute {
            self.active_demod_af = af;
        }
        self.set_af(af);
    }

    fn set_agc_enabled(&mut self, enabled: bool) {
        self.set_agc(enabled);
    }

    fn read_diag_reg(&mut self, reg: u8) -> u16 {
        self.read_reg(reg)
    }

    fn write_diag_reg(&mut self, reg: u8, val: u16) {
        self.write_reg(reg, val);
    }

    fn read_gpio_state(&mut self) -> u16 {
        self.read_gpio_reg()
    }
}

