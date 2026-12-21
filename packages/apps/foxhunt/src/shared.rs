//! Shared state, RF signal math, Matoz 11x12 digit streamer & helpers for `foxhunt.pkg`.
//!
//! Synthesizes best practices from F4HWN/GoguFW ARDF Fox Hunt & handheld RDF tools:
//! - Receive-only microkernel ABI v5 (`Cap::RadioRx`, `Cap::AudioOutput`, zero raw register pokes).
//! - Median-3 glitch rejection + selectable EMA multipath damping (Fast / Balanced / Heavy).
//! - Dual Peak-Hold & Null (Body-Fade) tracking with live trend delta.
//! - Variable-rate + variable-pitch Geiger audio beacon (`ToneSequencer` non-blocking).
//! - 360° 12-sector Polar Radar sweep visualizer + 12-entry Bearing Log (`/user/foxhunt.csv`).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice, udiv32,
};
use kern_sdk::{COLOR_CLEAR, COLOR_FILL, KrxApiTable, div_rem_10_u16};

// ── Views, Blocks & Paths ────────────────────────────────────────────────────

pub const VIEW_HUNT: u8 = 0;
pub const VIEW_SWEEP: u8 = 1;
pub const VIEW_BEARINGS: u8 = 2;
pub const VIEW_RADAR: u8 = 3;
pub const VIEW_SETTINGS: u8 = 4;

pub const BLK_HUNT: usize = 0;
pub const BLK_SWEEP: usize = 1;
pub const BLK_BEARINGS: usize = 2;
pub const BLK_RADAR: usize = 3;
pub const BLK_SETTINGS: usize = 4;
pub const BLK_ENGINE: usize = 5;
pub const BLK_STORAGE: usize = 6;
pub const BLK_ADV: usize = 7;

// ── Standardized Ecosystem Hook IDs & RigWire App-Layer Protocol ─────────────

pub const HOOK_FOXHUNT_SOURCE: u16 = kern_sdk::hook_id(b"foxhunt.source");
pub const HOOK_FOXHUNT_BEARING: u16 = kern_sdk::hook_id(b"foxhunt.bearing");
pub const HOOK_FOXHUNT_WIRE: u16 = kern_sdk::hook_id(b"foxhunt.wire");
pub const HOOK_VIEW_FOXL: u16 = kern_sdk::hook_id(b"os.view.FOXL");

pub const WIRE_FOURCC: u32 = u32::from_le_bytes(*b"FOXW");
pub const WIRE_VER: u8 = 1;

pub const WIRE_CMD_TELEMETRY: u8 = 0;
pub const WIRE_CMD_SET_FREQ: u8 = 1;
pub const WIRE_CMD_SET_GAIN: u8 = 2;
pub const WIRE_CMD_SET_HEADING: u8 = 3;
pub const WIRE_CMD_MARK_BEARING: u8 = 4;
pub const WIRE_CMD_HOP_NEXT: u8 = 5;
pub const WIRE_CMD_RESET: u8 = 6;

pub const ADV_TICK_DUTY: u32 = 0;
pub const ADV_HOP_NEXT: u32 = 1;
pub const ADV_WIRE_FRAME: u32 = 2;
pub const ADV_FILL_TELEMETRY: u32 = 3;
pub const ADV_RESTORE_BL: u32 = 4;
pub const ADV_INIT_BL: u32 = 5;

/// 16-byte power-of-two RigWire custom app-layer telemetry & control frame (`FOXW`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HuntWireFrame {
    pub fourcc: u32,      // "FOXW"
    pub ver: u8,          // WIRE_VER
    pub cmd: u8,          // WIRE_CMD_*
    pub dbm_x2: i16,      // native 0.5 dB resolution
    pub freq_hz: u32,     // exact tuned frequency in Hz
    pub heading_deg: u16, // 0..359 compass heading
    pub snr: u8,          // 0..255
    pub flags: u8,        // bit0=carrier, bit1=beacon_on, bit2=sat, bit3=hop
}

const _: () = assert!(core::mem::size_of::<HuntWireFrame>() == 16);

