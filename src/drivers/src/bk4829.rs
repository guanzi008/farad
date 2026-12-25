//! High-assurance, zero-cost typestate driver for the BK4829 RF Transceiver.
//!
//! Provides a 128x16-bit shadow register cache to mathematically eliminate redundant
//! SPI bus transactions for high-performance DSP loops and CSMA/CA routines.

pub mod af;
pub mod agc;
pub mod fsk;
pub mod ops;
pub mod registers;
mod service;
pub mod squelch;
pub mod subaudible;
#[cfg(test)]
mod tests;
pub mod tuning;

use kern_platform_traits::audio::{AudioPa, pa_owner};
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
    pub(crate) silent_pa: bool,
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

    /// Map UI beep loudness level (`1..=10`) to clean BK4829 `(REG_70 tone gain 0..=90, REG_48 DAC gain 2..=15)`.
    /// `REG_70` stays strictly `<= 0x60` (max clean sine) for ~18 dB + `REG_48<3:0>` for ~12 dB = ~30 dB total.
    #[inline(always)]
    fn beep_gain_regs(level: u8) -> (u16, u16) {
        let lvl = (level as u16).min(10);
        let dev = lvl.saturating_sub(1) * 10;
        let dac = (lvl << 1).clamp(1, 15);
        (dev, dac)
    }

    fn apply_tone_af_level(&mut self) {
        if self.save_af_level() {
            let level = self.saved_tx_af_level;
            let rx_gain = ((level >> 4) & 0x3F).min(32);
            let (_, dac_gain) = Self::beep_gain_regs(self.tone_gain);
            let tone_af = (level & 0xF000) | (rx_gain << 4) | dac_gain.max(1);
            self.write_reg(REG_AF_LEVEL, tone_af);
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

    /// Set UI beep loudness (`0` = muted, `1..=10` = ~30 dB monotonic `REG_70` + `REG_48<3:0>` curve).
    pub fn set_tone_gain(&mut self, gain: u8) {
        self.tone_gain = gain.min(10);
        if self.saved_tx_af_level != 0 && self.tone_gain != 0 {
            self.apply_tone_af_level();
            let (dev, _) = Self::beep_gain_regs(self.tone_gain);
            self.write_reg(REG_TONE_GAIN, 0x8000 | (dev << 8));
        }
    }

    /// Apply one of the 5 calibrated RX/TX EQ profiles (`0=Flat, 1=Clean, 2=Mid, 3=Boost, 4=Max`)
    /// onto BK4829 `REG_54/55/75` (RX) and `REG_44/45/74` (TX).
    pub fn set_audio_profile(&mut self, profile: u8) {
        use kernel::service::radio::{AfResponse, RfAudioPath as _};
        const PROFILES: [[i8; 4]; 5] = [
            [0, 0, 0, 0],   // 0: Flat (stock neutral reference)
            [-2, -1, -2, 0], // 1: Clean (tame low rumble & hiss)
            [-3, 2, -2, 2], // 2: Mid (communications voice presence)
            [2, 3, 1, 2],   // 3: Boost (rich loud speaker output)
            [4, 4, 3, 4],   // 4: Max (maximum weak-signal punch)
        ];
        let p = PROFILES[(profile as usize).min(4)];
        self.set_af_response(&AfResponse {
            rx_300: p[0],
            rx_3k: p[1],
            tx_300: p[2],
            tx_3k: p[3],
        });
    }

    /// Apply BK4829 AF emphasis/filter mode (`REG_2B`):
    /// `0=Standard`, `1=Flat Data`, `2=Bright`, `3=Deep Bass`, `4=Raw Disc`.
    pub fn set_af_filter(&mut self, filter: u8) {
        let reg = match filter {
            1 => 0x0101, // Bypass RX de-emphasis + TX pre-emphasis (packet/APRS/SSTV)
            2 => 0x1000, // RX_AF_FILTER=01: +5.8 dB @ 2.5 kHz crisp voice lift
            3 => 0x0400, // HPF300_DIS=1: +8 dB @ 400 Hz warm full-body audio
            4 => 0x0707, // Full RX+TX HPF/LPF/emphasis bypass (raw discriminator)
            _ => 0x0000, // Standard 300 Hz HPF + 3 kHz LPF + 6 dB/oct emphasis
        };
        self.write_reg(REG_FILTERS, reg);
    }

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
        self.bus.release(pa_owner::TONE);
        // Gate the LN4898 through the VCO-calibration settle window unless a source that is
        // independent of the BK4829 AF path (DAC voice, external receiver) still owns it.
        if !self.bus.is_held_by(pa_owner::DAC | pa_owner::EXT) {
            self.bus.set_power(false);
        }
    }

    /// Complete tone teardown after the settle delay (while PA is disabled), pulsing VCO calib
    /// (`0x0000 -> rx_pwr | 0x8000`) cleanly and re-enabling the PA if RX squelch is open
    /// or an external audio source (`prop::AUD_PATH = 1`, e.g. BK1080 FM) owns the PA.
    pub fn finish_tone_teardown(&mut self, rx_pwr: u16) {
        self.write_reg(REG_SYS_POWER, 0x0000);
        self.write_reg(REG_SYS_POWER, rx_pwr | 0x8000);
        self.restore_af_level();
        let unmuted = self.rx_demod_active && self.is_squelch_open();
        self.apply_demod_af(unmuted);
        if unmuted && !self.silent_pa {
            self.bus.claim(pa_owner::RX);
        } else {
            self.bus.release(pa_owner::RX);
        }
        if self.bus.claims() != 0 {
            self.bus.set_power(true);
        }
    }

    pub fn begin_tone_sequence(&mut self) -> bool {
        self.write_reg(REG_TX_MUTE, 0xBB18);
        self.apply_tone_af_level();
        self.clamp_tone_mod_dev();
        self.set_af(AfType::Beep);
        let (dev, _) = Self::beep_gain_regs(self.tone_gain);
        self.write_reg(REG_TONE_GAIN, 0x8000 | (dev << 8));
        self.write_reg(REG_SYS_POWER, 0x0302);

        let was_amp_active = self.bus.is_enabled();
        self.bus.claim(pa_owner::TONE);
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
            tone_gain: 5,
            active_demod_af: AfType::Fm,
            rx_demod_active: false,
            silent_pa: false,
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
            (*ptr).tone_gain = 5;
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
        self.bus.release(pa_owner::RX | pa_owner::TONE);

        self.clear_interrupts();

        Ok(())
    }
}
