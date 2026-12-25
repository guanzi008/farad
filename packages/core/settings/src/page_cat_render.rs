//! P1 v2 Block 0 (`PAGE_CAT_RENDER`): Declarative Top-Level Category Schema & Renderer (`<= 2,048 B`).
//!
//! Items are authored as strongly-typed `ItemSpec` structs and packed at compile time into
//! relocation-free byte tables (`ITEMS` + `LABELS`), plus dynamically discovered `scope::HOOK`
//! rows appended per category with zero hardcoded `/apps/*.mod` paths.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, SEC_FLAG_IS_SET, icon, krx_entry, nth_packed_slice, prop};
use shared::*;

const UNIT_RAW: u8 = 0;
const UNIT_PCT: u8 = 1;
const UNIT_DB: u8 = 2;

struct ItemSpec {
    label: &'static str,
    prop_or_act: u8,
    kind_meta: u8,
}

impl ItemSpec {
    const fn toggle(label: &'static str, p: u8) -> Self {
        Self { label, prop_or_act: p, kind_meta: KIND_TOGGLE << 6 }
    }
    const fn number(label: &'static str, p: u8, unit: u8) -> Self {
        Self { label, prop_or_act: p, kind_meta: (KIND_NUM << 6) | unit }
    }
    const fn choice(label: &'static str, p: u8, table: u8) -> Self {
        Self { label, prop_or_act: p, kind_meta: (KIND_CHOICE << 6) | table }
    }
    const fn action(label: &'static str, act: u8) -> Self {
        Self { label, prop_or_act: act, kind_meta: KIND_ACTION << 6 }
    }
}

const SPECS: &[ItemSpec] = &[
    // Display (0..6) — Boot Splash last so `settings.splash` hook can gate it cleanly via slice_count
    ItemSpec::choice("Backlight Time", prop::BACKLIGHT_TIME, CH_BL_TIME),
    ItemSpec::number("Max Brightness", prop::BACKLIGHT_MAX, UNIT_RAW),
    ItemSpec::number("Min Brightness", prop::BACKLIGHT_MIN, UNIT_RAW),
    ItemSpec::number("Contrast", prop::CONTRAST, UNIT_PCT),
    ItemSpec::action("Display Effects", ACT_SUB_DISP_TWEAKS),
    ItemSpec::action("Boot Splash", ACT_SUB_SPLASH),
    // Audio (6..17) — Startup Chime last so `settings.splash` hook can gate it cleanly via slice_count
    ItemSpec::number("Volume", prop::VOLUME, UNIT_RAW),
    ItemSpec::number("Mic Gain", prop::MIC_GAIN, UNIT_DB),
    ItemSpec::action("Equalizer", ACT_EQ_CUSTOM),
    ItemSpec::choice("AF Filter", prop::AUDIO_FILTER, CH_AF_FILTER),
    ItemSpec::choice("Compander", prop::AUDIO_COMPANDER, CH_COMPANDER),
    ItemSpec::choice("Squelch Tail", prop::SQUELCH_TAIL, CH_SQL_TAIL),
    ItemSpec::choice("Key Tones", prop::KEY_BEEP, CH_KEY_BEEP),
    ItemSpec::number("Beep Volume", prop::BEEP_GAIN, UNIT_RAW),
    ItemSpec::toggle("Alert Tones", prop::VOICE_PROMPT),
    ItemSpec::action("Roger Tone", ACT_ASSET_ROGER),
    ItemSpec::action("Startup Chime", ACT_ASSET_JINGLE),
    // Buttons (12..19)
    ItemSpec::action("Shortcuts", ACT_SHORTCUTS),
    ItemSpec::choice("Auto Lock", prop::AUTO_LOCK, CH_AUTO_LOCK),
    ItemSpec::choice("PTT Mode", prop::PTT_MODE, CH_PTT_MODE),
    ItemSpec::choice("Nav Layout", prop::NAV_LAYOUT, CH_NAV_LAYOUT),
    ItemSpec::toggle("F-Key Drawer", prop::F_DRAWER),
    ItemSpec::choice("Sticky F-Key", prop::F_KEY_TIMEOUT, CH_F_TIMEOUT),
    ItemSpec::action("Hold & Repeat", ACT_SUB_BTN_TWEAKS),
    // Device (17..22)
    ItemSpec::action("Model", ACT_DEV_MODEL),
    ItemSpec::action("Owner", ACT_DEV_OWNER),
    ItemSpec::action("Tag", ACT_DEV_TAG),
    ItemSpec::action("Radio ID", ACT_DEV_RADIO_ID),
    ItemSpec::action("Bandplans", ACT_BANDPLANS),
    // Apps (22..27) — dynamic "Packages" hook renders FIRST at row 0!
    ItemSpec::choice("Home Style", prop::LAUNCHER_STYLE, CH_LAUNCHER),
    ItemSpec::choice("Startup App", prop::STARTUP_APP, CH_STARTUP),
    ItemSpec::toggle("Key Badges", prop::SHOW_NUMBERS),
    ItemSpec::toggle("App Titles", prop::SHOW_LABELS),
    ItemSpec::action("Runtime", ACT_SUB_RUNTIME),
    // System (29..37) — Date & Time, USB, Bluetooth first, then CPU Clock, UART Baud, TX Lock, Reset, Restart
    ItemSpec::action("Date & Time", ACT_SYS_TIME),
    ItemSpec::action("USB", ACT_SYS_USB),
    ItemSpec::action("Bluetooth", ACT_SYS_BT),
    ItemSpec::choice("CPU Clock", prop::CPU_CLOCK, CH_CPU_CLK),
    ItemSpec::choice("UART Baud", prop::UART_BAUD, CH_UART_BAUD),
    ItemSpec::toggle("TX Lock", prop::TX_LOCK),
    ItemSpec::action("Reset Settings", ACT_RESET_SETTINGS),
    ItemSpec::action("Restart Radio", ACT_REBOOT_RADIO),
    // Security (37..42)
    ItemSpec::action("Passcode", ACT_SEC_PASSCODE),
    ItemSpec::action("Show Length", ACT_SEC_EXPOSE),
    ItemSpec::action("Only Digits", ACT_SEC_DIGITS),
    ItemSpec::action("Dimmed", ACT_SEC_STEALTH),
    ItemSpec::action("Max Tries", ACT_SEC_MAX_TRIES),
];

