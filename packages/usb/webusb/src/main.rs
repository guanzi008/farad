//! `usb_webusb.mod` — Composite USB 2.0 (RigWire CDC + Vendor-Specific High-Speed Raw Bulk Pipe) (`0 B` Flash).
//!
//! Exposes a driverless Vendor Class (`0xFF`) Bulk IN/OUT interface (`IF 2`, `EP4 IN 0x84` + `EP5 OUT 0x05`)
//! for Chrome/Edge WebUSB web dashboards and `libusb`/`pyusb` high-speed live telemetry streaming
//! (RSSI, battery mV/%, tick, properties, remote control) while keeping RigWire CDC 100% live!
#![no_std]
#![no_main]

use kern_sdk::types::KrxUsbExt;
use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title, subslice,
};
use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KRX_EV_KEY,
    KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent,
    KrxRadioState, Op, key, krx_entry, prop, sub,
};

/// Composite USB 2.0 Config (98 B): CDC ACM (IF 0+1) + Vendor Class 0xFF Bulk IN/OUT (IF 2, EP4 IN / EP5 OUT).
const COMP_WEBUSB_CFG: [u8; 98] = [
    9, 2, 98, 0, 3, 1, 0, 0x80, 100,
    8, 11, 0, 2, 0x02, 0x02, 0x01, 0,
    9, 4, 0, 0, 1, 0x02, 0x02, 0x01, 0,
    5, 0x24, 0x00, 0x10, 0x01,
    5, 0x24, 0x01, 0x00, 0x01,
    4, 0x24, 0x02, 0x02,
    5, 0x24, 0x06, 0x00, 0x01,
    7, 5, 0x83, 0x03, 8, 0, 16,
    9, 4, 1, 0, 2, 0x0A, 0x00, 0x00, 0,
    7, 5, 0x02, 0x02, 64, 0, 0,
    7, 5, 0x81, 0x02, 64, 0, 0,
    // Interface 2: Vendor-Specific Bulk Pipe (Class 0xFF, Subclass 0x4B 'K', Proto 0x01)
    9, 4, 2, 0, 2, 0xFF, 0x4B, 0x01, 0,
    7, 5, 0x84, 0x02, 64, 0, 0,
    7, 5, 0x05, 0x02, 64, 0, 0,
];

#[repr(C, align(4))]
struct WebUsbState {
    ext: KrxUsbExt,
    cfg: [u8; 98],
    streaming: u8,
    seq: u16,
    tx_pkts: u16,
    rx_pkts: u16,
    radio: KrxRadioState,
    pkt: [u8; 16],
    fmt: [u8; 28],
}

static mut STATE: core::mem::MaybeUninit<WebUsbState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn send_telemetry(api: &KrxApiTable, st: &mut WebUsbState) {
    let _ = api.call_op(
        Op::RfVfo,
        sub::rf_vfo::STATE as usize,
        (&mut st.radio as *mut KrxRadioState) as usize,
        0,
    );
    let mv = api.prop_get(prop::BATT_MV) as u16;
    let pkt = &mut st.pkt;
    set_byte(pkt, 0, 0x4B); // 'K'
    set_byte(pkt, 1, 0x57); // 'W'
    set_byte(pkt, 2, (st.seq & 0xFF) as u8);
    set_byte(pkt, 3, (st.seq >> 8) as u8);
    set_byte(pkt, 4, api.prop_get(prop::BATT_PCT));
    set_byte(pkt, 5, (mv & 0xFF) as u8);
    set_byte(pkt, 6, (mv >> 8) as u8);
    set_byte(pkt, 7, st.radio.rssi_dbm as u8);
    set_byte(pkt, 8, api.prop_get(prop::FLASHLIGHT));
    set_byte(pkt, 9, api.proc_count());
    set_byte(pkt, 10, st.streaming);
    set_byte(pkt, 11, 5); // ABI v5
    if api.usb_ep_io(4, true, pkt.as_mut_ptr(), 12) == 12 {
        st.seq = st.seq.wrapping_add(1);
        st.tx_pkts = st.tx_pkts.wrapping_add(1);
    }
}

