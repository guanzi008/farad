//! Block 11: Status Bar Telemetry Formatter (`MHz` + active view/mode badge).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE, KrxApiTable, KrxStatusBar,
    krx_entry, nth_packed_slice,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let mut sb = [0u8; 64];
    sb[0] = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    if st.active_view == VIEW_SETTINGS {
        let _ = copy_bytes(&mut sb, 12, b"Spectrum Settings");
        unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
        return 0;
    }
    let mut fbuf = [0u8; 16];
    let flen = fmt_freq_mhz(api, bin_freq_hz(st, st.cur_bin), &mut fbuf);
    let mut p = copy_bytes(&mut sb, 12, &fbuf[..flen]);
    p = copy_bytes(&mut sb, p, b" ");
    let tag: &[u8] = if st.monitoring != 0 {
        b"Listen"
    } else if st.frozen != 0 {
        b"Hold"
    } else if st.active_view == VIEW_SCOPE {
        if st.cfg.scope_fft != 0 { b"Audio FFT" } else { b"Scope" }
    } else {
        nth_packed_slice(SPAN_NAMES, st.cfg.span_idx)
    };
    let _ = copy_bytes(&mut sb, p, tag);
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
    0
}

krx_entry!(block_entry);
