//! P1 v2 Block 1 (`PAGE_CAT_OPS`): Eviction-Proof Navigation Controller (Confirm, Back, Modal, Adjust).
//!
//! Never nests page calls: always tail-returns `chain_page(pg, cmd, arg)` to the resident root's
//! `run_page()` trampoline! Co-resident in Way 1 alongside `PAGE_CAT_RENDER` in Way 0.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, MODAL_RESULT_CONFIRMED, MODAL_RESULT_SHEET_SELECTED, MODAL_RESULT_TEXT_DONE,
    Op, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

const CAT_HAS_CHOICES: u16 = 0x0247; // Display(0), Audio(1), Buttons(2), Apps(6), System(9)

#[inline(never)]
fn reset_hooks(st: &mut SharedState) {
    st.hook_count = 0;
    st.hook_win_cat = 0xFF;
    st.hook_scan_cat = 0xFF;
}

#[inline(never)]
fn enter_cat(api: &KrxApiTable, st: &mut SharedState, slide: i8, ret_no_ch: u32) -> u32 {
    scroll_adjust(st, st.sel, st.slice_count + st.hook_count, false);
    enter_view(api, st, VIEW_CATEGORY, nth_packed_slice(CAT_NAMES, st.cat_idx), slide);
    if (CAT_HAS_CHOICES & (1u16 << (st.cat_idx & 15))) != 0 {
        chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, ret_no_ch as u8)
    } else {
        ret_no_ch
    }
}

/// Table-driven direct action dispatch: `(act_id, page, cmd, arg)`.
const DIRECT_ACTS: &[[u8; 4]] = &[
    [ACT_SHORTCUTS, PAGE_SC_RENDER, 1, 0],
    [ACT_BANDPLANS, PAGE_BANDPLANS, CMD_BP_LOAD, 0],
    [ACT_SYS_TIME, PAGE_HOOKS, 2, CAT_TIME],
    [ACT_RESET_SETTINGS, PAGE_SYSTEM, CMD_SYS_REQ_RESET, 0],
    [ACT_REBOOT_RADIO, PAGE_SYSTEM, CMD_SYS_REQ_REBOOT, 0],
    [ACT_DEV_MODEL, PAGE_DEVICE, CMD_DEV_MODEL_SHEET, 0],
    [ACT_SEC_PASSCODE, PAGE_SYSTEM, CMD_SYS_SEC_OPEN, 0],
    [ACT_SEC_MAX_TRIES, PAGE_SYSTEM, CMD_SYS_SEC_TRIES_OPEN, 0],
    [ACT_RGB_COLOR, PAGE_RGB, CMD_RGB_OPEN, 0],
    [ACT_EQ_CUSTOM, PAGE_EQ, CMD_EQ_OPEN, 0],
];

#[inline(never)]
fn dispatch_action(_api: &KrxApiTable, st: &mut SharedState, act: u8) -> u32 {
    if st.view == VIEW_CATEGORY {
        st.saved_cat_sel = st.sel;
        st.saved_cat_top = st.top_row;
    }
    let mut i = 0usize;
    while i < DIRECT_ACTS.len() {
        let e = unsafe { *DIRECT_ACTS.get_unchecked(i) };
        if e[0] == act {
            return chain_page(e[1], e[2], e[3]);
        }
        i += 1;
    }
    match act {
        ACT_SUB_SPLASH..=ACT_SUB_RUNTIME => {
            let idx = (act - ACT_SUB_SPLASH) as usize;
            let (s, c) = unsafe { *SUB_SLICES.get_unchecked(idx) };
            st.slice_start = s;
            st.slice_count = c;
            st.sel = 0;
            st.top_row = 0;
            scroll_adjust(st, 0, c, false);
            enter_view(_api, st, VIEW_SUBMENU, nth_packed_slice(SUB_TITLES, idx as u8), 8);
            chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 0)
        }
        ACT_SYS_USB | ACT_SYS_BT => {
            st.cat_idx = if act == ACT_SYS_BT { CAT_BT } else { CAT_USB };
            st.slice_count = 0;
            st.sel = 0;
            st.top_row = 0;
            st.cur_y = 0;
            st.target_y = 0;
            reset_hooks(st);
            enter_view(_api, st, VIEW_CATEGORY, nth_packed_slice(CAT_NAMES, st.cat_idx), 8);
            0
        }
        ACT_ASSET_SPLASH..=ACT_ASSET_JINGLE => chain_page(PAGE_ASSETS, CMD_ASSET_OPEN, act - ACT_ASSET_SPLASH),
        ACT_DEV_OWNER..=ACT_DEV_RADIO_ID => {
            chain_page(PAGE_DEVICE, CMD_DEV_TEXT_PROMPT, MODAL_TEXT_OWNER + (act - ACT_DEV_OWNER))
        }
        ACT_SEC_EXPOSE..=ACT_SEC_DIGITS => chain_page(PAGE_SYSTEM, CMD_SYS_SEC_TOGGLE, act - ACT_SEC_PASSCODE),
        _ => 0,
    }
}

