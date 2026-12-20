//! P1 v2 Block 4 (`PAGE_CTRL`): Driver bind with descriptive errors & background sleep/hold control.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, TUNER_OP_OPEN, TUNER_OP_SET_CFG, krx_entry, nth_packed_slice,
};
use shared::*;

fn bind_driver(api: &KrxApiTable, st: &mut FmState) {
    st.drv_wait = 0;
    let err: u8 = if !TUNER.available(api) {
        0
    } else {
        let _ = TUNER.call_with(api, TUNER_OP_SET_CFG, &st.cfg);
        match TUNER.call(api, TUNER_OP_OPEN, core::ptr::null()) {
            Some(0) => {
                st.has_drv = 1;
                st.disp_freq_x16 = (st.freq_10khz as i32) << 4;
                st.need_tune = 1;
                return;
            }
            Some(1) => 1,
            _ => 2,
        }
    };
    api.show_toast(
        nth_packed_slice(b"No BK1080 Drv\0BK1080 No ACK\0FM Open Err\0", err),
        2000,
    );
    let _ = api.launch_pkg_arg(b"", 0);
}

fn sleep_tick(st: &mut FmState) -> u32 {
    if st.sleep_min == 0 {
        return 0;
    }
    st.sleep_sub += 1;
    if st.sleep_sub >= 1200 {
        st.sleep_sub = 0;
        st.sleep_min -= 1;
        if st.sleep_min == 0 {
            st.cfg.mute = 1;
            st.need_cfg = 1;
        }
        return 1;
    }
    0
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut FmState) };
    match op as u8 {
        CTRL_BIND => {
            bind_driver(api, st);
            1
        }
        CTRL_SLEEP_TICK => sleep_tick(st),
        _ => 0,
    }
}

krx_entry!(entry);