pub const FOX_PRESET_FREQS: [u32; 5] = [
    144_800_000, // MOE
    145_500_000, // MOI
    145_800_000, // MOS
    433_500_000, // MOH
    446_006_250, // MO5
];

pub const PKG_PATH: &[u8] = b"/apps/foxhunt.pkg";
pub const CFG_PATH: &[u8] = b"/pref/foxhunt.cfg";
pub const LOG_PATH: &[u8] = b"/user/foxhunt.fhl";
pub const LOG_FOURCC: u32 = u32::from_le_bytes(*b"FOXL");
pub const LOG_VER: u8 = 1;
pub const CFG_FOURCC: u32 = u32::from_le_bytes(*b"FOXH");
pub const CFG_VER: u8 = 5;

// ── Signal Scale (IARU VHF/UHF S0 = -141 dBm .. S9+40 = -53 dBm) ─────────────

pub const DBM_FLOOR: i32 = -141;
pub const DBM_CEIL: i32 = -53;
pub const DBM_SPAN: i32 = 88; // DBM_CEIL - DBM_FLOOR

// ── Geometry ─────────────────────────────────────────────────────────────────

pub const HIST_MAX: usize = 96; // x = 24..119
pub const GRAPH_X: i16 = 24;
pub const GRAPH_TOP: i16 = 19;
pub const GRAPH_H: i16 = 31;
pub const BEARING_MAX: usize = 12;
pub const POLAR_SECTORS: usize = 12; // 30° per sector

pub const SETTINGS_ITEMS: u8 = 15;
pub const MODAL_FREQ: u8 = 10;
pub const MODAL_AUDIO: u8 = 11;
pub const MODAL_TONE: u8 = 12;
pub const MODAL_SMOOTH: u8 = 13;
pub const ROW_STEP_Y: i16 = 13;
pub const MAX_SCROLL_Y: i16 = SETTINGS_ITEMS as i16 * ROW_STEP_Y - 52;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;

// ── Option Lists (Human Language) ────────────────────────────────────────────

pub const AUDIO_NAMES: &[u8] = b"Geiger\0Station\0Silent\0";
pub const TONE_NAMES: &[u8] = b"Both\0Rate\0Pitch\0Click\0";
pub const SMOOTH_NAMES: &[u8] = b"Fast\0Balanced\0Heavy\0";
pub const ANT_NAMES: &[u8] = b"Omni\0Yagi\0Moxon\0Loop\0Body\0";
pub const MOUNT_NAMES: &[u8] = b"0 deg\090 deg\0180 deg\0270 deg\0";
pub const COMPASS_NAMES: &[u8] = b"N\0NE\0E\0SE\0S\0SW\0W\0NW\0";
pub const SPAN_TICKS: [u8; 4] = [2, 6, 12, 60]; // in 50ms ticks: 100ms, 300ms, 600ms, 3s
pub const SPAN_LABELS: &[u8] = b"10s\030s\060s\05m\0";

// ── Engine / Storage Commands ────────────────────────────────────────────────

pub const ENG_INIT: u32 = 0;
pub const ENG_TICK_50MS: u32 = 1;
pub const ENG_RESET_HUNT: u32 = 2;
pub const ENG_SWEEP_RESET: u32 = 3;

pub const STO_LOAD: u32 = 0;
pub const STO_SAVE_CFG: u32 = 1;
pub const STO_LOG_BEARING: u32 = 2;
pub const STO_CLEAR_LOGS: u32 = 3;

/// 32-byte power-of-two persistent configuration stored at `/pref/foxhunt.cfg`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HuntCfg {
    pub fourcc: u32,       // "FOXH"
    pub ver: u8,           // CFG_VER
    pub audio_mode: u8,    // 0=Geiger, 1=Station, 2=Silent
    pub tone_mode: u8,     // 0=Rate+Pitch, 1=Rate, 2=Pitch
    pub smooth_mode: u8,   // 0=Fast, 1=Balanced, 2=Heavy
    pub agc_lock: u8,      // 1=AGC off (monotonic field RSSI), 0=AGC auto
    pub unit_dbm: u8,      // 0=S-Unit, 1=dBm
    pub span_idx: u8,      // 0=10s, 1=30s, 2=60s, 3=5m
    pub gate_dbm: i8,      // Geiger silence floor (-125..-65 dBm)
    pub peak_decay: u8,     // 0=Hold, 1=Auto-Decay
    pub auto_sweep: u8,     // 1=auto-rotate heading every 1s on Radar
    pub ant_type: u8,       // 0=Omni, 1=Yagi, 2=Moxon, 3=Loop, 4=Body
    pub ant_offset_idx: u8, // 0=0°, 1=90°, 2=180°, 3=270° relative to radio
    pub rgb_grad: u8,       // 1=K10 Pro RGB proximity color gradient backlight
    pub wake_close: u8,     // 1=auto-wake backlight when very close (>= -74 dBm)
    pub _pad: [u8; 10],
    pub crc32: u32,
}

