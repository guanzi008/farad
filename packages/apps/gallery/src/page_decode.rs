//! P1 v2 Block 4 (`PAGE_DECODE`): Multi-Format Image & `ANIM` (Raw / PackBits / XOR-Delta) Decoder.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

fn load_and_decode(api: &KrxApiTable, st: &mut GalleryState, idx: usize, for_thumb: bool) -> u32 {
    if idx >= st.count as usize {
        return 0;
    }
    let plen = build_entry_path(st, idx);
    let fbp = fb_ptr(api);
    if fbp.is_null() {
        return 0;
    }
    let fmt = if !for_thumb && st.from_intent != 0 {
        st.intent_fmt
    } else {
        unsafe { *st.fmts.get_unchecked(idx) }
    };
    let fb = unsafe { &mut *(fbp as *mut [u8; 1024]) };
    let err = if fmt == FMT_ANIM {
        let mut hdr = [0u8; 16];
        let path = subslice(&st.path_buf, 0, plen);
        if api.read_file_at(path, 0, &mut hdr) < 16
            || rd_u32_le(&hdr, 0) != u32::from_le_bytes(*b"ANIM")
        {
            ERR_UNSUP
        } else {
            let fc_fm = rd_u32_le(&hdr, 6);
            st.anim_codec = byte_at(&hdr, 5);
            st.anim_off = 16;
            if !for_thumb {
                st.anim_frames = ((fc_fm & 0xFFFF) as u16).max(1);
                st.anim_ms = ((fc_fm >> 16) as u16).clamp(30, 1000);
                st.anim_cur = 0;
                st.anim_accum = 0;
                st.anim_paused = 0;
            }
            read_anim_frame(api, st, plen, fb, false)
        }
    } else {
        if !for_thumb {
            st.anim_frames = 0;
        }
        let n = api.read_file(subslice(&st.path_buf, 0, plen), &mut st.io_buf);
        if n <= 0 {
            ERR_READ
        } else {
            decode_to_fb(&st.io_buf, (n as usize).min(st.io_buf.len()), fmt, fb)
        }
    };

    if for_thumb {
        if err == ERR_NONE {
            let dst = unsafe { st.thumbs.get_unchecked_mut(idx) };
            downscale_fb_to_thumb(fb, dst);
            unsafe { *st.thumb_ready.get_unchecked_mut(idx) = 1 };
        } else {
            unsafe { *st.thumb_ready.get_unchecked_mut(idx) = 2 };
        }
    } else {
        st.img_err = err;
        st.img_loaded = if err == ERR_NONE { 1 } else { 2 };
    }
    1
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut GalleryState) };
    if cmd == 0 {
        let idx = (st.sel as usize).min(MAX_IMAGES - 1);
        load_and_decode(api, st, idx, false)
    } else {
        load_and_decode(api, st, (cmd - 1) as usize, true)
    }
}

krx_entry!(page_entry);
