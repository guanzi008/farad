//! Block 7: Quick Menu Actions, Band Presets, VFO Handoff, Navigation & `spectrum.plugin` Invocation.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{HANDOFF_VFO, KrxApiTable, Op, VfoHandoff, krx_entry, prop};
use shared::*;

fn apply_band(api: &KrxApiTable, st: &mut State, idx: usize) {
    if idx < BAND_CENTERS.len() {
        st.center_hz = BAND_CENTERS[idx];
        st.cfg.span_idx = BAND_SPANS[idx];
        st.cfg.mod_mode = BAND_MODS[idx];
        let _ = api.prop_set(prop::RF_MODULATION, st.cfg.mod_mode);
        st.sweep_pos = 0;
        let mut i = 0;
        while i < NUM_BINS {
            st.peak[i] = 0;
            i += 1;
        }
    }
}

fn cycle(cur: u8, max: u8, dec: bool) -> u8 {
    if dec {
        if cur == 0 { max - 1 } else { cur - 1 }
    } else if cur + 1 >= max {
        0
    } else {
        cur + 1
    }
}

fn handle_act(api: &KrxApiTable, st: &mut State, dir: u32) -> u32 {
    let dec = dir == 2;
    match st.menu_sel {
        0 => st.cfg.view_mode = cycle(st.cfg.view_mode, 4, dec),
        1 => return 6, // Open Found Signals (Hits) browser!
        2 => {
            st.menu_open = 0;
            let khz = api.udivmod(st.center_hz, 1_000) as i32;
            api.prompt_number(
                MODAL_FREQ,
                b"Center Freq",
                b"kHz",
                khz,
                18_000,
                1_299_000,
                25,
                0,
            );
        }
        3 => {
            st.menu_open = 0;
            api.show_sheet(MODAL_BAND, b"Band Preset", BAND_NAMES, 0, true);
        }
        4 => {
            st.cfg.span_idx = cycle(st.cfg.span_idx, SPANS_HZ.len() as u8, dec);
            st.sweep_pos = 0;
        }
        5 => st.cfg.bw_idx = cycle(st.cfg.bw_idx, 4, dec),
        6 => st.cfg.split_ratio = cycle(st.cfg.split_ratio, 5, dec),
        7 => st.cfg.dither_mode = cycle(st.cfg.dither_mode, 5, dec),
        8 => st.cfg.lcd_refresh = cycle(st.cfg.lcd_refresh, 4, dec),
        9 => {
            if st.ref_valid == 0 {
                return 5; // Capture baseline now
            }
            st.cfg.ref_mode = cycle(st.cfg.ref_mode, 3, dec);
        }
        10 => {
            st.spur_mask ^= 1u64 << (st.cur_bin & 63);
            let on = ((st.spur_mask >> (st.cur_bin & 63)) & 1) != 0;
            api.show_toast(if on { b"Spur Masked" } else { b"Spur Unmasked" }, 700);
        }
        11 => {
            st.menu_open = 0;
            return 4;
        }
        12 => {
            let freq = bin_freq_hz(st, st.cur_bin);
            let mut h: VfoHandoff = unsafe { core::mem::zeroed() };
            h.ident = u32::from_le_bytes(*b"VFOH");
            h.action = 1;
            h.mod_mode = st.cfg.mod_mode;
            h.bandwidth = st.cfg.bw_idx;
            h.freq_hz = freq;
            h.step_hz = 12_500;
            h.flags = 1;
            let _ = copy_bytes(&mut h.return_pkg, 0, b"/apps/spectrum.pkg");
            let sz = core::mem::size_of::<VfoHandoff>();
            let hbytes = unsafe {
                core::slice::from_raw_parts_mut(&mut h as *mut VfoHandoff as *mut u8, sz)
            };
            h.crc32 = api.crc32(&hbytes[..sz - 4]);
            let _ = api.ipc_handoff_put(HANDOFF_VFO, hbytes);
            let bw_code = BW_TUNE_CODE[(st.cfg.bw_idx as usize).min(3)];
            let _ = api.call_op(Op::RfTune, freq as usize, bw_code, 12_500);
            api.launch_pkg(b"/apps/vfo.pkg");
        }
        13 => return 3, // Open Categorized Settings Hub
        idx => {
            let pi = (idx - BASE_MENU_ITEMS) as usize;
            if pi < (st.plugin_cnt as usize) {
                st.menu_open = 0;
                let _ = st.plugins[pi].invoke(api);
            }
        }
    }
    0
}

fn shift_center(st: &mut State, dir: u32) {
    let step = (span_hz(st) >> 2).max(12_500);
    if dir == 1 {
        st.center_hz = st.center_hz.saturating_add(step).min(1_299_000_000);
    } else {
        st.center_hz = st.center_hz.saturating_sub(step).max(18_000_000);
    }
    st.sweep_pos = 0;
    let mut i = 0;
    while i < NUM_BINS {
        st.peak[i] = 0;
        i += 1;
    }
}

fn step_settings(st: &mut State, dir: u32) {
    let n = cat_item_count(st.set_cat) as i8;
    let mut next = (st.set_sel as i8) + if dir == 1 { 1 } else { -1 };
    if next < 0 {
        next = n - 1;
    } else if next >= n {
        next = 0;
    }
    st.set_sel = next as u8;
    let row_y = 10 + (st.set_sel as i16) * 13;
    if row_y - st.set_target_y < 10 {
        st.set_target_y = row_y - 10;
    } else if row_y + 13 - st.set_target_y > 62 {
        st.set_target_y = row_y + 13 - 62;
    }
    let max_y = ((n as i16) * 13 - 52).max(0);
    st.set_target_y = st.set_target_y.clamp(0, max_y);
    if st.ui_anim == 0 {
        st.set_scroll_y = st.set_target_y;
    }
}

fn step_menu(st: &mut State, dir: u32) {
    let n = (BASE_MENU_ITEMS + st.plugin_cnt) as i8;
    let mut next = (st.menu_sel as i8) + if dir == 1 { 1 } else { -1 };
    if next < 0 {
        next = n - 1;
    } else if next >= n {
        next = 0;
    }
    st.menu_sel = next as u8;
    if st.menu_sel < st.menu_top {
        st.menu_top = st.menu_sel;
    } else if st.menu_sel >= st.menu_top + 5 {
        st.menu_top = st.menu_sel - 4;
    }
}

fn capture_baseline(api: &KrxApiTable, st: &mut State) {
    let mut i = 0usize;
    while i < NUM_BINS {
        st.ref_trace[i] = (st.smooth_q4[i] >> 4) as u8;
        i += 1;
    }
    st.ref_valid = 1;
    if st.cfg.ref_mode == REF_OFF {
        st.cfg.ref_mode = REF_OVERLAY;
    }
    api.show_toast(b"Baseline Saved", 800);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_MENU_ACT => handle_act(api, st, cmd >> 8),
        CMD_MENU_BAND => {
            apply_band(api, st, (cmd >> 8) as usize);
            0
        }
        CMD_SHIFT_CENTER => {
            shift_center(st, cmd >> 8);
            0
        }
        CMD_STEP_SETTINGS => {
            step_settings(st, cmd >> 8);
            0
        }
        CMD_STEP_MENU => {
            step_menu(st, cmd >> 8);
            0
        }
        CMD_REF_CAPTURE => {
            capture_baseline(api, st);
            0
        }
        _ => 0,
    }
}

krx_entry!(block_entry);
