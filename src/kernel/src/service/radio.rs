//! Comprehensive, Multi-Tiered RF Radio Subsystem Contracts.

pub mod af;
pub mod agc;
pub mod birdie;
pub mod channel;
pub mod claims;
pub mod engine;
pub mod event;
pub mod fsk;
pub mod modulation;
pub mod power_seq;
pub mod record;
pub mod router;
pub mod scan;
#[cfg(test)]
mod sil;
pub mod squelch;
pub mod tone;
pub mod tone_gen;
pub mod tuner;
pub mod tx;
pub mod vernier;
pub mod view;
pub mod vox;
pub mod watch;

pub use af::*;
pub use agc::*;
pub use birdie::*;
pub use channel::*;
pub use claims::*;
pub use engine::*;
pub use event::*;
pub use fsk::*;
pub use modulation::*;
pub use power_seq::*;
pub use record::*;
pub use router::*;
pub use scan::*;
pub use squelch::*;
pub use tone::*;
pub use tone_gen::*;
pub use tuner::*;
pub use tx::*;
pub use vernier::*;
pub use view::*;
pub use vox::*;
pub use watch::*;

/// Transceiver front-panel RF status indicator state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RfLedState {
    Off = 0,
    RxGreen = 1,
    TxRed = 2,
}

/// Full composite RF Radio Service contract combining granular facets with audio, AGC, and tone generation.
pub trait RadioService:
    RfChannel
    + RfFineTuning
    + RfModulation
    + RfSquelch
    + RfSubaudible
    + RfFskPhy
    + RfToneGenerator
    + RfAudioPath
    + RfAgc
    + RfPowerSequencer
{
    fn sleep(&mut self);
    fn wake(&mut self);
    fn set_xtal_freq_trim(&mut self, trim: i16);

    /// Drive the transceiver RX/TX status indicator LED through the radio driver's shadowed GPIO state.
    fn set_rf_led(&mut self, _led: RfLedState) {}

    /// Enable or disable internal TX-to-RX analog loopback (`Reg 0x30 = 0xFFF7`, PA disabled).
    ///
    /// Couples the internal modulator and tone/CTCSS synthesizer directly into the receiver
    /// mixer through an internal attenuation path with zero RF emitted to the antenna.
    /// Ideal for silent CTCSS deviation calibration, mic audio level checking, and AFC offset tuning.
    fn set_internal_loopback(&mut self, _enabled: bool) {}

    /// Query whether internal TX-to-RX analog loopback mode is currently active.
    fn is_internal_loopback(&self) -> bool {
        false
    }

    /// Select an audio demodulator output path by ABI `RF_AF_MODE` index.
    fn set_af_mode_raw(&mut self, _mode: u8) {}

    /// Enable or disable receiver AGC tracking.
    fn set_agc_enabled(&mut self, _enabled: bool) {}

    /// Read a transceiver diagnostic register (or `0` when unsupported).
    fn read_diag_reg(&mut self, _reg: u8) -> u16 {
        0
    }

    /// Write a transceiver diagnostic register (already TX-gated by `Radio`).
    fn write_diag_reg(&mut self, _reg: u8, _val: u16) {}

    /// Read the transceiver's auxiliary GPIO status word (or `0` when unsupported).
    fn read_gpio_state(&mut self) -> u16 {
        0
    }
}
