//! P1 Block 0: Home Menu Renderer for `buddy.pkg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, icon, krx_entry, nth_packed_slice,
};
use shared::*;

const LABELS: &[u8] = b"Clone Kern OS\0Flash /ext/fw\0Peer Calib Vault\0RigWire Beam\0";
const VALUES: &[u8] = b"38.4K\038.4K\0Backup\0115K\0";
const ICONS: [u8; 4] = [icon::UPLOAD, icon::FILE_FW, icon::FILE_CALIB, icon::SYNC];

fn page_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const BuddyState) };
    let mut i = 0u8;
    while i < MODE_COUNT {
        let lbl = nth_packed_slice(LABELS, i);
        let val = nth_packed_slice(VALUES, i);
        let w = KrxWidget {
            x: 2,
            y: 10 + (i as i16) * ROW_STEP_Y,
            w: 124,
            h: 13,
            a: u8::from(i == st.menu_sel),
            b: unsafe { *ICONS.get_unchecked(i as usize) },
            extra: 0,
            _pad: [0; 2],
            p0: lbl.as_ptr(),
            len0: lbl.len() as u16,
            p1: val.as_ptr(),
            len1: val.len() as u16,
        };
        let _ = api.call_op(
            Op::UiWidget,
            KRX_WIDGET_MENU_ITEM as usize,
            (&w as *const KrxWidget) as usize,
            0,
        );
        i += 1;
    }
    1
}

krx_entry!(page_entry);
