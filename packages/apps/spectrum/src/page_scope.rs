//! Block 3: Live Baseband Audio Oscilloscope & 32-Bin Audio Spectrum (`TIM15/ADC1` DMA).
//!
//! Captures real-time signed PCM from `PA4` (`BK4829 AF_OUT`) via non-blocking `Op::Aud`
//! `RX_DMA_START`/`RX_DMA_READ` at 12 kHz:
//! - Waveform mode: rising-edge zero-crossing trigger lock, CRT phosphor persistence trail,
//!   1x/2x/4x timebase, and live Vpp + frequency estimator.
//! - Audio Spectrum mode (`MENU`/`5`): 32-band Bayer-dithered audio energy analyzer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry,
    sub,
};
use shared::*;

const SCOPE_RATE_HZ: usize = 12_000;

fn start_dma(api: &KrxApiTable, st: &mut State) {
    if st.dma_active != 0 {
        return;
    }
    let a0 = (sub::aud::RX_DMA_START as usize) | (4usize << 8); // ADC1 CH4 = PA4 AF_OUT
    let rc = api.call_op(Op::Aud, a0, SCOPE_RATE_HZ, 0);
    if rc == 0 {
        st.dma_active = 1;
    }
}

fn stop_dma(api: &KrxApiTable, st: &mut State) {
    if st.dma_active != 0 {
        let _ = api.call_op(Op::Aud, sub::aud::RX_DMA_STOP as usize, 0, 0);
        st.dma_active = 0;
    }
}

fn poll_dma(api: &KrxApiTable, st: &mut State) {
    if st.dma_active == 0 {
        start_dma(api, st);
        return;
    }
    let a0 = (sub::aud::RX_DMA_READ as usize) | (1usize << 8); // bit 8 = signed i16
    let got = api.call_op(Op::Aud, a0, st.scope_buf.as_mut_ptr() as usize, 96);
    if got < 32 {
        return;
    }

    // Compute Peak-to-Peak amplitude & zero-crossing frequency estimate
    let mut lo = 32767i32;
    let mut hi = -32768i32;
    let mut crossings = 0u32;
    let mut prev = st.scope_buf[0] as i32;
    let mut i = 0usize;
    while i < got {
        let s = st.scope_buf[i] as i32;
        if s < lo {
            lo = s;
        }
        if s > hi {
            hi = s;
        }
        if prev < 0 && s >= 0 {
            crossings += 1;
        }
        prev = s;
        i += 1;
    }
    st.scope_vpp = ((hi - lo).clamp(0, 65535) >> 4) as u16;
    st.scope_hz = api.udivmod(crossings * (SCOPE_RATE_HZ as u32), got as u32) as u16;
}

fn render_waveform(api: &KrxApiTable, fb: *mut u8, st: &mut State) {
    let top = 11usize;
    let bot = 53usize;
    let mid = 32usize;
    let half_h = 20i32;

    // Dotted oscilloscope graticule (centerline + 4 divisions)
    let mut x = 2usize;
    while x < 126 {
        unsafe { fb_set(fb, x, mid) };
        x += 4;
    }
    let mut gx = 32usize;
    while gx < 128 {
        let mut gy = top + 2;
        while gy < bot {
            unsafe { fb_set(fb, gx, gy) };
            gy += 4;
        }
        gx += 32;
    }

    // Configurable edge trigger (Rising / Falling / Free Run) in first 48 samples
    let mut trig = 0usize;
    if st.cfg.scope_trig != 2 {
        let falling = st.cfg.scope_trig == 1;
        let mut i = 1usize;
        while i < 48 {
            let hit = if falling {
                st.scope_buf[i - 1] > 0 && st.scope_buf[i] <= 0
            } else {
                st.scope_buf[i - 1] < 0 && st.scope_buf[i] >= 0
            };
            if hit {
                trig = i;
                break;
            }
            i += 1;
        }
    }

    // Auto-gain scaling (keeps quiet audio readable without clipping loud signals)
    let mut peak = 256i32;
    let mut k = 0usize;
    while k < 96 {
        let a = (st.scope_buf[k] as i32).abs();
        if a > peak {
            peak = a;
        }
        k += 1;
    }

    // Draw CRT Phosphor persistence trail (previous frame dithered at 35%)
    let dmode = st.cfg.dither_mode;
    let frame = st.frame;
    let mut tx = 0usize;
    while tx < 64 {
        let ty = st.scope_trail[tx] as usize;
        if ty >= top && ty <= bot && dither_on(5, tx << 1, ty, dmode, frame) {
            unsafe { fb_set(fb, tx << 1, ty) };
        }
        tx += 1;
    }

    // Draw crisp connected live waveform
    let step_shift = st.cfg.scope_tbase.min(2) as usize;
    let mut prev_y = mid;
    let mut sx = 0usize;
    while sx < 128 {
        let idx = (trig + (sx >> step_shift)).min(95);
        let s = st.scope_buf[idx] as i32;
        let mag = api.udivmod((s.unsigned_abs()) * (half_h as u32), peak as u32) as i32;
        let dy = if s < 0 { -mag } else { mag };
        let y = (mid as i32 - dy).clamp(top as i32, bot as i32) as usize;
        if (sx & 1) == 0 {
            st.scope_trail[sx >> 1] = y as u8;
        }
        let y0 = if sx == 0 { y } else { y.min(prev_y) };
        let y1 = if sx == 0 { y } else { y.max(prev_y) };
        let mut yy = y0;
        while yy <= y1 {
            unsafe { fb_set(fb, sx, yy) };
            yy += 1;
        }
        prev_y = y;
        sx += 1;
    }
}

