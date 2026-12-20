//! Shared state, thermal physics constants, Matoz 11x12 digit streamer & helpers for `thermo.pkg`.
//!
//! Styled to match Farad's native Power Module (`power.mod`) scrollable hub and FM Radio (`fmradio.pkg`)
//! streamed DeltaFW Matoz `11x12` hero digit typography.
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_signed_fixed1,
    push_u16_dec, set_byte, set_status_title as set_title, subslice, udiv32,
};
use kern_sdk::{COLOR_CLEAR, COLOR_FILL, KrxApiTable, div_rem_10_u16};

// ── Views, Blocks & Paths ────────────────────────────────────────────────────

pub const VIEW_ROOM: u8 = 0;
pub const VIEW_GRAPH: u8 = 1;
pub const VIEW_LOGS: u8 = 2;
pub const VIEW_DIAG: u8 = 3;
pub const VIEW_SETTINGS: u8 = 4;
pub const VIEW_CALIB: u8 = 5;

pub const BLK_SETTINGS: usize = 0;
pub const BLK_GRAPH: usize = 1;
pub const BLK_LOGS: usize = 2;
pub const BLK_DIAG: usize = 3;
pub const BLK_CALIB: usize = 4;
pub const BLK_ENGINE: usize = 5;
pub const BLK_STORAGE: usize = 6;
pub const BLK_ROOM: usize = 7;

pub const PKG_PATH: &[u8] = b"/apps/thermo.pkg";
pub const CFG_PATH: &[u8] = b"/pref/thermo.cfg";
pub const LOG_CSV_PATH: &[u8] = b"/user/thermo.csv";
pub const CFG_FOURCC: u32 = u32::from_le_bytes(*b"THRM");
pub const CFG_VER: u8 = 2;
pub const RFLAG_VALID: u8 = 0x5A;

// ── Settings List Layout (only used on the Settings page) ────────────────────

pub const SETTINGS_ITEMS: u8 = 10;
pub const ROW_START_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;
pub const MAX_SCROLL_Y: i16 = SETTINGS_ITEMS as i16 * ROW_STEP_Y - 52; // 78

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;

// ── Graph & Log Geometry (matches `power.mod` L-axis chart) ──────────────────

pub const GRAPH_MAX: usize = 100; // x = 24..123
pub const GRAPH_X: i16 = 24;
pub const GRAPH_TOP: i16 = 19;
pub const GRAPH_H: i16 = 31;
pub const LOG_RING_MAX: usize = 12;

// ── Radio Thermal Models ─────────────────────────────────────────────────────

pub const MODEL_AUTO: u8 = 0;
pub const MODEL_K1: u8 = 1;
pub const MODEL_K5: u8 = 2;
pub const MODEL_K10: u8 = 3;

pub const MODEL_NAMES: &[u8] = b"Auto\0UV-K1\0UV-K5 V3\0UV-K10\0";
pub const AUTOLOG_NAMES: &[u8] = b"Off\01 min\05 min\015 min\0";
pub const AUTOLOG_SECS: [u16; 4] = [0, 60, 300, 900];
pub const IV_SECS: [u16; 4] = [10, 30, 60, 300];

// ── Alarm & Log Event Tags ───────────────────────────────────────────────────

pub const TAG_MAN: u8 = 0;
pub const TAG_AUTO: u8 = 1;
pub const TAG_HI: u8 = 2;
pub const TAG_LO: u8 = 3;
pub const TAG_NAMES: &[u8] = b"Saved\0Auto\0Hot\0Cold\0";

/// Human comfort zone name for ambient temperature in deci-C.
#[inline(never)]
pub fn comfort_name(c_x10: i32) -> &'static [u8] {
    if c_x10 < 0 {
        b"Freezing"
    } else if c_x10 < 150 {
        b"Cold"
    } else if c_x10 < 190 {
        b"Cool"
    } else if c_x10 <= 250 {
        b"Comfort"
    } else if c_x10 <= 300 {
        b"Warm"
    } else {
        b"Hot"
    }
}

