//! P1 v2 Block 6 (`page_storage`): Matoz Font Locator, CRC-32 Config, CSV Logger & Graph Rescale.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, KrxApiTable, KrxSysInfo, Op, krx_entry, nth_packed_slice, prop,
    sub,
};
use shared::*;

fn cfg_bytes_mut(cfg: &mut ThermoCfg) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(cfg as *mut ThermoCfg as *mut u8, 32) }
}

fn cfg_bytes(cfg: &ThermoCfg) -> &[u8] {
    unsafe { core::slice::from_raw_parts(cfg as *const ThermoCfg as *const u8, 32) }
}

fn cfg_reset_defaults(cfg: &mut ThermoCfg) {
    fill_bytes(cfg_bytes_mut(cfg), 0);
    cfg.fourcc = CFG_FOURCC;
    cfg.ver = CFG_VER;
    cfg.iv_idx = 1; // 30 s
    cfg.graph_fill = 1;
    cfg.alarm_sound = 1;
    cfg.ramb_x10 = 220;
    cfg.lo_alarm_c = -128; // Off
}

#[inline(never)]
fn cfg_save(api: &KrxApiTable, st: &mut State) {
    st.cfg.fourcc = CFG_FOURCC;
    st.cfg.ver = CFG_VER;
    st.cfg.crc32 = api.crc32(subslice(cfg_bytes(&st.cfg), 0, 28));
    let _ = api.write_file(CFG_PATH, cfg_bytes(&st.cfg));
}

#[inline(never)]
fn locate_font_asset(api: &KrxApiTable, st: &mut State) {
    let mut raw = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let buf = unsafe { raw.assume_init_mut() };
    let mut base = 0u32;
    while base < 768 {
        let n = api.read_file_at(PKG_PATH, base, buf);
        if n < 4 {
            break;
        }
        let mut i = 0usize;
        while i + 3 < n {
            let b0 = unsafe { core::ptr::read_volatile(buf.as_ptr().add(i)) };
            if b0 == 16
                && byte_at(buf, i + 1) == 11
                && byte_at(buf, i + 2) == 12
                && byte_at(buf, i + 3) == 240
            {
                st.font_off = (base as usize + i + 4) as u16;
                return;
            }
            i += 1;
        }
        base += 60;
    }
}

fn cfg_load_and_detect(api: &KrxApiTable, st: &mut State) {
    locate_font_asset(api, st);

    let mut det = MODEL_K1;
    let mut si_raw = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    fill_bytes(
        unsafe {
            core::slice::from_raw_parts_mut(
                si_raw.as_mut_ptr() as *mut u8,
                core::mem::size_of::<KrxSysInfo>(),
            )
        },
        0,
    );
    if api.sys_info(unsafe { si_raw.assume_init_mut() }) {
        let info = unsafe { si_raw.assume_init_ref() };
        if (info.flags & KRX_SYS_INFO_FLAG_HAS_SOFT_PWR) != 0 {
            det = MODEL_K10;
        }
    }
    if det == MODEL_K1 {
        let m = api.prop_get(prop::MODEL);
        if m == 1 { det = MODEL_K5; } else if m == 3 { det = MODEL_K10; }
    }
    st.detected_model = det;

    fill_bytes(cfg_bytes_mut(&mut st.cfg), 0);
    let n = api.read_file(CFG_PATH, cfg_bytes_mut(&mut st.cfg));
    let ok = n == 32
        && st.cfg.fourcc == CFG_FOURCC
        && st.cfg.ver == CFG_VER
        && st.cfg.crc32 == api.crc32(subslice(cfg_bytes(&st.cfg), 0, 28));
    if ok {
        st.cfg.ofs_x10 = st.cfg.ofs_x10.clamp(-50, 50);
        if st.cfg.model > MODEL_K10 { st.cfg.model = MODEL_AUTO; }
        if st.cfg.iv_idx > 3 { st.cfg.iv_idx = 1; }
        st.cfg.fahr &= 1;
        st.cfg.graph_fill &= 1;
        st.cfg.alarm_sound &= 1;
        if st.cfg.autolog_idx > 3 { st.cfg.autolog_idx = 0; }
        if st.cfg.resid_x10 < -150 || st.cfg.resid_x10 > 150 { st.cfg.rflag = 0; }
        if st.cfg.hi_alarm_c != 0 && !(5..=60).contains(&st.cfg.hi_alarm_c) { st.cfg.hi_alarm_c = 0; }
        if st.cfg.lo_alarm_c != -128 && !(-20..=40).contains(&st.cfg.lo_alarm_c) { st.cfg.lo_alarm_c = -128; }
    } else {
        cfg_reset_defaults(&mut st.cfg);
    }
}

