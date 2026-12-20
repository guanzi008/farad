//! Farad Streaming Binary & Hex Inspector (`/apps/hexview.pkg`, P1 v2 Paged).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, Op, key, krx_entry, nth_packed_slice, prop, sub,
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
fn load_page(api: &KrxApiTable, st: &mut State, base: u32) {
    st.page_base = base & !0xFFu32;
    fill_bytes(&mut st.page, 0);
    let path = subslice(&st.cur_path, 0, st.cur_path_len as usize);
    let _ = api.read_file_at(path, st.page_base, &mut st.page);
}

fn sync_hex_scroll(api: &KrxApiTable, st: &mut State, anim: bool) {
    let col_shift: u32 = if st.mode == 1 { 3 } else if st.mode == 0 { 2 } else { 0 };
    let cur_in_page = st.cursor.saturating_sub(st.page_base);
    let cur_row = (cur_in_page >> col_shift) as i16;
    let vis_rows: i16 = if st.inspector != 0 { 5 } else { 6 };
    let start_row = (cur_row - (vis_rows >> 1)).max(0);
    st.hex_target_y = start_row * 7;

    let col = (cur_in_page & ((1u32 << col_shift) - 1)) as i16;
    let gap = if st.mode == 1 && col >= 4 { 2 } else { 0 };
    st.cur_tx = 21 + col * (if st.mode == 1 { 12 } else { 15 }) + gap;
    st.cur_ty = 9 + cur_row * 7;
    st.asc_tx = 88 + col * 8;

    if !anim || api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.hex_cur_y = st.hex_target_y;
        st.cur_px = st.cur_tx;
        st.cur_py = st.cur_ty;
        st.asc_px = st.asc_tx;
        let b = byte_at(&st.page, (cur_in_page as usize).min(255));
        let mut bit = 0usize;
        while bit < 8 {
            unsafe {
                *st.bit_h.get_unchecked_mut(bit) = if (b & (1u8 << (7 - bit))) != 0 { 14 } else { 0 };
            }
            bit += 1;
        }
    }
}

#[inline(never)]
fn launch_explorer_picker(api: &KrxApiTable) -> bool {
    let _ = api.ipc_handoff_put(5, b"/apps/hexview.pkg");
    api.launch_pkg(b"/apps/explorer.pkg")
}

fn sync_inspector(api: &KrxApiTable, st: &mut State, anim: bool) {
    st.insp_target_y = if st.inspector != 0 { 45 } else { 64 };
    if !anim || api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.insp_y = st.insp_target_y;
    }
}

fn trigger_slide(api: &KrxApiTable, st: &mut State) {
    st.slide_x = if api.prop_get(prop::UI_ANIMATIONS) != 0 { 14 } else { 0 };
}

fn move_cursor(api: &KrxApiTable, st: &mut State, delta: i32) {
    if st.file_size == 0 {
        return;
    }
    let max_off = st.file_size.saturating_sub(1) as i32;
    let raw_next = st.cursor as i32 + delta;
    let next = if raw_next < 0 {
        0
    } else if raw_next > max_off {
        max_off
    } else {
        raw_next
    } as u32;
    st.cursor = next;
    let want_base = next & !0xFFu32;
    let page_changed = want_base != st.page_base;
    if page_changed {
        load_page(api, st, want_base);
    }
    sync_hex_scroll(api, st, !page_changed);
}

fn clamp_picker(api: &KrxApiTable, st: &mut State, anim: bool) {
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + 4 {
        st.top = st.sel - 3;
    }
    st.target_y = (st.top as i16) * 11;
    if !anim || api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.cur_y = st.target_y;
    }
}

