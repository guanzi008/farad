//! P1 v2 Block 2 (`PAGE_MENU`): Elegant Categorized Native Farad Bottom-Sheet Menus
//! (`Stations & Presets`, `Tuning & Band`, `Audio & DSP`, `Display & Power`) + Station Rename.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, TUNER_CFG_BASS_BOOST, TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO, krx_entry,
};
use shared::*;

fn open_main(api: &KrxApiTable) {
    api.show_sheet(
        MODAL_MAIN,
        b"FM Radio",
        b"Stations & Presets\0Tuning & Band\0Audio & DSP\0Display & Power\0",
        0,
        false,
    );
}

fn handle_modal(api: &KrxApiTable, st: &mut FmState, tag: u8, sel: u8) {
    match tag {
        MODAL_MAIN => match sel {
            0 => api.show_sheet(
                MODAL_STATIONS,
                b"Stations",
                b"Preset List\0Save Current\0Rename Station\0Toggle Favorite\0Delete Current\0Auto-Scan Band\0Sort by Freq\0Clear All\0",
                0,
                false,
            ),
            1 => api.show_sheet(
                MODAL_TUNING,
                b"Tuning & Band",
                b"VFO / Memory\0Cycle Band\0Cycle Step\0Seek Sensitivity\0Band Spectrum\0",
                0,
                false,
            ),
            2 => api.show_sheet(
                MODAL_AUDIO,
                b"Audio & DSP",
                b"Audio Profile\0Stereo / Mono\0Soft-Mute Atten\0Soft-Mute Rate\0Mute / Unmute\0",
                0,
                false,
            ),
            3 => api.show_sheet(
                MODAL_SYS,
                b"Display & Power",
                b"Cycle View\0Meters Mode\0Sleep Timer\0Bg Listen\0",
                0,
                false,
            ),
            _ => {}
        },
        MODAL_STATIONS => match sel {
            0 => {
                st.view_mode = VIEW_LIST;
                st.mr_mode = 1;
            }
            1 if (st.preset_count as usize) < MAX_PRESETS => {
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
            2 if st.preset_count > 0 => {
                let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
                let name = &st.preset_names[idx];
                let mut nlen = 0usize;
                while nlen < 8 && name[nlen] != 0 { nlen += 1; }
                api.prompt_text(MODAL_RENAME, b"Station Name", &name[..nlen], 8);
            }
            3 if st.preset_count > 0 => {
                let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
                st.preset_flags[idx] ^= PF_FAVORITE;
                st.need_save = 1;
            }
            4 if st.preset_count > 0 => {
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
            5 => {
                let (bmin, _) = band_lim(st.cfg.band);
                st.preset_count = 0;
                st.mr_idx = 0;
                st.scan_cur = bmin;
                st.freq_10khz = bmin;
                st.disp_freq_x16 = (bmin as i32) << 4;
                st.view_mode = VIEW_VERNIER;
                st.scanning = 1;
            }
            6 => st.need_sort = 1,
            7 => {
                st.preset_count = 0;
                st.mr_idx = 0;
                st.mr_mode = 0;
                st.need_save = 1;
            }
            _ => {}
        },
        MODAL_TUNING => match sel {
            0 => {
                st.mr_mode ^= 1;
                if st.mr_mode != 0 && st.preset_count > 0 {
                    st.freq_10khz = st.presets[(st.mr_idx as usize).min(st.preset_count as usize - 1)];
                    st.need_tune = 1;
                }
            }
            1 => {
                st.cfg.band = if st.cfg.band >= 4 { 0 } else { st.cfg.band + 1 };
                st.need_tune = 1;
            }
            2 => {
                st.cfg.step_10khz = match st.cfg.step_10khz { 10 => 20, 20 => 5, _ => 10 };
                st.need_cfg = 1;
            }
            3 => {
                st.seek_sens = if st.seek_sens >= 2 { 0 } else { st.seek_sens + 1 };
                // 0=Normal(10/2), 1=DX(6/1), 2=Local(20/4)
                st.cfg.seek_rssi_th = if st.seek_sens == 1 { 6 } else if st.seek_sens == 2 { 20 } else { 10 };
                st.cfg.seek_snr_th = if st.seek_sens == 1 { 1 } else if st.seek_sens == 2 { 4 } else { 2 };
                st.need_cfg = 1;
            }
            4 => {
                st.view_mode = VIEW_SPECTRUM;
                st.spec_idx = 0;
                st.spec_scanning = 1;
            }
            _ => {}
        },
        MODAL_AUDIO => match sel {
            0 => {
                st.audio_prof = (st.audio_prof + 1) & 3;
                st.cfg.flags &= !(TUNER_CFG_BASS_BOOST | TUNER_CFG_DEEMPH_BYPASS | TUNER_CFG_MONO);
                st.cfg.deemph_us = if st.audio_prof == 1 {
                    75
                } else if st.audio_prof == 2 {
                    st.cfg.flags |= TUNER_CFG_DEEMPH_BYPASS;
                    0
                } else {
                    if st.audio_prof == 3 {
                        st.cfg.flags |= TUNER_CFG_BASS_BOOST | TUNER_CFG_MONO;
                    }
                    50
                };
                st.need_cfg = 1;
            }
            1 => { st.cfg.flags ^= TUNER_CFG_MONO; st.need_cfg = 1; }
            2 => { st.cfg.soft_mute_atten = (st.cfg.soft_mute_atten + 1) & 3; st.need_cfg = 1; }
            3 => { st.cfg.soft_mute_rate = (st.cfg.soft_mute_rate + 1) & 3; st.need_cfg = 1; }
            4 => { st.cfg.mute ^= 1; st.need_cfg = 1; }
            _ => {}
        },
        MODAL_SYS => match sel {
            0 => {
                st.view_mode = if st.view_mode >= 2 { 0 } else { st.view_mode + 1 };
                if st.view_mode == VIEW_SPECTRUM && st.spec[0] == 0 {
                    st.spec_idx = 0;
                    st.spec_scanning = 1;
                }
            }
            1 => st.poll_mode = if st.poll_mode >= 2 { 0 } else { st.poll_mode + 1 },
            2 => {
                st.sleep_min = match st.sleep_min { 0 => 15, 15 => 30, 30 => 45, 45 => 60, _ => 0 };
                st.sleep_sub = 0;
            }
            3 => st.bg_listen ^= 1,
            _ => {}
        },
        _ => {}
    }
}

fn finish_rename(api: &KrxApiTable, st: &mut FmState) {
    if st.preset_count == 0 { return; }
    let idx = (st.mr_idx as usize).min(st.preset_count as usize - 1);
    let mut tmp = [0u8; 8];
    let n = api.get_modal_text(&mut tmp).min(8);
    let mut k = 0usize;
    while k < 8 { st.preset_names[idx][k] = if k < n { tmp[k] } else { 0 }; k += 1; }
    st.need_save = 1;
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        MENU_OPEN_MAIN => open_main(api),
        MENU_HANDLE_MODAL => handle_modal(api, st, st.op_arg, st.op_arg2),
        MENU_RENAME_DONE => finish_rename(api, st),
        _ => {}
    }
    1
}

krx_entry!(entry);
