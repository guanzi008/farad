//! Kern Date & Time Settings Module (`/apps/rtc.mod`, P1 v2 Paged).
//!
//! Hooks `settings.system` ("Date & Time") and `settings.time` so any app can open it.
//! Prevents clock desync while editing by preserving live seconds on Date edits and live
//! ticking untouched seconds during Time edits.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KRX_SYS_INFO_FLAG_HAS_GNSS, KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, KrxApiTable,
    KrxEvent, KrxSysInfo, Op, key, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<RtcState> = core::mem::MaybeUninit::uninit();

fn row_count(st: &RtcState) -> u8 {
    match st.view {
        VIEW_MAIN => 4 + st.has_gnss,
        _ => 4,
    }
}

fn key_dir(k: u8, nav: u8, editing: bool) -> i8 {
    let mut d: i8 = if k == key::UP || k == key::KEY2 || k == key::KEY4 {
        -1
    } else if k == key::DOWN || k == key::KEY8 || k == key::KEY6 {
        1
    } else {
        0
    };
    if ((k == key::UP || k == key::DOWN) && nav != 0 && editing)
        || ((k == key::KEY2 || k == key::KEY8) && editing)
    {
        d = -d;
    }
    d
}

#[inline(never)]
fn adjust_active(api: &KrxApiTable, st: &mut RtcState, dir: i8) {
    let d = dir as i16;
    match st.view {
        VIEW_MAIN => {
            // Row 2: Timezone (`TZ_QUARTER`, 0..=104 in 15-min steps)
            let cur = api.prop_get(prop::TZ_QUARTER) as i16;
            let next = clamp_i16(cur + d, 0, 104) as u8;
            if next != cur as u8 && api.pref_set(prop::TZ_QUARTER, next) {
                st.dirty = 1;
            }
        }
        VIEW_TIME => match st.sel {
            0 => st.ed_hr = ((st.ed_hr as i16 + d + 24) % 24) as u8,
            1 => st.ed_min = ((st.ed_min as i16 + d + 60) % 60) as u8,
            2 => {
                if st.sec_touched == 0 {
                    st.ed_sec = byte_at(&rtc_read(api), 6).min(59);
                    st.sec_touched = 1;
                }
                st.ed_sec = ((st.ed_sec as i16 + d + 60) % 60) as u8;
            }
            _ => {}
        },
        VIEW_DATE => {
            match st.sel {
                0 => st.ed_year = clamp_i16(st.ed_year as i16 + d, 2026, 2099) as u16,
                1 => {
                    let m = st.ed_mon as i16 + d;
                    st.ed_mon = if m < 1 { 12 } else if m > 12 { 1 } else { m as u8 };
                }
                2 => {
                    let dim = days_in_mon(api, st.ed_year, st.ed_mon) as i16;
                    let day = st.ed_day as i16 + d;
                    st.ed_day = (if day < 1 { dim } else if day > dim { 1 } else { day }) as u8;
                }
                _ => {}
            }
            let max_d = days_in_mon(api, st.ed_year, st.ed_mon);
            if st.ed_day > max_d {
                st.ed_day = max_d;
            }
        }
        _ => {}
    }
}

#[inline(never)]
fn step_dir(api: &KrxApiTable, st: &mut RtcState, dir: i8) {
    if st.view == VIEW_TZ {
        let next = if dir < 0 {
            if st.tz_idx == 0 { (TZ_COUNT - 1) as u8 } else { st.tz_idx - 1 }
        } else if (st.tz_idx as usize) + 1 >= TZ_COUNT {
            0
        } else {
            st.tz_idx + 1
        };
        st.tz_idx = next;
        let q = unsafe { *TZ_QUARTERS.get_unchecked(next as usize) };
        st.tz_tgt_x = tz_stripe_x(q);
        if api.prop_get(prop::UI_ANIMATIONS) == 0 {
            st.tz_cur_x = st.tz_tgt_x;
        }
        return;
    }
    if st.editing != 0 {
        adjust_active(api, st, dir);
        return;
    }
    let total = row_count(st);
    let anim = api.prop_get(prop::UI_ANIMATIONS) != 0;
    let next = if dir < 0 {
        if st.sel == 0 { total - 1 } else { st.sel - 1 }
    } else if st.sel + 1 >= total {
        0
    } else {
        st.sel + 1
    };
    st.sel = next;
    scroll_adjust(st, next, total, anim);
}

