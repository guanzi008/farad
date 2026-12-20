//! Shared state & constants for Farad Flagship Broadcast FM Radio (`fmradio.pkg`).
#![allow(dead_code)]

use kern_sdk::{KrxTunerCfg, KrxTunerStatus, SVC_RF_TUNER, svc::Service};

pub const TUNER: Service = Service(SVC_RF_TUNER);
pub const MAX_PRESETS: usize = 20;
pub const SPEC_BINS: usize = 64;
pub const FM_PATH: &[u8] = b"/user/fm_radio.fm";
pub const PKG_PATH: &[u8] = b"/apps/fmradio.pkg";

pub const PAGE_RENDER: u8 = 0;
pub const PAGE_OPS: u8 = 1;
pub const PAGE_MENU: u8 = 2;
pub const PAGE_VIEWS: u8 = 3; // Status bar, Stations list, Standby RX ducking
pub const PAGE_CTRL: u8 = 4;  // Driver bind, Sleep tick, Auto-Scan UI
pub const PAGE_SIGNAL: u8 = 5; // Signal Lab + ±57 kHz RDS Sniffer
pub const PAGE_ACTIONS: u8 = 6; // List & quick actions
pub const PAGE_SPECTRUM: u8 = 7; // Dedicated 64-bin Band Spectrum Analyzer
pub const PAGE_RDS: u8 = 8; // Dedicated ±57 kHz BK4829 sideband RDS DSP sniffer
pub const PAGE_RDS_CTL: u8 = 9; // RDS sideband control & lifecycle manager

// View modes
pub const VIEW_VERNIER: u8 = 0;
pub const VIEW_SPECTRUM: u8 = 1;
pub const VIEW_LIST: u8 = 2;
pub const VIEW_SIGNAL: u8 = 3;
pub const VIEW_SETTINGS: u8 = 4;

pub const MENU_ITEMS: u8 = 16;

// Modal tags (only for text rename!)
pub const MODAL_RENAME: u8 = 2;

// `page_ops` opcodes
pub const OPS_LOAD_PRESETS: u8 = 0;
pub const OPS_SAVE_PRESETS: u8 = 1;
pub const OPS_SCAN_STEP: u8 = 2;
pub const OPS_SPEC_STEP: u8 = 3;
pub const OPS_DIGIT: u8 = 4;
pub const OPS_SORT_PRESETS: u8 = 5;
pub const OPS_TUNE_STEP: u8 = 6; // dir in st.op_arg (1=up, 0=down)

// `page_views` opcodes: 0 = render spectrum/list, 1 = update_status_bar, 2 = spec_peak_jump, 3 = standby tick
pub const VIEWS_RENDER: u8 = 0;
pub const VIEWS_UPDATE_SB: u8 = 1;
pub const VIEWS_SPEC_PEAK: u8 = 2;
pub const VIEWS_STANDBY_TICK: u8 = 3;

// `page_menu` opcodes
pub const MENU_RENDER: u8 = 0;
pub const MENU_ACTIVATE: u8 = 1; // activate selected menu row (st.menu_sel)
pub const MENU_RENAME_DONE: u8 = 2;
pub const MENU_LIST_ACTION: u8 = 3; // 0=fav, 1=del, 2=save_cur, 3=start_scan, 4=toggle_mr, 5=cycle_view
pub const MENU_STEP: u8 = 4;        // st.op_arg: 1=down, 0=up

// `page_ctrl` opcodes
pub const CTRL_BIND: u8 = 0;
pub const CTRL_SLEEP_TICK: u8 = 1;
pub const CTRL_RENDER_SCAN: u8 = 2;
pub const CTRL_LIST_ACTION: u8 = 3;

// Preset flags (matches `abi::FmStationRecord`)
pub const PF_OCCUPIED: u8 = 1 << 0;
pub const PF_FAVORITE: u8 = 1 << 1;

pub static BAND_MIN: [u16; 5] = [8750, 7600, 7600, 6400, 6400];
pub static BAND_MAX: [u16; 5] = [10800, 10800, 9000, 7600, 10800];

#[inline(always)]
pub fn band_lim(band: u8) -> (u16, u16) {
    let i = (band as usize).min(4);
    (BAND_MIN[i], BAND_MAX[i])
}

