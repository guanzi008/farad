//! Shared `#[repr(C, align(4))]` State, Constants & Zero-Relocation Helpers for `settings.pkg`.
//!
//! Permanently resident in Zone B `[0..<=2048)` alongside `main.rs`, leaving `4,096 B`
//! (`2 × 2,048 B` ways) for `.data.ramfunc` 12-cycle `P1 v2` domain block caching.
#![allow(dead_code)]

use kern_sdk::{
    COLOR_CLEAR, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE,
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxStatusBar, KrxWidget, Op, SEC_FLAG_AVAILABLE,
    div_rem_10_u16, hash_app_action, prop, sub,
};

// ── P1 v2 Demand-Paged 2 KiB Domain Blocks (0-based `SEC_BLOCK_MAP` indices) ─
pub const PAGE_CAT_RENDER: u8 = 0;
pub const PAGE_CHOICES: u8 = 1;
pub const PAGE_CAT_OPS: u8 = 2;
pub const PAGE_SC_RENDER: u8 = 3;
pub const PAGE_SC_OPS: u8 = 4;
pub const PAGE_BANDPLANS: u8 = 5;
pub const PAGE_BOOT: u8 = 6;
pub const PAGE_ASSETS: u8 = 7;
pub const PAGE_DEVICE: u8 = 8;
pub const PAGE_SYSTEM: u8 = 9;
pub const PAGE_SUB_RENDER: u8 = 10;
pub const PAGE_HOOKS: u8 = 11;
pub const PAGE_RGB: u8 = 12;
pub const PAGE_EQ: u8 = 13;

// ── Views ────────────────────────────────────────────────────────────────────
pub const VIEW_HOME: u8 = 0;
pub const VIEW_CATEGORY: u8 = 1;
pub const VIEW_SUBMENU: u8 = 2;
pub const VIEW_SHORTCUTS: u8 = 3;
pub const VIEW_BANDPLANS: u8 = 4;
pub const VIEW_SC_PICK: u8 = 5;
pub const VIEW_RGB: u8 = 6;
pub const VIEW_RGB_CUSTOM: u8 = 7;
pub const VIEW_EQ: u8 = 8;
pub const VIEW_EQ_CUSTOM: u8 = 9;

// ── Categories & Submenus ────────────────────────────────────────────────────
pub const CAT_COUNT: u8 = 13;
pub const CAT_BATTERY: u8 = 3;
pub const CAT_STORAGE: u8 = 4;
pub const CAT_LANGUAGE: u8 = 7;
pub const CAT_CALIB: u8 = 8;
pub const CAT_SYSTEM: u8 = 9;
pub const CAT_SECURITY: u8 = 10;
pub const CAT_INFO: u8 = 11;
/// Virtual sub-category for `settings.usb` modules (entered from `System -> USB`).
pub const CAT_USB: u8 = 12;
/// Virtual hook index for `settings.time` (`System -> Date & Time`).
pub const CAT_TIME: u8 = 13;
/// Virtual sub-category for `settings.bluetooth` modules (entered from `System -> Bluetooth`).
pub const CAT_BT: u8 = 14;
/// Top-level hook-driven category for `settings.radio` (`vfo.pkg` + deep VFO plugins).
pub const CAT_RADIO: u8 = 15;
/// Top-level categories that directly invoke a registered `scope::HOOK` module.
pub const DIRECT_HOOK_CATS: u16 = (1 << CAT_BATTERY)
    | (1 << CAT_STORAGE)
    | (1 << CAT_CALIB)
    | (1 << CAT_SECURITY)
    | (1 << CAT_INFO);

pub const CAT_NAMES: &[u8] =
    b"Display\0Audio\0Buttons\0Battery\0Storage\0Device\0Apps\0Language\0Calibration\0System\0Security\0Information\0USB\0\0Bluetooth\0Radio\0";
pub const CAT_SLICES: [(u8, u8); 12] = [
    (0, 6),  // Display
    (6, 11), // Audio (Volume, Mic, Equalizer, AF Filter, Compander, STE, Key Tones, Beep Vol, Alert, Roger, Chime)
    (17, 7), // Buttons (Shortcuts, Auto Lock, PTT Mode, Nav Layout, F-Key Drawer, Sticky F-Key, Hold & Repeat)
    (0, 0),  // Battery     (direct hook "settings.battery" -> power.mod)
    (0, 0),  // Storage     (direct hook "settings.storage" -> storage.mod)
    (24, 5), // Device
    (29, 5), // Apps        (dynamic "Packages" FIRST + Home Style, Startup App, Key Badges, App Titles, Runtime)
    (0, 0),  // Language    (direct sheet)
    (0, 0),  // Calibration (direct hook "settings.calibration" -> calib.mod)
    (34, 8), // System      (Date & Time, USB, Bluetooth, CPU Clock, UART Baud, TX Lock, Reset, Restart + "settings.system" hooks)
    (42, 5), // Security
    (0, 0),  // Information (direct hook "settings.info" -> sysinfo.pkg, ALWAYS LAST)
];
pub const SUB_SLICES: [(u8, u8); 5] = [
    (0, 3),  // Boot Splash
    (3, 5),  // Display Effects (+ Backlight Color RGB, Animations speed picker)
    (0, 0),  // (unused — Equalizer uses dedicated PAGE_EQ)
    (8, 3),  // Hold & Repeat (Hold Delay, Repeat Rate, Fast Scroll)
    (11, 6), // Apps Runtime (Pager, Swap, Cache, Crash Limit, Daemon/Hook Cap)
];
pub const SUB_TITLES: &[u8] =
    b"Boot Splash\0Display Effects\0Equalizer\0Hold & Repeat\0Runtime\0";

