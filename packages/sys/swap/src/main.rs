//! `swap.dmn` — modular zero-wear two-tier swap & hibernation service (`0 B` firmware Flash).
//!
//! Publishes [`SVC_SWAP`] on the `ServiceRegistry` (pure synchronous provider, wake mask = `0`,
//! **0% idle CPU**). When installed, both `BgManager` daemon suspend/restore and KRX apps calling
//! `api.swap_put` / `api.swap_get` get instant Tier-1 RAM caching + CRC-32 deduplicated Tier-2
//! `/sys/swap/aXX.swp` persistence automatically. When absent, both degrade cleanly to a no-op.
#![no_std]
#![no_main]

use kern_sdk::types::{
    KrxSwapReq, SVC_SWAP, SWAP_OP_CLEAR, SWAP_OP_GET, SWAP_OP_PUT, SWAP_OP_STATS,
};
use kern_sdk::util::subslice;
use kern_sdk::{KRX_OP_EXIT, KRX_OP_START, KrxApiTable, Op, krx_entry, sub};

const MAX_SLOTS: usize = 4;
const PAY_CAP: usize = 48;
const HDR_LEN: usize = 8;
const BUCKETS: usize = 16;

/// Compact `8 B` header + `48 B` payload (`56 B` slot, `224 B` total Tier-1 RAM).
#[repr(C)]
#[derive(Clone, Copy)]
struct Slot {
    key: u16,
    orig_len: u16,
    pay_len: u16,
    stamp: u16,
    data: [u8; PAY_CAP],
}

#[repr(C)]
struct State {
    live_mask: u16,
    clock: u16,
    tier2_writes: u16,
    _pad: u16,
    dedup_valid: u16,
    _pad2: u16,
    dedup_crc: [u32; BUCKETS],
    slots: [Slot; MAX_SLOTS],
    /// Single scratch frame reused for Tier-2 reads/writes (keeps stack usage tiny).
    io: [u8; HDR_LEN + 480],
    path: [u8; 17],
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(always)]
const fn bucket(key: u16) -> usize {
    (((key & 0x80) >> 4) | (key & 7)) as usize
}

#[inline(never)]
fn make_path(p: &mut [u8; 17], key: u16) -> &[u8] {
    let base = b"/sys/swap/a00.swp";
    let mut i = 0;
    while i < 17 {
        p[i] = base[i];
        i += 1;
    }
    let hi = ((key >> 4) & 0x0F) as u8;
    let lo = (key & 0x0F) as u8;
    p[11] = hi + if hi < 10 { b'0' } else { b'a' - 10 };
    p[12] = lo + if lo < 10 { b'0' } else { b'a' - 10 };
    p
}

#[inline(never)]
fn copy_bytes(dst: *mut u8, src: *const u8, len: usize) {
    let mut i = 0;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
}

#[inline(never)]
fn find_slot(s: &State, key: u16) -> Option<usize> {
    let mut i = 0;
    while i < MAX_SLOTS {
        if s.slots[i].stamp != 0 && s.slots[i].key == key {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline(never)]
fn write_tier2(api: &KrxApiTable, s: &mut State, key: u16, total: usize) -> bool {
    let b = bucket(key);
    let bit = 1u16 << b;
    let crc = api.crc32(subslice(&s.io, 0, total));
    if (s.dedup_valid & bit) == 0 || s.dedup_crc[b] != crc {
        let path = make_path(&mut s.path, key);
        if !api.write_file(path, subslice(&s.io, 0, total)) {
            return false;
        }
        s.dedup_valid |= bit;
        s.dedup_crc[b] = crc;
        s.tier2_writes = s.tier2_writes.wrapping_add(1);
    }
    s.live_mask |= bit;
    true
}

#[inline(never)]
fn pack_hdr(dst: &mut [u8], key: u16, orig_len: u16, pay_len: u16, crc16_hi: u16) {
    dst[0] = key as u8;
    dst[1] = (key >> 8) as u8;
    dst[2] = orig_len as u8;
    dst[3] = (orig_len >> 8) as u8;
    dst[4] = pay_len as u8;
    dst[5] = (pay_len >> 8) as u8;
    dst[6] = crc16_hi as u8;
    dst[7] = (crc16_hi >> 8) as u8;
}

#[inline(never)]
fn checksum16(data: &[u8]) -> u16 {
    let mut sum = 0x1D0Fu16;
    let mut i = 0;
    while i < data.len() {
        sum = sum.rotate_left(1) ^ (data[i] as u16);
        i += 1;
    }
    sum
}

#[inline(never)]
fn op_put(api: &KrxApiTable, req: &KrxSwapReq) -> u32 {
    let orig = req.len as usize;
    if orig == 0 || orig > 480 || req.ptr == 0 {
        return 1;
    }
    let s = st();
    let key = req.key & 0xFF;
    let src = unsafe { core::slice::from_raw_parts(req.ptr as *const u8, orig) };
    let mut trimmed = orig;
    while trimmed > 0 && src[trimmed - 1] == 0 {
        trimmed -= 1;
    }

    if trimmed <= PAY_CAP {
        let idx = if let Some(i) = find_slot(s, key) {
            i
        } else if let Some(i) = (0..MAX_SLOTS).find(|&i| s.slots[i].stamp == 0) {
            i
        } else {
            let mut lru = 0usize;
            let mut i = 1;
            while i < MAX_SLOTS {
                if s.slots[i].stamp < s.slots[lru].stamp {
                    lru = i;
                }
                i += 1;
            }
            // Spill LRU victim to deduplicated Tier-2 `/sys/swap/aXX.swp` before reusing slot.
            let vkey = s.slots[lru].key;
            let vorig = s.slots[lru].orig_len;
            let vlen = s.slots[lru].pay_len as usize;
            let vchk = checksum16(subslice(&s.slots[lru].data, 0, vlen));
            pack_hdr(&mut s.io, vkey, vorig, vlen as u16, vchk);
            copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, s.slots[lru].data.as_ptr(), vlen);
            let _ = write_tier2(api, s, vkey, HDR_LEN + vlen);
            lru
        };
        s.clock = s.clock.wrapping_add(1).max(1);
        let slot = &mut s.slots[idx];
        slot.key = key;
        slot.orig_len = orig as u16;
        slot.pay_len = trimmed as u16;
        slot.stamp = s.clock;
        copy_bytes(slot.data.as_mut_ptr(), src.as_ptr(), trimmed);
        s.live_mask &= !(1u16 << bucket(key));
        return 0;
    }

    // Clear any stale Tier-1 entry for this key and spill directly to Tier-2.
    if let Some(i) = find_slot(s, key) {
        s.slots[i].stamp = 0;
    }
    let chk = checksum16(subslice(src, 0, trimmed));
    pack_hdr(&mut s.io, key, orig as u16, trimmed as u16, chk);
    copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, src.as_ptr(), trimmed);
    u32::from(!write_tier2(api, s, key, HDR_LEN + trimmed))
}

