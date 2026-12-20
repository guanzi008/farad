//! P1 v2 Block 1 (`PAGE_OPS`): `/user/fm_radio.fm` Full Preset Persistence (Names/Favorites/RSSI),
//! Silent Auto-Scan, Silent 64-Bin Band Spectrum Sweep, Preset Sorting, and Direct Frequency Entry.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, KrxTunerStatus, TUNER_OP_GET_STATUS, TUNER_OP_SCAN_STEP, krx_entry, prop,
    util::udiv32,
};
use shared::*;

#[inline(never)]
fn zero_slice(b: &mut [u8]) {
    let mut i = 0usize;
    while i < b.len() { b[i] = 0; i += 1; }
}

fn tune_step(st: &mut FmState, up: bool) {
    if (st.mr_mode != 0 || st.view_mode == VIEW_LIST) && st.preset_count > 0 {
        let n = st.preset_count;
        st.mr_idx = if up {
            if st.mr_idx + 1 >= n { 0 } else { st.mr_idx + 1 }
        } else if st.mr_idx == 0 { n - 1 } else { st.mr_idx - 1 };
        if st.mr_idx < st.list_scroll { st.list_scroll = st.mr_idx; }
        else if st.mr_idx >= st.list_scroll + 4 { st.list_scroll = st.mr_idx - 3; }
        st.freq_10khz = st.presets[st.mr_idx as usize];
    } else {
        let (bmin, bmax) = band_lim(st.cfg.band);
        let step = st.cfg.step_10khz as u16;
        st.freq_10khz = if up {
            if st.freq_10khz + step > bmax { bmin } else { st.freq_10khz + step }
        } else if st.freq_10khz < bmin + step { bmax } else { st.freq_10khz - step };
    }
    st.need_tune = 1;
}

fn load_presets(api: &KrxApiTable, st: &mut FmState) {
    st.preset_count = 0;
    let mut rec = unsafe { core::mem::MaybeUninit::<[u8; 16]>::uninit().assume_init() };
    if api.read_file_at(FM_PATH, 0, &mut rec) < 16
        || rec[0] != b'F' || rec[1] != b'M' || rec[2] != b'B' || rec[3] != b'C'
    {
        return;
    }
    // Restore persisted last frequency, volume, band, step, audio & standby from FMBC header[10..16].
    let saved_f = u16::from_le_bytes([rec[10], rec[11]]);
    if (6400..=10800).contains(&saved_f) {
        st.freq_10khz = saved_f;
        st.cfg.volume = rec[12] & 0x0F;
        st.cfg.band = ((rec[12] >> 4) & 0x07).min(4);
        st.bg_listen = (rec[12] >> 7) & 1;
        st.audio_prof = rec[13] & 3;
        st.cfg.step_10khz = 5u8 << (((rec[13] >> 2) & 3).min(2));
        st.seek_sens = ((rec[13] >> 4) & 3).min(2);
        st.standby_en = (rec[13] >> 6) & 1;
        st.mr_mode = (rec[13] >> 7) & 1;
        st.cfg.flags = rec[14] & 0x0F;
        st.cfg.soft_mute_atten = (rec[14] >> 4) & 3;
        st.poll_mode = ((rec[14] >> 6) & 3).min(2);
        st.mr_idx = rec[15];
    }
    let mut idx = 0usize;
    while idx < MAX_PRESETS {
        if api.read_file_at(FM_PATH, (16 + (idx << 4)) as u32, &mut rec) < 16 { break; }
        let f_khz = u32::from_le_bytes([rec[0], rec[1], rec[2], rec[3]]);
        let f_10k = udiv32(api, f_khz, 10) as u16;
        if (rec[6] & PF_OCCUPIED) != 0 && f_10k >= 6400 && f_10k <= 10800 {
            let n = st.preset_count as usize;
            st.presets[n] = f_10k;
            st.preset_flags[n] = rec[6];
            st.preset_rssi[n] = (rec[7] as i8).saturating_add(120).max(0) as u8;
            let mut k = 0usize;
            while k < 8 { st.preset_names[n][k] = rec[8 + k]; k += 1; }
            st.preset_count += 1;
        }
        idx += 1;
    }
}

