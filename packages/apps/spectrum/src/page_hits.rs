//! Block 16: Live Found Signals / Activity Hits Browser (`VIEW_HITS`).
//!
//! Browse auto-logged or manually captured signals, see exact MHz, peak dBm & hit count,
//! and press OK to jump straight to that frequency and monitor live!
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

fn render_hits(api: &KrxApiTable, st: &State) {
    let cnt = (st.hit_cnt as usize).min(MAX_HITS);
    if cnt == 0 {
        api.draw_text(
            64,
            30,
            b"No Signals Found Yet",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
        api.draw_text(
            64,
            40,
            b"Sweep or Press 1 in RX",
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
    } else {
        let mut row = 0usize;
        while row < 4 {
            let idx = (st.hit_top as usize) + row;
            if idx >= cnt {
                break;
            }
            let y = 10 + (row as i16) * 11;
            let is_sel = idx == (st.hit_sel as usize);
            let fg = if is_sel {
                api.fill_rect(2, y, 121, 10, COLOR_FILL);
                api.clear_corners(2, y, 121, 10);
                COLOR_CLEAR
            } else {
                COLOR_FILL
            };

            let h = &st.hits[idx];
            let mut lbuf = [0u8; 16];
            let lp = fmt_freq_mhz(api, h.freq_hz, &mut lbuf);
            api.draw_text(5, y + 7, &lbuf[..lp], FONT_TOMTHUMB, fg, ALIGN_LEFT);

            let mut rbuf = [0u8; 16];
            let mut rp = push_i16(&mut rbuf, 0, h.peak_dbm);
            rp = copy_bytes(&mut rbuf, rp, b"dB x");
            rp = push_i16(&mut rbuf, rp, h.count.min(999) as i16);
            api.draw_text(120, y + 7, &rbuf[..rp], FONT_TOMTHUMB, fg, ALIGN_RIGHT);
            row += 1;
        }
        if cnt > 4 {
            api.draw_scrollbar(125, 10, 44, st.hit_top as u16, cnt as u16, 4);
        }
    }

    api.fill_rect(0, 55, 128, 1, COLOR_FILL);
    api.draw_key_badge(2, 57, b"OK", b"Tune");
    api.draw_key_badge(46, 57, b"0", b"Clear");
    api.draw_key_badge(88, 57, b"EX", b"Back");
}

fn handle_act(st: &mut State, dir: u32) -> u32 {
    let cnt = (st.hit_cnt as usize).min(MAX_HITS);
    match dir {
        1 | 2 => {
            // Down / Up navigation
            if cnt == 0 {
                return 0;
            }
            let n = cnt as i8;
            let mut next = (st.hit_sel as i8) + if dir == 1 { 1 } else { -1 };
            if next < 0 {
                next = n - 1;
            } else if next >= n {
                next = 0;
            }
            st.hit_sel = next as u8;
            if st.hit_sel < st.hit_top {
                st.hit_top = st.hit_sel;
            } else if st.hit_sel >= st.hit_top + 4 {
                st.hit_top = st.hit_sel - 3;
            }
            0
        }
        3 => {
            // OK: Tune directly to selected hit & start Monitor!
            let idx = st.hit_sel as usize;
            if idx < cnt {
                let h = st.hits[idx];
                st.center_hz = h.freq_hz;
                st.cfg.mod_mode = h.mod_mode;
                st.cfg.bw_idx = h.bw_idx;
                st.cur_bin = (NUM_BINS / 2) as u8;
                st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
                st.sweep_pos = 0;
                return 2; // Signal main to return to spectrum & enable monitor
            }
            0
        }
        4 => {
            // Clear hits list
            st.hit_cnt = 0;
            st.hit_sel = 0;
            st.hit_top = 0;
            0
        }
        _ => 0,
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (cmd & 0xFF) == CMD_HITS_ACT {
        handle_act(st, cmd >> 8)
    } else {
        render_hits(api, st);
        0
    }
}

krx_entry!(block_entry);
