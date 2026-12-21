//! `notifyd.dmn` — ultra-lightweight push-notification banner service (`0 B` resident Flash).
//!
//! Publishes [`SVC_NOTIFY`] on the `ServiceRegistry`. Apps, modules, firmware events (USB plug-in,
//! host enumeration, RigWire handshake, charging), and host tools post a 64 B [`KrxNotify`].
//!
//! - Slides smoothly from the top edge with rounded bottom corners, optional 8×8 icon OR 14×14
//!   hero USB icon (`NOTIFY_FLAG_BIG_ICON`), title, body, and optional progress bar.
//! - Keys while visible: `MENU` runs action, `DOWN` expands & pins, `UP`/`EXIT` dismisses.
//! - Idle cost is zero: wake mask stays `0` until a notification arrives.
#![no_std]
#![no_main]

use kern_sdk::types::{
    HANDOFF_NOTIFY, KrxNotify, NOTIFY_FLAG_ACTION, NOTIFY_FLAG_BIG_ICON, NOTIFY_FLAG_CHIME,
    NOTIFY_FLAG_PROGRESS, NOTIFY_FLAG_STICKY, NOTIFY_FLAG_WAKE, NOTIFY_OP_DISMISS, NOTIFY_OP_POST,
    SVC_NOTIFY,
};
use kern_sdk::util::{byte_at, subslice};
use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY, KRX_EV_TICK,
    KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op, div_rem_10,
    key, krx_entry, prop, sub,
};

const X: i16 = 2;
const W: u8 = 124;
const PAD: i16 = 4;
const H_SHORT: i16 = 20;
const H_PROG: i16 = 26;
const H_LONG: i16 = 30;
const FRAME_MS: usize = 30;
const DEFAULT_MS: u32 = 3500;
const WAKE_ACTIVE: usize = (sub::wake::TICK | sub::wake::OVERLAY | sub::wake::OVERLAY_KEY) as usize;

/// Crisp 14×14 USB trident hero emblem as `(dx, dy, w, h)` rects (36 B total).
const USB_HERO: [[u8; 4]; 9] = [
    [6, 0, 2, 1],
    [5, 1, 4, 1],
    [6, 2, 2, 10],
    [5, 11, 4, 3],
    [2, 4, 2, 2],
    [2, 6, 1, 3],
    [3, 8, 3, 1],
    [10, 3, 3, 3],
    [8, 7, 4, 1],
];