// ── Engine / Storage Commands ────────────────────────────────────────────────

pub const ENG_MODEL_INIT: u32 = 0;
pub const ENG_TICK_1S: u32 = 1;
pub const ENG_RESET_STATS: u32 = 2;
pub const ENG_GRAPH_RESET: u32 = 3;

pub const STO_LOAD_AND_DETECT: u32 = 0;
pub const STO_SAVE_CFG: u32 = 1;
pub const STO_CLEAR_LOGS: u32 = 2;
pub const STO_GRAPH_RESCALE: u32 = 3;
pub const STO_LOG_BASE: u32 = 4; // 4 + tag

// ── Self-Heating Model Constants ─────────────────────────────────────────────

pub const HEAT_MAX_S: u32 = 14_400;
pub const K1_Q12_78: i32 = 52; // 4096 * (1 - e^(-1/78))
pub const K1_Q12_90: i32 = 45; // 4096 * (1 - e^(-1/90))
pub const K2_Q18: i32 = 156;   // 262144 * (1 - e^(-1/1680))

/// 32-byte power-of-two persistent configuration stored at `/pref/thermo.cfg`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ThermoCfg {
    pub fourcc: u32,     // "THRM"
    pub ver: u8,         // CFG_VER
    pub ofs_x10: i8,     // -50..=+50 (-5.0..+5.0 C)
    pub model: u8,       // 0=Auto, 1=K1, 2=K5, 3=K10
    pub iv_idx: u8,      // 0=10s, 1=30s, 2=60s, 3=300s
    pub fahr: u8,        // 0=C, 1=F
    pub graph_fill: u8,  // 0=Line, 1=Dithered Area Fill
    pub autolog_idx: u8, // 0=Off, 1=1m, 2=5m, 3=15m
    pub rflag: u8,       // RFLAG_VALID
    pub resid_x10: i16,  // warm/cold start residual (-150..=+150)
    pub ramb_x10: i16,   // ambient when residual was fitted
    pub hi_alarm_c: i8,  // 5..=60 C (or 0 = Off)
    pub lo_alarm_c: i8,  // -20..=40 C (or -128 = Off)
    pub alarm_sound: u8, // 1=On, 0=Silent visual alert
    pub _pad: [u8; 9],
    pub crc32: u32,
}

const _: () = assert!(core::mem::size_of::<ThermoCfg>() == 32);

/// 8-byte in-memory snapshot/event log entry.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LogEntry {
    pub hr: u8,
    pub min: u8,
    pub sec: u8,
    pub tag: u8,
    pub amb_x10: i16,
    pub chip_x10: i16,
}

const _: () = assert!(core::mem::size_of::<LogEntry>() == 8);

#[repr(C, align(4))]
pub struct State {
    pub cfg: ThermoCfg,
    pub font_off: u16, // byte offset of streamed Matoz 11x12 digit atlas in /apps/thermo.pkg
    pub detected_model: u8,
    pub view: u8,
    pub home_sel: u8,
    pub editing: u8,
    pub log_scroll: u8,
    pub graph_metric: u8, // 0=Ambient, 1=Die, 2=Self-Heat

    // Live contamination & confidence flags
    pub is_charging: u8,
    pub is_tx: u8,
    pub is_usb: u8,
    pub quiet_s: u8,

    // Median-3 pre-filter
    pub med_buf: [i16; 3],
    pub med_idx: u8,
    pub med_fill: u8,

    // Alarm & fit state
    pub alarm_state: u8, // 0=none, 1=hi, 2=lo
    pub alarm_muted: u8,
    pub fit_status: u8,  // 0=settling, 1=fitted, 2=reused, 3=skipped
    pub _pad0: u8,

    // Self-heating dual-tau model
    pub h1: i32,
    pub h2: i32,
    pub ex: i32,
    pub fs: [[i32; 3]; 2],
    pub fit_done: u8,
    pub _pad1: u8,
    pub resid_x10: i16,

