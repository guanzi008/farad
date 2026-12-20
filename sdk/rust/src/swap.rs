//! Optional `swap.dmn` client over the orthogonal `ServiceRegistry` (`SVC_SWAP`).
//!
//! Zero ABI syscall bloat: every call routes through [`crate::svc::Service`] (`Op::ProcCtl(SVC_RES)`).
//! When `swap.dmn` is not installed, every helper degrades cleanly to `false` / `0` / `None`.

use crate::svc::Service;
use abi::{
    KrxApiTable, KrxSwapReq, SVC_SWAP, SWAP_OP_CFG, SWAP_OP_CLEAR, SWAP_OP_GET, SWAP_OP_PURGE,
    SWAP_OP_PUT, SWAP_OP_STATS,
};

pub use abi::{SWAP_MODE_AUTO, SWAP_MODE_DISABLED, SWAP_MODE_RAM_ONLY};

pub const SWAP: Service = Service(SVC_SWAP);

/// Checkpoint `data` (`1..=480 B`) under actor `key` (`0..=127` for foreground apps).
#[inline(always)]
pub fn put(api: &KrxApiTable, key: u8, data: &[u8]) -> bool {
    if data.is_empty() || data.len() > 480 {
        return false;
    }
    let req = KrxSwapReq {
        key: (key & 0x7F) as u16,
        len: data.len() as u16,
        ptr: data.as_ptr() as u32,
        reserved: [0; 2],
    };
    SWAP.call_with(api, SWAP_OP_PUT, &req) == Some(0)
}

/// Restore a previously checkpointed state for `key`. Returns restored byte count (`0` if absent).
#[inline(always)]
pub fn get(api: &KrxApiTable, key: u8, out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let req = KrxSwapReq {
        key: (key & 0x7F) as u16,
        len: out.len().min(480) as u16,
        ptr: out.as_mut_ptr() as u32,
        reserved: [0; 2],
    };
    SWAP.call_with(api, SWAP_OP_GET, &req).unwrap_or(0) as usize
}

/// Clear the live checkpoint mark for `key` (0 flash writes).
#[inline(always)]
pub fn clear(api: &KrxApiTable, key: u8) {
    let _ = SWAP.call(api, SWAP_OP_CLEAR, (key & 0x7F) as usize as *const ());
}

/// Permanently remove Tier-1 RAM and Tier-2 `/sys/swap/aXX.swp` checkpoint for `key`.
#[inline(always)]
pub fn purge(api: &KrxApiTable, key: u8) -> bool {
    SWAP.call(api, SWAP_OP_PURGE, (key & 0x7F) as usize as *const ()) == Some(0)
}

/// Query current swap policy (`SWAP_MODE_*`), or `None` if `swap.dmn` isn't installed.
#[inline(always)]
pub fn mode(api: &KrxApiTable) -> Option<u8> {
    SWAP.call(api, SWAP_OP_CFG, usize::MAX as *const ())
        .map(|v| v as u8)
}

/// Set swap policy (`SWAP_MODE_*`), optionally persisting to `/pref/swap.cfg`.
#[inline(always)]
pub fn set_mode(api: &KrxApiTable, mode: u8, persist: bool) -> bool {
    let arg = (mode as usize) | (usize::from(persist) << 8);
    SWAP.call(api, SWAP_OP_CFG, arg as *const ()) == Some(mode as u32)
}

/// Return packed telemetry (`bits 0..3`: Tier-1 slots, `4..7`: live Tier-2, `8..9`: mode,
/// `16..23`: dedup hits, `24..31`: Tier-2 flash writes), or `None` if absent.
#[inline(always)]
pub fn stats(api: &KrxApiTable) -> Option<u32> {
    SWAP.call(api, SWAP_OP_STATS, core::ptr::null())
}

#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    SWAP.available(api)
}
