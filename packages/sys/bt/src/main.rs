//! Farad Modular Bluetooth Coprocessor Module (`/apps/bt.mod`).
//!
//! Zero firmware Flash overhead on monochrome/non-BT radios; on Bluetooth-equipped targets
//! (e.g. UV-K10 Pro `PHY6235SC` over `USART3` port 2), provides power control, device identity,
//! and live coprocessor link probing via `Op::IoSerial` port 2.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB,
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START,
    KRX_SYS_INFO_FLAG_HAS_BLUETOOTH, KrxApiTable, KrxEvent, KrxSysInfo, Op, icon, key, krx_entry,
    sub,
    util::{draw_key_badge, draw_key_badge_right, set_status_title},
};

const COPROC_PORT: usize = 2 << 8;

#[repr(C)]
struct BtState {
    has_bt: u8,
    powered: u8,
    sel: u8,
    probe_rx: u8,
    mac: [u8; 6],
}

static mut STATE: BtState = BtState {
    has_bt: 0,
    powered: 0,
    sel: 0,
    probe_rx: 0,
    mac: [0; 6],
};

#[inline(never)]
fn set_bt_power(api: &KrxApiTable, on: bool) {
    let _ = api.call_op(
        Op::IoSerial,
        (sub::io_serial::FLUSH as usize) | COPROC_PORT,
        usize::from(on),
        0,
    );
}

#[inline(never)]
fn probe_coproc(api: &KrxApiTable) -> u8 {
    // Send a 4-byte stock/CPRC attention ping and drain any immediate response bytes.
    let ping: [u8; 4] = [0xAB, 0xCD, 0xDC, 0xBA];
    let _ = api.call_op(
        Op::IoSerial,
        (sub::io_serial::WRITE as usize) | COPROC_PORT,
        ping.as_ptr() as usize,
        ping.len(),
    );
    let mut rx = [0u8; 16];
    let got = api.call_op(
        Op::IoSerial,
        (sub::io_serial::READ as usize) | COPROC_PORT,
        rx.as_mut_ptr() as usize,
        rx.len(),
    );
    got.min(255) as u8
}

#[inline(never)]
fn fmt_mac(mac: &[u8; 6], out: &mut [u8; 17]) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut i = 0usize;
    let mut p = 0usize;
    while i < 6 {
        if i > 0 {
            out[p] = b':';
            p += 1;
        }
        let b = mac[i];
        out[p] = HEX[(b >> 4) as usize];
        out[p + 1] = HEX[(b & 0x0F) as usize];
        p += 2;
        i += 1;
    }
}

#[inline(never)]
fn draw_row(api: &KrxApiTable, y: i16, label: &[u8], val: &[u8], sel: bool) {
    if sel {
        api.fill_rect(3, y, 122, 10, COLOR_FILL);
        api.clear_corners(3, y, 122, 10);
    }
    let fg = if sel { COLOR_CLEAR } else { COLOR_FILL };
    api.draw_text(7, y + 7, label, FONT_TOMTHUMB, fg, ALIGN_LEFT);
    api.draw_text(121, y + 7, val, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
}

fn render(api: &KrxApiTable, st: &BtState) {
    api.clear();
    if st.has_bt == 0 {
        api.draw_icon(60, 18, icon::BLUETOOTH, COLOR_FILL);
        api.draw_text(64, 34, b"Bluetooth Unavailable", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 44, b"No BLE coprocessor", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        draw_key_badge_right(api, 126, 55, b"EXIT", b"Back");
        return;
    }

    draw_row(
        api,
        12,
        b"Radio Power",
        if st.powered != 0 { b"ON" } else { b"OFF" },
        st.sel == 0,
    );
    draw_row(
        api,
        23,
        b"Probe Link",
        if st.probe_rx > 0 { b"OK" } else { b"Ping" },
        st.sel == 1,
    );
    draw_row(api, 34, b"Coprocessor", b"PHY6235SC", false);
    let mut mac_buf = [0u8; 17];
    fmt_mac(&st.mac, &mut mac_buf);
    draw_row(api, 44, b"MAC", &mac_buf, false);

    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    draw_key_badge(api, 2, 56, b"M", if st.sel == 0 { b"Toggle" } else { b"Ping" });
    draw_key_badge_right(api, 126, 56, b"EXIT", b"Back");
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *core::ptr::addr_of_mut!(STATE) };
    match op {
        KRX_OP_START => {
            set_status_title(api, b"Bluetooth");
            let mut si = core::mem::MaybeUninit::<KrxSysInfo>::zeroed();
            if api.sys_info(unsafe { si.assume_init_mut() }) {
                let info = unsafe { si.assume_init_ref() };
                st.has_bt = u8::from((info.flags & KRX_SYS_INFO_FLAG_HAS_BLUETOOTH) != 0);
                st.mac = info.mac;
            }
            st.sel = 0;
            st.probe_rx = 0;
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                return 0;
            }
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_ENCODER && st.has_bt != 0 {
                st.sel ^= 1;
                return 1;
            }
            if ev.kind != KRX_EV_KEY || ev.payload != key::STATE_PRESSED {
                return 0;
            }
            if ev.key == key::EXIT {
                return 0;
            }
            if st.has_bt == 0 {
                return 1;
            }
            match ev.key {
                key::UP | key::DOWN => {
                    st.sel ^= 1;
                    1
                }
                key::MENU | key::KEY5 => {
                    if st.sel == 0 {
                        st.powered ^= 1;
                        set_bt_power(api, st.powered != 0);
                        api.show_toast(
                            if st.powered != 0 { b"BT Powered On" } else { b"BT Powered Off" },
                            800,
                        );
                    } else {
                        st.probe_rx = probe_coproc(api);
                        api.show_toast(
                            if st.probe_rx > 0 { b"Link Active" } else { b"No Response" },
                            800,
                        );
                    }
                    1
                }
                _ => 1,
            }
        }
        KRX_OP_RENDER => {
            render(api, st);
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
