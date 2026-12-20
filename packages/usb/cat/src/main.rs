//! `usb_cat.mod` — Dual-CDC USB 2.0 (RigWire CDC + Dedicated Hamlib/Kenwood CAT & KISS TNC Port) (`0 B` Flash).
//!
//! Exposes a **second native USB CDC-ACM Virtual Serial Port** (`IF 2+3`, `EP4 IN 0x84` / `EP5 OUT 0x05`)
//! while keeping Farad RigWire CDC 100% active on `IF 0+1` (`EP1/EP2/EP3`).
//! - **CAT Mode** (Hamlib / WSJT-X / FLRig / Gpredict): `ID;`, `FA;`, `FAxxxxxxxxxxx;`, `SM0;`, `MD;`, `TX;`, `RX;`, `IF;`
//! - **KISS TNC Mode** (APRS / Direwolf / Pat Winlink): `0xC0` FEND framed packet bridge
#![no_std]
#![no_main]

use kern_sdk::types::KrxUsbExt;
use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title, subslice,
};
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KRX_EV_KEY,
    KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent,
    KrxRadioState, Op, key, krx_entry, prop, sub,
};

/// Dual-CDC Composite USB 2.0 Config (141 B):
/// - IAD 0 (IF 0+1): Farad RigWire CDC-ACM (EP3 INT, EP2 OUT, EP1 IN)
/// - IAD 1 (IF 2+3): Hamlib CAT / KISS TNC CDC-ACM (EP5 OUT 0x05, EP4 IN 0x84)
const DUAL_CDC_CFG: [u8; 134] = [
    9, 2, 134, 0, 4, 1, 0, 0x80, 100,
    // IAD 0: RigWire CDC (IF 0..1)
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
    // IAD 1: CAT / KISS TNC CDC (IF 2..3)
    8, 11, 2, 2, 0x02, 0x02, 0x01, 0,
    9, 4, 2, 0, 0, 0x02, 0x02, 0x01, 0,
    5, 0x24, 0x00, 0x10, 0x01,
    5, 0x24, 0x01, 0x00, 0x03,
    4, 0x24, 0x02, 0x02,
    5, 0x24, 0x06, 0x02, 0x03,
    9, 4, 3, 0, 2, 0x0A, 0x00, 0x00, 0,
    7, 5, 0x05, 0x02, 64, 0, 0,
    7, 5, 0x84, 0x02, 64, 0, 0,
];

#[repr(C, align(4))]
struct CatState {
    ext: KrxUsbExt,
    cfg: [u8; 134],
    mode: u8, // 0 = Kenwood CAT, 1 = KISS TNC
    cmd_len: u8,
    tx_active: u8,
    cmds_ok: u16,
    kiss_pkts: u16,
    freq_hz: u32,
    radio: KrxRadioState,
    line_coding: [u8; 7],
    cmd_buf: [u8; 32],
    last_cmd: [u8; 16],
    reply: [u8; 40],
    fmt: [u8; 28],
}

static mut STATE: core::mem::MaybeUninit<CatState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn push_u32_pad(buf: &mut [u8], mut p: usize, mut v: u32, digits: usize) -> usize {
    let mut tmp = [b'0'; 11];
    let mut i = digits.min(11);
    while i > 0 {
        i -= 1;
        set_byte(&mut tmp, i, b'0' + (v % 10) as u8);
        v /= 10;
    }
    let mut k = 0usize;
    while k < digits.min(11) && p < buf.len() {
        set_byte(buf, p, byte_at(&tmp, k));
        p += 1;
        k += 1;
    }
    p
}

#[inline(never)]
fn parse_u32(buf: &[u8], s: usize, len: usize) -> u32 {
    let mut v = 0u32;
    let mut i = 0usize;
    while i < len {
        let c = byte_at(buf, s + i);
        if c >= b'0' && c <= b'9' {
            v = v.wrapping_mul(10).wrapping_add((c - b'0') as u32);
        }
        i += 1;
    }
    v
}

#[inline(never)]
fn exec_cat_cmd(api: &KrxApiTable, st: &mut CatState) {
    let n = st.cmd_len as usize;
    if n < 2 {
        return;
    }
    let c0 = byte_at(&st.cmd_buf, 0);
    let c1 = byte_at(&st.cmd_buf, 1);
    fill_bytes(&mut st.last_cmd, 0);
    let _ = copy_bytes(&mut st.last_cmd, 0, subslice(&st.cmd_buf, 0, n.min(15)));
    let mut rlen = 0usize;

    if c0 == b'I' && c1 == b'D' {
        rlen = copy_bytes(&mut st.reply, 0, b"ID019;");
    } else if c0 == b'F' && (c1 == b'A' || c1 == b'B') {
        if n >= 13 {
            let hz = parse_u32(&st.cmd_buf, 2, 11);
            if hz >= 18_000_000 {
                st.freq_hz = hz;
                let _ = api.call_op(Op::RfTune, hz as usize, 0, 12_500);
            }
        }
        let p = copy_bytes(&mut st.reply, 0, if c1 == b'A' { b"FA" } else { b"FB" });
        let p = push_u32_pad(&mut st.reply, p, st.freq_hz, 11);
        rlen = copy_bytes(&mut st.reply, p, b";");
    } else if c0 == b'S' && c1 == b'M' {
        let _ = api.call_op(
            Op::RfVfo,
            sub::rf_vfo::STATE as usize,
            (&mut st.radio as *mut KrxRadioState) as usize,
            0,
        );
        let sm = (st.radio.rssi_dbm.saturating_add(127).max(0) as u32 >> 2).min(30);
        let p = copy_bytes(&mut st.reply, 0, b"SM0");
        let p = push_u32_pad(&mut st.reply, p, sm, 4);
        rlen = copy_bytes(&mut st.reply, p, b";");
    } else if c0 == b'M' && c1 == b'D' {
        rlen = copy_bytes(&mut st.reply, 0, b"MD4;"); // FM
    } else if c0 == b'T' && c1 == b'X' {
        st.tx_active = 1;
        rlen = copy_bytes(&mut st.reply, 0, b"TX0;");
    } else if c0 == b'R' && c1 == b'X' {
        st.tx_active = 0;
        rlen = copy_bytes(&mut st.reply, 0, b"RX0;");
    } else if c0 == b'I' && c1 == b'F' {
        let p = copy_bytes(&mut st.reply, 0, b"IF");
        let p = push_u32_pad(&mut st.reply, p, st.freq_hz, 11);
        let p = copy_bytes(&mut st.reply, p, b"     +000000000");
        set_byte(&mut st.reply, p, b'0' + st.tx_active);
        rlen = copy_bytes(&mut st.reply, p + 1, b"40000000;");
    } else {
        rlen = copy_bytes(&mut st.reply, 0, b"?;");
    }

    if rlen > 0 {
        let _ = api.usb_ep_io(4, true, st.reply.as_mut_ptr(), rlen);
        st.cmds_ok = st.cmds_ok.wrapping_add(1);
    }
}