#[inline(never)]
fn on_confirm(api: &KrxApiTable, st: &mut RtcState) {
    match st.view {
        VIEW_MAIN => match st.sel {
            0 => {
                let rtc = rtc_read(api);
                st.ed_hr = byte_at(&rtc, 4).min(23);
                st.ed_min = byte_at(&rtc, 5).min(59);
                st.ed_sec = byte_at(&rtc, 6).min(59);
                st.sec_touched = 0;
                st.sel = 0;
                st.top_row = 0;
                scroll_adjust(st, 0, 4, false);
                enter_view(api, st, VIEW_TIME, b"Set Time", 16);
            }
            1 => {
                let rtc = rtc_read(api);
                let yr = (byte_at(&rtc, 0) as u16) | ((byte_at(&rtc, 1) as u16) << 8);
                st.ed_year = yr.clamp(2026, 2099);
                st.ed_mon = byte_at(&rtc, 2).clamp(1, 12);
                st.ed_day = byte_at(&rtc, 3).clamp(1, 31);
                st.sel = 0;
                st.top_row = 0;
                scroll_adjust(st, 0, 4, false);
                enter_view(api, st, VIEW_DATE, b"Set Date", 16);
            }
            2 => {
                let q = api.prop_get(prop::TZ_QUARTER).min(104);
                let idx = tz_index_of(q);
                st.tz_idx = idx;
                let tx = tz_stripe_x(unsafe { *TZ_QUARTERS.get_unchecked(idx as usize) });
                st.tz_cur_x = tx;
                st.tz_tgt_x = tx;
                enter_view(api, st, VIEW_TZ, b"Timezone", 16);
            }
            3 | 4 => {
                let bit = if st.sel == 3 { 1u8 } else { 2u8 };
                let cur = api.prop_get(prop::RTC_SYNC);
                if api.pref_set(prop::RTC_SYNC, cur ^ bit) {
                    st.dirty = 1;
                }
            }
            _ => {}
        },
        VIEW_TIME => {
            if st.sel < 3 {
                st.editing ^= 1;
            } else {
                // Zero-desync commit: re-read live Date (and live Second if untouched!)
                let live = rtc_read(api);
                let yr = ((byte_at(&live, 0) as u16) | ((byte_at(&live, 1) as u16) << 8)).max(2026);
                let mon = byte_at(&live, 2).clamp(1, 12);
                let day = byte_at(&live, 3).clamp(1, 31);
                let sec = if st.sec_touched != 0 { st.ed_sec } else { byte_at(&live, 6).min(59) };
                rtc_write(api, yr, mon, day, st.ed_hr, st.ed_min, sec);
                api.show_toast(b"Time saved", 900);
                st.sel = 0;
                st.top_row = 0;
                scroll_adjust(st, 0, row_count(st), false);
                enter_view(api, st, VIEW_MAIN, b"Date & Time", -16);
            }
        }
        VIEW_DATE => {
            if st.sel < 3 {
                st.editing ^= 1;
            } else {
                // Zero-desync commit: re-read live HH:MM:SS at exact commit instant!
                let live = rtc_read(api);
                rtc_write(
                    api,
                    st.ed_year,
                    st.ed_mon,
                    st.ed_day,
                    byte_at(&live, 4).min(23),
                    byte_at(&live, 5).min(59),
                    byte_at(&live, 6).min(59),
                );
                api.show_toast(b"Date saved", 900);
                st.sel = 1;
                st.top_row = 0;
                scroll_adjust(st, 1, row_count(st), false);
                enter_view(api, st, VIEW_MAIN, b"Date & Time", -16);
            }
        }
        VIEW_TZ => {
            let q = unsafe { *TZ_QUARTERS.get_unchecked((st.tz_idx as usize).min(TZ_COUNT - 1)) };
            if api.pref_set(prop::TZ_QUARTER, q) {
                st.dirty = 1;
                let _ = api.flush();
            }
            api.show_toast(b"Timezone saved", 900);
            st.sel = 2;
            st.top_row = 0;
            scroll_adjust(st, 2, 4 + st.has_gnss, false);
            enter_view(api, st, VIEW_MAIN, b"Date & Time", -16);
        }
        _ => {}
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut RtcState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            st.tick_ctr = st.tick_ctr.wrapping_add(1);
            let mut redraw = (st.tick_ctr & 15) == 0; // live clock tick refresh
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
                redraw = true;
            }
            if st.slide_x != 0 {
                let s = st.slide_x;
                st.slide_x -= if s > 0 { (s + 3) >> 2 } else { (s - 3) >> 2 };
                redraw = true;
            }
            if st.view == VIEW_TZ && st.tz_cur_x != st.tz_tgt_x {
                let dx = st.tz_tgt_x - st.tz_cur_x;
                st.tz_cur_x += if dx > 0 { (dx + 3) >> 2 } else { (dx - 3) >> 2 };
                redraw = true;
            }
            if st.held_key != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    let d = key_dir(
                        st.held_key - 1,
                        api.prop_get(prop::NAV_LAYOUT),
                        st.editing != 0 || st.view == VIEW_TZ,
                    );
                    if d != 0 {
                        step_dir(api, st, d);
                        redraw = true;
                    }
                    let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
                    let mut ms = unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16;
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
            step_dir(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT {
                    if st.editing != 0 {
                        st.editing = 0;
                        return 1;
                    }
                    if st.view != VIEW_MAIN {
                        let back_sel = match st.view {
                            VIEW_DATE => 1,
                            VIEW_TZ => 2,
                            _ => 0,
                        };
                        st.sel = back_sel;
                        st.top_row = 0;
                        scroll_adjust(st, back_sel, 4 + st.has_gnss, false);
                        enter_view(api, st, VIEW_MAIN, b"Date & Time", -16);
                        return 1;
                    }
                    return 0;
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            st.slide_x = 0;
            let k = ev.key;
            if k == key::EXIT {
                return u32::from(st.view != VIEW_MAIN || st.editing != 0);
            }
            if k == key::MENU || k == key::KEY5 {
                on_confirm(api, st);
                return 1;
            }
            // Quick-zero seconds on `0` inside Set Time, or quick-jump to UTC+00 (GMT) in World Map
            if k == key::KEY0 {
                if st.view == VIEW_TIME && st.sel == 2 {
                    st.ed_sec = 0;
                    st.sec_touched = 1;
                    return 1;
                }
                if st.view == VIEW_TZ {
                    st.tz_idx = TZ_IDX_UTC0; // Europe/London (UTC+00:00)
                    st.tz_tgt_x = tz_stripe_x(48);
                    return 1;
                }
            }
            let dir = key_dir(k, api.prop_get(prop::NAV_LAYOUT), st.editing != 0 || st.view == VIEW_TZ);
            if dir != 0 {
                st.held_key = k.wrapping_add(1);
                st.repeat_steps = 0;
                let hd = api.prop_get(prop::HOLD_DELAY).min(3) as usize;
                st.repeat_ms = (unsafe { *prop::options::HOLD_DELAY_CS.get_unchecked(hd) } as u16) * 10;
                step_dir(api, st, dir);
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
            fill_bytes(
                unsafe {
                    core::slice::from_raw_parts_mut(
                        st as *mut RtcState as *mut u8,
                        core::mem::size_of::<RtcState>(),
                    )
                },
                0,
            );
            let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
            if api.sys_info(unsafe { si.assume_init_mut() }) {
                let fl = unsafe { si.assume_init_ref() }.flags;
                st.has_gnss = u8::from((fl & KRX_SYS_INFO_FLAG_HAS_GNSS) != 0);
                st.has_vbat = u8::from((fl & KRX_SYS_INFO_FLAG_HAS_SOFT_PWR) != 0);
            }
            set_status_title(api, b"Date & Time");
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) }
        }
        KRX_OP_RENDER => {
            api.clear();
            st.anim_tick = if api.prop_get(prop::UI_ANIMATIONS) != 0 {
                (((st.tick_ctr >> 2) as u16) << 1) | 1
            } else {
                0
            };
            let blk = u8::from(st.view == VIEW_TZ);
            let _ = call_paged(api, blk, st, 0);
            if st.view != VIEW_TZ {
                finish_list_frame(api, st.cur_y, row_count(st));
            }
            if st.slide_x != 0 {
                let _ = api.call_op(
                    Op::GfxDraw,
                    sub::gfx_draw::SCROLL as usize,
                    (st.slide_x as u8) as usize,
                    0,
                );
            }
            1
        }
        KRX_OP_EXIT => {
            if st.dirty != 0 {
                let _ = api.flush();
            }
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
