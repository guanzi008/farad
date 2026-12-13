//! P1 v2 Block 1 (`PAGE_CHOICES`): Canonical ABI Choice Pools, Category Hydrator & OptionSheet.
//!
//! Hydrates the active category/submenu's choice labels into `st.cache.raw[0..160]` once on entry
//! (or after selection), keeping `PAGE_CAT_RENDER` pure-RAM and comfortably `<= 2,048 B`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, prop};
use shared::*;

/// Compact list of `(item_idx, prop_id, choice_table_id)` for the 24 choice items.
/// Category items: `0..38`; Submenu items: `38 + sub_idx`.
const CHOICE_ITEMS: [(u8, u8, u8); 24] = [
    (0, prop::BACKLIGHT_TIME, CH_BL_TIME),
    (8, prop::KEY_BEEP, CH_KEY_BEEP),
    (13, prop::AUTO_LOCK, CH_AUTO_LOCK),
    (14, prop::PTT_MODE, CH_PTT_MODE),
    (15, prop::NAV_LAYOUT, CH_NAV_LAYOUT),
    (17, prop::F_KEY_TIMEOUT, CH_F_TIMEOUT),
    (24, prop::LAUNCHER_STYLE, CH_LAUNCHER),
    (25, prop::STARTUP_APP, CH_STARTUP),
    (29, prop::CPU_CLOCK, CH_CPU_CLK),
    (30, prop::UART_BAUD, CH_UART_BAUD),
    (39, prop::BOOT_SPLASH_DURATION, CH_SPLASH_DUR),
    (40, prop::BOOT_SPLASH_ANIM, CH_SPLASH_ANIM),
    (41, prop::BACKLIGHT_COLOR, CH_BL_COLOR),
    (43, prop::SHADING_MODE, CH_SHADING),
    (44, prop::UI_ANIMATIONS, CH_ANIMATION),
    (45, prop::REFRESH_RATE, CH_REFRESH),
    (46, prop::AUDIO_PROFILE, CH_AUDIO_PROF),
    (47, prop::AUDIO_FILTER, CH_AF_FILTER),
    (48, prop::AUDIO_COMPANDER, CH_COMPANDER),
    (49, prop::SQUELCH_TAIL, CH_SQL_TAIL),
    (52, prop::HOLD_DELAY, CH_HOLD_DELAY),
    (53, prop::REPEAT_RATE, CH_REPEAT),
    (55, prop::PAGER_POLICY, CH_PAGER),
    (56, prop::SWAP_POLICY, CH_SWAP),
];

const CHOICE_SRCS: [&[u8]; 24] = [
    prop::options::BACKLIGHT_TIME.as_bytes(),
    prop::options::SHADING.as_bytes(),
    b"Quiet\0Std\0Turbo\0Ultra\0",
    prop::options::KEY_BEEP.as_bytes(),
    prop::options::AUDIO_PROFILE.as_bytes(),
    prop::options::PTT_MODE.as_bytes(),
    prop::options::AUTO_LOCK.as_bytes(),
    prop::options::F_KEY_TIMEOUT.as_bytes(),
    prop::options::LAUNCHER_STYLE.as_bytes(),
    prop::options::STARTUP_APP.as_bytes(),
    b"Balanced\0Fast\0Max Cache\0",
    b"Off\0RAM LZSS\0Flash\0",
    prop::options::CPU_CLOCK_72.as_bytes(),
    prop::options::UART_BAUD.as_bytes(),
    prop::options::BOOT_ANIM.as_bytes(),
    prop::options::SPLASH_TIME.as_bytes(),
    prop::options::HOLD_DELAY.as_bytes(),
    prop::options::REPEAT_RATE.as_bytes(),
    b"Left / Right\0Up / Down\0",
    prop::options::BACKLIGHT_COLOR.as_bytes(),
    prop::options::AUDIO_COMPANDER.as_bytes(),
    prop::options::AUDIO_FILTER.as_bytes(),
    prop::options::SQUELCH_TAIL.as_bytes(),
    prop::options::ANIMATION.as_bytes(),
];