    // Temperatures (deci-C, without user offset)
    pub chip_x10: i32,
    pub heat_x10: i32,
    pub amb_x10: i32,
    pub ema: i32,
    pub sm_x10: i32,
    pub disp_x16: i32, // smoothly eased display value (sm_x10 << 4)
    pub min_x10: i32,
    pub max_x10: i32,
    pub avg_sum: i32,
    pub avg_cnt: u32,
    pub ta: i32,
    pub tb: i32,

    // Reference Calibration Wizard & Baseline Compare (deci-C)
    pub cal_target_x10: i16,
    pub base_x10: i16,
    pub base_set: u8,
    pub exit_consumed: u8,
    pub _pad_cal: [u8; 2],

    // Graph ring (100 points, adaptive 0.05/0.1/0.2/0.4 C steps)
    pub graph: [i8; GRAPH_MAX],
    pub die_graph: [i8; GRAPH_MAX], // relative to graph_base + 80 (in 0.2 C steps)
    pub graph_base: i16,
    pub graph_k: u8,
    pub graph_n: u8,
    pub graph_sec: u16,
    pub acc: i32,
    pub die_acc: i32,
    pub acc_n: u16,
    pub scrub_on: u8,
    pub scrub_idx: u8,

    // Persistent CSV & in-memory recent log ring
    pub ring: [LogEntry; LOG_RING_MAX],
    pub ring_head: u8,
    pub ring_cnt: u8,
    pub csv_count: u16,
    pub autolog_sec: u16,
    pub last_csv_ok: u8,
    pub _pad2: u8,

    // Timing, repeat & kinetic scroll/bar animations
    pub last_sec_ms: u32,
    pub uptime_s: u32,
    pub cur_y: i16,
    pub target_y: i16,
    pub bar_cur: i16, // eased progress bar 0..1000
    pub bar_tgt: i16,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub repeat_ms: u16,
    pub fmt_buf: [u8; 28],
}

// ── Arithmetic Helpers (Hardware Op::SysDiv) ─────────────────────────────────

#[inline(never)]
pub fn sdiv_round(api: &KrxApiTable, n: i32, d: i32) -> i32 {
    if d <= 0 {
        return 0;
    }
    let du = d as u32;
    let half = du >> 1;
    if n >= 0 {
        udiv32(api, (n as u32).wrapping_add(half), du) as i32
    } else {
        -(udiv32(api, n.wrapping_neg() as u32 + half, du) as i32)
    }
}

#[inline(never)]
pub fn sdiv_trunc(api: &KrxApiTable, n: i32, d: i32) -> i32 {
    if d <= 0 {
        return 0;
    }
    if n >= 0 {
        udiv32(api, n as u32, d as u32) as i32
    } else {
        -(udiv32(api, n.wrapping_neg() as u32, d as u32) as i32)
    }
}

#[inline]
pub fn active_model(st: &State) -> u8 {
    if st.cfg.model == MODEL_AUTO {
        st.detected_model
    } else {
        st.cfg.model
    }
}

#[inline]
pub fn model_params(m: u8) -> (i32, i32, i32) {
    match m {
        MODEL_K5 => (1_800_000, 5_400_000, K1_Q12_78),
        MODEL_K10 => (2_600_000, 4_800_000, K1_Q12_90),
        _ => (3_600_000, 5_200_000, K1_Q12_78),
    }
}

#[inline]
pub fn model_a2_x10(m: u8) -> i32 {
    match m {
        MODEL_K5 => 54,
        MODEL_K10 => 48,
        _ => 52,
    }
}

#[inline(never)]
pub fn disp_delta(api: &KrxApiTable, st: &State, c_x10: i32) -> i32 {
    if st.cfg.fahr != 0 {
        sdiv_round(api, c_x10 * 9, 5)
    } else {
        c_x10
    }
}

#[inline(never)]
pub fn disp_temp(api: &KrxApiTable, st: &State, c_x10: i32) -> i32 {
    disp_delta(api, st, c_x10 + st.cfg.ofs_x10 as i32) + if st.cfg.fahr != 0 { 320 } else { 0 }
}

