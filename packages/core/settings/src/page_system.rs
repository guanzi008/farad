//! P1 v2 Block 9 (`PAGE_SYSTEM`): System Module Launcher, Reset/Reboot & Security Passcode Enclave.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, SEC_FLAG_DIGITS_ONLY, SEC_FLAG_EXPOSE_LEN, SEC_FLAG_IS_SET,
    TEXT_FLAG_DIGITS_ONLY, TEXT_FLAG_EXPOSE_LEN, TEXT_FLAG_PASSCODE, krx_entry,
};
use shared::*;

#[inline(always)]
fn digits_flag(status: u32) -> u8 {
    if (status & SEC_FLAG_IS_SET) == 0 || (status & SEC_FLAG_DIGITS_ONLY) != 0 {
        TEXT_FLAG_DIGITS_ONLY
    } else {
        0
    }
}

#[inline(never)]
fn toast(api: &KrxApiTable, msg: &[u8]) {
    api.show_toast(msg, 1200);
}

#[inline(never)]
fn open_sheet(
    api: &KrxApiTable,
    st: &mut SharedState,
    tag: u8,
    title: &[u8],
    opts: &[u8],
    sel: u8,
    radio: bool,
) {
    let tlen = copy_bytes(&mut st.sheet_title, 0, title);
    let olen = copy_bytes(&mut st.sheet_buf, 0, opts);
    api.show_sheet(
        tag,
        subslice(&st.sheet_title, 0, tlen),
        subslice(&st.sheet_buf, 0, olen),
        sel,
        radio,
    );
}

#[inline(never)]
fn prompt_pin(api: &KrxApiTable, tag: u8, title: &[u8], max_len: u8, flags: u8) {
    api.prompt_text_flags(tag, title, b"", max_len, flags);
}

#[inline(never)]
fn handle_sec_pin_modal(api: &KrxApiTable, st: &mut SharedState, tag: u8) {
    let mut buf_slot = core::mem::MaybeUninit::<[u8; 16]>::uninit();
    let buf = unsafe { buf_slot.assume_init_mut() };
    let n = api.get_modal_text(buf);
    if tag == MODAL_SEC_VERIFY {
        let res = api.sec_verify(subslice(buf, 0, n));
        st.sec_status = api.sec_status();
        if res == 0 {
            open_sheet(api, st, MODAL_SEC_ACTION, b"Passcode", b"Change\0Disable\0", 0, false);
        } else {
            toast(api, b"Incorrect passcode");
        }
    } else if tag == MODAL_SEC_NEW_PIN {
        if n < 4 {
            toast(api, b"Use at least 4 chars");
        } else {
            let _ = copy_bytes(&mut st.fmt_buf, 0, subslice(buf, 0, n));
            st.pin_len = n as u8;
            prompt_pin(api, MODAL_SEC_CONFIRM_PIN, b"Confirm PIN", 16, TEXT_FLAG_PASSCODE | digits_flag(st.sec_status));
        }
    } else {
        let plen = st.pin_len as usize;
        let mut eq = n == plen && n >= 4;
        let mut all_digits = true;
        let mut i = 0usize;
        while i < n {
            let b = byte_at(buf, i);
            if b < b'0' || b > b'9' {
                all_digits = false;
            }
            if eq && b != byte_at(&st.fmt_buf, i) {
                eq = false;
            }
            i += 1;
        }
        if eq {
            let was_set = (st.sec_status & SEC_FLAG_IS_SET) != 0;
            let mut opts = if was_set { (st.sec_status as u8) & 0x0E } else { SEC_FLAG_DIGITS_ONLY as u8 };
            if !all_digits {
                opts &= !(SEC_FLAG_DIGITS_ONLY as u8);
            }
            let tries = if was_set { ((st.sec_status >> 16) & 0xFF) as u8 } else { 5 };
            let ok = api.sec_set_passcode(subslice(buf, 0, n), opts, tries);
            st.sec_status = api.sec_status();
            toast(api, if ok { b"Passcode Saved" } else { b"Save Failed" });
        } else {
            toast(api, b"Passcodes do not match");
        }
        fill_bytes(&mut st.fmt_buf, 0);
        st.pin_len = 0;
    }
    fill_bytes(buf, 0);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_SYS_REQ_RESET => {
            api.show_confirm(
                MODAL_RESET_SETTINGS,
                b"Reset Preferences?",
                b"Restore factory settings?\nApps & calib stay safe.",
                b"Hold",
                b"Cancel",
                1200,
            );
            0
        }
        CMD_SYS_DO_RESET => {
            let ok = api.reset_all_prefs();
            toast(api, if ok { b"Defaults Restored" } else { b"Reset Failed" });
            chain_page(PAGE_BOOT, CMD_ASSETS_BOOT, 0)
        }
        CMD_SYS_REQ_REBOOT => {
            api.show_confirm(
                MODAL_REBOOT_RADIO,
                b"Restart Radio?",
                b"Save pending changes\nand reboot into Farad?",
                b"Hold",
                b"Cancel",
                800,
            );
            0
        }
        CMD_SYS_SEC_OPEN => {
            let s = api.sec_status();
            st.sec_status = s;
            if (s & SEC_FLAG_IS_SET) == 0 {
                prompt_pin(api, MODAL_SEC_NEW_PIN, b"New Passcode", 16, TEXT_FLAG_PASSCODE | TEXT_FLAG_DIGITS_ONLY);
            } else {
                let mut f = TEXT_FLAG_PASSCODE | digits_flag(s);
                let mut max_len = 16u8;
                if (s & SEC_FLAG_EXPOSE_LEN) != 0 {
                    f |= TEXT_FLAG_EXPOSE_LEN;
                    let plen = ((s >> 8) & 0xFF) as u8;
                    if plen > 0 && plen <= 16 {
                        max_len = plen;
                    }
                }
                prompt_pin(api, MODAL_SEC_VERIFY, b"Enter Passcode", max_len, f);
            }
            0
        }
        CMD_SYS_SEC_ACTION => {
            if st.arg0 == 0 {
                prompt_pin(api, MODAL_SEC_NEW_PIN, b"New Passcode", 16, TEXT_FLAG_PASSCODE | digits_flag(st.sec_status));
            } else {
                let ok = api.sec_set_passcode(b"", 0, 5);
                st.sec_status = api.sec_status();
                toast(api, if ok { b"Passcode Off" } else { b"Failed" });
            }
            0
        }
        CMD_SYS_SEC_TOGGLE => {
            let flags = ((st.sec_status as u8) & 0x0E) ^ (1u8 << st.arg0);
            let tries = ((st.sec_status >> 16) & 0xFF) as u8;
            let _ = api.sec_set_opts(flags, tries);
            st.sec_status = api.sec_status();
            0
        }
        CMD_SYS_SEC_TRIES_OPEN => {
            let tries = ((st.sec_status >> 16) & 0xFF) as u8;
            let sel = if tries <= 3 { 0 } else if tries <= 5 { 1 } else { 2 };
            open_sheet(api, st, MODAL_SEC_TRIES, b"Max Tries", b"3\05\010\0", sel, true);
            0
        }
        CMD_SYS_SEC_TRIES_PICK => {
            let tries = match st.arg0 {
                0 => 3u8,
                1 => 5u8,
                _ => 10u8,
            };
            let _ = api.sec_set_opts((st.sec_status as u8) & 0x0E, tries);
            st.sec_status = api.sec_status();
            0
        }
        CMD_SYS_SEC_PIN_MODAL => {
            handle_sec_pin_modal(api, st, st.arg0);
            0
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
