//! `notifyd.dmn` — push-notification banner service (`0 B` resident Flash).
//!
//! Publishes [`SVC_NOTIFY`] on the `ServiceRegistry`. Apps, modules and services post a 64 B
//! [`KrxNotify`] through `kern_sdk::notify`, which is a no-op when this daemon isn't installed.
//!
//! - The card slides down from the top edge (eased), with a square top and rounded bottom corners.
//!   It is inverted and shows an optional 8×8 icon, a title and a body line.
//! - It auto-dismisses after `timeout_ms` (default 3.5 s, `0xFFFF` = sticky) and slides back up.
//! - While visible:
//!   - `MENU` runs the action (`/apps/<pkg>.pkg`, `HANDOFF_NOTIFY` payload + `start_arg`).
//!   - `DOWN` expands the card with key hints and pins it.
//!   - `UP` or `EXIT` dismisses it.
//!   - Other keys pass through to the app.
//! - Re-posting the same `tag_id` updates the card in place; a new tag replaces it.
//!
//! Idle cost is nothing: the wake mask stays `0` (no ticks, no overlay walk) until a post arrives.
#![no_std]
#![no_main]

use kern_sdk::types::{
    HANDOFF_NOTIFY, KrxNotify, NOTIFY_FLAG_ACTION, NOTIFY_FLAG_CHIME, NOTIFY_FLAG_PROGRESS,
    NOTIFY_FLAG_STICKY, NOTIFY_FLAG_WAKE, NOTIFY_OP_DISMISS, NOTIFY_OP_POST, SVC_NOTIFY,
};
use kern_sdk::util::{byte_at, copy_bytes, cstr_slice, subslice};
use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY, KRX_EV_TICK,
    KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op,
    div_rem_10, key, krx_entry, prop, sub,
};

/// Card inset from the screen edges (the clear gutter around it is part of the halo).
const X: i16 = 2;
const W: u8 = 124;
/// Inner padding on every side of the card content.
const PAD: i16 = 4;
/// Collapsed: `PAD + title(5) + 2 + body(5) + PAD`.
const H_SHORT: i16 = 20;
/// Progress: `PAD + title(5) + 2 + body(5) + 4 + bar(2) + PAD`.
const H_PROG: i16 = 26;
/// Expanded: adds a 7 px key-badge row 3 px below the body.
const H_LONG: i16 = 30;
const FRAME_MS: usize = 30;
const DEFAULT_MS: u32 = 3500;
const WAKE_ACTIVE: usize = (sub::wake::TICK | sub::wake::OVERLAY | sub::wake::OVERLAY_KEY) as usize;

/// `.bss` is part of the flat image, so the loader hands us an all-zero state.
#[repr(C)]
struct State {
    cur: KrxNotify,
    deadline: u32,
    /// Bottom edge of the card in px (`0` = fully retracted).
    y: i16,
    /// Showing / sliding in (`false` = sliding out).
    shown: bool,
    expanded: bool,
    /// Key whose press was consumed; its repeat/release is swallowed too (`0` = none).
    eat: u8,
    /// Smoothly eased displayed progress (0..=100) for fluid bar animation between updates.
    disp_pct: u8,
    /// Action path scratch (`/apps/<12>.pkg`); lives in `.bss` so no stack clear is emitted.
    path: [u8; 22],
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn arm(api: &KrxApiTable, mask: usize) {
    let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize | (mask << 8), FRAME_MS, 0);
}

