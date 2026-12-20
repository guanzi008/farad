//! Canonical List Row & Detail Row Elements (`draw_list_row`, `draw_detail_row`).

use super::badge::{CAPSULE_FILL, CAPSULE_ROUND, draw_selection_capsule};
use crate::fonts::mumatrix_regular::FONT as MUMATRIX;
use crate::fonts::tomthumb::FONT as TOMTHUMB;
use crate::icons;
use crate::text;
use crate::{Canvas, Color};

pub const ROW_SELECTED: u8 = 1 << 0;
pub const ROW_CHEVRON: u8 = 1 << 1;
pub const ROW_OUTLINE: u8 = 1 << 2;
pub const ROW_TOGGLE: u8 = 1 << 3;
pub const ROW_TOGGLE_ON: u8 = 1 << 4;
pub const ROW_ARROW_LEFT: u8 = 1 << 5;
pub const ROW_ARROW_RIGHT: u8 = 1 << 6;
pub const ROW_SHORTCUT: u8 = 1 << 7;

#[derive(Clone, Copy)]
pub struct ListRowSpec<'a> {
    pub x: u8,
    pub y: i16,
    pub w: u8,
    pub h: u8,
    pub flags: u8,
    pub title: &'a str,
    pub value: &'a str,
    pub prefix_icon: Option<&'a [u8; 8]>,
    pub icon: Option<&'a [u8; 8]>,
    pub marquee_x: i16,
    pub chevron_dx: i8,
    pub localize_title: bool,
    pub localize_value: bool,
    pub marquee_enabled: bool,
    pub clip_top: i16,
}

impl<'a> ListRowSpec<'a> {
    pub const fn new(x: u8, y: i16, w: u8, h: u8, title: &'a str) -> Self {
        Self {
            x,
            y,
            w,
            h,
            flags: 0,
            title,
            value: "",
            prefix_icon: None,
            icon: None,
            marquee_x: 0,
            chevron_dx: 0,
            localize_title: true,
            localize_value: false,
            marquee_enabled: false,
            clip_top: 0,
        }
    }
}

fn draw_row_right_value(
    canvas: &mut Canvas,
    s: &ListRowSpec<'_>,
    val_str: &str,
    right_edge: i16,
    sw: i16,
    tc: Color,
) {
    let is_outline = (s.flags & ROW_OUTLINE) != 0;
    let arrow_left = (s.flags & ROW_ARROW_LEFT) != 0;
    let arrow_right = (s.flags & ROW_ARROW_RIGHT) != 0;
    // Exact vertical center inside `s.h` (`0..h`): 5 px arrows occupy `y+1..=y+5`
    // (center `y+3`) and 5 px TOMTHUMB glyphs occupy `by-4..=by` (center `by-2`).
    let center_y = s.y + ((s.h as i16 - 1) >> 1);
    let val_right = if is_outline && (arrow_left || arrow_right) {
        let arrow_y = center_y - 3;
        if arrow_right {
            icons::draw_icon_8(canvas, right_edge - 8, arrow_y, icons::ARROW_RIGHT, tc);
        }
        if arrow_left {
            icons::draw_icon_8(
                canvas,
                (right_edge - 18 - sw).max(40),
                arrow_y,
                icons::ARROW_LEFT,
                tc,
            );
        }
        right_edge - 10
    } else {
        right_edge - 3
    };
    text::draw_str(canvas, val_right - sw, center_y + 2, val_str, &TOMTHUMB, tc);
}

fn draw_row_title(
    canvas: &mut Canvas,
    s: &ListRowSpec<'_>,
    prefer_short: bool,
    tx: i16,
    title_max: i16,
    text_dy: i16,
    is_sel: bool,
    tc: Color,
) -> u8 {
    let title_str = if s.localize_title {
        text::localize_scratch(s.title, prefer_short)
    } else {
        s.title
    };
    if is_sel && s.marquee_enabled {
        let avail = (title_max - tx).max(0);
        let overflow = (text::str_width(title_str, &MUMATRIX) - avail).clamp(0, 255) as u8;
        if overflow > 0 {
            text::draw_str_clipped(
                canvas,
                tx,
                title_max,
                s.marquee_x.min(overflow as i16),
                s.y + text_dy,
                title_str,
                &MUMATRIX,
                tc,
            );
            return overflow;
        }
    }
    text::draw_str_ellipsis(
        canvas,
        tx,
        s.y + text_dy,
        title_str,
        &MUMATRIX,
        tc,
        title_max,
    );
    0
}

