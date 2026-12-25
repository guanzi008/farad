//! Block 1: Direct-Framebuffer Spectrum Trace & Live-Resizable Split Waterfall Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn val_to_y(api: &KrxApiTable, val: u8, nf: u8, rng: u8, top: usize, h: usize) -> usize {
    let rel = val.saturating_sub(nf).min(rng) as u32;
    let dy = api.udivmod(rel * (h as u32), rng.max(1) as u32) as usize;
    (top + h).saturating_sub(dy).clamp(top, top + h)
}

fn render_spectrum_area(api: &KrxApiTable, fb: *mut u8, st: &State, top: usize, bot: usize) {
    let h = bot.saturating_sub(top).max(1);
    let nf = st.nf_val;
    let rng = st.dyn_rng.max(24);
    let dmode = st.cfg.dither_mode;
    let style = st.cfg.trace_style;
    let frame = st.frame;

    if st.cfg.show_grid != 0 {
        let mut gy = top + 9;
        while gy < bot {
            let mut gx = 2usize;
            while gx < 126 {
                unsafe { fb_set(fb, gx, gy) };
                gx += 6;
            }
            gy += 10;
        }
    }

    let mut prev_y = bot;
    let mut x = 0usize;
    while x < 128 {
        let b = x >> 1;
        let v0 = (st.smooth_q4[b] >> 4) as u8;
        let v = if (x & 1) == 1 && b + 1 < NUM_BINS {
            ((v0 as u16 + (st.smooth_q4[b + 1] >> 4)) >> 1) as u8
        } else {
            v0
        };
        let y = val_to_y(api, v, nf, rng, top, h);
        let pk_y = val_to_y(api, st.peak[b], nf, rng, top, h);

        if style == STYLE_BARS {
            if (x & 1) == 0 {
                let mut yy = y;
                while yy <= bot {
                    let lvl = if yy == y { 15u8 } else { 9u8 };
                    if dither_on(lvl, x, yy, dmode, frame) {
                        unsafe { fb_set(fb, x, yy) };
                    }
                    yy += 1;
                }
            }
        } else if style == STYLE_PHOSPHOR {
            let mut yy = pk_y;
            while yy < y {
                if dither_on(5, x, yy, dmode, frame) {
                    unsafe { fb_set(fb, x, yy) };
                }
                yy += 1;
            }
            unsafe { fb_set(fb, x, y) };
            if y + 1 <= bot {
                unsafe { fb_set(fb, x, y + 1) };
            }
        } else {
            let y0 = if x == 0 { y } else { y.min(prev_y) };
            let y1 = if x == 0 { y } else { y.max(prev_y) };
            let mut yy = y0;
            while yy <= y1 {
                unsafe { fb_set(fb, x, yy) };
                yy += 1;
            }
            if style == STYLE_FILL {
                let mut fy = y + 1;
                while fy <= bot {
                    let dist = fy - y;
                    let lvl = if dist < 3 {
                        10u8
                    } else if dist < 8 {
                        7u8
                    } else if dist < 16 {
                        5u8
                    } else {
                        3u8
                    };
                    if dither_on(lvl, x, fy, dmode, frame) {
                        unsafe { fb_set(fb, x, fy) };
                    }
                    fy += 1;
                }
            }
        }

        if st.cfg.peak_mode != PEAK_OFF && pk_y < y {
            unsafe { fb_set(fb, x, pk_y) };
        }
        // Optional dotted Baseline Reference overlay
        if st.ref_valid != 0 && st.cfg.ref_mode == REF_OVERLAY && (x & 1) == 0 {
            let ry = val_to_y(api, st.ref_trace[b], nf, rng, top, h);
            unsafe { fb_xor(fb, x, ry) };
        }
        prev_y = y;
        x += 1;
    }

    if st.cfg.sql_dbm > -128 {
        let sv = dbm_to_val(st.cfg.sql_dbm as i16);
        let sy = val_to_y(api, sv, nf, rng, top, h);
        let phase = (frame >> 1) as usize & 3;
        let mut sx = 0usize;
        while sx < 128 {
            if ((sx + phase) & 3) < 2 {
                unsafe { fb_xor(fb, sx, sy) };
            }
            sx += 1;
        }
    }
}

fn render_split_waterfall(api: &KrxApiTable, fb: *mut u8, st: &State, split_y: usize) {
    let mut x = 0usize;
    while x < 128 {
        unsafe { fb_set(fb, x, split_y) };
        x += 1;
    }
    let wf_top = split_y + 1;
    let wf_bot = if st.cfg.show_scale != 0 {
        55usize
    } else {
        63usize
    };
    let wf_h = wf_bot.saturating_sub(wf_top);
    if wf_h == 0 {
        return;
    }
    let dmode = st.cfg.dither_mode;
    let frame = st.frame;
    let mut dy = 0usize;
    while dy < wf_h {
        let y = if st.cfg.wf_up != 0 {
            wf_bot - 1 - dy
        } else {
            wf_top + dy
        };
        let r_off = if wf_h <= WF_ROWS {
            dy
        } else {
            api.udivmod((dy * WF_ROWS) as u32, wf_h as u32) as usize
        };
        let ring_r = (st.wf_head as usize) + r_off;
        let mut b = 0usize;
        while b < NUM_BINS {
            let lvl = wf_get_nibble(st, ring_r, b);
            if lvl > 0 {
                let x0 = b << 1;
                if dither_on(lvl, x0, y, dmode, frame) {
                    unsafe { fb_set(fb, x0, y) };
                }
                if dither_on(lvl, x0 + 1, y, dmode, frame) {
                    unsafe { fb_set(fb, x0 + 1, y) };
                }
            }
            b += 1;
        }
        dy += 1;
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return 0;
    }
    let split_y = ((st.split_y_q4 >> 4).clamp(22, 50)) as usize;
    let spec_bot = if st.active_view == VIEW_SPLIT {
        split_y.saturating_sub(1)
    } else if st.cfg.show_scale != 0 {
        54usize
    } else {
        62usize
    };
    render_spectrum_area(api, fb, st, 9, spec_bot);
    if st.active_view == VIEW_SPLIT {
        render_split_waterfall(api, fb, st, split_y);
    }
    0
}

krx_entry!(block_entry);
