//! Block 5: Icon-Rich Slide-In Quick Action Drawer (`#`/`F`/Hold `MENU`) + `spectrum.plugin` Hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry,
    nth_packed_slice,
};
use shared::*;

const LABELS: &[u8] = b"\
View\0Found Hits\0Set Freq\0Band\0Span\0Bandwidth\0Split\0Dither\0Refresh\0Baseline\0Mask Spur\0Log Hit\0Tune VFO\0Settings\0";

const ICONS: [u8; 14] = [
    icon::MONITOR,
    icon::SCAN,
    icon::VFO,
    icon::BROADCAST,
    icon::SCAN,
    icon::ANTENNA,
    icon::APPS,
    icon::CONVERTER,
    icon::BOLT,
    icon::SIGNAL,
    icon::LOCK,
    icon::CHECK,
    icon::APP_RADIO,
    icon::APP_SETTINGS,
];

fn dim_left(fb: *mut u8, max_x: usize) {
    let lim = max_x.min(128);
    let mut p = 1usize;
    while p < 8 {
        let row = unsafe { fb.add(p << 7) };
        let mut x = 0usize;
        while x < lim {
            let mask = if (x & 1) == 0 { 0x55u8 } else { 0xAAu8 };
            unsafe {
                let ptr = row.add(x);
                *ptr &= mask;
            }
            x += 1;
        }
        p += 1;
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let x = (st.menu_x_q4 >> 4).clamp(40, 128);
    if x >= 127 {
        return 0;
    }
    let fb = api.framebuffer_ptr();
    if !fb.is_null() {
        dim_left(fb, x as usize);
    }
    let w = (128 - x).min(88) as u8;
    api.fill_rect(x - 1, 9, 1, 55, COLOR_FILL);
    api.fill_rect(x, 8, w, 56, COLOR_CLEAR);
    api.draw_rect(x, 8, w, 56, COLOR_FILL);
    api.clear_corners(x, 8, w, 56);

    let py = 11 + (st.menu_pill_q4 >> 4).clamp(0, 36);
    api.fill_rect(x + 2, py, w.saturating_sub(6), 9, COLOR_FILL);
    api.clear_corners(x + 2, py, w.saturating_sub(6), 9);

    let total = BASE_MENU_ITEMS + st.plugin_cnt;
    let mut row = 0u8;
    while row < 5 {
        let idx = st.menu_top + row;
        if idx >= total {
            break;
        }
        let ry = 11 + (row as i16) * 9;
        let col = if idx == st.menu_sel {
            COLOR_CLEAR
        } else {
            COLOR_FILL
        };
        let ic = if (idx as usize) < ICONS.len() {
            ICONS[idx as usize]
        } else {
            icon::APPS
        };
        api.draw_icon(x + 3, ry + 1, ic, col);

        let lbl: &[u8] = if idx < BASE_MENU_ITEMS {
            nth_packed_slice(LABELS, idx)
        } else {
            cstr(&st.plugins[(idx - BASE_MENU_ITEMS) as usize].label)
        };
        api.draw_text(x + 13, ry + 7, lbl, FONT_TOMTHUMB, col, ALIGN_LEFT);

        let val: &[u8] = match idx {
            0 => nth_packed_slice(b"Split\0Spec\0Wfall\0Scope\0", st.cfg.view_mode.min(3)),
            1 => {
                if st.hit_cnt == 0 {
                    b"0"
                } else {
                    b">"
                }
            }
            2 | 3 => b">",
            4 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx),
            5 => nth_packed_slice(b"6.25\012.5\025k\050k\0", st.cfg.bw_idx.min(3)),
            6 => nth_packed_slice(
                b"30/70\040/60\050/50\060/40\070/30\0",
                st.cfg.split_ratio.min(4),
            ),
            7 => nth_packed_slice(
                b"Bay4\0FRC2\0FRC3\0Dots\0Crisp\0",
                st.cfg.dither_mode.min(4),
            ),
            8 => nth_packed_slice(b"OS\055Hz\066Hz\083Hz\0", st.cfg.lcd_refresh.min(3)),
            9 => nth_packed_slice(REF_NAMES, st.cfg.ref_mode.min(2)),
            10 => {
                if ((st.spur_mask >> st.cur_bin) & 1) != 0 {
                    b"On"
                } else {
                    b"Off"
                }
            }
            _ => b">",
        };
        api.draw_text(124, ry + 7, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
        row += 1;
    }

    api.draw_scrollbar(125, 11, 48, st.menu_top as u16, total as u16, 5);
    0
}

krx_entry!(block_entry);