#[inline(never)]
pub fn draw_list_row(canvas: &mut Canvas, s: &ListRowSpec<'_>) -> u8 {
    let is_sel = (s.flags & ROW_SELECTED) != 0;
    let is_outline = (s.flags & ROW_OUTLINE) != 0;
    let is_toggle = (s.flags & ROW_TOGGLE) != 0;
    let toggle_on = (s.flags & ROW_TOGGLE_ON) != 0;
    let has_chevron = (s.flags & ROW_CHEVRON) != 0;

    let h_i16 = s.h as i16;
    let mut tc = Color::Fill;
    if is_sel {
        let top = s.y.max(s.clip_top);
        let bot = (s.y + h_i16).min(64);
        if bot > top {
            let mut cap_flags = 0u8;
            if !is_outline {
                cap_flags |= CAPSULE_FILL;
            }
            if s.y >= s.clip_top && s.y + h_i16 <= 64 {
                cap_flags |= CAPSULE_ROUND;
            }
            tc =
                draw_selection_capsule(canvas, [s.x, top as u8, s.w, (bot - top) as u8], cap_flags);
        }
    }

    let comfortable = s.h >= 12;
    let icon_dy: i16 = if comfortable { 2 } else { 1 };
    let text_dy: i16 = if s.h >= 13 {
        9
    } else if s.h >= 11 {
        8
    } else {
        7
    };
    let right_edge = (s.x as i16) + (s.w as i16);
    let mut tx = (s.x as i16) + 3;

    for opt in [s.prefix_icon, s.icon] {
        if let Some(bmp) = opt {
            if !core::ptr::eq(bmp, &icons::ICON_NONE) {
                icons::draw_icon_8(canvas, tx, s.y + icon_dy, bmp, tc);
            }
            tx += 11;
        }
    }

    let val_str = if s.value.is_empty() {
        ""
    } else if s.localize_value {
        text::localize_scratch(s.value, true)
    } else {
        s.value
    };
    let sw = if val_str.is_empty() {
        0
    } else {
        text::str_width(val_str, &TOMTHUMB)
    };
    let title_max = if is_toggle {
        right_edge - 19
    } else if has_chevron {
        right_edge - 14
    } else if sw > 0 {
        let pad = if is_outline && (s.flags & (ROW_ARROW_LEFT | ROW_ARROW_RIGHT)) != 0 {
            22
        } else {
            8
        };
        (right_edge - pad - sw).max(36)
    } else {
        right_edge - 3
    };

    let overflow = draw_row_title(canvas, s, sw > 0, tx, title_max, text_dy, is_sel, tc);

    if is_toggle {
        // Modern 14x7 pill toggle switch: crisp rounded track + sliding thumb
        let tx0 = (right_edge - 17).max(0);
        let ty0 = s.y + if comfortable { 3 } else { 2 };
        if ty0 >= 0 && ty0 + 7 <= 64 {
            let x0 = tx0 as u8;
            let y0 = ty0 as u8;
            let bg = if tc == Color::Clear {
                Color::Fill
            } else {
                Color::Clear
            };
            let thumb_dx = if is_sel && s.chevron_dx > 0 {
                ((s.chevron_dx as u8) - 1).min(7)
            } else if toggle_on {
                7
            } else {
                0
            };
            let filled = thumb_dx >= 4;
            canvas.fill_rect(x0 + 1, y0, 12, 7, tc);
            canvas.fill_rect(x0, y0 + 1, 14, 5, tc);
            if !filled {
                canvas.fill_rect(x0 + 1, y0 + 1, 12, 5, bg);
            }
            canvas.fill_rect(
                x0 + 2 + thumb_dx,
                y0 + 2,
                3,
                3,
                if filled { bg } else { tc },
            );
        }
    } else if sw == 0 && has_chevron {
        icons::draw_icon_8(
            canvas,
            right_edge - 10 + (s.chevron_dx as i16),
            s.y + icon_dy + i16::from(comfortable),
            icons::ARROW_RIGHT,
            tc,
        );
    } else if sw > 0 {
        draw_row_right_value(canvas, s, val_str, right_edge, sw, tc);
    }

    overflow
}

#[inline(always)]
pub fn draw_field(canvas: &mut Canvas, x: u8, y: u8, w: u8, h: u8, bg: Color) {
    canvas.fill_rect(x, y, w, h, bg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_none_prefix_reserves_column_without_overlapping_app_icon() {
        let mut canvas = Canvas::new();
        let mut spec = ListRowSpec::new(2, 10, 120, 13, "Radio");
        spec.prefix_icon = Some(&icons::ICON_NONE);
        spec.icon = Some(icons::ICON_APP_RADIO);
        draw_list_row(&mut canvas, &spec);

        // Prefix column x = 5..13 must remain completely blank so caller key badges never collide with `s.icon` at x = 16..24.
        for x in 5..15usize {
            assert_eq!(
                canvas.buffer[1][x] & 0xFC,
                0,
                "app icon bled into prefix slot at x={x}"
            );
        }
        assert!(
            (16..24usize).any(|x| canvas.buffer[1][x] != 0 || canvas.buffer[2][x] != 0),
            "app icon must render in its own column at x=16..24"
        );
    }
}