fn read_hms(api: &KrxApiTable, st: &State) -> (u8, u8, u8) {
    let mut rtc_raw = core::mem::MaybeUninit::<[u8; 7]>::uninit();
    let rtc = unsafe { rtc_raw.assume_init_mut() };
    if api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_GET as usize,
        rtc.as_mut_ptr() as usize,
        0,
    ) == 0
    {
        return (byte_at(rtc, 4), byte_at(rtc, 5), byte_at(rtc, 6));
    }
    let tot = st.uptime_s;
    let hr = udiv32(api, tot, 3600);
    let rem = tot - hr * 3600;
    let mn = udiv32(api, rem, 60);
    let sc = rem - mn * 60;
    ((hr & 0xFF) as u8, mn as u8, sc as u8)
}

fn record_log(api: &KrxApiTable, st: &mut State, tag: u8) {
    let (hr, mn, sc) = read_hms(api, st);
    let head = if (st.ring_head as usize) < LOG_RING_MAX { st.ring_head as usize } else { 0 };
    let slot = unsafe { st.ring.get_unchecked_mut(head) };
    slot.hr = hr;
    slot.min = mn;
    slot.sec = sc;
    slot.tag = tag;
    slot.amb_x10 = st.sm_x10 as i16;
    slot.chip_x10 = st.chip_x10 as i16;

    st.ring_head = if head + 1 >= LOG_RING_MAX { 0 } else { (head + 1) as u8 };
    if (st.ring_cnt as usize) < LOG_RING_MAX { st.ring_cnt += 1; }

    let mut line_raw = core::mem::MaybeUninit::<[u8; 48]>::uninit();
    let line = unsafe { line_raw.assume_init_mut() };
    let mut p = push_2d(api, line, 0, hr);
    set_byte(line, p, b':');
    p = push_2d(api, line, p + 1, mn);
    set_byte(line, p, b':');
    p = push_2d(api, line, p + 1, sc);
    set_byte(line, p, b',');
    p = push_signed_fixed1(
        line,
        p + 1,
        (st.sm_x10 + st.cfg.ofs_x10 as i32).clamp(-999, 1500) as i16,
        false,
    );
    set_byte(line, p, b',');
    p = push_signed_fixed1(line, p + 1, st.chip_x10.clamp(-999, 1500) as i16, false);
    set_byte(line, p, b',');
    p = push_signed_fixed1(line, p + 1, (-st.heat_x10).clamp(-999, 999) as i16, true);
    set_byte(line, p, b',');
    p = copy_bytes(line, p + 1, nth_packed_slice(TAG_NAMES, tag & 3));
    set_byte(line, p, b'\n');
    p += 1;

    if st.csv_count == 0 {
        let _ = api.append_file(LOG_CSV_PATH, b"time,ambient_c,chip_c,heat_c,tag\n");
    }
    if api.append_file(LOG_CSV_PATH, subslice(line, 0, p)) {
        st.csv_count = st.csv_count.saturating_add(1);
        st.last_csv_ok = 1;
    } else {
        st.last_csv_ok = 0;
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd {
        STO_LOAD_AND_DETECT => { cfg_load_and_detect(api, st); 1 }
        STO_SAVE_CFG => { cfg_save(api, st); 1 }
        STO_CLEAR_LOGS => {
            st.ring_head = 0;
            st.ring_cnt = 0;
            st.log_scroll = 0;
            st.csv_count = 0;
            let _ = api.remove_file(LOG_CSV_PATH);
            1
        }
        STO_GRAPH_RESCALE => {
            let old_idx = st.cfg.iv_idx & 3;
            if old_idx >= 3 {
                st.cfg.iv_idx = 0;
                st.graph_n = 1;
                st.graph_sec = 0;
                st.acc = 0;
                st.die_acc = 0;
                st.acc_n = 0;
                st.graph_k = 0;
                st.graph_base = (st.amb_x10 * 2) as i16;
                st.graph[0] = 0;
                st.die_graph[0] = ((st.chip_x10 - st.amb_x10 - 80) >> 1).clamp(-127, 127) as i8;
                st.scrub_on = 0;
                st.scrub_idx = 0;
            } else {
                let r: usize = match old_idx { 0 => 3, 1 => 2, _ => 5 };
                st.cfg.iv_idx = old_idx + 1;
                let n = (st.graph_n as usize).max(1);
                let m = (udiv32(api, (n - 1) as u32, r as u32) as usize) + 1;
                let mut src = n - 1 - (m - 1) * r;
                let mut w = 0usize;
                while w < m {
                    unsafe {
                        *st.graph.get_unchecked_mut(w) = *st.graph.get_unchecked(src);
                        *st.die_graph.get_unchecked_mut(w) = *st.die_graph.get_unchecked(src);
                    }
                    src += r;
                    w += 1;
                }
                st.graph_n = m as u8;
                st.scrub_idx = st.scrub_idx.min(st.graph_n.saturating_sub(1));
            }
            cfg_save(api, st);
            1
        }
        c if c >= STO_LOG_BASE => { record_log(api, st, (c - STO_LOG_BASE) as u8 & 3); 1 }
        _ => 0,
    }
}

krx_entry!(page_entry);
