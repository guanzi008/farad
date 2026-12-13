//! P1 v2 Block 4 (`PAGE_AUDIO`): Audio, Front-End, Extended Modulation Trims & Auto-VOX Self-Cal.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, krx_entry, nth_packed_slice,
};
use shared::*;

const ITEMS: u8 = 15;
const LABELS: &[u8] = b"\
Vol Gain\0DAC Gain\0Mic L1\0Mic L2\0Mic L3\0Mic L4\0Mic L5\0\
LNA Mask\0Mix Mask\0FM Dev Wide\0FM Dev Nar\0Subaud Gain\0DTMF Gain\0AGC Trim\0RSSI Offset\0";

/// `(lo, hi)` bounds + `step` for each of the 15 Audio/Front-End/Modulation items.
const BOUNDS: [[i16; 2]; 15] = [
    [0, 63], [0, 15], [0, 31], [0, 31], [0, 31], [0, 31], [0, 31],
    [0, 511], [0, 511], [400, 3000], [300, 2400], [0, 127], [0, 127], [-16, 16], [-20, 20],
];
const STEPS: [u8; 15] = [1, 1, 1, 1, 1, 1, 1, 4, 4, 20, 20, 2, 2, 1, 1];

fn run_auto_vox(api: &KrxApiTable, st: &mut CalibState) {
    // Sort 16 ambient mic samples (stored in cap_rssi[0..16])
    let mut i = 1usize;
    while i < 16 {
        let key = unsafe { *st.cap_rssi.get_unchecked(i) };
        let mut j = i;
        while j > 0 && unsafe { *st.cap_rssi.get_unchecked(j - 1) } > key {
            unsafe { *st.cap_rssi.get_unchecked_mut(j) = *st.cap_rssi.get_unchecked(j - 1) };
            j -= 1;
        }
        unsafe { *st.cap_rssi.get_unchecked_mut(j) = key };
        i += 1;
    }
    let med = st.cap_rssi[8];
    let p87 = st.cap_rssi[14];
    if p87 > 2400 {
        api.show_toast(b"Too noisy! Quiet", 1200);
        return;
    }
    // Anchor VOX floor to ambient median so background hum never trips TX
    let floor = med.max(18);
    // Progressive quadratic sensitivity curve (level 1 = tightest, level 10 = most sensitive)
    const VOX_STEP: [u16; 10] = [560, 440, 340, 260, 195, 145, 105, 72, 46, 26];
    let mut lvl = 0usize;
    while lvl < 10 {
        let open = floor.saturating_add(unsafe { *VOX_STEP.get_unchecked(lvl) }).min(1800);
        let hyst = 18u16.saturating_add(open >> 4);
        let close = open.saturating_sub(hyst).max(floor.saturating_add(8));
        wr_u16(&mut st.raw, 0x150 + lvl * 2, open);
        wr_u16(&mut st.raw, 0x168 + lvl * 2, close);
        lvl += 1;
    }
    st.dirty_fac = 1;
    st.dirty_ext = 1;
    st.ext.self_cal_flags |= SC_AUTO_VOX;
    api.show_toast(b"Auto-VOX OK", 1000);
}

#[inline(never)]
fn read_val(st: &CalibState, idx: u8) -> i16 {
    if idx == 0 {
        byte_at(&st.raw, 0x18E) as i16
    } else if idx == 1 {
        byte_at(&st.raw, 0x18F) as i16
    } else if idx <= 6 {
        byte_at(&st.raw, 0x180 + (idx - 2) as usize) as i16
    } else if idx == 7 {
        (rd_u16(&st.raw, 0x18A) & 0x1FF) as i16
    } else if idx == 8 {
        (rd_u16(&st.raw, 0x18C) & 0x1FF) as i16
    } else if idx == 9 {
        st.ext.fm_dev_wide as i16
    } else if idx == 10 {
        st.ext.fm_dev_narrow as i16
    } else if idx == 11 {
        st.ext.ctcss_tx_gain as i16
    } else if idx == 12 {
        st.ext.dtmf_tx_gain as i16
    } else if idx == 13 {
        st.ext.agc_target_trim as i16
    } else {
        st.ext.rssi_offset_db as i16
    }
}

