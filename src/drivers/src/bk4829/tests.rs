//! Host unit tests for the BK4829 transceiver driver.

use super::*;
use kernel::service::radio::{ModulationMode, RfModulation, RfPowerSequencer};

struct MockBkBus {
    regs: [u16; 128],
    pending_irq: u16,
    pa_enabled: bool,
    pa_claims: u8,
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
            pa_claims: 0,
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
    fn set_power(&mut self, on: bool) {
        self.pa_enabled = on;
    }
    fn is_enabled(&self) -> bool {
        self.pa_enabled
    }
    fn claims(&self) -> u8 {
        self.pa_claims
    }
    fn set_claims(&mut self, mask: u8) {
        self.pa_claims = mask;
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
    // Also verify beep_gain (1..=10) scales both REG_70 (0..=96 clean sine) and REG_48<3:0>
    // monotonically across ~30 dB and restores REG_AF_LEVEL cleanly on teardown.
    let af_before_beep = bk.bus.regs[REG_AF_LEVEL as usize];
    bk.set_tone_gain(1);
    let _ = bk.begin_tone_sequence();
    assert_eq!(bk.bus.regs[REG_TONE_GAIN as usize], 0x8000);
    assert_eq!(bk.bus.regs[REG_AF_LEVEL as usize] & 0x000F, 2);
    bk.set_tone_gain(10);
    assert_eq!(bk.bus.regs[REG_TONE_GAIN as usize], 0x8000 | (90u16 << 8));
    assert_eq!(bk.bus.regs[REG_AF_LEVEL as usize] & 0x000F, 15);
    bk.prepare_tone_teardown();
    let pwr = bk.capture_rx_pwr();
    assert_ne!(pwr & 0x8000, 0);
    bk.finish_tone_teardown(pwr);
    assert_eq!(bk.bus.last_reg30_seq, [0x0000, SYS_POWER_RX]);
    assert_eq!(bk.bus.regs[REG_AF_LEVEL as usize], af_before_beep);

    // 9. Audio profile EQ (REG_54/55/75), AF filter (REG_2B), compander & scrambler (REG_31)
    // must program their exact silicon registers without clobbering REG_40 or REG_28/REG_29.
    bk.set_audio_profile(0);
    assert_eq!(bk.bus.regs[0x54], 0x9009);
    assert_eq!(bk.bus.regs[0x75], 0xF50B);
    bk.set_audio_profile(4);
    assert_ne!(bk.bus.regs[0x54], 0x9009);
    bk.set_af_filter(1);
    assert_eq!(bk.bus.regs[REG_FILTERS as usize], 0x0101);
    bk.set_af_filter(2);
    assert_eq!(bk.bus.regs[REG_FILTERS as usize], 0x1000);
    bk.set_af_filter(3);
    assert_eq!(bk.bus.regs[REG_FILTERS as usize], 0x0400);
    bk.set_af_filter(4);
    assert_eq!(bk.bus.regs[REG_FILTERS as usize], 0x0707);
    bk.set_af_filter(0);
    assert_eq!(bk.bus.regs[REG_FILTERS as usize], 0x0000);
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
