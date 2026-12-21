//! Farad Clock, Stopwatch, Timer & Calendar (`/apps/clock.pkg`, P1 v2 Paged).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, KrxApiTable, KrxEvent, KrxSysInfo, Op, key,
    krx_entry, nth_packed_slice, prop, sub,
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

fn ease(cur: &mut i16, target: i16) -> bool {
    let d = target - *cur;
    if d == 0 {
        return false;
    }
    *cur += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
    true
}

#[inline(never)]
fn sync_status_bar(api: &KrxApiTable, st: &State) {
    if st.tab == TAB_CAL {
        let mut buf = [0u8; 16];
        let p = copy_bytes(
            &mut buf,
            0,
            nth_packed_slice(MONTHS, st.cal_mon.saturating_sub(1).min(11)),
        );
        set_byte(&mut buf, p, b' ');
        let p = push_u16_dec(&mut buf, p + 1, st.cal_year, 4);
        set_title(api, subslice(&buf, 0, p));
    } else if st.tab == TAB_CLOCK && st.edit_mode != 0 {
        set_title(api, b"Set Clock");
    } else {
        set_title(api, nth_packed_slice(TAB_TITLES, st.tab & 3));
    }
}

fn sync_rtc_anchor(api: &KrxApiTable, st: &mut State, now_ms: u32) -> bool {
    let mut rtc = [0u8; 7];
    if api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_GET as usize,
        rtc.as_mut_ptr() as usize,
        0,
    ) != 0
    {
        return false;
    }
    let yr = ((byte_at(&rtc, 0) as u16) | ((byte_at(&rtc, 1) as u16) << 8)).max(2026);
    let mon = byte_at(&rtc, 2).clamp(1, 12);
    let day = byte_at(&rtc, 3).clamp(1, 31);
    let hr = byte_at(&rtc, 4);
    let min = byte_at(&rtc, 5);
    let sec = byte_at(&rtc, 6);
    if yr == st.cur_year
        && mon == st.cur_mon
        && day == st.cur_day
        && hr == st.cur_hr
        && min == st.cur_min
        && sec == st.cur_sec
    {
        return false;
    }
    st.base_year = yr;
    st.base_mon = mon;
    st.base_day = day;
    st.base_day_secs = (hr as u32) * 3600 + (min as u32) * 60 + (sec as u32);
    st.base_ticks_ms = now_ms;
    true
}

fn update_wall_clock(api: &KrxApiTable, st: &mut State, now_ms: u32) {
    let el_ms = now_ms.wrapping_sub(st.base_ticks_ms);
    let el_s = udiv(api, el_ms, 1000);
    st.cur_ms = (el_ms - el_s * 1000) as u16;

    let tot = st.base_day_secs.wrapping_add(el_s);
    let add_days = udiv(api, tot, 86_400);
    let rem = tot - add_days * 86_400;
    let hr = udiv(api, rem, 3600);
    let rem_m = rem - hr * 3600;
    let mn = udiv(api, rem_m, 60);
    let sc = rem_m - mn * 60;

    let mut y = st.base_year;
    let mut m = st.base_mon;
    let mut d = st.base_day as u32 + add_days;
    loop {
        let dim = days_in_mon(api, y, m) as u32;
        if d <= dim {
            break;
        }
        d -= dim;
        m += 1;
        if m > 12 {
            m = 1;
            y = y.saturating_add(1);
        }
    }
    st.cur_year = y;
    st.cur_mon = m;
    st.cur_day = d as u8;
    st.cur_hr = hr as u8;
    st.cur_min = mn as u8;
    st.cur_sec = sc as u8;
    st.cur_wday = weekday_of(api, y, m, d as u8);
}

fn commit_edit_anchor(api: &KrxApiTable, st: &mut State) {
    st.base_year = st.cur_year;
    st.base_mon = st.cur_mon;
    st.base_day = st.cur_day;
    st.base_day_secs =
        (st.cur_hr as u32) * 3600 + (st.cur_min as u32) * 60 + (st.cur_sec as u32);
    st.base_ticks_ms = api.ticks_ms();
    st.time_src = 1;
    st.cur_wday = weekday_of(api, st.cur_year, st.cur_mon, st.cur_day);
    let rtc = [
        (st.cur_year & 0xFF) as u8,
        (st.cur_year >> 8) as u8,
        st.cur_mon,
        st.cur_day,
        st.cur_hr,
        st.cur_min,
        st.cur_sec,
    ];
    let _ = api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_SET as usize,
        rtc.as_ptr() as usize,
        0,
    );
}

fn switch_tab(api: &KrxApiTable, st: &mut State, next: u8, dir: i16) {
    st.tab = next & 3;
    st.edit_mode = 0;
    st.dot_tx = 49 + (st.tab as i16) * 7;
    if api.prop_get(prop::UI_ANIMATIONS) == 0 {
        st.dot_x = st.dot_tx;
        st.slide_x = 0;
    } else {
        st.slide_x = if dir < 0 { -40 } else { 40 };
    }
    sync_status_bar(api, st);
}