const _: () = assert!(core::mem::size_of::<HuntCfg>() == 32);

/// 16-byte power-of-two header for `/user/foxhunt.fhl` binary field log.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HuntLogHeader {
    pub fourcc: u32,  // "FOXL"
    pub ver: u8,      // LOG_VER
    pub flags: u8,    // bit 0 = GNSS hardware present
    pub count: u16,   // records written
    pub freq_hz: u32, // session base frequency
    pub crc32: u32,   // CRC-32 of bytes 0..12
}

const _: () = assert!(core::mem::size_of::<HuntLogHeader>() == 16);

/// 32-byte power-of-two binary bearing/wardrive record (127 records per 4 KB KernFS sector).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HuntLogRecord {
    pub seq: u16,      // monotonic checkpoint number
    pub deg: u16,      // 0..359 compass heading
    pub freq_hz: u32,  // exact tuned Hz
    pub dbm_x2: i16,   // 0.5 dB native BK4829 resolution
    pub snr: u8,       // 0..255
    pub noise: u8,     // 0..255
    pub ant_cfg: u8,   // [3:0] antenna, [5:4] mount_idx, [7] has_gnss
    pub agc_lock: u8,  // 0..5 gain/attenuator step
    pub flags: u8,     // bit 0 = carrier open, bit 1 = saturation
    pub _res: u8,      // 0
    pub lat_e6: i32,   // latitude * 1e6 (0 when no GNSS fix)
    pub lon_e6: i32,   // longitude * 1e6 (0 when no GNSS fix)
    pub ts_ms: u32,    // monotonic timestamp ms
    pub crc32: u32,    // per-record CRC-32 of bytes 0..28
}

const _: () = assert!(core::mem::size_of::<HuntLogRecord>() == 32);

/// 8-byte in-RAM bearing summary slot.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BearingEntry {
    pub deg: u16,     // 0..359
    pub dbm: i16,     // smoothed dBm at capture
    pub seq: u16,     // monotonic capture number
    pub snr: u8,      // 0..255
    pub noise: u8,    // 0..255
}

const _: () = assert!(core::mem::size_of::<BearingEntry>() == 8);

#[repr(C, align(4))]
pub struct State {
    pub cfg: HuntCfg,
    pub font_off: u16,
    pub view: u8,
    pub set_sel: u8,
    pub editing: u8,
    pub exit_consumed: u8,
    pub sweep_src: u8, // 0=Signal(dBm), 1=SNR, 2=Noise
    pub scrub_on: u8,
    pub scrub_idx: u8,
    pub log_scroll: u8,

    // Live RF state
    pub freq_hz: u32,
    pub raw_dbm: i16,
    pub cur_dbm: i16,     // smoothed dBm
    pub ema_x16: i32,     // smoothed dBm << 4 (multipath filter)
    pub bar_cur: i16,     // eased 0..1000 bar fill
    pub bar_tgt: i16,
    pub peak_dbm: i16,
    pub min_dbm: i16,
    pub trend_ref: i16,
    pub trend_delta: i16,
    pub trend_tick: u8,
    pub med_buf: [i16; 3],
    pub med_idx: u8,
    pub med_fill: u8,
    pub snr: u8,
    pub noise: u8,
    pub carrier: u8,

