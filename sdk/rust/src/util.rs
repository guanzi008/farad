//! Panic-free, zero-relocation, low-stack primitives shared across Rust `.pkg` / `.mod` packages.
//!
//! Eliminates duplicated byte-slice, fixed-point formatting, hardware `Op::SysDiv`,
//! `KrxStatusBar`, and `P1 v2` page-trampoline boilerplate across userland packages.

use crate::{
    KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE, KrxApiTable, KrxStatusBar, Op,
    div_rem_10_u16, sub,
};

#[inline(always)]
pub fn byte_at(s: &[u8], i: usize) -> u8 {
    unsafe { *s.as_ptr().add(i) }
}

#[inline(always)]
pub fn set_byte(s: &mut [u8], i: usize, v: u8) {
    unsafe { core::ptr::write_volatile(s.as_mut_ptr().add(i), v) };
}

#[inline(always)]
pub fn subslice(s: &[u8], a: usize, b: usize) -> &[u8] {
    unsafe { core::slice::from_raw_parts(s.as_ptr().add(a), b.saturating_sub(a)) }
}

#[inline(always)]
pub fn subslice_mut(s: &mut [u8], a: usize, b: usize) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(s.as_mut_ptr().add(a), b.saturating_sub(a)) }
}

#[inline]
pub fn fill_bytes(dst: &mut [u8], val: u8) {
    let p = dst.as_mut_ptr();
    let mut i = 0usize;
    while i < dst.len() {
        unsafe { core::ptr::write_volatile(p.add(i), val) };
        i += 1;
    }
}

#[inline]
pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let cap = dst.len().saturating_sub(off);
    let n = src.len().min(cap);
    let mut i = 0usize;
    while i < n {
        set_byte(dst, off + i, byte_at(src, i));
        i += 1;
    }
    off + n
}

#[inline]
pub fn cstr_slice(s: &[u8]) -> &[u8] {
    let mut i = 0usize;
    while i < s.len() && byte_at(s, i) != 0 {
        i += 1;
    }
    subslice(s, 0, i)
}

/// Hardware-accelerated 32-bit unsigned division via `Op::SysDiv` (`PY32F071 DIV`).
#[inline]
pub fn udiv32(api: &KrxApiTable, n: u32, d: u32) -> u32 {
    if d == 0 {
        return 0;
    }
    api.call_op(Op::SysDiv, n as usize, d as usize, 0) as u32
}

/// Format `u16` in base-10 into `buf[pos..]` with at least `min_digits` characters.
#[inline]
pub fn push_u16_dec(buf: &mut [u8], mut pos: usize, mut v: u16, min_digits: u8) -> usize {
    let mut tmp = [0u8; 5];
    let mut n = 0usize;
    while v > 0 || n == 0 || (n as u8) < min_digits {
        let (q, r) = div_rem_10_u16(v);
        set_byte(&mut tmp, n, b'0' + (r as u8));
        n += 1;
        v = q;
        if n >= 5 {
            break;
        }
    }
    while n > 0 {
        n -= 1;
        if pos < buf.len() {
            set_byte(buf, pos, byte_at(&tmp, n));
            pos += 1;
        }
    }
    pos
}

/// Format fixed-point decimal with 2 fractional digits (e.g. `784` -> `"7.84"`).
#[inline]
pub fn push_fixed2(buf: &mut [u8], mut pos: usize, val: u16) -> usize {
    let (hi, r1) = div_rem_10_u16(val);
    let (whole, r10) = div_rem_10_u16(hi);
    pos = push_u16_dec(buf, pos, whole, 1);
    if pos + 3 <= buf.len() {
        set_byte(buf, pos, b'.');
        set_byte(buf, pos + 1, b'0' + (r10 as u8));
        set_byte(buf, pos + 2, b'0' + (r1 as u8));
        pos += 3;
    }
    pos
}

