//! Host unit tests and mock transceiver for the declarative `Radio<R>` engine.

use super::*;
use crate::service::radio::*;
use utils::units::Frequency;

struct MockChip {
    rx_hz: u32,
    tx_hz: u32,
    carrier: bool,
    muted: bool,
    tx_on: bool,
    pa_level: u8,
    led: RfLedState,
    cfg_count: u32,
    illegal_retune_while_tx: bool,
    tx_mod_muted: bool,
}

impl MockChip {
    fn new() -> Self {
        Self {
            rx_hz: 0,
            tx_hz: 0,
            carrier: false,
            muted: true,
            tx_on: false,
            pa_level: 0,
            led: RfLedState::Off,
            cfg_count: 0,
            illegal_retune_while_tx: false,
            tx_mod_muted: false,
        }
    }
}

impl RfChannel for MockChip {
    fn configure_channel(&mut self, config: &ChannelRecord) {
        if self.tx_on {
            self.illegal_retune_while_tx = true;
        }
        self.rx_hz = config.effective_rx_freq().raw();
        self.cfg_count += 1;
    }
    fn set_rx_frequency(&mut self, freq: Frequency<utils::units::Hertz>) {
        self.rx_hz = freq.raw();
    }
    fn set_tx_frequency(&mut self, freq: Frequency<utils::units::Hertz>) {
        self.tx_hz = freq.raw();
    }
    fn set_power_level(&mut self, _level: RfPowerLevel) {}
}
impl RfFineTuning for MockChip {
    fn set_crystal_trim(&mut self, _: i16) {}
    fn set_pll_offset_10hz(&mut self, _: i16) {}
    fn get_crystal_trim(&mut self) -> i16 {
        0
    }
    fn set_sub_hz_offset(&mut self, _: u32, _: i16) {}
}
impl RfModulation for MockChip {
    fn set_modulation(&mut self, _: ModulationMode) {}
    fn set_bandwidth(&mut self, _: Bandwidth) {}
    fn set_deviation(&mut self, _: DeviationLimit) {}
    fn set_compander(&mut self, _: CompanderMode) {}
    fn set_scrambler(&mut self, _: ScramblerMode) {}
}
impl RfSquelch for MockChip {
    fn set_squelch_level(&mut self, _: u8) {}
    fn set_squelch_thresholds(&mut self, _: &SquelchThresholds) {}
    fn get_signal_metrics(&mut self) -> SignalMetrics {
        SignalMetrics {
            rssi_dbm: -110,
            snr: 0,
            noise: 0,
            glitch: 0,
            carrier_open: self.carrier,
        }
    }
    fn is_carrier_open(&mut self) -> bool {
        self.carrier
    }
    fn get_rssi_dbm(&mut self) -> i16 {
        -110
    }
    fn get_snr(&mut self) -> u8 {
        0
    }
    fn get_glitch(&mut self) -> u8 {
        0
    }
    fn get_noise(&mut self) -> u8 {
        0
    }
}
impl RfSubaudible for MockChip {
    fn set_rx_subaudible(&mut self, _: SubaudibleTone) {}
    fn set_tx_subaudible(&mut self, _: SubaudibleTone) {}
    fn is_subaudible_matched(&mut self) -> bool {
        false
    }
    fn send_css_tail(&mut self, _: CssTailMode) {}
}
impl RfFskPhy for MockChip {
    fn fsk_configure_phy(&mut self, _: &FskPhyConfig) -> Result<(), ()> {
        Ok(())
    }
    fn fsk_enable(&mut self, _: bool) {}
    fn fsk_enable_rx(&mut self, _: bool) {}
    fn fsk_enable_tx(&mut self, _: bool) {}
    fn fsk_clear_rx_fifo(&mut self) {}
    fn fsk_clear_tx_fifo(&mut self) {}
    fn fsk_read_status(&mut self) -> FskPhyStatus {
        FskPhyStatus::default()
    }
    fn fsk_read_fifo(&mut self, _: &mut [u16]) -> usize {
        0
    }
    fn fsk_write_fifo(&mut self, _: &[u16]) -> usize {
        0
    }
    fn fsk_set_tone_gain(&mut self, _: u8) {}
    fn fsk_set_baud_divider(&mut self, _: u16) {}
    fn fsk_set_deviation(&mut self, _: u16) {}
    fn fsk_rearm_rx(&mut self) {}
    fn send_fsk_packet_with_timeout(&mut self, _: &[u16], _: u16) -> Result<(), ()> {
        Ok(())
    }
}
impl RfToneGenerator for MockChip {
    fn set_tone1_raw(&mut self, _: u16, _: u8, _: bool) {}
    fn set_tone2_raw(&mut self, _: u16, _: u8, _: bool) {}
    fn set_tone1_freq_word(&mut self, _: u16) {}
    fn set_tone2_freq_word(&mut self, _: u16) {}
    fn set_tone1_gain(&mut self, _: u8) {}
    fn set_tone2_gain(&mut self, _: u8) {}
    fn enable_tone1(&mut self, _: bool) {}
    fn enable_tone2(&mut self, _: bool) {}
    fn mute_tones(&mut self) {}
}
impl RfAudioPath for MockChip {
    fn set_af_response(&mut self, _: &AfResponse) {}
    fn set_mic_gain(&mut self, _: u8) {}
    fn set_rf_volume(&mut self, _: u8) {}
    fn set_tone_gain(&mut self, _: u8) {}
    fn mute_audio(&mut self, muted: bool) {
        self.muted = muted;
    }
    fn mute_mic(&mut self, m: bool) {
        self.tx_mod_muted = m;
    }
}
impl RfAgc for MockChip {
    fn set_agc_mode(&mut self, _: AgcListeningMode, _: bool) {}
    fn set_agc_speed(&mut self, _: AgcSpeed) {}
    fn set_agc_table(&mut self, _: &[u16; 5]) {}
    fn get_agc_index(&mut self) -> i8 {
        0
    }
}
impl RfPowerSequencer for MockChip {
    fn tx_prepare(&mut self) {
        self.tx_on = true;
    }
    fn tx_ramp_up(&mut self, level: u8) {
        self.pa_level = level;
    }
    fn tx_unmute(&mut self) {}
    fn tx_mute(&mut self) {}
    fn tx_ramp_down(&mut self) {
        self.pa_level = 0;
    }
    fn tx_conclude(&mut self) {
        self.tx_on = false;
    }
    fn tx_state(&self) -> TransceiverTxState {
        if self.tx_on {
            TransceiverTxState::ActiveTransmit
        } else {
            TransceiverTxState::IdleRx
        }
    }
}
impl RadioService for MockChip {
    fn sleep(&mut self) {}
    fn wake(&mut self) {}
    fn set_xtal_freq_trim(&mut self, _: i16) {}
    fn set_rf_led(&mut self, led: RfLedState) {
        self.led = led;
    }
}

