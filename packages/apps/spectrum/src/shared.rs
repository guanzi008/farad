//! Shared state, SDR passband math, 3-frame FRC ghosting dither & categorized config for `spectrum.pkg`.

use kern_sdk::KrxHookEntry;

pub const NUM_BINS: usize = 64;
pub const WF_ROWS: usize = 18;
pub const WF_ROW_BYTES: usize = NUM_BINS / 2;
pub const MAX_PLUGINS: usize = 2;
pub const MAX_HITS: usize = 8;

pub const BLK_SWEEP: usize = 0;
pub const BLK_SPEC: usize = 1;
pub const BLK_HUD: usize = 2;
pub const BLK_WATERFALL: usize = 3;
pub const BLK_SCOPE: usize = 4;
pub const BLK_MENU: usize = 5;
pub const BLK_SETTINGS: usize = 6;
pub const BLK_CFG: usize = 7;
pub const BLK_IO: usize = 8;
pub const BLK_SHEETS: usize = 9;
pub const BLK_BAR: usize = 10;
pub const BLK_STATUS: usize = 11;
pub const BLK_INPUT: usize = 12;
pub const BLK_FFT: usize = 13;
pub const BLK_SETTINGS2: usize = 14;
pub const BLK_SHEETS2: usize = 15;
pub const BLK_HITS: usize = 16;

pub const CMD_SWEEP_SLICE: u32 = 1;
pub const CMD_MONITOR_TICK: u32 = 2;
pub const CMD_SET_MONITOR: u32 = 3;
pub const CMD_RENDER: u32 = 4;
pub const CMD_SCOPE_START: u32 = 5;
pub const CMD_SCOPE_STOP: u32 = 6;
pub const CMD_SCOPE_TICK: u32 = 7;
pub const CMD_MENU_ACT: u32 = 8;
pub const CMD_MENU_LOAD: u32 = 9;
pub const CMD_MENU_BAND: u32 = 10;
pub const CMD_STATUS_BAR: u32 = 11;
pub const CMD_MENU_SAVE: u32 = 12;
pub const CMD_SET_RENDER: u32 = 13;
pub const CMD_SET_ACT: u32 = 14;
pub const CMD_SET_SHEET: u32 = 15;
pub const CMD_SET_RESET: u32 = 16;
pub const CMD_SHIFT_CENTER: u32 = 17;
pub const CMD_STEP_SETTINGS: u32 = 18;
pub const CMD_STEP_MENU: u32 = 19;
pub const CMD_INPUT_KEY: u32 = 20;
pub const CMD_PEAK_NEXT: u32 = 21;
pub const CMD_LOG_HIT: u32 = 22;
pub const CMD_HITS_ACT: u32 = 23;
pub const CMD_REF_CAPTURE: u32 = 24;

pub const VIEW_SPLIT: u8 = 0;
pub const VIEW_SPEC: u8 = 1;
pub const VIEW_WF: u8 = 2;
pub const VIEW_SCOPE: u8 = 3;
pub const VIEW_SETTINGS: u8 = 4;
pub const VIEW_HITS: u8 = 5;

pub const REF_OFF: u8 = 0;
pub const REF_OVERLAY: u8 = 1;
pub const REF_SUBTRACT: u8 = 2;

// Categorized Settings submenus (0 = Category Hub, 1..=4 = Submenus)
pub const CAT_HUB: u8 = 0;
pub const CAT_RADIO: u8 = 1;
pub const CAT_DISPLAY: u8 = 2;
pub const CAT_SIGNAL: u8 = 3;
pub const CAT_SCOPE: u8 = 4;

pub const DITHER_BAYER4: u8 = 0;
pub const DITHER_FRC2: u8 = 1;
pub const DITHER_FRC3: u8 = 2;
pub const DITHER_HALFTONE: u8 = 3;
pub const DITHER_CRISP: u8 = 4;

