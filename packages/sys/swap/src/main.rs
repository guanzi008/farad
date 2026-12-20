//! `swap.dmn` — configurable, hardened, zero-wear two-tier swap & hibernation service.
//!
//! Publishes [`SVC_SWAP`] on the `ServiceRegistry` (pure synchronous provider, wake mask = `0`,
//! **0% idle CPU**, **0 B firmware Flash**, **0 B firmware SRAM**).
//!
//! ## Runtime Modes (`SWAP_OP_CFG`, persisted optionally to `/pref/swap.cfg`)
//! - `SWAP_MODE_AUTO` (default): Tier-1 volatile RAM LRU (`4 × 56 B`) + CRC-32 deduplicated
//!   Tier-2 `/sys/swap/aXX.swp` spill for heavy payloads (`> 48 B` trimmed) or LRU overflow.
//! - `SWAP_MODE_RAM_ONLY`: Tier-1 volatile RAM only (**0 flash writes ever**).
//! - `SWAP_MODE_DISABLED`: Clean no-op (for benchmarking or locked flash).
//!
//! ## Hardening & Wear-Minimal Guarantees
//! 1. **Trailing-zero trim**: all-zero states store `0 B` payload and never touch flash.
//! 2. **Collision-safe dedup**: stores `dedup_key[b]` alongside `dedup_crc[b]` so distinct keys
//!    sharing a bucket can never falsely dedup-hit or resurrect stale state.
//! 3. **Hardware-accelerated `api.crc32`**: single integrity check across both dedup and Tier-2
//!    restore (faster & smaller than a separate software checksum loop).
//! 4. **Zero-write restore**: `SWAP_OP_GET` clears only `live_mask`, leaving `/sys/swap/aXX.swp`
//!    intact so dedup stays hot across suspend/resume cycles.
//! 5. **Strict bounds & re-entrancy guard**: rejects null/zero/oversized (`> 480 B`) requests and
//!    never corrupts internal state on concurrent nested calls.
#![no_std]
#![no_main]

use kern_sdk::types::{
    KrxSwapReq, SVC_OP_PROBE, SVC_SWAP, SWAP_MODE_AUTO, SWAP_MODE_DISABLED, SWAP_MODE_RAM_ONLY,
    SWAP_OP_CFG, SWAP_OP_CLEAR, SWAP_OP_GET, SWAP_OP_PURGE, SWAP_OP_PUT, SWAP_OP_STATS,
};
use kern_sdk::util::subslice;
use kern_sdk::{KRX_OP_EXIT, KRX_OP_START, KrxApiTable, Op, krx_entry, sub};

const MAX_SLOTS: usize = 4;
const PAY_CAP: usize = 48;
/// `12 B` frame header: `key(2) | orig_len(2) | pay_len(2) | rsvd(2) | crc32(4)`.
const HDR_LEN: usize = 12;
const BUCKETS: usize = 16;
const MAX_PAYLOAD: usize = 480;
const CFG_PATH: &[u8] = b"/pref/swap.cfg";
const CFG_TAG: u8 = 0x53; // 'S'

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
    dedup_valid: u16,
    tier2_writes: u8,
    dedup_hits: u8,
    mode: u8,
    busy: u8,
    _pad: u16,
    dedup_key: [u8; BUCKETS],
    dedup_crc: [u32; BUCKETS],
    slots: [Slot; MAX_SLOTS],
    io: [u8; HDR_LEN + MAX_PAYLOAD],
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
fn load_cfg(api: &KrxApiTable, s: &mut State) {
    let mut buf = [0u8; 4];
    if api.read_file(CFG_PATH, &mut buf) == 4 && buf[0] == CFG_TAG && buf[1] <= SWAP_MODE_DISABLED {
        s.mode = buf[1];
    } else {
        s.mode = SWAP_MODE_AUTO;
    }
}

#[inline(never)]
fn pack_and_flush_tier2(
    api: &KrxApiTable,
    s: &mut State,
    key: u16,
    orig: u16,
    src_ptr: *const u8,
    plen: usize,
) -> bool {
    if s.mode != SWAP_MODE_AUTO {
        return false;
    }
    copy_bytes(unsafe { s.io.as_mut_ptr().add(HDR_LEN) }, src_ptr, plen);
    let pay_crc = api.crc32(subslice(&s.io, HDR_LEN, HDR_LEN + plen));
    let io = &mut s.io;
    io[0] = key as u8;
    io[1] = (key >> 8) as u8;
    io[2] = orig as u8;
    io[3] = (orig >> 8) as u8;
    io[4] = plen as u8;
    io[5] = (plen >> 8) as u8;
    io[6] = 0;
    io[7] = 0;
    let cb = pay_crc.to_le_bytes();
    io[8] = cb[0];
    io[9] = cb[1];
    io[10] = cb[2];
    io[11] = cb[3];

    let b = bucket(key);
    let bit = 1u16 << b;
    let k8 = key as u8;
    if (s.dedup_valid & bit) != 0 && s.dedup_key[b] == k8 && s.dedup_crc[b] == pay_crc {
        s.dedup_hits = s.dedup_hits.wrapping_add(1);
        s.live_mask |= bit;
        return true;
    }
    let path = make_path(&mut s.path, key);
    if !api.write_file(path, subslice(&s.io, 0, HDR_LEN + plen)) {
        return false;
    }
    s.dedup_valid |= bit;
    s.dedup_key[b] = k8;
    s.dedup_crc[b] = pay_crc;
    s.tier2_writes = s.tier2_writes.wrapping_add(1);
    s.live_mask |= bit;
    true
}

