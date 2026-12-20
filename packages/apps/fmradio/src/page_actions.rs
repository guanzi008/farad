//! P1 v2 Block 6 (`PAGE_ACTIONS`): Menu Activation, Station Rename Commit,
//! List Actions, Quick-Favorite Toggle, Seek, Volume, Mute & Auto-Scan Trigger.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, TUNER_CFG_BASS_BOOST, TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO,
    TUNER_CFG_SOFT_MUTE_LOW, TUNER_OP_SEEK, krx_entry,
};
use shared::*;

#[inline(never)]
fn save_current(st: &mut FmState) -> usize {
    let mut i = 0usize;
    while i < st.preset_count as usize {
        if st.presets[i] == st.freq_10khz {
            st.mr_idx = i as u8;
            return i;
        }
        i += 1;
    }
    if (st.preset_count as usize) >= MAX_PRESETS { return st.mr_idx as usize; }
    let n = st.preset_count as usize;
    st.presets[n] = st.freq_10khz;
    st.preset_flags[n] = PF_OCCUPIED;
    st.preset_rssi[n] = st.st.rssi;
    let mut k = 0usize;
    while k < 8 { st.preset_names[n][k] = 0; k += 1; }
    st.preset_count += 1;
    st.mr_idx = n as u8;
    st.need_save = 1;
    n
}

#[inline(never)]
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
        2 => { st.view_mode = VIEW_SIGNAL; }
        3 => start_scan(st),
        4 => { let _ = save_current(st); st.view_mode = VIEW_VERNIER; api.show_toast(b"Station Saved", 900); }
        5 => {
            if st.preset_count == 0 { let _ = save_current(st); }
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let name = &st.preset_names[idx];
            let mut nlen = 0usize;
            while nlen < 8 && name[nlen] != 0 { nlen += 1; }
            api.prompt_text(MODAL_RENAME, b"Name", &name[..nlen], 8);
        }
        6 => st.standby_en ^= 1,
        7 => st.bg_listen ^= 1,
        8 => { st.cfg.band = if st.cfg.band >= 4 { 0 } else { st.cfg.band + 1 }; st.need_tune = 1; }
        9 => { st.cfg.step_10khz = match st.cfg.step_10khz { 10 => 20, 20 => 5, _ => 10 }; st.need_cfg = 1; }
        10 => {
            st.audio_prof = (st.audio_prof + 1) & 3;
            st.cfg.flags &= !(TUNER_CFG_BASS_BOOST | TUNER_CFG_DEEMPH_BYPASS | TUNER_CFG_MONO);
            st.cfg.deemph_us = if st.audio_prof == 1 { 75 }
                else if st.audio_prof == 2 { st.cfg.flags |= TUNER_CFG_DEEMPH_BYPASS; 0 }
                else { if st.audio_prof == 3 { st.cfg.flags |= TUNER_CFG_BASS_BOOST | TUNER_CFG_MONO; } 50 };
            st.need_cfg = 1;
        }
        11 => { st.cfg.flags ^= TUNER_CFG_MONO; st.need_cfg = 1; }
        12 => {
            if (st.cfg.flags & TUNER_CFG_SOFT_MUTE_LOW) != 0 {
                st.cfg.flags &= !TUNER_CFG_SOFT_MUTE_LOW;
                st.cfg.soft_mute_atten = 0;
            } else if st.cfg.soft_mute_atten >= 3 {
                st.cfg.flags |= TUNER_CFG_SOFT_MUTE_LOW;
            } else {
                st.cfg.soft_mute_atten += 1;
            }
            st.need_cfg = 1;
        }
        13 => {
            st.seek_sens = if st.seek_sens >= 2 { 0 } else { st.seek_sens + 1 };
            st.cfg.seek_rssi_th = if st.seek_sens == 1 { 8 } else if st.seek_sens == 2 { 24 } else { 14 };
            st.cfg.seek_snr_th = if st.seek_sens == 1 { 2 } else if st.seek_sens == 2 { 5 } else { 3 };
            st.need_cfg = 1;
        }
        14 => st.poll_mode = if st.poll_mode >= 2 { 0 } else { st.poll_mode + 1 },
        15 => { st.sleep_min = if st.sleep_min >= 60 { 0 } else { st.sleep_min + 15 }; st.sleep_sub = 0; }
        _ => {}
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        1 => match st.view_mode {
            VIEW_SETTINGS => activate_sel(api, st),
            VIEW_LIST => { st.view_mode = VIEW_VERNIER; st.mr_mode = 1; }
            VIEW_SPECTRUM => { st.spec_idx = 0; st.spec_scanning = 1; }
            _ => { st.view_mode = VIEW_SETTINGS; }
        },
        2 if st.preset_count > 0 => {
            let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
            let mut tmp = [0u8; 8];
            let n = api.get_modal_text(&mut tmp).min(8);
            let mut k = 0usize;
            while k < 8 { st.preset_names[idx][k] = if k < n { tmp[k] } else { 0 }; k += 1; }
            st.need_save = 1;
        }
        _ => match st.op_arg {
            0 if st.preset_count > 0 => {
                let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
                st.preset_flags[idx] ^= PF_FAVORITE;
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
            3 => start_scan(st),
            4 => {
                st.mr_mode ^= 1;
                if st.mr_mode != 0 && st.preset_count > 0 {
                    st.freq_10khz = st.presets[(st.mr_idx as usize).min(st.preset_count as usize - 1)];
                    st.need_tune = 1;
                }
            }
            6 => {
                let idx = save_current(st);
                if idx < st.preset_count as usize {
                    st.preset_flags[idx] ^= PF_FAVORITE;
                    st.need_save = 1;
                    let on = (st.preset_flags[idx] & PF_FAVORITE) != 0;
                    api.show_toast(if on { b"Favorite Added" } else { b"Favorite Removed" }, 900);
                }
            }
            7 | 8 => {
                let arg = usize::from(st.op_arg == 8) | ((st.cfg.seek_rssi_th as usize) << 8);
                if let Some(f) = TUNER.call(api, TUNER_OP_SEEK, arg as *const ()) {
                    if f != 0 { st.freq_10khz = f as u16; }
                }
            }
            9 => { st.cfg.volume = st.cfg.volume.saturating_sub(1); st.need_cfg = 1; }
            10 => { st.cfg.volume = (st.cfg.volume + 1).min(15); st.need_cfg = 1; }
            11 => { st.cfg.mute ^= 1; st.need_cfg = 1; }
            _ => {}
        },
    }
    1
}

krx_entry!(entry);
