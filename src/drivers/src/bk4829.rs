//! High-assurance, zero-cost typestate driver for the BK4829 RF Transceiver.
//!
//! Provides a 128x16-bit shadow register cache to mathematically eliminate redundant
//! SPI bus transactions for high-performance DSP loops and CSMA/CA routines.

pub mod af;
pub mod agc;
pub mod fsk;
pub mod ops;
pub mod registers;
pub mod squelch;
pub mod subaudible;
pub mod tuning;

use kern_platform_traits::audio::AudioPa;
use kern_platform_traits::display::StatusLed;
use kern_platform_traits::radio::RadioBus;
use kern_platform_traits::time::Delay;
use registers::*;
use utils::units::{Frequency, Hertz};

/// Platform bus contract for the BK4829 transceiver (register bus + speaker PA gate + delay).
pub trait Bk4829Bus: RadioBus + AudioPa + Delay {}
impl<T: RadioBus + AudioPa + Delay> Bk4829Bus for T {}

// ── Hardware Enumerations ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AfType {
    Mute = 0,
    Fm = 1,
    Alarm = 2,
    Beep = 3,
    Baseband1 = 4, // RAW
    Baseband2 = 5, // USB
    Ctco = 6,      // CTCSS LF line
    Am = 7,
    Fsko = 8, // FSK modem output
    Byp = 9,  // Demodulator bypass
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FilterBw {
    Wide = 0,
    Narrow = 1,
    UltraNarrow = 2,
    WideOpen = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TxModulation {
    Fm = 0,
    Fsk = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CtcssTone {
    Hz67_0 = 0,
    Hz74_4 = 1,
    Hz254_1 = 39,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SquelchType {
    Carrier = 0,
    Ctcss = 1,
    Cdcss = 2,
}

// ── BK4829 Driver ───────────────────────────────────────────────────────────

const fn build_volatile_mask() -> [u32; 4] {
    let mut m = [0u32; 4];
    const VOL: &[u8] = &[
        0x00, 0x02, 0x07, 0x08, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x30, 0x32, 0x58, 0x59, 0x5E,
        0x5F, 0x61, 0x62, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x6B, 0x6C, 0x6D, 0x6E,
        0x6F, 0x7E,
    ];
    let mut i = 0;
    while i < VOL.len() {
        let r = VOL[i] as usize;
        m[r >> 5] |= 1u32 << (r & 31);
        i += 1;
    }
    m
}

const VOLATILE_REGS: [u32; 4] = build_volatile_mask();

#[inline(always)]
const fn is_volatile_reg(addr: u8) -> bool {
    addr >= 128 || (VOLATILE_REGS[(addr >> 5) as usize] & (1u32 << (addr & 31))) != 0
}

#[repr(C)]
pub struct Bk4829<'a, B> {
    pub(crate) tone_gain: u8,
    pub(crate) active_demod_af: AfType,
    pub(crate) rx_demod_active: bool,
    pub(crate) squelch_level: u8,
    pub(crate) squelch_open: bool,
    pub(crate) subaudible_matched: bool,
    pub(crate) tone_hold_polls: u8,
    pub(crate) tail_burst_latched: bool,
    pub(crate) loopback_active: bool,
    pub(crate) saved_tx_af_level: u16,
    pub(crate) saved_mod_dev: u16,
    pub(crate) baseline_xtal_trim: i16,
    pub(crate) cur_xtal_trim: i16,
    pub(crate) current_freq_hz: u32,
    pub(crate) shadow_valid: [u32; 4],
    pub(crate) shadow: [u16; 128],
    pub(crate) bus: B,
    pub(crate) calib: Option<&'a calib::ActiveCalib>,
    pub(crate) rx_subaudible: kernel::service::radio::SubaudibleTone,
    pub(crate) tx_subaudible: kernel::service::radio::SubaudibleTone,
    pub(crate) am_tracker: kernel::service::radio::AmLinearityTracker,
}

impl<'a, B: Bk4829Bus> Bk4829<'a, B> {
    /// Clear all cached shadow register validity bits (e.g. across soft reset).
    #[inline(always)]
    pub fn invalidate_shadow(&mut self) {
        self.shadow_valid = [0; 4];
    }

    /// Reads a 16-bit BK4829 register, returning the shadow cache for non-volatile registers.
    #[inline(never)]
    pub fn read_reg(&mut self, addr: u8) -> u16 {
        if !is_volatile_reg(addr) {
            let idx = (addr >> 5) as usize;
            let bit = 1u32 << (addr & 31);
            if (self.shadow_valid[idx] & bit) != 0 {
                return unsafe { *self.shadow.get_unchecked(addr as usize) };
            }
            let val = self.bus.read_reg(addr);
            if val != 0xFFFF {
                unsafe { *self.shadow.get_unchecked_mut(addr as usize) = val };
                self.shadow_valid[idx] |= bit;
            }
            return val;
        }
        self.bus.read_reg(addr)
    }

    /// Writes a 16-bit BK4829 register, eliding redundant bus writes for unchanged non-volatile values.
    #[inline(never)]
    pub fn write_reg(&mut self, addr: u8, val: u16) {
        if !is_volatile_reg(addr) {
            let idx = (addr >> 5) as usize;
            let bit = 1u32 << (addr & 31);
            let slot = unsafe { self.shadow.get_unchecked_mut(addr as usize) };
            if (self.shadow_valid[idx] & bit) != 0 && *slot == val {
                return;
            }
            *slot = val;
            self.shadow_valid[idx] |= bit;
        }
        self.bus.write_reg(addr, val);
    }

    #[inline(never)]
    pub(crate) fn apply_reg_vals_packed(&mut self, regs: &[[u8; 3]]) {
        for &[reg, lo, hi] in regs {
            self.write_reg(reg, u16::from_le_bytes([lo, hi]));
        }
    }

    pub(crate) fn apply_demod_af(&mut self, unmuted: bool) {
        if unmuted {
            self.set_af(self.active_demod_af);
            self.write_reg(REG_TX_MUTE, 0x3B18);
        } else {
            self.set_af(AfType::Mute);
            self.write_reg(REG_TX_MUTE, 0xBB18);
        }
    }

    fn finish_freq_tune(&mut self, freq_hz: u32, uhf_path: bool, low: u16, high: u16) {
        let old_uhf = self.current_freq_hz >= 174_000_000;
        let band_jump = (self.current_freq_hz >= 280_000_000) != uhf_path;
        self.current_freq_hz = freq_hz;
        let new_uhf = freq_hz >= 174_000_000;
        self.write_pll_words(low, high);
        self.update_gpio_reg(0x000C, if uhf_path { 0x0008 } else { 0x0004 });
        // Trigger BK4829 VCO tank re-calibration (REG_30 bit 15 rising edge) so PLL always locks.
        let reg30 = self.read_reg(REG_SYS_POWER);
        if reg30 != 0 && reg30 != 0xFFFF {
            self.write_reg(
                REG_SYS_POWER,
                if band_jump { 0x0000 } else { reg30 & !0x8000 },
            );
            self.write_reg(REG_SYS_POWER, reg30 | 0x8000);
        }
        if old_uhf != new_uhf && self.squelch_level > 0 {
            <Self as kernel::service::radio::RfSquelch>::set_squelch_level(
                self,
                self.squelch_level,
            );
        }
    }

    /// Clear `clear_mask` bits and set `set_mask` bits on a register via live RMW.
    #[inline(never)]
    pub(crate) fn update_reg_bits(&mut self, addr: u8, clear_mask: u16, set_mask: u16) {
        let val = (self.read_reg(addr) & !clear_mask) | set_mask;
        self.write_reg(addr, val);
    }

    #[inline(never)]
    fn rmw_reg_bit(&mut self, addr: u8, mask: u16, set: bool) {
        self.update_reg_bits(addr, mask, if set { mask } else { 0 });
    }

    fn pulse_fifo_bit(&mut self, mask: u16) {
        let cur = self.read_reg(REG_FSK_FIFO_CTRL);
        self.write_reg(REG_FSK_FIFO_CTRL, cur | mask);
        self.write_reg(REG_FSK_FIFO_CTRL, cur & !mask);
    }

    /// Read Chip ID from register 0x00.
    pub fn read_chip_id(&mut self) -> u16 {
        self.read_reg(REG_CHIP_ID)
    }

    /// Soft Reset: Clears RF core configuration.
    pub fn soft_reset(&mut self) {
        self.sleep();
    }

    pub fn set_crystal_trim(&mut self, trim: i16) {
        self.cur_xtal_trim = trim;
        let val = tuning::calculate_xtal_freq_low(trim);
        self.write_reg(REG_XTAL_FREQ_LOW, val);
    }

    /// Program a 23/24-bit Golay CDCSS codeword into `REG_08` (low 12 bits + high 12 bits).
    pub(crate) fn write_cdcss_golay_code(&mut self, octal_code: u16) {
        let golay = kernel::service::radio::tone::dcs_octal_to_golay23(octal_code);
        let low12 = (golay & 0x0FFF) as u16;
        let high12 = 0x8000 | (((golay >> 12) & 0x0FFF) as u16);
        self.write_reg(REG_CDCSS_CODE, low12);
        self.write_reg(REG_CDCSS_CODE, high12);
    }

    /// Apply a subaudible tone configuration (`None`, `Ctcss`, `DcsNormal`, `DcsInverted`)
    /// to hardware registers `REG_07`, `REG_08`, `REG_51`, and `REG_52`.
    /// On RX (`tx_enable == false`), `REG_51` bit 15 stays `0` for CTCSS so RX never arms sub-tone TX.
    pub(crate) fn apply_subaudible_hw(
        &mut self,
        tone: kernel::service::radio::SubaudibleTone,
        tx_enable: bool,
    ) {
        self.write_reg(REG_CXCSS_TAIL, subaudible::CXCSS_TAIL_NORMAL);
        let ctrl = match tone {
            kernel::service::radio::SubaudibleTone::None => {
                self.write_reg(REG_CXCSS_FREQ, subaudible::CTC2_55HZ_DETECT_REG);
                0x0000
            }
            kernel::service::radio::SubaudibleTone::Ctcss(deci_hz) => {
                self.write_reg(REG_CXCSS_FREQ, subaudible::CTC2_55HZ_DETECT_REG);
                self.write_reg(REG_CXCSS_FREQ, subaudible::ctcss_deci_hz_to_reg(deci_hz));
                if tx_enable {
                    subaudible::CXCSS_CTRL_CTCSS
                } else {
                    subaudible::CXCSS_CTRL_CTCSS & !0x8000
                }
            }
            kernel::service::radio::SubaudibleTone::DcsNormal(code)
            | kernel::service::radio::SubaudibleTone::DcsInverted(code) => {
                self.write_reg(REG_CXCSS_FREQ, subaudible::CDCSS_134_4HZ_BAUD_REG);
                self.write_cdcss_golay_code(code);
                if matches!(tone, kernel::service::radio::SubaudibleTone::DcsInverted(_)) {
                    subaudible::CXCSS_CTRL_CDCSS_INV
                } else {
                    subaudible::CXCSS_CTRL_CDCSS_NORM
                }
            }
        };
        self.write_reg(REG_CXCSS_CTRL, ctrl);
    }

    pub fn set_af(&mut self, af: AfType) {
        self.write_reg(REG_AF_ROUTING, 0x6042 | ((af as u16) << 8));
    }

    pub fn set_volume_level(&mut self, level: u8) {
        if level == 0 {
            let val = 11u16 << 12;
            self.write_reg(REG_AF_LEVEL, val);
            return;
        }
        let vol_idx = (level as usize).min(crate::audio::VOLUME_TABLE.len() - 1);
        let (mut rx_gain2, mut dac_gain) = crate::audio::VOLUME_TABLE[vol_idx];
        if let Some(calib) = self.calib {
            // Preserve factory calibration floor without double-attenuating normal levels:
            // scale relative to nominal 46 when calibrated below 46, and allow boost levels 6..=10
            // to reach full-scale cleanly.
            let max_vol = calib.volume_gain().clamp(32, 63);
            let max_dac = calib.dac_gain().clamp(11, 15);
            if vol_idx <= 5 {
                let prod = rx_gain2 as u32 * max_vol as u32;
                rx_gain2 = (((prod * 0x0591) >> 16) as u8).min(63); // / 46
                dac_gain = dac_gain.min(max_dac);
            } else {
                rx_gain2 = rx_gain2.max(max_vol).min(63);
                dac_gain = dac_gain.max(max_dac).min(15);
            }
        }
        let val = (11u16 << 12) | ((rx_gain2 as u16 & 0x3F) << 4) | (dac_gain as u16 & 0x0F);
        self.write_reg(REG_AF_LEVEL, val);
    }

    fn save_af_level(&mut self) -> bool {
        if self.saved_tx_af_level != 0 {
            return true;
        }
        let level = self.read_reg(REG_AF_LEVEL);
        if level & 0x000F == 0 {
            return false;
        }
        self.saved_tx_af_level = level;
        true
    }

    fn restore_af_level(&mut self) {
        let level = self.saved_tx_af_level;
        if level != 0 {
            self.saved_tx_af_level = 0;
            self.write_reg(REG_AF_LEVEL, level);
        }
    }

    fn duck_tone_af_level(&mut self) {
        if self.save_af_level() {
            let level = self.saved_tx_af_level;
            let rx_gain = ((level >> 4) & 0x3F).min(32);
            let dac_gain = (level & 0x000F).min(6);
            let ducked = (level & 0xF000) | (rx_gain << 4) | dac_gain;
            self.write_reg(REG_AF_LEVEL, ducked);
        }
    }

    pub fn set_mic_gain(&mut self, gain_db: u8) {
        let val = if gain_db < 5 {
            if let Some(calib) = self.calib {
                calib.mic_gain_db(gain_db)
            } else {
                match gain_db {
                    0 => 8,
                    1 => 14,
                    2 => 19,
                    3 => 24,
                    _ => 30,
                }
            }
        } else {
            gain_db
        };
        let gain_bits = (val.min(31) as u16) & 0x1F;
        self.write_reg(REG_MIC_GAIN, 0xE940 | gain_bits);
    }

    pub fn set_tone_gain(&mut self, gain: u8) {
        self.tone_gain = gain.min(127);
    }

    pub fn set_audio_profile(&mut self, _profile: u8) {}

    /// Current hardware tone generator gain (`0` = muted).
    #[inline(always)]
    pub fn tone_gain(&self) -> u8 {
        self.tone_gain
    }

    /// Capture the active RX power register word before isolating `REG_SYS_POWER` for tone playback.
    pub fn capture_rx_pwr(&mut self) -> u16 {
        let cur_pwr = self.read_reg(REG_SYS_POWER);
        if cur_pwr != 0xFFFF && (cur_pwr & 0x0001) != 0 {
            cur_pwr | 0x8000
        } else {
            SYS_POWER_RX
        }
    }

    /// Begin tone teardown: mute tone frequency, route AF to Mute, disable PA before RX power
    /// transition (eliminates LN4898 teardown pop), and restore FSK/tone gain prior to settle window.
    pub fn prepare_tone_teardown(&mut self) {
        self.write_reg(REG_TX_MUTE, 0xBB18);
        self.write_reg(REG_TONE1_FREQ, 0x0000);
        // Preserve Tone2 / FSK subcarrier gain (bits [7:0]) if hardware FSK modem is active
        let fsk_active = {
            let fsk_ctrl = self.read_reg(REG_FSK_CTRL);
            fsk_ctrl != 0xFFFF && (fsk_ctrl & 0x0001) != 0
        };
        let restored_tone_gain = if fsk_active { 0x00E0 } else { 0x0000 };
        self.write_reg(REG_TONE_GAIN, restored_tone_gain);
        self.set_af(AfType::Mute);
        self.restore_tone_mod_dev();
        self.bus.disable();
    }

    /// Complete tone teardown after the settle delay (while PA is disabled), pulsing VCO calib
    /// (`0x0000 -> rx_pwr | 0x8000`) cleanly and re-enabling the PA only if RX squelch is open.
    pub fn finish_tone_teardown(&mut self, rx_pwr: u16) {
        self.write_reg(REG_SYS_POWER, 0x0000);
        self.write_reg(REG_SYS_POWER, rx_pwr | 0x8000);
        self.restore_af_level();
        let unmuted = self.rx_demod_active && self.is_squelch_open();
        self.apply_demod_af(unmuted);
        if unmuted {
            crate::audio::AudioAmplifier::<B>::clear_hangover();
            self.bus.enable();
        }
    }

    pub fn begin_tone_sequence(&mut self) -> bool {
        self.write_reg(REG_TX_MUTE, 0xBB18);
        self.duck_tone_af_level();
        self.clamp_tone_mod_dev();
        self.set_af(AfType::Beep);
        let tone_cfg = 0x8000 | ((self.tone_gain as u16 & 0x7F) << 8);
        self.write_reg(REG_TONE_GAIN, tone_cfg);
        self.write_reg(REG_SYS_POWER, 0x0302);

        let was_amp_active = self.bus.is_enabled();
        if !was_amp_active {
            self.bus.enable();
        }
        was_amp_active
    }

    pub fn step_tone_note(&mut self, freq_hz: u16) {
        if freq_hz == 0 {
            self.write_reg(REG_TX_MUTE, 0xBB18);
            self.write_reg(REG_TONE1_FREQ, 0x0000);
        } else {
            let reg_val = af::tone_freq_to_reg(freq_hz);
            self.write_reg(REG_TONE1_FREQ, reg_val);
            self.write_reg(REG_TX_MUTE, 0x3B18);
        }
    }

    pub fn mute_tone_note(&mut self) {
        self.write_reg(REG_TX_MUTE, 0xBB18);
    }

    pub fn set_xtal_freq_trim(&mut self, trim: i16) {
        self.baseline_xtal_trim = trim;
        self.set_crystal_trim(trim);
    }

    /// Mute or unmute the microphone audio path into the RF modulator (REG_TX_MUTE).
    #[inline(always)]
    pub fn mute_mic(&mut self, mute: bool) {
        self.write_reg(REG_TX_MUTE, if mute { 0xBB18 } else { 0x3B18 });
    }

    /// Set PA bias/gain (REG_36). Only touches the PA register — never the
    /// power-enable (0x30) or bandgap/LDO (0x37) registers.
    pub fn set_rf_power(&mut self, level: u8) {
        let bias: u8 = match level {
            0 => 0x20, // Low
            1 => 0x60, // Medium
            _ => 0xA0, // High
        };
        self.set_rf_power_bias(bias);
    }

    /// Set calibrated PA bias directly into REG_36.
    pub fn set_rf_power_bias(&mut self, bias: u8) {
        let gain: u16 = if self.current_freq_hz < 280_000_000 {
            1 << 3
        } else {
            (4 << 3) | 2
        };
        self.write_reg(0x36, ((bias as u16) << 8) | (1 << 7) | gain);
    }

    /// Soft-start 8-step S-curve PA ramp-up with calibrated PA bias to minimize key-up
    /// `di/dt` supply droop and USB ground-bounce transients.
    pub fn tx_ramp_up_bias(&mut self, bias: u8) {
        self.update_gpio_reg(0x0060, 0x0020); // PA enable (Pin 1), RX disable (Pin 0)
        for step in 1..=8u16 {
            self.bus.delay_ms(1);
            self.set_rf_power_bias(((bias as u16 * step) >> 3) as u8);
        }
        self.bus.delay_ms(1);
    }

    /// PA off (REG_36 reset value used by init).
    pub fn rf_power_off(&mut self) {
        self.write_reg(0x36, 0x0022);
    }

    pub fn write_pll_words(&mut self, low: u16, high: u16) {
        self.write_reg(REG_PLL_LOW, low);
        self.write_reg(REG_PLL_HIGH, high);
    }

    pub fn set_squelch_profile(&mut self, th: &kernel::service::radio::squelch::SquelchThresholds) {
        let r4d = 0xA000 | (th.close_glitch & 0x00FF);
        // BK4829 REG_4E layout (DRT01-230605-C01 p.27): [15:12] = open_delay (3), [11:8] = close_delay (8).
        let r4e = 0x3800 | (th.open_glitch & 0x00FF);
        let r4f = ((th.close_noise & 0x007F) << 8) | (th.open_noise & 0x007F);
        let r78 = ((th.open_rssi & 0x00FF) << 8) | (th.close_rssi & 0x00FF);
        self.apply_reg_vals_packed(&[
            r3(REG_SQL_GLITCH_CLOSE, r4d),
            r3(REG_SQL_GLITCH_OPEN, r4e),
            r3(REG_SQL_NOISE, r4f),
            r3(REG_SQL_RSSI, r78),
        ]);
    }

    /// Acknowledge and clear pending hardware interrupts.
    #[inline(always)]
    pub fn clear_interrupts(&mut self) {
        self.write_reg(REG_INT_STATUS, 0);
    }

    /// Poll pending interrupt events from BK4829, update internal latch states, and clear IRQ.
    /// Per BK4829 silicon (`Falcon`/`ferrite` verified): writing `0` to `REG_02` latches the
    /// pending interrupt vector into `REG_02` for readback and clears `REG_0C[0]`.
    pub fn poll_interrupts(&mut self) -> u16 {
        let reg0c = self.read_reg(REG_STATUS);
        if reg0c == 0xFFFF {
            return 0;
        }
        if (reg0c & 0x0001) != 0 {
            self.write_reg(REG_INT_STATUS, 0);
            let irq = self.read_reg(REG_INT_STATUS);
            if irq == 0xFFFF {
                return 0;
            }

            if (irq & INT_SQUELCH_LOST) != 0 {
                self.squelch_open = true;
            }
            // BK4829 can latch both edges between polls; never let a stale close cancel a live carrier.
            if (irq & INT_SQUELCH_FOUND) != 0 && (reg0c & 0x0002) == 0 {
                self.squelch_open = false;
                self.subaudible_matched = false;
                self.tone_hold_polls = 0;
            }
            if (irq & (INT_CTCSS_FOUND | INT_CDCSS_FOUND)) != 0 {
                self.subaudible_matched = true;
                self.tone_hold_polls = 10;
            }
            if (irq & INT_CXCSS_TAIL) != 0 {
                self.tail_burst_latched = true;
                self.subaudible_matched = false;
                self.tone_hold_polls = 0;
            }
            if (irq & (INT_CTCSS_LOST | INT_CDCSS_LOST)) != 0 && self.tone_hold_polls == 0 {
                self.subaudible_matched = false;
            }
            irq
        } else {
            0
        }
    }

    pub fn is_squelch_open(&mut self) -> bool {
        self.poll_interrupts();
        if self.squelch_level == 0 {
            true
        } else {
            let reg0c = self.read_reg(REG_STATUS);
            if reg0c == 0xFFFF {
                self.squelch_open = false;
                return false;
            }
            let hw_open = ((reg0c >> 1) & 0x0001) != 0;
            self.squelch_open = hw_open;
            hw_open
        }
    }

    pub fn is_subaudible_matched(&mut self) -> bool {
        self.poll_interrupts();
        let reg0c = self.read_reg(REG_STATUS);
        let hw_match = match self.rx_subaudible {
            kernel::service::radio::SubaudibleTone::None => true,
            kernel::service::radio::SubaudibleTone::Ctcss(_) => (reg0c & (1 << 10)) != 0,
            kernel::service::radio::SubaudibleTone::DcsNormal(_) => (reg0c & (1 << 14)) != 0,
            kernel::service::radio::SubaudibleTone::DcsInverted(_) => (reg0c & (1 << 15)) != 0,
        };
        if hw_match {
            self.subaudible_matched = true;
            self.tone_hold_polls = 10;
            return true;
        }
        let hw_open = self.squelch_level == 0 || ((reg0c >> 1) & 0x0001) != 0;
        if hw_open && !self.tail_burst_latched && self.tone_hold_polls > 0 {
            self.tone_hold_polls -= 1;
            self.subaudible_matched = self.tone_hold_polls > 0;
            return true;
        }
        self.tone_hold_polls = 0;
        self.subaudible_matched = false;
        false
    }

    /// Check if hardware detected a 55 Hz CTC2 tail burst (bit 11 of `REG_0C`)
    /// or a 120°/180°/240° CTCSS phase shift reverse burst (bits `[13:12]` of `REG_0C`).
    pub fn has_tail_burst_detected(&mut self) -> bool {
        self.poll_interrupts();
        let reg0c = self.read_reg(REG_STATUS);
        let ctc2_55hz = (reg0c & (1 << 11)) != 0;
        let phase_shift = ((reg0c >> 12) & 0x03) != 0;
        let latched = self.tail_burst_latched;
        self.tail_burst_latched = false;
        latched || ctc2_55hz || phase_shift
    }

    pub fn get_snr(&mut self) -> u8 {
        let reg61 = self.read_reg(REG_SNR_VAL);
        (reg61 & 0xFF) as u8
    }

    pub fn get_glitch(&mut self) -> u8 {
        let reg63 = self.read_reg(REG_GLITCH_VAL);
        (reg63 & 0xFF) as u8
    }

    pub fn get_noise(&mut self) -> u8 {
        let reg65 = self.read_reg(REG_NOISE_VAL);
        (reg65 & 0x7F) as u8
    }

    /// Enable or disable internal TX-to-RX analog loopback (`REG_30 = 0xFFF7`, PA disabled).
    ///
    /// Couples the internal modulator and tone/CTCSS synthesizer directly into the receiver
    /// mixer through an internal attenuation path with zero RF emitted to the antenna.
    pub fn set_internal_loopback(&mut self, enabled: bool) {
        self.loopback_active = enabled;
        let sys_power = if enabled {
            // Strictly guarantee PA bias and external PA switch are OFF before enabling internal coupling
            self.rf_power_off();
            self.update_gpio_reg(0x0060, 0); // PA disable (Pin 1), isolate RX antenna switch (Pin 0)
            SYS_POWER_LOOPBACK
        } else {
            self.set_gpio_pin(0, true); // Restore RX antenna switch
            SYS_POWER_RX
        };
        self.write_reg(REG_POWER_CTRL, POWER_CTRL_RX);
        self.write_reg(REG_SYS_POWER, sys_power);
    }

    /// Read instantaneous voice/modulator amplitude (`Reg 0x64`).
    pub fn get_voice_amplitude(&mut self) -> u16 {
        self.read_reg(REG_AUDIO_AMP)
    }

    /// Read signed Automatic Frequency Control (AFC) frequency offset indicator (`Reg 0x6D`).
    pub fn get_afc_offset(&mut self) -> i16 {
        self.read_reg(REG_AFC_VAL) as i16
    }

    /// Read adjacent channel power ratio (`Reg 0x66`), returning `(upper_adj, lower_adj)`.
    pub fn get_adjacent_channel_power(&mut self) -> (u8, u8) {
        let val = self.read_reg(REG_ADJ_CH_PWR);
        (((val >> 8) & 0xFF) as u8, (val & 0xFF) as u8)
    }

    /// Read LNA peak RSSI indicator (`Reg 0x62` bits `[15:8]`).
    pub fn get_lna_peak_rssi(&mut self) -> u8 {
        ((self.read_reg(REG_LNA_PEAK_RSSI) >> 8) & 0xFF) as u8
    }

    /// Read internal AGC RSSI indicator (`Reg 0x62` bits `[7:0]`).
    pub fn get_agc_rssi(&mut self) -> u8 {
        (self.read_reg(REG_LNA_PEAK_RSSI) & 0xFF) as u8
    }

    /// Read AF TX/RX input amplitude in dB (`Reg 0x6F` bits `[6:0]`).
    pub fn get_af_amplitude_db(&mut self) -> u8 {
        (self.read_reg(REG_AF_AMP) & 0x7F) as u8
    }

    /// Read live front-end AGC gain index (`Reg 0x0F` bits `[15:13]`, valid under auto-AGC on BK4829 & BK4819).
    pub fn get_agc_index(&mut self) -> i8 {
        ((self.read_reg(REG_AGC_STATE) >> 13) & 0x07) as i8
    }

    pub fn sleep(&mut self) {
        self.write_reg(REG_SYS_POWER, 0x0000);
        self.write_reg(REG_POWER_CTRL, POWER_CTRL_SLEEP);
    }

    pub fn wake(&mut self) {
        // 1. Restore crystal oscillator and 2.7V RX RF LDO reference (REG_37 = 0x9F1F)
        self.write_reg(REG_POWER_CTRL, POWER_CTRL_RX);
        self.bus.delay_ms(5); // Essential 5ms startup delay for 26 MHz crystal oscillator to stabilize

        self.apply_reg_vals_packed(&[
            r3(REG_SYS_POWER, 0x0000),
            r3(REG_SYS_POWER, SYS_POWER_RX),
            r3(REG_TONE1_FREQ, 0x0000),
            r3(REG_TONE_GAIN, 0x0000),
        ]);
        self.apply_demod_af(false);

        // 4. Base GPIO state: RX enable (Pin 28) on, PA enable (Pin 29) off, LEDs off
        self.update_gpio_reg(0x0023, 0x0040);

        self.clear_interrupts();
    }

    #[inline(never)]
    pub fn set_filter_bandwidth_raw(&mut self, idx: u8) {
        const BW_REGS: [u16; 4] = [0x3028, 0x4048, 0x2058, 0x7E28];
        self.write_reg(REG_FILTER_BW, BW_REGS[(idx as usize) & 3]);
    }

    pub fn set_filter_bandwidth(&mut self, bw: FilterBw) {
        self.set_filter_bandwidth_raw(bw as u8);
    }

    pub fn set_deviation(&mut self, dev_hz: u32) {
        let (dev_val, _) = utils::math::div100_u16(dev_hz.min(65535) as u16);
        self.update_reg_bits(REG_MODULATION, 0x0FFF, dev_val & 0x0FFF);
    }

    pub fn set_agc_table(&mut self, table: &[u16; 5]) {
        for (i, &val) in table.iter().enumerate() {
            self.write_reg(0x10 + i as u8, val);
        }
    }

    /// Select external VHF vs UHF front-end bandpass and LNA path on REG_33.
    pub fn set_filter_path(&mut self, freq_hz: u32) {
        self.update_gpio_reg(
            0x000C,
            if freq_hz < 280_000_000 {
                0x0004
            } else {
                0x0008
            },
        );
    }

    pub fn set_frequency(&mut self, freq: Frequency<Hertz>) {
        let freq_changed = self.current_freq_hz != freq.raw();
        let was_rx = self.rx_demod_active;
        if freq_changed && was_rx {
            self.apply_demod_af(false);
        }

        let (low, high) = tuning::calculate_pll_dividers(freq);
        let f = freq.raw();
        self.finish_freq_tune(f, f >= 280_000_000, low, high);

        if freq_changed {
            self.clear_interrupts();
            if was_rx && self.is_squelch_open() {
                self.apply_demod_af(true);
            }
        }
    }

    /// Enter ultra-fast sweep mode: mutes AF once and clears stale interrupts so
    /// subsequent [`tune_sweep_fast`](Self::tune_sweep_fast) hops avoid per-step AF/IRQ churn.
    pub fn begin_fast_sweep(&mut self) {
        if self.rx_demod_active {
            self.apply_demod_af(false);
        }
        self.clear_interrupts();
    }

    /// Ultra-fast PLL-only frequency hop for scanning & spectrum sweeps (`800–1,200+ ch/s`).
    ///
    /// Exploits the 128-register shadow cache to elide unchanged `REG_PLL_HIGH` (same 655.36 kHz
    /// block) and `REG_GPIO` filter-path writes, reducing typical adjacent-step hops to **1 SPI
    /// write** (`REG_PLL_LOW`). Triggers a VCO tank re-calibration (`REG_30[15]`) only when
    /// crossing a `>= 2 MHz` sub-band jump or VHF↔UHF filter boundary.
    ///
    /// Returns `true` if a VCO tank re-calibration was issued (caller should allow ~2 ms lock
    /// settle instead of the ~0.8 ms in-band PLL settle).
    pub fn tune_sweep_fast(&mut self, freq: Frequency<Hertz>) -> bool {
        let f = freq.raw();
        let prev = self.current_freq_hz;
        let uhf_path = f >= 280_000_000;
        let band_jump = (prev >= 280_000_000) != uhf_path;
        let delta = f.abs_diff(prev);
        let needs_vco_cal = band_jump || prev == 0 || delta >= 2_000_000;

        self.current_freq_hz = f;
        let (low, high) = tuning::calculate_pll_dividers(freq);
        self.write_pll_words(low, high);
        if band_jump || prev == 0 {
            self.update_gpio_reg(0x000C, if uhf_path { 0x0008 } else { 0x0004 });
        }
        if needs_vco_cal {
            let reg30 = self.read_reg(REG_SYS_POWER);
            if reg30 != 0 && reg30 != 0xFFFF {
                self.write_reg(
                    REG_SYS_POWER,
                    if band_jump { 0x0000 } else { reg30 & !0x8000 },
                );
                self.write_reg(REG_SYS_POWER, reg30 | 0x8000);
            }
        }
        needs_vco_cal
    }

    /// Stage-1 single-register calibrated RSSI probe (`REG_67`) for fast-sweep instant rejection.
    #[inline(always)]
    pub fn probe_fast_rssi_dbm(&mut self) -> i16 {
        self.get_rssi_dbm()
    }

    /// Exit ultra-fast sweep mode, ensuring VCO lock, clean squelch profile, and AF routing.
    pub fn end_fast_sweep(&mut self) {
        let reg30 = self.read_reg(REG_SYS_POWER);
        if reg30 != 0 && reg30 != 0xFFFF {
            self.write_reg(REG_SYS_POWER, reg30 & !0x8000);
            self.write_reg(REG_SYS_POWER, reg30 | 0x8000);
        }
        if self.squelch_level > 0 {
            <Self as kernel::service::radio::RfSquelch>::set_squelch_level(
                self,
                self.squelch_level,
            );
        }
        self.clear_interrupts();
        if self.rx_demod_active && self.is_squelch_open() {
            self.apply_demod_af(true);
        }
    }

    pub fn get_rssi(&mut self) -> u16 {
        self.read_reg(REG_RSSI_VAL)
    }

    pub fn get_rssi_dbm(&mut self) -> i16 {
        let raw = self.get_rssi();
        if let Some(calib) = self.calib {
            calib.raw_rssi_to_dbm(raw)
        } else {
            squelch::raw_rssi_to_dbm(raw)
        }
    }

    #[inline(always)]
    fn update_gpio_reg(&mut self, clear_mask: u16, set_mask: u16) {
        self.update_reg_bits(REG_GPIO, clear_mask, set_mask);
    }

    pub fn set_status_led(&mut self, led: StatusLed) {
        self.update_gpio_reg(0x0003, led as u16);
    }

    /// Returns the shadowed BK4829 GPIO output register (`REG_GPIO`).
    #[inline(always)]
    pub fn read_gpio_reg(&mut self) -> u16 {
        self.read_reg(REG_GPIO)
    }

    pub fn set_gpio_pin(&mut self, pin: u8, high: bool) {
        let bit = 0x0040 >> pin;
        let (clear_mask, set_mask) = if high { (0, bit) } else { (bit, 0) };
        self.update_gpio_reg(clear_mask, set_mask);
    }

    pub fn set_agc(&mut self, enable: bool) {
        self.rmw_reg_bit(REG_AGC_CONFIG, 1 << 15, !enable);
    }

    /// Bind 64-byte active calibration reference and apply crystal trim to REG_3B.
    pub fn attach_calibration(&mut self, active_calib: &'a calib::ActiveCalib) {
        self.calib = Some(active_calib);
        self.set_crystal_trim(active_calib.xtal_freq_low());
    }

    pub fn new(bus: B) -> Self {
        let mut shadow = [0u16; 128];
        shadow[REG_GPIO as usize] = 0x9000;
        let mut shadow_valid = [0u32; 4];
        shadow_valid[(REG_GPIO >> 5) as usize] = 1u32 << (REG_GPIO & 31);
        Self {
            bus,
            tone_gain: 24,
            active_demod_af: AfType::Fm,
            rx_demod_active: false,
            calib: None,
            current_freq_hz: 144_000_000,
            squelch_level: 4,
            squelch_open: false,
            subaudible_matched: false,
            tone_hold_polls: 0,
            tail_burst_latched: false,
            loopback_active: false,
            saved_tx_af_level: 0,
            saved_mod_dev: 0,
            shadow_valid,
            shadow,
            baseline_xtal_trim: 0,
            cur_xtal_trim: 0,
            rx_subaudible: kernel::service::radio::SubaudibleTone::None,
            tx_subaudible: kernel::service::radio::SubaudibleTone::None,
            am_tracker: kernel::service::radio::AmLinearityTracker::new(),
        }
    }

    /// Initialize in-place on already-zeroed memory (avoids 320 B stack shadow + memcpy).
    pub unsafe fn init_zeroed(ptr: *mut Self, bus: B) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).bus), bus);
            (*ptr).tone_gain = 24;
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).active_demod_af), AfType::Fm);
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).calib), None);
            (*ptr).current_freq_hz = 144_000_000;
            (*ptr).squelch_level = 4;
            (*ptr).shadow[REG_GPIO as usize] = 0x9000;
            (*ptr).shadow_valid[(REG_GPIO >> 5) as usize] = 1u32 << (REG_GPIO & 31);
            core::ptr::write(
                core::ptr::addr_of_mut!((*ptr).rx_subaudible),
                kernel::service::radio::SubaudibleTone::None,
            );
            core::ptr::write(
                core::ptr::addr_of_mut!((*ptr).tx_subaudible),
                kernel::service::radio::SubaudibleTone::None,
            );
            core::ptr::write(
                core::ptr::addr_of_mut!((*ptr).am_tracker),
                kernel::service::radio::AmLinearityTracker::new(),
            );
        }
    }
}