pub const STYLE_FILL: u8 = 0;
pub const STYLE_RIDGE: u8 = 1;
pub const STYLE_BARS: u8 = 2;
pub const STYLE_PHOSPHOR: u8 = 3;

pub const CUR_SDR_BW: u8 = 0;
pub const CUR_CROSSHAIR: u8 = 1;
pub const CUR_DIAMOND: u8 = 2;
pub const CUR_LINE: u8 = 3;

pub const PEAK_OFF: u8 = 0;
pub const PEAK_FAST: u8 = 1;
pub const PEAK_SLOW: u8 = 2;
pub const PEAK_MAX: u8 = 3;

pub const BASE_MENU_ITEMS: u8 = 14;

pub const MODAL_BAND: u8 = 1;
pub const MODAL_VIEW: u8 = 2;
pub const MODAL_SPAN: u8 = 3;
pub const MODAL_DITHER: u8 = 4;
pub const MODAL_STYLE: u8 = 5;
pub const MODAL_CURSOR: u8 = 6;
pub const MODAL_SPLIT: u8 = 7;
pub const MODAL_SMOOTH: u8 = 8;
pub const MODAL_PEAK: u8 = 9;
pub const MODAL_WF_SPD: u8 = 10;
pub const MODAL_LISTEN: u8 = 11;
pub const MODAL_FLOOR: u8 = 12;
pub const MODAL_RANGE: u8 = 13;
pub const MODAL_MOD: u8 = 14;
pub const MODAL_TBASE: u8 = 15;
pub const MODAL_TRIG: u8 = 16;
pub const MODAL_FOOTER: u8 = 17;
pub const MODAL_FREQ: u8 = 18;
pub const MODAL_BW: u8 = 19;
pub const MODAL_REFRESH: u8 = 20;
pub const MODAL_SWEEP_SPD: u8 = 21;
pub const MODAL_WF_GAMMA: u8 = 22;
pub const MODAL_SCOPE_GAIN: u8 = 23;
pub const MODAL_REF_MODE: u8 = 24;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;

pub const CFG_PATH: &[u8] = b"/user/spectrum.cfg";
pub const CFG_FOURCC: [u8; 4] = *b"SPC3";

pub const SPANS_HZ: [u32; 7] = [
    128_000, 320_000, 640_000, 1_280_000, 2_560_000, 5_120_000, 10_240_000,
];
pub const BW_HZ: [u32; 4] = [6_250, 12_500, 25_000, 50_000];
pub const BW_TUNE_CODE: [usize; 4] = [2, 0, 1, 3]; // Op::RfTune a1: 2=6k25, 0=12k5, 1=25k, 3=Wide
pub const SPLIT_Y_TABLE: [i16; 5] = [25, 31, 37, 43, 49];
pub const RANGE_TABLE: [u8; 5] = [32, 44, 56, 68, 80];
pub const FLOOR_VALS: [u8; 5] = [0, 35, 45, 55, 65];
pub const SLICE_TABLE: [usize; 4] = [8, 16, 32, 64];

pub const SPAN_NAMES: &[u8] =
    b"128 kHz\0320 kHz\0640 kHz\01.28 MHz\02.56 MHz\05.12 MHz\010.2 MHz\0";
pub const BW_NAMES: &[u8] = b"6.25 kHz\012.5 kHz\025 kHz\0Wide 50k\0";
pub const VIEW_NAMES: &[u8] = b"Split View\0Full Spectrum\0Full Waterfall\0Audio Scope\0";
pub const DITHER_NAMES: &[u8] =
    b"Bayer 4x4\0FRC 2-Frame\0FRC 3-Frame\0Halftone Dots\0Crisp 1-Bit\0";