// ── Action IDs ───────────────────────────────────────────────────────────────
pub const ACT_INSTALLED_APPS: u8 = 1;
pub const ACT_SHORTCUTS: u8 = 2;
pub const ACT_BANDPLANS: u8 = 3;
pub const ACT_SYS_INFO: u8 = 4;
pub const ACT_SUB_SPLASH: u8 = 5;
pub const ACT_SUB_DISP_TWEAKS: u8 = 6;
pub const ACT_SUB_AUDIO_TWEAKS: u8 = 7;
pub const ACT_SUB_BTN_TWEAKS: u8 = 8;
pub const ACT_SUB_RUNTIME: u8 = 9;
pub const ACT_SYS_TIME: u8 = 10;
pub const ACT_SYS_USB: u8 = 11;

pub const ACT_RESET_SETTINGS: u8 = 12;
pub const ACT_REBOOT_RADIO: u8 = 13;
pub const ACT_ASSET_SPLASH: u8 = 14;
pub const ACT_ASSET_ROGER: u8 = 15;
pub const ACT_ASSET_JINGLE: u8 = 16;
pub const ACT_DEV_MODEL: u8 = 18;
pub const ACT_DEV_OWNER: u8 = 19;
pub const ACT_DEV_TAG: u8 = 20;
pub const ACT_DEV_RADIO_ID: u8 = 21;
pub const ACT_SEC_PASSCODE: u8 = 22;
pub const ACT_SEC_EXPOSE: u8 = 23;
pub const ACT_SEC_STEALTH: u8 = 24;
pub const ACT_SEC_DIGITS: u8 = 25;
pub const ACT_SEC_MAX_TRIES: u8 = 26;
pub const ACT_SYS_STORAGE: u8 = 27;
pub const ACT_SYS_CALIB: u8 = 28;
pub const ACT_SYS_DFU: u8 = 29;
pub const ACT_AUDIO_VOICE_PROMPT: u8 = 30;
pub const ACT_RGB_COLOR: u8 = 31;
pub const ACT_SYS_BT: u8 = 32;
pub const ACT_EQ_CUSTOM: u8 = 33;

// ── Item Kinds & Choice Table IDs ────────────────────────────────────────────
pub const KIND_TOGGLE: u8 = 0;
pub const KIND_NUM: u8 = 1;
pub const KIND_CHOICE: u8 = 2;
pub const KIND_ACTION: u8 = 3;
pub const KIND_HOOK: u8 = 4;

/// Viewport-sized sliding hook window (NOT a maximum — categories stream unbounded hooks!).
pub const HOOK_WIN: usize = 4;

pub const CH_BL_TIME: u8 = 0;
pub const CH_SHADING: u8 = 1;
pub const CH_REFRESH: u8 = 2;
pub const CH_KEY_BEEP: u8 = 3;
pub const CH_AUDIO_PROF: u8 = 4;
pub const CH_PTT_MODE: u8 = 5;
pub const CH_AUTO_LOCK: u8 = 6;
pub const CH_F_TIMEOUT: u8 = 7;
pub const CH_LAUNCHER: u8 = 8;
pub const CH_STARTUP: u8 = 9;
pub const CH_PAGER: u8 = 10;
pub const CH_SWAP: u8 = 11;
pub const CH_CPU_CLK: u8 = 12;
pub const CH_UART_BAUD: u8 = 13;
pub const CH_SPLASH_ANIM: u8 = 14;
pub const CH_SPLASH_DUR: u8 = 15;
pub const CH_HOLD_DELAY: u8 = 16;
pub const CH_REPEAT: u8 = 17;
pub const CH_NAV_LAYOUT: u8 = 18;
pub const CH_BL_COLOR: u8 = 19;
pub const CH_COMPANDER: u8 = 20;
pub const CH_AF_FILTER: u8 = 21;
pub const CH_SQL_TAIL: u8 = 22;
pub const CH_ANIMATION: u8 = 23;