#[test]
fn declarative_tx_thermal_and_crash_recovery() {
    let mut r = Radio::new(MockChip::new());
    let env = RadioEnv::NOMINAL;

    // 1. Dry-TX bench safety blocks RF emission cleanly.
    let mut dry = env;
    dry.dry_tx = true;
    assert_eq!(
        r.request_tx_start(Actor::Wire(0), tier::FG, TxPayload::Voice, &dry),
        TxRefusal::DryTx
    );
    assert!(!r.is_tx());

    // 2. App acquires TX + crashes -> revoke_actor immediately unkeys & restores RX!
    assert_eq!(
        r.request_tx_start(Actor::Proc(3), tier::FG, TxPayload::Voice, &env),
        TxRefusal::Granted
    );
    assert!(r.is_tx() && r.chip().tx_on && r.chip().led == RfLedState::TxRed);
    assert!(r.revoke_actor(Actor::Proc(3)));
    assert!(!r.is_tx() && !r.chip().tx_on && r.chip().led == RfLedState::Off);
    assert!(!r.chip().illegal_retune_while_tx);

    // 3. Thermal 85C cutoff aborts TX automatically on tick.
    assert_eq!(
        r.request_tx_start(Actor::INPUT, tier::EXCL, TxPayload::Voice, &env),
        TxRefusal::Granted
    );
    let mut hot = env;
    hot.mcu_temp_deci_c = 860;
    let mut aborted = false;
    for _ in 0..35 {
        let (ev, _) = r.tick_10ms(&hot);
        if ev == RadioEvent::TotExpired {
            aborted = true;
            break;
        }
    }
    assert!(aborted && !r.is_tx() && !r.chip().tx_on);
    assert!(r.thermal_lockout);

    // Verify 5.0 °C thermal cooldown hysteresis: 83.0 °C stays locked, 79.5 °C unlocks.
    let mut warm = env;
    warm.mcu_temp_deci_c = 830;
    let _ = r.tick_10ms(&warm);
    assert!(r.thermal_lockout);
    assert_eq!(
        r.request_tx_start(Actor::INPUT, tier::EXCL, TxPayload::Voice, &warm),
        TxRefusal::ThermalCutoff
    );
    let mut cool = env;
    cool.mcu_temp_deci_c = 795;
    let _ = r.tick_10ms(&cool);
    assert!(!r.thermal_lockout);

    // 4. FSK TX respects TxGate (battery critical blocks FSK too!).
    let mut crit = env;
    crit.battery_critical = true;
    assert_eq!(
        r.fsk_send(Actor::Proc(4), b"HELLO", &crit),
        Err(TxRefusal::BatteryCritical)
    );
    // 5. 1750 Hz tone burst must NOT assert REG_50 master TX mute (which would mute Tone1!).
    assert!(r.trigger_1750hz(Actor::INPUT, 500, &env));
    assert!(r.is_tx() && !r.chip().tx_mod_muted);
    r.stop_tx_now();
}