pub const STYLE_NAMES: &[u8] = b"Shaded Fill\0Crisp Ridge\0Bar Graph\0Phosphor Trail\0";
pub const CURSOR_NAMES: &[u8] = b"SDR Passband\0Crosshair\0Diamond\0Vertical Line\0";
pub const SPLIT_NAMES: &[u8] = b"30% / 70%\040% / 60%\050% / 50%\060% / 40%\070% / 30%\0";
pub const SMOOTH_NAMES: &[u8] = b"Instant\0Fast\0STN Balanced\0Smooth\0Heavy\0";
pub const PEAK_NAMES: &[u8] = b"Off\0Fast Decay\0Slow Decay\0Infinite Max\0";
pub const WF_SPD_NAMES: &[u8] = b"Every Sweep\0Every 2nd\0Every 4th\0Slow (8x)\0";
pub const WF_GAMMA_NAMES: &[u8] = b"Linear\0Weak Boost\0High Contrast\0Thermal Edge\0";
pub const REFRESH_NAMES: &[u8] = b"OS Default\0Std 55 Hz\0Turbo 66 Hz\0Ultra 83 Hz\0";
pub const SWEEP_SPD_NAMES: &[u8] = b"Eco (8/tick)\0Balanced (16)\0Turbo (32)\0Ultra (64)\0";
pub const LISTEN_NAMES: &[u8] = b"Off\0Strongest Peak\0At Cursor\0";
pub const FLOOR_NAMES: &[u8] = b"Auto Track\0Manual -125\0Manual -115\0Manual -105\0Manual -95\0";
pub const RANGE_NAMES: &[u8] = b"32 dB\044 dB\056 dB\068 dB\080 dB\0";
pub const MOD_NAMES: &[u8] = b"FM\0AM\0USB\0";
pub const TBASE_NAMES: &[u8] = b"1x (8 ms)\02x (16 ms)\04x (32 ms)\0";
pub const TRIG_NAMES: &[u8] = b"Rising Edge\0Falling Edge\0Free Run\0";
pub const GAIN_NAMES: &[u8] = b"Auto AGC\01x Fixed\02x Boost\04x High\0";
pub const FOOTER_NAMES: &[u8] = b"Off\0Freq Scale\0Key Hints\0";
pub const REF_NAMES: &[u8] = b"Off\0Overlay\0Subtract\0";
pub const BAND_NAMES: &[u8] = b"\
2m Amateur\070cm Amateur\0PMR446\0FRS / GMRS\0Airband AM\0NOAA Weather\0Marine VHF\0ISM 433 MHz\0";
pub const BAND_CENTERS: [u32; 8] = [
    145_500_000,
    433_500_000,
    446_100_000,
    462_625_000,
    121_500_000,
    162_475_000,
    156_800_000,
    433_920_000,
];
pub const BAND_SPANS: [u8; 8] = [4, 5, 1, 3, 5, 1, 4, 2];
pub const BAND_MODS: [u8; 8] = [0, 0, 0, 0, 1, 0, 0, 0];

