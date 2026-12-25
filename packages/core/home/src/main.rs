//! Farad Animated Home Shell (`/apps/home.pkg`, P1 Paged Root Router).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE,
    KrxApiTable, KrxEvent, KrxStatusBar, MODAL_RESULT_SHEET_SELECTED, Op, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

fn sync_config(api: &KrxApiTable, st: &mut State) {
    st.show_nums = u8::from(api.prop_get(prop::SHOW_NUMBERS) != 0);
    st.show_labels = u8::from(api.prop_get(prop::SHOW_LABELS) != 0);
    st.nav_layout = api.prop_get(prop::NAV_LAYOUT);
    st.ui_anim = api.prop_get(prop::UI_ANIMATIONS);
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
    let per_page = grid_per_page(st.cfg.grid_density);
    let vis_lo = match st.active_view {
        VIEW_LIST => st.top,
        VIEW_CARDS => st.sel.saturating_sub(1),
        _ => grid_page_of(st.sel, st.cfg.grid_density) * per_page,
    };
    let app_lo = vis_lo.saturating_sub(2);
    let win_end = st.win_start.saturating_add(st.win_len as u16);
    let need_end = app_lo.saturating_add(per_page).min(st.total_apps);
    if st.dirty_scan != 0
        || (st.total_apps > MAX_WIN as u16 && (app_lo < st.win_start || need_end > win_end))
    {
        st.win_start = app_lo;
        call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
    }
}

fn target_sel_rect(st: &State) -> (i16, i16, i16) {
    if st.active_view == VIEW_LIST {
        let row = st.sel.saturating_sub(st.top).min(3) as i16;
        (2 << 4, (9 + row * 13) << 4, 122 << 4)
    } else {
        let (gx, gy, gw) = grid_tile_rect(st, st.sel);
        (gx << 4, gy << 4, gw << 4)
    }
}

fn snap_anim(st: &mut State) {
    let (tx, ty, tw) = target_sel_rect(st);
    st.sel_x_q4 = tx;
    st.sel_y_q4 = ty;
    st.sel_w_q4 = tw;
    st.page_slide_q4 = 0;
    st.drawer_y_q4 = if st.drawer_open != 0 {
        DRAWER_OPEN_Y
    } else {
        DRAWER_HIDDEN_Y
    };
    st.drawer_pill_q4 = ((st.drawer_sel.saturating_sub(st.drawer_top) as i16) * 10) << 4;
}

fn tick_animations(api: &KrxApiTable, st: &mut State) -> u32 {
    st.tick = st.tick.wrapping_add(1);
    let mut animating = false;
    let anim = effective_anim(st);

    if (st.tick & 7) == 0 {
        let rf = u8::from(api.prop_get(prop::RF_CARRIER) != 0);
        if rf != st.rf_active {
            st.rf_active = rf;
            animating = true;
        }
    }
    if st.intro_prog < 16 {
        let inc = if anim <= 1 { 4 } else { 2 };
        st.intro_prog = st.intro_prog.saturating_add(inc).min(16);
        animating = true;
    }

    if st.active_view == VIEW_SETTINGS {
        let d = st.set_target_y - st.set_scroll_y;
        if d != 0 {
            st.set_scroll_y += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
            animating = true;
        }
    } else {
        let (tx, ty, tw) = target_sel_rect(st);
        let nx = ease_q4(st.sel_x_q4, tx, anim);
        let ny = ease_q4(st.sel_y_q4, ty, anim);
        let nw = ease_q4(st.sel_w_q4, tw, anim);
        if nx != st.sel_x_q4 || ny != st.sel_y_q4 || nw != st.sel_w_q4 {
            st.sel_x_q4 = nx;
            st.sel_y_q4 = ny;
            st.sel_w_q4 = nw;
            animating = true;
        }
        if st.page_slide_q4 != 0 {
            st.page_slide_q4 = ease_q4(st.page_slide_q4, 0, anim);
            animating = true;
        }
    }

    let tgt_dy = if st.drawer_open != 0 {
        DRAWER_OPEN_Y
    } else {
        DRAWER_HIDDEN_Y
    };
    let ndy = ease_q4(st.drawer_y_q4, tgt_dy, anim);
    if ndy != st.drawer_y_q4 {
        st.drawer_y_q4 = ndy;
        animating = true;
    }
    let tgt_dp = ((st.drawer_sel.saturating_sub(st.drawer_top) as i16) * 10) << 4;
    let ndp = ease_q4(st.drawer_pill_q4, tgt_dp, anim);
    if ndp != st.drawer_pill_q4 {
        st.drawer_pill_q4 = ndp;
        animating = true;
    }

    if animating
        || (anim != 0 && st.cfg.icon_bob != 0 && (st.tick & 15) == 0 && st.active_view != VIEW_LIST)
    {
        1
    } else {
        0
    }
}