    // Geiger audio scheduler & visual pulse animation
    pub audio_tick: u8,
    pub audio_period: u8,
    pub pulse_ttl: u8,      // flashes visual sonar dot on every Geiger blip
    pub anim_phase: u8,     // 0..11 rotating radar / live heartbeat counter
    pub tone_wait_ticks: u8,// 25ms ticks until ToneSequencer exits PaHold & RX settles
    pub rx_fresh_cnt: u8,   // clean live RX samples collected since last tone teardown

    // Heading & 12-sector polar radar
    pub heading_deg: u16,       // 0..359 (steps by 30° on radar, 10° on bearing)
    pub polar: [i16; POLAR_SECTORS], // peak dBm per 30° sector (DBM_FLOOR when empty)
    pub polar_peak_sec: u8,
    pub polar_null_sec: u8,
    pub polar_has_data: u8,
    pub fox_idx: u8,      // 0..4 multi-fox hopping preset index (MOE..MO5)
    pub beacon_on: u8,    // 1 when live signal > gate_dbm
    pub _pad_b: u8,
    pub beacon_on_s: u16, // measured last TX window duration (seconds)
    pub beacon_off_s: u16,// measured last silent/idle gap duration (seconds)
    pub beacon_cur_s: u16,// seconds elapsed in current ON or OFF phase
    pub beacon_ms_acc: u16,// ms accumulator for 1 Hz duty-cycle tick

    // History ring (96 samples, oldest-to-newest; hist_dbm stored as u8 offset from DBM_FLOOR)
    pub hist_dbm: [u8; HIST_MAX],
    pub hist_snr: [u8; HIST_MAX],
    pub hist_noise: [u8; HIST_MAX],
    pub hist_n: u8,
    pub hist_tick: u8,

    // Bearing log ring (12 entries)
    pub logs: [BearingEntry; BEARING_MAX],
    pub log_head: u8,
    pub log_cnt: u8,
    pub log_seq: u16,

    // Timing & UI scroll
    pub last_50ms: u32,
    pub last_geiger_ms: u32,
    pub orig_bl_color: u8,
    pub orig_bl_r: u8,
    pub orig_bl_g: u8,
    pub orig_bl_b: u8,
    pub last_rgb_step: u8,
    pub has_rgb_bl: u8,
    pub cur_y: i16,
    pub target_y: i16,
    pub held_key: u8,
    pub repeat_ms: u16,
    pub saved_squelch: u8,
    pub fmt_buf: [u8; 28],
}

// ── Signal Scale Helpers ─────────────────────────────────────────────────────

/// Maps dBm (`-141..-53`) to `0..=1000` bar scale.
#[inline(never)]
pub fn dbm_to_permille(api: &KrxApiTable, dbm: i32) -> i16 {
    let clamped = dbm.clamp(DBM_FLOOR, DBM_CEIL) - DBM_FLOOR;
    udiv32(api, (clamped as u32) * 1000, DBM_SPAN as u32).min(1000) as i16
}

/// Formats signed integer dBm (e.g. `"-87"`) into `buf` and returns end index.
#[inline(never)]
pub fn push_i16(buf: &mut [u8], mut pos: usize, v: i16) -> usize {
    let mag = if v < 0 {
        if pos < buf.len() {
            set_byte(buf, pos, b'-');
            pos += 1;
        }
        v.wrapping_neg() as u16
    } else {
        v as u16
    };
    push_u16_dec(buf, pos, mag, 1)
}

/// Formats an IARU VHF/UHF S-unit (`S0`..`S9`, `S9+10`..`S9+40`) into `buf`.
#[inline(never)]
pub fn push_s_unit(buf: &mut [u8], mut pos: usize, dbm: i32) -> usize {
    if pos + 2 <= buf.len() {
        set_byte(buf, pos, b'S');
        pos += 1;
    }
    if dbm <= -141 {
        set_byte(buf, pos, b'0');
        return pos + 1;
    }
    if dbm < -93 {
        // S1 = -141..-136, ..., S9 = -93 (6 dB per S-unit)
        let mut s = 1u8;
        let mut th = -135i32;
        while s < 9 && dbm >= th {
            s += 1;
            th += 6;
        }
        set_byte(buf, pos, b'0' + s);
        return pos + 1;
    }
    set_byte(buf, pos, b'9');
    pos += 1;
    let over = dbm + 93;
    if over >= 10 {
        let mut tens = 1u8;
        if over >= 40 { tens = 4; }
        else if over >= 30 { tens = 3; }
        else if over >= 20 { tens = 2; }
        pos = copy_bytes(buf, pos, b"+");
        set_byte(buf, pos, b'0' + tens);
        set_byte(buf, pos + 1, b'0');
        pos += 2;
    }
    pos
}

