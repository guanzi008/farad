//! P1 v2 Block 2 (`PAGE_MENU`): Streamlined Live-Value FM Settings Sheet (zero nested modals!)
//! + Direct Station Actions (Favorite, Delete, Save, Rename, Auto-Scan, View Cycle).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, TUNER_CFG_BASS_BOOST, TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO, krx_entry,
    nth_packed_slice, util::{copy_bytes, subslice},
};
use shared::*;

#[inline(never)]
fn push_opt(b: &mut [u8; 168], p: usize, k: &[u8], vals: &[u8], idx: u8) -> usize {
    let p = copy_bytes(b, p, k);
    let p = if vals.is_empty() { p } else { copy_bytes(b, p, nth_packed_slice(vals, idx)) };
    if p < b.len() { b[p] = 0; p + 1 } else { p }
}

fn open_main(api: &KrxApiTable, st: &FmState) {
    let mut b = unsafe { core::mem::MaybeUninit::<[u8; 168]>::uninit().assume_init() };
    let mut p = 0usize;
    p = push_opt(&mut b, p, b"Save", b"", 0);
    p = push_opt(&mut b, p, b"Auto-Scan", b"", 0);
    p = push_opt(&mut b, p, b"Standby: ", b"Off\0On\0", st.standby_en & 1);
    p = push_opt(&mut b, p, b"Band: ", b"EU\0Wide\0JP\0OIRT\0Full\0", st.cfg.band.min(4));
    let sp = u8::from(st.cfg.step_10khz >= 10) + u8::from(st.cfg.step_10khz >= 20);
    p = push_opt(&mut b, p, b"Step: ", b"50k\0100k\0200k\0", sp);
    p = push_opt(&mut b, p, b"Audio: ", b"50u\075u\0RAW\0Bass\0", st.audio_prof & 3);
    p = push_opt(&mut b, p, b"Out: ", b"Stereo\0Mono\0", u8::from((st.cfg.flags & TUNER_CFG_MONO) != 0));
    p = push_opt(&mut b, p, b"Meters: ", b"Quiet\02.5Hz\05Hz\0", st.poll_mode.min(2));
    p = push_opt(&mut b, p, b"Seek: ", b"Norm\0DX\0Local\0", st.seek_sens.min(2));
    p = push_opt(&mut b, p, b"Mute: ", b"16dB\014dB\012dB\010dB\0", st.cfg.soft_mute_atten & 3);
    p = push_opt(&mut b, p, b"Sleep: ", b"Off\015m\030m\045m\060m\0", (st.sleep_min >> 4).min(4));
    p = push_opt(&mut b, p, b"Bg Play: ", b"Off\0On\0", st.bg_listen & 1);
    p = push_opt(&mut b, p, b"Rename", b"", 0);
    p = push_opt(&mut b, p, b"Sort", b"", 0);
    api.show_sheet(MODAL_MAIN, b"FM Settings", subslice(&b, 0, p), 0, false);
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

fn handle_sel(api: &KrxApiTable, st: &mut FmState, sel: u8) {
    match sel {
        0 => save_current(st),
        1 => start_scan(st),
        2 => st.standby_en ^= 1,
        3 => { st.cfg.band = if st.cfg.band >= 4 { 0 } else { st.cfg.band + 1 }; st.need_tune = 1; }
        4 => { st.cfg.step_10khz = match st.cfg.step_10khz { 10 => 20, 20 => 5, _ => 10 }; st.need_cfg = 1; }
        5 => {
            st.audio_prof = (st.audio_prof + 1) & 3;
            st.cfg.flags &= !(TUNER_CFG_BASS_BOOST | TUNER_CFG_DEEMPH_BYPASS | TUNER_CFG_MONO);
            st.cfg.deemph_us = if st.audio_prof == 1 { 75 }
                else if st.audio_prof == 2 { st.cfg.flags |= TUNER_CFG_DEEMPH_BYPASS; 0 }
                else { if st.audio_prof == 3 { st.cfg.flags |= TUNER_CFG_BASS_BOOST | TUNER_CFG_MONO; } 50 };
            st.need_cfg = 1;
        }
        6 => { st.cfg.flags ^= TUNER_CFG_MONO; st.need_cfg = 1; }
        7 => st.poll_mode = if st.poll_mode >= 2 { 0 } else { st.poll_mode + 1 },
        8 => {
            st.seek_sens = if st.seek_sens >= 2 { 0 } else { st.seek_sens + 1 };
            st.cfg.seek_rssi_th = if st.seek_sens == 1 { 6 } else if st.seek_sens == 2 { 20 } else { 10 };
            st.cfg.seek_snr_th = if st.seek_sens == 1 { 1 } else if st.seek_sens == 2 { 4 } else { 2 };
            st.need_cfg = 1;
        }
        9 => { st.cfg.soft_mute_atten = (st.cfg.soft_mute_atten + 1) & 3; st.need_cfg = 1; }
        10 => { st.sleep_min = if st.sleep_min >= 60 { 0 } else { st.sleep_min + 15 }; st.sleep_sub = 0; }
        11 => st.bg_listen ^= 1,
        12 if st.preset_count > 0 => {
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let name = &st.preset_names[idx];
            let mut nlen = 0usize;
            while nlen < 8 && name[nlen] != 0 { nlen += 1; }
            api.prompt_text(MODAL_RENAME, b"Station Name", &name[..nlen], 8);
        }
        13 => st.need_sort = 1,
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
        MENU_OPEN_MAIN => open_main(api, st),
        MENU_HANDLE_SEL => handle_sel(api, st, st.op_arg),
        MENU_RENAME_DONE if st.preset_count > 0 => {
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let mut tmp = [0u8; 8];
            let n = api.get_modal_text(&mut tmp).min(8);
            let mut k = 0usize;
            while k < 8 { st.preset_names[idx][k] = if k < n { tmp[k] } else { 0 }; k += 1; }
            st.need_save = 1;
        }
        MENU_LIST_ACTION => list_action(st, st.op_arg),
        _ => {}
    }
    1
}

krx_entry!(entry);