#[inline(never)]
fn update_status_bar(api: &KrxApiTable, st: &State) {
    let mut sb = [0u8; 64];
    sb[0] = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    if st.active_view == VIEW_SETTINGS {
        let _ = copy_bytes(&mut sb, 12, b"Home Settings");
        unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
        return;
    }
    let prefix: &[u8] = if st.drawer_open != 0 {
        b"Quick Controls"
    } else if st.active_view == VIEW_CARDS {
        b"Apps "
    } else {
        b"Home "
    };
    let mut p = copy_bytes(&mut sb, 12, prefix);
    if st.drawer_open == 0 {
        let total = total_len(st);
        let d = st.cfg.grid_density;
        let per = grid_per_page(d);
        let (a, b) = if st.active_view != VIEW_GRID {
            (st.sel + 1, total)
        } else {
            (
                grid_page_of(st.sel, d) + 1,
                grid_page_of(total + per - 1, d).max(1),
            )
        };
        let mut v = a.min(999);
        let mut pass = 0u8;
        unsafe {
            let sp = sb.as_mut_ptr();
            while pass < 2 {
                let (q, r) = kern_sdk::div_rem_10_u16(v);
                let (h, t) = kern_sdk::div_rem_10_u16(q);
                if h > 0 {
                    *sp.add(p) = b'0' + (h as u8);
                    p += 1;
                }
                if h > 0 || t > 0 {
                    *sp.add(p) = b'0' + t;
                    p += 1;
                }
                *sp.add(p) = b'0' + r;
                p += 1;
                if pass == 0 {
                    *sp.add(p) = b'/';
                    p += 1;
                    v = b.min(999);
                }
                pass += 1;
            }
        }
    }
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const KrxStatusBar)) };
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            unsafe {
                core::ptr::write_bytes(
                    st as *mut State as *mut u8,
                    0,
                    core::mem::size_of::<State>(),
                );
            }
            sync_config(api, st);
            call_block(api, BLK_HOOKS, CMD_SET_LOAD, st as *const State);
            st.dirty_scan = 1;
            st.drawer_y_q4 = DRAWER_HIDDEN_Y;
            if ((param as usize) & 0xFF) == 1 {
                st.launched_from_hook = 1;
                st.active_view = VIEW_SETTINGS;
                st.prev_view = st.cfg.view_mode.min(VIEW_CARDS);
            } else {
                st.launched_from_hook = 0;
                st.active_view = st.cfg.view_mode.min(VIEW_CARDS);
                st.prev_view = st.active_view;
            }
            st.intro_prog = if effective_anim(st) != 0 { 0 } else { 16 };
            sync_window(api, st);
            snap_anim(st);
            st.last_page = grid_page_of(st.sel, st.cfg.grid_density);
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    let cmd = CMD_OPS_KEY | ((ev.key as u32) << 8) | ((ev.payload & 0xFF) << 16);
                    let rc = call_block(api, BLK_OPS, cmd, st as *const State);
                    if (rc & 2) != 0 {
                        let sr = call_block(api, BLK_SETTINGS, CMD_SET_ACT, st as *const State);
                        if sr == 2 {
                            call_block(api, BLK_HOOKS, CMD_SET_SAVE, st as *const State);
                        } else if sr == 3 {
                            call_block(api, BLK_HOOKS, CMD_SET_RESET, st as *const State);
                        }
                        sync_config(api, st);
                    } else if (rc & 4) != 0 {
                        let dir = (rc >> 8) & 3;
                        let dr = call_block(
                            api,
                            BLK_DRAWER,
                            CMD_DRAWER_ACT | (dir << 8),
                            st as *const State,
                        );
                        if dr == 2 {
                            st.drawer_open = 0;
                            st.prev_view = st.active_view;
                            st.active_view = VIEW_SETTINGS;
                        }
                        sync_config(api, st);
                    }
                    if (rc & 1) != 0 {
                        sync_window(api, st);
                        if (rc & 8) != 0 {
                            snap_anim(st);
                        }
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_ENCODER => {
                    let raw = (ev.payload as i32).clamp(-6, 6);
                    if raw != 0 {
                        let cmd = CMD_OPS_ENC | (((raw as i8) as u8 as u32) << 8);
                        let _ = call_block(api, BLK_OPS, cmd, st as *const State);
                        sync_window(api, st);
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_MODAL => {
                    if (ev.payload & 0xFF) as u8 == MODAL_RESULT_SHEET_SELECTED {
                        let packed = ((ev.key as u32) << 8) | (((ev.payload >> 8) & 0xFF) << 16);
                        if call_block(
                            api,
                            BLK_SETTINGS,
                            CMD_SET_SHEET | packed,
                            st as *const State,
                        ) == 2
                        {
                            call_block(api, BLK_HOOKS, CMD_SET_SAVE, st as *const State);
                        }
                        st.prev_view = st.cfg.view_mode.min(VIEW_CARDS);
                        sync_config(api, st);
                        sync_window(api, st);
                        update_status_bar(api, st);
                    }
                    // Always consume modal dismissal so EXIT never cascades out of Home
                    1
                }
                KRX_EV_TICK => tick_animations(api, st),
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            let blk = match st.active_view {
                VIEW_LIST => BLK_LIST,
                VIEW_CARDS => BLK_SPOTLIGHT,
                VIEW_SETTINGS => BLK_SETTINGS,
                _ => BLK_GRID,
            };
            call_block(
                api,
                blk,
                if blk == BLK_SETTINGS {
                    CMD_SET_RENDER
                } else {
                    CMD_RENDER
                },
                st as *const State,
            );
            if st.active_view != VIEW_SETTINGS
                && (st.drawer_open != 0 || st.drawer_y_q4 < DRAWER_HIDDEN_Y)
            {
                call_block(api, BLK_DRAWER, CMD_DRAWER_RENDER, st as *const State);
            }
            0
        }
        KRX_OP_EXIT => 0,
        _ => 0,
    }
}

krx_entry!(app_entry);
