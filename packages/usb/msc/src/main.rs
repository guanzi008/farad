//! `usb_msc.mod` — Composite USB 2.0 (CDC RigWire + Read/Write FAT16 Mass Storage) (`0 B` Flash).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::types::KrxUsbExt;
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KRX_EV_KEY,
    KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent,
    key, krx_entry, prop,
};
use shared::*;

/// Composite USB 2.0 Config Descriptor (98 B):
/// - IAD + IF 0/1: CDC ACM (EP3 IN 0x83, EP1 IN 0x81, EP2 OUT 0x02) -> RigWire stays 100% live!
/// - IF 2: Mass Storage Bulk-Only (EP4 IN 0x84, EP4 OUT 0x04, 64 B Bulk)
const COMP_MSC_CFG: [u8; 98] = [
    // Config Header (9 B)
    0x09, 0x02, 98, 0x00, 0x03, 0x01, 0x05, 0xC0, 50,
    // IAD for CDC (8 B)
    0x08, 0x0B, 0x00, 0x02, 0x02, 0x02, 0x01, 0x04,
    // IF 0: CDC Comm (9 B)
    0x09, 0x04, 0x00, 0x00, 0x01, 0x02, 0x02, 0x01, 0x04,
    // CDC Functional Descriptors (19 B)
    0x05, 0x24, 0x00, 0x10, 0x01,
    0x05, 0x24, 0x01, 0x00, 0x01,
    0x04, 0x24, 0x02, 0x02,
    0x05, 0x24, 0x06, 0x00, 0x01,
    // EP3 IN Notif (7 B)
    0x07, 0x05, 0x83, 0x03, 16, 0x00, 0x10,
    // IF 1: CDC Data (9 B)
    0x09, 0x04, 0x01, 0x00, 0x02, 0x0A, 0x00, 0x00, 0x00,
    // EP1 IN Bulk 64 B + EP2 OUT Bulk 64 B (14 B)
    0x07, 0x05, 0x81, 0x02, 64, 0x00, 0x00,
    0x07, 0x05, 0x02, 0x02, 64, 0x00, 0x00,
    // IF 2: MSC Bulk-Only SCSI (9 B)
    0x09, 0x04, 0x02, 0x00, 0x02, 0x08, 0x06, 0x50, 0x00,
    // EP4 IN Bulk 64 B + EP4 OUT Bulk 64 B (14 B)
    0x07, 0x05, 0x84, 0x02, 64, 0x00, 0x00,
    0x07, 0x05, 0x04, 0x02, 64, 0x00, 0x00,
];

const INQUIRY_RESP: [u8; 36] = [
    0x00, 0x80, 0x02, 0x02, 31, 0, 0, 0,
    b'K', b'E', b'R', b'N', b' ', b' ', b' ', b' ',
    b'U', b'S', b'B', b' ', b'F', b'l', b'a', b's', b'h', b' ', b'D', b'r', b'i', b'v', b'e', b' ',
    b'2', b'.', b'0', b' ',
];

static mut STATE: core::mem::MaybeUninit<MscState> = core::mem::MaybeUninit::uninit();

#[inline(always)]
fn be32(b: &[u8], o: usize) -> u32 {
    ((byte_at(b, o) as u32) << 24)
        | ((byte_at(b, o + 1) as u32) << 16)
        | ((byte_at(b, o + 2) as u32) << 8)
        | (byte_at(b, o + 3) as u32)
}

#[inline(never)]
fn load_sector(api: &KrxApiTable, st: &mut MscState) {
    let _ = call_paged(api, 0, st, 1);
}

#[inline(never)]
fn reply_in(st: &mut MscState, data: &[u8], data_len: u32) {
    let n = (data_len as usize).min(data.len());
    let _ = copy_bytes(&mut st.sec_buf, 0, subslice(data, 0, n));
    st.tx_len = n as u16;
    st.residue = data_len.saturating_sub(n as u32);
    st.bot_state = MSC_DATA_IN;
}

