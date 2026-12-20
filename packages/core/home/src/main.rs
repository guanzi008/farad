//! Farad Dual-Mode Home Launcher (`/apps/home.pkg`, P1 Paged).
//!
//! Externalizes the rich 3x2 16x16 Grid + List Home Launcher onto 2 MiB SPI Flash
//! (`0 B` resident ROM overhead), leaving only a minimal failsafe Home in internal Flash.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE, KrxApiTable,
    KrxEvent, KrxStatusBar, Op, key, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        let _ = f(cmd, api, st as *const ());
    }
}

fn sync_config(api: &KrxApiTable, st: &mut State) {
    st.is_list = u8::from(api.prop_get(prop::LAUNCHER_STYLE) != 0);
    st.show_nums = u8::from(api.prop_get(prop::SHOW_NUMBERS) != 0);
    st.show_labels = u8::from(api.prop_get(prop::SHOW_LABELS) != 0);
    st.nav_layout = api.prop_get(prop::NAV_LAYOUT) as u8;
}

fn sync_window(api: &KrxApiTable, st: &mut State) {
    let total = total_len(st);
    if st.sel >= total {
        st.sel = total.saturating_sub(1);
    }
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + 4 {
        st.top = st.sel - 3;
    }
    let vis_lo = if st.is_list != 0 {
        st.top
    } else {
        div6(st.sel) * 6
    };
    let app_lo = vis_lo.saturating_sub(2);
    let win_end = st.win_start.saturating_add(st.win_len as u16);
    if st.dirty_scan != 0
        || (st.total_apps > MAX_WIN as u16
            && (app_lo < st.win_start || app_lo.saturating_add(6).min(st.total_apps) > win_end))
    {
        st.win_start = app_lo;
        call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
    }
}

fn step(api: &KrxApiTable, st: &mut State, delta: i16) {
    let total = total_len(st) as i16;
    if total == 0 {
        return;
    }
    let mut next = (st.sel as i16) + delta;
    while next < 0 {
        next += total;
    }
    while next >= total {
        next -= total;
    }
    st.sel = next as u16;
    sync_window(api, st);
}

fn launch_selected(api: &KrxApiTable, st: &State, idx: u16) {
    let total = total_len(st);
    if idx == 0 {
        api.launch_pkg(b"/apps/vfo.pkg");
    } else if idx == 1 {
        api.launch_pkg(b"/apps/settings.pkg");
    } else if idx + 1 == total {
        let _ = api.prop_set(prop::FLASHLIGHT, 2);
    } else {
        let app_i = idx - 2;
        if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
            let fnm = cstr(&st.items[(app_i - st.win_start) as usize].file);
            let mut pbuf = [0u8; 32];
            let p = copy_bytes(&mut pbuf, 0, b"/apps/");
            let end = copy_bytes(&mut pbuf, p, fnm);
            api.launch_pkg(subslice(&pbuf, 0, end));
        }
    }
}

fn update_status_bar(api: &KrxApiTable, st: &State) {
    let mut sb = [0u8; 64];
    sb[0] = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    sb[12] = b'H';
    sb[13] = b'o';
    sb[14] = b'm';
    sb[15] = b'e';
    sb[16] = b' ';
    let total = total_len(st);
    let (a, b) = if st.is_list != 0 {
        (st.sel + 1, total)
    } else {
        (div6(st.sel) + 1, div6(total + 5).max(1))
    };
    let mut p = 17usize;
    let mut v = a;
    let mut pass = 0u8;
    unsafe {
        let sp = sb.as_mut_ptr();
        while pass < 2 {
            let mut t = 0u8;
            while v >= 10 {
                v -= 10;
                t += 1;
            }
            if t > 0 {
                *sp.add(p) = b'0' + t;
                p += 1;
            }
            *sp.add(p) = b'0' + (v as u8);
            p += 1;
            if pass == 0 {
                *sp.add(p) = b'/';
                p += 1;
                v = b;
            }
            pass += 1;
        }
    }
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
}

fn on_key(api: &KrxApiTable, st: &mut State, k: u8, state: u32) -> u32 {
    if state == key::STATE_RELEASED {
        if st.pressed != 0 && (k == key::MENU || k == key::KEY5) {
            st.pressed = 0;
            launch_selected(api, st, st.sel);
            return 1;
        }
        return 0;
    }
    if state == key::STATE_HELD && (k == key::MENU || k == key::KEY5) {
        st.pressed = 0;
        let total = total_len(st);
        let dir_off = if st.sel == 0 {
            st.vfo_dir_off
        } else if st.sel == 1 {
            st.settings_dir_off
        } else if st.sel + 1 < total {
            let app_i = st.sel - 2;
            if app_i >= st.win_start && ((app_i - st.win_start) as usize) < (st.win_len as usize) {
                st.items[(app_i - st.win_start) as usize].dir_off
            } else {
                u16::MAX
            }
        } else {
            u16::MAX
        };
        if dir_off != u16::MAX {
            api.launch_pkg_arg(b"/apps/pkgman.mod", (dir_off as usize) | 0x8000_0000);
        } else {
            api.show_toast(b"Built-in OS App", 1200);
        }
        return 1;
    }
    if state != key::STATE_PRESSED {
        return 0;
    }
    match k {
        key::UP => step(api, st, if st.is_list == 0 && st.nav_layout != 0 { -3 } else { -1 }),
        key::DOWN => step(api, st, if st.is_list == 0 && st.nav_layout != 0 { 3 } else { 1 }),
        key::KEY2 => step(api, st, if st.is_list == 0 { -3 } else { -1 }),
        key::KEY8 => step(api, st, if st.is_list == 0 { 3 } else { 1 }),
        key::KEY4 => step(api, st, -1),
        key::KEY6 => step(api, st, 1),
        key::KEY7 => step(api, st, if st.is_list == 0 { -6 } else { -4 }),
        key::KEY9 => step(api, st, if st.is_list == 0 { 6 } else { 4 }),
        key::EXIT if st.sel != 0 => {
            st.sel = 0;
            sync_window(api, st);
        }
        key::MENU | key::KEY5 => st.pressed = 1,
        key::STAR => {
            st.is_list = u8::from(st.is_list == 0);
            let _ = api.pref_set(prop::LAUNCHER_STYLE, st.is_list);
            sync_window(api, st);
        }
        key::KEY0 => {
            let _ = api.prop_set(prop::FLASHLIGHT, 2);
        }
        _ => return 0,
    }
    update_status_bar(api, st);
    1
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            sync_config(api, st);
            st.dirty_scan = 1;
            st.pressed = 0;
            sync_window(api, st);
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => on_key(api, st, ev.key, ev.payload),
                KRX_EV_ENCODER => {
                    let d = (ev.payload as i32).clamp(-6, 6) as i16;
                    if d != 0 {
                        step(api, st, d);
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_TICK => {
                    st.tick = st.tick.wrapping_add(1);
                    u32::from(st.is_list == 0 && (st.tick & 7) == 0)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            call_block(api, BLK_RENDER, CMD_RENDER, st as *const State);
            0
        }
        KRX_OP_EXIT => 0,
        _ => 0,
    }
}

krx_entry!(app_entry);