fn save_presets(api: &KrxApiTable, st: &FmState) {
    let n = st.preset_count as usize;
    let mut rec = unsafe { core::mem::MaybeUninit::<[u8; 16]>::uninit().assume_init() };
    zero_slice(&mut rec);
    rec[0] = b'F'; rec[1] = b'M'; rec[2] = b'B'; rec[3] = b'C';
    rec[4] = 1; rec[6] = n as u8; rec[8] = 16;
    rec[10] = st.freq_10khz as u8; rec[11] = (st.freq_10khz >> 8) as u8;
    rec[12] = (st.cfg.volume & 0x0F) | ((st.cfg.band & 7) << 4) | ((st.bg_listen & 1) << 7);
    let sp = if st.cfg.step_10khz <= 5 { 0 } else if st.cfg.step_10khz >= 20 { 2 } else { 1 };
    rec[13] = (st.audio_prof & 3) | (sp << 2) | ((st.seek_sens & 3) << 4)
        | ((st.standby_en & 1) << 6) | ((st.mr_mode & 1) << 7);
    rec[14] = (st.cfg.flags & 0x0F) | ((st.cfg.soft_mute_atten & 3) << 4) | ((st.poll_mode & 3) << 6);
    rec[15] = st.mr_idx;
    if !api.write_file(FM_PATH, &rec) { return; }
    let mut i = 0usize;
    while i < n {
        zero_slice(&mut rec);
        let f_khz = (st.presets[i] as u32) * 10;
        rec[0] = f_khz as u8; rec[1] = (f_khz >> 8) as u8; rec[2] = (f_khz >> 16) as u8;
        if i == st.mr_idx as usize {
            rec[4] = st.rds_pi as u8; rec[5] = (st.rds_pi >> 8) as u8;
        }
        rec[6] = st.preset_flags[i] | PF_OCCUPIED;
        rec[7] = (st.preset_rssi[i].min(120) as i8).saturating_sub(120) as u8;
        let mut k = 0usize;
        while k < 8 { rec[8 + k] = st.preset_names[i][k]; k += 1; }
        let _ = api.append_file(FM_PATH, &rec);
        i += 1;
    }
}

fn sort_presets(st: &mut FmState) {
    let n = st.preset_count as usize;
    let mut i = 1usize;
    while i < n {
        let mut j = i;
        while j > 0 && st.presets[j - 1] > st.presets[j] {
            let tf = st.presets[j - 1]; st.presets[j - 1] = st.presets[j]; st.presets[j] = tf;
            let tg = st.preset_flags[j - 1]; st.preset_flags[j - 1] = st.preset_flags[j]; st.preset_flags[j] = tg;
            let tr = st.preset_rssi[j - 1]; st.preset_rssi[j - 1] = st.preset_rssi[j]; st.preset_rssi[j] = tr;
            let mut k = 0usize;
            while k < 8 {
                let tc = st.preset_names[j - 1][k];
                st.preset_names[j - 1][k] = st.preset_names[j][k];
                st.preset_names[j][k] = tc;
                k += 1;
            }
            j -= 1;
        }
        i += 1;
    }
}

