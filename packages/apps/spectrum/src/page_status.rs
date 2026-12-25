//! Block 11: Status Bar Telemetry Formatter (`MHz` + active view/mode/submenu title).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE, KrxApiTable, KrxStatusBar,
    krx_entry, nth_packed_slice,
};
use shared::*;

const CAT_TITLES: &[u8] =
    b"Spectrum Settings\0Radio & Tuning\0Display & Ghost\0Signal & Trigger\0Audio Scope\0";

fn log_hit(api: &KrxApiTable, st: &State) {
    let freq = bin_freq_hz(st, st.cur_bin);
    let dbm = if st.monitoring != 0 {
        st.mon_rssi
    } else {
        val_to_dbm(st.raw[st.cur_bin as usize])
    };
    let mut line = [0u8; 32];
    let mut p = fmt_freq_mhz(api, freq, &mut line);
    p = copy_bytes(&mut line, p, b",");
    p = push_i16(&mut line, p, dbm);
    p = copy_bytes(&mut line, p, b",");
    p = push_i16(&mut line, p, st.mon_ctcss as i16);
    p = copy_bytes(&mut line, p, b"\n");
    let ok = api.append_file(b"/user/spectrum_hits.csv", &line[..p]);
    api.show_toast(if ok { b"Hit Logged" } else { b"Log Error" }, 800);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    if (cmd & 0xFF) == CMD_LOG_HIT {
        log_hit(api, st);
        return 0;
    }
    let mut sb = [0u8; 64];
    sb[0] = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    if st.active_view == VIEW_HITS {
        let _ = copy_bytes(&mut sb, 12, b"Found Signals");
        unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
        return 0;
    }
    if st.active_view == VIEW_SETTINGS {
        let t = nth_packed_slice(CAT_TITLES, st.set_cat.min(4));
        let _ = copy_bytes(&mut sb, 12, t);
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
        if st.cfg.scope_fft != 0 {
            b"Audio FFT"
        } else {
            b"Scope"
        }
    } else {
        nth_packed_slice(SPAN_NAMES, st.cfg.span_idx)
    };
    let _ = copy_bytes(&mut sb, p, tag);
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
    0
}

krx_entry!(block_entry);
