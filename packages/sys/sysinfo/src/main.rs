//! Farad Information (`sysinfo.pkg`, P1 Paged, Pure Read-Only Continuous Kinetic Scroll).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, KrxFsReq, Op, key, krx_entry, prop,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<SysInfoState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn scroll_by(st: &mut SysInfoState, delta: i16) {
    st.target_y = clamp_i16(st.target_y + delta, 0, MAX_SCROLL);
}

fn dir_of(k: u8, flip: bool) -> i16 {
    if k == key::UP {
        if flip { 20 } else { -20 }
    } else if k == key::DOWN {
        if flip { -20 } else { 20 }
    } else if k == key::KEY2 {
        -20
    } else if k == key::KEY8 {
        20
    } else {
        0
    }
}

#[inline(never)]
fn probe_once(api: &KrxApiTable, st: &mut SysInfoState) {
    st.ok = u8::from(api.sys_info(&mut st.info));
    st.jedec_id = api.prop_get32(prop::FLASH_JEDEC);
    st.rf_chip_id = api.prop_get32(prop::RF_CHIP_ID);
    let mut cfg = [0u8; 32];
    if api.read_file_at(b"/pref/system.cfg", 0, &mut cfg) >= 28 {
        st.model_idx = byte_at(&cfg, 1);
        st.radio_id = u32::from_le_bytes([
            byte_at(&cfg, 4),
            byte_at(&cfg, 5),
            byte_at(&cfg, 6),
            byte_at(&cfg, 7),
        ]);
        let _ = copy_bytes(&mut st.owner, 0, cstr(subslice(&cfg, 8, 20)));
        let _ = copy_bytes(&mut st.tag, 0, cstr(subslice(&cfg, 20, 28)));
    }
    let mut cal = [0u8; 2];
    if api.read_file_at(b"/sys/calib.dat", 0x188, &mut cal) == 2 {
        st.has_calib = 1;
        st.xtal_trim = i16::from_le_bytes([byte_at(&cal, 0), byte_at(&cal, 1)]);
    }
    let mut fs_raw = [0u8; 16];
    let req = KrxFsReq {
        path: core::ptr::null(),
        buf: fs_raw.as_mut_ptr(),
        offset: 0,
        len: 16,
        path_len: 0,
        extra: 0,
    };
    if api.call_op(Op::FsRead, 5, &raw const req as usize, 0) >= 16 {
        let rd16 = |o: usize| (byte_at(&fs_raw, o) as u16) | ((byte_at(&fs_raw, o + 1) as u16) << 8);
        st.fs_total_kb = rd16(0) << 2;
        st.fs_used_kb = rd16(2) << 2;
        st.fs_files = rd16(8);
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut SysInfoState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            st.tick_ctr = st.tick_ctr.wrapping_add(1);
            let mut redraw = false;
            if st.probed == 0 {
                st.probed = 1;
                probe_once(api, st);
                redraw = true;
            }
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 1) >> 1 } else { (diff - 1) >> 1 };
                redraw = true;
            }
            if st.held_key != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    let d = dir_of(st.held_key - 1, api.prop_get(prop::NAV_LAYOUT) != 0);
                    if d != 0 {
                        scroll_by(st, d);
                        redraw = true;
                    }
                    let ms = 30u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 25;
                    st.repeat_steps = st.repeat_steps.saturating_add(1);
                    st.repeat_ms = if st.repeat_steps >= 4 { (ms >> 1).max(20) } else { ms };
                }
            }
            u32::from(redraw || (st.tick_ctr & 31) == 0)
        }
        KRX_EV_ENCODER => {
            scroll_by(st, if (ev.payload as i32) < 0 { -16 } else { 16 });
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                return 0;
            }
            if ev.payload != key::STATE_PRESSED || ev.key == key::EXIT {
                return 0;
            }
            let d = dir_of(ev.key, api.prop_get(prop::NAV_LAYOUT) != 0);
            if d != 0 {
                st.held_key = ev.key.wrapping_add(1);
                st.repeat_steps = 0;
                st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
                scroll_by(st, d);
                return 1;
            }
            0
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut SysInfoState as *mut u8,
                    core::mem::size_of::<SysInfoState>(),
                )
            };
            fill_bytes(raw, 0);
            set_title(api, b"Information");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) }
        }
        KRX_OP_RENDER => {
            api.clear();
            // Viewport-culled P1 dispatch: only page in sections currently visible on screen!
            let sy = st.cur_y;
            if sy < 114 {
                let _ = call_paged(api, PAGE_TOP, st, 0);
            }
            if sy + 64 >= 108 && sy < 268 {
                let _ = call_paged(api, PAGE_HW, st, 0);
            }
            if sy + 64 >= 262 && sy < 356 {
                let _ = call_paged(api, PAGE_ID, st, 0);
            }
            if sy + 64 >= 350 {
                let _ = call_paged(api, PAGE_REG, st, 0);
            }
            api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
            api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
            api.draw_scrollbar(125, 10, 52, sy.max(0) as u16, CONTENT_H as u16, VIEW_H as u16);
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