fn adjust_item(api: &KrxApiTable, st: &mut CalibState) {
    let idx = st.sub_sel.min(ITEMS - 1);
    let [lo, hi] = unsafe { *BOUNDS.get_unchecked(idx as usize) };
    let step = unsafe { *STEPS.get_unchecked(idx as usize) } as i16;
    let next = clamp_i16(read_val(st, idx) + (st.adj_dir as i16) * step, lo, hi);
    if idx <= 1 {
        set_byte(&mut st.raw, 0x18E + idx as usize, next as u8);
        let reg = ((byte_at(&st.raw, 0x18E) as u16) << 4) | (byte_at(&st.raw, 0x18F) as u16 & 0x0F);
        rf_reg_write(api, 0x48, reg);
        st.dirty_fac = 1;
    } else if idx <= 6 {
        set_byte(&mut st.raw, 0x180 + (idx - 2) as usize, next as u8);
        rf_reg_write(api, 0x7D, 0xE940 | (next as u16 & 0x1F));
        st.dirty_fac = 1;
    } else if idx <= 8 {
        wr_u16(&mut st.raw, 0x18A + ((idx - 7) as usize) * 2, next as u16);
        st.dirty_fac = 1;
    } else {
        if idx == 9 {
            st.ext.fm_dev_wide = next as u16;
            rf_reg_write(api, 0x40, 0x1000 | (next as u16 & 0x0FFF));
        } else if idx == 10 {
            st.ext.fm_dev_narrow = next as u16;
        } else if idx == 11 {
            st.ext.ctcss_tx_gain = next as u8;
        } else if idx == 12 {
            st.ext.dtmf_tx_gain = next as u8;
        } else if idx == 13 {
            st.ext.agc_target_trim = next as i8;
        } else {
            st.ext.rssi_offset_db = next as i8;
        }
        st.dirty_ext = 1;
    }
}

fn render(api: &KrxApiTable, st: &mut CalibState) {
    api.draw_text(4, 15, if st.cap_mode == 3 { b"VOX" } else { b"MIC" }, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    let (v, m) = if st.cap_mode == 3 { (st.cap_cnt as u32, 16) } else { (st.mic_lvl as u32, 512) };
    draw_bar(api, 22, 10, 72, 5, v, m);
    let n = push_u16_dec(&mut st.fmt_buf, 0, st.mic_lvl, 1);
    api.draw_text(124, 15, subslice(&st.fmt_buf, 0, n), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    let mut row = 0u8;
    while row < 3 {
        let idx = st.sub_top + row;
        if idx >= ITEMS {
            break;
        }
        let val = read_val(st, idx);
        let [lo, hi] = unsafe { *BOUNDS.get_unchecked(idx as usize) };
        let is_sel = idx == st.sub_sel;
        let mut flags = u8::from(is_sel);
        if is_sel && st.editing != 0 {
            flags |= FLAG_OUTLINE;
            if val > lo { flags |= FLAG_ARROW_LEFT; }
            if val < hi { flags |= FLAG_ARROW_RIGHT; }
        }
        let len = if idx >= 13 {
            let p = push_signed_i16(&mut st.fmt_buf, 0, val);
            if idx == 14 { copy_bytes(&mut st.fmt_buf, p, b"dB") } else { p }
        } else {
            push_u16_dec(&mut st.fmt_buf, 0, val as u16, 1)
        };
        let lbl = nth_packed_slice(LABELS, idx);
        let w = KrxWidget {
            p0: lbl.as_ptr(),
            p1: st.fmt_buf.as_ptr(),
            x: 2,
            y: 17 + (row as i16) * 13,
            len0: lbl.len() as u16,
            len1: len as u16,
            extra: 0,
            w: 120,
            h: 13,
            a: flags,
            b: 0,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const w as usize, 0);
        row += 1;
    }

    api.draw_scrollbar(125, 17, 38, st.sub_top as u16, ITEMS as u16, 3);
    draw_key_badge(api, 2, 56, b"*", b"AutoVOX");
    draw_key_badge_right(api, 126, 56, b"M", if st.editing != 0 { b"Done" } else { b"Edit" });
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 1 {
        adjust_item(api, st);
    } else if cmd == 2 {
        run_auto_vox(api, st);
    } else {
        render(api, st);
    }
    0
}

krx_entry!(page_entry);
