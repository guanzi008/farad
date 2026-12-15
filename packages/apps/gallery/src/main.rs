//! `gallery.pkg` — Zero-Lag Multi-Layout Animated Gallery, Hold-M Options & Media Hub (`P1 v2`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_SHEET_SELECTED, hook_id, key, krx_entry, prop,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<GalleryState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn run_pg(api: &KrxApiTable, st: &mut GalleryState, pg: u8, cmd: u8) -> u32 {
    call_paged(api, pg, st, cmd)
}

#[inline(never)]
fn ease(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

#[inline(never)]
fn wake_hud(api: &KrxApiTable, st: &mut GalleryState) {
    st.hud_target = 0;
    st.hud_timer_ms = 2200;
    if api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.hud_y = 0;
    }
}

#[inline(never)]
fn enter_viewer(api: &KrxApiTable, st: &mut GalleryState) {
    st.view = VIEW_IMAGE;
    st.img_loaded = 0;
    st.hud_y = 12;
    wake_hud(api, st);
    st.slide_x = if api.prop_get(prop::UI_ANIMATIONS) != 0 { 48 } else { 0 };
    set_fullscreen_bar(api, st, true);
}

#[inline(never)]
fn step_sel(api: &KrxApiTable, st: &mut GalleryState, delta: i8) {
    if st.count == 0 || st.from_intent != 0 {
        return;
    }
    let n = st.count as i16;
    let mut next = (st.sel as i16) + (delta as i16);
    while next < 0 {
        next += n;
    }
    while next >= n {
        next -= n;
    }
    st.sel = next as u8;
    if st.view == VIEW_GRID {
        let _ = run_pg(api, st, PAGE_SCAN, 1);
    } else {
        st.img_loaded = 0;
        wake_hud(api, st);
        if api.prop_get(prop::UI_ANIMATIONS) != 0 {
            st.slide_x = if delta > 0 { 64 } else { -64 };
        }
    }
}