// ── Page Command Opcodes ─────────────────────────────────────────────────────
// Page 0: Category Render & Selected Item Metadata Lookup
/// `PAGE_HOOKS`: gradual per-tick hook discovery step for `cat_idx` (returns 1 when rows changed).
pub const CMD_HOOK_SCAN: u8 = 5;
pub const CMD_CAT_RENDER: u8 = 0;
pub const CMD_CAT_LOAD_SEL: u8 = 1;

// Page 1: Choice Table Hydrator & OptionSheet Opener
pub const CMD_CH_HYDRATE: u8 = 0;
pub const CMD_CH_OPEN: u8 = 1;
pub const CMD_CH_APPLY: u8 = 2;

// Page 2: Navigation Controller (Confirm / Back / Modal / Adjust)
pub const CMD_OPS_CONFIRM: u8 = 0;
pub const CMD_OPS_BACK: u8 = 1;
pub const CMD_OPS_MODAL: u8 = 2;
pub const CMD_OPS_ADJUST: u8 = 3;

// Page 3: Package Scanner & List Renderer
pub const CMD_PKG_SCAN: u8 = 0;
pub const CMD_PKG_RENDER_LIST: u8 = 1;

// Page 4: Package Detail Loader & Launch/Remove Ops
pub const CMD_PKG_LOAD_DETAIL: u8 = 0;
pub const CMD_PKG_LAUNCH: u8 = 1;
pub const CMD_PKG_REQ_DEL: u8 = 2;
pub const CMD_PKG_DO_DEL: u8 = 3;
pub const CMD_PKG_LAUNCH_MOD: u8 = 4;

// Page 5: Package Detail Renderer
pub const CMD_PKG_RENDER_DETAIL: u8 = 0;

// Page 6/7: Shortcuts Render & Ops
pub const CMD_SC_RENDER: u8 = 0;
pub const CMD_SC_LOAD: u8 = 0;
pub const CMD_SC_OPEN: u8 = 1;
pub const CMD_SC_APPLY_PICK: u8 = 2;
pub const CMD_SC_TOGGLE_DRAWER: u8 = 3;
pub const CMD_SC_PICK_RENDER: u8 = 4;

// Page 8: Bandplans
pub const CMD_BP_LOAD: u8 = 0;
pub const CMD_BP_RENDER: u8 = 1;
pub const CMD_BP_TOGGLE: u8 = 2;

// Page 9: Boot Hydration
pub const CMD_ASSETS_BOOT: u8 = 0;

// Page 10: Language & Media Asset Pickers
pub const CMD_ASSET_OPEN: u8 = 0;
pub const CMD_ASSET_APPLY: u8 = 1;

// Page 8: Device Identity, Battery Thresholds & Audio Voice Prompt
pub const CMD_DEV_MODEL_SHEET: u8 = 0;
pub const CMD_DEV_TEXT_PROMPT: u8 = 1;
pub const CMD_DEV_MODEL_PICK: u8 = 2;
pub const CMD_DEV_TEXT_APPLY: u8 = 3;
pub const CMD_DEV_VOICE_PROMPT_TOGGLE: u8 = 4;

// Page 12: Live Telemetry (Battery Info + System Info)
pub const CMD_INFO_BATT: u8 = 0;
pub const CMD_INFO_SYS: u8 = 1;

// Page 13: System Ops & Security Enclave
pub const CMD_SYS_LAUNCH_MOD: u8 = 0;
pub const CMD_SYS_REQ_RESET: u8 = 1;
pub const CMD_SYS_DO_RESET: u8 = 2;
pub const CMD_SYS_REQ_REBOOT: u8 = 3;
pub const CMD_SYS_SEC_OPEN: u8 = 4;
pub const CMD_SYS_SEC_ACTION: u8 = 5;
pub const CMD_SYS_SEC_TOGGLE: u8 = 6;
pub const CMD_SYS_SEC_TRIES_OPEN: u8 = 7;
pub const CMD_SYS_SEC_TRIES_PICK: u8 = 8;
pub const CMD_SYS_SEC_PIN_MODAL: u8 = 9;

// Page 12: RGB Backlight Presets & Custom Mixer
pub const CMD_RGB_OPEN: u8 = 0;
pub const CMD_RGB_RENDER: u8 = 1;
pub const CMD_RGB_RENDER_CUSTOM: u8 = 2;
pub const CMD_RGB_PREVIEW: u8 = 3;
pub const CMD_RGB_CONFIRM: u8 = 4;
pub const CMD_RGB_ADJUST: u8 = 5;
pub const CMD_RGB_BACK: u8 = 6;

