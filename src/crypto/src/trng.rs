//! Physical TRNG & Forward-Secure CSPRNG Sponge (Ascon-320 Duplex).
//!
//! Strictly independent of MCU UID and device root keys so RNG outputs can never
//! leak hardware identity or key material. Entropy is harvested solely from physical
//! noise domains (cold-boot SRAM metastability, ADC thermal/quantization LSBs,
//! dual-oscillator clock jitter, RF noise floor, and asynchronous human/bus events).
//!
//! All-zero `const fn new()` places `HardwareTrng` cleanly in `.bss` (`0 B` Flash `.data`).
//! Includes NIST SP 800-90B continuous Repetition Count Testing (RCT), conservative
//! min-entropy accounting, and post-squeeze key erasure (backtracking resistance).

use crate::ascon::AsconPermutation;

/// Physical entropy domain tag mixed into every sponge absorption for domain separation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EntropySource {
    /// Cold-boot uninitialized SRAM power-up metastability bits.
    SramBoot = 1,
    /// ADC thermal & quantization LSBs (internal temp sensor, VREFINT, VBAT).
    AdcThermal = 2,
    /// Asynchronous oscillator/timer phase jitter (SysTick CVR vs TIM2 vs LSI/RTC).
    ClockJitter = 3,
    /// Wideband RF front-end thermal noise floor (RSSI / noise / glitch LSBs).
    RfNoise = 4,
    /// Asynchronous external event arrival timing (keypad, USB, UART).
    AsyncEvent = 5,
}

/// Continuous Entropy Health Monitor (NIST SP 800-90B Repetition Count Test)
/// and conservative min-entropy accumulator (all-zero initial state -> `.bss`).
#[derive(Debug, Clone, Copy)]
pub struct EntropyHealth {
    pub last_sample: u32,
    pub entropy_bits: u16,
    pub repeat_count: u8,
    flags: u8, // bit 0: has_sample, bit 1: unhealthy
}

impl EntropyHealth {
    /// Minimum physical min-entropy bits required to report [`Self::is_seeded`].
    pub const SEEDED_MIN_BITS: u16 = 128;
    const FLAG_HAS_SAMPLE: u8 = 1 << 0;
    const FLAG_UNHEALTHY: u8 = 1 << 1;

    pub const fn new() -> Self {
        Self {
            last_sample: 0,
            entropy_bits: 0,
            repeat_count: 0,
            flags: 0,
        }
    }

    #[inline(always)]
    pub const fn is_healthy(&self) -> bool {
        (self.flags & Self::FLAG_UNHEALTHY) == 0
    }

    /// Repetition Count Test (RCT): detects stuck noise sources.
    /// Returns `false` if the same raw sample occurs `>= 8` times consecutively.
    pub fn test_sample(&mut self, sample: u32) -> bool {
        if (self.flags & Self::FLAG_HAS_SAMPLE) != 0 && sample == self.last_sample {
            self.repeat_count = self.repeat_count.saturating_add(1);
            if self.repeat_count >= 7 {
                self.flags |= Self::FLAG_UNHEALTHY;
                return false;
            }
        } else {
            self.last_sample = sample;
            self.repeat_count = 0;
            self.flags |= Self::FLAG_HAS_SAMPLE;
        }
        true
    }

    /// Returns `true` once at least 128 bits of healthy physical entropy have been absorbed.
    #[inline(always)]
    pub const fn is_seeded(&self) -> bool {
        self.is_healthy() && self.entropy_bits >= Self::SEEDED_MIN_BITS
    }
}

impl Default for EntropyHealth {
    fn default() -> Self {
        Self::new()
    }
}

/// Forward-secure 320-bit Ascon-duplex TRNG/CSPRNG pool (all-zero initial state -> `.bss`).
pub struct HardwareTrng {
    state: AsconPermutation,
    counter: u32,
    pub health: EntropyHealth,
}

impl HardwareTrng {
    /// Domain-separated TRNG IV (`"TRNG"` + version `2`).
    const TRNG_IV: u64 = 0x5452_4E47_0000_0200;

    pub const fn new() -> Self {
        Self {
            state: AsconPermutation::new(),
            counter: 0,
            health: EntropyHealth::new(),
        }
    }

    /// Returns `true` when the pool has absorbed `>= 128` bits of healthy physical entropy.
    #[inline(always)]
    pub const fn is_seeded(&self) -> bool {
        self.health.is_seeded()
    }

    /// Absorb a 32-bit word directly into the sponge without affecting the live-source RCT.
    pub fn absorb_raw(&mut self, source: EntropySource, word: u32) {
        if self.counter == 0 {
            self.state.x[0] = Self::TRNG_IV;
        }
        self.counter = self.counter.wrapping_add(1);
        self.state.x[0] ^= word as u64;
        self.state.x[1] ^= ((self.counter << 8) | (source as u32)) as u64;
        self.state.permute(6);
    }

    /// Credit conservative physical min-entropy bits (saturated at 256).
    #[inline(always)]
    pub fn credit_entropy(&mut self, est_bits: u8) {
        self.health.entropy_bits = self
            .health
            .entropy_bits
            .saturating_add(est_bits as u16)
            .min(256);
    }