#[inline(never)]
fn nav_delta(k: u8, flip: bool, layout: u8, grid: bool) -> i8 {
    let row_step: i8 = if !grid || layout == LAYOUT_LIST {
        1
    } else if layout == LAYOUT_LARGE {
        2
    } else {
        3
    };
    match k {
        key::UP => if flip { 1 } else { -1 },
        key::DOWN => if flip { -1 } else { 1 },
        key::KEY2 => -row_step,
        key::KEY8 => row_step,
        key::KEY4 | key::SIDE1 => -1,
        key::KEY6 | key::SIDE2 => 1,
        _ => 0,
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut GalleryState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        let mut dirty = false;
        let dt = (ev.payload as u16).max(16);

        if st.held_key != 0 {
            if st.repeat_ms > dt {
                st.repeat_ms -= dt;
            } else {
                step_sel(api, st, st.held_key as i8);
                dirty = true;
                st.repeat_ms = 55;
            }
        }

        // Defer initial scan by 1 tick so open key-beep finishes cleanly with zero lag!
        if st.view == VIEW_GRID {
            if st.scanned < 2 {
                st.scanned += 1;
                if st.scanned == 2 {
                    let _ = run_pg(api, st, PAGE_SCAN, 0);
                    dirty = true;
                }
            } else {
                st.hud_div = st.hud_div.wrapping_add(1);
                if st.thumb_cursor < st.count {
                    if (st.hud_div & 1) == 0 {
                        let idx = st.thumb_cursor;
                        st.thumb_cursor += 1;
                        let _ = run_pg(api, st, PAGE_DECODE, idx.wrapping_add(1));
                        dirty = true;
                    }
                } else if st.hud_div == 0 && st.held_key == 0 {
                    let _ = run_pg(api, st, PAGE_SCAN, 0);
                    dirty = true;
                }
            }
            // Pure-RAM ease animations (ZERO SPI page swaps on idle ticks!)
            if ease(&mut st.cur_y, st.target_y)
                | ease(&mut st.sel_x, st.target_sx)
                | ease(&mut st.sel_y, st.target_sy)
            {
                dirty = true;
            }
        } else {
            if st.anim_frames > 1 {
                st.anim_accum = st.anim_accum.wrapping_add(dt);
                dirty |= run_pg(api, st, PAGE_VIEW, 200) != 0;
            }
            if ease(&mut st.slide_x, 0) {
                dirty = true;
            }
            if st.hud_target == 0 && st.hud_timer_ms > 0 {
                if st.hud_timer_ms > dt {
                    st.hud_timer_ms -= dt;
                } else {
                    st.hud_timer_ms = 0;
                    st.hud_target = 12;
                }
            }
            if st.hud_y != st.hud_target {
                st.hud_div = st.hud_div.wrapping_add(1);
                if (st.hud_div & 1) == 0 {
                    st.hud_y += if st.hud_y < st.hud_target { 1 } else { -1 };
                    dirty = true;
                }
            }
        }
        return u32::from(dirty);
    }
    if ev.kind == KRX_EV_ENCODER {
        step_sel(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
        return 1;
    }
    if ev.kind == KRX_EV_MODAL {
        if ev.key == MODAL_ACTIONS && ev.flags == MODAL_RESULT_SHEET_SELECTED {
            match ev.payload as u8 {
                0 => {
                    // Decode the pure selected image (no modal/HUD overlay) before encoding boot splash!
                    let _ = run_pg(api, st, PAGE_DECODE, 0);
                    let _ = run_pg(api, st, PAGE_OPS, CMD_OPS_SPLASH);
                }
                1 => st.invert ^= 1,
                2 => {
                    let _ = run_pg(api, st, PAGE_SCAN, 21);
                }
                _ => {}
            }
            return 1;
        }
        if ev.key == MODAL_GRID_OPTS && ev.flags == MODAL_RESULT_SHEET_SELECTED {
            if run_pg(api, st, PAGE_SCAN, 10u8.wrapping_add(ev.payload as u8)) != 0 {
                let _ = run_pg(api, st, PAGE_SCAN, 21);
            }
            return 1;
        }
        if ev.key == MODAL_DELETE && ev.flags == MODAL_RESULT_CONFIRMED {
            let _ = run_pg(api, st, PAGE_OPS, CMD_OPS_DO_DEL);
            st.sel_mask = 0;
            st.view = VIEW_GRID;
            st.from_intent = 0;
            st.scanned = 1;
            st.thumb_cursor = 0;
            set_fullscreen_bar(api, st, false);
            return 1;
        }
        return 0;
    }
    if ev.kind == KRX_EV_KEY {
        let k = ev.key;
        if ev.payload == key::STATE_HELD {
            if (k == key::MENU || k == key::KEY5) && st.view == VIEW_GRID && st.m_down != 0 {
                st.m_down = 0;
                let _ = run_pg(api, st, PAGE_SCAN, 20);
                return 1;
            }
            return 0;
        }
        if ev.payload == key::STATE_RELEASED {
            st.held_key = 0;
            if (k == key::MENU || k == key::KEY5) && st.m_down != 0 {
                st.m_down = 0;
                if st.view == VIEW_GRID && st.count > 0 {
                    if st.pick_mode != 0 {
                        let _ = run_pg(api, st, PAGE_SCAN, 22);
                        return 0;
                    }
                    if st.sel_mask != 0 {
                        st.sel_mask ^= 1u8 << (st.sel & 7);
                        return 1;
                    }
                    enter_viewer(api, st);
                    return 1;
                }
            }
            if k == key::EXIT {
                if st.view == VIEW_IMAGE && st.from_intent == 0 {
                    st.view = VIEW_GRID;
                    set_fullscreen_bar(api, st, false);
                    return 1;
                }
                if st.sel_mask != 0 {
                    st.sel_mask = 0;
                    return 1;
                }
                set_fullscreen_bar(api, st, false);
                return 0;
            }
            return 0;
        }
        if ev.payload != key::STATE_PRESSED {
            return 0;
        }
        let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
        let d = nav_delta(k, flip, st.layout_mode, st.view == VIEW_GRID);
        if d != 0 {
            st.held_key = d as u8;
            st.repeat_ms = 240;
            step_sel(api, st, d);
            return 1;
        }
        if st.view == VIEW_GRID {
            if k == key::MENU || k == key::KEY5 {
                st.m_down = 1;
                return 1;
            }
            if k == key::STAR {
                st.layout_mode = if st.layout_mode >= 2 { 0 } else { st.layout_mode + 1 };
                let _ = run_pg(api, st, PAGE_SCAN, 1);
                return 1;
            }
            if k == key::KEY0 && st.count > 0 {
                st.sel_mask ^= 1u8 << (st.sel & 7);
                return 1;
            }
            return 0;
        } else {
            if k == key::EXIT {
                return 0;
            }
            let was_hidden = st.hud_y >= 10;
            wake_hud(api, st);
            if k == key::STAR {
                if !was_hidden {
                    st.hud_target = 12;
                    st.hud_timer_ms = 0;
                }
            } else if k == key::MENU || k == key::KEY5 {
                let _ = run_pg(api, st, PAGE_OPS, CMD_OPS_SHEET);
            }
            return 1;
        }
    } else {
        0
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut GalleryState as *mut u8,
                    core::mem::size_of::<GalleryState>(),
                )
            };
            fill_bytes(raw, 0);
            st.sel_x = 7;
            st.sel_y = 10;
            st.target_sx = 7;
            st.target_sy = 10;
            if (param as usize) == 1 {
                let _ = run_pg(api, st, PAGE_OPS, CMD_OPS_CAPTURE);
                return 0;
            }
            if (param as usize) == hook_id(b"media.pick") as usize {
                st.pick_mode = 1;
                set_title(api, b"Pick Image");
                return 1;
            }
            if run_pg(api, st, PAGE_SCAN, 250) != 0 {
                enter_viewer(api, st);
                return 1;
            }
            set_fullscreen_bar(api, st, false);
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
            if st.view == VIEW_GRID {
                api.clear();
                let _ = run_pg(api, st, PAGE_GRID, 0);
            } else {
                if st.img_loaded == 0 || st.anim_frames <= 1 {
                    let _ = run_pg(api, st, PAGE_DECODE, 0);
                }
                let _ = run_pg(api, st, PAGE_VIEW, 0);
            }
            1
        }
        KRX_OP_EXIT => {
            set_fullscreen_bar(api, st, false);
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