// Page 13: Equalizer Presets & 4-Band Custom Graphic EQ (mirrors CMD_RGB_* IDs)
pub const CMD_EQ_OPEN: u8 = CMD_RGB_OPEN;
pub const CMD_EQ_RENDER: u8 = CMD_RGB_RENDER;
pub const CMD_EQ_RENDER_CUSTOM: u8 = CMD_RGB_RENDER_CUSTOM;
pub const CMD_EQ_PREVIEW: u8 = CMD_RGB_PREVIEW;
pub const CMD_EQ_CONFIRM: u8 = CMD_RGB_CONFIRM;
pub const CMD_EQ_BACK: u8 = CMD_RGB_BACK;

// ── Modal Tags ───────────────────────────────────────────────────────────────
pub const MODAL_CHOICE: u8 = 30;
pub const MODAL_ASSET_PICK: u8 = 31;
pub const MODAL_LANG_PICK: u8 = 32;
pub const MODAL_MODEL_PICK: u8 = 33;
pub const MODAL_SHORTCUT_PICK: u8 = 34;
pub const MODAL_SEC_TRIES: u8 = 35;
pub const MODAL_SEC_ACTION: u8 = 36;
pub const MODAL_SHORTCUT_SCOPE: u8 = 37;
pub const MODAL_TEXT_OWNER: u8 = 38;
pub const MODAL_TEXT_TAG: u8 = 39;
pub const MODAL_TEXT_RADIO_ID: u8 = 40;
pub const MODAL_TEXT_MODEL: u8 = 41;
pub const MODAL_DELETE_APP: u8 = 42;
pub const MODAL_RESET_SETTINGS: u8 = 43;
pub const MODAL_REBOOT_RADIO: u8 = 44;
pub const MODAL_SEC_VERIFY: u8 = 45;
pub const MODAL_SEC_NEW_PIN: u8 = 46;
pub const MODAL_SEC_CONFIRM_PIN: u8 = 47;

pub const ASSET_SPLASH: u8 = 0;
pub const ASSET_ROGER: u8 = 1;
pub const ASSET_JINGLE: u8 = 2;
pub const ASSET_LANG: u8 = 3;

pub const VISIBLE_ROWS: u8 = 4;
pub const ROW_START_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;
pub const FLAG_SHORTCUT: u8 = 1 << 7;

pub const MAX_BP: usize = 8;

