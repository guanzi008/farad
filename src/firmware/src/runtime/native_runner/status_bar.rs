//! KRX Foreground App Custom Status Bar & Glyph Decoding.

use super::{NativeExecSlot, active_native_app_name, slot_mut, slot_ref};
use kernel::app::StatusBarConfig;

fn c_str_to_str(buf: &[u8]) -> Option<&str> {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    (len > 0)
        .then(|| utils::format::ascii_str(&buf[..len]))
        .flatten()
}

pub(super) fn apply_slot_status_bar<'a>(
    slot: &'a NativeExecSlot,
    status_bar: &mut StatusBarConfig<'a>,
) {
    *status_bar = StatusBarConfig::new(active_native_app_name());
    if slot.status_bar_has_custom {
        let sb = &slot.status_bar;
        let visible = (sb.flags & kernel::proc::abi::KRX_STATUS_VISIBLE) != 0;
        let mut partial = (sb.flags & kernel::proc::abi::KRX_STATUS_PARTIAL) != 0;
        let show_divider = (sb.flags & kernel::proc::abi::KRX_STATUS_DIVIDER) != 0;
        let signal_level = if (sb.flags & kernel::proc::abi::KRX_STATUS_HAS_SIGNAL) != 0 {
            Some(sb.signal_level)
        } else {
            None
        };
        if (sb.flags & kernel::proc::abi::KRX_STATUS_CUSTOM_TITLE) != 0 {
            status_bar.title = c_str_to_str(&sb.title);
        }
        if visible && !show_divider && status_bar.title.is_none() && signal_level.is_none() {
            partial = true;
        }
        status_bar.visible = visible;
        status_bar.partial = partial;
        status_bar.show_divider = show_divider;
        status_bar.signal_level = signal_level;
        status_bar.left_badge = c_str_to_str(&sb.badge);
        status_bar.center_text = c_str_to_str(&sb.center);
    }
}

/// Decode active KRX custom status-bar icon IDs into stack-local glyph buffers (saving ~80 B static BSS).
pub(crate) fn apply_slot_status_icons(
    left_out: &mut [kernel::ui::StatusGlyph],
    center_out: &mut [kernel::ui::StatusGlyph],
) -> (usize, usize, bool) {
    let slot = slot_ref();
    if slot.status_bar_has_custom {
        let sb = &slot.status_bar;
        let ln = decode_icon_list(sb, &sb.left_icons, sb.left_icon_count, left_out) as usize;
        let cn = decode_icon_list(sb, &sb.center_icons, sb.center_icon_count, center_out) as usize;
        return (ln, cn, true);
    }
    (0, 0, false)
}

pub(crate) fn decode_status_glyph(
    sb: &kernel::proc::abi::KrxStatusBar,
    id: u8,
) -> Option<kernel::ui::StatusGlyph> {
    if id == kernel::proc::abi::KRX_ICON_CUSTOM_0 {
        Some(kernel::ui::StatusGlyph::Custom(sb.custom_icon_0))
    } else if id == kernel::proc::abi::KRX_ICON_CUSTOM_1 {
        Some(kernel::ui::StatusGlyph::Custom(sb.custom_icon_1))
    } else {
        kernel::ui::Icon::from_u8(id).map(kernel::ui::StatusGlyph::Builtin)
    }
}

fn decode_icon_list(
    sb: &kernel::proc::abi::KrxStatusBar,
    icons: &[u8],
    count: u8,
    out: &mut [kernel::ui::StatusGlyph],
) -> u8 {
    let mut n = 0;
    let limit = (count as usize).min(4).min(out.len());
    for &id in &icons[..limit] {
        if let Some(glyph) = decode_status_glyph(sb, id) {
            out[n] = glyph;
            n += 1;
        }
    }
    n as u8
}

pub fn set_slot_status_bar(sb: *const kernel::proc::abi::KrxStatusBar) {
    let slot = slot_mut();
    if sb.is_null() {
        slot.status_bar_has_custom = false;
    } else {
        unsafe {
            core::ptr::copy_nonoverlapping(
                sb as *const u8,
                &mut slot.status_bar as *mut kernel::proc::abi::KrxStatusBar as *mut u8,
                64,
            );
        }
        slot.status_bar_has_custom = true;
        if slot.status_bar.tray_icon_id != 0 {
            super::super::syscall::ui::set_tray_icon(slot.status_bar.tray_icon_id);
        }
    }
}

pub fn get_slot_status_bar(out_sb: *mut kernel::proc::abi::KrxStatusBar) {
    if !out_sb.is_null() {
        let slot = slot_ref();
        let src = if slot.status_bar_has_custom {
            &slot.status_bar
        } else {
            &kernel::proc::abi::KrxStatusBar::EMPTY
        };
        unsafe {
            core::ptr::copy_nonoverlapping(
                src as *const kernel::proc::abi::KrxStatusBar as *const u8,
                out_sb as *mut u8,
                64,
            );
        }
    }
}
