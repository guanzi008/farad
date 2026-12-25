//! Audio Subsystem System Call Handler (`Op::Aud`, domain `0x5`).
//!
//! Provides orthogonal, zero-overhead hardware primitives so external `.mod` / `.pkg`
//! codecs, modems (AFSK/SSTV/Codec2/FreeDV/FT8), synths, and analyzers run in userland
//! with `0 B` kernel codec Flash overhead:
//! - Transceiver / DAC tone & beep cues (`TONE`, `DAC_TONE`, `BEEP`)
//! - Polled voice ADC capture (`CAP_START`, `CAP_READ`, `CAP_STOP`)
//! - Dynamic-rate circular ping-pong DMA streams (`RX_DMA_*` via `TIM15/ADC1/DMA1_Ch1`,
//!   `TX_DMA_*` via `TIM7/DAC1/DMA1_Ch7`, `1..=100 kHz`, raw `u16` or signed `i16` PCM)

use kern_platform_traits::audio::{AudioPa as _, pa_owner};

/// Stop any active userland audio DMA streams and release their speaker PA claim.
pub(crate) fn stop_all_dma_streams() {
    #[cfg(target_arch = "arm")]
    {
        py32_hal::audio_dma::stop_rx_dma();
        py32_hal::audio_dma::stop_tx_dma();
    }
    bsp::BspAudioPa.release(pa_owner::DAC);
}

pub unsafe fn op_aud(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::aud;
    match a0 as u8 {
        aud::TONE => {
            crate::services::play_tone((a0 >> 8) as u16, a1 as u16);
            0
        }
        aud::DAC_TONE => {
            crate::services::play_dac_tone((a0 >> 8) as u16, a1 as u16);
            0
        }
        aud::BEEP => {
            crate::services::play_beep(crate::services::melody::BeepType::from_u8((a0 >> 8) as u8));
            0
        }
        aud::CAP_START => {
            // `PA4` / `DAC1` carries the capture DC bias: retire the DAC tone voice first.
            crate::services::abort_dac_tone();
            usize::from(crate::audio_capture_mut().start_capture(a1 as u16).is_err())
        }
        aud::CAP_READ => {
            let max = a2 as u16 as usize;
            if (a1 & 1) == 0
                && let Some(bytes) = unsafe { super::ptr_slice_mut(a1 as *mut u8, max * 2) }
            {
                let slice =
                    unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut i16, max) };
                crate::audio_capture_mut().read_samples(slice)
            } else {
                0
            }
        }
        aud::CAP_STOP => {
            crate::audio_capture_mut().stop_capture();
            0
        }
        aud::RX_DMA_START => {
            // `a0 >> 8`: ADC1 channel (0 -> default CH4 / PA4 voice). `a1`: rate_hz (0 -> 24 kHz).
            crate::services::abort_dac_tone();
            crate::audio_capture_mut().stop_capture();
            #[cfg(target_arch = "arm")]
            {
                let ch = ((a0 >> 8) & 0xFF) as u8;
                let rate = if a1 == 0 { 24_000 } else { a1 as u32 };
                py32_hal::audio_dma::start_rx_dma(py32_hal::rcc::sysclk_hz(), rate, ch);
            }
            0
        }
        aud::RX_DMA_READ => {
            // `a0 >> 8`: bit 0 = 0 raw u16 (0..4095), bit 0 = 1 signed i16 PCM ((raw - 2048) << 4).
            // Non-blocking: copies one ready 128-sample DMA half-buffer or returns 0.
            let max = (a2 as u16 as usize).min(py32_hal::audio_dma::AUDIO_RX_HALF_SAMPLES);
            if max == 0 || (a1 & 1) != 0 {
                return 0;
            }
            let Some(bytes) = (unsafe { super::ptr_slice_mut(a1 as *mut u8, max * 2) }) else {
                return 0;
            };
            #[cfg(target_arch = "arm")]
            if let Some(half) = py32_hal::audio_dma::poll_rx_half() {
                let signed = ((a0 >> 8) & 1) != 0;
                let dst =
                    unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut u16, max) };
                for (d, &s) in dst.iter_mut().zip(half.iter()) {
                    *d = if signed {
                        (((s as i32) - 2048) << 4) as i16 as u16
                    } else {
                        s
                    };
                }
                return max;
            }
            let _ = bytes;
            0
        }
        aud::RX_DMA_STOP => {
            #[cfg(target_arch = "arm")]
            py32_hal::audio_dma::stop_rx_dma();
            0
        }
        aud::TX_DMA_START => {
            // `a0 >> 8`: bit 0 = claim speaker PA, bit 1 = unbuffered (BOFF1). `a1`: rate_hz (0 -> 12 kHz).
            crate::services::abort_dac_tone();
            crate::audio_capture_mut().stop_capture();
            let flags = (a0 >> 8) as u8;
            if (flags & 1) != 0 {
                bsp::BspAudioPa.claim(pa_owner::DAC);
            }
            #[cfg(target_arch = "arm")]
            {
                let rate = if a1 == 0 { 12_000 } else { a1 as u32 };
                py32_hal::audio_dma::start_tx_dma(
                    py32_hal::rcc::sysclk_hz(),
                    rate,
                    (flags & 2) == 0,
                );
            }
            0
        }
        aud::TX_DMA_WRITE => {
            // `a0 >> 8`: bit 0 = 0 raw u16 (0..4095), bit 0 = 1 signed i16 PCM.
            // Non-blocking: fills next ready 64-sample DMA half-buffer (mid-rail padded) or returns 0.
            let count = (a2 as u16 as usize).min(py32_hal::audio_dma::AUDIO_TX_HALF_SAMPLES);
            if count == 0 || (a1 & 1) != 0 {
                return 0;
            }
            let Some(bytes) = (unsafe { super::ptr_slice(a1 as *const u8, count * 2) }) else {
                return 0;
            };
            #[cfg(target_arch = "arm")]
            if let Some(half) = py32_hal::audio_dma::poll_tx_half() {
                let signed = ((a0 >> 8) & 1) != 0;
                let src =
                    unsafe { core::slice::from_raw_parts(bytes.as_ptr() as *const u16, count) };
                for (i, slot) in half.iter_mut().enumerate() {
                    *slot = if i < count {
                        let v = src[i];
                        if signed {
                            (((v as i16 as i32) >> 4) + 2048).clamp(0, 4095) as u16
                        } else {
                            v & 0x0FFF
                        }
                    } else {
                        py32_hal::audio_dma::DAC_MID_RAIL
                    };
                }
                return count;
            }
            let _ = bytes;
            0
        }
        aud::TX_DMA_STOP => {
            #[cfg(target_arch = "arm")]
            py32_hal::audio_dma::stop_tx_dma();
            bsp::BspAudioPa.release(pa_owner::DAC);
            0
        }
        _ => 0,
    }
}