/// Format signed fixed-point decimal with 1 fractional digit (e.g. `-42` -> `"-4.2"`).
#[inline]
pub fn push_signed_fixed1(buf: &mut [u8], mut pos: usize, val: i16, plus: bool) -> usize {
    let abs_v = if val < 0 {
        if pos < buf.len() {
            set_byte(buf, pos, b'-');
            pos += 1;
        }
        val.wrapping_neg() as u16
    } else {
        if plus && pos < buf.len() {
            set_byte(buf, pos, b'+');
            pos += 1;
        }
        val as u16
    };
    let (whole, frac) = div_rem_10_u16(abs_v);
    pos = push_u16_dec(buf, pos, whole, 1);
    if pos + 2 <= buf.len() {
        set_byte(buf, pos, b'.');
        set_byte(buf, pos + 1, b'0' + (frac as u8));
        pos += 2;
    }
    pos
}

/// Configure a standard titled OS status bar with divider (`0` stack bloat).
#[inline]
pub fn set_status_title(api: &KrxApiTable, title: &[u8]) {
    let mut sb: KrxStatusBar = unsafe { core::mem::zeroed() };
    sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    sb.signal_level = 0xFF;
    let _ = copy_bytes(&mut sb.title, 0, title);
    api.set_status_bar(&sb);
}

/// Encode a `P1 v2` tail-chain return token `(page_id, cmd, arg)` for O(1) stack depth.
#[inline(always)]
pub const fn chain_page(page_id: u8, cmd: u8, arg: u8) -> u32 {
    0x8000_0000 | ((page_id as u32) << 16) | ((cmd as u32) << 8) | (arg as u32)
}

/// Invoke a `P1 v2` demand-paged 2 KiB block with a typed `&mut S` shared state pointer.
#[inline]
pub fn call_paged<S>(api: &KrxApiTable, page_id: u8, st: &mut S, cmd: u8) -> u32 {
    let addr = api.call_op(
        Op::ProcExec,
        sub::proc_exec::PAGED_FAULT as usize,
        page_id as usize,
        0,
    );
    if addr == 0 {
        return 0;
    }
    let f: unsafe extern "C" fn(u32, &KrxApiTable, *mut S) -> u32 =
        unsafe { core::mem::transmute(addr) };
    unsafe { f(cmd as u32, api, st as *mut S) }
}

/// Standard Farad UI 7px inverted keycap box (`gfx::elements::draw_key_badge_box` geometry).
///
/// Exact 1px top/bottom margin around 5px `FONT_TOMTHUMB` glyphs (`baseline = y + 5`),
/// `box_w = measure_text(key, FONT_TOMTHUMB) + 4`, square corners. Returns `box_w`.
#[inline]
pub fn draw_key_badge_box(api: &KrxApiTable, x: i16, y: i16, key: &[u8]) -> i16 {
    let kw = api.measure_text(key, crate::FONT_TOMTHUMB) + 4;
    api.fill_rect(x, y, kw as u8, 7, crate::COLOR_FILL);
    api.draw_text(
        x + 2,
        y + 5,
        key,
        crate::FONT_TOMTHUMB,
        crate::COLOR_CLEAR,
        crate::ALIGN_LEFT,
    );
    kw
}

/// Standard Farad UI keycap badge with right-hand label (`gfx::elements::draw_key_badge`).
#[inline]
pub fn draw_key_badge(api: &KrxApiTable, x: i16, y: i16, key: &[u8], label: &[u8]) {
    let kw = draw_key_badge_box(api, x, y, key);
    if !label.is_empty() {
        api.draw_text(
            x + kw + 2,
            y + 5,
            label,
            crate::FONT_TOMTHUMB,
            crate::COLOR_FILL,
            crate::ALIGN_LEFT,
        );
    }
}

/// Standard Farad UI right-aligned keycap badge (`gfx::elements::draw_key_badge_right`).
#[inline]
pub fn draw_key_badge_right(api: &KrxApiTable, right_x: i16, y: i16, key: &[u8], label: &[u8]) {
    let kw = api.measure_text(key, crate::FONT_TOMTHUMB) + 4;
    let lw = if label.is_empty() {
        0
    } else {
        api.measure_text(label, crate::FONT_TOMTHUMB) + 2
    };
    draw_key_badge(api, right_x - kw - lw, y, key, label);
}