const fn r3(reg: u8, val: u16) -> [u8; 3] {
    [reg, val as u8, (val >> 8) as u8]
}

const FM_AGC_PACKED: [[u8; 3]; 7] = [
    r3(REG_AGC_TABLE_0, 0x0318),
    r3(REG_AGC_TABLE_1, 0x033A),
    r3(REG_AGC_TABLE_2, 0x03DB),
    r3(REG_AGC_TABLE_3, 0x03DF),
    r3(REG_AGC_TABLE_MIN, 0x0210),
    r3(REG_AGC_TARGET, 0x2AB2),
    r3(0x7B, 0x73DC),
];

const AM_AGC_PACKED: [[u8; 3]; 7] = [
    r3(REG_AGC_TABLE_0, 0x007A),
    r3(REG_AGC_TABLE_1, 0x027B),
    r3(REG_AGC_TABLE_2, 0x037B),
    r3(REG_AGC_TABLE_3, 0x03BE),
    r3(REG_AGC_TABLE_MIN, 0x0000),
    r3(REG_AGC_TARGET, 0x1E28),
    r3(0x7B, 0x8420),
];

impl<'a, B: Bk4829Bus> Bk4829<'a, B> {
    pub fn init(&mut self) -> Result<(), ()> {
        let id = self.read_chip_id();
        if id != 0x4819 && id != 0x4829 {
            return Err(());
        }

        // 1. Soft reset pulse + shadow cache invalidation
        self.write_reg(0x00, 0x8000);
        self.bus.delay_ms(2);
        self.write_reg(0x00, 0x0000);
        self.invalidate_shadow();

        // 2. Complete BK4829 silicon DSP, IF, PLL, noise-gate, TX pre-emphasis, ALC, and RX setup
        // (3-byte packed entries eliminate 25% struct-padding bloat; FM AGC table shared with set_agc_listening_mode).
        static INIT_REG_PATCHES: [[u8; 3]; 32] = [
            r3(REG_POWER_CTRL, POWER_CTRL_RX),
            r3(REG_PA_CTRL, 0x0022),
            r3(0x1C, 0x07C0), // IF DSP filter coefficients
            r3(0x1D, 0xE555),
            r3(0x1E, 0x4C58),
            r3(0x1F, 0xC65A),
            r3(0x25, 0xC1BA), // Internal PLL/DSP reference bias
            r3(0x3A, 0x9A7C), // Synthesizer divider/lock bias
            r3(0x3E, 0x94C6), // Synthesizer / PLL loop filter bias
            r3(REG_AFC, 0x4691),
            r3(0x77, 0x88EF),
            r3(0x19, 0x104E),           // Enable MIC AGC
            r3(REG_EXPANDER, 0x0B40),   // BK4829 RX AF noise gate + HPF1
            r3(REG_COMPRESSOR, 0xAA00), // BK4829 TX AF noise gate + HPF1
            r3(0x2A, 0x6600),           // Audio gain1 time constant
            r3(0x2C, 0x1822),           // Audio pre-emphasis time constant & TX gain
            r3(0x2F, 0x9890),           // Audio TX limiter & RX emphasis gain
            r3(REG_ALC_TC, 0x2028),     // Audio ALC attack/decay time constants
            r3(REG_AGC_CONFIG, 0x303E), // AGC enable + DC filter bandwidth
            r3(0x46, 0x600A),           // Voice/VOX threshold baseline
            r3(0x4A, 0x5430),           // AFC timing
            r3(REG_MIC_GAIN, 0xE940 | 19),
            r3(REG_MODULATION, 0x3516), // Bit 12 = 1: TX FM deviation enabled
            r3(REG_FILTER_BW, 0x4048),  // Default 12.5 kHz narrowband filter preset
            r3(REG_AF_ROUTING, 0x6042), // Muted AF routing
            r3(REG_TX_MUTE, 0xBB18),
            r3(REG_GPIO, 0x9040), // Base GPIO state (RX path GPIO0 enabled, PA & LEDs off)
            r3(REG_CXCSS_FREQ, subaudible::CTC2_55HZ_DETECT_REG),
            r3(REG_CXCSS_TAIL, subaudible::CXCSS_TAIL_NORMAL),
            r3(REG_SYS_POWER, 0x0000),
            r3(REG_SYS_POWER, SYS_POWER_RX),
            r3(
                REG_INT_ENABLE,
                INT_SQUELCH_FOUND
                    | INT_SQUELCH_LOST
                    | INT_CXCSS_TAIL
                    | INT_CTCSS_FOUND
                    | INT_CTCSS_LOST
                    | INT_CDCSS_FOUND
                    | INT_CDCSS_LOST
                    | INT_VOX_FOUND
                    | INT_VOX_LOST
                    | INT_FSK_RX_FINISHED
                    | INT_FSK_FIFO_ALMOST_FULL
                    | INT_FSK_TX_FINISHED,
            ),
        ];
        self.apply_reg_vals_packed(&FM_AGC_PACKED);
        self.apply_reg_vals_packed(&INIT_REG_PATCHES);

        // 3. Default volume level 5 (Reg 0x48)
        self.set_volume_level(5);

        // 4. Squelch level 4 default profile and hardware amplifier shutdown
        self.squelch_level = 4;
        self.set_squelch_profile(&squelch::squelch_level_to_thresholds(4));
        self.bus.disable();

        self.clear_interrupts();

        Ok(())
    }
}