#[inline(never)]
fn on_confirm(api: &KrxApiTable, st: &mut SharedState) -> u32 {
    match st.view {
        VIEW_HOME => {
            let cid = st.home_cat_id(st.sel);
            if cid == CAT_LANGUAGE || (DIRECT_HOOK_CATS & (1u16 << cid)) != 0 {
                return chain_page(PAGE_HOOKS, 2, cid);
            }
            st.saved_home_sel = st.sel;
            st.saved_home_top = st.top_row;
            st.cat_idx = cid;
            let (s, c) = if cid == CAT_RADIO {
                (0, 0)
            } else {
                unsafe { *CAT_SLICES.get_unchecked((cid as usize).min(11)) }
            };
            st.slice_start = s;
            st.slice_count = c;
            st.sel = 0;
            st.top_row = 0;
            reset_hooks(st);
            enter_cat(api, st, 8, 0)
        }
        VIEW_CATEGORY | VIEW_SUBMENU => {
            if st.editing != 0 {
                st.editing = 0;
                return 0;
            }
            match st.sel_kind {
                KIND_TOGGLE => {
                    let next = u8::from(api.prop_get(st.sel_prop) == 0);
                    if api.pref_set(st.sel_prop, next) {
                        st.dirty = 1;
                    }
                    0
                }
                KIND_NUM => {
                    st.editing = 1;
                    0
                }
                KIND_CHOICE => chain_page(PAGE_CHOICES, CMD_CH_OPEN, 0),
                KIND_HOOK => chain_page(PAGE_HOOKS, 3, st.sel_meta),
                _ => dispatch_action(api, st, st.sel_meta),
            }
        }
        VIEW_SHORTCUTS => {
            if st.sel == 1 {
                chain_page(PAGE_SC_OPS, CMD_SC_TOGGLE_DRAWER, 0)
            } else {
                chain_page(PAGE_SC_OPS, CMD_SC_OPEN, st.sel)
            }
        }
        VIEW_SC_PICK => chain_page(PAGE_SC_OPS, CMD_SC_APPLY_PICK, st.sel),
        VIEW_BANDPLANS => {
            if st.bp_count > 0 {
                chain_page(PAGE_BANDPLANS, CMD_BP_TOGGLE, st.bp_sel)
            } else {
                0
            }
        }
        VIEW_RGB | VIEW_RGB_CUSTOM => chain_page(PAGE_RGB, CMD_RGB_CONFIRM, 0),
        VIEW_EQ | VIEW_EQ_CUSTOM => chain_page(PAGE_EQ, CMD_EQ_CONFIRM, 0),
        _ => 0,
    }
}

#[inline(never)]
fn on_back(api: &KrxApiTable, st: &mut SharedState) -> u32 {
    if st.editing != 0 {
        st.editing = 0;
        return 1;
    }
    match st.view {
        VIEW_HOME => return 0,
        VIEW_RGB | VIEW_RGB_CUSTOM => return chain_page(PAGE_RGB, CMD_RGB_BACK, 0),
        VIEW_EQ | VIEW_EQ_CUSTOM => return chain_page(PAGE_EQ, CMD_EQ_BACK, 0),
        VIEW_SC_PICK => {
            st.sel = st.sc_slot.saturating_add(2);
            scroll_adjust(st, st.sel, 21, false);
            enter_view(api, st, VIEW_SHORTCUTS, b"Shortcuts", -16);
            return 1;
        }
        VIEW_CATEGORY => {
            if st.cat_idx == CAT_USB || st.cat_idx == CAT_BT {
                st.cat_idx = CAT_SYSTEM;
                reset_hooks(st);
            } else {
                st.sel = st.saved_home_sel;
                st.top_row = st.saved_home_top;
                scroll_adjust(st, st.sel, st.visible_cats(), false);
                enter_view(api, st, VIEW_HOME, b"Settings", -16);
                return 1;
            }
        }
        _ => {}
    }
    let (s, c) = if st.cat_idx == CAT_RADIO {
        (0, 0)
    } else {
        unsafe { *CAT_SLICES.get_unchecked((st.cat_idx as usize).min(11)) }
    };
    st.slice_start = s;
    st.slice_count = c;
    st.sel = st.saved_cat_sel;
    st.top_row = st.saved_cat_top;
    enter_cat(api, st, -8, 1)
}

