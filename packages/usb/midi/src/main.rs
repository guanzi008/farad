//! `usb_midi.mod` — Composite USB 2.0 (CDC RigWire + Class-Compliant USB MIDI 1.0) (`0 B` Flash).
//!
//! Bidirectional USB MIDI 1.0 over `EP4 IN (0x84)` + `EP5 OUT (0x05)` while keeping RigWire CDC
//! active on `EP1/EP2/EP3`:
//! - Keypad `0..9`, `*`, `#`: Play MIDI notes (Ch 1..16, Octave 2..6)
//! - Encoder: Continuous MIDI CC rotary knob (CC1 Mod / CC7 Vol / CC74 Cutoff / CC10 Pan)
//! - `PTT`: Sustain pedal (CC64)
//! - Incoming MIDI Note-On on `EP5 OUT`: Live RX monitor + audio pip!
#![no_std]
#![no_main]

use kern_sdk::types::KrxUsbExt;
use kern_sdk::util::{
    byte_at, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title, subslice,
};
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, key, krx_entry, prop,
};

/// Composite USB 2.0 Config (157 B): CDC ACM (IF 0+1) + Audio Control (IF 2) + MIDI Streaming (IF 3, EP4 IN / EP5 OUT).
const COMP_MIDI_CFG: [u8; 160] = [
    // Config Descriptor (160 B, 4 interfaces)
    9, 2, 160, 0, 4, 1, 0, 0x80, 100,
    // IAD: CDC ACM (IF 0..1)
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
    // IAD: Audio/MIDI (IF 2..3)
    8, 11, 2, 2, 0x01, 0x03, 0x00, 0,
    // IF 2: Audio Control (0 endpoints)
    9, 4, 2, 0, 0, 0x01, 0x01, 0x00, 0,
    9, 0x24, 0x01, 0x00, 0x01, 9, 0, 1, 3,
    // IF 3: MIDI Streaming (EP5 OUT 0x05 + EP4 IN 0x84)
    9, 4, 3, 0, 2, 0x01, 0x03, 0x00, 0,
    7, 0x24, 0x01, 0x00, 0x01, 37, 0,
    6, 0x24, 0x02, 0x01, 1, 0, // Embedded MIDI IN Jack
    9, 0x24, 0x03, 0x01, 2, 1, 1, 1, 0, // Embedded MIDI OUT Jack
    9, 5, 0x05, 0x02, 64, 0, 0, 0, 0, // Bulk OUT EP5
    5, 0x25, 0x01, 1, 1,
    9, 5, 0x84, 0x02, 64, 0, 0, 0, 0, // Bulk IN EP4
    5, 0x25, 0x01, 1, 2,
];

const CC_LIST: [u8; 4] = [1, 7, 74, 10]; // Mod, Vol, Cutoff, Pan

#[repr(C, align(4))]
struct MidiState {
    ext: KrxUsbExt,
    cfg: [u8; 160],
    channel: u8,
    octave: u8,
    cc_idx: u8,
    cc_val: u8,
    last_tx_note: u8,
    last_rx_note: u8,
    tx_cnt: u16,
    rx_cnt: u16,
    fmt: [u8; 28],
}

static mut STATE: core::mem::MaybeUninit<MidiState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn send_midi(api: &KrxApiTable, st: &mut MidiState, cin: u8, b0: u8, b1: u8, b2: u8) {
    let mut pkt = [0u8; 4];
    set_byte(&mut pkt, 0, cin);
    set_byte(&mut pkt, 1, b0);
    set_byte(&mut pkt, 2, b1);
    set_byte(&mut pkt, 3, b2);
    if api.usb_ep_io(4, true, pkt.as_mut_ptr(), 4) == 4 {
        st.tx_cnt = st.tx_cnt.wrapping_add(1);
    }
}

#[inline(never)]
fn key_to_offset(k: u8) -> u8 {
    if k >= key::KEY1 && k <= key::KEY9 {
        k - key::KEY1
    } else if k == key::STAR {
        9
    } else if k == key::KEY0 {
        10
    } else if k == key::HASH {
        11
    } else {
        0xFF
    }
}