pub const MAX_SC_APPS: usize = 16;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ShortcutCache {
    pub keys_cfg: [u8; 64],
    pub app_hashes: [u16; MAX_SC_APPS],
    pub app_names: [[u8; 11]; MAX_SC_APPS],
    pub app_icons: [u8; MAX_SC_APPS],
    pub app_is_action: u16,
    pub app_n: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BandplanCache {
    pub names: [[u8; 8]; MAX_BP],
    pub tx_mask: u8,
}

#[repr(C, align(4))]
#[derive(Clone, Copy)]
pub union ViewCache {
    pub sc: ShortcutCache,
    pub bp: BandplanCache,
    pub raw: [u8; 292],
}

/// Resident shared state (`~644 B`, 4-byte aligned, permanently live in Zone B root).
#[repr(C, align(4))]
pub struct SharedState {
    pub sec_status: u32,
    pub cur_y: i16,
    pub target_y: i16,
    pub anim_tick: u16,
    pub repeat_ms: u16,
    pub view: u8,
    pub cat_idx: u8,
    pub slice_start: u8,
    pub slice_count: u8,
    pub sel: u8,
    pub top_row: u8,
    pub saved_home_sel: u8,
    pub saved_home_top: u8,
    pub saved_cat_sel: u8,
    pub saved_cat_top: u8,
    pub editing: u8,
    pub sel_kind: u8,
    pub sel_prop: u8,
    pub sel_meta: u8,
    pub sel_lo: u8,
    pub sel_hi: u8,
    pub sel_step: u8,
    pub choice_prop: u8,
    pub choice_meta: u8,
    pub sheet_tlen: u8,
    pub dirty: u8,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub tick_ctr: u8,
    pub slide_x: i8,
    pub dev_model_idx: u8,
    pub asset_domain: u8,
    pub asset_count: u8,
    pub sc_scope: u8,
    pub sc_slot: u8,
    pub sc_target_count: u8,
    pub bp_count: u8,
    pub bp_sel: u8,
    pub modal_tag: u8,
    pub modal_res: u8,
    pub arg0: u8,
    pub pin_len: u8,
    pub hook_count: u8,
    pub hook_win_base: u8,
    pub hook_win_cat: u8,
    /// Gradual hook scan cursor (`/apps` dir offset) and the category it belongs to (`0xFF` = idle).
    pub hook_scan_off: u8,
    pub hook_scan_cat: u8,
    /// `[0]=Splash, [1]=Roger, [2]=Jingle, [3]=Lang, [4]=Model, [5]=Owner, [6]=Tag, [7]=RadioID`
    pub str_fields: [[u8; 12]; 8],
    pub sheet_title: [u8; 16],
    pub sheet_buf: [u8; 120],
    pub fmt_buf: [u8; 20],
    pub cache: ViewCache,
    pub hook_win: [kern_sdk::KrxHookEntry; HOOK_WIN],
}

impl SharedState {
    pub const fn new() -> Self {
        Self {
            sec_status: 0,
            cur_y: 0,
            target_y: 0,
            anim_tick: 0,
            repeat_ms: 0,
            view: VIEW_HOME,
            cat_idx: 0,
            slice_start: 0,
            slice_count: 0,
            sel: 0,
            top_row: 0,
            saved_home_sel: 0,
            saved_home_top: 0,
            saved_cat_sel: 0,
            saved_cat_top: 0,
            editing: 0,
            sel_kind: 0,
            sel_prop: 0,
            sel_meta: 0,
            sel_lo: 0,
            sel_hi: 0,
            sel_step: 1,
            choice_prop: 0,
            choice_meta: 0,
            sheet_tlen: 0,
            dirty: 0,
            held_key: 0,
            repeat_steps: 0,
            tick_ctr: 0,
            slide_x: 0,
            dev_model_idx: 0,
            asset_domain: 0,
            asset_count: 0,
            sc_scope: 0,
            sc_slot: 0,
            sc_target_count: 0,
            bp_count: 0,
            bp_sel: 0,
            modal_tag: 0,
            modal_res: 0,
            arg0: 0,
            pin_len: 0,
            hook_count: 0,
            hook_win_base: 0,
            hook_win_cat: 0xFF,
            hook_scan_off: 0,
            hook_scan_cat: 0xFF,
            str_fields: [[0; 12]; 8],
            sheet_title: [0; 16],
            sheet_buf: [0; 120],
            fmt_buf: [0; 20],
            cache: ViewCache { raw: [0; 292] },
            hook_win: [kern_sdk::KrxHookEntry::empty(); HOOK_WIN],
        }
    }

    #[inline(always)]
    pub fn visible_cats(&self) -> u8 {
        if (self.sec_status & SEC_FLAG_AVAILABLE) != 0 {
            CAT_COUNT
        } else {
            CAT_COUNT - 1
        }
    }

    #[inline(always)]
    pub fn home_cat_id(&self, row: u8) -> u8 {
        if row == 0 {
            return CAT_RADIO;
        }
        let r = row - 1;
        if (self.sec_status & SEC_FLAG_AVAILABLE) == 0 && r >= CAT_SECURITY {
            r + 1
        } else {
            r
        }
    }

    #[inline(always)]
    pub fn is_k1(&self) -> bool {
        if self.dev_model_idx == 0 || self.dev_model_idx == 3 {
            true
        } else if self.dev_model_idx == 1 {
            false
        } else {
            let m = &self.str_fields[4];
            (m[0] == b'U' && m[1] == b'V' && m[2] == b'-' && m[3] == b'K' && m[4] == b'1')
                || ((m[0] | 32) == b'k' && m[1] == b'1')
        }
    }

    #[inline(always)]
    pub fn sc(&self) -> &ShortcutCache {
        unsafe { &self.cache.sc }
    }
    #[inline(always)]
    pub fn sc_mut(&mut self) -> &mut ShortcutCache {
        unsafe { &mut self.cache.sc }
    }
    #[inline(always)]
    pub fn bp(&self) -> &BandplanCache {
        unsafe { &self.cache.bp }
    }
    #[inline(always)]
    pub fn bp_mut(&mut self) -> &mut BandplanCache {
        unsafe { &mut self.cache.bp }
    }
    #[inline(always)]
    pub fn raw_mut(&mut self) -> &mut [u8; 292] {
        unsafe { &mut self.cache.raw }
    }
}

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
pub fn byte_at(s: &[u8], i: usize) -> u8 {
    if i < s.len() { unsafe { *s.get_unchecked(i) } } else { 0 }
}

#[inline(always)]
pub fn set_byte(s: &mut [u8], i: usize, v: u8) {
    if i < s.len() {
        unsafe { *s.get_unchecked_mut(i) = v };
    }
}

#[inline(always)]
pub fn subslice(s: &[u8], start: usize, end: usize) -> &[u8] {
    let a = start.min(s.len());
    let b = end.min(s.len()).max(a);
    unsafe { core::slice::from_raw_parts(s.as_ptr().add(a), b - a) }
}

#[inline(always)]
pub fn subslice_mut(s: &mut [u8], start: usize, end: usize) -> &mut [u8] {
    let a = start.min(s.len());
    let b = end.min(s.len()).max(a);
    unsafe { core::slice::from_raw_parts_mut(s.as_mut_ptr().add(a), b - a) }
}

#[inline(never)]
pub fn fill_bytes(dst: &mut [u8], val: u8) {
    let p = dst.as_mut_ptr();
    let mut i = 0usize;
    while i < dst.len() {
        unsafe { core::ptr::write_volatile(p.add(i), val) };
        i += 1;
    }
}

#[inline(never)]
pub fn copy_bytes(dst: &mut [u8], start: usize, src: &[u8]) -> usize {
    let cap = dst.len().saturating_sub(start);
    let n = src.len().min(cap);
    let dp = dst.as_mut_ptr();
    let sp = src.as_ptr();
    let mut i = 0usize;
    while i < n {
        unsafe { core::ptr::write_volatile(dp.add(start + i), *sp.add(i)) };
        i += 1;
    }
    start + n
}

#[inline(never)]
pub fn copy_trimmed(dst: &mut [u8], src: &[u8]) {
    fill_bytes(dst, 0);
    let mut end = src.len();
    while end > 0 {
        let b = byte_at(src, end - 1);
        if b == 0 || b == b' ' { end -= 1; } else { break; }
    }
    let _ = copy_bytes(dst, 0, subslice(src, 0, end));
}

#[inline(never)]
pub fn cstr_slice(s: &[u8]) -> &[u8] {
    let mut i = 0usize;
    while i < s.len() && byte_at(s, i) != 0 {
        i += 1;
    }
    subslice(s, 0, i)
}

#[inline(always)]
pub fn rd16(s: &[u8], o: usize) -> u16 {
    (byte_at(s, o) as u16) | ((byte_at(s, o + 1) as u16) << 8)
}

#[inline(never)]
pub fn strip_apps_prefix(name: &[u8]) -> &[u8] {
    if name.len() > 6
        && byte_at(name, 0) == b'/'
        && byte_at(name, 1) == b'a'
        && byte_at(name, 5) == b'/'
    {
        subslice(name, 6, name.len())
    } else {
        name
    }
}

#[inline(never)]
pub fn ends_with_ci(s: &[u8], suf: &[u8]) -> bool {
    if s.len() < suf.len() {
        return false;
    }
    let off = s.len() - suf.len();
    let mut i = 0usize;
    while i < suf.len() {
        if (byte_at(s, off + i) | 32) != (byte_at(suf, i) | 32) {
            return false;
        }
        i += 1;
    }
    true
}

#[inline(never)]
pub fn is_mod_name(s: &[u8]) -> bool {
    ends_with_ci(s, b".mod")
}

#[inline(never)]
pub fn is_anim_splash_ext(name: &[u8]) -> bool {
    let n = name.len();
    if n >= 5 && byte_at(name, n - 4) == b'.' {
        let ext = (((byte_at(name, n - 3) | 32) as u32) << 16)
            | (((byte_at(name, n - 2) | 32) as u32) << 8)
            | ((byte_at(name, n - 1) | 32) as u32);
        return ext == 0x676966 || ext == 0x616E6D; // .gif, .anm
    }
    false
}

pub fn asset_matches(domain: u8, name: &[u8]) -> bool {
    let n = name.len();
    if n < 5 || byte_at(name, n - 4) != b'.' {
        return false;
    }
    let ext = (((byte_at(name, n - 3) | 32) as u32) << 16)
        | (((byte_at(name, n - 2) | 32) as u32) << 8)
        | ((byte_at(name, n - 1) | 32) as u32);
    if domain == ASSET_SPLASH {
        matches!(ext, 0x726C65 | 0x696D67 | 0x676966 | 0x616E6D)
    } else if domain != ASSET_LANG {
        ext == 0x746F6E
    } else {
        if ext != 0x6C6E67 {
            return false;
        }
        let mut i = 0usize;
        while i < n {
            if byte_at(name, i) == b'_' {
                return false;
            }
            i += 1;
        }
        true
    }
}

#[inline(never)]
pub fn format_pretty_asset(path: &[u8], out: &mut [u8]) -> usize {
    let mut start = 0usize;
    let mut i = 0usize;
    while i < path.len() {
        if byte_at(path, i) == b'/' { start = i + 1; }
        i += 1;
    }
    let mut end = path.len();
    i = start;
    while i < path.len() {
        if byte_at(path, i) == b'.' { end = i; }
        i += 1;
    }
    let mut p = start;
    while p < end && byte_at(path, p) >= b'0' && byte_at(path, p) <= b'9' {
        p += 1;
    }
    if p > start && p < end && byte_at(path, p) == b'_' {
        start = p + 1;
    }
    let mut w = 0usize;
    let mut cap_next = true;
    i = start;
    while i < end && w < out.len() {
        let mut ch = byte_at(path, i);
        if ch == b'_' || ch == b'-' {
            ch = b' ';
            cap_next = true;
        } else if cap_next {
            if ch >= b'a' && ch <= b'z' { ch -= 32; }
            cap_next = false;
        }
        set_byte(out, w, ch);
        w += 1;
        i += 1;
    }
    w
}

pub const fn fnv1a_32_const(bytes: &[u8]) -> u32 {
    let mut h = 0x811C_9DC5u32;
    let mut i = 0usize;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

const LANG_ASCII_HASH: u32 = fnv1a_32_const(b"__LANG_ASCII__");

#[inline(never)]
pub fn read_lng_ascii_name(
    api: &KrxApiTable,
    path: &[u8],
    hdr16: &mut [u8; 16],
    out: &mut [u8],
) -> usize {
    if api.read_file_at(path, 0, hdr16) < 12 {
        return 0;
    }
    if byte_at(hdr16, 0) != b'L' || byte_at(hdr16, 1) != b'N' || byte_at(hdr16, 2) != b'G' {
        return 0;
    }
    let count = rd16(hdr16, 4) as u32;
    let str_base = (12 + count * 8) as u32;
    let mut lo = 0u32;
    let mut hi = count;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if api.read_file_at(path, 12 + mid * 8, subslice_mut(hdr16, 0, 8)) < 8 {
            return 0;
        }
        let h = u32::from_le_bytes([
            byte_at(hdr16, 0), byte_at(hdr16, 1), byte_at(hdr16, 2), byte_at(hdr16, 3),
        ]);
        if h == LANG_ASCII_HASH {
            let soff = rd16(hdr16, 4) as u32;
            let slen = (rd16(hdr16, 6) as usize).min(out.len());
            return api.read_file_at(path, str_base + soff, subslice_mut(out, 0, slen));
        } else if h < LANG_ASCII_HASH {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    0
}

#[inline(always)]
pub fn hash_app_path(path: &[u8]) -> u16 {
    hash_app_action(path, 0)
}

#[inline(never)]
pub fn get_slot_action_override(keys_cfg: &[u8; 64], slot: u8, scope: u8) -> (u16, bool) {
    if scope != 0 {
        let mut i = 0usize;
        while i < 3 {
            let o = 48 + i * 4;
            if byte_at(keys_cfg, o) == slot && byte_at(keys_cfg, o + 1) == scope {
                return (rd16(keys_cfg, o + 2), true);
            }
            i += 1;
        }
    }
    let o = 10 + (slot as usize) * 2;
    (rd16(keys_cfg, o), false)
}

#[inline(never)]
pub fn format_u32_into(api: &KrxApiTable, mut v: u32, dst: &mut [u8]) -> usize {
    if dst.is_empty() { return 0; }
    if v == 0 {
        set_byte(dst, 0, b'0');
        return 1;
    }
    let mut tmp = [0u8; 10];
    let mut n = 0usize;
    while v > 0 && n < 10 {
        let mut rem = 0u32;
        v = api.udivmod_rem(v, 10, &mut rem);
        set_byte(&mut tmp, n, b'0' + (rem as u8));
        n += 1;
    }
    let out_n = n.min(dst.len());
    let mut i = 0usize;
    while i < out_n {
        set_byte(dst, i, byte_at(&tmp, n - 1 - i));
        i += 1;
    }
    out_n
}

#[inline(never)]
pub fn push_u16_dec(buf: &mut [u8], mut pos: usize, mut val: u16, dec: u8) -> usize {
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    while n < 6 {
        let (q, r) = div_rem_10_u16(val);
        set_byte(&mut tmp, n, b'0' + r);
        n += 1;
        val = q;
        if val == 0 && n > (dec as usize) { break; }
    }
    while n > 0 && pos < buf.len() {
        if dec > 0 && n == (dec as usize) {
            set_byte(buf, pos, b'.');
            pos += 1;
        }
        n -= 1;
        set_byte(buf, pos, byte_at(&tmp, n));
        pos += 1;
    }
    pos
}

#[inline(never)]
pub fn scroll_adjust(st: &mut SharedState, sel: u8, total: u8, animate: bool) {
    let mut top = st.top_row;
    if sel < top {
        top = sel;
    } else if sel >= top + VISIBLE_ROWS {
        top = sel - (VISIBLE_ROWS - 1);
    }
    st.top_row = top.min(total.saturating_sub(VISIBLE_ROWS));
    let y = (st.top_row as i16) * ROW_STEP_Y;
    st.target_y = y;
    if !animate {
        st.cur_y = y;
    }
}

#[inline(never)]
pub fn draw_row(
    api: &KrxApiTable,
    y: i16,
    label: &[u8],
    value: &[u8],
    icon_flags: u16,
    anim_tick: u16,
) {
    if y <= -ROW_STEP_Y || y >= 64 {
        return;
    }
    let desc = KrxWidget {
        p0: label.as_ptr(),
        p1: value.as_ptr(),
        x: 2,
        y,
        len0: label.len() as u16,
        len1: value.len() as u16,
        extra: anim_tick,
        w: 120,
        h: 13,
        a: (icon_flags >> 8) as u8,
        b: icon_flags as u8,
        _pad: [0; 2],
    };
    let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const desc as usize, 0);
}

#[inline(never)]
pub fn finish_list_frame(api: &KrxApiTable, scroll_px: i16, total: u8) {
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    if total > VISIBLE_ROWS {
        let pos = scroll_px.max(0) as u16;
        let tot = (total as u16) * (ROW_STEP_Y as u16);
        let vis = (VISIBLE_ROWS as u16) * (ROW_STEP_Y as u16);
        api.draw_scrollbar(125, 10, 52, pos, tot, vis);
    }
}

#[inline(never)]
pub fn set_status_title(api: &KrxApiTable, st: &mut SharedState, title: &[u8]) {
    let sb = subslice_mut(&mut st.sheet_buf, 0, 64);
    fill_bytes(sb, 0);
    set_byte(sb, 0, KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE);
    let _ = copy_bytes(sb, 12, subslice(title, 0, 16));
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)); }
}