#[inline(never)]
fn on_modal(api: &KrxApiTable, st: &mut SharedState, payload: u8) -> u32 {
    let tag = st.modal_tag;
    let res = st.modal_res;
    if res == MODAL_RESULT_SHEET_SELECTED {
        match tag {
            MODAL_CHOICE => chain_page(PAGE_CHOICES, CMD_CH_APPLY, payload),
            MODAL_ASSET_PICK | MODAL_LANG_PICK => chain_page(PAGE_ASSETS, CMD_ASSET_APPLY, payload),
            MODAL_MODEL_PICK => chain_page(PAGE_DEVICE, CMD_DEV_MODEL_PICK, payload),
            MODAL_SHORTCUT_SCOPE => {
                st.sc_scope = payload;
                0
            }
            MODAL_SHORTCUT_PICK => chain_page(PAGE_SC_OPS, CMD_SC_APPLY_PICK, payload),
            MODAL_SEC_TRIES => chain_page(PAGE_SYSTEM, CMD_SYS_SEC_TRIES_PICK, payload),
            MODAL_SEC_ACTION => chain_page(PAGE_SYSTEM, CMD_SYS_SEC_ACTION, payload),
            _ => 0,
        }
    } else if res == MODAL_RESULT_TEXT_DONE {
        if tag >= MODAL_TEXT_OWNER && tag <= MODAL_TEXT_MODEL {
            chain_page(PAGE_DEVICE, CMD_DEV_TEXT_APPLY, tag)
        } else if tag >= MODAL_SEC_VERIFY && tag <= MODAL_SEC_CONFIRM_PIN {
            chain_page(PAGE_SYSTEM, CMD_SYS_SEC_PIN_MODAL, tag)
        } else {
            0
        }
    } else if res == MODAL_RESULT_CONFIRMED {
        match tag {
            MODAL_RESET_SETTINGS => chain_page(PAGE_SYSTEM, CMD_SYS_DO_RESET, 0),
            MODAL_REBOOT_RADIO => {
                let _ = api.flush();
                api.reboot(0);
                0
            }
            _ => 0,
        }
    } else {
        0
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_OPS_CONFIRM => on_confirm(api, st),
        CMD_OPS_BACK => on_back(api, st),
        CMD_OPS_MODAL => {
            let p = st.arg0;
            on_modal(api, st, p)
        }
        CMD_OPS_ADJUST => {
            let dir = (st.arg0 as i8) as i16;
            let cur = api.prop_get(st.sel_prop) as i16;
            let step = (st.sel_step as i16).max(1);
            let next = clamp_i16(cur + dir * step, st.sel_lo as i16, st.sel_hi as i16) as u8;
            if next != cur as u8 {
                if st.view == VIEW_RGB_CUSTOM {
                    let _ = api.prop_set(st.sel_prop, next);
                    let _ = api.prop_set(prop::BACKLIGHT_COLOR, 7);
                } else if st.view == VIEW_EQ_CUSTOM {
                    let _ = api.prop_set(st.sel_prop, next);
                    let _ = api.prop_set(prop::AUDIO_PROFILE, 5);
                } else {
                    let _ = api.pref_set(st.sel_prop, next);
                }
                if (st.sel_prop == prop::VOLUME || st.sel_prop == prop::BEEP_GAIN) && next > 0 {
                    // Fixed 1000 Hz reference preview so adjusting gain changes loudness only.
                    let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | (1000usize << 8), 24, 0);
                }
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
