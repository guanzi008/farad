//! P1 Block 2: Dual-Radio Cable Link Animation & Quansheng `0x0518` Peer Prober for `buddy.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::util::draw_key_badge;
use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry, sub,
};
use shared::*;

fn draw_handheld(api: &KrxApiTable, x: i16, y: i16) {
    // Antenna + compact body + mini LCD
    api.fill_rect(x + 3, y, 2, 5, COLOR_FILL);
    api.draw_rect(x, y + 5, 14, 17, COLOR_FILL);
    api.clear_corners(x, y + 5, 14, 17);
    api.fill_rect(x + 2, y + 8, 10, 5, COLOR_FILL);
    api.fill_rect(x + 3, y + 15, 2, 2, COLOR_FILL);
    api.fill_rect(x + 6, y + 15, 2, 2, COLOR_FILL);
    api.fill_rect(x + 9, y + 15, 2, 2, COLOR_FILL);
}

fn step_link(api: &KrxApiTable, st: &mut BuddyState) {
    // Non-blocking serial poll for Quansheng 0x0518 bootloader beacon (AB CD ... 18 05) or RigWire
    let mut tmp = [0u8; 16];
    let n = api.call_op(
        Op::IoSerial,
        sub::io_serial::READ as usize,
        tmp.as_mut_ptr() as usize,
        tmp.len(),
    );
    if n > 0 && st.link_phase == LINK_WAIT {
        let take = n.min(tmp.len());
        let mut i = 0usize;
        while i + 1 < take {
            if byte_at(&tmp, i) == 0xAB && byte_at(&tmp, i + 1) == 0xCD {
                st.link_phase = LINK_SYNC;
                fill_bytes(&mut st.peer_label, 0);
                let _ = copy_bytes(&mut st.peer_label, 0, b"Peer 0x0518 OK");
                st.pct = 10;
                break;
            }
            i += 1;
        }
    }
}

fn render_link(api: &KrxApiTable, st: &BuddyState) {
    // Dual-radio cable link scene
    draw_handheld(api, 16, 12);
    draw_handheld(api, 98, 12);

    // Cable & animated traveling packet dots
    api.fill_rect(31, 24, 66, 1, COLOR_FILL);
    let phase = ((st.tick >> 2) & 7) as i16;
    let mut k = 0i16;
    while k < 3 {
        let mut off = phase * 3 + k * 20;
        if off >= 60 {
            off -= 60;
        }
        api.fill_rect(34 + off, 23, 3, 3, COLOR_FILL);
        k += 1;
    }

    // Status line
    let status = cstr(&st.peer_label);
    api.draw_text(64, 42, status, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    // Clean progress bar
    api.draw_rect(12, 46, 104, 6, COLOR_FILL);
    api.clear_corners(12, 46, 104, 6);
    let fw = st.pct.min(100);
    if fw > 0 {
        api.fill_rect(14, 48, fw, 2, COLOR_FILL);
    }

    let hint: &[u8] = if st.mode == MODE_BEAM {
        b"Connect K-plug (115K)"
    } else {
        b"Hold PTT+PWR on peer"
    };
    let _ = hint;
    draw_key_badge(api, 4, 56, b"EXIT", b"Abort");
    let _ = COLOR_CLEAR;
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    if cmd == CMD_STEP_LINK {
        step_link(api, unsafe { &mut *(param as *mut BuddyState) });
    } else {
        render_link(api, unsafe { &*(param as *const BuddyState) });
    }
    1
}

krx_entry!(page_entry);