fn step_autoscan(api: &KrxApiTable, st: &mut FmState) {
    let (_, bmax) = band_lim(st.cfg.band);
    let step = st.cfg.step_10khz as u16;
    let mut k = 0u8;
    while k < 4 && st.scanning != 0 {
        let f = st.scan_cur;
        st.freq_10khz = f;
        let hit = TUNER.call(api, TUNER_OP_SCAN_STEP, f as usize as *const ()).unwrap_or(0) != 0;
        let _ = TUNER.call(api, TUNER_OP_GET_STATUS, &mut st.st as *mut KrxTunerStatus as *const ());
        if hit {
            let n = st.preset_count as usize;
            let mut slot = n;
            if n > 0 && f.saturating_sub(st.presets[n - 1]) <= step {
                if st.st.rssi <= st.preset_rssi[n - 1] { slot = MAX_PRESETS; }
                else { slot = n - 1; }
            } else if n >= MAX_PRESETS {
                let mut wi = 0usize;
                let mut i = 1usize;
                while i < MAX_PRESETS {
                    if st.preset_rssi[i] < st.preset_rssi[wi] { wi = i; }
                    i += 1;
                }
                slot = if st.st.rssi > st.preset_rssi[wi] { wi } else { MAX_PRESETS };
            }
            if slot < MAX_PRESETS {
                st.presets[slot] = f;
                st.preset_rssi[slot] = st.st.rssi;
                if slot == n {
                    st.preset_flags[slot] = PF_OCCUPIED;
                    zero_slice(&mut st.preset_names[slot]);
                    st.preset_count += 1;
                }
            }
        }
        if f + step > bmax {
            st.scanning = 0;
            sort_presets(st);
            save_presets(api, st);
            if st.preset_count > 0 {
                st.mr_mode = 1;
                st.mr_idx = 0;
                st.freq_10khz = st.presets[0];
            }
            st.need_tune = 1;
            return;
        }
        st.scan_cur = f + step;
        k += 1;
    }
}

/// Silent-muted 64-bin FM band spectrum capture (zero speaker noise during sweep).
fn step_spectrum(api: &KrxApiTable, st: &mut FmState) {
    let (bmin, bmax) = band_lim(st.cfg.band);
    let span = bmax.saturating_sub(bmin) as u32;
    let mut k = 0u8;
    while k < 2 && st.spec_scanning != 0 {
        let idx = st.spec_idx as usize;
        if idx >= SPEC_BINS {
            st.spec_scanning = 0;
            st.need_tune = 1; // restore & unmute at st.freq_10khz
            return;
        }
        let f = bmin + ((span * (idx as u32)) >> 6) as u16;
        let _ = TUNER.call(api, TUNER_OP_SCAN_STEP, f as usize as *const ());
        let _ = TUNER.call(api, TUNER_OP_GET_STATUS, &mut st.st as *mut KrxTunerStatus as *const ());
        st.spec[idx] = st.st.rssi;
        st.spec_idx += 1;
        k += 1;
    }
}

fn handle_digit(st: &mut FmState, d: u8) {
    if d == 10 {
        if st.input_len == 0 { return; }
        let mut f = 0u16;
        let mut i = 0usize;
        while i < 5 {
            f = f * 10 + if i < st.input_len as usize { st.input_digits[i] as u16 } else { 0 };
            i += 1;
        }
        st.input_len = 0;
        if f >= 6400 && f <= 10800 {
            st.freq_10khz = f;
            st.need_tune = 1;
        }
        return;
    }
    if st.mr_mode != 0 && st.preset_count > 0 {
        st.input_digits[st.input_len as usize] = d;
        st.input_len += 1;
        if st.input_len >= 2 {
            let ch = (st.input_digits[0] * 10 + st.input_digits[1]).saturating_sub(1);
            st.input_len = 0;
            if ch < st.preset_count {
                st.mr_idx = ch;
                st.freq_10khz = st.presets[ch as usize];
                st.need_tune = 1;
            }
        }
        return;
    }
    if st.input_len == 0 && d > 1 {
        st.input_digits[0] = 0;
        st.input_digits[1] = d;
        st.input_len = 2;
    } else if (st.input_len as usize) < 5 {
        st.input_digits[st.input_len as usize] = d;
        st.input_len += 1;
    }
    if st.input_len >= 5 {
        handle_digit(st, 10);
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        OPS_LOAD_PRESETS => load_presets(api, st),
        OPS_SAVE_PRESETS => save_presets(api, st),
        OPS_SCAN_STEP | OPS_SPEC_STEP => {
            if (st.tick_div & 15) == 0 {
                let _ = api.prop_set(prop::BL_WAKE, 1);
            }
            if op as u8 == OPS_SCAN_STEP { step_autoscan(api, st); } else { step_spectrum(api, st); }
        }
        OPS_DIGIT => handle_digit(st, st.op_arg),
        OPS_SORT_PRESETS => { sort_presets(st); save_presets(api, st); }
        OPS_TUNE_STEP => tune_step(st, st.op_arg != 0),
        _ => {}
    }
    1
}

krx_entry!(entry);
