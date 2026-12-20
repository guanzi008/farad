//! Display & Graphics System Call Handlers (`Op::GfxDraw`, `Op::GfxText`, domain `0x6`).

use super::{active_canvas_mut, parse_str, ptr_ref, ptr_slice};
use kernel::proc::abi::KrxTextReq;

#[inline(always)]
fn font_from_u8(font_id: u8) -> &'static gfx::GfxFont {
    if font_id == 1 {
        &gfx::fonts::mumatrix_regular::FONT
    } else {
        &gfx::fonts::tomthumb::FONT
    }
}

pub fn system_icon_8(icon_id: u8) -> Option<&'static [u8; 8]> {
    gfx::icons::system_icon(icon_id)
}

#[cfg(all(feature = "filesystem", not(test)))]
static mut ICON_PACK_INO: u16 = 0;
#[cfg(all(feature = "filesystem", not(test)))]
static mut ICON_PACK_BASE: u8 = 0;
#[cfg(all(feature = "filesystem", not(test)))]
static mut ICON_PACK_COUNT: u8 = 0;

#[cfg(all(feature = "filesystem", not(test)))]
fn stream_external_icon(id: u8, out: &mut [u8; 8]) -> bool {
    let ino = unsafe { ICON_PACK_INO };
    if ino < 2 {
        return false;
    }
    let base = unsafe { ICON_PACK_BASE };
    let count = unsafe { ICON_PACK_COUNT };
    let slot = id.wrapping_sub(base);
    if slot >= count {
        return false;
    }
    crate::kern_fs()
        .read_ino_at(ino, 16 + ((slot as usize) << 3), out)
        .unwrap_or(0)
        == 8
}

/// Bind `/sys/icons.icn` (`ICN1`, 8x8 stride=8) for zero-allocation external glyph streaming.
#[cfg(all(feature = "filesystem", not(test)))]
pub fn bind_external_icon_pack<D: kernfs::BlockDevice>(storage: &mut kernfs::KernFS<'_, D>) {
    let mut hdr_buf = [0u8; 16];
    let mut hook: Option<gfx::icons::IconHookFn> = None;
    unsafe {
        ICON_PACK_INO = 0;
        ICON_PACK_BASE = 0;
        ICON_PACK_COUNT = 0;
    }
    if let Ok(ino) = storage.lookup_ino("/sys/icons.icn")
        && storage.read_ino_at(ino, 0, &mut hdr_buf).unwrap_or(0) == 16
    {
        let hdr = gfx::media::IconPackHeader::from_bytes(&hdr_buf);
        if hdr.is_valid() && hdr.record_stride == 8 && hdr.count <= 255 && hdr.base_id <= 255 {
            unsafe {
                ICON_PACK_INO = ino;
                ICON_PACK_BASE = hdr.base_id as u8;
                ICON_PACK_COUNT = hdr.count as u8;
            }
            hook = Some(stream_external_icon);
        }
    }
    gfx::icons::set_icon_hook(hook);
}