fn step_key(api: &KrxApiTable, st: &mut State, k: u8) -> bool {
    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
    let d: i32 = if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else if k == key::KEY2 {
        -1
    } else if k == key::KEY8 {
        1
    } else {
        0
    };
    if st.view == 0 {
        if d != 0 && st.file_count > 0 {
            st.sel = if d < 0 {
                if st.sel == 0 { st.file_count - 1 } else { st.sel - 1 }
            } else if st.sel + 1 >= st.file_count {
                0
            } else {
                st.sel + 1
            };
            clamp_picker(api, st, true);
            return true;
        }
        return false;
    }
    let stride = if st.mode == 1 { 8 } else if st.mode == 0 { 4 } else { 1 };
    if d != 0 {
        move_cursor(api, st, d * stride);
        true
    } else if k == key::KEY4 {
        move_cursor(api, st, -1);
        true
    } else if k == key::KEY6 {
        move_cursor(api, st, 1);
        true
    } else if k == key::KEY1 {
        move_cursor(api, st, -64);
        true
    } else if k == key::KEY7 {
        move_cursor(api, st, 64);
        true
    } else {
        false
    }
}

fn ease(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            let mut redraw = ease(&mut st.cur_y, st.target_y);
            redraw |= ease(&mut st.hex_cur_y, st.hex_target_y);
            redraw |= ease(&mut st.cur_px, st.cur_tx);
            redraw |= ease(&mut st.cur_py, st.cur_ty);
            redraw |= ease(&mut st.asc_px, st.asc_tx);
            redraw |= ease(&mut st.insp_y, st.insp_target_y);
            redraw |= ease(&mut st.slide_x, 0);
            if st.view == 1 && st.mode != 2 {
                let dt = (ev.payload as u16).max(16);
                st.hud_ms = st.hud_ms.saturating_sub(dt);
                let hud_tgt = if st.hud_ms == 0 && st.inspector == 0 { 10 } else { 0 };
                redraw |= ease(&mut st.hud_y, hud_tgt);
            }
            if st.view == 1 && st.mode == 2 {
                let ci = (st.cursor.saturating_sub(st.page_base) as usize).min(255);
                let b = byte_at(&st.page, ci);
                let mut bit = 0usize;
                while bit < 8 {
                    let tgt: i8 = if (b & (1u8 << (7 - bit))) != 0 { 14 } else { 0 };
                    let bh = unsafe { st.bit_h.get_unchecked_mut(bit) };
                    let d = tgt - *bh;
                    if d != 0 {
                        *bh += if d > 0 { (d + 2) >> 1 } else { (d - 2) >> 1 };
                        redraw = true;
                    }
                    bit += 1;
                }
            }
            if st.held_key != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    if step_key(api, st, st.held_key - 1) {
                        redraw = true;
                    }
                    let mut ms = 30u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 25;
                    if api.prop_get(prop::FAST_SCROLL) != 0 && st.repeat_steps >= 4 {
                        ms = (ms >> 1).max(20);
                    }
                    st.repeat_steps = st.repeat_steps.saturating_add(1);
                    st.repeat_ms = ms;
                }
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            st.hud_ms = 2400;
            let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
            if st.view == 0 {
                if st.file_count > 0 {
                    st.sel = if d < 0 {
                        if st.sel == 0 { st.file_count - 1 } else { st.sel - 1 }
                    } else if st.sel + 1 >= st.file_count {
                        0
                    } else {
                        st.sel + 1
                    };
                    clamp_picker(api, st, true);
                }
            } else {
                let stride = if st.mode == 1 { 8 } else if st.mode == 0 { 4 } else { 1 };
                move_cursor(api, st, d * stride);
            }
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT {
                    if st.exit_down == 0 {
                        return 1;
                    }
                    st.exit_down = 0;
                    if st.view == 1 {
                        if st.inspector != 0 {
                            st.inspector = 0;
                            sync_inspector(api, st, true);
                            sync_hex_scroll(api, st, true);
                            return 1;
                        }
                        if st.from_handoff != 0 {
                            return 0;
                        }
                        st.view = 0;
                        st.hex_cur_y = 0;
                        st.hex_target_y = 0;
                        trigger_slide(api, st);
                        set_title(api, nth_packed_slice(DIRS, st.dir_idx));
                        return 1;
                    }
                    return 0;
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            st.hud_ms = 2400;
            let k = ev.key;
            if k == key::EXIT {
                st.held_key = 0;
                st.exit_down = 1;
                return u32::from(st.inspector != 0 || (st.view == 1 && st.from_handoff == 0));
            }
            if step_key(api, st, k) {
                st.held_key = k.wrapping_add(1);
                st.repeat_steps = 0;
                st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
                return 1;
            }
            if st.view == 0 {
                if k == key::STAR {
                    st.dir_idx = if st.dir_idx >= 4 { 0 } else { st.dir_idx + 1 };
                    call_block(api, 0, CMD_SCAN_DIR, st as *const State);
                    return 1;
                }
                if k == key::MENU || k == key::KEY5 {
                    call_block(api, 0, CMD_OPEN_SEL, st as *const State);
                    st.inspector = 0;
                    sync_inspector(api, st, false);
                    sync_hex_scroll(api, st, false);
                    trigger_slide(api, st);
                    return 1;
                }
            } else {
                if k == key::STAR {
                    st.mode = if st.mode >= 2 { 0 } else { st.mode + 1 };
                    sync_hex_scroll(api, st, false);
                    trigger_slide(api, st);
                    return 1;
                }
                if k == key::KEY0 {
                    st.mark_active ^= 1;
                    st.mark_off = st.cursor;
                    return 1;
                }
                if k == key::MENU || k == key::KEY5 || k == key::F {
                    st.inspector ^= 1;
                    sync_inspector(api, st, true);
                    sync_hex_scroll(api, st, true);
                    return 1;
                }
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
            fill_bytes(
                unsafe {
                    core::slice::from_raw_parts_mut(
                        st as *mut State as *mut u8,
                        core::mem::size_of::<State>(),
                    )
                },
                0,
            );
            st.insp_y = 64;
            st.insp_target_y = 64;
            st.hud_ms = 2400;
            // If Explorer or a Lua script handed off [sz_le4, path...] (kind=4), open it directly!
            let mut hbuf = [0u8; 40];
            let hn = api.ipc_handoff_take(4, &mut hbuf);
            if hn > 4 {
                let sz = (byte_at(&hbuf, 0) as u32)
                    | ((byte_at(&hbuf, 1) as u32) << 8)
                    | ((byte_at(&hbuf, 2) as u32) << 16)
                    | ((byte_at(&hbuf, 3) as u32) << 24);
                let plen = copy_bytes(&mut st.cur_path, 0, subslice(&hbuf, 4, hn));
                st.cur_path_len = plen as u8;
                st.file_size = sz.max(1);
                st.cursor = 0;
                st.page_base = 0;
                st.view = 1;
                st.from_handoff = 1;
                load_page(api, st, 0);
                sync_hex_scroll(api, st, false);
                trigger_slide(api, st);
                let path = subslice(&st.cur_path, 0, plen);
                let mut s = 0usize;
                let mut i = 0usize;
                while i < path.len() {
                    if byte_at(path, i) == b'/' {
                        s = i + 1;
                    }
                    i += 1;
                }
                set_title(api, subslice(path, s, path.len()));
                return 1;
            }
            if launch_explorer_picker(api) {
                return 1;
            }
            call_block(api, 0, CMD_SCAN_DIR, st as *const State);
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
            if st.view == 0 {
                if st.file_count > WIN_FILES as u8 {
                    let want = st.top.min(st.file_count - WIN_FILES as u8);
                    if want != st.win_base {
                        st.win_base = want;
                        call_block(api, 0, CMD_SLIDE_WIN, st as *const State);
                    }
                }
                call_block(api, 1, 0, st as *const State);
            } else if st.mode == 2 {
                call_block(api, 3, 1, st as *const State);
            } else {
                call_block(api, 2, 0, st as *const State);
                if st.insp_y < 64 {
                    call_block(api, 3, 2, st as *const State);
                }
            }
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
