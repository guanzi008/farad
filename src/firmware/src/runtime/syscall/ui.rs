//! UI & OS Compositor System Call Handlers (`Op::UiModal`, `Op::UiWidget`, domain `0x7`).

use super::{active_canvas_mut, parse_str, ptr_ref, str_or_default};
use kernel::proc::abi::*;

#[inline(always)]
fn modal_mut() -> &'static mut crate::orchestrator::compositor::ModalCompositor {
    crate::orchestrator::compositor::active_modal_mut()
}

pub fn set_tray_icon(icon_id: u8) -> u8 {
    let slot = crate::runtime::native_runner::slot_ref();
    let pid = slot.pid;
    if icon_id == KRX_ICON_NONE {
        crate::orchestrator::status_tray_mut().clear_icon(pid);
        1
    } else if let Some(g) =
        crate::runtime::native_runner::decode_status_glyph(&slot.status_bar, icon_id)
    {
        crate::orchestrator::status_tray_mut().set_glyph(pid, g) as u8
    } else {
        0
    }
}

unsafe fn show_modal_req(req: *const KrxModalReq) {
    let Some(r) = (unsafe { ptr_ref(req) }) else {
        return;
    };
    if r.kind == 3 {
        let opts_len = (r.m_len as usize) | ((r.o_len as usize) << 8);
        let t_str = unsafe { str_or_default(r.title, r.t_len as usize, "Select") };
        if let Some(raw) = unsafe { super::ptr_slice(r.msg, opts_len) }
            && raw
                .iter()
                .all(|&b| b == 0 || b.wrapping_sub(0x20) <= (0x7E - 0x20))
        {
            let opts = unsafe { core::str::from_utf8_unchecked(raw) };
            modal_mut().show_sheet(r.tag, t_str, opts, r.max_len as usize, r.c_len != 0);
        }
        return;
    }
    utils::static_bytes!(
        static DEFS = b"Notice\0\0\0\0Confirm\0\0OK\0CANCEL\0";
    );
    unsafe fn pick_str<'a>(p: *const u8, len: u8, idx: u8) -> &'a str {
        unsafe { str_or_default(p, len as usize, utils::format::nth_cstr(&DEFS, idx)) }
    }
    let base = u8::from(r.kind != 0) * 4;
    let title = unsafe { pick_str(r.title, r.t_len, base) };
    let msg = unsafe { pick_str(r.msg, r.m_len, base + 1) };
    let ok = unsafe { pick_str(r.ok, r.o_len, base + 2) };
    let cancel = unsafe { pick_str(r.cancel, r.c_len, base + 3) };
    modal_mut().show_confirm_copied(r.tag, title, msg, ok, cancel);
}

unsafe fn widget_str(p: *const u8, len: u16) -> &'static str {
    unsafe { parse_str(p, len as usize) }.unwrap_or("")
}

/// Smooth toggle-thumb slide state for the active selected menu row: `(row_y, thumb_pos 0..=7)`.
static mut TOGGLE_ANIM_Y: i16 = 0;
static mut TOGGLE_ANIM_POS: u8 = 0;

unsafe fn draw_menu_item_widget(canvas: &mut gfx::Canvas, d: &KrxWidget) {
    use gfx::elements::*;
    let row_h = if d.h >= 12 { 13 } else { 10 };
    let s0 = unsafe { widget_str(d.p0, d.len0) };
    let s1 = unsafe { widget_str(d.p1, d.len1) };
    let is_sel = (d.a & ROW_SELECTED) != 0;
    let is_toggle = (d.a & ROW_TOGGLE) != 0;
    let chevron_dx = if is_toggle && is_sel {
        let target = if (d.a & ROW_TOGGLE_ON) != 0 { 7u8 } else { 0u8 };
        unsafe {
            if d.extra == 0 || TOGGLE_ANIM_Y != d.y {
                TOGGLE_ANIM_Y = d.y;
                TOGGLE_ANIM_POS = target;
            } else if TOGGLE_ANIM_POS < target {
                TOGGLE_ANIM_POS = (TOGGLE_ANIM_POS + 2).min(target);
            } else if TOGGLE_ANIM_POS > target {
                TOGGLE_ANIM_POS = TOGGLE_ANIM_POS.saturating_sub(2);
            }
            (TOGGLE_ANIM_POS + 1) as i8
        }
    } else if is_sel && d.extra != 0 {
        let phase = ((d.extra >> 1) & 3) as i8;
        if phase == 3 { 1 } else { phase }
    } else {
        0
    };
    let mut ext = [0u8; 8];
    let mut spec = ListRowSpec::new(2, d.y, 120, row_h, s0);
    spec.flags = d.a;
    spec.value = s1;
    spec.icon = if d.b != 0 {
        gfx::icons::resolve_icon_8(d.b, &mut ext)
    } else {
        None
    };
    spec.chevron_dx = chevron_dx;
    draw_list_row(canvas, &spec);
}

pub unsafe fn op_ui_widget(a0: usize, a1: usize, _a2: usize) -> usize {
    if a0 as u8 != KRX_WIDGET_MENU_ITEM {
        return ::abi::Status::Unsupported.to_raw();
    }
    let Some(d) = (unsafe { ptr_ref(a1 as *const KrxWidget) }) else {
        return ::abi::Status::InvalidArg.to_raw();
    };
    unsafe { draw_menu_item_widget(active_canvas_mut(), d) };
    0
}

pub unsafe fn op_ui_modal(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::ui_modal;
    match a0 as u8 {
        ui_modal::SHOW => {
            unsafe { show_modal_req(a1 as *const KrxModalReq) };
            0
        }
        ui_modal::TOAST => {
            let msg_str = unsafe { str_or_default(a1 as *const u8, (a2 as u8) as usize, "") };
            if !msg_str.is_empty() {
                modal_mut().show_toast(msg_str, (a2 >> 16) as u16);
            }
            0
        }
        ui_modal::GET_TEXT => 0,
        ui_modal::SET_BAR => {
            if a1 == 0 || super::guest_range_valid(a1, 64, false) {
                crate::runtime::native_runner::set_slot_status_bar(a1 as *const KrxStatusBar);
                1
            } else {
                0
            }
        }
        ui_modal::GET_BAR => {
            if super::guest_range_valid(a1, 64, true) {
                crate::runtime::native_runner::get_slot_status_bar(a1 as *mut KrxStatusBar);
            }
            0
        }
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}