#[inline(never)]
fn text(api: &KrxApiTable, x: i16, y: i16, b: &[u8]) {
    let mut n = 0;
    while n < b.len() && byte_at(b, n) != 0 {
        n += 1;
    }
    let s = unsafe { core::slice::from_raw_parts(b.as_ptr(), n) };
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

#[inline(never)]
fn restart_timer(api: &KrxApiTable, s: &mut State) {
    let t = s.cur.timeout_ms as u32;
    s.deadline = api.ticks_ms().wrapping_add(if t == 0 { DEFAULT_MS } else { t });
}

#[inline(never)]
fn post(api: &KrxApiTable, n: *const u8) -> u32 {
    let s = st();
    let same = s.shown && s.cur.tag_id != 0 && unsafe { *(n as *const u16) } == s.cur.tag_id;
    // Byte copy: `KrxNotify` is only 2-aligned in client memory.
    let d = &raw mut s.cur as *mut u8;
    let mut i = 0;
    while i < 64 {
        unsafe { *d.add(i) = *n.add(i) };
        i += 1;
    }
    restart_timer(api, s);
    if !same {
        s.shown = true;
        s.expanded = false;
        s.disp_pct = byte_at(&s.cur.action_arg, 0).min(100);
        let f = s.cur.flags;
        if f & NOTIFY_FLAG_WAKE != 0 {
            let _ = api.prop_set(prop::BL_WAKE, 1);
        }
        if f & NOTIFY_FLAG_CHIME != 0 {
            api.play_beep(3);
        }
        arm(api, WAKE_ACTIVE);
    }
    0
}

/// `SVC_NOTIFY` provider, invoked synchronously on the caller's stack.
unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    match op {
        NOTIFY_OP_POST if !param.is_null() => post(api, param as *const u8),
        NOTIFY_OP_DISMISS => {
            let s = st();
            let tag = param as usize as u16;
            if tag == 0 || tag == s.cur.tag_id {
                s.shown = false;
            }
            0
        }
        _ => 1, // `SVC_OP_PROBE` -> interface version 1
    }
}

#[inline(always)]
fn card_height(s: &State) -> i16 {
    if s.expanded {
        H_LONG
    } else if s.cur.flags & NOTIFY_FLAG_PROGRESS != 0 {
        H_PROG
    } else {
        H_SHORT
    }
}