const ITEM_COUNT: usize = SPECS.len();

const ITEMS: [[u8; 2]; ITEM_COUNT] = {
    let mut out = [[0u8; 2]; ITEM_COUNT];
    let mut i = 0;
    while i < ITEM_COUNT {
        out[i] = [SPECS[i].prop_or_act, SPECS[i].kind_meta];
        i += 1;
    }
    out
};

const LABELS_LEN: usize = {
    let mut total = 0;
    let mut i = 0;
    while i < ITEM_COUNT {
        total += SPECS[i].label.len() + 1;
        i += 1;
    }
    total
};

const LABELS: [u8; LABELS_LEN] = {
    let mut buf = [0u8; LABELS_LEN];
    let mut pos = 0;
    let mut i = 0;
    while i < ITEM_COUNT {
        let bytes = SPECS[i].label.as_bytes();
        let mut j = 0;
        while j < bytes.len() {
            buf[pos] = bytes[j];
            pos += 1;
            j += 1;
        }
        buf[pos] = 0;
        pos += 1;
        i += 1;
    }
    buf
};

const NUM_BOUNDS: [[u8; 4]; 6] = {
    let mut out = [[0u8; 4]; 6];
    let mut k = 0usize;
    let mut i = 0usize;
    while i < ITEM_COUNT {
        let [pid, km] = ITEMS[i];
        if (km >> 6) == KIND_NUM {
            let Some((min, max, step)) = prop::lookup_bounds(pid) else {
                panic!("missing Num prop bounds");
            };
            out[k] = [pid, min, max, step];
            k += 1;
        }
        i += 1;
    }
    assert!(k == 6);
    out
};

#[inline(never)]
fn num_bounds_u8(id: u8) -> (u8, u8, u8) {
    let mut i = 0usize;
    while i < NUM_BOUNDS.len() {
        let p = unsafe { *NUM_BOUNDS.get_unchecked(i) };
        if p[0] == id {
            return (p[1], p[2], p[3]);
        }
        i += 1;
    }
    (0, 100, 1)
}