#[inline(never)]
pub fn enter_view(api: &KrxApiTable, st: &mut SharedState, view: u8, title: &[u8], slide: i8) {
    st.view = view;
    st.editing = 0;
    st.held_key = 0;
    st.slide_x = if api.prop_get(prop::UI_ANIMATIONS) != 0 { slide } else { 0 };
    set_status_title(api, st, title);
}

#[inline(never)]
pub fn save_cfg_crc(api: &KrxApiTable, file: &[u8], buf: &mut [u8], clen: usize) {
    let crc = api.crc32(subslice(buf, 0, clen - 4)).to_le_bytes();
    let _ = copy_bytes(buf, clen - 4, &crc);
    if api.write_file(file, subslice(buf, 0, clen)) {
        let _ = api.reload_config();
    }
}

/// Return value from a `P1 v2` block requesting the resident root to tail-chain `(page, cmd, arg)`.
/// Guarantees O(1) stack depth and 100% cache-eviction safety even when only 1 cache way is available.
#[inline(always)]
pub const fn chain_page(page_id: u8, cmd: u8, arg: u8) -> u32 {
    0x8000_0000 | ((page_id as u32) << 16) | ((cmd as u32) << 8) | (arg as u32)
}

/// Invoke a `P1 v2` 2 KiB domain block via `Op::ProcExec(PAGED_FAULT)` (`12-cycle` SRAM hit!).
pub const HANDOFF_NAV: u8 = 0x4E; // 'N'