#[inline(never)]
pub fn disp_raw(api: &KrxApiTable, st: &State, c_x10: i32) -> i32 {
    disp_delta(api, st, c_x10) + if st.cfg.fahr != 0 { 320 } else { 0 }
}

#[inline]
pub fn graph_pt_x10(st: &State, d: i32) -> i32 {
    ((d << st.graph_k) + st.graph_base as i32 + 1) >> 1
}

#[inline(never)]
pub fn push_temp_unit(
    api: &KrxApiTable,
    st: &State,
    buf: &mut [u8],
    pos: usize,
    c_x10: i32,
) -> usize {
    let v = disp_temp(api, st, c_x10).clamp(-999, 2500) as i16;
    let p = push_signed_fixed1(buf, pos, v, false);
    if p < buf.len() {
        set_byte(buf, p, if st.cfg.fahr != 0 { b'F' } else { b'C' });
        p + 1
    } else {
        p
    }
}

#[inline(never)]
pub fn push_2d(_api: &KrxApiTable, dst: &mut [u8], off: usize, v: u8) -> usize {
    let (tens, ones) = kern_sdk::div_rem_10(v);
    if off + 1 < dst.len() {
        set_byte(dst, off, b'0' + tens);
        set_byte(dst, off + 1, b'0' + ones);
        off + 2
    } else {
        off
    }
}

/// Streams a centered DeltaFW Matoz `11x12` signed fixed-1 temperature (`22.4` + `°C`/`°F`)
/// directly from KRX `SECTION_ASSETS` (0 B font data in code window, matching `fmradio.pkg`).
#[inline(never)]
pub fn draw_matoz_temp(api: &KrxApiTable, font_off: u16, cx: i16, y: i16, val_x10: i32, fahr: bool) {
    let neg = val_x10 < 0;
    let abs_v = (if neg { val_x10.wrapping_neg() } else { val_x10 }).min(9999) as u16;
    let (mut w, frac) = div_rem_10_u16(abs_v);

    let mut digs_raw = core::mem::MaybeUninit::<[u8; 4]>::uninit();
    let digs = unsafe { digs_raw.assume_init_mut() };
    unsafe { *digs.get_unchecked_mut(0) = frac };
    let mut nd = 1usize;
    loop {
        let (q, r) = div_rem_10_u16(w);
        unsafe { *digs.get_unchecked_mut(nd) = r };
        nd += 1;
        w = q;
        if w == 0 || nd >= 4 {
            break;
        }
    }

    // Total width: optional '-' (7) + nd*12 + '.' (4) + '°C' (10)
    let total_w = if neg { 7 } else { 0 } + (nd as i16) * 12 + 14;
    let mut x = cx - (total_w >> 1);
    let mut glyph_raw = core::mem::MaybeUninit::<[u8; 24]>::uninit();
    let glyph = unsafe { glyph_raw.assume_init_mut() };

    if neg {
        api.fill_rect(x, y + 5, 5, 2, COLOR_FILL);
        x += 7;
    }
    while nd > 0 {
        nd -= 1;
        if nd == 0 {
            api.fill_rect(x, y + 10, 2, 2, COLOR_FILL);
            x += 4;
        }
        let d = unsafe { *digs.get_unchecked(nd) };
        if font_off != 0
            && api.read_file_at(PKG_PATH, font_off as u32 + (d as u32) * 24, glyph) == 24
        {
            api.draw_bitmap(x, y, 11, 12, glyph);
        }
        x += 12;
    }
    // Degree ring (3x3 hollow) + MuMatrix C/F unit
    api.fill_rect(x, y, 3, 3, COLOR_FILL);
    api.fill_rect(x + 1, y + 1, 1, 1, COLOR_CLEAR);
    api.draw_text(
        x + 4,
        y + 7,
        if fahr { b"F" } else { b"C" },
        kern_sdk::FONT_MUMATRIX,
        COLOR_FILL,
        kern_sdk::ALIGN_LEFT,
    );
}