#[repr(C)]
struct State {
    cur: KrxNotify,
    deadline: u32,
    y: i16,
    shown: bool,
    expanded: bool,
    eat: u8,
    disp_pct: u8,
    path: [u8; 22],
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn arm(api: &KrxApiTable, mask: usize) {
    let _ = api.call_op(
        Op::ProcCtl,
        sub::proc_ctl::WAIT_MASK as usize | (mask << 8),
        FRAME_MS,
        0,
    );
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn text(api: &KrxApiTable, x: i16, y: i16, b: &[u8]) {
    let mut n = 0;
    while n < b.len() && byte_at(b, n) != 0 {
        n += 1;
    }
    api.draw_text(x, y, subslice(b, 0, n), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

#[inline(never)]
fn copy_raw(dst: *mut u8, src: *const u8, len: usize) -> usize {
    let mut i = 0;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
    len
}

#[inline(never)]
fn post(api: &KrxApiTable, n: *const u8) -> u32 {
    let s = st();
    let same = s.shown && s.cur.tag_id != 0 && unsafe { *(n as *const u16) } == s.cur.tag_id;
    copy_raw(&raw mut s.cur as *mut u8, n, 64);
    let t = s.cur.timeout_ms as u32;
    s.deadline = api
        .ticks_ms()
        .wrapping_add(if t == 0 { DEFAULT_MS } else { t });
    if !same {
        s.shown = true;
        s.expanded = false;
        s.disp_pct = byte_at(&s.cur.action_arg, 0).min(100);
        let f = s.cur.flags;
        // Start progress cards immediately visible on frame 1 so fast USB transfers show live progress
        if f & NOTIFY_FLAG_PROGRESS != 0 && s.y < 14 {
            s.y = 14;
        }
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
        _ => 1,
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
        s.disp_pct = if s.disp_pct < tgt {
            (((s.disp_pct as u16) + (tgt as u16) + 1) >> 1) as u8
        } else {
            tgt
        };
    }
    let target = if s.shown { card_height(s) } else { 0 };
    let d = target - s.y;
    if d != 0 {
        let step = d >> 1;
        s.y += if step != 0 {
            step
        } else if d > 0 {
            1
        } else {
            -1
        };
    } else if s.shown {
        let sticky =
            s.expanded || s.cur.flags & NOTIFY_FLAG_STICKY != 0 || s.cur.timeout_ms == 0xFFFF;
        if !sticky && api.ticks_ms().wrapping_sub(s.deadline) as i32 >= 0 {
            s.shown = false;
        }
    } else {
        arm(api, 0);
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
            let p = s.path.as_mut_ptr();
            let mut n = copy_raw(p, b"/apps/".as_ptr(), 6);
            let mut slen = 0;
            while slen < 12 && byte_at(&s.cur.action_pkg, slen) != 0 {
                slen += 1;
            }
            n += copy_raw(unsafe { p.add(n) }, s.cur.action_pkg.as_ptr(), slen);
            n += copy_raw(unsafe { p.add(n) }, b".pkg".as_ptr(), 4);
            let a = &s.cur.action_arg;
            let _ = api.ipc_handoff_put(HANDOFF_NOTIFY, a);
            let arg = byte_at(a, 0) as usize | (byte_at(a, 1) as usize) << 8;
            let _ = api.launch_pkg_arg(subslice(&s.path, 0, n), arg);
            s.shown = false;
        }
        key::DOWN => s.expanded = true,
        key::UP | key::EXIT => s.shown = false,
        _ => return 0,
    }
    s.eat = k;
    1
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], lbl: &[u8]) {
    let kw = (k.len() as i16) * 4 + 3;
    rect(api, x, y, kw as u8, 7, COLOR_CLEAR);
    api.draw_text(x + 2, y + 5, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(x + kw + 3, y + 5, lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

#[inline(never)]
fn render(api: &KrxApiTable, s: &State) {
    let y = s.y;
    if y <= 0 {
        return;
    }
    let top = y - card_height(s);
    let (b, r) = (y - 1, X + W as i16 - 1);
    rect(api, 0, 0, 128, (y + 1) as u8, COLOR_CLEAR);
    rect(api, X, top, W, (y - top) as u8, COLOR_FILL);
    // 3 px rounded bottom corners via compact 3-row loop
    let mut row = 0i16;
    while row < 3 {
        let cw: u8 = if row == 0 { 3 } else { 1 };
        rect(api, X, b - row, cw, 1, COLOR_CLEAR);
        rect(api, r - cw as i16 + 1, b - row, cw, 1, COLOR_CLEAR);
        row += 1;
    }

    let n = &s.cur;
    let mut tx = X + PAD;
    if n.flags & NOTIFY_FLAG_BIG_ICON != 0 {
        let ix = X + PAD;
        let iy = top + 3;
        let ptr = USB_HERO.as_ptr();
        let mut i = 0;
        while i < USB_HERO.len() {
            let p = unsafe { *ptr.add(i) };
            rect(api, ix + p[0] as i16, iy + p[1] as i16, p[2], p[3], COLOR_CLEAR);
            i += 1;
        }
        tx = X + PAD + 18;
    } else if n.icon_id != 0 {
        api.draw_icon(X + PAD, top + 5, n.icon_id, COLOR_CLEAR);
        tx = X + PAD + 12;
    }
    text(api, tx, top + 8, &n.title);
    text(api, tx, top + 15, &n.body);

    if !s.expanded && (n.flags & NOTIFY_FLAG_PROGRESS) != 0 {
        let rem = byte_at(&n.action_arg, 0).min(100);
        let mut pb = [b'O', b'K', b'%'];
        let plen = if rem >= 100 {
            2
        } else {
            let (q, r10) = div_rem_10(rem);
            if q > 0 {
                pb[0] = b'0' + q;
                pb[1] = b'0' + r10;
                3
            } else {
                pb[0] = b'0' + r10;
                pb[1] = b'%';
                2
            }
        };
        api.draw_text(
            r - PAD + 1,
            top + 8,
            subslice(&pb, 0, plen),
            FONT_TOMTHUMB,
            COLOR_CLEAR,
            ALIGN_RIGHT,
        );
        let bw = (W as i16 - PAD * 2) as u16;
        let fill = ((bw as u32 * (s.disp_pct as u32) * 41) >> 12).min(bw as u32) as u8;
        rect(api, X + PAD, top + 21, bw as u8, 1, COLOR_CLEAR);
        if fill > 0 {
            rect(api, X + PAD, top + 20, fill, 2, COLOR_CLEAR);
        }
    } else if s.expanded {
        let by = top + 19;
        if n.flags & NOTIFY_FLAG_ACTION != 0 {
            badge(api, X + PAD, by, b"MENU", b"Open");
        }
        badge(api, r - PAD - 40, by, b"EXIT", b"Close");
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