#[cfg(any(test, not(feature = "filesystem")))]
#[inline(always)]
pub fn bind_external_icon_pack<D: kernfs::BlockDevice>(_storage: &mut kernfs::KernFS<'_, D>) {}

fn draw_icon(canvas: &mut gfx::Canvas, x: i16, y: i16, icon_id: u8, col: gfx::Color) {
    if icon_id == kernel::proc::abi::KRX_ICON_NONE {
        return;
    }
    let mut ext = [0u8; 8];
    if let Some(bits) = gfx::icons::resolve_icon_8(icon_id, &mut ext) {
        gfx::icons::draw_icon_8(canvas, x, y, bits, col);
    } else if let Some(icon) = kernel::ui::Icon::from_u8(icon_id) {
        gfx::icons::draw_icon(canvas, x, y, icon, col);
    } else {
        gfx::icons::draw_icon_8(canvas, x, y, gfx::icons::FALLBACK_QMARK_8, col);
    }
}

pub unsafe fn draw_text_req(req: *const KrxTextReq) -> i16 {
    let Some(r) = (unsafe { ptr_ref(req) }) else {
        return 0;
    };
    let Some(raw) = (unsafe { parse_str(r.text, r.len as usize) }) else {
        return 0;
    };
    let s = if (r.flags & kernel::proc::abi::KRX_TEXT_LOCALIZE) != 0 {
        gfx::text::localize_scratch(raw, (r.flags & kernel::proc::abi::KRX_TEXT_SHORT) != 0)
    } else {
        raw
    };
    let font = font_from_u8(r.font);
    if (r.flags & kernel::proc::abi::KRX_TEXT_MEASURE) != 0 {
        return gfx::text::str_width(s, font);
    }
    let col = gfx::Color::from_u8(r.color);
    let canvas = active_canvas_mut();
    if (r.flags & kernel::proc::abi::KRX_TEXT_CLIP) != 0 {
        gfx::text::draw_str_max_x(canvas, r.x, r.y, s, font, col, (r.x + r.arg).max(0));
    } else {
        let al = match r.arg & 3 {
            1 => gfx::text::Align::Center,
            2 => gfx::text::Align::Right,
            _ => gfx::text::Align::Left,
        };
        gfx::text::draw_str_align(canvas, r.x, r.y, s, font, col, al);
    }
    0
}

pub unsafe fn op_gfx_draw(a0: usize, a1: usize, a2: usize) -> usize {
    use abi::sub::gfx_draw;
    let canvas = active_canvas_mut();
    let sub = a0 as u8;
    let col_u8 = (a0 >> 8) as u8;
    let extra = (a0 >> 16) as u8;
    let x = a1 as i16;
    let y = (a1 >> 16) as i16;
    let w = a2 as i16;
    let h = (a2 >> 16) as i16;
    let col = gfx::Color::from_u8(col_u8);
    match sub {
        gfx_draw::RECT => canvas.draw_rect_i(x, y, w, h, col),
        gfx_draw::FILL_RECT => canvas.fill_rect_i(x, y, w, h, col),
        gfx_draw::CLR_CORNER => canvas.clear_corners_i(x, y, w, h),
        gfx_draw::CHAR => {
            return gfx::text::draw_char(canvas, x, y, a2 as u8 as char, font_from_u8(extra), col)
                as u16 as usize;
        }
        gfx_draw::ICON => draw_icon(canvas, x, y, a2 as u8, col),
        gfx_draw::CLEAR => canvas.clear(),
        gfx_draw::FB => {
            canvas.mark_all_dirty();
            return canvas.buffer.as_mut_ptr() as usize;
        }
        gfx_draw::BITMAP => {
            let bw = extra;
            let bh = (a0 >> 24) as u8;
            let byte_len = (((bw as usize) + 7) >> 3) * (bh as usize);
            if byte_len > 0
                && let Some(slice) = unsafe { ptr_slice(a2 as *const u8, byte_len) }
            {
                gfx::draw::draw_bitmap(canvas, x, y, bw, bh, slice, col);
            }
        }
        gfx_draw::COMMIT => {
            if col_u8 == 0xFF {
                canvas.mark_all_dirty();
            } else {
                canvas.dirty |= col_u8;
            }
            #[cfg(not(test))]
            if !crate::system::is_headless() {
                crate::kern_hw().lcd.blit(canvas);
            }
        }
        _ => {}
    }
    0
}

pub unsafe fn op_gfx_text(a0: usize, _a1: usize, _a2: usize) -> usize {
    unsafe { draw_text_req(a0 as *const KrxTextReq) as u16 as usize }
}

#[cfg(test)]
mod tests {
    use super::*;
    use abi::Op;

    #[test]
    fn get_framebuffer_marks_all_pages_dirty() {
        let canvas = active_canvas_mut();
        canvas.clear();
        canvas.dirty = 0;
        let fb = unsafe {
            super::super::kern_call(Op::GfxDraw.u32_id(), abi::sub::gfx_draw::FB as usize, 0, 0)
        } as *mut u8;
        assert_eq!(fb, canvas.buffer.as_mut_ptr() as *mut u8);
        assert_eq!(canvas.dirty, 0xFF);

        // Full-frame COMMIT (col_u8 = 0xFF) must re-arm both dirty page mask and x0..x1 spans.
        canvas.dirty = 0;
        let _ = unsafe {
            super::super::kern_call(
                Op::GfxDraw.u32_id(),
                (abi::sub::gfx_draw::COMMIT as usize) | (0xFFusize << 8),
                0,
                0,
            )
        };
        assert_eq!(canvas.dirty, 0xFF);
    }
}