fn nav_delta(api: &KrxApiTable, k: u8) -> i32 {
    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
    if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else if k == key::KEY2 || k == key::KEY4 {
        -1
    } else if k == key::KEY8 || k == key::KEY6 {
        1
    } else {
        0
    }
}

fn step_value(api: &KrxApiTable, st: &mut State, d: i32) -> bool {
    if st.tab == TAB_CLOCK && st.edit_mode != 0 {
        match st.edit_field {
            0 => st.cur_hr = ((st.cur_hr as i32 + d).rem_euclid(24)) as u8,
            1 => st.cur_min = ((st.cur_min as i32 + d).rem_euclid(60)) as u8,
            2 => st.cur_year = (st.cur_year as i32 + d).clamp(2025, 2099) as u16,
            3 => st.cur_mon = ((st.cur_mon as i32 - 1 + d).rem_euclid(12) + 1) as u8,
            _ => {
                let dim = days_in_mon(api, st.cur_year, st.cur_mon) as i32;
                st.cur_day = ((st.cur_day as i32 - 1 + d).rem_euclid(dim) + 1) as u8;
            }
        }
        let dim = days_in_mon(api, st.cur_year, st.cur_mon);
        if st.cur_day > dim {
            st.cur_day = dim;
        }
        commit_edit_anchor(api, st);
        true
    } else if st.tab == TAB_TIMER && st.tm_running == 0 {
        let step: i32 = if st.tm_total_ms >= 300_000 { 60_000 } else { 10_000 };
        let next = (st.tm_total_ms as i32 + d * step).clamp(10_000, 5_940_000) as u32;
        st.tm_total_ms = next;
        st.tm_rem_ms = next;
        st.tm_done = 0;
        true
    } else if st.tab == TAB_CAL {
        let mut day = st.cal_day as i32 + d;
        let dim = days_in_mon(api, st.cal_year, st.cal_mon) as i32;
        if day < 1 {
            if st.cal_mon <= 1 {
                st.cal_mon = 12;
                st.cal_year = st.cal_year.saturating_sub(1).max(2000);
            } else {
                st.cal_mon -= 1;
            }
            day = days_in_mon(api, st.cal_year, st.cal_mon) as i32;
            if api.prop_get(prop::UI_ANIMATIONS) != 0 {
                st.slide_x = -24;
            }
            sync_status_bar(api, st);
        } else if day > dim {
            if st.cal_mon >= 12 {
                st.cal_mon = 1;
                st.cal_year = (st.cal_year + 1).min(2099);
            } else {
                st.cal_mon += 1;
            }
            day = 1;
            if api.prop_get(prop::UI_ANIMATIONS) != 0 {
                st.slide_x = 24;
            }
            sync_status_bar(api, st);
        }
        st.cal_day = day as u8;
        true
    } else {
        false
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut State, ev: &KrxEvent) -> u32 {
    let now_ms = api.ticks_ms();
    match ev.kind {
        KRX_EV_TICK => {
            let mut redraw = ease(&mut st.dot_x, st.dot_tx);
            redraw |= ease(&mut st.slide_x, 0);
            let dt_hud = (ev.payload as u16).max(16);
            st.hud_ms = st.hud_ms.saturating_sub(dt_hud);
            let hud_tgt = if st.tab == TAB_CLOCK && st.edit_mode == 0 && st.hud_ms == 0 {
                10
            } else {
                0
            };
            redraw |= ease(&mut st.hud_y, hud_tgt);

            if st.held_key != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    let d = nav_delta(api, st.held_key - 1);
                    if d != 0 && step_value(api, st, d) {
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

            if st.sec_anim < 0 {
                st.sec_anim += 1;
                redraw = true;
            }

            if st.edit_mode == 0 {
                let old_ms = st.cur_ms;
                let old_sec = st.cur_sec;
                update_wall_clock(api, st, now_ms);
                if sync_rtc_anchor(api, st, now_ms) {
                    update_wall_clock(api, st, now_ms);
                    redraw = true;
                }
                if st.cur_sec != old_sec && api.prop_get(prop::UI_ANIMATIONS) != 0 {
                    st.sec_anim = -4;
                    redraw = true;
                }
                if st.tab == TAB_CLOCK && (st.cur_ms >> 4) != (old_ms >> 4) {
                    redraw = true;
                }
            }
            if st.sw_running != 0 && st.tab == TAB_WATCH {
                redraw = true;
            }
            if st.tm_running != 0 {
                let dt = now_ms.wrapping_sub(st.tm_last_ms);
                st.tm_last_ms = now_ms;
                if dt >= st.tm_rem_ms {
                    st.tm_rem_ms = 0;
                    st.tm_running = 0;
                    st.tm_done = 1;
                    let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | (1200 << 8), 180, 0);
                } else {
                    st.tm_rem_ms -= dt;
                }
                if st.tab == TAB_TIMER {
                    redraw = true;
                }
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            st.hud_ms = 2600;
            let d = if (ev.payload as i32) < 0 { -1 } else { 1 };
            if !step_value(api, st, d) {
                switch_tab(api, st, (st.tab as i32 + d).rem_euclid(4) as u8, d as i16);
            }
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT && st.edit_mode != 0 {
                    st.edit_mode = 0;
                    sync_status_bar(api, st);
                    return 1;
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            st.hud_ms = 2600;
            let k = ev.key;
            if k == key::EXIT {
                st.held_key = 0;
                return u32::from(st.edit_mode != 0);
            }
            if k == key::STAR {
                switch_tab(api, st, (st.tab + 1) & 3, 1);
                return 1;
            }
            let d = nav_delta(api, k);
            if d != 0 && step_value(api, st, d) {
                st.held_key = k.wrapping_add(1);
                st.repeat_steps = 0;
                st.repeat_ms = 250 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 125;
                return 1;
            }
            if k == key::MENU || k == key::KEY5 {
                match st.tab {
                    TAB_CLOCK => {
                        if st.edit_mode == 0 {
                            st.edit_mode = 1;
                            st.edit_field = 0;
                        } else if st.edit_field >= 4 {
                            st.edit_mode = 0;
                            commit_edit_anchor(api, st);
                        } else {
                            st.edit_field += 1;
                        }
                        sync_status_bar(api, st);
                    }
                    TAB_WATCH => {
                        if st.sw_running == 0 {
                            st.sw_start_ms = now_ms;
                            st.sw_running = 1;
                        } else {
                            st.sw_accum_ms =
                                st.sw_accum_ms.wrapping_add(now_ms.wrapping_sub(st.sw_start_ms));
                            st.sw_running = 0;
                        }
                    }
                    TAB_TIMER => {
                        if st.tm_running == 0 {
                            if st.tm_rem_ms == 0 {
                                st.tm_rem_ms = st.tm_total_ms;
                            }
                            st.tm_done = 0;
                            st.tm_last_ms = now_ms;
                            st.tm_running = 1;
                        } else {
                            st.tm_running = 0;
                        }
                    }
                    _ => {
                        st.cal_year = st.cur_year;
                        st.cal_mon = st.cur_mon;
                        sync_status_bar(api, st);
                    }
                }
                return 1;
            }
            if k == key::KEY0 {
                if st.tab == TAB_WATCH {
                    let cur = if st.sw_running != 0 {
                        st.sw_accum_ms.wrapping_add(now_ms.wrapping_sub(st.sw_start_ms))
                    } else {
                        st.sw_accum_ms
                    };
                    st.sw_laps[2] = st.sw_laps[1];
                    st.sw_laps[1] = st.sw_laps[0];
                    st.sw_laps[0] = cur;
                    if st.sw_lap_cnt < 3 {
                        st.sw_lap_cnt += 1;
                    }
                    return 1;
                }
                if st.tab == TAB_CAL {
                    st.cal_year = st.cur_year;
                    st.cal_mon = st.cur_mon;
                    st.cal_day = st.cur_day;
                    sync_status_bar(api, st);
                    return 1;
                }
            }
            if k == key::F {
                if st.tab == TAB_WATCH {
                    st.sw_running = 0;
                    st.sw_accum_ms = 0;
                    st.sw_lap_cnt = 0;
                    return 1;
                }
                if st.tab == TAB_TIMER {
                    st.tm_running = 0;
                    st.tm_rem_ms = st.tm_total_ms;
                    st.tm_done = 0;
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
            st.hud_ms = 2600;
            let mut si = core::mem::MaybeUninit::<KrxSysInfo>::zeroed();
            if api.sys_info(unsafe { si.assume_init_mut() }) {
                st.has_vbat_rtc = u8::from(
                    (unsafe { si.assume_init_ref() }.flags & KRX_SYS_INFO_FLAG_HAS_SOFT_PWR) != 0,
                );
            }
            let now_ms = api.ticks_ms();
            if !sync_rtc_anchor(api, st, now_ms) {
                st.base_year = 2026;
                st.base_mon = 1;
                st.base_day = 1;
                st.base_ticks_ms = now_ms;
            }
            st.tm_total_ms = 60_000;
            st.tm_rem_ms = 60_000;
            st.dot_x = 49;
            st.dot_tx = 49;
            update_wall_clock(api, st, now_ms);
            st.cal_year = st.cur_year;
            st.cal_mon = st.cur_mon;
            st.cal_day = st.cur_day;
            sync_status_bar(api, st);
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
            match st.tab {
                TAB_CLOCK => call_block(api, 0, 0, st as *const State),
                TAB_WATCH => call_block(api, 1, 0, st as *const State),
                TAB_TIMER => call_block(api, 2, 0, st as *const State),
                _ => call_block(api, 3, 0, st as *const State),
            }
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