#[inline(never)]
fn pump_midi(api: &KrxApiTable, st: &mut MidiState) -> bool {
    let mut setup_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let setup = unsafe { setup_u.assume_init_mut() };
    while api.usb_poll_setup(setup) {
        api.usb_ep0_reply(core::ptr::null(), 0);
    }
    let mut rx_u = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let rx = unsafe { rx_u.assume_init_mut() };
    let n = api.usb_ep_io(5, false, rx.as_mut_ptr(), 64);
    if n >= 4 {
        let mut i = 0usize;
        while i + 4 <= n {
            let cin = byte_at(rx, i) & 0x0F;
            let note = byte_at(rx, i + 2);
            let vel = byte_at(rx, i + 3);
            if cin == 0x09 && vel > 0 {
                st.last_rx_note = note;
                api.play_beep(1);
            }
            st.rx_cnt = st.rx_cnt.wrapping_add(1);
            i += 4;
        }
        return true;
    }
    false
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut MidiState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        return u32::from(pump_midi(api, st));
    }
    if ev.kind == KRX_EV_ENCODER {
        let d = if (ev.payload as i32) < 0 { -4i16 } else { 4i16 };
        st.cc_val = ((st.cc_val as i16) + d).clamp(0, 127) as u8;
        let cc = unsafe { *CC_LIST.get_unchecked((st.cc_idx & 3) as usize) };
        send_midi(api, st, 0x0B, 0xB0 | (st.channel & 0x0F), cc, st.cc_val);
        return 1;
    }
    if ev.kind != KRX_EV_KEY {
        return 0;
    }
    let k = ev.key;
    let rel = ev.payload == key::STATE_RELEASED;
    if k == key::EXIT {
        if rel {
            api.usb_detach();
        }
        return 0;
    }
    if k == key::PTT {
        send_midi(api, st, 0x0B, 0xB0 | (st.channel & 0x0F), 64, if rel { 0 } else { 127 });
        return 1;
    }
    if !rel {
        if k == key::UP && st.octave < 7 {
            st.octave += 1;
            return 1;
        }
        if k == key::DOWN && st.octave > 1 {
            st.octave -= 1;
            return 1;
        }
        if k == key::MENU {
            st.cc_idx = (st.cc_idx + 1) & 3;
            return 1;
        }
        if k == key::F {
            st.channel = (st.channel + 1) & 0x0F;
            return 1;
        }
    }
    let off = key_to_offset(k);
    if off != 0xFF {
        let note = ((st.octave + 1) * 12).saturating_add(off).min(127);
        st.last_tx_note = note;
        let status = if rel { 0x80 } else { 0x90 } | (st.channel & 0x0F);
        let cin = if rel { 0x08 } else { 0x09 };
        send_midi(api, st, cin, status, note, if rel { 0 } else { 100 });
        return 1;
    }
    0
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &mut MidiState) {
    const CC_NAMES: &[u8] = b"Mod\0Vol\0Filter\0Pan\0";
    api.clear();
    let conn = api.prop_get(prop::USB_CONNECTED) != 0;
    api.draw_text(
        64,
        16,
        if conn { b"MIDI Ready" } else { b"Plug in USB-C" },
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_CENTER,
    );
    let p = copy_bytes(&mut st.fmt, 0, b"Ch ");
    let p = push_u16_dec(&mut st.fmt, p, (st.channel + 1) as u16, 1);
    let p = copy_bytes(&mut st.fmt, p, b"  Oct ");
    let p = push_u16_dec(&mut st.fmt, p, st.octave as u16, 1);
    api.draw_text(64, 27, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    // Live CC level bar
    let cc_lbl = kern_sdk::nth_packed_slice(CC_NAMES, st.cc_idx & 3);
    api.draw_text(6, 39, cc_lbl, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_rect(36, 33, 66, 7, COLOR_FILL);
    let fill_w = ((st.cc_val as u16 * 62) >> 7) as u8;
    if fill_w > 0 {
        api.fill_rect(38, 35, fill_w, 3, COLOR_FILL);
    }
    let p = push_u16_dec(&mut st.fmt, 0, st.cc_val as u16, 1);
    api.draw_text(106, 39, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let p = copy_bytes(&mut st.fmt, 0, b"Sent ");
    let p = push_u16_dec(&mut st.fmt, p, st.tx_cnt, 1);
    let p = copy_bytes(&mut st.fmt, p, b"  Recv ");
    let p = push_u16_dec(&mut st.fmt, p, st.rx_cnt, 1);
    api.draw_text(64, 48, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
    api.draw_line(0, 53, 128, 53, COLOR_FILL);
    draw_key_badge(api, 2, 55, b"M", b"CC");
    draw_key_badge(api, 34, 55, b"F", b"Ch");
    draw_key_badge_right(api, 125, 55, b"EXIT", b"Back");
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut MidiState as *mut u8,
                    core::mem::size_of::<MidiState>(),
                )
            };
            fill_bytes(raw, 0);
            st.octave = 4;
            st.cc_val = 64;
            let _ = copy_bytes(&mut st.cfg, 0, &COMP_MIDI_CFG);
            st.ext = KrxUsbExt {
                cfg_ptr: st.cfg.as_ptr(),
                rep_ptr: core::ptr::null(),
                cfg_len: 160,
                rep_len: 0,
                in_ep_mask: 1 << 4,
                out_ep_mask: 1 << 5,
                _pad: [0; 2],
            };
            let _ = api.usb_attach(&st.ext);
            set_status_title(api, b"USB MIDI");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                0
            } else {
                on_event(api, st, unsafe { &*(param as *const KrxEvent) })
            }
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
