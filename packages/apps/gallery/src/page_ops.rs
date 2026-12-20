//! P1 v2 Block 3 (`PAGE_OPS`): Native PackBits RLE Capture, Boot Splash Writer, Pick & Delete.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_FILL, KrxApiTable, KrxDirEntry, Op, krx_entry, sub};
use shared::*;

/// Encode a 1024 B ST7565 framebuffer into Farad native headerless PackBits RLE.
/// Directly readable by BOTH Gallery AND Farad's <10ms boot splash engine!
#[inline(never)]
fn encode_packbits_rle(fb: &[u8], out: &mut [u8]) -> usize {
    let mut si = 0usize;
    let mut di = 0usize;
    while si < 1024 && di + 2 < out.len() {
        let b0 = byte_at(fb, si);
        let mut run = 1usize;
        while si + run < 1024 && run < 128 && byte_at(fb, si + run) == b0 {
            run += 1;
        }
        if run >= 3 {
            set_byte(out, di, (257usize - run) as u8);
            set_byte(out, di + 1, b0);
            di += 2;
            si += run;
        } else {
            let start = si;
            let mut lit = 0usize;
            while si < 1024 && lit < 128 {
                if si + 2 < 1024
                    && byte_at(fb, si) == byte_at(fb, si + 1)
                    && byte_at(fb, si) == byte_at(fb, si + 2)
                {
                    break;
                }
                si += 1;
                lit += 1;
            }
            if di + 1 + lit >= out.len() {
                break;
            }
            set_byte(out, di, (lit - 1) as u8);
            di += 1;
            let mut k = 0usize;
            while k < lit {
                set_byte(out, di, byte_at(fb, start + k));
                di += 1;
                k += 1;
            }
        }
    }
    di
}

#[inline(never)]
fn inv_fb(fb: &mut [u8]) {
    let mut i = 0usize;
    while i < 1024 {
        let v = byte_at(fb, i) ^ 0xFF;
        set_byte(fb, i, v);
        i += 1;
    }
}

fn capture_screenshot(api: &KrxApiTable, st: &mut GalleryState) {
    let fbp = fb_ptr(api);
    if fbp.is_null() {
        api.show_toast(b"Capture failed", 900);
        return;
    }
    let fb = unsafe { core::slice::from_raw_parts_mut(fbp, 1024) };
    // 1. Encode the clean live screen BEFORE any shutter animation touches VRAM!
    let out_len = encode_packbits_rle(fb, &mut st.io_buf);

    // 2. Crisp system-wide camera shutter flash animation (0 B resident Flash!)
    api.play_beep(2);
    inv_fb(fb);
    api.commit();
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_MS as usize, 45, 0);

    inv_fb(fb);
    api.draw_rect(0, 0, 128, 64, COLOR_FILL);
    api.draw_rect(1, 1, 126, 62, COLOR_FILL);
    api.commit();
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_MS as usize, 55, 0);

    // 3. Save to /user/media/shot_NN.rle (Farad native PackBits RLE)
    let mut existing = 0u16;
    let mut ent = core::mem::MaybeUninit::<KrxDirEntry>::uninit();
    let ent_ref = unsafe { ent.assume_init_mut() };
    let mut off = 0u32;
    while api.list_dir_page(b"/user/media", off, core::slice::from_mut(ent_ref)) > 0 {
        off += 1;
        existing = if existing >= 99 { 0 } else { existing + 1 };
    }
    let mut p = copy_bytes(&mut st.path_buf, 0, b"/user/media/shot_");
    p = push_u16_dec(&mut st.path_buf, p, existing, 2);
    p = copy_bytes(&mut st.path_buf, p, b".rle");

    let ok = api.write_file(subslice(&st.path_buf, 0, p), subslice(&st.io_buf, 0, out_len));
    if ok {
        api.show_toast(b"Screenshot saved", 1000);
    } else {
        api.show_toast(b"Storage full!", 1000);
    }
}

/// Save current framebuffer as `/user/splash/gallery.rle` (or link animated path directly)
/// AND activate it in `/pref/display.cfg`.
fn set_boot_splash(api: &KrxApiTable, st: &mut GalleryState) {
    let sp_len = if st.anim_frames > 0 {
        let idx = (st.sel as usize).min(MAX_IMAGES - 1);
        build_entry_path(st, idx).min(31)
    } else {
        let fbp = fb_ptr(api);
        if fbp.is_null() {
            api.show_toast(b"Splash failed", 1000);
            return;
        }
        let fb_slice = unsafe { core::slice::from_raw_parts(fbp, 1024) };
        let out_len = encode_packbits_rle(fb_slice, &mut st.io_buf);
        let spath = b"/user/splash/gallery.rle";
        if !api.write_file(spath, subslice(&st.io_buf, 0, out_len)) {
            api.show_toast(b"Splash write failed", 1100);
            return;
        }
        copy_bytes(&mut st.path_buf, 0, spath)
    };
    // Activate in /pref/display.cfg (64 B: byte 7 = boot_splash_mode=1, bytes 16..48 = path, 60..64 = CRC32)
    let cfg = subslice_mut(&mut st.io_buf, 0, 64);
    if api.read_file(b"/pref/display.cfg", cfg) >= 64 {
        set_byte(cfg, 7, 1);
        fill_bytes(subslice_mut(cfg, 16, 48), 0);
        let _ = copy_bytes(cfg, 16, subslice(&st.path_buf, 0, sp_len));
        let cb = api.crc32(subslice(cfg, 0, 60)).to_le_bytes();
        let _ = copy_bytes(cfg, 60, &cb);
        if api.write_file(b"/pref/display.cfg", cfg) {
            let _ = api.reload_config();
        }
    }
    api.show_toast(b"Boot splash active!", 1100);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut GalleryState) };
    match cmd as u8 {
        CMD_OPS_CAPTURE => capture_screenshot(api, st),
        CMD_OPS_SHEET => {
            st.img_loaded = 0;
            api.show_sheet(
                MODAL_ACTIONS,
                b"Image Options",
                b"Set Boot Splash\0Invert Colors\0Delete Image\0",
                0,
                false,
            );
        }
        CMD_OPS_SPLASH => set_boot_splash(api, st),
        CMD_OPS_DO_DEL => {
            let mask = if st.sel_mask != 0 {
                st.sel_mask
            } else if st.count > 0 {
                1u8 << (st.sel & 7)
            } else {
                0
            };
            if mask != 0 {
                let mut removed = 0u16;
                let mut i = 0usize;
                while i < (st.count as usize).min(MAX_IMAGES) {
                    if (mask & (1u8 << i)) != 0 {
                        let plen = build_entry_path(st, i);
                        if api.remove_file(subslice(&st.path_buf, 0, plen)) {
                            removed += 1;
                        }
                    }
                    i += 1;
                }
                let p = copy_bytes(&mut st.fmt_buf, 0, b"Deleted ");
                let p = push_u16_dec(&mut st.fmt_buf, p, removed, 1);
                api.show_toast(subslice(&st.fmt_buf, 0, p), 900);
            }
        }
        _ => {}
    }
    1
}

krx_entry!(page_entry);