#[inline(never)]
fn handle_cbw(api: &KrxApiTable, st: &mut MscState, cbw: &[u8; 64]) {
    if byte_at(cbw, 0) != 0x55
        || byte_at(cbw, 1) != 0x53
        || byte_at(cbw, 2) != 0x42
        || byte_at(cbw, 3) != 0x43
    {
        return;
    }
    st.cbw_tag = (byte_at(cbw, 4) as u32)
        | ((byte_at(cbw, 5) as u32) << 8)
        | ((byte_at(cbw, 6) as u32) << 16)
        | ((byte_at(cbw, 7) as u32) << 24);
    let data_len = (byte_at(cbw, 8) as u32)
        | ((byte_at(cbw, 9) as u32) << 8)
        | ((byte_at(cbw, 10) as u32) << 16)
        | ((byte_at(cbw, 11) as u32) << 24);
    let op = byte_at(cbw, 15);
    st.cbw_cnt = st.cbw_cnt.wrapping_add(1);
    st.last_op = op;
    st.csw_status = 0;
    st.residue = 0;
    st.rem_blocks = 0;
    st.sec_off = 0;
    st.tx_len = 0;

    match op {
        0x00 | 0x1B | 0x1E | 0x2F | 0x35 => st.bot_state = MSC_SEND_CSW,
        0x12 => reply_in(st, &INQUIRY_RESP, data_len),
        0x23 => {
            let resp = [
                0, 0, 0, 8,
                (TOTAL_SECTORS >> 24) as u8, (TOTAL_SECTORS >> 16) as u8,
                (TOTAL_SECTORS >> 8) as u8, TOTAL_SECTORS as u8,
                0x02, 0x00, 0x02, 0x00,
            ];
            reply_in(st, &resp, data_len);
        }
        0x25 => {
            let last = TOTAL_SECTORS - 1;
            let resp = [
                (last >> 24) as u8, (last >> 16) as u8, (last >> 8) as u8, last as u8,
                0, 0, 0x02, 0x00,
            ];
            reply_in(st, &resp, data_len);
        }
        0x1A => reply_in(st, &[0x03, 0, 0, 0], data_len),
        0x5A => reply_in(st, &[0, 0x06, 0, 0, 0, 0, 0, 0], data_len),
        0x03 => {
            let mut resp = [0u8; 18];
            set_byte(&mut resp, 0, 0x70);
            set_byte(&mut resp, 7, 10);
            reply_in(st, &resp, data_len);
        }
        0x28 => {
            // READ_10
            st.cur_lba = be32(cbw, 17);
            st.rem_blocks = ((byte_at(cbw, 22) as u16) << 8) | (byte_at(cbw, 23) as u16);
            if st.rem_blocks > 0 {
                load_sector(api, st);
                st.tx_len = 512;
                st.bot_state = MSC_DATA_IN;
            } else {
                st.bot_state = MSC_SEND_CSW;
            }
        }
        0x2A => {
            // WRITE_10: accept 512 B sectors and commit file writes to KernFS
            st.cur_lba = be32(cbw, 17);
            st.rem_blocks = ((byte_at(cbw, 22) as u16) << 8) | (byte_at(cbw, 23) as u16);
            st.rx_rem = data_len;
            st.sec_off = 0;
            st.bot_state = if data_len > 0 { MSC_DATA_OUT } else { MSC_SEND_CSW };
        }
        _ => {
            st.csw_status = 1;
            st.residue = data_len;
            st.bot_state = MSC_SEND_CSW;
        }
    }
}

/// Bulk IN with a short bounded spin: a 64 B full-speed packet leaves the FIFO in ~60 us, so
/// finishing a transfer inside one UI tick avoids one-packet-per-50-ms throughput.
#[inline(never)]
fn ep_tx(api: &KrxApiTable, buf: *mut u8, len: usize) -> usize {
    let mut tries = 0u16;
    loop {
        let n = api.usb_ep_io(4, true, buf, len);
        if n != 0 || tries >= 400 {
            return n;
        }
        tries += 1;
    }
}