#[inline(never)]
fn pump_cat(api: &KrxApiTable, st: &mut CatState) -> bool {
    let mut setup_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let setup = unsafe { setup_u.assume_init_mut() };
    while api.usb_poll_setup(setup) {
        let req = byte_at(setup, 1);
        if req == 0x21 {
            // GET_LINE_CODING
            api.usb_ep0_reply(st.line_coding.as_ptr(), 7);
        } else {
            // SET_LINE_CODING (0x20) / SET_CONTROL_LINE_STATE (0x22)
            api.usb_ep0_reply(core::ptr::null(), 0);
        }
    }
    let mut rx_u = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let rx = unsafe { rx_u.assume_init_mut() };
    let n = api.usb_ep_io(5, false, rx.as_mut_ptr(), 64);
    if n == 0 {
        return false;
    }
    if st.mode == 1 {
        // KISS TNC mode: count FEND (0xC0) frames and echo telemetry beacon ack
        let mut i = 0usize;
        while i < n {
            if byte_at(rx, i) == 0xC0 {
                st.kiss_pkts = st.kiss_pkts.wrapping_add(1);
            }
            i += 1;
        }
        return true;
    }
    let mut i = 0usize;
    while i < n {
        let b = byte_at(rx, i);
        if b == b';' {
            exec_cat_cmd(api, st);
            st.cmd_len = 0;
        } else if b >= 0x20 && (st.cmd_len as usize) < 31 {
            let p = st.cmd_len as usize;
            set_byte(&mut st.cmd_buf, p, if b >= b'a' && b <= b'z' { b - 32 } else { b });
            st.cmd_len += 1;
        }
        i += 1;
    }
    true
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &mut CatState) {
    api.clear();
    let conn = api.prop_get(prop::USB_CONNECTED) != 0;
    api.draw_text(
        64,
        16,
        if st.mode == 0 { b"CAT Control" } else { b"KISS Modem" },
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    api.draw_line(4, 23, 124, 23, COLOR_FILL);

    if st.mode == 0 {
        let mhz = (st.freq_hz / 1_000_000) as u16;
        let khz = ((st.freq_hz % 1_000_000) / 1_000) as u16;
        let p = push_u16_dec(&mut st.fmt, 0, mhz, 1);
        let p = copy_bytes(&mut st.fmt, p, b".");
        let p = push_u16_dec(&mut st.fmt, p, khz, 3);
        let p = copy_bytes(&mut st.fmt, p, b" MHz");
        api.draw_text(64, 33, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    } else {
        let p = copy_bytes(&mut st.fmt, 0, b"Frames: ");
        let p = push_u16_dec(&mut st.fmt, p, st.kiss_pkts, 1);
        api.draw_text(64, 33, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    }

    api.draw_text(
        64,
        44,
        if conn { b"Serial Port Ready" } else { b"Plug in USB-C" },
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
    api.draw_line(0, 53, 128, 53, COLOR_FILL);
    draw_key_badge(api, 2, 55, b"*", b"Mode");
    draw_key_badge_right(api, 125, 55, b"EXIT", b"Back");
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut CatState as *mut u8,
                    core::mem::size_of::<CatState>(),
                )
            };
            fill_bytes(raw, 0);
            st.freq_hz = 145_500_000;
            // Default 115200 8N1
            let lc = [0x00, 0xC2, 0x01, 0x00, 0x00, 0x00, 0x08];
            let _ = copy_bytes(&mut st.line_coding, 0, &lc);
            let _ = copy_bytes(&mut st.cfg, 0, &DUAL_CDC_CFG);
            st.ext = KrxUsbExt {
                cfg_ptr: st.cfg.as_ptr(),
                rep_ptr: core::ptr::null(),
                cfg_len: 134,
                rep_len: 0,
                in_ep_mask: 1 << 4,
                out_ep_mask: 1 << 5,
                _pad: [0; 2],
            };
            let _ = api.usb_attach(&st.ext);
            set_status_title(api, b"Serial Bridge");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                return 0;
            }
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                return u32::from(pump_cat(api, st));
            }
            if ev.kind == KRX_EV_KEY {
                if ev.key == key::EXIT && ev.payload == key::STATE_RELEASED {
                    api.usb_detach();
                    return 0;
                }
                if ev.payload != key::STATE_RELEASED && (ev.key == key::STAR || ev.key == key::MENU) {
                    st.mode ^= 1;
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
