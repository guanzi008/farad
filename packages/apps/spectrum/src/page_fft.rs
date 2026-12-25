//! Block 13: 32-Band Baseband Audio FFT Analyzer with Cursor Frequency Readout (`Hz`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return 0;
    }
    let top = 16usize;
    let bot = 53usize;
    let h = bot - top;
    let frame = st.frame;
    let sel_band = (st.cur_bin >> 1).min(31) as usize;

    let mut band = 0usize;
    while band < 32 {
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
        // Update floating FFT peak-hold cap with smooth decay
        let cur_pk = st.fft_peak[band] as usize;
        let next_pk = if bh >= cur_pk {
            bh
        } else if (frame & 1) == 0 && cur_pk > 0 {
            cur_pk - 1
        } else {
            cur_pk
        };
        st.fft_peak[band] = next_pk as u8;

        let x0 = band << 2;
        let y0 = bot - bh;
        let mut y = y0;
        while y <= bot {
            let solid = band == sel_band || y == y0;
            let mut dx = 0usize;
            while dx < 3 {
                if solid || (((x0 + dx + y) & 1) == 0) {
                    unsafe { fb_set(fb, x0 + dx, y) };
                }
                dx += 1;
            }
            y += 1;
        }
        // Crisp 3px floating peak-hold cap above bar
        if next_pk > bh + 1 {
            let py = bot - next_pk;
            unsafe {
                fb_set(fb, x0, py);
                fb_set(fb, x0 + 1, py);
                fb_set(fb, x0 + 2, py);
            }
        }
        band += 1;
    }

    // Cursor marker above selected FFT band + exact Hz readout (12 kHz / 64 = 187.5 Hz/band)
    let cx = (sel_band << 2) + 1;
    let mut y = top;
    while y <= bot {
        if (y & 1) == 0 {
            unsafe { fb_xor(fb, cx, y) };
        }
        y += 1;
    }

    let band_hz = ((sel_band as u16) + 1) * 188;
    let mut buf = [0u8; 18];
    let mut p = copy_bytes(&mut buf, 0, b"Cur ");
    p = push_i16(&mut buf, p, band_hz as i16);
    p = copy_bytes(&mut buf, p, b" Hz");
    api.draw_text(2, 15, &buf[..p], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let mut fbuf = [0u8; 12];
    let mut fp = copy_bytes(&mut fbuf, 0, b"Dom ");
    fp = push_i16(&mut fbuf, fp, st.scope_hz as i16);
    api.draw_text(126, 15, &fbuf[..fp], FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    api.fill_rect(0, 55, 128, 1, COLOR_FILL);
    api.draw_key_badge(2, 57, b"OK", b"Wave");
    api.draw_key_badge(46, 57, b"*", b"View");
    api.draw_key_badge(86, 57, b"#", b"Menu");

    if st.view_wipe < 12 {
        api.fill_rect_dither(0, 8, 128, 56, (16 - st.view_wipe) << 4);
    }
    0
}

krx_entry!(block_entry);