#[inline(never)]
fn pump_msc(api: &KrxApiTable, st: &mut MscState) -> bool {
    let mut moved = false;
    let mut setup = [0u8; 8];
    while api.usb_poll_setup(&mut setup) {
        let req = byte_at(&setup, 1);
        if req == 0xFE {
            let lun = [0u8];
            api.usb_ep0_reply(lun.as_ptr(), 1);
        } else if req == 0xFF {
            st.bot_state = MSC_IDLE;
            api.usb_ep0_reply(core::ptr::null(), 0);
        } else {
            api.usb_ep0_reply(1 as *const u8, 0);
        }
    }
    let mut burst = 32u8;
    while burst > 0 {
        burst -= 1;
        match st.bot_state {
            MSC_IDLE => {
                let mut cbw = [0u8; 64];
                let n = api.usb_ep_io(4, false, cbw.as_mut_ptr(), 64);
                if n >= 31 {
                    handle_cbw(api, st, &cbw);
                    moved = true;
                } else {
                    break;
                }
            }
            MSC_DATA_IN => {
                let off = st.sec_off as usize;
                let rem = (st.tx_len as usize).saturating_sub(off);
                if rem == 0 {
                    if st.rem_blocks > 1 {
                        st.rem_blocks -= 1;
                        st.cur_lba += 1;
                        st.sec_off = 0;
                        st.kb_read = st.kb_read.wrapping_add(1);
                        load_sector(api, st);
                        moved = true;
                    } else {
                        st.bot_state = MSC_SEND_CSW;
                    }
                    continue;
                }
                let chunk = rem.min(64);
                let sent = ep_tx(api, unsafe { st.sec_buf.as_mut_ptr().add(off) }, chunk);
                if sent == 0 {
                    break;
                }
                st.sec_off += sent as u16;
                moved = true;
            }
            MSC_DATA_OUT => {
                let off = st.sec_off as usize;
                let space = 512usize.saturating_sub(off).min(64);
                let n = api.usb_ep_io(4, false, unsafe { st.sec_buf.as_mut_ptr().add(off) }, space);
                if n == 0 {
                    break;
                }
                st.sec_off += n as u16;
                st.rx_rem = st.rx_rem.saturating_sub(n as u32);
                if st.sec_off >= 512 || st.rx_rem == 0 {
                    let _ = call_paged(api, 1, st, 2); // Commit written sector to KernFS!
                    st.cur_lba += 1;
                    st.sec_off = 0;
                    st.kb_written = st.kb_written.wrapping_add(1);
                }
                if st.rx_rem == 0 {
                    st.bot_state = MSC_SEND_CSW;
                }
                moved = true;
            }
            MSC_SEND_CSW => {
                let tag = st.cbw_tag;
                let res = st.residue;
                let mut csw = [0u8; 13];
                let _ = copy_bytes(&mut csw, 0, b"USBS");
                set_byte(&mut csw, 4, (tag & 0xFF) as u8);
                set_byte(&mut csw, 5, ((tag >> 8) & 0xFF) as u8);
                set_byte(&mut csw, 6, ((tag >> 16) & 0xFF) as u8);
                set_byte(&mut csw, 7, ((tag >> 24) & 0xFF) as u8);
                set_byte(&mut csw, 8, (res & 0xFF) as u8);
                set_byte(&mut csw, 9, ((res >> 8) & 0xFF) as u8);
                set_byte(&mut csw, 10, ((res >> 16) & 0xFF) as u8);
                set_byte(&mut csw, 11, ((res >> 24) & 0xFF) as u8);
                set_byte(&mut csw, 12, st.csw_status);
                if ep_tx(api, csw.as_mut_ptr(), 13) == 13 {
                    st.bot_state = MSC_IDLE;
                    moved = true;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    moved
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut MscState as *mut u8,
                    core::mem::size_of::<MscState>(),
                )
            };
            fill_bytes(raw, 0);
            let _ = copy_bytes(&mut st.cfg, 0, &COMP_MSC_CFG);
            st.ext = KrxUsbExt {
                cfg_ptr: st.cfg.as_ptr(),
                rep_ptr: core::ptr::null(),
                cfg_len: 98,
                rep_len: 0,
                in_ep_mask: 1 << 4,
                out_ep_mask: 1 << 4,
                _pad: [0; 2],
            };
            let _ = api.usb_attach(&st.ext);
            set_status_title(api, b"USB Drive");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                return 0;
            }
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                if st.scanned == 0 {
                    let _ = call_paged(api, 1, st, 0);
                    return 1;
                }
                return u32::from(pump_msc(api, st));
            }
            if ev.kind == KRX_EV_KEY && ev.payload == key::STATE_RELEASED {
                if ev.key == key::EXIT {
                    api.usb_detach();
                    return 0;
                }
                if ev.key == key::MENU || ev.key == key::KEY5 {
                    let _ = call_paged(api, 1, st, 0);
                    return 1;
                }
            }
            0
        }
        KRX_OP_RENDER => {
            api.clear();
            let conn = api.prop_get(prop::USB_CONNECTED) != 0;
            api.draw_text(
                64,
                18,
                if conn { b"Drive Mounted" } else { b"Plug in USB-C" },
                FONT_MUMATRIX,
                COLOR_FILL,
                ALIGN_CENTER,
            );
            let p = copy_bytes(&mut st.fmt, 0, b"Read ");
            let p = push_u16_dec(&mut st.fmt, p, st.kb_read >> 1, 1);
            let p = copy_bytes(&mut st.fmt, p, b"K  Write ");
            let p = push_u16_dec(&mut st.fmt, p, st.kb_written >> 1, 1);
            let p = copy_bytes(&mut st.fmt, p, b"K");
            api.draw_text(64, 33, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
            let p = copy_bytes(&mut st.fmt, 0, b"Files: ");
            let p = push_u16_dec(&mut st.fmt, p, st.file_count as u16, 1);
            let p = copy_bytes(&mut st.fmt, p, b" C");
            let p = push_u16_dec(&mut st.fmt, p, st.cbw_cnt, 1);
            let p = copy_bytes(&mut st.fmt, p, b" op");
            let p = push_u16_dec(&mut st.fmt, p, st.last_op as u16, 1);
            api.draw_text(64, 43, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
            api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
            api.draw_text(3, 61, b"RigWire Live", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
            draw_key_badge_right(api, 125, 55, b"E", b"Eject");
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