#[test]
fn same_freq_vfos_do_not_alias_tx_slot() {
    let mut r = Radio::new(MockChip::new());
    r.tune(VfoSlot::VfoA, 145_500_000, None, None);
    r.tune(VfoSlot::VfoB, 145_500_000, None, None);
    assert_eq!(
        r.request_tx_start(
            Actor::INPUT,
            tier::EXCL,
            TxPayload::Voice,
            &RadioEnv::NOMINAL
        ),
        TxRefusal::Granted
    );
    assert!(r.is_slot_tx(VfoSlot::VfoA));
    assert!(!r.is_slot_tx(VfoSlot::VfoB));
    r.stop_tx_now();
    assert!(r.claims.winner(RfRes::SPK).is_none());

    // Regression: KRX Proc TX claim must also be released on stop_tx_now so RX unmutes.
    assert_eq!(
        r.request_tx_start(
            Actor::Proc(2),
            tier::FG,
            TxPayload::Voice,
            &RadioEnv::NOMINAL
        ),
        TxRefusal::Granted
    );
    r.request_tx_stop();
    assert!(r.claims.winner(RfRes::SPK).is_none());
    assert!(r.claims.winner(RfRes::TX).is_none());
    r.chip_mut().carrier = true;
    let _ = r.tick_10ms(&RadioEnv::NOMINAL);
    assert!(!r.chip().muted);
}

#[test]
fn snapshot_computes_iaru_s_meter() {
    let mut r = Radio::new(MockChip::new());
    r.rssi_avg[0] = -93; // IARU VHF S9
    assert_eq!(r.snapshot(0, 0, 0).s_meter, 9);
    r.rssi_avg[0] = -123; // 30 dB below S9 -> S4
    assert_eq!(r.snapshot(0, 0, 0).s_meter, 4);
    r.rssi_avg[0] = -147; // noise floor -> S0
    assert_eq!(r.snapshot(0, 0, 0).s_meter, 0);
}

#[test]
fn tx_lock_blocks_every_emission_path_and_quenches_active_tx() {
    let mut r = Radio::new(MockChip::new());
    r.tune(VfoSlot::VfoA, 145_500_000, None, None);

    let locked = RadioEnv {
        tx_locked: true,
        ..RadioEnv::NOMINAL
    };

    // 1. Physical PTT, Wire, KRX Proc, 1750 Hz burst, FSK, symbols, and PA diag writes all denied.
    assert_eq!(
        r.handle_ptt(PttMode::Momentary, true, 100, Actor::INPUT, &locked),
        PttOutcome::Started(TxRefusal::TxLocked)
    );
    assert_eq!(
        r.request_tx_start(Actor::Wire(0), tier::FG, TxPayload::Voice, &locked),
        TxRefusal::TxLocked
    );
    assert_eq!(
        r.request_tx_start(Actor::Proc(4), tier::FG, TxPayload::Baseband, &locked),
        TxRefusal::TxLocked
    );
    assert!(!r.trigger_1750hz(Actor::INPUT, 500, &locked));
    assert_eq!(
        r.fsk_send(Actor::Proc(2), b"APRS", &locked),
        Err(TxRefusal::TxLocked)
    );
    assert!(!r.emit_symbol_word(0x1234));
    assert!(!r.write_diag_reg(0x30, 0xC3FA));
    assert!(!r.write_diag_reg(0x36, 0xFFFF));
    assert!(!r.is_tx());
    assert!(!r.chip().tx_on);

    // 2. Enabling TX Lock mid-transmission immediately quenches active TX on next tick.
    assert_eq!(
        r.request_tx_start(
            Actor::INPUT,
            tier::EXCL,
            TxPayload::Voice,
            &RadioEnv::NOMINAL
        ),
        TxRefusal::Granted
    );
    assert!(r.is_tx());
    let (ev, _) = r.tick_10ms(&locked);
    assert_eq!(ev, RadioEvent::TxEnded);
    assert!(!r.is_tx());
    assert!(!r.chip().tx_on);
}

