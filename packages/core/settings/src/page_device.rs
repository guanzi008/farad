//! P1 v2 Block 7 (`PAGE_DEVICE`): Device Identity (Model/Owner/Tag/Radio ID) & Battery Calib Tweak.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::textinput::{FLAG_DIGITS_ONLY, FLAG_SINGLE_LINE, HOOK_POINT, launch_at_path};
use kern_sdk::{KrxApiTable, hook_id, krx_entry, nth_packed_slice};
use shared::*;

const TI_TITLES: &[u8] = b"Owner\0Tag\0Radio ID\0Model\0";
const TI_FIELDS: [u8; 4] = [5, 6, 7, 4];
const TI_MAXLEN: [u8; 4] = [12, 8, 8, 12];

#[inline(never)]
fn dev_prompt(api: &KrxApiTable, st: &mut SharedState, tag: u8) {
    let want = hook_id(HOOK_POINT);
    let mut found: usize = usize::MAX;
    let all = (st.all_hook_count as usize).min(MAX_CAT_HOOKS);
    let mut i = 0usize;
    while i < all {
        if unsafe { st.hooks.get_unchecked(i) }.hook_id == want {
            found = i;
            break;
        }
        i += 1;
    }
    let launched = if found != usize::MAX {
        let idx = tag.saturating_sub(MODAL_TEXT_OWNER).min(3);
        let fld = unsafe { *TI_FIELDS.get_unchecked(idx as usize) } as usize;
        let max_len = unsafe { *TI_MAXLEN.get_unchecked(idx as usize) };
        let flags = FLAG_SINGLE_LINE | u8::from(idx == 2) * FLAG_DIGITS_ONLY;
        save_nav_frame(api, st);
        launch_at_path(
            api,
            unsafe { st.hooks.get_unchecked(found) }.path_bytes(),
            &mut st.sheet_buf,
            tag,
            nth_packed_slice(TI_TITLES, idx),
            cstr_slice(unsafe { st.str_fields.get_unchecked(fld) }),
            max_len,
            flags,
            b"",
        )
    } else {
        false
    };
    if !launched {
        api.show_toast(b"Install TextInput", 1200);
    }
}

#[inline(never)]
fn dev_apply(api: &KrxApiTable, st: &mut SharedState, is_model_pick: bool, arg: u8) {
    let cfg = unsafe { &mut *(st.sheet_buf.as_mut_ptr() as *mut [u8; 80]) };
    if api.read_file(b"/pref/system.cfg", cfg) < 80 {
        return;
    }
    if is_model_pick {
        let is_k10 = st.dev_model_idx == 3;
        if arg == if is_k10 { 1 } else { 2 } {
            dev_prompt(api, st, MODAL_TEXT_MODEL);
            return;
        }
        let m = if is_k10 { 3 } else { arg.min(1) };
        set_byte(cfg, 1, m);
        st.dev_model_idx = m;
        copy_trimmed(&mut st.str_fields[4], nth_packed_slice(b"UV-K1\0UV-K5 V3\0\0UV-K10 Pro\0", m));
        // Auto-select matching Nav Layout: UV-K5 V3 -> Up/Down (1), UV-K1/K10 Pro -> Left/Right (0)
        let _ = api.call_op(
            kern_sdk::Op::SysProp,
            kern_sdk::sub::sys_prop::PREF as usize,
            kern_sdk::prop::NAV_LAYOUT as usize,
            usize::from(m == 1),
        );
    } else {
        let n = (st.modal_res as usize).min(16);
        let txt = unsafe { &*(st.fmt_buf.as_ptr() as *const [u8; 16]) };
        let s = subslice(txt, 0, n);
        match arg {
            MODAL_TEXT_RADIO_ID => {
                let mut val = 0u32;
                let mut i = 0usize;
                while i < n {
                    let b = byte_at(txt, i);
                    if b >= b'0' && b <= b'9' {
                        val = val.saturating_mul(10).saturating_add((b - b'0') as u32);
                    }
                    i += 1;
                }
                let _ = copy_bytes(cfg, 4, &val.to_le_bytes());
                fill_bytes(&mut st.str_fields[7], 0);
                let _ = format_u32_into(api, val, &mut st.str_fields[7]);
            }
            _ => {
                let (off, end, fld) = match arg {
                    MODAL_TEXT_OWNER => (8usize, 20usize, 5usize),
                    MODAL_TEXT_TAG => (20, 28, 6),
                    _ => {
                        set_byte(cfg, 1, 2);
                        st.dev_model_idx = 2;
                        (28, 40, 4)
                    }
                };
                let f = subslice_mut(cfg, off, end);
                fill_bytes(f, b' ');
                let _ = copy_bytes(f, 0, s);
                copy_trimmed(unsafe { st.str_fields.get_unchecked_mut(fld) }, f);
            }
        }
    }
    save_cfg_crc(api, b"/pref/system.cfg", cfg, 80);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_DEV_MODEL_SHEET => {
            let (opts, cur): (&[u8], u8) = if st.dev_model_idx == 3 {
                (b"UV-K10 Pro\0Custom...\0", 0)
            } else {
                (b"UV-K1\0UV-K5 V3\0Custom...\0", st.dev_model_idx.min(2))
            };
            let tlen = copy_bytes(&mut st.sheet_title, 0, b"Model");
            let olen = copy_bytes(&mut st.sheet_buf, 0, opts);
            api.show_sheet(
                MODAL_MODEL_PICK,
                subslice(&st.sheet_title, 0, tlen),
                subslice(&st.sheet_buf, 0, olen),
                cur,
                true,
            );
            0
        }
        CMD_DEV_TEXT_PROMPT => {
            dev_prompt(api, st, st.arg0);
            0
        }
        CMD_DEV_MODEL_PICK => {
            dev_apply(api, st, true, st.arg0);
            0
        }
        CMD_DEV_TEXT_APPLY => {
            dev_apply(api, st, false, st.arg0);
            0
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