/// Stage the 10 contiguous navigation bytes (`view..=saved_cat_top`) directly in volatile SRAM (`0 B` stack).
#[inline(always)]
pub fn save_nav_frame(api: &KrxApiTable, st: &SharedState) {
    let nav = unsafe { core::slice::from_raw_parts(&st.view as *const u8, 10) };
    let _ = api.ipc_handoff_put(HANDOFF_NAV, nav);
}

/// Draw a crisp 8x8 circular radio button (with solid 4x4 rounded filled disc when `checked`).
#[inline(never)]
pub fn draw_radio(api: &KrxApiTable, x: i16, y: i16, checked: bool, col: u8) {
    // Packed `(dx<<4)|dy, (w<<4)|h`: 8 ring spans + 2 filled rounded-disc spans (matches `icon::RADIO_ON`)
    const SPANS: [[u8; 2]; 10] = [
        [0x20, 0x41], [0x27, 0x41], [0x02, 0x14], [0x72, 0x14],
        [0x11, 0x11], [0x61, 0x11], [0x16, 0x11], [0x66, 0x11],
        [0x32, 0x24], [0x23, 0x42],
    ];
    let n = if checked { 10usize } else { 8usize };
    let mut i = 0usize;
    while i < n {
        let [xy, wh] = unsafe { *SPANS.get_unchecked(i) };
        api.fill_rect(x + (xy >> 4) as i16, y + (xy & 0xF) as i16, wh >> 4, wh & 0xF, col);
        i += 1;
    }
}

#[inline(never)]
pub fn call_page(api: &KrxApiTable, page_id: u8, st: &mut SharedState, cmd: u8, arg: u8) -> u32 {
    st.arg0 = arg;
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, page_id as usize, 0);
    if addr == 0 {
        return 0;
    }
    let f: unsafe extern "C" fn(u32, &KrxApiTable, *mut SharedState) -> u32 =
        unsafe { core::mem::transmute(addr) };
    unsafe { f(cmd as u32, api, st as *mut SharedState) }
}

/// Resident-root eviction-proof tail-chain runner (`main.rs` only).
#[inline(never)]
pub fn run_page(api: &KrxApiTable, mut pg: u8, st: &mut SharedState, mut cmd: u8, mut arg: u8) -> u32 {
    loop {
        let r = call_page(api, pg, st, cmd, arg);
        if (r & 0x8000_0000) == 0 {
            return r;
        }
        pg = ((r >> 16) & 0xFF) as u8;
        cmd = ((r >> 8) & 0xFF) as u8;
        arg = (r & 0xFF) as u8;
    }
}
