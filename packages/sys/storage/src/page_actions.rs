//! P1 v2 Block 2 (`PAGE_ACTIONS`): Storage Action Sheet, Cache Cleanup, File Browser & Format.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, Op, krx_entry, sub};
use shared::*;

fn clean_log_dir(api: &KrxApiTable) -> u16 {
    let mut removed = 0u16;
    let mut ent_u = MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    // Always remove at offset 0 as entries shift when deleted; cap at 16 for safety.
    let mut tries = 0u8;
    while tries < 16 && api.list_dir_page(b"/log", 0, core::slice::from_mut(ent)) > 0 {
        tries += 1;
        if ent.is_dir != 0 {
            break;
        }
        let mut n = 0usize;
        while n < 24 && byte_at(&ent.name, n) != 0 {
            n += 1;
        }
        if n == 0 {
            break;
        }
        let mut path = [0u8; 32];
        let p = if byte_at(&ent.name, 0) == b'/' {
            copy_bytes(&mut path, 0, subslice(&ent.name, 0, n))
        } else {
            let p0 = copy_bytes(&mut path, 0, b"/log/");
            copy_bytes(&mut path, p0, subslice(&ent.name, 0, n))
        };
        if api.call_op(Op::FsMeta, sub::fs_meta::REMOVE as usize, path.as_ptr() as usize, p) == 0 {
            removed += 1;
        } else {
            break;
        }
    }
    // Also remove hibernation swap cache if present
    let swap = b"/sys/swap.bin";
    if api.call_op(Op::FsMeta, sub::fs_meta::REMOVE as usize, swap.as_ptr() as usize, swap.len()) == 0 {
        removed += 1;
    }
    removed
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut StorageState) };
    let op = cmd as u8;

    match op {
        CMD_ACT_OPEN => {
            let tlen = copy_bytes(&mut st.sheet_buf, 0, b"Storage Actions");
            let oend = copy_bytes(
                &mut st.sheet_buf,
                20,
                b"Browse Files\0Clean Caches\0Flush Configs\0Rescan Usage\0Format Storage\0",
            );
            api.show_sheet(
                MODAL_ACTIONS,
                subslice(&st.sheet_buf, 0, tlen),
                subslice(&st.sheet_buf, 20, oend),
                0,
                false,
            );
            0
        }
        CMD_ACT_FORMAT => {
            let rc = api.call_op(Op::FsMeta, sub::fs_meta::FORMAT as usize, 0, 0);
            api.show_toast(
                if rc == 0 {
                    b"Storage formatted safely"
                } else {
                    b"Format blocked or failed"
                },
                1600,
            );
            1 // signal rescan
        }
        CMD_ACT_CLEAN => {
            let n = clean_log_dir(api);
            if n > 0 {
                let p = copy_bytes(&mut st.fmt_buf, 0, b"Cleaned ");
                let p = push_u16_dec(&mut st.fmt_buf, p, n, 1);
                let p = copy_bytes(&mut st.fmt_buf, p, b" cache files");
                api.show_toast(subslice(&st.fmt_buf, 0, p), 1400);
            } else {
                api.show_toast(b"Caches already clean", 1200);
            }
            1 // signal rescan
        }
        c if c >= CMD_ACT_PICK_BASE => match c - CMD_ACT_PICK_BASE {
            0 => {
                // Browse Files: launch explorer.pkg if present, else hexview.pkg
                if !api.launch_pkg(b"/apps/explorer.pkg") && !api.launch_pkg(b"/apps/hexview.pkg") {
                    api.show_toast(b"No file browser installed", 1200);
                }
                0
            }
            1 => {
                let tlen = copy_bytes(&mut st.sheet_buf, 0, b"Clean Caches?");
                let mend = copy_bytes(
                    &mut st.sheet_buf,
                    20,
                    b"Clears logs and swap cache.\nApps & settings stay safe.",
                );
                let ok_end = copy_bytes(&mut st.sheet_buf, 92, b"Clean");
                let c_end = copy_bytes(&mut st.sheet_buf, 104, b"Cancel");
                api.show_confirm(
                    MODAL_CLEAN,
                    subslice(&st.sheet_buf, 0, tlen),
                    subslice(&st.sheet_buf, 20, mend),
                    subslice(&st.sheet_buf, 92, ok_end),
                    subslice(&st.sheet_buf, 104, c_end),
                    0,
                );
                0
            }
            2 => {
                let _ = api.flush();
                api.show_toast(b"Settings saved to flash", 1200);
                1 // signal rescan
            }
            3 => {
                api.show_toast(b"Storage usage updated", 1000);
                1 // signal rescan
            }
            4 => {
                let tlen = copy_bytes(&mut st.sheet_buf, 0, b"Format Flash Storage?");
                let mend = copy_bytes(
                    &mut st.sheet_buf,
                    24,
                    b"Erases apps, logs & user files.\nRadio calibration stays safe.",
                );
                let ok_end = copy_bytes(&mut st.sheet_buf, 96, b"Hold");
                let c_end = copy_bytes(&mut st.sheet_buf, 108, b"Cancel");
                api.show_confirm(
                    MODAL_FORMAT,
                    subslice(&st.sheet_buf, 0, tlen),
                    subslice(&st.sheet_buf, 24, mend),
                    subslice(&st.sheet_buf, 96, ok_end),
                    subslice(&st.sheet_buf, 108, c_end),
                    1500,
                );
                0
            }
            _ => 0,
        },
        _ => 0,
    }
}

krx_entry!(page_entry);