#[inline(never)]
fn tick(api: &KrxApiTable, s: &mut State) {
    if s.cur.flags & NOTIFY_FLAG_PROGRESS != 0 {
        let tgt = byte_at(&s.cur.action_arg, 0).min(100);
        if s.disp_pct < tgt {
            let step = ((tgt - s.disp_pct) >> 1).max(1);
            s.disp_pct = (s.disp_pct + step).min(tgt);
        } else if s.disp_pct > tgt {
            s.disp_pct = tgt;
        }
    }
    let target = if !s.shown { 0 } else { card_height(s) };
    let d = target - s.y;
    if d != 0 {
        // Ease-out: cover half the remaining distance per frame (at least 1 px).
        s.y += d / 2 + d.signum();
        if (target - s.y) * d < 0 {
            s.y = target;
        }
    } else if s.shown {
        let sticky = s.expanded || s.cur.flags & NOTIFY_FLAG_STICKY != 0 || s.cur.timeout_ms == 0xFFFF;
        if !sticky && api.ticks_ms().wrapping_sub(s.deadline) as i32 >= 0 {
            s.shown = false;
        }
    } else {
        arm(api, 0); // retracted: back to a zero-cost idle wait
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, s: &mut State, k: u8, state: u32) -> u32 {
    if state != key::STATE_PRESSED {
        let eaten = s.eat == k && k != 0;
        if eaten && state == key::STATE_RELEASED {
            s.eat = 0;
        }
        return eaten as u32;
    }
    if !s.shown {
        return 0;
    }
    match k {
        key::MENU if s.cur.flags & NOTIFY_FLAG_ACTION != 0 => {
            let path = &mut s.path;
            let n = copy_bytes(path, 0, b"/apps/");
            let n = copy_bytes(path, n, cstr_slice(&s.cur.action_pkg));
            let n = copy_bytes(path, n, b".pkg");
            let a = &s.cur.action_arg;
            let _ = api.ipc_handoff_put(HANDOFF_NOTIFY, a);
            let arg = byte_at(a, 0) as usize | (byte_at(a, 1) as usize) << 8;
            let _ = api.launch_pkg_arg(subslice(path, 0, n), arg);
            s.shown = false;
        }
        key::DOWN => s.expanded = true,
        key::UP | key::EXIT => s.shown = false,
        _ => return 0,
    }
    s.eat = k;
    1
}

/// Light key badge on the dark card (`[MENU] Open`), 7 px tall; returns its total width.
#[inline(never)]
fn key_badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], label: &[u8], draw: bool) -> i16 {
    let kw = api.measure_text(k, FONT_TOMTHUMB) + 4;
    let lw = api.measure_text(label, FONT_TOMTHUMB);
    if draw {
        api.fill_rect(x, y, kw as u8, 7, COLOR_CLEAR);
        api.draw_text(x + 2, y + 5, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        api.draw_text(x + kw + 3, y + 5, label, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    }
    kw + 3 + lw
}

#[inline(never)]
fn render(api: &KrxApiTable, s: &State) {
    let y = s.y;
    if y <= 0 {
        return;
    }
    let top = y - card_height(s);
    let (b, r) = (y - 1, X + W as i16 - 1);
    // Clear gutter (full width + 1 px below), dark card, 3 px-radius rounded bottom corners.
    api.fill_rect(0, 0, 128, (y + 1) as u8, COLOR_CLEAR);
    api.fill_rect(X, top, W, (y - top) as u8, COLOR_FILL);
    api.fill_rect(X, b, 3, 1, COLOR_CLEAR);
    api.fill_rect(r - 2, b, 3, 1, COLOR_CLEAR);
    api.fill_rect(X, b - 1, 1, 2, COLOR_CLEAR);
    api.fill_rect(r, b - 1, 1, 2, COLOR_CLEAR);
    api.fill_rect(X, b - 2, 1, 1, COLOR_CLEAR);
    api.fill_rect(r, b - 2, 1, 1, COLOR_CLEAR);

    let n = &s.cur;
    let is_prog = !s.expanded && (n.flags & NOTIFY_FLAG_PROGRESS) != 0;
    let mut tx = X + PAD;
    if n.icon_id != 0 {
        // 8x8 icon optically aligned with the two text lines.
        api.draw_icon(X + PAD, top + 5, n.icon_id, COLOR_CLEAR);
        tx = X + PAD + 8 + 4;
    }
    text(api, tx, top + 8, &n.title);
    text(api, tx, top + 15, &n.body);
    if is_prog {
        // Right-aligned crisp percentage on the title row (keeps body dedicated to name + speed).
        let pct = byte_at(&n.action_arg, 0).min(100);
        let mut pb = [0u8; 4];
        let plen = if pct >= 100 {
            pb[0] = b'O';
            pb[1] = b'K';
            2
        } else if pct >= 10 {
            let (q, rem) = div_rem_10(pct);
            pb[0] = b'0' + q;
            pb[1] = b'0' + rem;
            pb[2] = b'%';
            3
        } else {
            pb[0] = b'0' + pct;
            pb[1] = b'%';
            2
        };
        api.draw_text(
            r - PAD + 1,
            top + 8,
            subslice(&pb, 0, plen),
            FONT_TOMTHUMB,
            COLOR_CLEAR,
            ALIGN_RIGHT,
        );

        // Minimalist 2 px progress bar: 1 px dotted unfilled rail + crisp 2 px solid fill.
        let bx = X + PAD;
        let bw = (W as i16 - PAD * 2) as u16;
        let by = top + 20;
        let fill = ((bw as u32 * (s.disp_pct as u32) * 41) >> 12).min(bw as u32) as i16;
        let mut dx = fill;
        if (dx & 1) != 0 {
            dx += 1;
        }
        while dx < bw as i16 {
            api.fill_rect(bx + dx, by + 1, 1, 1, COLOR_CLEAR);
            dx += 2;
        }
        if fill > 0 {
            api.fill_rect(bx, by, fill as u8, 2, COLOR_CLEAR);
        }
    }
    if s.expanded {
        let by = top + 19;
        if n.flags & NOTIFY_FLAG_ACTION != 0 {
            key_badge(api, X + PAD, by, b"MENU", b"Open", true);
        }
        let w = key_badge(api, 0, 0, b"EXIT", b"Close", false);
        key_badge(api, r - PAD + 1 - w, by, b"EXIT", b"Close", true);
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            arm(api, 0);
            u32::from(!api.register_hook(SVC_NOTIFY, 1, service))
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                tick(api, s);
            } else if ev.kind == KRX_EV_KEY {
                return on_key(api, s, ev.key, ev.payload);
            }
            0
        }
        KRX_OP_RENDER => {
            render(api, s);
            0
        }
        KRX_OP_EXIT => {
            let _ = api.release_hook(SVC_NOTIFY);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
