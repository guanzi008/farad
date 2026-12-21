//! Persistent System TRNG Pool (`crypto::trng::HardwareTrng`, `.bss`-resident).
//!
//! Continuously fed from independent physical noise domains (cold-boot `.uninit` SRAM
//! metastability, ADC1 thermal/quantization LSBs, RF RSSI noise, and asynchronous
//! keypress/bus timing jitter). Strictly independent of MCU UID and device root keys.

use crypto::trng::{EntropySource, HardwareTrng};

static mut SYSTEM_TRNG: HardwareTrng = HardwareTrng::new();

#[inline(always)]
fn trng_mut() -> &'static mut HardwareTrng {
    unsafe { &mut *core::ptr::addr_of_mut!(SYSTEM_TRNG) }
}

/// Cold-boot physical entropy harvest: absorbs power-up `.uninit` SRAM metastability
/// (before apps touch `TRANSIENT_ARENA`) and live multi-domain timer/ADC noise.
#[inline(never)]
pub fn init_cold_boot() {
    #[cfg(all(target_arch = "arm", not(test)))]
    {
        // Harvest first 64 aligned words (256 B) of power-up `.uninit` SRAM metastability.
        let sram = unsafe {
            core::slice::from_raw_parts(crate::data::arena::arena_base_ptr() as *const u32, 64)
        };
        trng_mut().absorb_words(EntropySource::SramBoot, sram, 64);
    }
    for _ in 0..8 {
        feed(EntropySource::ClockJitter, 0, 8);
    }
}

/// Mix a live physical noise word (`extra ^ sample_hardware_noise()`) into the persistent TRNG pool.
#[inline(never)]
pub fn feed(source: EntropySource, extra: u32, est_bits: u8) {
    trng_mut().absorb_entropy(
        source,
        extra ^ bsp::entropy::sample_hardware_noise(),
        est_bits,
    );
}

/// Fill `out` with forward-secure random bytes mixed with fresh hardware jitter.
pub fn fill_bytes(out: &mut [u8]) {
    trng_mut().fill_bytes(out, bsp::entropy::sample_hardware_noise());
}

/// Generate a forward-secure 32-bit random word.
pub fn next_u32() -> u32 {
    let mut b = [0u8; 4];
    fill_bytes(&mut b);
    u32::from_le_bytes(b)
}

/// Returns `true` when the system pool has absorbed `>= 128` bits of healthy physical entropy.
#[inline(always)]
pub fn is_seeded() -> bool {
    trng_mut().is_seeded()
}