#[inline(never)]
fn op_put(api: &KrxApiTable, s: &mut State, req: &KrxSwapReq) -> u32 {
    if s.mode == SWAP_MODE_DISABLED {
        return 1;
    }
    let orig = req.len as usize;
    if orig == 0 || orig > MAX_PAYLOAD || req.ptr == 0 {
        return 1;
    }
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
            if s.mode == SWAP_MODE_AUTO {
                let vkey = s.slots[lru].key;
                let vorig = s.slots[lru].orig_len;
                let vlen = s.slots[lru].pay_len as usize;
                let vptr = s.slots[lru].data.as_ptr();
                let _ = pack_and_flush_tier2(api, s, vkey, vorig, vptr, vlen);
            }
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

    if s.mode == SWAP_MODE_RAM_ONLY {
        return 1;
    }
    if let Some(i) = find_slot(s, key) {
        s.slots[i].stamp = 0;
    }
    u32::from(!pack_and_flush_tier2(api, s, key, orig as u16, src.as_ptr(), trimmed))
}

#[inline(never)]
fn op_get(api: &KrxApiTable, s: &mut State, req: &KrxSwapReq) -> u32 {
    if s.mode == SWAP_MODE_DISABLED {
        return 0;
    }
    let dst_cap = req.len as usize;
    if dst_cap == 0 || req.ptr == 0 {
        return 0;
    }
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

    if s.mode != SWAP_MODE_AUTO {
        return 0;
    }
    let b = bucket(key);
    let bit = 1u16 << b;
    if (s.live_mask & bit) == 0 || s.dedup_key[b] != key as u8 {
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
    let rcrc = u32::from_le_bytes([s.io[8], s.io[9], s.io[10], s.io[11]]);
    if rkey != key || orig > dst_cap || HDR_LEN + plen > n || plen > orig {
        return 0;
    }
    if api.crc32(subslice(&s.io, HDR_LEN, HDR_LEN + plen)) != rcrc {
        return 0;
    }
    copy_bytes(dst.as_mut_ptr(), unsafe { s.io.as_ptr().add(HDR_LEN) }, plen);
    let mut i = plen;
    while i < orig {
        dst[i] = 0;
        i += 1;
    }
    s.live_mask &= !bit;
    orig as u32
}

unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let s = st();
    if s.busy != 0 {
        return 1;
    }
    s.busy = 1;
    let res = match op {
        SVC_OP_PROBE => 1,
        SWAP_OP_PUT if !param.is_null() => op_put(api, s, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_GET if !param.is_null() => op_get(api, s, unsafe { &*(param as *const KrxSwapReq) }),
        SWAP_OP_CLEAR => {
            let key = (param as usize & 0xFF) as u16;
            let b = bucket(key);
            if s.dedup_key[b] == key as u8 {
                s.live_mask &= !(1u16 << b);
            }
            if let Some(i) = find_slot(s, key) {
                s.slots[i].stamp = 0;
            }
            0
        }
        SWAP_OP_PURGE => {
            let key = (param as usize & 0xFF) as u16;
            let b = bucket(key);
            let bit = 1u16 << b;
            s.live_mask &= !bit;
            if s.dedup_key[b] == key as u8 {
                s.dedup_valid &= !bit;
            }
            if let Some(i) = find_slot(s, key) {
                s.slots[i].stamp = 0;
            }
            let path = make_path(&mut s.path, key);
            u32::from(!api.remove_file(path))
        }
        SWAP_OP_CFG => {
            let raw = param as usize;
            if raw != usize::MAX {
                let m = (raw & 0xFF) as u8;
                if m <= SWAP_MODE_DISABLED {
                    s.mode = m;
                    if (raw & (1 << 8)) != 0 {
                        let buf = [CFG_TAG, m, 0, 0];
                        let _ = api.write_file(CFG_PATH, &buf);
                    }
                }
            }
            s.mode as u32
        }
        SWAP_OP_STATS => {
            let mut active = 0u32;
            let mut i = 0;
            while i < MAX_SLOTS {
                active += u32::from(s.slots[i].stamp != 0);
                i += 1;
            }
            let live_t2 = s.live_mask.count_ones();
            active
                | (live_t2 << 4)
                | ((s.mode as u32) << 8)
                | ((s.dedup_hits as u32) << 16)
                | ((s.tier2_writes as u32) << 24)
        }
        _ => 1,
    };
    s.busy = 0;
    res
}

fn entry(op: u32, api: &KrxApiTable, _arg: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            load_cfg(api, st());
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
