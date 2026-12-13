//! P1 v2 Block 2 (`PAGE_VIEW`): Full-Screen Viewer FX, Error Card & Floating Dithered HUD.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry,
};
use shared::*;

fn render_view(api: &KrxApiTable, st: &mut GalleryState) {
    let idx = (st.sel as usize).min(MAX_IMAGES - 1);
    let fbp = fb_ptr(api);
    if !fbp.is_null() {
        let fb = unsafe { &mut *(fbp as *mut [u8; 1024]) };
        if st.img_err != ERR_NONE {
            fill_bytes(fb, 0);
            let msg: &[u8] = if st.img_err == ERR_READ {
                b"File not found"
            } else if st.img_err == ERR_UNSUP {
                b"Unsupported format"
            } else {
                b"Corrupt image"
            };
            api.draw_text(64, 29, msg, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        } else {
            let sx = st.slide_x;
            if sx != 0 {
                let mut page = 0usize;
                while page < 8 {
                    let base = page << 7;
                    if sx > 0 {
                        let s = (sx as usize).min(128);
                        let mut x = 128usize;
                        while x > s {
                            x -= 1;
                            let v = byte_at(fb, base + x - s);
                            set_byte(fb, base + x, v);
                        }
                        fill_bytes(subslice_mut(fb, base, base + s), 0);
                    } else {
                        let s = ((-sx) as usize).min(128);
                        let mut x = 0usize;
                        while x + s < 128 {
                            let v = byte_at(fb, base + x + s);
                            set_byte(fb, base + x, v);
                            x += 1;
                        }
                        fill_bytes(subslice_mut(fb, base + x, base + 128), 0);
                    }
                    page += 1;
                }
            }
            if st.invert != 0 {
                let mut i = 0usize;
                while i < 1024 {
                    let v = byte_at(fb, i) ^ 0xFF;
                    set_byte(fb, i, v);
                    i += 1;
                }
            }
        }
    }

    // Smoothly sliding bottom HUD footer with 50% dithered top edge & native rounded key badge
    if st.hud_y < 11 && st.count > 0 {
        let by = 53 + st.hud_y;
        api.fill_rect(0, by, 128, 11, COLOR_CLEAR);
        dither_rect(api, 0, by, 128, 1, 8);
        let ty = by + 8;
        let nm: &[u8] = if st.from_intent != 0 {
            let plen = st.intent_len as usize;
            let mut start = 0usize;
            let mut k = 0usize;
            while k < plen {
                if byte_at(&st.path_buf, k) == b'/' {
                    start = k + 1;
                }
                k += 1;
            }
            subslice(&st.path_buf, start, plen)
        } else {
            let name = unsafe { st.names.get_unchecked(idx) };
            subslice(name, 0, cstr_len(name))
        };
        let mut p = if st.count > 1 {
            set_byte(&mut st.fmt_buf, 0, b'<');
            set_byte(&mut st.fmt_buf, 1, b' ');
            2
        } else {
            0
        };
        p = copy_bytes(&mut st.fmt_buf, p, subslice(nm, 0, nm.len().min(12)));
        api.draw_text(3, ty, subslice(&st.fmt_buf, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

        let mut r = push_u16_dec(&mut st.fmt_buf, 0, (st.sel + 1) as u16, 1);
        set_byte(&mut st.fmt_buf, r, b'/');
        r = push_u16_dec(&mut st.fmt_buf, r + 1, st.count as u16, 1);
        if st.count > 1 {
            r = copy_bytes(&mut st.fmt_buf, r, b" >");
        }
        api.draw_text(112, ty, subslice(&st.fmt_buf, 0, r), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        draw_key_badge_right(api, 125, by + 2, b"M", b"");
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut GalleryState) };
    if cmd == 200 {
        if st.anim_frames <= 1
            || st.anim_paused != 0
            || st.img_loaded != 1
            || st.anim_accum < st.anim_ms
        {
            return 0;
        }
        st.anim_accum -= st.anim_ms;
        let fbp = fb_ptr(api);
        if fbp.is_null() {
            return 0;
        }
        let idx = (st.sel as usize).min(MAX_IMAGES - 1);
        let plen = build_entry_path(st, idx);
        st.anim_cur = st.anim_cur.wrapping_add(1);
        let is_delta = if st.anim_cur >= st.anim_frames {
            st.anim_cur = 0;
            st.anim_off = 16;
            false
        } else {
            true
        };
        let fb = unsafe { &mut *(fbp as *mut [u8; 1024]) };
        let _ = read_anim_frame(api, st, plen, fb, is_delta);
        return 1;
    }
    render_view(api, st);
    1
}

krx_entry!(page_entry);
