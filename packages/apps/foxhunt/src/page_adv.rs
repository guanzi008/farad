//! P1 v2 Block 7 (`page_adv`): RigWire App-Layer (`FOXW`) Control/Telemetry,
//! Beacon ON/OFF Duty-Cycle Detector & Multi-Fox Channel Hopping (`MOE..MO5`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, prop, sub};
use shared::*;

/// Apply K10 Pro RGB proximity color gradient (only when `rgb_grad` setting is enabled and HW has RGB BL).
fn tick_backlight(api: &KrxApiTable, st: &mut State) {
    if st.cfg.wake_close != 0 && st.cur_dbm >= -74 && (st.rx_fresh_cnt & 15) == 0 {
        let _ = api.prop_set(prop::BL_WAKE, 1);
    }
    if st.cfg.rgb_grad == 0 || st.has_rgb_bl == 0 {
        return;
    }
    // 6-step thermal gradient from Far (Cool Blue) -> Mid (Emerald/Amber) -> Target (Hot Red)
    const RGB: [(u8, u8, u8); 6] = [
        (0, 1, 7),
        (0, 5, 6),
        (0, 7, 2),
        (7, 5, 0),
        (7, 2, 0),
        (7, 0, 0),
    ];
    let step = ((st.bar_tgt.clamp(0, 999) as u32 * 6) >> 10).min(5) as u8;
    if step != st.last_rgb_step {
        st.last_rgb_step = step;
        let (r, g, b) = unsafe { *RGB.get_unchecked(step as usize) };
        let _ = api.prop_set(prop::BACKLIGHT_COLOR, 7);
        let _ = api.prop_set(prop::BACKLIGHT_R, r);
        let _ = api.prop_set(prop::BACKLIGHT_G, g);
        let _ = api.prop_set(prop::BACKLIGHT_B, b);
    }
}

fn restore_backlight(api: &KrxApiTable, st: &mut State) {
    if st.has_rgb_bl != 0 && st.last_rgb_step != 0xFF {
        let _ = api.prop_set(prop::BACKLIGHT_COLOR, st.orig_bl_color);
        let _ = api.prop_set(prop::BACKLIGHT_R, st.orig_bl_r);
        let _ = api.prop_set(prop::BACKLIGHT_G, st.orig_bl_g);
        let _ = api.prop_set(prop::BACKLIGHT_B, st.orig_bl_b);
        st.last_rgb_step = 0xFF;
    }
}

/// Update repeating-fox ON/OFF duty-cycle timer (call every 25 ms tick).
/// Fires a crisp decoupled `DAC1` wake-up ping the instant a silent fox keys back up!
fn tick_duty_cycle(api: &KrxApiTable, st: &mut State) {
    tick_backlight(api, st);
    let now_on = u8::from((st.cur_dbm as i32) >= (st.cfg.gate_dbm as i32));
    st.beacon_ms_acc = st.beacon_ms_acc.saturating_add(25);
    if now_on != st.beacon_on {
        if st.beacon_on != 0 {
            st.beacon_on_s = st.beacon_cur_s;
        } else {
            st.beacon_off_s = st.beacon_cur_s;
            // Eyes-free "Fox Keyed!" attention ping after >= 2 s of silence
            if st.beacon_off_s >= 2 && st.cfg.audio_mode == 0 {
                let a0 = (kern_sdk::sub::aud::DAC_TONE as usize) | (1320usize << 8);
                let _ = api.call_op(Op::Aud, a0, 24, 0);
                st.tone_wait_ticks = 1;
            }
        }
        st.beacon_on = now_on;
        st.beacon_cur_s = 0;
        st.beacon_ms_acc = 0;
    } else if st.beacon_ms_acc >= 1000 {
        st.beacon_ms_acc -= 1000;
        st.beacon_cur_s = st.beacon_cur_s.saturating_add(1);
    }
}

/// Hop to the next fox preset frequency (`MOE` → `MOI` → `MOS` → `MOH` → `MO5`) with live toast.
fn hop_next_fox(api: &KrxApiTable, st: &mut State) {
    const NAMES: &[u8] =
        b"MOE 144.800\0MOI 145.500\0MOS 145.800\0MOH 433.500\0MO5 446.006\0";
    let next = if st.fox_idx >= 4 { 0 } else { st.fox_idx + 1 };
    st.fox_idx = next;
    let hz = unsafe { *FOX_PRESET_FREQS.get_unchecked(next as usize) };
    let _ = api.call_op(Op::RfTune, hz as usize, 0, 12_500);
    st.freq_hz = hz;
    st.beacon_cur_s = 0;
    st.beacon_ms_acc = 0;
    api.show_toast(kern_sdk::nth_packed_slice(NAMES, next), 900);
}