// ── Kernel Facet Trait Implementations ──────────────────────────────────────

impl<'a, B: Bk4829Bus> kernel::service::radio::RfChannel for Bk4829<'a, B> {
    #[inline(never)]
    fn configure_channel(&mut self, config: &kernel::service::radio::ChannelRecord) {
        let was_rx_active = self.rx_demod_active;
        if was_rx_active {
            if !crate::audio::AudioAmplifier::<B>::is_hangover_active() {
                self.bus.disable();
            }
            self.set_af(AfType::Mute);
        }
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
                let idx = ((p.agc - ::abi::RF_AGC_MANUAL_0).min(7) as u16) << 12;
                self.update_reg_bits(REG_AGC_CONFIG, 0x7000, idx);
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
        if p.demod_tap != 0 || p.audio_route == ::abi::RF_ROUTE_MUTED {
            <Self as kernel::service::RadioService>::set_af_mode_raw(
                self,
                p.demod_tap.saturating_sub(1),
            );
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
            if !crate::audio::AudioAmplifier::<B>::is_hangover_active() {
                self.bus.disable();
            }
        } else if self.read_reg(REG_AF_LEVEL) & 0x000F != 0 {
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
    fn clamp_tone_mod_dev(&mut self) {
        if self.saved_mod_dev == 0 {
            let cur = self.read_reg(REG_MODULATION);
            if cur != 0xFFFF {
                self.saved_mod_dev = 0x8000 | (cur & 0x0FFF);
                self.write_reg(REG_MODULATION, (cur & 0xF000) | 0x043C);
            }
        }
    }

    fn restore_tone_mod_dev(&mut self) {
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
        const AF_LUT: [AfType; 8] = [
            AfType::Mute,
            AfType::Fm,
            AfType::Mute,
            AfType::Mute,
            AfType::Baseband1,
            AfType::Baseband2,
            AfType::Mute,
            AfType::Am,
        ];
        self.set_af(AF_LUT.get(mode as usize).copied().unwrap_or(AfType::Mute));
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

#[cfg(test)]
mod tests {
    use super::*;
    use kernel::service::radio::{ModulationMode, RfModulation, RfPowerSequencer};

    struct MockBkBus {
        regs: [u16; 128],
        pending_irq: u16,
        pa_enabled: bool,
        last_reg30_seq: [u16; 2],
        write_count: u32,
    }

    impl MockBkBus {
        fn new() -> Self {
            let mut regs = [0u16; 128];
            regs[REG_CHIP_ID as usize] = 0x4829;
            Self {
                regs,
                pending_irq: 0,
                pa_enabled: false,
                last_reg30_seq: [0xFFFF; 2],
                write_count: 0,
            }
        }
    }

    impl kern_platform_traits::radio::RadioBus for MockBkBus {
        fn read_reg(&mut self, reg: u8) -> u16 {
            self.regs[reg as usize]
        }

        fn write_reg(&mut self, reg: u8, val: u16) {
            self.write_count = self.write_count.wrapping_add(1);
            if reg == REG_SYS_POWER {
                self.last_reg30_seq[0] = self.last_reg30_seq[1];
                self.last_reg30_seq[1] = val;
            }
            // Silicon behavior: writing 0 to REG_02 latches pending IRQ vector into REG_02 readback!
            if reg == REG_INT_STATUS && val == 0 {
                self.regs[REG_INT_STATUS as usize] = self.pending_irq;
                self.pending_irq = 0;
                self.regs[REG_STATUS as usize] &= !0x0001;
                return;
            }
            self.regs[reg as usize] = val;
        }
    }

    impl Delay for MockBkBus {
        fn delay_ms(&mut self, _ms: u32) {}
        fn delay_us(&mut self, _us: u32) {}
    }

    impl kern_platform_traits::audio::AudioPa for MockBkBus {
        fn enable(&mut self) {
            self.pa_enabled = true;
        }
        fn disable(&mut self) {
            self.pa_enabled = false;
        }
        fn is_enabled(&self) -> bool {
            self.pa_enabled
        }
    }

    #[test]
    fn bk4829_init_rx_switch_fm_tx_dev_and_mic_gain_registers() {
        let mut bk = Bk4829::new(MockBkBus::new());
        assert!(bk.init().is_ok());

        // 1. RX antenna/LNA switch (GPIO0 = 0x0040) must be enabled immediately after init.
        assert_ne!(bk.bus.regs[REG_GPIO as usize] & 0x0040, 0);

        // 2. FM modulation must keep REG_40 bit 12 (TX FM deviation enable) SET, not cleared!
        <Bk4829<'_, MockBkBus> as RfModulation>::set_modulation(&mut bk, ModulationMode::Fm);
        assert_ne!(bk.bus.regs[REG_MODULATION as usize] & 0x1000, 0);

        // 3. Mic gain must write REG_7D (0xE940 | gain), never clobbering REG_44 TX filter coeff.
        bk.bus.regs[0x44] = 0x9009;
        bk.set_mic_gain(3);
        assert_eq!(bk.bus.regs[0x44], 0x9009);
        assert_eq!(bk.bus.regs[REG_MIC_GAIN as usize], 0xE940 | 24);

        // 4. TX unmute must issue 0x0000 -> SYS_POWER_TX (0xC1FE) rising edge for MIC ADC + TX DSP.
        let pre_tx_af = bk.bus.regs[REG_AF_LEVEL as usize];
        bk.tx_prepare();
        assert_eq!(bk.bus.regs[REG_AF_LEVEL as usize] & 0x000F, 0);
        bk.tx_unmute();
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_TX]);
        bk.tx_conclude();
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_RX]);
        // 5. TX conclude must restore exact 16-bit REG_AF_LEVEL without volume escalation!
        assert_eq!(bk.bus.regs[REG_AF_LEVEL as usize], pre_tx_af);

        // 6. Filter bandwidth presets must match BK4829 register table (0x3028 / 0x4048 / 0x2058).
        bk.set_filter_bandwidth(FilterBw::Wide);
        assert_eq!(bk.bus.regs[REG_FILTER_BW as usize], 0x3028);
        bk.set_filter_bandwidth(FilterBw::Narrow);
        assert_eq!(bk.bus.regs[REG_FILTER_BW as usize], 0x4048);
        bk.set_filter_bandwidth(FilterBw::UltraNarrow);
        assert_eq!(bk.bus.regs[REG_FILTER_BW as usize], 0x2058);

        // 7. Band jump must pulse REG_30 VCO calibration (0x0000 -> SYS_POWER_RX).
        bk.set_frequency(Frequency::new(433_500_000));
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_RX]);

        // 8. Tone teardown must keep VCO_CALIB bit 15 set (0x0000 -> SYS_POWER_RX), never 0x3FF1!
        let pwr = bk.capture_rx_pwr();
        assert_ne!(pwr & 0x8000, 0);
        bk.finish_tone_teardown(pwr);
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_RX]);

        // 9. Compander & scrambler must use REG_31/REG_71 without clobbering REG_40 or REG_28/REG_29 noise gates.
        let r40_before = bk.bus.regs[REG_MODULATION as usize];
        assert_eq!(bk.bus.regs[REG_EXPANDER as usize], 0x0B40);
        assert_eq!(bk.bus.regs[REG_COMPRESSOR as usize], 0xAA00);
        <Bk4829<'_, MockBkBus> as RfModulation>::set_compander(
            &mut bk,
            kernel::service::radio::CompanderMode::Both,
        );
        assert_ne!(bk.bus.regs[REG_MOD_CTRL as usize] & (1 << 3), 0);
        assert_eq!(bk.bus.regs[REG_EXPANDER as usize], 0x0B40);
        assert_eq!(bk.bus.regs[REG_COMPRESSOR as usize], 0xAA00);
        <Bk4829<'_, MockBkBus> as RfModulation>::set_scrambler(
            &mut bk,
            kernel::service::radio::ScramblerMode::InvertFrequency(2),
        );
        assert_ne!(bk.bus.regs[REG_MOD_CTRL as usize] & (1 << 1), 0);
        assert_eq!(bk.bus.regs[REG_MODULATION as usize], r40_before);

        // 10. Tone/FSK TX unmute must select SYS_POWER_TX_TONE (0xC3FA, AF_DAC on & MIC_ADC off).
        bk.tx_unmute_source(true);
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_TX_TONE]);

        // 11. Hardware AM demodulator sets REG_31[0]=1, REG_42=0x6F5C, REG_43=0x345C & 7-reg AM AGC;
        // FM restores 7-reg FM AGC + REG_1D=0xE555; USB/SSB sets Zero-IF REG_1D=0x0000.
        assert_eq!(bk.bus.regs[0x25], 0xC1BA);
        assert_eq!(bk.bus.regs[0x3A], 0x9A7C);
        <Bk4829<'_, MockBkBus> as RfModulation>::set_modulation(&mut bk, ModulationMode::Am);
        assert_ne!(bk.bus.regs[REG_MOD_CTRL as usize] & 1, 0);
        assert_eq!(bk.bus.regs[0x42], 0x6F5C);
        assert_eq!(bk.bus.regs[REG_FILTER_BW as usize], 0x345C);
        assert_eq!(bk.bus.regs[REG_AGC_TABLE_0 as usize], 0x007A);
        assert_eq!(bk.bus.regs[REG_AGC_TARGET as usize], 0x1E28);
        assert_eq!(bk.bus.regs[0x7B], 0x8420);
        <Bk4829<'_, MockBkBus> as RfModulation>::set_modulation(&mut bk, ModulationMode::Usb);
        assert_eq!(bk.bus.regs[REG_IF_COEFF as usize], 0x0000);
        <Bk4829<'_, MockBkBus> as RfModulation>::set_modulation(&mut bk, ModulationMode::Fm);
        assert_eq!(bk.bus.regs[REG_MOD_CTRL as usize] & 1, 0);
        assert_eq!(bk.bus.regs[0x42], 0x6B5A);
        assert_eq!(bk.bus.regs[REG_IF_COEFF as usize], 0xE555);
        assert_eq!(bk.bus.regs[REG_AGC_TABLE_0 as usize], 0x0318);
        assert_eq!(bk.bus.regs[REG_AGC_TARGET as usize], 0x2AB2);
        assert_eq!(bk.bus.regs[0x7B], 0x73DC);

        // 11b. Live AGC index reads REG_0F<15:13>; manual AGC profile sets REG_7E<14:12>; BFO tunes REG_1D NCO.
        bk.bus.regs[REG_AGC_STATE as usize] = 3 << 13;
        assert_eq!(bk.get_agc_index(), 3);
        let mut prof = ::abi::KrxRfProfile::CW;
        prof.agc = ::abi::RF_AGC_MANUAL_0 + 2;
        <Bk4829<'_, MockBkBus> as RfModulation>::apply_rf_profile(&mut bk, &prof);
        assert_eq!((bk.bus.regs[REG_AGC_CONFIG as usize] >> 12) & 0x07, 2);
        assert_ne!(bk.bus.regs[REG_IF_COEFF as usize] & 0x1FFF, 0);

        // 12. Subaudible RX keeps REG_51[15]=0 for CTCSS and strictly discriminates DcsNormal vs DcsInverted.
        use kernel::service::radio::{RfSubaudible, SubaudibleTone};
        bk.set_rx_subaudible(SubaudibleTone::Ctcss(885));
        assert_eq!(bk.bus.regs[REG_CXCSS_CTRL as usize] & 0x8000, 0);
        bk.set_rx_subaudible(SubaudibleTone::DcsNormal(0o023));
        bk.bus.regs[REG_STATUS as usize] = 1 << 15; // Inverted code on air must NOT match DcsNormal!
        assert!(!bk.is_subaudible_matched());
        bk.bus.regs[REG_STATUS as usize] = 1 << 14; // Normal code on air matches DcsNormal!
        assert!(bk.is_subaudible_matched());

        // 13. REG_02 write-0-then-read silicon interrupt latching.
        bk.bus.regs[REG_STATUS as usize] = 0x0001;
        bk.bus.regs[REG_INT_STATUS as usize] = 0x0000; // Stale readback before write-0!
        bk.bus.pending_irq = INT_CXCSS_TAIL;
        assert!(bk.has_tail_burst_detected());
    }

    #[test]
    fn fast_sweep_elides_pll_high_and_vco_recal_in_band() {
        let mut bk = Bk4829::new(MockBkBus::new());
        bk.init().unwrap();
        bk.set_frequency(Frequency::new(145_000_000));
        bk.begin_fast_sweep();

        // Adjacent 12.5 kHz hop inside same 655.36 kHz PLL-high block:
        // shadow elides REG_PLL_HIGH & REG_GPIO, no VCO recal -> exactly 1 SPI write!
        let before = bk.bus.write_count;
        let recal = bk.tune_sweep_fast(Frequency::new(145_012_500));
        assert!(!recal);
        assert_eq!(bk.bus.write_count - before, 1);

        // Next 12.5 kHz hop: still 1 SPI write!
        let before2 = bk.bus.write_count;
        assert!(!bk.tune_sweep_fast(Frequency::new(145_025_000)));
        assert_eq!(bk.bus.write_count - before2, 1);

        // Sub-band jump >= 2 MHz triggers VCO tank recalibration
        assert!(bk.tune_sweep_fast(Frequency::new(147_500_000)));

        // Band jump VHF -> UHF switches GPIO filter path and pulses REG_30 = 0 -> SYS_POWER_RX
        assert!(bk.tune_sweep_fast(Frequency::new(433_500_000)));
        assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_RX]);

        // Probe RSSI works cleanly during sweep
        bk.bus.regs[REG_RSSI_VAL as usize] = 140; // (140 >> 1) - 160 = -90 dBm
        assert_eq!(bk.probe_fast_rssi_dbm(), -90);

        bk.end_fast_sweep();
    }
}
