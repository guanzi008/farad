//! Block 12: Keypad & Layered EXIT Safety Router for `spectrum.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

fn step_cursor(st: &mut State, delta: i16) {
    let next = (st.cur_bin as i16 + delta).clamp(0, (NUM_BINS - 1) as i16) as u8;
    st.cur_bin = next;
    if st.ui_anim == 0 {
        st.cur_x_q4 = ((next as i16) * 2 + 1) << 4;
    }
}

fn cycle_next_peak(st: &mut State) {
    let mut best_bins = [st.peak_bin; 4];
    let mut used = st.spur_mask;
    let mut found = 0usize;
    while found < 4 {
        let mut bv = 0u8;
        let mut bi = 0u8;
        let mut any = false;
        let mut b = 0usize;
        while b < NUM_BINS {
            if ((used >> b) & 1) == 0 && st.raw[b] > bv {
                bv = st.raw[b];
                bi = b as u8;
                any = true;
            }
            b += 1;
        }
        if !any || bv <= st.nf_val.saturating_add(4) {
            break;
        }
        best_bins[found] = bi;
        found += 1;
        let lo = bi.saturating_sub(2) as usize;
        let hi = (bi as usize + 2).min(NUM_BINS - 1);
        let mut m = lo;
        while m <= hi {
            used |= 1u64 << m;
            m += 1;
        }
    }
    if found == 0 {
        st.cur_bin = st.peak_bin;
    } else {
        let rank = (st.peak_rank as usize) % found;
        st.cur_bin = best_bins[rank];
        st.peak_rank = ((rank + 1) % found) as u8;
    }
    if st.ui_anim == 0 {
        st.cur_x_q4 = ((st.cur_bin as i16) * 2 + 1) << 4;
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (cmd & 0xFF) == CMD_PEAK_NEXT {
        cycle_next_peak(st);
        return 0;
    }
    let k = ((cmd >> 8) & 0xFF) as u8;
    let state = (cmd >> 16) & 0xFF;

    if state == key::STATE_HELD
        && (k == key::MENU || k == key::KEY5)
        && st.active_view != VIEW_SETTINGS
    {
        st.menu_open = u8::from(st.menu_open == 0);
        st.exit_arm = 0;
        if st.ui_anim == 0 {
            st.menu_x_q4 = if st.menu_open != 0 { 40 << 4 } else { 128 << 4 };
        }
        return 1;
    }
    if state != key::STATE_PRESSED {
        return u32::from(k == key::EXIT);
    }
    if k != key::EXIT {
        st.exit_arm = 0;
    }

    // Live Found Signals (Hits) Browser View
    if st.active_view == VIEW_HITS {
        return match k {
            key::EXIT => 1 | (2 << 8),
            key::UP | key::KEY2 => 1 | (18 << 8),
            key::DOWN | key::KEY8 => 1 | (19 << 8),
            key::MENU | key::KEY5 => 1 | (20 << 8),
            key::KEY0 => 1 | (21 << 8),
            _ => 0,
        };
    }

    // Categorized Full-Screen Settings View
    if st.active_view == VIEW_SETTINGS {
        return match k {
            key::EXIT => {
                if st.set_cat != CAT_HUB {
                    st.set_cat = CAT_HUB;
                    st.set_sel = 0;
                    st.set_scroll_y = 0;
                    st.set_target_y = 0;
                    1
                } else if st.launched_from_hook != 0 {
                    0
                } else {
                    1 | (2 << 8)
                }
            }
            key::UP | key::KEY2 => 1 | (12 << 8),
            key::DOWN | key::KEY8 => 1 | (13 << 8),
            key::KEY4 => 1 | (17 << 8),
            key::MENU | key::KEY5 | key::KEY6 => 1 | (16 << 8),
            _ => 0,
        };
    }

    // Slide-In Quick Action Menu
    if st.menu_open != 0 {
        return match k {
            key::EXIT | key::F | key::HASH => {
                st.menu_open = 0;
                1
            }
            key::UP | key::KEY2 => 1 | (10 << 8),
            key::DOWN | key::KEY8 => 1 | (11 << 8),
            key::KEY4 => 1 | (15 << 8),
            key::MENU | key::KEY5 | key::KEY6 => 1 | (14 << 8),
            _ => 0,
        };
    }

    match k {
        key::KEY4 => {
            step_cursor(st, -1);
            1
        }
        key::KEY6 => {
            step_cursor(st, 1);
            1
        }
        key::UP | key::KEY2 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = (st.cfg.scope_tbase + 1) % 3;
                1
            } else {
                1 | (6 << 8)
            }
        }
        key::DOWN | key::KEY8 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_tbase = if st.cfg.scope_tbase == 0 {
                    2
                } else {
                    st.cfg.scope_tbase - 1
                };
                1
            } else {
                1 | (7 << 8)
            }
        }
        key::MENU | key::KEY5 => {
            if st.active_view == VIEW_SCOPE {
                st.cfg.scope_fft ^= 1;
                1
            } else {
                1 | (4 << 8)
            }
        }
        key::STAR => 1 | (1 << 8),
        key::F | key::HASH => {
            st.menu_open = 1;
            if st.ui_anim == 0 {
                st.menu_x_q4 = 40 << 4;
            }
            1
        }
        key::KEY1 => {
            if st.monitoring != 0 {
                1 | (9 << 8) // Log found hit while monitoring!
            } else {
                // SDR Zoom In centered on cursor!
                st.center_hz = bin_freq_hz(st, st.cur_bin);
                if st.cfg.span_idx > 0 {
                    st.cfg.span_idx -= 1;
                }
                st.cur_bin = (NUM_BINS / 2) as u8;
                st.sweep_pos = 0;
                1
            }
        }
        key::KEY3 => {
            // SDR Zoom Out (widen span 1 step)
            if (st.cfg.span_idx as usize) + 1 < SPANS_HZ.len() {
                st.cfg.span_idx += 1;
                st.sweep_pos = 0;
            }
            1
        }
        key::KEY7 => {
            if st.marker_on != 0 && st.marker_bin == st.cur_bin {
                st.marker_on = 0;
            } else {
                st.marker_on = 1;
                st.marker_bin = st.cur_bin;
                st.marker_val = st.raw[st.cur_bin as usize];
            }
            1
        }
        key::KEY9 => 1 | (8 << 8), // Cycle through strongest peaks!
        key::KEY0 => {
            st.frozen ^= 1;
            1
        }
        key::EXIT => {
            if st.monitoring != 0 {
                1 | (5 << 8)
            } else if st.frozen != 0 {
                st.frozen = 0;
                1
            } else if st.marker_on != 0 {
                st.marker_on = 0;
                1
            } else if st.exit_arm > 0 {
                0 // Deliberate second tap exits cleanly
            } else {
                st.exit_arm = 45;
                api.show_toast(b"Press EXIT again", 900);
                1
            }
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