/// Fill a compact 16-byte `FOXW` RigWire telemetry frame from live state.
fn fill_telemetry(st: &State, out: &mut HuntWireFrame) {
    let sat = u8::from(st.cur_dbm >= -62);
    out.fourcc = WIRE_FOURCC;
    out.ver = WIRE_VER;
    out.cmd = WIRE_CMD_TELEMETRY;
    out.dbm_x2 = st.cur_dbm << 1;
    out.freq_hz = st.freq_hz;
    out.heading_deg = st.heading_deg;
    out.snr = st.snr;
    out.flags = (st.carrier & 1) | ((st.beacon_on & 1) << 1) | (sat << 2);
}

/// Handle an incoming 16-byte `FOXW` RigWire control frame and populate live reply telemetry.
fn handle_wire_frame(api: &KrxApiTable, st: &mut State, f: &mut HuntWireFrame) -> u32 {
    if f.fourcc != WIRE_FOURCC || f.ver != WIRE_VER {
        return 0;
    }
    match f.cmd {
        WIRE_CMD_TELEMETRY => {}
        WIRE_CMD_SET_FREQ => {
            if (18_000_000..=1_300_000_000).contains(&f.freq_hz) {
                let _ = api.call_op(Op::RfTune, f.freq_hz as usize, 0, 12_500);
                st.freq_hz = f.freq_hz;
            }
        }
        WIRE_CMD_SET_GAIN => {
            st.cfg.agc_lock = (f.flags & 0x07).min(5);
            let _ = api.prop_set(prop::RF_AGC, u8::from(st.cfg.agc_lock == 0));
        }
        WIRE_CMD_SET_HEADING => {
            let mut d = f.heading_deg;
            while d >= 360 {
                d -= 360;
            }
            st.heading_deg = d;
        }
        WIRE_CMD_HOP_NEXT => hop_next_fox(api, st),
        WIRE_CMD_RESET => {
            st.peak_dbm = st.cur_dbm;
            st.min_dbm = st.cur_dbm;
            st.hist_n = 0;
            st.beacon_on_s = 0;
            st.beacon_off_s = 0;
            st.beacon_cur_s = 0;
        }
        _ => return 0,
    }
    let _ = sub::rf_tune::PROFILE;
    fill_telemetry(st, f);
    1
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    // `arg` points to `State` for duty/hop commands, or `(State, HuntWireFrame)` for wire ops.
    match cmd {
        ADV_TICK_DUTY => {
            let st = unsafe { &mut *(arg as *mut State) };
            tick_duty_cycle(api, st);
            1
        }
        ADV_HOP_NEXT => {
            let st = unsafe { &mut *(arg as *mut State) };
            hop_next_fox(api, st);
            1
        }
        ADV_WIRE_FRAME => {
            let pair = arg as *const usize;
            let st = unsafe { &mut *(*pair as *mut State) };
            let frame = unsafe { &mut *(*pair.add(1) as *mut HuntWireFrame) };
            handle_wire_frame(api, st, frame)
        }
        ADV_FILL_TELEMETRY => {
            let pair = arg as *const usize;
            let st = unsafe { &*(*pair as *const State) };
            let frame = unsafe { &mut *(*pair.add(1) as *mut HuntWireFrame) };
            fill_telemetry(st, frame);
            1
        }
        ADV_RESTORE_BL => {
            let st = unsafe { &mut *(arg as *mut State) };
            restore_backlight(api, st);
            1
        }
        ADV_INIT_BL => {
            let st = unsafe { &mut *(arg as *mut State) };
            st.orig_bl_color = api.prop_get(prop::BACKLIGHT_COLOR) as u8;
            st.orig_bl_r = api.prop_get(prop::BACKLIGHT_R) as u8;
            st.orig_bl_g = api.prop_get(prop::BACKLIGHT_G) as u8;
            st.orig_bl_b = api.prop_get(prop::BACKLIGHT_B) as u8;
            st.last_rgb_step = 0xFF;
            let mut info_raw = core::mem::MaybeUninit::<kern_sdk::KrxSysInfo>::uninit();
            st.has_rgb_bl = u8::from(
                api.sys_info(unsafe { info_raw.assume_init_mut() })
                    && (unsafe { info_raw.assume_init_ref().flags }
                        & kern_sdk::KRX_SYS_INFO_FLAG_HAS_RGB_BL)
                        != 0,
            );
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