#[test]
fn declarative_rf_profile_persists_across_tunes_and_revokes_on_actor_exit() {
    let mut r = Radio::new(MockChip::new());
    let ook = ::abi::KrxRfProfile::OOK_ENVELOPE;
    r.set_rf_profile(Actor::Proc(7), Some(&ook));
    assert_eq!(r.profile_owner, 7);
    assert!(r.monitor);
    let gen_before = r.applied.rx_gen;

    // Sweeping frequencies via tune() must preserve the active profile.
    r.tune(VfoSlot::VfoA, 433_920_000, None, None);
    assert_eq!(r.profile_owner, 7);
    assert_ne!(r.applied.rx_gen, gen_before);
    assert_eq!(r.active_profile.mode, ::abi::RF_MODE_AM);
    assert_eq!(r.active_profile.bandwidth, ::abi::RF_BW_WIDE_OPEN);

    // Unrelated actor exit must NOT revoke PID 7's profile.
    assert!(!r.revoke_actor(Actor::Proc(8)));
    assert_eq!(r.profile_owner, 7);

    // Owning process exit automatically revokes the profile and reconciles back to VFO defaults.
    let gen_pre_revoke = r.applied.rx_gen;
    assert!(r.revoke_actor(Actor::Proc(7)));
    assert_eq!(r.profile_owner, 0);
    assert_ne!(r.applied.rx_gen, gen_pre_revoke);
}

#[test]
fn fuzz_orthogonal_rf_profiles_and_presets() {
    let mut r = Radio::new(MockChip::new());
    // Verify all zero-cost const presets apply cleanly and revoke cleanly.
    for preset in [
        ::abi::KrxRfProfile::OOK_ENVELOPE,
        ::abi::KrxRfProfile::APRS_PACKET,
        ::abi::KrxRfProfile::SPECTRUM_SWEEP,
        ::abi::KrxRfProfile::CW,
        ::abi::KrxRfProfile::SSB_USB,
        ::abi::KrxRfProfile::RAW_DISCRIMINATOR,
    ] {
        r.set_rf_profile(Actor::Proc(3), Some(&preset));
        assert_eq!(r.profile_owner, 3);
        r.tune(VfoSlot::VfoA, 144_800_000, None, None);
        assert_eq!(r.profile_owner, 3);
        assert!(r.revoke_actor(Actor::Proc(3)));
        assert_eq!(r.profile_owner, 0);
    }

    // Fuzz 512 arbitrary/out-of-range KrxRfProfile structs (must never panic or OOB).
    let mut rng = 0x1357_9BDFu32;
    let mut next = || -> u32 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng
    };
    for i in 0..512u32 {
        let p = ::abi::KrxRfProfile {
            mode: next() as u8,
            bandwidth: next() as u8,
            agc: next() as u8,
            af_filter: next() as u8,
            audio_route: next() as u8,
            compander: next() as u8,
            scrambler: next() as u8,
            flags: next() as u8,
            deviation_hz: next() as u16,
            bfo_offset_hz: next() as i16,
            demod_tap: next() as u8,
            squelch_mode: next() as u8,
            reserved: next() as u16,
        };
        let pid = ((i % 200) + 1) as u8;
        r.set_rf_profile(Actor::Proc(pid), Some(&p));
        r.tune(VfoSlot::VfoA, 433_920_000, None, None);
        assert!(r.revoke_actor(Actor::Proc(pid)));
        assert_eq!(r.profile_owner, 0);
    }
}