#[inline(never)]
fn pump_webusb(api: &KrxApiTable, st: &mut WebUsbState) -> bool {
    let mut setup_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let setup = unsafe { setup_u.assume_init_mut() };
    while api.usb_poll_setup(setup) {
        api.usb_ep0_reply(core::ptr::null(), 0);
    }
    let mut rx_u = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let rx = unsafe { rx_u.assume_init_mut() };
    let n = api.usb_ep_io(5, false, rx.as_mut_ptr(), 64);
    let mut moved = false;
    if n >= 1 {
        st.rx_pkts = st.rx_pkts.wrapping_add(1);
        match byte_at(rx, 0) {
            0x01 if n >= 2 => st.streaming = u8::from(byte_at(rx, 1) != 0),
            0x02 => send_telemetry(api, st),
            0x03 if n >= 3 => {
                let _ = api.prop_set(byte_at(rx, 1), byte_at(rx, 2));
                send_telemetry(api, st);
            }
            0x04 if n >= 2 => {
                let v = api.prop_get(byte_at(rx, 1));
                let mut rsp = [0x04, byte_at(rx, 1), v];
                let _ = api.usb_ep_io(4, true, rsp.as_mut_ptr(), 3);
                st.tx_pkts = st.tx_pkts.wrapping_add(1);
            }
            0x05 => api.play_beep(if n >= 2 { byte_at(rx, 1) } else { 1 }),
            _ => {}
        }
        moved = true;
    }
    if st.streaming != 0 {
        send_telemetry(api, st);
        moved = true;
    }
    moved
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &mut WebUsbState) {
    api.clear();
    let conn = api.prop_get(prop::USB_CONNECTED) != 0;
    api.draw_text(
        64,
        16,
        if conn { b"USB Stream" } else { b"Plug in USB-C" },
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    api.draw_line(4, 23, 124, 23, COLOR_FILL);
    api.draw_text(
        64,
        33,
        if st.streaming != 0 { b"Telemetry: Live" } else { b"Telemetry: Paused" },
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    let p = copy_bytes(&mut st.fmt, 0, b"Sent ");
    let p = push_u16_dec(&mut st.fmt, p, st.tx_pkts, 1);
    let p = copy_bytes(&mut st.fmt, p, b"  Recv ");
    let p = push_u16_dec(&mut st.fmt, p, st.rx_pkts, 1);
    api.draw_text(64, 44, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
    api.draw_line(0, 53, 128, 53, COLOR_FILL);
    draw_key_badge(api, 2, 55, b"M", if st.streaming != 0 { b"Pause" } else { b"Resume" });
    draw_key_badge_right(api, 125, 55, b"EXIT", b"Back");
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut WebUsbState as *mut u8,
                    core::mem::size_of::<WebUsbState>(),
                )
            };
            fill_bytes(raw, 0);
            st.streaming = 1;
            let _ = copy_bytes(&mut st.cfg, 0, &COMP_WEBUSB_CFG);
            st.ext = KrxUsbExt {
                cfg_ptr: st.cfg.as_ptr(),
                rep_ptr: core::ptr::null(),
                cfg_len: 98,
                rep_len: 0,
                in_ep_mask: 1 << 4,
                out_ep_mask: 1 << 5,
                _pad: [0; 2],
            };
            let _ = api.usb_attach(&st.ext);
            set_status_title(api, b"USB Stream");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                return 0;
            }
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                return u32::from(pump_webusb(api, st));
            }
            if ev.kind == KRX_EV_KEY {
                if ev.key == key::EXIT && ev.payload == key::STATE_RELEASED {
                    api.usb_detach();
                    return 0;
                }
                if ev.payload != key::STATE_RELEASED && (ev.key == key::MENU || ev.key == key::KEY5) {
                    st.streaming ^= 1;
                    return 1;
                }
            }
            0
        }
        KRX_OP_RENDER => {
            render(api, st);
            1
        }
        KRX_OP_EXIT => {
            api.usb_detach();
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
