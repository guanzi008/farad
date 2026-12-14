//! P1 v2 Block 9 (`PAGE_BOOT`): Startup Hydration of `/pref/{system,display,audio,battery}.cfg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxSysInfo, krx_entry};
use shared::*;

#[inline(always)]
fn hex_nib(v: u8) -> u8 {
    let n = v & 0x0F;
    if n < 10 { b'0' + n } else { b'A' + (n - 10) }
}

#[inline(never)]
fn load_short_asset(path: &[u8], active: bool, out: &mut [u8; 12]) {
    fill_bytes(out, 0);
    if !active || path.is_empty() {
        let _ = copy_bytes(out, 0, b"Off");
    } else {
        let _ = format_pretty_asset(path, subslice_mut(out, 0, 11));
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    fill_bytes(&mut st.str_fields[3], 0);
    let _ = copy_bytes(&mut st.str_fields[3], 0, b"English");

    let cfg = unsafe { &mut *(st.sheet_buf.as_mut_ptr() as *mut [u8; 80]) };
    if api.read_file(b"/pref/system.cfg", cfg) >= 80 {
        st.dev_model_idx = byte_at(cfg, 1);
        let radio_id = u32::from_le_bytes([
            byte_at(cfg, 4), byte_at(cfg, 5), byte_at(cfg, 6), byte_at(cfg, 7),
        ]);
        fill_bytes(&mut st.str_fields[7], 0);
        let _ = format_u32_into(api, radio_id, &mut st.str_fields[7]);
        copy_trimmed(&mut st.str_fields[5], subslice(cfg, 8, 20));

        let mut all_def = true;
        let mut ti = 0usize;
        while ti < 8 {
            let b = byte_at(cfg, 20 + ti);
            if b != 0 && b != b' ' && b != b'0' {
                all_def = false;
                break;
            }
            ti += 1;
        }
        if all_def {
            fill_bytes(&mut st.str_fields[6], 0);
        } else {
            copy_trimmed(&mut st.str_fields[6], subslice(cfg, 20, 28));
        }

        let msrc: &[u8] = match st.dev_model_idx {
            0 => b"UV-K1",
            1 => b"UV-K5 V3",
            3 => b"UV-K10 Pro",
            _ => subslice(cfg, 28, 40),
        };
        copy_trimmed(&mut st.str_fields[4], msrc);

        if byte_at(cfg, 40) != 0 {
            let lp = cstr_slice(subslice(cfg, 44, 76));
            if !lp.is_empty() {
                let mut hdr16 = [0u8; 16];
                fill_bytes(&mut st.str_fields[3], 0);
                let out = subslice_mut(&mut st.str_fields[3], 0, 11);
                if read_lng_ascii_name(api, lp, &mut hdr16, out) == 0 && lp.len() > 15 {
                    let _ = copy_bytes(out, 0, subslice(lp, 11, lp.len() - 4));
                    let c0 = byte_at(out, 0);
                    if c0 >= b'a' && c0 <= b'z' {
                        set_byte(out, 0, c0 - 32);
                    }
                }
            }
        }

        if all_def {
            let info = unsafe { &mut *(st.raw_mut().as_mut_ptr() as *mut KrxSysInfo) };
            if api.sys_info(info) {
                let b4 = info.mac[4];
                let b5 = info.mac[5];
                set_byte(&mut st.str_fields[6], 0, hex_nib(b4 >> 4));
                set_byte(&mut st.str_fields[6], 1, hex_nib(b4));
                set_byte(&mut st.str_fields[6], 2, hex_nib(b5 >> 4));
                set_byte(&mut st.str_fields[6], 3, hex_nib(b5));
            }
        }
    }

    if api.read_file(b"/pref/display.cfg", subslice_mut(cfg, 0, 64)) >= 64 {
        load_short_asset(cstr_slice(subslice(cfg, 16, 48)), byte_at(cfg, 7) != 0, &mut st.str_fields[0]);
    }
    if api.read_file(b"/pref/audio.cfg", cfg) >= 80 {
        load_short_asset(cstr_slice(subslice(cfg, 12, 44)), byte_at(cfg, 4) != 0, &mut st.str_fields[1]);
        load_short_asset(cstr_slice(subslice(cfg, 44, 76)), byte_at(cfg, 7) != 0, &mut st.str_fields[2]);
    }
    if st.view == VIEW_CATEGORY || st.view == VIEW_SUBMENU {
        return chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 0);
    }
    if let Some((tag, confirmed, n)) = kern_sdk::textinput::take_result_with_scratch(
        api,
        &mut st.sheet_buf,
        &mut st.fmt_buf,
    ) && confirmed
    {
        st.arg0 = tag;
        st.modal_res = n as u8;
        let _ = call_page(api, PAGE_DEVICE, st, CMD_DEV_TEXT_APPLY, tag);
        api.show_toast(b"Saved", 900);
    }
    // Delegate 0-stack NavFrame restore + status title to PAGE_HOOKS(cmd=1) (0 /apps/* scan on cold start!)
    chain_page(PAGE_HOOKS, 1, 0)
}

krx_entry!(page_entry);
