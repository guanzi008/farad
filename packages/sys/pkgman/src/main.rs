//! Farad Package Manager (`/apps/pkgman.mod`, P1 Paged, Zero-Lag Kinetic Cache & Inspector).
//!
//! - `LIST`: Filter + summary strip (`All / Apps / Mods`, count, total KB, `[*]` badge) +
//!   smooth kinetic 13px list with real 8x8 package icons (`0` flash reads on scroll).
//! - `DETAIL`: Continuous smooth kinetic pixel scroll (Hero Card + `[Open]/[Remove]` +
//!   `PACKAGE INFO` + full non-truncated `PERMISSIONS` list + friendly descriptions).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE,
    KrxApiTable, KrxEvent, KrxStatusBar, MODAL_RESULT_CONFIRMED, Op, key, krx_entry,
    nth_packed_slice, prop, sub,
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

#[inline(never)]
fn set_title(api: &KrxApiTable, s: &[u8]) {
    let mut sb_buf = [0u8; 64];
    set_byte(&mut sb_buf, 0, KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE);
    let _ = copy_bytes(&mut sb_buf, 12, subslice(s, 0, s.len().min(16)));
    unsafe { api.set_status_bar(&*(sb_buf.as_ptr() as *const KrxStatusBar)) };
}

fn selected_path<'a>(st: &State, buf: &'a mut [u8; 32]) -> &'a [u8] {
    let p = copy_bytes(buf, 0, b"/apps/");
    let end = copy_bytes(buf, p, cstr(&st.detail.file));
    subslice(buf, 0, end)
}

fn sync_scroll(api: &KrxApiTable, st: &mut State, anim: bool) {
    let total = filtered_lookup(st, u16::MAX).0;
    if total == 0 {
        st.sel = 0;
        st.top = 0;
        st.cur_y = 0;
        st.target_y = 0;
        return;
    }
    if st.sel >= total {
        st.sel = total - 1;
    }
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + WINDOW_ROWS as u16 {
        st.top = st.sel - (WINDOW_ROWS as u16 - 1);
    }
    st.target_y = (st.top as i16) * ROW_STEP_Y;
    if !anim || api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.cur_y = st.target_y;
    }
}

fn step_list(api: &KrxApiTable, st: &mut State, dir: i8) {
    let total = filtered_lookup(st, u16::MAX).0;
    if total == 0 {
        return;
    }
    st.sel = if dir < 0 {
        if st.sel == 0 { total - 1 } else { st.sel - 1 }
    } else if st.sel + 1 >= total {
        0
    } else {
        st.sel + 1
    };
    sync_scroll(api, st, true);
}

#[inline(never)]
fn enter_detail(api: &KrxApiTable, st: &mut State, dir_off: u16) {
    call_block(api, 2, CMD_SCAN_DETAIL | ((dir_off as u32) << 8), st as *const State);
    let mut pbuf = [0u8; 32];
    let mut p = copy_bytes(&mut pbuf, 0, b"/pref/app/");
    let fnm = cstr(&st.detail.file);
    p = copy_bytes(&mut pbuf, p, subslice(fnm, 0, fnm.len().min(16)));
    p = copy_bytes(&mut pbuf, p, b".cap");
    let mut mbuf = [0u8; 4];
    if api.read_file(subslice(&pbuf, 0, p), &mut mbuf) == 4 {
        st.detail.caps = u32::from_le_bytes(mbuf);
    }
    st.det_max_y = 208 - 53;
    st.det_cur_y = 0;
    st.det_target_y = 0;
    st.btn = 0;
    st.view = 1;
    set_title(api, cstr(&st.detail.name));
}