/// Streams a centered DeltaFW Matoz `11x12` signed integer (e.g. `-83` + `dBm` or `9` + `+20`).
#[inline(never)]
pub fn draw_matoz_num(api: &KrxApiTable, font_off: u16, cx: i16, y: i16, val: i16, prefix_s: bool, suffix: &[u8]) {
    let neg = val < 0;
    let mut w = (if neg { val.wrapping_neg() } else { val }).min(999) as u16;
    let mut digs_raw = core::mem::MaybeUninit::<[u8; 3]>::uninit();
    let digs = unsafe { digs_raw.assume_init_mut() };
    let mut nd = 0usize;
    loop {
        let (q, r) = div_rem_10_u16(w);
        unsafe { *digs.get_unchecked_mut(nd) = r };
        nd += 1;
        w = q;
        if w == 0 || nd >= 3 {
            break;
        }
    }

    let suf_w = if suffix.is_empty() { 0 } else { (suffix.len() as i16) * 4 + 2 };
    let total_w = if prefix_s { 9 } else { 0 } + if neg { 7 } else { 0 } + (nd as i16) * 12 + suf_w;
    let mut x = cx - (total_w >> 1);
    let mut glyph_raw = core::mem::MaybeUninit::<[u8; 24]>::uninit();
    let glyph = unsafe { glyph_raw.assume_init_mut() };

    if prefix_s {
        api.draw_text(x, y + 11, b"S", kern_sdk::FONT_MUMATRIX, COLOR_FILL, kern_sdk::ALIGN_LEFT);
        x += 9;
    }
    if neg {
        api.fill_rect(x, y + 5, 5, 2, COLOR_FILL);
        x += 7;
    }
    while nd > 0 {
        nd -= 1;
        let d = unsafe { *digs.get_unchecked(nd) };
        if font_off != 0
            && api.read_file_at(PKG_PATH, font_off as u32 + (d as u32) * 24, glyph) == 24
        {
            api.draw_bitmap(x, y, 11, 12, glyph);
        }
        x += 12;
    }
    if !suffix.is_empty() {
        api.draw_text(x + 2, y + 11, suffix, kern_sdk::FONT_TOMTHUMB, COLOR_FILL, kern_sdk::ALIGN_LEFT);
    }
}

/// Human-readable 8-wind compass direction (`N`, `NE`, `E`, `SE`, `S`, `SW`, `W`, `NW`).
#[inline(never)]
pub fn compass_dir(deg: u16) -> &'static [u8] {
    let mut d = deg + 22;
    if d >= 360 { d -= 360; }
    let idx = ((d as u32 * 1457) >> 16) as u8;
    kern_sdk::nth_packed_slice(COMPASS_NAMES, idx & 7)
}

/// Plain-English ARDF proximity zone from live dBm reading.
#[inline(never)]
pub fn proximity_label(dbm: i32, gate: i32) -> &'static [u8] {
    let idx: u8 = if dbm < gate {
        0
    } else if dbm < -108 {
        1
    } else if dbm < -92 {
        2
    } else if dbm < -74 {
        3
    } else {
        4
    };
    kern_sdk::nth_packed_slice(b"No Signal\0Far\0Warm\0Close!\0On Target!\0", idx)
}

/// Draws the standard 5-page dot indicator in the footer centered around `x = 64`.
#[inline(never)]
pub fn draw_page_dots(api: &KrxApiTable, active: u8) {
    let mut i = 0u8;
    while i < 5 {
        let x = 50 + (i as i16) * 6;
        if i == active {
            api.fill_rect(x, 57, 4, 4, COLOR_FILL);
        } else {
            api.draw_rect(x + 1, 58, 2, 2, COLOR_FILL);
        }
        i += 1;
    }
}