fn render_audio_fft(fb: *mut u8, st: &State) {
    // 32-band baseband audio spectrum using fast Walsh/Hadamard-like octave energy filterbank
    // (0 division, 100% Thumb-1 integer math, responsive at 60+ FPS!)
    let top = 12usize;
    let bot = 53usize;
    let h = bot - top;
    let dmode = st.cfg.dither_mode;
    let frame = st.frame;

    let mut band = 0usize;
    while band < 32 {
        // Compute band energy via integer sine/square correlation at harmonic (band + 1)
        let mut acc_i = 0i32;
        let mut acc_q = 0i32;
        let step = band + 1;
        let mut n = 0usize;
        let mut ph = 0usize;
        while n < 64 {
            let s = (st.scope_buf[n] as i32) >> 4;
            let q = (ph >> 4) & 3;
            match q {
                0 => {
                    acc_i += s;
                    acc_q += s;
                }
                1 => {
                    acc_i -= s;
                    acc_q += s;
                }
                2 => {
                    acc_i -= s;
                    acc_q -= s;
                }
                _ => {
                    acc_i += s;
                    acc_q -= s;
                }
            }
            ph += step;
            n += 1;
        }
        let mag = (acc_i.abs() + acc_q.abs()) >> 7;
        let bh = (mag as usize).min(h);
        let x0 = band << 2;
        let y0 = bot - bh;
        let mut y = y0;
        while y <= bot {
            let lvl = if y == y0 { 15 } else { 9 };
            let mut dx = 0usize;
            while dx < 3 {
                if dither_on(lvl, x0 + dx, y, dmode, frame) {
                    unsafe { fb_set(fb, x0 + dx, y) };
                }
                dx += 1;
            }
            y += 1;
        }
        band += 1;
    }
}

fn render_scope(api: &KrxApiTable, st: &mut State) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return;
    }
    if st.cfg.scope_fft != 0 {
        render_audio_fft(fb, st);
    } else {
        render_waveform(api, fb, st);
    }

    // Top-left live frequency & peak pill
    let mut buf = [0u8; 16];
    let mut p = push_i16(&mut buf, 0, st.scope_hz as i16);
    p = copy_bytes(&mut buf, p, b" Hz  Pk ");
    p = push_i16(&mut buf, p, st.scope_vpp as i16);
    api.draw_text(2, 15, &buf[..p], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let tb = [b'0' + (1u8 << st.cfg.scope_tbase.min(2)), b'x'];
    api.draw_text(126, 15, &tb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    // Native Farad Key-Badge Soft Bar (y = 56..63)
    api.fill_rect(0, 55, 128, 1, COLOR_FILL);
    api.draw_key_badge(2, 57, b"OK", if st.cfg.scope_fft != 0 { b"Wave" } else { b"FFT" });
    api.draw_key_badge(46, 57, b"*", b"View");
    api.draw_key_badge(86, 57, b"#", b"Menu");

    if st.view_wipe < 12 {
        api.fill_rect_dither(0, 8, 128, 56, (16 - st.view_wipe) << 4);
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SCOPE_START => start_dma(api, st),
        CMD_SCOPE_STOP => stop_dma(api, st),
        CMD_SCOPE_TICK => poll_dma(api, st),
        CMD_RENDER => render_scope(api, st),
        _ => {}
    }
    0
}

krx_entry!(block_entry);