fn step_detail_focus(st: &mut State, dir: i8) {
    let max_idx = (2 + CAP_COUNT - 1) as u8;
    st.btn = if dir < 0 {
        if st.btn == 0 { max_idx } else { st.btn - 1 }
    } else if st.btn >= max_idx {
        0
    } else {
        st.btn + 1
    };
    let focus_y: i16 = if st.btn < 2 {
        0
    } else {
        let row = ((st.btn - 2) >> 1) as i16;
        (134 + row * 10 - 30).max(0)
    };
    st.det_target_y = clamp_i16(focus_y, 0, st.det_max_y);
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

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        let mut redraw = false;
        if st.scan_done == 0 {
            call_block(api, 2, CMD_SCAN_STEP, st as *const State);
            sync_scroll(api, st, false);
            redraw = true;
        }
        let d0 = st.target_y - st.cur_y;
        if d0 != 0 {
            st.cur_y += if d0 > 0 { (d0 + 1) >> 1 } else { (d0 - 1) >> 1 };
            redraw = true;
        }
        let d1 = st.det_target_y - st.det_cur_y;
        if d1 != 0 {
            st.det_cur_y += if d1 > 0 { (d1 + 1) >> 1 } else { (d1 - 1) >> 1 };
            redraw = true;
        }
        if st.held_key != 0 {
            let dt = (ev.payload as u16).max(16);
            if st.repeat_ms > dt {
                st.repeat_ms -= dt;
            } else {
                let d = nav_dir(st.held_key - 1, api.prop_get(prop::NAV_LAYOUT) != 0);
                if d != 0 {
                    if st.view == 0 {
                        step_list(api, st, d);
                    } else {
                        step_detail_focus(st, d);
                    }
                    redraw = true;
                }
                let ms = 30u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 28;
                st.repeat_steps = st.repeat_steps.saturating_add(1);
                st.repeat_ms = if st.repeat_steps >= 4 { (ms >> 1).max(20) } else { ms };
            }
        }
        return u32::from(redraw);
    }
    if ev.kind == KRX_EV_ENCODER {
        let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
        if st.view == 0 {
            step_list(api, st, d);
        } else {
            step_detail_focus(st, d);
        }
        return 1;
    }
    if ev.kind == KRX_EV_MODAL {
        if ev.key == MODAL_CONFIRM_DEL && ev.flags == MODAL_RESULT_CONFIRMED {
            let mut pbuf = [0u8; 32];
            let path = selected_path(st, &mut pbuf);
            let _ = api.remove_file(path);
            st.view = 0;
            st.dir_total = 0;
            st.scan_off = 0;
            st.scan_done = 0;
            st.filter = 0;
            set_title(api, b"Packages");
            api.show_toast(b"Removed", 900);
            return 1;
        }
        if ev.key == 2 && ev.flags == MODAL_RESULT_CONFIRMED {
            call_block(api, 3, 2, st as *const State);
            return 1;
        }
        return 0;
    }
    if ev.kind == KRX_EV_KEY {
        if ev.payload == key::STATE_RELEASED {
            st.held_key = 0;
            if ev.key == key::EXIT && st.view == 1 && st.direct_detail == 0 {
                st.view = 0;
                set_title(api, nth_packed_slice(b"Packages\0Apps\0Modules\0", st.filter));
                return 1;
            }
            return 0;
        }
        if ev.payload != key::STATE_PRESSED {
            return 0;
        }
        let k = ev.key;
        if k == key::EXIT {
            return u32::from(st.view == 1 && st.direct_detail == 0);
        }
        let d = nav_dir(k, api.prop_get(prop::NAV_LAYOUT) != 0);
        if d != 0 {
            st.held_key = k.wrapping_add(1);
            st.repeat_steps = 0;
            st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
            if st.view == 0 {
                step_list(api, st, d);
            } else {
                step_detail_focus(st, d);
            }
            return 1;
        }
        if st.view == 0 {
            if k == key::STAR {
                st.filter = if st.filter >= 2 { 0 } else { st.filter + 1 };
                st.sel = 0;
                st.top = 0;
                sync_scroll(api, st, false);
                set_title(api, nth_packed_slice(b"Packages\0Apps\0Modules\0", st.filter));
                api.show_toast(
                    nth_packed_slice(b"All Packages\0Apps Only\0Modules Only\0", st.filter),
                    900,
                );
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                if let Some(sum) = filtered_lookup(st, st.sel).1 {
                    let off = sum.dir_off;
                    enter_detail(api, st, off);
                }
                return 1;
            }
        } else {
            if k == key::KEY4 || k == key::KEY6 {
                step_detail_focus(st, if k == key::KEY4 { -1 } else { 1 });
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                let mut pbuf = [0u8; 32];
                if st.btn == 0 {
                    let path = selected_path(st, &mut pbuf);
                    if !api.launch_pkg(path) {
                        api.show_toast(b"Launch failed", 1000);
                    }
                } else if st.btn == 1 {
                    api.show_confirm(
                        MODAL_CONFIRM_DEL,
                        cstr(&st.detail.name),
                        b"Remove package & saved\npermissions from flash?",
                        b"Hold",
                        b"Cancel",
                        1000,
                    );
                } else {
                    call_block(api, 3, 1, st as *const State);
                }
                return 1;
            }
        }
    }
    0
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &State) {
    api.clear();
    if st.view == 1 {
        let sy = st.det_cur_y;
        if sy < 72 {
            call_block(api, 0, 0, st as *const State);
        }
        if sy + 64 >= 68 {
            call_block(api, 1, 0, st as *const State);
        }
        api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
        api.draw_scrollbar(125, 10, 52, sy.max(0) as u16, (st.det_max_y + 53) as u16, 53);
    } else {
        call_block(api, 3, 0, st as *const State);
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    if op == KRX_OP_START {
        fill_bytes(
            unsafe { core::slice::from_raw_parts_mut(st as *mut State as *mut u8, core::mem::size_of::<State>()) },
            0,
        );
        let arg = param as usize as u32;
        if (arg & 0x8000_0000) != 0 {
            st.direct_detail = 1;
            enter_detail(api, st, (arg & 0xFFFF) as u16);
            return 1;
        }
        set_title(api, b"Packages");
        return 1;
    }
    if op == KRX_OP_EVENT {
        return if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) };
    }
    if op == KRX_OP_RENDER {
        render(api, st);
        return 1;
    }
    if op == KRX_OP_EXIT {
        return 1;
    }
    0
}

krx_entry!(app_entry);
