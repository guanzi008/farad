//! KERN Buddy (`/apps/buddy.pkg`, P1 v2 Paged).
//!
//! Radio-to-radio K-plug peer cloner (`38400` Quansheng bootloader `0x0518` handshake),
//! `/ext/fw/*` flasher, `/ext/peer/*` calibration backup vault, and `115200` RigWire Beam.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE, KrxApiTable,
    KrxEvent, KrxStatusBar, Op, key, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<BuddyState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const BuddyState) {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        let _ = f(cmd, api, st as *const ());
    }
}

#[inline(never)]
fn set_title(api: &KrxApiTable, s: &[u8]) {
    let mut sb_buf = [0u8; 64];
    set_byte(
        &mut sb_buf,
        0,
        KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE,
    );
    let _ = copy_bytes(&mut sb_buf, 12, subslice(s, 0, s.len().min(16)));
    unsafe { api.set_status_bar(&*(sb_buf.as_ptr() as *const KrxStatusBar)) };
}

fn nav_dir(k: u8, flip: bool) -> i8 {
    if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else if k == key::KEY2 {
        -1
    } else if k == key::KEY8 {
        1
    } else {
        0
    }
}

fn start_link(api: &KrxApiTable, st: &mut BuddyState, mode: u8, src: &[u8], total: u32) {
    st.mode = mode;
    fill_bytes(&mut st.src_path, 0);
    st.src_path_len = copy_bytes(&mut st.src_path, 0, src) as u8;
    st.bytes_done = 0;
    st.bytes_total = total;
    st.pct = 0;
    st.rx_len = 0;
    st.link_phase = LINK_WAIT;
    fill_bytes(&mut st.peer_label, 0);
    let _ = copy_bytes(&mut st.peer_label, 0, b"Waiting peer..");
    // 0 = 38400 (Stock BL / Calib), 1 = 115200 (RigWire Beam)
    let baud_idx: u8 = if mode == MODE_BEAM { 1 } else { 0 };
    let _ = api.prop_set(prop::UART_BAUD, baud_idx);
    let _ = api.call_op(Op::IoSerial, sub::io_serial::FLUSH as usize, 0, 0);
    st.view = VIEW_LINK;
    set_title(
        api,
        nth_packed_slice(
            b"Clone Kern OS\0Flash Peer\0Calib Backup\0RigWire Beam\0",
            mode,
        ),
    );
}

fn step_sel(api: &KrxApiTable, st: &mut BuddyState, dir: i8) {
    if st.view == VIEW_MENU {
        st.menu_sel = if dir < 0 {
            if st.menu_sel == 0 {
                MODE_COUNT - 1
            } else {
                st.menu_sel - 1
            }
        } else if st.menu_sel + 1 >= MODE_COUNT {
            0
        } else {
            st.menu_sel + 1
        };
    } else if st.view == VIEW_FILES && st.file_count > 0 {
        st.file_sel = if dir < 0 {
            if st.file_sel == 0 {
                st.file_count - 1
            } else {
                st.file_sel - 1
            }
        } else if st.file_sel + 1 >= st.file_count {
            0
        } else {
            st.file_sel + 1
        };
        if st.file_sel < st.file_top {
            st.file_top = st.file_sel;
        } else if st.file_sel >= st.file_top + 4 {
            st.file_top = st.file_sel - 3;
        }
        st.target_y = (st.file_top as i16) * ROW_STEP_Y;
        if api.prop_get(prop::UI_ANIMATIONS) == 0 {
            st.cur_y = st.target_y;
        }
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut BuddyState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        st.tick = st.tick.wrapping_add(1);
        let mut redraw = false;
        let d = st.target_y - st.cur_y;
        if d != 0 {
            st.cur_y += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
            redraw = true;
        }
        if st.view == VIEW_LINK {
            call_block(api, 2, CMD_STEP_LINK, st as *const BuddyState);
            if (st.tick & 3) == 0 {
                redraw = true;
            }
        }
        return u32::from(redraw);
    }
    if ev.kind == KRX_EV_ENCODER {
        let dir = if (ev.payload as i32) < 0 { -1 } else { 1 };
        step_sel(api, st, dir);
        return 1;
    }
    if ev.kind == KRX_EV_KEY && ev.payload == key::STATE_RELEASED {
        if ev.key == key::EXIT && st.view != VIEW_MENU {
            let _ = api.prop_set(prop::UART_BAUD, st.saved_baud);
            st.view = VIEW_MENU;
            set_title(api, b"Buddy");
            return 1;
        }
        return 0;
    }
    if ev.kind == KRX_EV_KEY && ev.payload == key::STATE_PRESSED {
        let k = ev.key;
        if k == key::EXIT {
            return u32::from(st.view != VIEW_MENU);
        }
        let dir = nav_dir(k, api.prop_get(prop::NAV_LAYOUT) != 0);
        if dir != 0 {
            step_sel(api, st, dir);
            return 1;
        }
        if k == key::MENU || k == key::KEY5 {
            if st.view == VIEW_MENU {
                match st.menu_sel {
                    MODE_CLONE_OS => start_link(api, st, MODE_CLONE_OS, b"/boot/kern.kfw", 120832),
                    MODE_FLASH_FW | MODE_PEER_CAL => {
                        st.mode = st.menu_sel;
                        st.view = VIEW_FILES;
                        call_block(api, 1, CMD_SCAN, st as *const BuddyState);
                        set_title(
                            api,
                            if st.mode == MODE_FLASH_FW {
                                b"/ext/fw"
                            } else {
                                b"/ext/peer"
                            },
                        );
                    }
                    _ => start_link(api, st, MODE_BEAM, b"/user/channels.ch", 4096),
                }
                return 1;
            }
            if st.view == VIEW_FILES && st.file_count > 0 {
                let row = unsafe { *st.files.get_unchecked((st.file_sel as usize).min(MAX_FILES - 1)) };
                let mut pbuf = [0u8; 32];
                let pfx: &[u8] = if st.mode == MODE_FLASH_FW {
                    b"/ext/fw/"
                } else {
                    b"/ext/peer/"
                };
                let p = copy_bytes(&mut pbuf, 0, pfx);
                let end = copy_bytes(&mut pbuf, p, cstr(&row.name));
                start_link(api, st, st.mode, subslice(&pbuf, 0, end), row.size);
                return 1;
            }
        }
    }
    0
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    if op == KRX_OP_START {
        fill_bytes(
            unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut BuddyState as *mut u8,
                    core::mem::size_of::<BuddyState>(),
                )
            },
            0,
        );
        st.saved_baud = api.prop_get(prop::UART_BAUD) as u8;
        set_title(api, b"Buddy");
        return 1;
    }
    if op == KRX_OP_EVENT {
        return if param.is_null() {
            0
        } else {
            on_event(api, st, unsafe { &*(param as *const KrxEvent) })
        };
    }
    if op == KRX_OP_RENDER {
        api.clear();
        let blk = match st.view {
            VIEW_FILES => 1,
            VIEW_LINK => 2,
            _ => 0,
        };
        call_block(api, blk, CMD_RENDER, st as *const BuddyState);
        return 1;
    }
    if op == KRX_OP_EXIT {
        let _ = api.prop_set(prop::UART_BAUD, st.saved_baud);
        return 1;
    }
    0
}

krx_entry!(app_entry);