pub const BAYER4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
pub const HALFTONE4: [u8; 16] = [12, 5, 6, 13, 4, 0, 1, 7, 11, 3, 2, 8, 15, 10, 9, 14];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SpecConfig {
    pub fourcc: [u8; 4],
    pub version: u8,
    pub view_mode: u8,
    pub span_idx: u8,
    pub bw_idx: u8,      // 0=6.25k, 1=12.5k, 2=25k, 3=50k
    pub dither_mode: u8, // 0=Bayer4, 1=FRC2, 2=FRC3, 3=Halftone, 4=Crisp
    pub trace_style: u8,
    pub cursor_style: u8, // 0=SDR Passband, 1=Crosshair, 2=Diamond, 3=Line
    pub split_ratio: u8,
    pub smooth_lvl: u8,
    pub peak_mode: u8,
    pub wf_div: u8,
    pub wf_gamma: u8,    // 0=Linear, 1=Weak Boost, 2=High Contrast, 3=Thermal Edge
    pub wf_up: u8,       // 0=Scroll Down (newest top), 1=Scroll Up (newest bottom)
    pub lcd_refresh: u8, // 0=OS Default, 1=55Hz, 2=66Hz, 3=83Hz (caller-scoped!)
    pub sweep_spd: u8,   // 0=Eco 8, 1=Bal 16, 2=Turbo 32, 3=Ultra 64
    pub auto_listen: u8,
    pub mod_mode: u8,
    pub agc_on: u8, // 1=Auto AGC, 0=Fixed Gain
    pub floor_mode: u8,
    pub range_idx: u8,
    pub show_grid: u8,
    pub show_scale: u8, // 0=Off, 1=Freq Scale, 2=Key Hints
    pub scope_fft: u8,
    pub scope_tbase: u8,
    pub scope_trig: u8,
    pub scope_gain: u8, // 0=Auto, 1=1x, 2=2x, 3=4x
    pub auto_log: u8,   // 1=auto-record squelch hits into live Hits table
    pub ref_mode: u8,   // 0=Off, 1=Overlay, 2=Subtract
    pub sql_dbm: i8,
    pub crc32: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HitEntry {
    pub freq_hz: u32,
    pub peak_dbm: i16,
    pub ctcss: u16,
    pub count: u16,
    pub mod_mode: u8,
    pub bw_idx: u8,
}

#[repr(C)]
pub struct State {
    pub cfg: SpecConfig,
    pub center_hz: u32,
    pub saved_freq_hz: u32,
    pub saved_mod: u8,
    pub active_view: u8,
    pub prev_view: u8,
    pub launched_from_hook: u8,
    pub ui_anim: u8,
    pub frame: u8,
    pub tick: u8,
    pub sweep_pos: u8,
    pub sweep_cnt: u8,
    pub frozen: u8,
    pub monitoring: u8,
    pub dma_active: u8,
    pub menu_open: u8,
    pub menu_sel: u8,
    pub menu_top: u8,
    pub set_cat: u8, // 0=Hub, 1=Radio, 2=Display, 3=Signal, 4=Scope
    pub set_sel: u8,
    pub set_scroll_y: i16,
    pub set_target_y: i16,
    pub cur_bin: u8,
    pub marker_on: u8,
    pub marker_bin: u8,
    pub marker_val: u8,
    pub peak_bin: u8,
    pub peak_val: u8,
    pub peak_rank: u8,
    pub nf_val: u8,
    pub dyn_rng: u8,
    pub wf_head: u8,
    pub mon_noise: u8,
    pub mon_glitch: u8,
    pub view_wipe: u8,
    pub plugin_cnt: u8,
    pub exit_arm: u8,
    pub hit_cnt: u8,
    pub hit_sel: u8,
    pub hit_top: u8,
    pub ref_valid: u8,
    pub _pad_s: u8,
    pub spur_mask: u64,
    pub mon_ctcss: u16, // deci-Hz (e.g. 885 = 88.5 Hz)
    pub scope_vpp: u16,
    pub scope_hz: u16,
    // Q4 fixed-point animation coordinates
    pub cur_x_q4: i16,
    pub split_y_q4: i16,
    pub menu_x_q4: i16,
    pub menu_pill_q4: i16,
    pub mon_rssi: i16,
    pub plugins: [KrxHookEntry; MAX_PLUGINS],
    pub hits: [HitEntry; MAX_HITS],
    pub raw: [u8; NUM_BINS],
    pub smooth_q4: [u16; NUM_BINS],
    pub peak: [u8; NUM_BINS],
    pub ref_trace: [u8; NUM_BINS],
    pub fft_peak: [u8; 32],
    pub wf_ring: [u8; WF_ROWS * WF_ROW_BYTES],
    pub scope_buf: [i16; 96],
    pub scope_trail: [u8; 64],
}

#[inline(always)]
pub fn cat_item_count(cat: u8) -> u8 {
    match cat {
        CAT_RADIO => 8,
        CAT_DISPLAY => 10,
        CAT_SIGNAL => 10,
        CAT_SCOPE => 4,
        _ => 6,
    }
}

#[inline(always)]
pub fn span_hz(st: &State) -> u32 {
    SPANS_HZ[(st.cfg.span_idx as usize).min(SPANS_HZ.len() - 1)]
}

#[inline(always)]
pub fn bin_step_hz(st: &State) -> u32 {
    span_hz(st) >> 6
}

#[inline(always)]
pub fn start_hz(st: &State) -> u32 {
    st.center_hz.saturating_sub(span_hz(st) >> 1)
}

#[inline(always)]
pub fn bin_freq_hz(st: &State, bin: u8) -> u32 {
    start_hz(st).saturating_add((bin as u32) * bin_step_hz(st))
}

#[inline(always)]
pub fn split_target_y(st: &State) -> i16 {
    SPLIT_Y_TABLE[(st.cfg.split_ratio as usize).min(SPLIT_Y_TABLE.len() - 1)]
}

/// Compute half-width in screen pixels of the SDR passband bracket for current `bw_idx` & `span_idx`.
#[inline(never)]
pub fn bw_half_px(api: &kern_sdk::KrxApiTable, st: &State) -> usize {
    let bw = BW_HZ[(st.cfg.bw_idx as usize).min(3)];
    let span = span_hz(st).max(1);
    // full_px = (bw * 128) / span; half_px = (bw * 64) / span
    let half = api.udivmod(bw << 6, span) as usize;
    half.clamp(2, 24)
}

#[inline(always)]
pub fn val_to_dbm(v: u8) -> i16 {
    (v as i16) - 160
}

#[inline(always)]
pub fn dbm_to_val(dbm: i16) -> u8 {
    (dbm + 160).clamp(0, 160) as u8
}

/// Apply waterfall perceptual gamma curve to 0..=15 level (0 PIC relocations).
#[inline(always)]
pub fn wf_apply_gamma(lvl: u8, gamma: u8) -> u8 {
    let v = lvl.min(15) as usize;
    if gamma == 0 || gamma > 3 {
        return v as u8;
    }
    const LUT: [u8; 48] = [
        // 1: Weak Boost (lifts faint DX signals)
        0, 3, 5, 7, 8, 9, 10, 11, 12, 13, 13, 14, 14, 15, 15, 15,
        // 2: High Contrast (suppresses floor, punches peaks)
        0, 0, 0, 1, 2, 4, 6, 8, 10, 12, 13, 14, 15, 15, 15, 15,
        // 3: Thermal Edge (crisp peak core)
        0, 0, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 15, 15, 15, 15,
    ];
    LUT[((gamma as usize - 1) << 4) | v]
}

/// 5-engine perceptual dither + STN ghosting FRC threshold (`level` 0..=15).
#[inline(never)]
pub fn dither_on(level: u8, x: usize, y: usize, mode: u8, frame: u8) -> bool {
    if level == 0 {
        return false;
    }
    if level >= 15 {
        return true;
    }
    match mode {
        DITHER_CRISP => level >= 7,
        DITHER_HALFTONE => level > HALFTONE4[((y & 3) << 2) | (x & 3)],
        DITHER_FRC2 => {
            let p = (frame & 1) as usize;
            let tx = (x + (p << 1)) & 3;
            let ty = (y + p) & 3;
            level > BAYER4[(ty << 2) | tx]
        }
        DITHER_FRC3 => {
            // 3-phase spatio-temporal FRC tuned for 83 Hz Ultra refresh on ST7565 STN glass:
            // divisionless mod-3 phase rotation blends 6+ smooth shades via crystal persistence.
            let mut p = (frame & 15) as usize;
            while p >= 3 {
                p -= 3;
            }
            let tx = (x + p) & 3;
            let ty = (y + ((p << 1) & 3)) & 3;
            level > BAYER4[(ty << 2) | tx]
        }
        _ => level > BAYER4[((y & 3) << 2) | (x & 3)],
    }
}

#[inline(always)]
pub unsafe fn fb_set(fb: *mut u8, x: usize, y: usize) {
    if x < 128 && y < 64 {
        let p = unsafe { fb.add(((y >> 3) << 7) + x) };
        unsafe { *p |= 1u8 << (y & 7) };
    }
}

#[inline(always)]
pub unsafe fn fb_xor(fb: *mut u8, x: usize, y: usize) {
    if x < 128 && y < 64 {
        let p = unsafe { fb.add(((y >> 3) << 7) + x) };
        unsafe { *p ^= 1u8 << (y & 7) };
    }
}

#[inline(always)]
pub fn wf_get_nibble(st: &State, row: usize, bin: usize) -> u8 {
    let r = if row >= WF_ROWS { row - WF_ROWS } else { row };
    let byte = st.wf_ring[r * WF_ROW_BYTES + (bin >> 1)];
    if (bin & 1) == 0 {
        byte & 0x0F
    } else {
        byte >> 4
    }
}

#[inline(always)]
pub fn wf_set_nibble(st: &mut State, row: usize, bin: usize, lvl: u8) {
    let r = if row >= WF_ROWS { row - WF_ROWS } else { row };
    let idx = r * WF_ROW_BYTES + (bin >> 1);
    let v = lvl & 0x0F;
    if (bin & 1) == 0 {
        st.wf_ring[idx] = (st.wf_ring[idx] & 0xF0) | v;
    } else {
        st.wf_ring[idx] = (st.wf_ring[idx] & 0x0F) | (v << 4);
    }
}

#[inline(never)]
pub fn ease_q4(cur: i16, tgt: i16, anim: u8) -> i16 {
    if anim == 0 || cur == tgt {
        return tgt;
    }
    let diff = tgt - cur;
    let shift = if anim == 1 { 1 } else { 2 };
    let mut step = diff >> shift;
    if step == 0 {
        step = if diff > 0 { 2 } else { -2 };
    }
    if diff.abs() <= step.abs() {
        tgt
    } else {
        cur + step
    }
}

#[inline(always)]
pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let cap = dst.len().saturating_sub(off);
    let n = src.len().min(cap);
    let mut i = 0;
    while i < n {
        unsafe { *dst.as_mut_ptr().add(off + i) = *src.as_ptr().add(i) };
        i += 1;
    }
    off + n
}

