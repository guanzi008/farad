//! Audio hardware abstraction traits.

/// Owner bits for the shared speaker power amplifier claim mask ([`AudioPa::claim`]).
pub mod pa_owner {
    /// Demodulated RF receive audio (squelch open).
    pub const RX: u8 = 1 << 0;
    /// Transceiver-synthesized UI / roger tones.
    pub const TONE: u8 = 1 << 1;
    /// MCU `DAC` baseband tone voice ([`super::DacToneOut`]).
    pub const DAC: u8 = 1 << 2;
    /// External audio source routed by userland (`prop::AUD_PATH`, e.g. broadcast FM receiver).
    pub const EXT: u8 = 1 << 3;
    pub const ALL: u8 = RX | TONE | DAC | EXT;
}

/// Shared speaker Power Amplifier (PA) with per-owner claim arbitration.
///
/// The board owns one claim register per physical amplifier; every handle to that amplifier
/// (transceiver bus, system amplifier driver) observes the same mask. The amplifier is powered
/// while any owner holds a claim and is gated off only when the last owner releases it, so no
/// audio source can cut another one.
pub trait AudioPa {
    /// Drive the amplifier enable line.
    fn set_power(&mut self, on: bool);
    /// Current amplifier enable line state.
    fn is_enabled(&self) -> bool;
    /// Current owner claim mask ([`pa_owner`]).
    fn claims(&self) -> u8;
    /// Store a new owner claim mask.
    fn set_claims(&mut self, mask: u8);

    /// Acquire the amplifier for `owner`; powers it on.
    fn claim(&mut self, owner: u8) {
        let mask = self.claims() | owner;
        self.set_claims(mask);
        self.set_power(true);
    }

    /// Release `owners`; powers the amplifier off once no claim remains.
    fn release(&mut self, owners: u8) {
        let mask = self.claims() & !owners;
        self.set_claims(mask);
        if mask == 0 {
            self.set_power(false);
        }
    }

    /// Returns `true` while any of `owners` holds a claim.
    fn is_held_by(&self, owners: u8) -> bool {
        (self.claims() & owners) != 0
    }
}

/// Square-wave / triangle baseband tone generator on an MCU `DAC` output.
pub trait DacToneOut {
    /// Start (or retune) a continuous tone at `freq_hz`.
    fn start_tone(&mut self, freq_hz: u16);
    /// Silence the tone while holding the output at mid-rail DC (pop-free between notes).
    fn park(&mut self);
    /// Power down the generator and return the output pin to high-Z analog.
    fn stop(&mut self);
}

/// Continuous Audio Input & ADC Sampling Hardware Control.
pub trait AudioCapture {
    fn start_capture(&mut self, rate_hz: u16) -> Result<(), ()>;
    fn read_samples(&mut self, out: &mut [i16]) -> usize;
    fn stop_capture(&mut self);
    fn is_capturing(&self) -> bool;
}

/// Low-level MCU ADC/DAC analog voice frontend backing `AudioCaptureDriver`.
pub trait VoiceAdcBackend {
    /// Power up DC bias DAC + ADC and select the microphone input channel.
    fn begin_voice_bias(&mut self);
    /// Re-select the voice ADC channel (guards against battery telemetry sharing the ADC).
    fn select_voice_channel(&mut self);
    /// Perform one 12-bit ADC conversion on the active voice channel.
    fn read_voice_sample(&mut self) -> i32;
    /// Power down DC bias DAC and restore default ADC channel.
    fn end_voice_bias(&mut self);
    /// Non-blocking abort probe (e.g. keypad press during capture batch).
    fn should_abort(&self) -> bool;
}

/// Baseband / audio sample encoding (Audit §2 & Blueprint Rev 2 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleEncoding {
    Pcm16Mono = 0,
    Iq16 = 1,
}

/// Stream format descriptor for DMA-backed audio or IQ capture/playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SampleFormat {
    pub rate_hz: u32,
    pub block_samples: u16,
    pub encoding: SampleEncoding,
    pub _reserved: u8,
}

/// Timestamped DMA ring-buffer stream event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleEvent {
    HalfReady { timestamp_us: u32 },
    FullReady { timestamp_us: u32 },
    Overrun { dropped_blocks: u16 },
}

/// Typed audio/baseband streaming error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleError {
    Busy = 1,
    UnsupportedRate = 2,
    DmaFault = 3,
}

/// Timestamped, DMA-friendly baseband/audio stream contract.
pub trait SampleStream {
    fn format(&self) -> SampleFormat;
    fn start(&mut self) -> Result<(), SampleError>;
    fn poll_event(&mut self) -> Result<Option<SampleEvent>, SampleError>;
    fn stop(&mut self);
}

/// Canonical audio/voice codec identifiers for built-in or loadable `.mod` codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum CodecKind {
    Pcm16 = 0,
    ImaAdpcm = 1,
    Codec2 = 2,
    M17 = 3,
    Opus = 4,
    G729 = 5,
    Ambe = 6,
}

/// Capability flags for [`CodecDescriptor::flags`].
pub mod codec_flag {
    pub const CAN_ENCODE: u8 = 1 << 0;
    pub const CAN_DECODE: u8 = 1 << 1;
    pub const FIXED_FRAME: u8 = 1 << 2;
    pub const REQUIRES_FPU: u8 = 1 << 3;
}

/// 16-byte ($2^4$) universal audio codec descriptor.
///
/// Costs 0 bytes of Flash when unused; allows constrained Cortex-M0+ targets to load
/// codecs on demand as `.mod` kernel modules while larger targets (M3/M4F/RISC-V/Linux)
/// can link them directly behind the exact same [`AudioCodec`] contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct CodecDescriptor {
    pub kind: u16,
    pub frame_samples: u16,
    pub encoded_bytes: u16,
    pub flags: u8,
    pub channels: u8,
    pub rate_hz: u32,
    pub bitrate_bps: u32,
}

const _: () = {
    assert!(core::mem::size_of::<CodecDescriptor>() == 16);
    assert!(core::mem::align_of::<CodecDescriptor>() == 4);
};

/// Typed error returned by [`AudioCodec`] encode/decode operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CodecError {
    Unsupported = 1,
    BadFrameLen = 2,
    OutputTooSmall = 3,
    CorruptStream = 4,
}

/// Zero-heap, target-agnostic audio/voice codec contract for kernel modules & DSP pipelines.
pub trait AudioCodec {
    fn descriptor(&self) -> CodecDescriptor;
    fn reset(&mut self);
    fn encode(&mut self, pcm_in: &[i16], out: &mut [u8]) -> Result<usize, CodecError>;
    fn decode(&mut self, encoded_in: &[u8], pcm_out: &mut [i16]) -> Result<usize, CodecError>;
}
