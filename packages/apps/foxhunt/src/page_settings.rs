//! P1 v2 Block 4 (`page_settings`): Clean Scrollable Fox Hunt Settings Menu.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxWidget, Op, krx_entry, nth_packed_slice};
use shared::*;

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    if cmd == 1 {
        match st.set_sel {
            1 => api.show_sheet(MODAL_AUDIO, b"Audio Mode", AUDIO_NAMES, st.cfg.audio_mode & 3, true),
            2 => api.show_sheet(MODAL_TONE, b"Geiger Tone", TONE_NAMES, st.cfg.tone_mode & 3, true),
            3 => api.show_sheet(MODAL_SMOOTH, b"Smoothing", SMOOTH_NAMES, st.cfg.smooth_mode & 3, true),
            _ => return 0,
        }
        return 1;
    }
    let sy = st.cur_y;

    let mut info_raw = core::mem::MaybeUninit::<kern_sdk::KrxSysInfo>::uninit();
    let has_gnss = api.sys_info(unsafe { info_raw.assume_init_mut() })
        && (unsafe { info_raw.assume_init_ref().flags } & kern_sdk::KRX_SYS_INFO_FLAG_HAS_GNSS) != 0;

    const TITLES: &[u8] = b"\
Frequency\0Audio Mode\0Geiger Tone\0Smoothing\0RX Gain\0Silence Floor\0Show dBm\0Peak Decay\0Auto Radar\0Antenna\0Mount Angle\0Hunt Status\0RGB Gradient\0Wake Close\0Reset Hunt\0";

    let mut idx = 0u8;
    while idx < SETTINGS_ITEMS {
        let y = 10 + (idx as i16) * ROW_STEP_Y - sy;
        // Strictly stay below the OS status bar (y = 0..8) so scrolled rows never overlap it
        if y >= 9 && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            let val: &[u8] = match idx {
                0 => {
                    if is_sel {
                        flags |= if st.editing != 0 {
                            FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT
                        } else {
                            FLAG_CHEVRON
                        };
                    }
                    let mhz = udiv32(api, st.freq_hz, 1_000_000);
                    let khz = udiv32(api, st.freq_hz - mhz * 1_000_000, 1_000);
                    let p = push_u16_dec(&mut st.fmt_buf, 0, mhz as u16, 1);
                    set_byte(&mut st.fmt_buf, p, b'.');
                    let p = push_u16_dec(&mut st.fmt_buf, p + 1, khz as u16, 3);
                    subslice(&st.fmt_buf, 0, p)
                }
                1 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(AUDIO_NAMES, st.cfg.audio_mode & 3)
                }
                2 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(TONE_NAMES, st.cfg.tone_mode & 3)
                }
                3 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(SMOOTH_NAMES, st.cfg.smooth_mode & 3)
                }
                4 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(b"Auto\00dB\0-15dB\0-27dB\0-36dB\0-70dB\0", st.cfg.agc_lock.min(5))
                }
                5 => {
                    if is_sel && st.editing != 0 {
                        flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
                    }
                    let q = push_i16(&mut st.fmt_buf, 0, st.cfg.gate_dbm as i16);
                    let q = copy_bytes(&mut st.fmt_buf, q, b" dBm");
                    subslice(&st.fmt_buf, 0, q)
                }
                6 => {
                    flags |= FLAG_TOGGLE | if st.cfg.unit_dbm != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                7 => {
                    flags |= FLAG_TOGGLE | if st.cfg.peak_decay != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                8 => {
                    flags |= FLAG_TOGGLE | if st.cfg.auto_sweep != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                9 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(ANT_NAMES, st.cfg.ant_type.min(4))
                }
                10 => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    nth_packed_slice(MOUNT_NAMES, st.cfg.ant_offset_idx & 3)
                }
                11 => {
                    if has_gnss {
                        b"K10 Pro"
                    } else if st.polar_has_data != 0 {
                        let pk = st.polar_peak_sec as usize;
                        let opp = if pk >= 6 { pk - 6 } else { pk + 6 };
                        let pkv = unsafe { *st.polar.get_unchecked(pk) };
                        let opv = unsafe { *st.polar.get_unchecked(opp) };
                        let q = copy_bytes(&mut st.fmt_buf, 0, b"F/B ");
                        let q = push_i16(&mut st.fmt_buf, q, (pkv - opv).max(0));
                        let q = copy_bytes(&mut st.fmt_buf, q, b"dB");
                        subslice(&st.fmt_buf, 0, q)
                    } else if st.beacon_on_s > 0 || st.beacon_off_s > 0 {
                        let q = push_u16_dec(&mut st.fmt_buf, 0, st.beacon_on_s, 1);
                        let q = copy_bytes(&mut st.fmt_buf, q, b"s/");
                        let q = push_u16_dec(&mut st.fmt_buf, q, st.beacon_off_s, 1);
                        let q = copy_bytes(&mut st.fmt_buf, q, b"s");
                        subslice(&st.fmt_buf, 0, q)
                    } else if st.log_seq > 0 {
                        let bytes = 16u16.saturating_add(st.log_seq.saturating_mul(32));
                        let q = push_u16_dec(&mut st.fmt_buf, 0, bytes, 1);
                        let q = copy_bytes(&mut st.fmt_buf, q, b" B");
                        subslice(&st.fmt_buf, 0, q)
                    } else {
                        b"No GPS"
                    }
                }
                12 => {
                    flags |= FLAG_TOGGLE | if st.cfg.rgb_grad != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                13 => {
                    flags |= FLAG_TOGGLE | if st.cfg.wake_close != 0 { FLAG_TOGGLE_ON } else { 0 };
                    b""
                }
                _ => {
                    if is_sel { flags |= FLAG_CHEVRON; }
                    b""
                }
            };

            let lbl = nth_packed_slice(TITLES, idx);
            let w = KrxWidget {
                p0: lbl.as_ptr(),
                p1: val.as_ptr(),
                x: 2,
                y,
                len0: lbl.len() as u16,
                len1: val.len() as u16,
                extra: 1,
                w: 120,
                h: 13,
                a: flags,
                b: 0,
                _pad: [0; 2],
            };
            let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const w as usize, 0);
        }
        idx += 1;
    }

    let total_px = (SETTINGS_ITEMS as i16 * ROW_STEP_Y) as u16;
    api.draw_scrollbar(124, 10, 52, sy.max(0) as u16, total_px, 52);
    0
}

krx_entry!(page_entry);