#[repr(C)]
pub struct FmState {
    pub has_drv: u8,
    pub drv_wait: u8,      // async wait ticks for bk1080.drv LaunchPendingPkg
    pub poll_mode: u8,     // 0=Quiet (0 Hz I2C while listening), 1=2.5Hz, 2=5Hz
    pub tick_div: u8,
    pub mr_mode: u8,       // 0=VFO, 1=MR preset mode
    pub mr_idx: u8,
    pub preset_count: u8,
    pub audio_prof: u8,    // 0=50us, 1=75us, 2=RAW, 3=BASS+MONO
    pub bg_listen: u8,     // 1=keep FM playing & tray icon on exit
    pub scanning: u8,      // 1=auto-scan in progress
    pub spec_scanning: u8, // 1=silent spectrum sweep in progress
    pub spec_idx: u8,      // 0..64
    pub view_mode: u8,     // VIEW_VERNIER / VIEW_SPECTRUM / VIEW_LIST / VIEW_SETTINGS
    pub menu_sel: u8,      // 0..MENU_ITEMS
    pub menu_top: u8,      // top visible row in VIEW_SETTINGS
    pub seek_sens: u8,     // 0=Normal, 1=DX, 2=Local
    pub sleep_min: u8,     // 0=Off, 15, 30, 45, 60 (counts down every 1200 ticks @ 20Hz)
    pub list_scroll: u8,
    pub vu_peak: u8,
    pub vu_hold: u8,
    pub input_len: u8,
    pub op_arg: u8,
    pub op_arg2: u8,
    pub need_tune: u8,
    pub need_cfg: u8,
    pub need_save: u8,
    pub need_sort: u8,
    pub standby_en: u8,    // 1=auto-duck FM when VFO squelch opens!
    pub ducked: u8,        // 1=currently ducked for incoming VFO RX
    pub duck_hold: u8,     // hangover ticks before resuming FM
    pub hold_dir: u8,      // 0=none, 1=hold UP (+), 2=hold DOWN (-)
    pub hold_dwell: u8,    // pause ticks when smart manual tune lands on a station
    pub rds_on: u8,        // 0=off, 1=+57kHz USB sniff, 2=-57kHz LSB sniff
    pub input_digits: [u8; 5],
    pub sleep_sub: u16,    // tick counter within current minute
    pub font_off: u16,     // byte offset of streamed Matoz 11x12 digit atlas in fmradio.pkg
    pub freq_10khz: u16,
    pub scan_cur: u16,
    pub rds_pi: u16,       // confirmed 16-bit RDS PI code (2x match, 0 if none)
    pub rds_cand_pi: u16,  // candidate PI waiting for 2nd confirmation hit
    pub rds_saved_r38: u16,
    pub rds_saved_r39: u16,
    pub rds_saved_r43: u16,
    pub rds_saved_r30: u16,
    pub rds_shift: u32,    // persistent 26-bit RDS shift register across ticks
    pub rds_ps: [u8; 8],   // harvested 8-char RDS PS station name
    pub rds_seg: u8,       // last Group 0A/0B PS segment index (0..3)
    pub rds_seg_age: u8,   // validity countdown for pairing Block B -> Block D
    pub rds_hits: u8,      // valid CRC-10 syndrome matches (A/B/D)
    pub rds_noise_hi: u8,  // BK4829 REG_65 noise at +57 kHz
    pub rds_noise_lo: u8,  // BK4829 REG_65 noise at -57 kHz
    pub rds_last_v: u8,    // latest REG_64 baseband delta (debug)
    pub rds_syms: u16,     // total symbols sampled in quiet windows (debug)
    pub rds_prev_s: u16,   // previous sample for differential transition recovery
    pub disp_freq_x16: i32,
    pub presets: [u16; MAX_PRESETS],
    pub preset_flags: [u8; MAX_PRESETS],
    pub preset_rssi: [u8; MAX_PRESETS],
    pub preset_names: [[u8; 8]; MAX_PRESETS],
    pub spec: [u8; SPEC_BINS],
    pub cfg: KrxTunerCfg,
    pub st: KrxTunerStatus,
}
