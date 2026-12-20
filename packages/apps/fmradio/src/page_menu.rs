//! P1 v2 Block 2 (`PAGE_MENU`): Native Farad Settings-Style `KRX_WIDGET_MENU_ITEM` UI
//! (animated toggles, chevrons, value pills, 8x8 icons, scrollbar — zero clunky modals!).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, TUNER_CFG_BASS_BOOST,
    TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO, icon, krx_entry, nth_packed_slice,
};
use shared::*;

const FLAG_SELECTED: u8 = 1 << 0;
const FLAG_CHEVRON: u8 = 1 << 1;
const FLAG_TOGGLE: u8 = 1 << 3;
const FLAG_TOGGLE_ON: u8 = 1 << 4;

const LABELS: &[u8] = b"Stations\0Spectrum\0Save Preset\0Auto-Scan\0Standby RX\0Band\0Step\0Audio\0Force Mono\0Soft-Mute\0Seek Sens\0Meters\0Sleep\0Bg Play\0Rename\0Sort Presets\0";
static ICONS: [u8; 16] = [
    icon::FILE_FM, icon::SPECTRUM, icon::STAR, icon::SEARCH,
    icon::BROADCAST, icon::TOWER, icon::GEAR, icon::AUDIO,
    icon::SPEAKER, icon::VOLUME_MUTE, icon::SIGNAL, icon::LEVELS,
    icon::CLOCK, icon::PLAY, icon::EDIT, icon::STORAGE,
];

#[inline(never)]
fn draw_row(api: &KrxApiTable, y: i16, lbl: &[u8], val: &[u8], flags: u8, ic: u8, anim: u16) {
    let desc = KrxWidget {
        p0: lbl.as_ptr(),
        p1: val.as_ptr(),
        x: 2,
        y,
        len0: lbl.len() as u16,
        len1: val.len() as u16,
        extra: anim,
        w: 120,
        h: 13,
        a: flags,
        b: ic,
        _pad: [0; 2],
    };
    let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const desc as usize, 0);
}

fn render_menu(api: &KrxApiTable, st: &FmState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = st.menu_top + row;
        if idx >= MENU_ITEMS { break; }
        const VALS: &[u8] = b"EU\0Wide\0JP\0OIRT\0Full\050k\0100k\0200k\050u\075u\0RAW\0Bass\016dB\014dB\012dB\010dB\0Norm\0DX\0Local\0Quiet\02.5Hz\05Hz\0Off\015m\030m\045m\060m\0";
        let mut flags = if idx == st.menu_sel { FLAG_SELECTED } else { 0 };
        let vi: u8 = match idx {
            0 | 1 | 14 => { flags |= FLAG_CHEVRON; 255 }
            4 => { flags |= FLAG_TOGGLE | (u8::from(st.standby_en != 0) << 4); 255 }
            5 => st.cfg.band.min(4),
            6 => 5 + u8::from(st.cfg.step_10khz >= 10) + u8::from(st.cfg.step_10khz >= 20),
            7 => 8 + (st.audio_prof & 3),
            8 => { flags |= FLAG_TOGGLE | (u8::from((st.cfg.flags & TUNER_CFG_MONO) != 0) << 4); 255 }
            9 => 12 + (st.cfg.soft_mute_atten & 3),
            10 => 16 + st.seek_sens.min(2),
            11 => 19 + st.poll_mode.min(2),
            12 => 22 + (st.sleep_min >> 4).min(4),
            13 => { flags |= FLAG_TOGGLE | (u8::from(st.bg_listen != 0) << 4); 255 }
            _ => 255,
        };
        let val = if vi == 255 { b"" } else { nth_packed_slice(VALS, vi) };
        draw_row(
            api,
            10 + (row as i16) * 13,
            nth_packed_slice(LABELS, idx),
            val,
            flags,
            ICONS[idx as usize],
            st.tick_div as u16,
        );
        row += 1;
    }
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    api.draw_scrollbar(125, 10, 52, (st.menu_top as u16) * 13, (MENU_ITEMS as u16) * 13, 52);
}

fn save_current(st: &mut FmState) {
    if (st.preset_count as usize) >= MAX_PRESETS { return; }
    let n = st.preset_count as usize;
    st.presets[n] = st.freq_10khz;
    st.preset_flags[n] = PF_OCCUPIED;
    st.preset_rssi[n] = st.st.rssi;
    let mut k = 0usize;
    while k < 8 { st.preset_names[n][k] = 0; k += 1; }
    st.preset_count += 1;
    st.mr_idx = n as u8;
    st.need_save = 1;
}

fn start_scan(st: &mut FmState) {
    let (bmin, _) = band_lim(st.cfg.band);
    st.preset_count = 0;
    st.mr_idx = 0;
    st.scan_cur = bmin;
    st.freq_10khz = bmin;
    st.disp_freq_x16 = (bmin as i32) << 4;
    st.view_mode = VIEW_VERNIER;
    st.scanning = 1;
}

