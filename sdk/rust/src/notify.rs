//! Push notifications through the optional `notifyd.dmn` service.
//!
//! ```ignore
//! let n = Notify::new(b"Timer", b"Tea is ready").icon(icon::CLOCK).chime().open(b"clock", 1);
//! notify::post(api, &n.0); // no-op (returns false) if notifyd isn't installed
//! ```

use crate::svc::Service;
use abi::{KrxApiTable, KrxNotify, NOTIFY_OP_DISMISS, NOTIFY_OP_POST, SVC_NOTIFY};

pub use abi::{
    HANDOFF_NOTIFY, NOTIFY_FLAG_ACTION, NOTIFY_FLAG_CHIME, NOTIFY_FLAG_PROGRESS,
    NOTIFY_FLAG_STICKY, NOTIFY_FLAG_WAKE,
};

/// The notification service handle.
pub const SERVICE: Service = Service(SVC_NOTIFY);

/// `true` when `notifyd` is installed and running.
#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    SERVICE.available(api)
}

/// Post (or update in place, same `tag_id`) a banner. `false` if notifyd is absent.
#[inline(always)]
pub fn post(api: &KrxApiTable, n: &KrxNotify) -> bool {
    SERVICE.call_with(api, NOTIFY_OP_POST, n) == Some(0)
}

/// Dismiss the banner with `tag_id` (`0` = whatever is showing).
#[inline(always)]
pub fn dismiss(api: &KrxApiTable, tag_id: u16) -> bool {
    SERVICE.call(api, NOTIFY_OP_DISMISS, tag_id as usize as *const ()) == Some(0)
}

fn fill(dst: &mut [u8], src: &[u8]) {
    let n = src.len().min(dst.len());
    let mut i = 0;
    while i < n {
        dst[i] = src[i];
        i += 1;
    }
}

/// Builder over the fixed 64 B [`KrxNotify`] record (stack only, no heap).
#[derive(Clone, Copy)]
pub struct Notify(pub KrxNotify);

impl Notify {
    pub fn new(title: &[u8], body: &[u8]) -> Self {
        let mut n = KrxNotify {
            tag_id: 0,
            flags: NOTIFY_FLAG_WAKE,
            icon_id: 0,
            timeout_ms: 0,
            title: [0; 12],
            body: [0; 26],
            action_pkg: [0; 12],
            action_arg: [0; 8],
        };
        fill(&mut n.title, title);
        fill(&mut n.body, body);
        Self(n)
    }
    /// Coalescing key: re-posting the same tag updates the banner in place.
    pub fn tag(mut self, tag: u16) -> Self {
        self.0.tag_id = tag;
        self
    }
    /// Built-in 8×8 `abi::icon::*` glyph.
    pub fn icon(mut self, icon_id: u8) -> Self {
        self.0.icon_id = icon_id;
        self
    }
    pub fn chime(mut self) -> Self {
        self.0.flags |= NOTIFY_FLAG_CHIME;
        self
    }
    /// Do not wake the backlight.
    pub fn quiet(mut self) -> Self {
        self.0.flags &= !NOTIFY_FLAG_WAKE;
        self
    }
    /// Stay until dismissed.
    pub fn sticky(mut self) -> Self {
        self.0.flags |= NOTIFY_FLAG_STICKY;
        self.0.timeout_ms = 0xFFFF;
        self
    }
    pub fn timeout_ms(mut self, ms: u16) -> Self {
        self.0.timeout_ms = ms;
        self
    }
    /// Render a minimalist progress bar (`0..=100`%) inside the `notifyd` banner.
    pub fn progress(mut self, pct: u8) -> Self {
        self.0.flags |= NOTIFY_FLAG_PROGRESS;
        self.0.action_arg[0] = pct.min(100);
        self
    }
    /// MENU opens `/apps/<pkg>.pkg`, passing `arg` via the `HANDOFF_NOTIFY` mailbox.
    pub fn open(mut self, pkg: &[u8], arg: u32) -> Self {
        self.0.flags |= NOTIFY_FLAG_ACTION;
        fill(&mut self.0.action_pkg, pkg);
        self.0.action_arg[..4].copy_from_slice(&arg.to_le_bytes());
        self
    }
    pub fn post(&self, api: &KrxApiTable) -> bool {
        post(api, &self.0)
    }
}
