//! Block 4: Animated Slide-Up Quick Controls Drawer (`#`/`F`) + `home.quick` Hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, div_rem_10,
    krx_entry, nth_packed_slice, prop,
};
use shared::*;

const ROW_LABELS: &[u8] =
    b"Flashlight\0Brightness\0Home Layout\0Key Beep\0Invert Display\0Home Settings\0Lock Keypad\0";

fn dim_backdrop(api: &KrxApiTable, max_y: i16) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return;
    }
    let pages = ((max_y.clamp(8, 64) + 7) >> 3) as usize;
    let mut p = 1usize;
    while p < pages {
        let row = unsafe { fb.add(p << 7) };
        let mut x = 0usize;
        while x < 128 {
            let mask = if (x & 1) == 0 { 0x55u8 } else { 0xAAu8 };
            unsafe {
                let ptr = row.add(x);
                *ptr &= mask;
            }
            x += 1;
        }
        p += 1;
    }
}

fn handle_action(api: &KrxApiTable, st: &mut State, dir: u32) -> u32 {
    let dec = dir == 2;
    match st.drawer_sel {
        0 => {
            let _ = api.prop_set(prop::FLASHLIGHT, 2);
        }
        1 => {
            let cur = api.prop_get(prop::BACKLIGHT_MAX).clamp(1, 10);
            let next = if dec {
                if cur <= 1 { 10 } else { cur - 1 }
            } else if cur >= 10 {
                1
            } else {
                cur + 1
            };
            let _ = api.pref_set(prop::BACKLIGHT_MAX, next);
        }
        2 => {
            st.active_view = if dec {
                if st.active_view == 0 {
                    VIEW_CARDS
                } else {
                    st.active_view - 1
                }
            } else if st.active_view >= VIEW_CARDS {
                VIEW_GRID
            } else {
                st.active_view + 1
            };
            st.cfg.view_mode = st.active_view;
            let _ = api.pref_set(prop::LAUNCHER_STYLE, st.active_view);
        }
        3 => {
            let cur = api.prop_get(prop::KEY_BEEP);
            let _ = api.pref_set(prop::KEY_BEEP, u8::from(cur == 0));
        }
        4 => {
            let cur = api.prop_get(prop::INVERT_PIXELS);
            let _ = api.pref_set(prop::INVERT_PIXELS, u8::from(cur == 0));
        }
        5 => return 2, // Open full-screen Home Settings
        6 => {
            st.drawer_open = 0;
            let _ = api.prop_set(prop::KEY_LOCKED, 1);
        }
        idx => {
            let hi = (idx - BASE_DRAWER_ITEMS) as usize;
            if hi < (st.quick_hook_cnt as usize) {
                st.drawer_open = 0;
                let _ = st.quick_hooks[hi].invoke(api);
            }
        }
    }
    0
}

fn render_drawer(api: &KrxApiTable, st: &State) {
    let y0 = (st.drawer_y_q4 >> 4).clamp(14, 64);
    if y0 >= 63 {
        return;
    }
    dim_backdrop(api, y0 + 2);

    let h = (64 - y0) as u8;
    api.fill_rect(3, y0, 122, h, COLOR_CLEAR);
    api.draw_rect(3, y0, 122, h, COLOR_FILL);
    api.clear_corners(3, y0, 122, h);
    api.fill_rect(54, y0 + 2, 20, 1, COLOR_FILL);

    // Battery telemetry header
    let pct = api.battery_pct();
    let mv = api.battery_mv();
    let mut hdr = [0u8; 22];
    let mut p = copy_bytes(&mut hdr, 0, b"Battery ");
    if pct >= 100 {
        p = copy_bytes(&mut hdr, p, b"100% ");
    } else {
        let (h1, r1) = div_rem_10(pct.min(99));
        if h1 > 0 {
            hdr[p] = b'0' + h1;
            p += 1;
        }
        hdr[p] = b'0' + r1;
        p += 1;
        p = copy_bytes(&mut hdr, p, b"% ");
    }
    let mut rem = 0u32;
    let v_int = api.udivmod_rem(mv as u32, 1000, &mut rem) as u8;
    let v_dec = api.udivmod(rem, 100) as u8;
    hdr[p] = b'0' + v_int.min(9);
    hdr[p + 1] = b'.';
    hdr[p + 2] = b'0' + v_dec.min(9);
    hdr[p + 3] = b'V';
    p += 4;
    api.draw_text(
        9,
        y0 + 9,
        subslice(&hdr, 0, p),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );
    api.draw_dotted_h(7, 120, y0 + 11, 2, COLOR_FILL);

    let list_y = y0 + 13;
    let pill_y = list_y + (st.drawer_pill_q4 >> 4).clamp(0, 30);
    if pill_y + 9 <= 64 {
        api.fill_rect(7, pill_y, 112, 9, COLOR_FILL);
        api.clear_corners(7, pill_y, 112, 9);
    }

    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let bl_lvl = api.prop_get(prop::BACKLIGHT_MAX).clamp(1, 10);
    let beep_on = api.prop_get(prop::KEY_BEEP) != 0;
    let inv_on = api.prop_get(prop::INVERT_PIXELS) != 0;
    let total = BASE_DRAWER_ITEMS + st.quick_hook_cnt;

    let mut row = 0u8;
    while row < 4 {
        let idx = st.drawer_top + row;
        if idx >= total {
            break;
        }
        let ry = list_y + (row as i16) * 10;
        if ry + 7 > 63 {
            break;
        }
        let col = if idx == st.drawer_sel {
            COLOR_CLEAR
        } else {
            COLOR_FILL
        };
        let lbl: &[u8] = if idx < BASE_DRAWER_ITEMS {
            nth_packed_slice(ROW_LABELS, idx)
        } else {
            cstr(&st.quick_hooks[(idx - BASE_DRAWER_ITEMS) as usize].label)
        };
        api.draw_text(11, ry + 7, lbl, FONT_TOMTHUMB, col, ALIGN_LEFT);

        let mut vbuf = [0u8; 6];
        let val: &[u8] = match idx {
            0 => {
                if torch_on {
                    b"On"
                } else {
                    b"Off"
                }
            }
            1 => {
                if bl_lvl >= 10 {
                    b"10/10"
                } else {
                    vbuf[0] = b'0' + bl_lvl;
                    vbuf[1] = b'/';
                    vbuf[2] = b'1';
                    vbuf[3] = b'0';
                    &vbuf[..4]
                }
            }
            2 => nth_packed_slice(VIEW_NAMES, st.active_view.min(2)),
            3 => {
                if beep_on {
                    b"On"
                } else {
                    b"Off"
                }
            }
            4 => {
                if inv_on {
                    b"On"
                } else {
                    b"Off"
                }
            }
            5 => b">",
            6 => b"Lock",
            _ => b">",
        };
        api.draw_text(116, ry + 7, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
        row += 1;
    }

    api.draw_scrollbar(121, list_y, 38, st.drawer_top as u16, total as u16, 4);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    if (cmd & 0xFF) == CMD_DRAWER_ACT {
        let st = unsafe { &mut *(param as *mut State) };
        handle_action(api, st, cmd >> 8)
    } else {
        let st = unsafe { &*(param as *const State) };
        render_drawer(api, st);
        0
    }
}

krx_entry!(block_entry);