fn activate_sel(api: &KrxApiTable, st: &mut FmState) {
    match st.menu_sel {
        0 => { st.view_mode = VIEW_LIST; st.mr_mode = 1; }
        1 => { st.view_mode = VIEW_SPECTRUM; st.spec_idx = 0; st.spec_scanning = 1; }
        2 => { save_current(st); st.view_mode = VIEW_VERNIER; }
        3 => start_scan(st),
        4 => st.standby_en ^= 1,
        5 => { st.cfg.band = if st.cfg.band >= 4 { 0 } else { st.cfg.band + 1 }; st.need_tune = 1; }
        6 => { st.cfg.step_10khz = match st.cfg.step_10khz { 10 => 20, 20 => 5, _ => 10 }; st.need_cfg = 1; }
        7 => {
            st.audio_prof = (st.audio_prof + 1) & 3;
            st.cfg.flags &= !(TUNER_CFG_BASS_BOOST | TUNER_CFG_DEEMPH_BYPASS | TUNER_CFG_MONO);
            st.cfg.deemph_us = if st.audio_prof == 1 { 75 }
                else if st.audio_prof == 2 { st.cfg.flags |= TUNER_CFG_DEEMPH_BYPASS; 0 }
                else { if st.audio_prof == 3 { st.cfg.flags |= TUNER_CFG_BASS_BOOST | TUNER_CFG_MONO; } 50 };
            st.need_cfg = 1;
        }
        8 => { st.cfg.flags ^= TUNER_CFG_MONO; st.need_cfg = 1; }
        9 => { st.cfg.soft_mute_atten = (st.cfg.soft_mute_atten + 1) & 3; st.need_cfg = 1; }
        10 => {
            st.seek_sens = if st.seek_sens >= 2 { 0 } else { st.seek_sens + 1 };
            st.cfg.seek_rssi_th = if st.seek_sens == 1 { 6 } else if st.seek_sens == 2 { 20 } else { 10 };
            st.cfg.seek_snr_th = if st.seek_sens == 1 { 1 } else if st.seek_sens == 2 { 4 } else { 2 };
            st.need_cfg = 1;
        }
        11 => st.poll_mode = if st.poll_mode >= 2 { 0 } else { st.poll_mode + 1 },
        12 => { st.sleep_min = if st.sleep_min >= 60 { 0 } else { st.sleep_min + 15 }; st.sleep_sub = 0; }
        13 => st.bg_listen ^= 1,
        14 => {
            if st.preset_count == 0 { save_current(st); }
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let name = &st.preset_names[idx];
            let mut nlen = 0usize;
            while nlen < 8 && name[nlen] != 0 { nlen += 1; }
            api.prompt_text(MODAL_RENAME, b"Name", &name[..nlen], 8);
        }
        15 => { st.need_sort = 1; st.view_mode = VIEW_VERNIER; }
        _ => {}
    }
}

fn list_action(st: &mut FmState, act: u8) {
    match act {
        0 if st.preset_count > 0 => {
            st.preset_flags[(st.mr_idx as usize).min(st.preset_count as usize - 1)] ^= PF_FAVORITE;
            st.need_save = 1;
        }
        1 if st.preset_count > 0 => {
            let mut j = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            while j + 1 < st.preset_count as usize {
                st.presets[j] = st.presets[j + 1];
                st.preset_flags[j] = st.preset_flags[j + 1];
                st.preset_rssi[j] = st.preset_rssi[j + 1];
                let mut k = 0usize;
                while k < 8 { st.preset_names[j][k] = st.preset_names[j + 1][k]; k += 1; }
                j += 1;
            }
            st.preset_count -= 1;
            st.mr_idx = st.mr_idx.min(st.preset_count.saturating_sub(1));
            st.need_save = 1;
        }
        2 => save_current(st),
        3 => start_scan(st),
        4 => {
            st.mr_mode ^= 1;
            if st.mr_mode != 0 && st.preset_count > 0 {
                st.freq_10khz = st.presets[(st.mr_idx as usize).min(st.preset_count as usize - 1)];
                st.need_tune = 1;
            }
        }
        5 => {
            st.view_mode = if st.view_mode >= 2 { 0 } else { st.view_mode + 1 };
            if st.view_mode == VIEW_SPECTRUM && st.spec[0] == 0 {
                st.spec_idx = 0;
                st.spec_scanning = 1;
            }
        }
        _ => {}
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        MENU_RENDER => render_menu(api, st),
        MENU_ACTIVATE => activate_sel(api, st),
        MENU_RENAME_DONE if st.preset_count > 0 => {
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let mut tmp = [0u8; 8];
            let n = api.get_modal_text(&mut tmp).min(8);
            let mut k = 0usize;
            while k < 8 { st.preset_names[idx][k] = if k < n { tmp[k] } else { 0 }; k += 1; }
            st.need_save = 1;
        }
        MENU_LIST_ACTION => list_action(st, st.op_arg),
        MENU_STEP => {
            st.menu_sel = if st.op_arg != 0 {
                if st.menu_sel + 1 >= MENU_ITEMS { 0 } else { st.menu_sel + 1 }
            } else if st.menu_sel == 0 { MENU_ITEMS - 1 } else { st.menu_sel - 1 };
            if st.menu_sel < st.menu_top { st.menu_top = st.menu_sel; }
            else if st.menu_sel >= st.menu_top + 4 { st.menu_top = st.menu_sel - 3; }
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