    /// Absorb a single 32-bit physical noise sample from `source`, crediting `est_bits`
    /// only when the continuous Repetition Count Test passes.
    #[inline(never)]
    pub fn absorb_entropy(&mut self, source: EntropySource, sample: u32, est_bits: u8) {
        let ok = self.health.test_sample(sample);
        self.absorb_raw(source, sample);
        if ok && est_bits > 0 {
            self.credit_entropy(est_bits);
        }
    }

    /// Absorb an aligned 32-bit physical word slice (e.g. cold-boot `.uninit` SRAM metastability).
    /// Credits `est_bits` only if the words are non-constant.
    pub fn absorb_words(&mut self, source: EntropySource, words: &[u32], est_bits: u8) {
        if let Some(&first) = words.first() {
            let mut varies = false;
            for &w in words {
                varies |= w != first;
                self.absorb_raw(source, w);
            }
            if varies && est_bits > 0 {
                self.credit_entropy(est_bits);
            }
        }
    }

    /// Fill `buf` with cryptographically whitened random bytes, mixing live `jitter`
    /// and immediately erasing the squeezed rate word for forward secrecy.
    #[inline(never)]
    pub fn fill_bytes(&mut self, buf: &mut [u8], jitter: u32) {
        self.absorb_entropy(EntropySource::ClockJitter, jitter, 0);

        let mut offset = 0usize;
        while offset < buf.len() {
            self.state.permute(12);
            let word = (self.state.x[0] as u32).to_le_bytes();
            let n = (buf.len() - offset).min(4);
            for i in 0..n {
                buf[offset + i] = word[i];
            }
            offset += n;
            self.counter = self.counter.wrapping_add(1);
            // Fast key erasure: zero squeezed rate word before next permutation.
            self.state.x[0] = 0;
            self.state.x[1] ^= self.counter as u64;
        }

        // Final backtracking-resistance ratchet.
        self.state.x[0] = 0;
        self.state.x[2] ^= jitter as u64;
        self.state.x[3] ^= self.counter as u64;
        self.state.permute(12);
    }

    /// Generate a forward-secure 32-bit random word.
    pub fn get_u32(&mut self, jitter: u32) -> u32 {
        let mut val = [0u8; 4];
        self.fill_bytes(&mut val, jitter);
        u32::from_le_bytes(val)
    }

    /// Self-test entropy pipeline: verifies non-repeating output and balanced bit distribution.
    pub fn run_self_test(&mut self, base_noise: u32) -> bool {
        let mut prev = 0u32;
        let mut total_ones = 0u32;
        for i in 0..16u32 {
            let sample = self.get_u32(base_noise.wrapping_add(i.wrapping_mul(0x9E37_79B9)));
            if i > 0 && sample == prev {
                return false;
            }
            prev = sample;
            total_ones += sample.count_ones();
        }
        (102..=410).contains(&total_ones) && self.health.is_healthy()
    }
}

impl Default for HardwareTrng {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trng_self_test_without_uid() {
        let mut trng = HardwareTrng::new();
        assert!(!trng.is_seeded());
        trng.absorb_entropy(EntropySource::AdcThermal, 0x1234_5678, 64);
        trng.absorb_entropy(EntropySource::RfNoise, 0x9ABC_DEF0, 64);
        assert!(trng.is_seeded());
        assert!(trng.run_self_test(0x8765_4321));
    }

    #[test]
    fn trng_stuck_noise_detection_blocks_entropy_credit() {
        let mut trng = HardwareTrng::new();
        for _ in 0..8 {
            trng.absorb_entropy(EntropySource::AdcThermal, 0xDEAD_BEEF, 8);
        }
        assert!(!trng.health.is_healthy());
        assert!(!trng.is_seeded());
    }

    #[test]
    fn trng_absorb_words_ignores_constant_buffer() {
        let mut trng = HardwareTrng::new();
        trng.absorb_words(EntropySource::SramBoot, &[0u32; 16], 128);
        assert_eq!(trng.health.entropy_bits, 0);
        assert!(!trng.is_seeded());

        let mut noisy = [0u32; 16];
        for (i, w) in noisy.iter_mut().enumerate() {
            *w = (i as u32).wrapping_mul(0x9E37_79B9) ^ 0xA5A5_5A5A;
        }
        trng.absorb_words(EntropySource::SramBoot, &noisy, 128);
        assert!(trng.is_seeded());
    }

    #[test]
    fn trng_forward_secrecy_produces_distinct_blocks() {
        let mut trng = HardwareTrng::new();
        trng.absorb_entropy(EntropySource::ClockJitter, 0x5555_AAAA, 128);

        let mut buf1 = [0u8; 16];
        let mut buf2 = [0u8; 16];
        trng.fill_bytes(&mut buf1, 0x1111);
        trng.fill_bytes(&mut buf2, 0x2222);

        assert_ne!(buf1, [0u8; 16]);
        assert_ne!(buf2, [0u8; 16]);
        assert_ne!(buf1, buf2);
    }
}
