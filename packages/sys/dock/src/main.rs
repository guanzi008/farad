//! `dock.mod` — modular RigWire v2 live-dock provider (`0 B` firmware Flash when unloaded).
//!
//! Registers `abi::hook::WIRE_STREAM` and `abi::hook::WIRE_CONTROL` on the `ServiceRegistry`
//! (pure synchronous provider, wake mask = `0`, **0% idle CPU**).
//! Implements wire-compatible `FACET_UI_SURFACE` 128×64 delta-strip framebuffer streaming.
#![no_std]
#![no_main]

use kern_sdk::{
    KRX_OP_EXIT, KRX_OP_START, KrxApiTable, KrxWireHookArgs, Op, Status, hook, krx_entry, sub,
    types::SVC_OP_PROBE,
};

const DOMAIN_UI: u8 = 0x02;
const FACET_UI_SURFACE: u16 = 0x0001;
const FB_BYTES: usize = 1024;
const STRIP_LEN: usize = 64;
const STRIPS: usize = 16;

#[inline(never)]
fn copy_bytes(dst: *mut u8, src: *const u8, len: usize) {
    let mut i = 0;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
}

#[inline(never)]
fn crc16(api: &KrxApiTable, data: &[u8]) -> u16 {
    api.call_op(
        Op::SysQuery,
        sub::sys_query::CRC16 as usize,
        data.as_ptr() as usize,
        data.len(),
    ) as u16
}

#[inline(never)]
fn stream_surface(api: &KrxApiTable, args: &mut KrxWireHookArgs) -> u32 {
    if args.inp_len < 6 || args.out_cap < 10 || args.out_ptr.is_null() {
        return Status::BadLength.to_raw() as u32;
    }
    let fb_ptr = api.framebuffer_ptr();
    if fb_ptr.is_null() {
        return Status::IoError.to_raw() as u32;
    }
    let flat = unsafe { core::slice::from_raw_parts(fb_ptr, FB_BYTES) };
    let inp = unsafe { core::slice::from_raw_parts(args.inp_ptr, args.inp_len as usize) };
    let out = unsafe { core::slice::from_raw_parts_mut(args.out_ptr, args.out_cap as usize) };
    let offset = u32::from_le_bytes([inp[0], inp[1], inp[2], inp[3]]);
    let length = u16::from_le_bytes([inp[4], inp[5]]);

    if (offset & 0x8000_0000) != 0 {
        let prev = &inp[6..];
        let ob = 0x8000_0000u32.to_le_bytes();
        out[0..4].copy_from_slice(&ob);
        let mut pos = 8usize;
        let mut dirty_mask = 0u16;
        let mut sent_mask = 0u16;
        let limit = (args.out_cap as usize).saturating_sub(12);
        let mut s = 0usize;
        while s < STRIPS {
            let strip = &flat[s * STRIP_LEN..(s + 1) * STRIP_LEN];
            let c = crc16(api, strip);
            let p_off = s * 2;
            let same = prev.len() >= p_off + 2
                && u16::from_le_bytes([prev[p_off], prev[p_off + 1]]) == c;
            if !same {
                dirty_mask |= 1u16 << s;
                if pos + STRIP_LEN + 1 <= limit {
                    out[pos] = STRIP_LEN as u8;
                    copy_bytes(unsafe { out.as_mut_ptr().add(pos + 1) }, strip.as_ptr(), STRIP_LEN);
                    pos += STRIP_LEN + 1;
                    sent_mask |= 1u16 << s;
                }
            }
            s += 1;
        }
        let dm = dirty_mask.to_le_bytes();
        let sm = sent_mask.to_le_bytes();
        out[4] = dm[0];
        out[5] = dm[1];
        out[6] = sm[0];
        out[7] = sm[1];
        args.out_len = pos as u16;
        return Status::Ok.to_raw() as u32;
    }

    let off = (offset as usize).min(FB_BYTES);
    let max_copy = (args.out_cap as usize).saturating_sub(6).min(248);
    let len = (length as usize).min(max_copy).min(FB_BYTES - off);
    let ob = (off as u32).to_le_bytes();
    let lb = (len as u16).to_le_bytes();
    out[0..4].copy_from_slice(&ob);
    out[4..6].copy_from_slice(&lb);
    copy_bytes(unsafe { out.as_mut_ptr().add(6) }, unsafe { flat.as_ptr().add(off) }, len);
    args.out_len = (6 + len) as u16;
    Status::Ok.to_raw() as u32
}

unsafe extern "C" fn on_wire_hook(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    if op == SVC_OP_PROBE {
        return 1;
    }
    if param.is_null() {
        return Status::BadPtr.to_raw() as u32;
    }
    let api = unsafe { &*api };
    let args = unsafe { &mut *(param as *mut KrxWireHookArgs) };
    if args.domain == DOMAIN_UI && args.facet == FACET_UI_SURFACE {
        return stream_surface(api, args);
    }
    Status::Unsupported.to_raw() as u32
}

fn entry(op: u32, api: &KrxApiTable, _arg: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, 0, 0);
            let ok1 = api.register_hook(hook::WIRE_STREAM, 1, on_wire_hook);
            let ok2 = api.register_hook(hook::WIRE_CONTROL, 1, on_wire_hook);
            u32::from(!(ok1 && ok2))
        }
        KRX_OP_EXIT => {
            let _ = api.release_hook(hook::WIRE_STREAM);
            let _ = api.release_hook(hook::WIRE_CONTROL);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