#[inline(always)]
pub fn cstr(buf: &[u8]) -> &[u8] {
    let mut n = 0;
    while n < buf.len() && unsafe { *buf.as_ptr().add(n) } != 0 {
        n += 1;
    }
    unsafe { core::slice::from_raw_parts(buf.as_ptr(), n) }
}

#[inline(never)]
pub fn push_i16(dst: &mut [u8], mut off: usize, mut v: i16) -> usize {
    if v < 0 && off < dst.len() {
        dst[off] = b'-';
        off += 1;
        v = -v;
    }
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    let mut u = v as u16;
    loop {
        let (q, r) = kern_sdk::div_rem_10_u16(u);
        tmp[n] = b'0' + r;
        n += 1;
        u = q;
        if u == 0 {
            break;
        }
    }
    while n > 0 && off < dst.len() {
        n -= 1;
        dst[off] = tmp[n];
        off += 1;
    }
    off
}

#[inline(never)]
pub fn fmt_freq_mhz(api: &kern_sdk::KrxApiTable, hz: u32, dst: &mut [u8]) -> usize {
    let mut rem = 0u32;
    let mhz = api.udivmod_rem(hz, 1_000_000, &mut rem);
    let khz = api.udivmod(rem, 1_000);
    let mut p = push_i16(dst, 0, mhz as i16);
    if p < dst.len() {
        dst[p] = b'.';
        p += 1;
    }
    let (h, r1) = kern_sdk::div_rem_10_u16(khz as u16);
    let (h2, r2) = kern_sdk::div_rem_10_u16(h);
    if p + 3 <= dst.len() {
        dst[p] = b'0' + (h2 as u8);
        dst[p + 1] = b'0' + r2;
        dst[p + 2] = b'0' + r1;
        p += 3;
    }
    p
}