#[inline(never)]
fn fmt_num<'a>(val: u16, unit: u8, buf: &'a mut [u8; 20]) -> &'a [u8] {
    let mut pos = push_u16_dec(buf, 0, val, 0);
    if unit == UNIT_PCT {
        pos = copy_bytes(buf, pos, b"%");
    } else if unit == UNIT_DB {
        pos = copy_bytes(buf, pos, b"dB");
    }
    subslice(buf, 0, pos)
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let hooks_first = st.cat_idx == 6;
    if cmd as u8 == CMD_CAT_LOAD_SEL {
        let is_hook = if hooks_first {
            st.arg0 < st.hook_count
        } else {
            st.arg0 >= st.slice_count
        };
        if is_hook {
            st.sel_kind = KIND_HOOK;
            st.sel_prop = 0;
            st.sel_meta = if hooks_first { st.arg0 } else { st.arg0 - st.slice_count };
            return 0;
        }
        let item_idx = if hooks_first { st.arg0 - st.hook_count } else { st.arg0 };
        let gidx = ((st.slice_start as usize) + (item_idx as usize)).min(ITEM_COUNT - 1);
        let [p_or_a, km] = unsafe { *ITEMS.get_unchecked(gidx) };
        let kind = km >> 6;
        let meta = km & 0x3F;
        st.sel_kind = kind;
        st.sel_prop = p_or_a;
        st.sel_meta = if kind == KIND_ACTION { p_or_a } else { meta };
        if kind == KIND_NUM {
            let (lo, hi, step) = num_bounds_u8(p_or_a);
            st.sel_lo = lo;
            st.sel_hi = hi;
            st.sel_step = step;
        } else if kind == KIND_CHOICE {
            st.choice_prop = p_or_a;
            st.choice_meta = meta;
            st.sheet_tlen =
                copy_bytes(&mut st.sheet_title, 0, nth_packed_slice(&LABELS, gidx as u8)) as u8;
        }
        return 0;
    }

    let start = st.slice_start;
    let count = st.slice_count;
    let hcount = st.hook_count;
    let total = count + hcount;
    let sel = st.sel;
    let sy = st.cur_y;
    let anim = st.anim_tick;
    let sec = st.sec_status;
    let choice_cache = unsafe { core::slice::from_raw_parts(st.cache.raw.as_ptr(), 160) };

    let mut ch_ord = 0u8;
    let mut idx = 0u8;
    while idx < total {
        let y = ROW_START_Y + (idx as i16) * ROW_STEP_Y - sy;
        let is_hook = if hooks_first { idx < hcount } else { idx >= count };
        if is_hook {
            if y > -ROW_STEP_Y && y < 64 {
                let slot = if hooks_first { idx } else { idx - count };
                let base = st.hook_win_base;
                let lbl: &[u8] = if slot >= base && (slot - base) < HOOK_WIN as u8 {
                    unsafe { st.hook_win.get_unchecked((slot - base) as usize) }.label_bytes()
                } else {
                    b"..."
                };
                let is_sel = idx == sel;
                let flags = u8::from(is_sel) | FLAG_CHEVRON;
                draw_row(api, y, lbl, b"", (flags as u16) << 8, anim);
            }
            idx += 1;
            continue;
        }
        let item_idx = if hooks_first { idx - hcount } else { idx };
        let gidx = ((start as usize) + (item_idx as usize)).min(ITEM_COUNT - 1);
        let [p_or_a, km] = unsafe { *ITEMS.get_unchecked(gidx) };
        let kind = km >> 6;
        let meta = km & 0x3F;
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = idx == sel;
            let mut flags = u8::from(is_sel);
            let vstr: &[u8] = if kind == KIND_TOGGLE {
                flags |= FLAG_TOGGLE | if api.prop_get(p_or_a) != 0 { FLAG_TOGGLE_ON } else { 0 };
                b""
            } else if kind == KIND_NUM {
                let (a, b, _) = num_bounds_u8(p_or_a);
                let val = api.prop_get(p_or_a);
                if is_sel && st.editing != 0 {
                    flags |= FLAG_OUTLINE;
                    if val > a { flags |= FLAG_ARROW_LEFT; }
                    if val < b { flags |= FLAG_ARROW_RIGHT; }
                }
                fmt_num(val as u16, meta, &mut st.fmt_buf)
            } else if kind == KIND_CHOICE {
                nth_packed_slice(choice_cache, ch_ord)
            } else if p_or_a >= ACT_SEC_EXPOSE && p_or_a <= ACT_SEC_DIGITS {
                flags |= FLAG_TOGGLE
                    | if (sec & (1u32 << (p_or_a - ACT_SEC_PASSCODE))) != 0 { FLAG_TOGGLE_ON } else { 0 };
                b""
            } else {
                if p_or_a <= ACT_SYS_USB || p_or_a == ACT_SYS_BT {
                    flags |= FLAG_CHEVRON;
                }
                if p_or_a >= ACT_ASSET_SPLASH && p_or_a <= ACT_DEV_RADIO_ID {
                    cstr_slice(unsafe { st.str_fields.get_unchecked((p_or_a - ACT_ASSET_SPLASH) as usize) })
                } else if p_or_a == ACT_SEC_MAX_TRIES {
                    fmt_num(((sec >> 16) & 0xFF) as u16, UNIT_RAW, &mut st.fmt_buf)
                } else if p_or_a == ACT_SEC_PASSCODE {
                    if (sec & SEC_FLAG_IS_SET) != 0 { b"Set" } else { b"None" }
                } else {
                    b""
                }
            };
            let ic: u8 = if kind == KIND_ACTION {
                if p_or_a == ACT_SYS_TIME {
                    icon::CLOCK
                } else if p_or_a == ACT_SYS_USB {
                    icon::USB
                } else if p_or_a == ACT_SYS_BT {
                    icon::BLUETOOTH
                } else {
                    0
                }
            } else {
                0
            };
            draw_row(api, y, nth_packed_slice(&LABELS, gidx as u8), vstr, (ic as u16) | ((flags as u16) << 8), anim);
        }
        if kind == KIND_CHOICE {
            ch_ord += 1;
        }
        idx += 1;
    }
    0
}

krx_entry!(page_entry);