#[inline(never)]
fn op_get(api: &KrxApiTable, req: &KrxSwapReq) -> u32 {
    let dst_cap = req.len as usize;
    if dst_cap == 0 || req.ptr == 0 {
        return 0;
    }
    let s = st();
    let key = req.key & 0xFF;
    let dst = unsafe { core::slice::from_raw_parts_mut(req.ptr as *mut u8, dst_cap) };

    if let Some(idx) = find_slot(s, key) {
        let orig = s.slots[idx].orig_len as usize;
        let plen = s.slots[idx].pay_len as usize;
        if orig > dst_cap || plen > PAY_CAP {
            return 0;
        }
        copy_bytes(dst.as_mut_ptr(), s.slots[idx].data.as_ptr(), plen);
        let mut i = plen;
        while i < orig {
            dst[i] = 0;
            i += 1;
        }
        s.slots[idx].stamp = 0;
        return orig as u32;
    }

    let bit = 1u16 << bucket(key);
    if (s.live_mask & bit) == 0 {
        return 0;
    }
    let path = make_path(&mut s.path, key);
    let n = api.read_file(path, &mut s.io);
    if n < HDR_LEN {
        return 0;
    }
    let rkey = u16::from_le_bytes([s.io[0], s.io[1]]);
    let orig = u16::from_le_bytes([s.io[2], s.io[3]]) as usize;
    let plen = u16::from_le_bytes([s.io[4], s.io[5]]) as usize;
    let chk = u16::from_le_bytes([s.io[6], s.io[7]]);
    if rkey != key || orig > dst_cap || HDR_LEN + plen > n || plen > orig {
        return 0;
    }
    if checksum16(subslice(&s.io, HDR_LEN, HDR_LEN + plen)) != chk {
        return 0;
    }
    copy_bytes(dst.as_mut_ptr(), unsafe { s.io.as_ptr().add(HDR_LEN) }, plen);
    let mut i = plen;
    while i < orig {
        dst[i] = 0;
        i += 1;
    }
    // Zero-write restore: keep `/sys/swap/aXX.swp` intact for CRC-32 dedup, clear live bit only.
    s.live_mask &= !bit;
    orig as u32
}

unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    match op {
        SWAP_OP_PUT if !param.is_null() => op_put(api, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_GET if !param.is_null() => op_get(api, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_CLEAR => {
            let s = st();
            let key = (param as usize & 0xFF) as u16;
            s.live_mask &= !(1u16 << bucket(key));
            if let Some(i) = find_slot(s, key) {
                s.slots[i].stamp = 0;
            }
            0
        }
        SWAP_OP_STATS => {
            let s = st();
            let mut active = 0u32;
            let mut i = 0;
            while i < MAX_SLOTS {
                active += u32::from(s.slots[i].stamp != 0);
                i += 1;
            }
            active | ((s.tier2_writes as u32) << 16)
        }
        _ => 1,
    }
}

fn entry(op: u32, api: &KrxApiTable, _arg: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            // Pure synchronous event-free service (0% idle CPU).
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, 0, 0);
            u32::from(!api.register_hook(SVC_SWAP, 1, service))
        }
        KRX_OP_EXIT => {
            let _ = api.release_hook(SVC_SWAP);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