const CHOICE_BLOB_LEN: usize = {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < CHOICE_SRCS.len() {
        n += CHOICE_SRCS[i].len();
        i += 1;
    }
    n
};

const CHOICE_PACK: ([u8; CHOICE_BLOB_LEN], [u16; 25]) = {
    let mut blob = [0u8; CHOICE_BLOB_LEN];
    let mut offs = [0u16; 25];
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < CHOICE_SRCS.len() {
        offs[i] = pos as u16;
        let s = CHOICE_SRCS[i];
        let mut j = 0usize;
        while j < s.len() {
            blob[pos] = s[j];
            pos += 1;
            j += 1;
        }
        i += 1;
    }
    offs[24] = pos as u16;
    (blob, offs)
};

#[inline(never)]
fn choice_table(id: u8) -> &'static [u8] {
    let idx = (id as usize).min(23);
    let a = unsafe { *CHOICE_PACK.1.get_unchecked(idx) } as usize;
    let b = unsafe { *CHOICE_PACK.1.get_unchecked(idx + 1) } as usize;
    unsafe { core::slice::from_raw_parts(CHOICE_PACK.0.as_ptr().add(a), b - a) }
}

#[inline(never)]
fn hydrate(api: &KrxApiTable, st: &mut SharedState) {
    if st.view == VIEW_SUBMENU && st.slice_start == 0 {
        let mut dbuf = [0u8; 48];
        let is_anim = api.read_file(b"/pref/display.cfg", &mut dbuf) >= 44
            && is_anim_splash_ext(cstr_slice(subslice(&dbuf, 13, 44)));
        st.slice_count = if is_anim { 2 } else { 3 };
        if st.sel >= st.slice_count {
            st.sel = st.slice_count.saturating_sub(1);
        }
    } else if st.view == VIEW_SUBMENU && st.slice_start == 3 {
        let mut si = core::mem::MaybeUninit::<kern_sdk::KrxSysInfo>::zeroed();
        let has_rgb = api.sys_info(unsafe { si.assume_init_mut() })
            && (unsafe { si.assume_init_ref() }.flags
                & kern_sdk::types::KRX_SYS_INFO_FLAG_HAS_RGB_BL)
                != 0;
        if !has_rgb {
            st.slice_start = 4;
            st.slice_count = 4;
            if st.sel >= st.slice_count {
                st.sel = st.slice_count.saturating_sub(1);
            }
        }
    }
    let lo = if st.view == VIEW_SUBMENU { 38u8.saturating_add(st.slice_start) } else { st.slice_start };
    let hi = lo.saturating_add(st.slice_count);
    let dst = subslice_mut(st.raw_mut(), 0, 160);
    fill_bytes(dst, 0);
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < CHOICE_ITEMS.len() {
        let (idx, pid, tid) = unsafe { *CHOICE_ITEMS.get_unchecked(i) };
        if idx >= lo && idx < hi {
            let s = nth_packed_slice(choice_table(tid), api.prop_get(pid));
            pos = copy_bytes(dst, pos, s);
            set_byte(dst, pos, 0);
            pos = (pos + 1).min(159);
        }
        i += 1;
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_CH_HYDRATE => {
            hydrate(api, st);
            return st.arg0 as u32;
        }
        CMD_CH_OPEN => {
            let ord = api.prop_get(st.choice_prop);
            let olen = copy_bytes(&mut st.sheet_buf, 0, choice_table(st.choice_meta));
            api.show_sheet(
                MODAL_CHOICE,
                subslice(&st.sheet_title, 0, st.sheet_tlen as usize),
                subslice(&st.sheet_buf, 0, olen),
                ord,
                true,
            );
        }
        CMD_CH_APPLY => {
            if api.pref_set(st.choice_prop, st.arg0) {
                st.dirty = 1;
            }
            if st.choice_prop == prop::KEY_BEEP && st.arg0 > 0 {
                api.play_beep(st.arg0);
            }
            hydrate(api, st);
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
