"""Photorealistic GNOME-styled Cairo builders for real Quansheng handset families.

Each variant has its own sculpted body silhouette, authentic ST7565/1.44" display aspect ratio,
distinct acoustic grille, molded bevels, and accurate factory keypad legend:
  • UV-K1(8) Transparent ("Mini Kong") — clear polycarbonate shell, visible green PCB glow, blue V-notch knob
  • UV-K5 (Diagonal Grille) — angular matte-black shell, octagonal speaker island, angled M/EXIT keys
  • UV-K5(99) Charcoal & Red — flared cheek-ribbed armor, stepped narrow keypad skirt, 4-slat speaker
  • Quansheng UV-5R Plus — all-black knob, cobalt-blue LCD, orange M / blue EXIT, 6×7 dot-matrix grille
  • Quansheng UV-K10 Pro — slate-blue exoskeleton, cyan antenna collar, dual top knobs, titanium fascia, A/B V/M Band
"""

from __future__ import annotations

import math
from typing import Any

from ..lcd import LcdSettings, _lcd_colors_norm
from ..paint import clamp1, paint_brushed_metal_grain, round_rect
from .catalog import K1_MATRIX, K5_99_MATRIX, K5_BOTTOM_MATRIX, K10_PRO_MATRIX
from .parts import (
    draw_k1_side_shroud,
    draw_k5_side_shroud,
    draw_k10_logo_badge,
    draw_pango_text,
    draw_quansheng_logo,
)
from .spec import HandsetSpec


def _draw_tapered_antenna(
    cr: Any,
    ax: float,
    by: float,
    *,
    stubby: bool = False,
    label: str = "",
    cyan_collar: bool = False,
) -> None:
    import cairo

    pat_ant = cairo.LinearGradient(ax - 24, 0, ax + 24, 0)
    pat_ant.add_color_stop_rgb(0.0, 0.07, 0.075, 0.085)
    pat_ant.add_color_stop_rgb(0.30, 0.28, 0.29, 0.31)
    pat_ant.add_color_stop_rgb(0.62, 0.16, 0.17, 0.19)
    pat_ant.add_color_stop_rgb(1.0, 0.05, 0.055, 0.065)
    cr.set_source(pat_ant)
    if stubby:
        round_rect(cr, ax - 20.5, 2.0, 41.0, by + 4.0, 5.0)
        cr.fill()
        round_rect(cr, ax - 23.5, by - 20.0, 47.0, 24.0, 4.0)
        cr.fill()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.38)
        cr.set_line_width(1.0)
        for ry in (by - 15.0, by - 9.0):
            cr.move_to(ax - 22.5, ry)
            cr.line_to(ax + 22.5, ry)
            cr.stroke()
        round_rect(cr, ax - 9.5, 5.0, 19.0, 22.0, 4.0)
        cr.set_source_rgba(0.03, 0.035, 0.045, 0.56)
        cr.fill()
        if label:
            draw_pango_text(cr, label, ax, 16.0, font_desc="Adwaita Sans Bold 8.2", rgba=(0.74, 0.76, 0.80, 0.54), halign="center")
    else:
        # Authentic Quansheng U/V rubber antenna boot + molded SMA base collar
        cr.new_path()
        cr.move_to(ax - 22.0, by - 7.0)
        cr.line_to(ax - 20.5, 2.0)
        cr.line_to(ax + 20.5, 2.0)
        cr.line_to(ax + 22.0, by - 7.0)
        cr.close_path()
        cr.fill()

        # Subtle embossed vertical "U/V" rib on antenna boot (visible in studio photos)
        cr.save()
        cr.translate(ax, by * 0.42)
        cr.rotate(-math.pi * 0.5)
        draw_pango_text(
            cr, "U/V", 0.0, 0.0,
            font_desc="Adwaita Sans Bold 7.8", rgba=(0.03, 0.035, 0.045, 0.48), halign="center", valign="center",
        )
        cr.restore()

        # Molded cylindrical SMA base collar seated on the top deck
        round_rect(cr, ax - 24.5, by - 11.0, 49.0, 14.0, 3.0)
        if cyan_collar:
            pat_c = cairo.LinearGradient(ax - 24.5, 0, ax + 24.5, 0)
            pat_c.add_color_stop_rgb(0.0, 0.05, 0.44, 0.70)
            pat_c.add_color_stop_rgb(0.36, 0.22, 0.82, 0.99)
            pat_c.add_color_stop_rgb(0.70, 0.10, 0.60, 0.86)
            pat_c.add_color_stop_rgb(1.0, 0.04, 0.36, 0.60)
            cr.set_source(pat_c)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.24)
            cr.set_line_width(0.8)
            cr.stroke()
        else:
            pat_b = cairo.LinearGradient(ax - 24.5, 0, ax + 24.5, 0)
            pat_b.add_color_stop_rgb(0.00, 0.05, 0.055, 0.065)
            pat_b.add_color_stop_rgb(0.30, 0.23, 0.24, 0.265)
            pat_b.add_color_stop_rgb(0.65, 0.125, 0.13, 0.148)
            pat_b.add_color_stop_rgb(1.00, 0.04, 0.045, 0.055)
            cr.set_source(pat_b)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
            cr.set_line_width(0.75)
            cr.stroke()
            # Crisp dark seam groove between rubber boot and SMA base collar
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.62)
            cr.set_line_width(1.1)
            cr.move_to(ax - 22.5, by - 10.6)
            cr.line_to(ax + 22.5, by - 10.6)
            cr.stroke()


def _draw_v_notch_knob(
    cr: Any,
    kx: float,
    by: float,
    accent: tuple[float, float, float] | None,
    *,
    width: float = 60.0,
) -> None:
    """Authentic Quansheng rotary knob with V-notch cap (orange, blue, or all-black)."""
    import cairo

    hw = width * 0.5
    pat_kb = cairo.LinearGradient(kx - hw, 0, kx + hw, 0)
    pat_kb.add_color_stop_rgb(0.00, 0.05, 0.055, 0.065)
    pat_kb.add_color_stop_rgb(0.28, 0.27, 0.285, 0.31)
    pat_kb.add_color_stop_rgb(0.62, 0.14, 0.15, 0.17)
    pat_kb.add_color_stop_rgb(1.00, 0.04, 0.045, 0.055)
    cr.set_source(pat_kb)
    round_rect(cr, kx - hw, by - 31.0, width, 35.0, 6.0)
    cr.fill_preserve()
    cr.save()
    cr.clip_preserve()
    for dx_f in (-20.0, -12.0, -4.0, 4.0, 12.0, 20.0):
        round_rect(cr, kx + dx_f - 1.7, by - 28.0, 3.4, 24.0, 1.3)
        cr.set_source_rgba(0.015, 0.018, 0.024, 0.65)
        cr.fill()
    cr.restore()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
    cr.set_line_width(0.8)
    cr.stroke()

    if accent is not None:
        ar, ag, ab = accent
        pat_o = cairo.LinearGradient(kx - hw, by - 42.0, kx + hw, by - 22.0)
        pat_o.add_color_stop_rgb(0.00, ar * 0.78, ag * 0.66, ab * 0.62)
        pat_o.add_color_stop_rgb(0.32, clamp1(ar * 1.12), clamp1(ag * 1.18), clamp1(ab * 1.24))
        pat_o.add_color_stop_rgb(0.70, ar * 0.94, ag * 0.88, ab * 0.84)
        pat_o.add_color_stop_rgb(1.00, ar * 0.66, ag * 0.52, ab * 0.48)
        cr.set_source(pat_o)
        round_rect(cr, kx - hw + 1.0, by - 42.0, width - 2.0, 12.8, 5.0)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 0.98, 0.94, 0.30)
        cr.set_line_width(0.75)
        cr.stroke()
        cr.set_source(pat_o)
        cr.new_path()
        cr.move_to(kx - 7.5, by - 31.5)
        cr.line_to(kx + 7.5, by - 31.5)
        cr.line_to(kx + 3.2, by - 15.0)
        cr.line_to(kx - 3.2, by - 15.0)
        cr.close_path()
        cr.fill()
        round_rect(cr, kx - hw + 4.5, by - 26.5, 6.5, 11.0, 2.2)
        round_rect(cr, kx + hw - 11.0, by - 26.5, 6.5, 11.0, 2.2)
        cr.fill()
    else:
        # Classic all-black UV-5R knurled rotary knob
        round_rect(cr, kx - hw + 2.0, by - 39.0, width - 4.0, 10.0, 4.5)
        cr.set_source(pat_kb)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
        cr.set_line_width(0.8)
        cr.stroke()
        cr.set_source_rgba(0.02, 0.02, 0.03, 0.72)
        for dx in (-20.0, -12.0, -4.0, 4.0, 12.0, 20.0):
            round_rect(cr, kx + dx - 2.0, by - 28.0, 4.0, 22.0, 1.5)
            cr.fill()


def _draw_right_shoulder_ear(cr: Any, bx: float, by: float, bw: float, rgb: tuple[float, float, float]) -> None:
    import cairo

    cr.new_path()
    cr.move_to(bx + bw - 22.0, by + 8.0)
    cr.line_to(bx + bw - 22.0, by - 13.0)
    cr.curve_to(bx + bw - 13.0, by - 15.0, bx + bw - 10.0, by - 35.0, bx + bw - 6.0, by - 40.0)
    cr.line_to(bx + bw + 1.5, by - 40.0)
    cr.curve_to(bx + bw + 4.5, by - 38.0, bx + bw + 4.0, by - 14.0, bx + bw + 2.0, by + 10.0)
    cr.close_path()
    pat = cairo.LinearGradient(bx + bw - 22.0, by - 40.0, bx + bw + 4.0, by + 10.0)
    pat.add_color_stop_rgb(0.0, clamp1(rgb[0] * 1.45), clamp1(rgb[1] * 1.45), clamp1(rgb[2] * 1.45))
    pat.add_color_stop_rgb(0.55, rgb[0], rgb[1], rgb[2])
    pat.add_color_stop_rgb(1.0, rgb[0] * 0.62, rgb[1] * 0.62, rgb[2] * 0.62)
    cr.set_source(pat)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
    cr.set_line_width(0.85)
    cr.stroke()


def _draw_lcd_bezel(
    cr: Any,
    lz_x: int,
    lz_y: int,
    lz_w: int,
    lz_h: int,
    lcd_st: LcdSettings,
    *,
    radius: float = 7.0,
    chamfer: float = 5.0,
    glow_alpha: float = 0.20,
) -> tuple[int, int, int, int]:
    """Draw a recessed multi-layer GNOME-grade LCD bezel and return the inner pixel rect."""
    import cairo

    round_rect(cr, lz_x - chamfer, lz_y - chamfer, lz_w + chamfer * 2, lz_h + chamfer * 2, radius + 3.0)
    pat_ch = cairo.LinearGradient(lz_x, lz_y - chamfer, lz_x, lz_y + lz_h + chamfer)
    pat_ch.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.56)
    pat_ch.add_color_stop_rgba(0.5, 0.0, 0.0, 0.0, 0.16)
    pat_ch.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.18)
    cr.set_source(pat_ch)
    cr.fill()

    round_rect(cr, lz_x, lz_y, lz_w, lz_h, radius)
    pat_l = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.65, lz_y + lz_h)
    pat_l.add_color_stop_rgb(0.0, 0.09, 0.095, 0.11)
    pat_l.add_color_stop_rgb(0.42, 0.038, 0.042, 0.052)
    pat_l.add_color_stop_rgb(1.0, 0.022, 0.025, 0.032)
    cr.set_source(pat_l)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.20)
    cr.set_line_width(0.95)
    cr.stroke()

    if lcd_st.backlight_glow and lcd_st.backlight > 0:
        bg_c, _, _, _ = _lcd_colors_norm(lcd_st)
        cr.set_source_rgba(bg_c[0], bg_c[1], bg_c[2], glow_alpha)
        round_rect(cr, lz_x + 4, lz_y + 4, lz_w - 8, lz_h - 8, max(3.0, radius - 2.0))
        cr.set_line_width(2.2)
        cr.stroke()

    # Balanced glossy black bezel margins matching studio UV-K5 / UV-K6 / UV-5R Plus hardware
    return (lz_x + 10, lz_y + 9, lz_w - 20, lz_h - 20)


# =============================================================================
# 1. Quansheng UV-K1 Mini-Kong (Transparent & Matte Black Polymer — `media_1795271390597`)
# =============================================================================
def build_k1_clear(
    rend: Any, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec, *, transparent: bool = True
) -> None:
    """
    Studio-grade Quansheng UV-K1 'Mini Kong' family matched to real studio photos:
      • `k1-polymer`: Satin gunmetal-grey front fascia framed by matte-black rails + blue V-notch knob
      • `k1-orange` (`UV-K1s`): Vibrant safety-orange fascia framed by matte-black rails + orange V-notch knob
      • `k1-clear`: Crystal-clear polycarbonate shell, gold SMA brass nut, visible emerald-green PCB behind top brow
        & clear `Mini Kong` / `MIC` pills, satin silver-grey keypad insert plate + blue V-notch knob
    """
    import cairo

    is_orange = spec.id == "k1-orange"
    bx, by, bw, bh = 28.0, 62.0, W - 52.0, H - 76.0  # bw=276, bh=464
    rend._body_bx = bx
    rend._side_specs = [
        ("ptt", bx - 5.5, by + 58.0, 8.5, 108.0, True, 0),
        ("side1", bx - 4.5, by + 186.0, 7.5, 32.0, False, 0),
        ("side2", bx - 4.5, by + 228.0, 7.5, 32.0, False, 0),
    ]
    for kn, sx, sy, sw, sh, _p, _d in rend._side_specs:
        rend.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

    round_rect(back_cr, bx + 4.0, by + 10.0, bw, bh, 16.0)
    back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.44)
    back_cr.fill()
    draw_k1_side_shroud(back_cr, bx, by, bh, rend._side_specs)

    round_rect(back_cr, bx + bw - 6.0, by + 52.0, 13.0, bh - 122.0, 5.5)
    pat_rc = cairo.LinearGradient(bx + bw - 6.0, 0, bx + bw + 7.0, 0)
    if transparent:
        pat_rc.add_color_stop_rgba(0.0, 0.56, 0.60, 0.64, 0.85)
        pat_rc.add_color_stop_rgba(0.55, 0.90, 0.93, 0.96, 0.90)
        pat_rc.add_color_stop_rgba(1.0, 0.48, 0.52, 0.56, 0.85)
    else:
        pat_rc.add_color_stop_rgb(0.0, 0.04, 0.045, 0.055)
        pat_rc.add_color_stop_rgb(0.55, 0.16, 0.17, 0.19)
        pat_rc.add_color_stop_rgb(1.0, 0.05, 0.055, 0.065)
    back_cr.set_source(pat_rc)
    back_cr.fill()

    ax = bx + 50.0
    _draw_tapered_antenna(cr, ax, by, stubby=True, label="A1")
    if transparent:
        round_rect(cr, ax - 15.0, by - 5.0, 30.0, 9.0, 2.5)
        pat_br = cairo.LinearGradient(ax - 15.0, 0, ax + 15.0, 0)
        pat_br.add_color_stop_rgb(0.0, 0.58, 0.44, 0.12)
        pat_br.add_color_stop_rgb(0.45, 0.92, 0.78, 0.30)
        pat_br.add_color_stop_rgb(1.0, 0.52, 0.38, 0.10)
        cr.set_source(pat_br)
        cr.fill()
    rend.register_volume_knob(
        bx + bw - 54.0,
        by - 42.0,
        58.0,
        46.0,
        style="v-notch",
        accent=spec.accent,
    )

    tx = bx + bw * 0.50
    rend._torch_anchor = (tx, by - 2.0, False)
    rend.hitboxes["_torch"] = (tx - 18.0, by - 16.0, 36.0, 20.0)
    rend._led_anchor = (bx + 78.0, by - 7.5, 18.0, 8.5, True)

    round_rect(cr, bx, by, bw, bh, 16.0)
    pat_cl = cairo.LinearGradient(bx, by, bx + bw, by)
    if transparent:
        pat_cl.add_color_stop_rgba(0.00, 0.88, 0.92, 0.96, 0.46)
        pat_cl.add_color_stop_rgba(0.06, 0.96, 0.98, 1.00, 0.34)
        pat_cl.add_color_stop_rgba(0.16, 0.82, 0.86, 0.90, 0.20)
        pat_cl.add_color_stop_rgba(0.50, 0.62, 0.68, 0.74, 0.16)
        pat_cl.add_color_stop_rgba(0.84, 0.82, 0.86, 0.90, 0.20)
        pat_cl.add_color_stop_rgba(0.94, 0.96, 0.98, 1.00, 0.34)
        pat_cl.add_color_stop_rgba(1.00, 0.84, 0.88, 0.92, 0.46)
        cr.set_source(pat_cl)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.74)
        cr.set_line_width(1.3)
        cr.stroke()
    else:
        pat_cl.add_color_stop_rgb(0.00, 0.14, 0.145, 0.16)
        pat_cl.add_color_stop_rgb(0.05, 0.24, 0.25, 0.27)
        pat_cl.add_color_stop_rgb(0.14, 0.115, 0.12, 0.135)
        pat_cl.add_color_stop_rgb(0.50, 0.095, 0.10, 0.112)
        pat_cl.add_color_stop_rgb(0.86, 0.115, 0.12, 0.135)
        pat_cl.add_color_stop_rgb(0.95, 0.23, 0.24, 0.26)
        pat_cl.add_color_stop_rgb(1.00, 0.12, 0.125, 0.14)
        cr.set_source(pat_cl)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
        cr.set_line_width(1.0)
        cr.stroke()

    if transparent:
        cr.save()
        round_rect(cr, bx + 4.0, by + 4.0, bw - 8.0, bh - 8.0, 13.0)
        cr.clip()
        round_rect(cr, bx + 18.0, by + 10.0, bw - 36.0, 236.0, 10.0)
        pat_pcb = cairo.LinearGradient(bx + 18.0, by + 10.0, bx + bw - 18.0, by + 246.0)
        pat_pcb.add_color_stop_rgba(0.0, 0.09, 0.44, 0.24, 0.62)
        pat_pcb.add_color_stop_rgba(0.5, 0.07, 0.36, 0.20, 0.56)
        pat_pcb.add_color_stop_rgba(1.0, 0.06, 0.30, 0.16, 0.52)
        cr.set_source(pat_pcb)
        cr.fill()
        round_rect(cr, bx + 20.0, by + 236.0, bw - 40.0, bh - 252.0, 10.0)
        cr.set_source_rgba(0.18, 0.22, 0.25, 0.26)
        cr.fill()
        for vx, vy in ((bx + 30.0, by + 34.0), (bx + bw - 30.0, by + 34.0), (bx + 26.0, by + 188.0), (bx + bw - 26.0, by + 188.0)):
            cr.new_path()
            cr.arc(vx, vy, 2.8, 0, 2 * math.pi)
            cr.set_source_rgba(0.88, 0.76, 0.36, 0.65)
            cr.fill()
        for rx_c in (bx + 7.0, bx + bw - 12.5):
            round_rect(cr, rx_c, by + 22.0, 5.5, bh - 44.0, 2.5)
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.44)
            cr.fill()
        cr.restore()
    else:
        # Sculpted front fascia inset inside matte-black side rails: calm satin gunmetal (`02.jpg`) or safety-orange (`06.jpg`)
        fx_i, fy_i, fw_i, fh_i = bx + 11.0, by + 4.0, bw - 22.0, bh - 10.0
        round_rect(cr, fx_i, fy_i, fw_i, fh_i, 12.0)
        pat_f = cairo.LinearGradient(fx_i, fy_i, fx_i, fy_i + fh_i)
        if is_orange:
            pat_f.add_color_stop_rgb(0.00, 0.99, 0.46, 0.11)
            pat_f.add_color_stop_rgb(0.25, 0.95, 0.40, 0.06)
            pat_f.add_color_stop_rgb(0.80, 0.91, 0.37, 0.05)
            pat_f.add_color_stop_rgb(1.00, 0.80, 0.30, 0.04)
        else:
            pat_f.add_color_stop_rgb(0.00, 0.44, 0.46, 0.50)
            pat_f.add_color_stop_rgb(0.25, 0.38, 0.40, 0.44)
            pat_f.add_color_stop_rgb(0.80, 0.34, 0.36, 0.40)
            pat_f.add_color_stop_rgb(1.00, 0.28, 0.30, 0.34)
        cr.set_source(pat_f)
        cr.fill_preserve()
        cr.save()
        cr.clip_preserve()
        # Soft side bevel rolloff along left & right edges of the molded fascia
        for sx0, sx1, rev in ((fx_i, fx_i + 14.0, False), (fx_i + fw_i - 14.0, fx_i + fw_i, True)):
            pat_e = cairo.LinearGradient(sx0, 0, sx1, 0)
            if not rev:
                pat_e.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.28)
                pat_e.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.10)
                pat_e.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0)
            else:
                pat_e.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0)
                pat_e.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.10)
                pat_e.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.30)
            cr.set_source(pat_e)
            cr.rectangle(sx0, fy_i, 14.0, fh_i)
            cr.fill()
        cr.restore()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 if is_orange else 0.16)
        cr.set_line_width(0.95)
        cr.stroke()

    np_x, np_y, np_w, np_h = bx + 42.0, by + 11.0, bw - 84.0, 26.0
    round_rect(cr, np_x, np_y, np_w, np_h, 4.0)
    cr.set_source_rgb(0.04, 0.045, 0.055)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.26 if transparent else 0.14)
    cr.set_line_width(0.9)
    cr.stroke()
    draw_quansheng_logo(cr, np_x + np_w * 0.5, np_y + np_h * 0.52, scale=0.88)

    lz_w, lz_h = 192, 142
    lz_x = int(bx + (bw - lz_w) * 0.5)
    lz_y = int(by + 45)
    round_rect(cr, lz_x - 6.0, lz_y - 6.0, lz_w + 12.0, lz_h + 12.0, 12.0)
    if transparent:
        cr.set_source_rgba(0.92, 0.95, 0.98, 0.44)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.68)
        cr.set_line_width(1.1)
        cr.stroke()
    else:
        pat_ch = cairo.LinearGradient(lz_x, lz_y - 6.0, lz_x, lz_y + lz_h + 6.0)
        pat_ch.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.52)
        pat_ch.add_color_stop_rgba(0.6, 0.0, 0.0, 0.0, 0.14)
        pat_ch.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.26)
        cr.set_source(pat_ch)
        cr.fill()

    round_rect(cr, lz_x, lz_y, lz_w, lz_h, 9.0)
    pat_kl = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.6, lz_y + lz_h)
    pat_kl.add_color_stop_rgb(0.0, 0.085, 0.09, 0.105)
    pat_kl.add_color_stop_rgb(0.38, 0.032, 0.036, 0.044)
    pat_kl.add_color_stop_rgb(1.0, 0.018, 0.020, 0.026)
    cr.set_source(pat_kl)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.20)
    cr.set_line_width(0.95)
    cr.stroke()

    pad_x, pad_top, pad_bot = 12, 11, 13
    act_x, act_y = lz_x + pad_x, lz_y + pad_top
    act_w, act_h = lz_w - pad_x * 2, lz_h - pad_top - pad_bot
    if lcd_st.backlight_glow and lcd_st.backlight > 0:
        bg_c, _, _, _ = _lcd_colors_norm(lcd_st)
        cr.set_source_rgba(bg_c[0], bg_c[1], bg_c[2], 0.16)
        round_rect(cr, act_x - 2.0, act_y - 2.0, act_w + 4.0, act_h + 4.0, 3.5)
        cr.set_line_width(2.0)
        cr.stroke()
    rend._lcd_rect = (act_x, act_y, act_w, act_h)

    my = lz_y + lz_h + 10.0
    for px, pw, txt, fsz in ((bx + 26.0, 134.0, "Mini Kong", 9.0), (bx + bw - 82.0, 56.0, "MIC", 8.2)):
        round_rect(cr, px, my, pw, 20.0, 5.5)
        pat_pill = cairo.LinearGradient(px, my, px, my + 20.0)
        if transparent:
            pat_pill.add_color_stop_rgba(0.0, 0.94, 0.98, 0.96, 0.36)
            pat_pill.add_color_stop_rgba(1.0, 0.72, 0.84, 0.78, 0.26)
            cr.set_source(pat_pill)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.68)
            txt_rgba = (0.94, 0.97, 0.96, 0.88)
        elif is_orange:
            pat_pill.add_color_stop_rgb(0.0, 0.20, 0.21, 0.23)
            pat_pill.add_color_stop_rgb(1.0, 0.12, 0.125, 0.14)
            cr.set_source(pat_pill)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
            txt_rgba = (0.64, 0.66, 0.70, 0.88)
        else:
            pat_pill.add_color_stop_rgb(0.0, 0.26, 0.28, 0.31)
            pat_pill.add_color_stop_rgb(1.0, 0.18, 0.195, 0.22)
            cr.set_source(pat_pill)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.16)
            txt_rgba = (0.14, 0.15, 0.17, 0.84)
        cr.set_line_width(0.95)
        cr.stroke()
        draw_pango_text(cr, txt, px + pw * 0.5, my + 10.0, font_desc=f"Adwaita Sans Bold {fsz}", rgba=txt_rgba, halign="center", valign="center")

    cr.new_path()
    cr.arc(bx + bw - 54.0, my + 26.0, 2.8, 0, 2 * math.pi)
    cr.set_source_rgb(0.04, 0.05, 0.06)
    cr.fill()

    kp_x, kp_y, kp_w = bx + 24.0, my + 34.0, bw - 48.0
    gap_c, gap_r, kh_nav, kh_num = 5.0, 9.5, 35.5, 32.5
    kw = (kp_w - gap_c * 3.0) / 4.0
    grid_h = kh_nav + 3 * kh_num + 3 * gap_r + 14.0
    if transparent:
        round_rect(cr, kp_x - 7.0, kp_y - 7.0, kp_w + 14.0, grid_h, 10.0)
        pat_sp = cairo.LinearGradient(kp_x, kp_y, kp_x + kp_w, kp_y)
        pat_sp.add_color_stop_rgb(0.00, 0.62, 0.64, 0.67)
        pat_sp.add_color_stop_rgb(0.25, 0.74, 0.76, 0.79)
        pat_sp.add_color_stop_rgb(0.75, 0.68, 0.70, 0.73)
        pat_sp.add_color_stop_rgb(1.00, 0.58, 0.60, 0.63)
        cr.set_source(pat_sp)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.62)
        cr.set_line_width(1.0)
        cr.stroke()

    for r_i, row_keys in enumerate(K1_MATRIX):
        ky = kp_y + (0.0 if r_i == 0 else (kh_nav + gap_r + (r_i - 1) * (kh_num + gap_r)))
        kh = kh_nav if r_i == 0 else kh_num
        for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
            kx = kp_x + c_i * (kw + gap_c)
            rend.hitboxes[kn] = (kx, ky, kw, kh)
            rend._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 4.2, r_i == 0, kn == "5", "k1"))
            if r_i < 3:
                sl_w = kw * 0.72
                round_rect(cr, kx + (kw - sl_w) * 0.5, ky + kh + 3.2, sl_w, 4.0, 1.6)
                cr.set_source_rgba(0.04, 0.05, 0.06, 0.85)
                cr.fill()
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.35 if transparent else 0.16)
                cr.set_line_width(0.6)
                cr.move_to(kx + (kw - sl_w) * 0.5 + 2.0, ky + kh + 7.6)
                cr.line_to(kx + (kw + sl_w) * 0.5 - 2.0, ky + kh + 7.6)
                cr.stroke()

# =============================================================================
# 2. Quansheng UV-K5 All-Black Diagonal Grille (`media_1795271264067`)
# =============================================================================
def build_k5_black(
    rend: Any, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
) -> None:
    """Sculpted matte-black UV-K5: octagonal speaker island, twin 3D diagonal louvers, angled M/EXIT & B/C rocker."""
    import cairo

    bx, by, bw, bh = 31.0, 62.0, W - 47.0, H - 76.0
    rend._body_bx = bx
    rend._side_specs = [
        ("ptt", bx - 7.0, by + 62.0, 10.5, 116.0, True, 0),
        ("side1", bx - 5.5, by + 190.0, 9.0, 34.0, False, 0),
        ("side2", bx - 5.5, by + 234.0, 9.0, 34.0, False, 0),
    ]
    for kn, sx, sy, sw, sh, _p, _d in rend._side_specs:
        rend.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

    round_rect(back_cr, bx + 4, by + 11, bw, bh, 20.0)
    back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.42)
    back_cr.fill()
    draw_k5_side_shroud(back_cr, bx, by, bh, rend._side_specs)

    # Right accessory port rubber flap
    round_rect(back_cr, bx + bw - 7.0, by + 48.0, 13.5, bh - 188.0, 5.5)
    pat_rb = cairo.LinearGradient(bx + bw - 7.0, 0, bx + bw + 6.5, 0)
    pat_rb.add_color_stop_rgb(0.0, 0.05, 0.055, 0.065)
    pat_rb.add_color_stop_rgb(0.62, 0.17, 0.18, 0.20)
    pat_rb.add_color_stop_rgb(1.0, 0.06, 0.065, 0.075)
    back_cr.set_source(pat_rb)
    back_cr.fill()

    ax = bx + 60.0
    _draw_tapered_antenna(cr, ax, by)
    rend.register_volume_knob(bx + bw - 62.0, by - 42.0, 60.0, 46.0, style="v-notch", accent=spec.accent)
    _draw_right_shoulder_ear(cr, bx, by, bw, (0.11, 0.115, 0.13))

    rend._torch_anchor = (bx + bw * 0.48, by, True)
    rend.hitboxes["_torch"] = (bx + bw * 0.48 - 18.0, by - 16.0, 36.0, 20.0)
    rend._led_anchor = (bx + 54.0, by - 6.5, 22.0, 8.5, True)

    # Distinct angular contoured UV-K5 matte-black body with pinched waist & chamfered shoulders
    waist_in = 6.0
    wy_t, wy_b = by + 232.0, by + 362.0
    cr.new_sub_path()
    cr.move_to(bx + 18.0, by)
    cr.line_to(bx + bw - 18.0, by)
    cr.line_to(bx + bw, by + 18.0)
    cr.line_to(bx + bw, wy_t)
    cr.line_to(bx + bw - waist_in, wy_t + 20.0)
    cr.line_to(bx + bw - waist_in, wy_b - 14.0)
    cr.line_to(bx + bw - 1.5, wy_b + 12.0)
    cr.line_to(bx + bw - 1.5, by + bh - 18.0)
    cr.curve_to(bx + bw - 1.5, by + bh, bx + bw - 16.0, by + bh, bx + bw - 24.0, by + bh)
    cr.line_to(bx + 24.0, by + bh)
    cr.curve_to(bx + 16.0, by + bh, bx + 1.5, by + bh, bx + 1.5, by + bh - 18.0)
    cr.line_to(bx + 1.5, wy_b + 12.0)
    cr.line_to(bx + waist_in, wy_b - 14.0)
    cr.line_to(bx + waist_in, wy_t + 20.0)
    cr.line_to(bx, wy_t)
    cr.line_to(bx, by + 18.0)
    cr.close_path()
    pat_b = cairo.LinearGradient(bx, by, bx + bw, by)
    pat_b.add_color_stop_rgb(0.0, 0.22, 0.23, 0.25)
    pat_b.add_color_stop_rgb(0.09, 0.125, 0.13, 0.145)
    pat_b.add_color_stop_rgb(0.50, 0.095, 0.10, 0.112)
    pat_b.add_color_stop_rgb(0.91, 0.12, 0.125, 0.14)
    pat_b.add_color_stop_rgb(1.0, 0.20, 0.21, 0.23)
    cr.set_source(pat_b)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
    cr.set_line_width(1.0)
    cr.stroke()

    # Molded bottom feet + lower-flank grip ribs
    cr.set_source_rgb(0.06, 0.065, 0.075)
    round_rect(cr, bx + 26.0, by + bh - 2.0, 26.0, 6.0, 2.0)
    round_rect(cr, bx + bw - 52.0, by + bh - 2.0, 26.0, 6.0, 2.0)
    cr.fill()
    for fi in range(3):
        round_rect(cr, bx + bw - 14.5 + fi * 3.4, wy_b + 24.0, 1.8, 92.0, 0.9)
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.48)
        cr.fill()

    # Recessed chamfered upper eyebrow with crisp white QUANSHENG silkscreen ABOVE the LCD
    round_rect(cr, bx + 18.0, by + 8.0, bw - 36.0, 30.0, 7.0)
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.22)
    cr.fill()
    draw_quansheng_logo(cr, bx + bw * 0.50, by + 23.0, scale=0.88)

    # Proper 1.50:1 Ice White ST7565 LCD
    lz_w = 216
    lz_h = int(round(lz_w / 1.38))  # 148px -> inner 204x136 (1.50:1)
    lz_x = int(bx + (bw - lz_w) * 0.5)
    lz_y = int(by + 46)
    rend._lcd_rect = _draw_lcd_bezel(cr, lz_x, lz_y, lz_w, lz_h, lcd_st, radius=8.0, chamfer=5.0, glow_alpha=0.16)

    # Signature raised chamfered octagonal speaker island on middle-right!
    isl_x, isl_y = bx + 92.0, lz_y + lz_h + 14.0
    isl_w, isl_h = bw - 106.0, 152.0
    cr.new_sub_path()
    cr.move_to(isl_x + 26.0, isl_y)
    cr.line_to(isl_x + isl_w - 14.0, isl_y)
    cr.line_to(isl_x + isl_w, isl_y + 14.0)
    cr.line_to(isl_x + isl_w, isl_y + isl_h - 16.0)
    cr.line_to(isl_x + isl_w - 16.0, isl_y + isl_h)
    cr.line_to(isl_x + 26.0, isl_y + isl_h)
    cr.line_to(isl_x, isl_y + isl_h - 24.0)
    cr.line_to(isl_x, isl_y + 24.0)
    cr.close_path()
    pat_isl = cairo.LinearGradient(isl_x, isl_y, isl_x + isl_w, isl_y + isl_h)
    pat_isl.add_color_stop_rgb(0.0, 0.20, 0.21, 0.23)
    pat_isl.add_color_stop_rgb(0.45, 0.145, 0.15, 0.165)
    pat_isl.add_color_stop_rgb(1.0, 0.085, 0.09, 0.10)
    cr.set_source(pat_isl)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.13)
    cr.set_line_width(1.1)
    cr.stroke()

    # Twin recessed oval stadium speaker cavities with 3D diagonal slanted louvers (`/`)
    for gy in (isl_y + 30.0, isl_y + 84.0):
        gx, gw, gh = isl_x + 14.0, isl_w - 28.0, 36.0
        round_rect(cr, gx - 2.0, gy - 2.0, gw + 4.0, gh + 4.0, 19.0)
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.08)
        cr.fill()
        round_rect(cr, gx, gy, gw, gh, 18.0)
        cr.set_source_rgb(0.025, 0.028, 0.032)
        cr.fill()

        cr.save()
        round_rect(cr, gx + 1.0, gy + 1.0, gw - 2.0, gh - 2.0, 17.0)
        cr.clip()
        for dx in range(-10, int(gw + 16), 20):
            # 3D diagonal slat: dark body + bright bevel highlight edge
            cr.set_source_rgb(0.18, 0.19, 0.21)
            cr.set_line_width(9.0)
            cr.move_to(gx + dx, gy + gh + 6.0)
            cr.line_to(gx + dx + 22.0, gy - 6.0)
            cr.stroke()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.15)
            cr.set_line_width(1.2)
            cr.move_to(gx + dx - 3.6, gy + gh + 6.0)
            cr.line_to(gx + dx + 18.4, gy - 6.0)
            cr.stroke()
        cr.restore()

    # Recessed vertical capsule well for unified [B]/[C] rocker on left
    rx_well, ry_well = bx + 18.0, lz_y + lz_h + 48.0
    round_rect(cr, rx_well - 3.0, ry_well - 3.0, 48.0, 90.0, 11.0)
    cr.set_source_rgb(0.03, 0.035, 0.04)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.11)
    cr.set_line_width(0.9)
    cr.stroke()

    # Angled trapezoidal M [A], joined vertical B/C rocker, angled trapezoidal EXIT [D]
    for kn, x, y, w, h, pri, s1, style in (
        ("menu", bx + 18.0, lz_y + lz_h + 10.0, 74.0, 30.0, "M", "[A]", "k5-diag-top"),
        ("up", rx_well, ry_well, 42.0, 41.0, "_CHEV_UP_", "[B]", "k5"),
        ("down", rx_well, ry_well + 43.0, 42.0, 41.0, "_CHEV_DN_", "[C]", "k5"),
        ("exit", bx + 18.0, lz_y + lz_h + 146.0, 76.0, 28.0, "EXIT", "[D]", "k5-diag-bot"),
    ):
        rend.hitboxes[kn] = (x, y, w, h)
        rend._key_specs.append((kn, x, y, w, h, pri, s1, "", 8.0, True, False, style))

    # Recessed matte-black keypad dish + 4×3 lozenge keypad
    kp_x, kp_y, kp_w = bx + 19.0, lz_y + lz_h + 186.0, bw - 38.0
    gap_c, gap_r, kh = 6.0, 6.5, 29.0
    kw = (kp_w - gap_c * 3.0) / 4.0
    round_rect(cr, kp_x - 6.0, kp_y - 7.0, kp_w + 12.0, 3 * kh + 2 * gap_r + 14.0, 11.0)
    cr.set_source_rgba(0.03, 0.035, 0.042, 0.80)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10)
    cr.set_line_width(0.95)
    cr.stroke()

    for r_i, row_keys in enumerate(K5_BOTTOM_MATRIX):
        ky = kp_y + r_i * (kh + gap_r)
        for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
            kx = kp_x + c_i * (kw + gap_c)
            rend.hitboxes[kn] = (kx, ky, kw, kh)
            rend._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 12.0, False, kn == "5", "k5"))


# =============================================================================
# 3. Quansheng UV-K5(99) Charcoal & Red (`k10_extra_sites/11.png`)
# =============================================================================
def build_k5_99(
    rend: Any, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
) -> None:
    """
    Quansheng UV-K5(99) (Charcoal & Red):
      • Matte-black top brow & recessed LCD face framed by sculpted left/right C-shaped armor wings
      • Recessed mid-bar holding M [A] (left) and glossy QUANSHENG plaque (right)
      • Flared lower armor wings cradling Up [B] / Down [C] (left) and 3 stadium grip grooves (right)
      • Deep black center speaker cavity with 5 beveled horizontal louver bars
      • Narrower stepped lower skirt with vertical side grip ribs, EXIT [D], mic pill & 4×3 keypad
    """
    import cairo

    bx, by, bw, bh = 31.0, 62.0, W - 47.0, H - 76.0
    rend._body_bx = bx
    rend._side_specs = [
        ("ptt", bx - 7.0, by + 62.0, 10.5, 114.0, True, 0),
        ("side1", bx - 5.5, by + 188.0, 9.0, 34.0, False, 0),
        ("side2", bx - 5.5, by + 232.0, 9.0, 34.0, False, 0),
    ]
    for kn, sx, sy, sw, sh, _p, _d in rend._side_specs:
        rend.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

    arm_h = 318.0
    skirt_in = 10.0

    # --- Back layer: symmetric soft drop shadow, flush K5 side shroud & right port-cover cheek ---
    for pad, alpha in ((3.5, 0.16), (1.5, 0.24)):
        round_rect(back_cr, bx - pad, by + 7.0 - pad * 0.5, bw + pad * 2.0, arm_h + pad, 17.0)
        back_cr.set_source_rgba(0.0, 0.0, 0.0, alpha)
        back_cr.fill()
        round_rect(back_cr, bx + skirt_in - pad, by + arm_h - 10.0, bw - skirt_in * 2.0 + pad * 2.0, bh - arm_h + 17.0 + pad, 17.0)
        back_cr.fill()
    draw_k5_side_shroud(back_cr, bx, by, bh, rend._side_specs)
    # Subtle right-side Kenwood/USB-C port flap balancing the left PTT shroud
    round_rect(back_cr, bx + bw - 4.0, by + 56.0, 8.0, 196.0, 3.5)
    pat_rc = cairo.LinearGradient(bx + bw - 4.0, 0, bx + bw + 4.0, 0)
    pat_rc.add_color_stop_rgb(0.0, 0.04, 0.045, 0.055)
    pat_rc.add_color_stop_rgb(0.55, 0.15, 0.16, 0.18)
    pat_rc.add_color_stop_rgb(1.0, 0.05, 0.055, 0.065)
    back_cr.set_source(pat_rc)
    back_cr.fill()

    # --- Top Hardware: tapered antenna, V-notch orange-cap volume knob, right shoulder ear ---
    ax = bx + 60.0
    _draw_tapered_antenna(cr, ax, by)
    rend.register_volume_knob(bx + bw - 62.0, by - 42.0, 62.0, 46.0, style="v-notch", accent=spec.accent)
    _draw_right_shoulder_ear(cr, bx, by, bw, (0.12, 0.125, 0.14))

    rend._torch_anchor = (bx + bw * 0.48, by, True)
    rend.hitboxes["_torch"] = (bx + bw * 0.48 - 18.0, by - 16.0, 36.0, 20.0)
    rend._led_anchor = (bx + 46.0, by - 6.0, 22.0, 8.5, True)

    # --- Lower Stepped Matte-Black Skirt with Vertical Side Grip Rails ---
    sx_l, sx_w = bx + skirt_in, bw - skirt_in * 2.0
    sk_y = by + arm_h - 14.0
    sk_h = bh - arm_h + 14.0
    round_rect(cr, sx_l, sk_y, sx_w, sk_h, 17.0)
    pat_sk = cairo.LinearGradient(sx_l, 0, sx_l + sx_w, 0)
    pat_sk.add_color_stop_rgb(0.00, 0.22, 0.23, 0.25)
    pat_sk.add_color_stop_rgb(0.07, 0.095, 0.10, 0.112)
    pat_sk.add_color_stop_rgb(0.50, 0.075, 0.08, 0.092)
    pat_sk.add_color_stop_rgb(0.93, 0.095, 0.10, 0.112)
    pat_sk.add_color_stop_rgb(1.00, 0.20, 0.21, 0.23)
    cr.set_source(pat_sk)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.11)
    cr.set_line_width(1.0)
    cr.stroke()

    # Vertical molded side grip rails on left & right of the lower skirt
    for rx in (sx_l + 2.5, sx_l + sx_w - 7.0):
        round_rect(cr, rx, by + arm_h + 12.0, 4.5, bh - arm_h - 32.0, 2.2)
        cr.set_source_rgba(0.02, 0.022, 0.028, 0.72)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.09)
        cr.set_line_width(0.7)
        cr.stroke()

    # Recessed charcoal keypad basin inside the lower skirt
    round_rect(cr, sx_l + 10.0, by + arm_h + 3.0, sx_w - 20.0, bh - arm_h - 14.0, 12.0)
    pat_kb = cairo.LinearGradient(0, by + arm_h + 3.0, 0, by + bh - 11.0)
    pat_kb.add_color_stop_rgb(0.0, 0.135, 0.14, 0.155)
    pat_kb.add_color_stop_rgb(1.0, 0.095, 0.10, 0.112)
    cr.set_source(pat_kb)
    cr.fill_preserve()
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.62)
    cr.set_line_width(1.1)
    cr.stroke()
    round_rect(cr, sx_l + 11.0, by + arm_h + 4.0, sx_w - 22.0, bh - arm_h - 16.0, 11.0)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.07)
    cr.set_line_width(0.7)
    cr.stroke()

    # Molded rubber bottom feet
    cr.set_source_rgb(0.055, 0.06, 0.07)
    round_rect(cr, sx_l + 24.0, by + bh - 2.0, 26.0, 5.5, 2.0)
    round_rect(cr, sx_l + sx_w - 50.0, by + bh - 2.0, 26.0, 5.5, 2.0)
    cr.fill()

    # --- Upper Matte-Black Core Chassis (top brow, LCD surround & recessed M/QUANSHENG island) ---
    round_rect(cr, bx + 2.0, by, bw - 4.0, arm_h, 15.0)
    pat_up = cairo.LinearGradient(bx, by, bx + bw, by)
    pat_up.add_color_stop_rgb(0.00, 0.18, 0.19, 0.21)
    pat_up.add_color_stop_rgb(0.09, 0.10, 0.105, 0.118)
    pat_up.add_color_stop_rgb(0.50, 0.085, 0.09, 0.102)
    pat_up.add_color_stop_rgb(0.91, 0.10, 0.105, 0.118)
    pat_up.add_color_stop_rgb(1.00, 0.17, 0.18, 0.20)
    cr.set_source(pat_up)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
    cr.set_line_width(1.0)
    cr.stroke()

    # Subtle top brow bevel highlight
    pat_brow = cairo.LinearGradient(0, by, 0, by + 18.0)
    pat_brow.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.14)
    pat_brow.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0)
    round_rect(cr, bx + 14.0, by + 1.0, bw - 28.0, 16.0, 8.0)
    cr.set_source(pat_brow)
    cr.fill()

    # --- Sculpted Left & Right C-Shaped Armor Wings (Crimson Red or Gunmetal Charcoal) ---
    # Matches real UV-K5(99) (`11.png`): narrow vertical side rails flanking the LCD/M-bar,
    # flaring inward below the M/QUANSHENG bar to house Up/Down (left) & 3 grip grooves (right)!
    lz_w = 216
    lz_h = int(round(lz_w / 1.38))  # 157px
    lz_x = int(bx + (bw - lz_w) * 0.5)
    lz_y = int(by + 16)
    bar_y = lz_y + lz_h + 10.0
    flare_y = bar_y + 38.0
    wing_bot = by + arm_h - 2.0

    sp_x = bx + 84.0
    sp_w = bw - 168.0
    sp_y = flare_y + 4.0
    sp_h = wing_bot - sp_y - 4.0

    c_hi, c_mid, c_lo = spec.armor_stops[0][1], spec.armor_stops[1][1], spec.armor_stops[2][1]

    def _fill_armor_wing(is_right: bool) -> None:
        if not is_right:
            x_out = bx
            x_rail = bx + 18.0
            x_flare = sp_x - 6.0
            cr.new_sub_path()
            cr.move_to(x_out + 12.0, by + 8.0)
            cr.line_to(x_rail + 4.0, by + 12.0)
            cr.curve_to(x_rail, by + 16.0, x_rail, by + 24.0, x_rail, by + 32.0)
            cr.line_to(x_rail, flare_y - 12.0)
            cr.curve_to(x_rail, flare_y - 2.0, x_rail + 6.0, flare_y, x_rail + 18.0, flare_y)
            cr.line_to(x_flare - 6.0, flare_y)
            cr.curve_to(x_flare, flare_y, x_flare, flare_y + 4.0, x_flare, flare_y + 10.0)
            cr.line_to(x_flare, wing_bot - 6.0)
            cr.curve_to(x_flare, wing_bot, x_flare - 4.0, wing_bot, x_flare - 10.0, wing_bot)
            cr.line_to(x_out + 16.0, wing_bot)
            cr.curve_to(x_out + 5.0, wing_bot, x_out, wing_bot - 6.0, x_out, wing_bot - 18.0)
            cr.line_to(x_out, by + 24.0)
            cr.curve_to(x_out, by + 13.0, x_out + 4.0, by + 8.0, x_out + 12.0, by + 8.0)
            cr.close_path()
            pat = cairo.LinearGradient(x_out, 0, x_flare, 0)
            pat.add_color_stop_rgb(0.00, *c_lo)
            pat.add_color_stop_rgb(0.18, *c_hi)
            pat.add_color_stop_rgb(0.52, *c_mid)
            pat.add_color_stop_rgb(1.00, *c_lo)
        else:
            x_out = bx + bw
            x_rail = bx + bw - 18.0
            x_flare = sp_x + sp_w + 6.0
            cr.new_sub_path()
            cr.move_to(x_out - 12.0, by + 8.0)
            cr.line_to(x_rail - 4.0, by + 12.0)
            cr.curve_to(x_rail, by + 16.0, x_rail, by + 24.0, x_rail, by + 32.0)
            cr.line_to(x_rail, flare_y - 12.0)
            cr.curve_to(x_rail, flare_y - 2.0, x_rail - 6.0, flare_y, x_rail - 18.0, flare_y)
            cr.line_to(x_flare + 6.0, flare_y)
            cr.curve_to(x_flare, flare_y, x_flare, flare_y + 4.0, x_flare, flare_y + 10.0)
            cr.line_to(x_flare, wing_bot - 6.0)
            cr.curve_to(x_flare, wing_bot, x_flare + 4.0, wing_bot, x_flare + 10.0, wing_bot)
            cr.line_to(x_out - 16.0, wing_bot)
            cr.curve_to(x_out - 5.0, wing_bot, x_out, wing_bot - 6.0, x_out, wing_bot - 18.0)
            cr.line_to(x_out, by + 24.0)
            cr.curve_to(x_out, by + 13.0, x_out - 4.0, by + 8.0, x_out - 12.0, by + 8.0)
            cr.close_path()
            pat = cairo.LinearGradient(x_flare, 0, x_out, 0)
            pat.add_color_stop_rgb(0.00, *c_lo)
            pat.add_color_stop_rgb(0.48, *c_mid)
            pat.add_color_stop_rgb(0.82, *c_hi)
            pat.add_color_stop_rgb(1.00, *c_lo)
        cr.set_source(pat)
        cr.fill_preserve()
        # Soft vertical shading & specular top bevel inside wing
        cr.save()
        cr.clip_preserve()
        pat_sh = cairo.LinearGradient(0, by + 8.0, 0, wing_bot)
        pat_sh.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.16)
        pat_sh.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.0)
        pat_sh.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.24)
        cr.set_source(pat_sh)
        cr.paint()
        cr.restore()
        # Crisp molded rim highlight
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.24)
        cr.set_line_width(1.0)
        cr.stroke()

    _fill_armor_wing(is_right=False)
    _fill_armor_wing(is_right=True)

    # --- Recessed Matte-Black LCD Bezel + Amber ST7565 Viewport ---
    rend._lcd_rect = _draw_lcd_bezel(cr, lz_x, lz_y, lz_w, lz_h, lcd_st, radius=7.0, chamfer=4.5, glow_alpha=0.22)

    # --- Mid-Bar: Recessed Dark Island with M [A] (left) & Glossy QUANSHENG Plaque (right) ---
    isl_x, isl_w = bx + 22.0, bw - 44.0
    round_rect(cr, isl_x, bar_y - 3.0, isl_w, 36.0, 7.0)
    cr.set_source_rgb(0.055, 0.06, 0.07)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10)
    cr.set_line_width(0.85)
    cr.stroke()

    np_x, np_w = bx + 98.0, bw - 124.0
    round_rect(cr, np_x, bar_y + 1.0, np_w, 28.0, 5.5)
    pat_np = cairo.LinearGradient(0, bar_y + 1.0, 0, bar_y + 29.0)
    pat_np.add_color_stop_rgb(0.0, 0.13, 0.135, 0.15)
    pat_np.add_color_stop_rgb(0.45, 0.075, 0.08, 0.09)
    pat_np.add_color_stop_rgb(1.0, 0.045, 0.05, 0.06)
    cr.set_source(pat_np)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16)
    cr.set_line_width(0.8)
    cr.stroke()
    draw_quansheng_logo(cr, np_x + np_w * 0.5, bar_y + 15.0, scale=0.72)

    # --- Center Deep Black Speaker Cavity with 5 Beveled Horizontal Louver Slats ---
    round_rect(cr, sp_x - 3.0, sp_y - 2.0, sp_w + 6.0, sp_h + 4.0, 5.5)
    cr.set_source_rgb(0.025, 0.028, 0.032)
    cr.fill()
    n_slats = 5
    slat_step = (sp_h - 4.0) / n_slats
    slat_h = slat_step * 0.64
    for si in range(n_slats):
        sy = sp_y + 3.0 + si * slat_step
        round_rect(cr, sp_x + 2.0, sy, sp_w - 4.0, slat_h, 2.5)
        pat_sl = cairo.LinearGradient(0, sy, 0, sy + slat_h)
        pat_sl.add_color_stop_rgb(0.0, 0.28, 0.29, 0.32)
        pat_sl.add_color_stop_rgb(0.55, 0.18, 0.19, 0.21)
        pat_sl.add_color_stop_rgb(1.0, 0.10, 0.11, 0.125)
        cr.set_source(pat_sl)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
        cr.set_line_width(0.7)
        cr.stroke()

    # --- Right Flared Armor Wing: 3 Recessed Horizontal Stadium Grip Grooves ---
    rc_x = sp_x + sp_w + 15.0
    rc_w = (bx + bw - 12.0) - rc_x
    for gi in range(3):
        gy = sp_y + 8.0 + gi * ((sp_h - 24.0) / 2.55)
        round_rect(cr, rc_x, gy, rc_w, 12.0, 5.5)
        pat_gr = cairo.LinearGradient(0, gy, 0, gy + 12.0)
        pat_gr.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.44)
        pat_gr.add_color_stop_rgba(0.6, 0.0, 0.0, 0.0, 0.22)
        pat_gr.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.18)
        cr.set_source(pat_gr)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22)
        cr.set_line_width(0.8)
        cr.stroke()

    # --- Vertical Recessed Pill Microphone Slot on Lower-Right Apron next to EXIT [D] ---
    round_rect(cr, sx_l + sx_w - 28.0, by + arm_h + 12.0, 8.0, 22.0, 4.0)
    cr.set_source_rgb(0.03, 0.035, 0.04)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16)
    cr.set_line_width(0.8)
    cr.stroke()

    # --- Function Keys: M [A], Up [B], Down [C], EXIT [D] ---
    for kn, x, y, w, h, pri, s1 in (
        ("menu", bx + 26.0, bar_y + 1.0, 64.0, 28.0, "M", "[A]"),
        ("up", bx + 16.0, sp_y + 4.0, 54.0, 36.0, "_CHEV_UP_", "[B]"),
        ("down", bx + 16.0, sp_y + sp_h - 40.0, 54.0, 36.0, "_CHEV_DN_", "[C]"),
        ("exit", sx_l + 16.0, by + arm_h + 10.0, 62.0, 27.0, "EXIT", "[D]"),
    ):
        rend.hitboxes[kn] = (x, y, w, h)
        rend._key_specs.append((kn, x, y, w, h, pri, s1, "", 8.0, True, False, "k5"))

    # --- Stepped Narrow 4×3 UV-K5(99) Step / Vox / TDR Keypad ---
    kp_x, kp_y, kp_w = sx_l + 16.0, by + arm_h + 46.0, sx_w - 32.0
    gap_c, gap_r, kh = 5.5, 6.5, 30.0
    kw = (kp_w - gap_c * 3.0) / 4.0
    for r_i, row_keys in enumerate(K5_99_MATRIX):
        ky = kp_y + r_i * (kh + gap_r)
        for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
            kx = kp_x + c_i * (kw + gap_c)
            rend.hitboxes[kn] = (kx, ky, kw, kh)
            rend._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 11.5, False, kn == "5", "k5"))


# =============================================================================
# 4. Quansheng UV-5R Plus (`uv5r_amazon.jpg` & `uv5r_moonraker.jpg`)
# =============================================================================
def build_uv5r_plus(
    rend: Any, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
) -> None:
    """
    Quansheng UV-5R Plus:
      • Sculpted charcoal-black upper chassis with bold raised LCD bezel wrapping tightly around Orange M [A]
      • Cobalt-blue ST7565 LCD (`1.38:1`), low-profile all-black sculpted rotary knob & domed glass torch
      • Authentic 7×7 stepped perforated speaker matrix with metallic dark-mesh openings & bottom-lip highlights
      • Glossy recessed QUANSHENG plaque above the iconic diagonal S-curve waist channel cradling Sky-Blue EXIT [D]
      • Chunky notched black rubber bumper rails (5 notches/side) flanking 4×3 pill keypad & raised UV-5R PLUS chin bridge
    """
    import cairo

    bx, by, bw, bh = 31.0, 62.0, W - 47.0, H - 74.0
    rend._body_bx = bx
    rend._side_specs = [
        ("ptt", bx - 7.0, by + 62.0, 10.5, 110.0, True, 0),
        ("side1", bx - 5.5, by + 184.0, 9.0, 33.0, False, 0),
        ("side2", bx - 5.5, by + 228.0, 9.0, 33.0, False, 0),
    ]
    for kn, sx, sy, sw, sh, _p, _d in rend._side_specs:
        rend.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

    skirt_in = 8.5
    split_y = by + 312.0

    # --- Back layer: symmetric soft ambient shadow, compact left PTT shroud & right Kenwood port flap ---
    for pad, alpha in ((3.5, 0.16), (1.5, 0.24)):
        round_rect(back_cr, bx - pad, by + 7.0 - pad * 0.5, bw + pad * 2.0, split_y - by + pad, 17.0)
        back_cr.set_source_rgba(0.0, 0.0, 0.0, alpha)
        back_cr.fill()
        round_rect(back_cr, bx + skirt_in - pad, split_y - 6.0, bw - skirt_in * 2.0 + pad * 2.0, by + bh - split_y + 13.0 + pad, 17.0)
        back_cr.fill()
    draw_k5_side_shroud(back_cr, bx, by, bh, rend._side_specs)

    # Tall right-side Kenwood + USB-C rubber port flap (clearly visible on right flank in studio photos)
    round_rect(back_cr, bx + bw - 4.0, by + 48.0, 8.5, 206.0, 3.5)
    pat_rf = cairo.LinearGradient(bx + bw - 4.0, 0, bx + bw + 4.5, 0)
    pat_rf.add_color_stop_rgb(0.0, 0.04, 0.045, 0.055)
    pat_rf.add_color_stop_rgb(0.55, 0.165, 0.175, 0.195)
    pat_rf.add_color_stop_rgb(1.0, 0.05, 0.055, 0.065)
    back_cr.set_source(pat_rf)
    back_cr.fill()

    # --- Top Hardware: tapered U/V antenna + collar, low-profile UV-5R rotary knob, right shoulder ear ---
    ax = bx + 58.0
    _draw_tapered_antenna(cr, ax, by)
    rend.register_volume_knob(bx + bw - 62.0, by - 36.0, 58.0, 40.0, style="uv5r", accent=None)
    _draw_right_shoulder_ear(cr, bx, by, bw, (0.115, 0.12, 0.135))

    rend._torch_anchor = (bx + bw * 0.47, by, True)
    rend.hitboxes["_torch"] = (bx + bw * 0.47 - 18.0, by - 16.0, 36.0, 20.0)
    rend._led_anchor = (bx + 54.0, by - 5.5, 20.0, 7.5, True)

    # --- Outer Matte-Black Sculpted Chassis Silhouette ---
    cr.new_sub_path()
    cr.move_to(bx + 18.0, by)
    cr.line_to(bx + bw - 18.0, by)
    cr.curve_to(bx + bw - 2.0, by, bx + bw, by + 8.0, bx + bw, by + 20.0)
    cr.line_to(bx + bw, split_y - 12.0)
    cr.curve_to(bx + bw, split_y - 2.0, bx + bw - skirt_in, split_y + 4.0, bx + bw - skirt_in, split_y + 12.0)
    cr.line_to(bx + bw - skirt_in, by + bh - 16.0)
    cr.curve_to(bx + bw - skirt_in, by + bh - 3.0, bx + bw - skirt_in - 10.0, by + bh, bx + bw - skirt_in - 20.0, by + bh)
    cr.line_to(bx + skirt_in + 20.0, by + bh)
    cr.curve_to(bx + skirt_in + 10.0, by + bh, bx + skirt_in, by + bh - 3.0, bx + skirt_in, by + bh - 16.0)
    cr.line_to(bx + skirt_in, split_y + 12.0)
    cr.curve_to(bx + skirt_in, split_y + 4.0, bx, split_y - 2.0, bx, split_y - 12.0)
    cr.line_to(bx, by + 20.0)
    cr.curve_to(bx, by + 8.0, bx + 2.0, by, bx + 18.0, by)
    cr.close_path()
    pb = cairo.LinearGradient(bx, by, bx + bw, by)
    pb.add_color_stop_rgb(0.00, 0.25, 0.26, 0.285)
    pb.add_color_stop_rgb(0.07, 0.145, 0.152, 0.17)
    pb.add_color_stop_rgb(0.50, 0.112, 0.118, 0.132)
    pb.add_color_stop_rgb(0.93, 0.145, 0.152, 0.17)
    pb.add_color_stop_rgb(1.00, 0.23, 0.24, 0.265)
    cr.set_source(pb)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.13)
    cr.set_line_width(1.0)
    cr.stroke()

    # Soft upper-brow highlight sheen
    cr.save()
    cr.clip_preserve()
    pat_sh = cairo.LinearGradient(0, by, 0, by + 36.0)
    pat_sh.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.15)
    pat_sh.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0)
    cr.set_source(pat_sh)
    cr.rectangle(bx, by, bw, 36.0)
    cr.fill()
    cr.restore()

    # --- Signature Bold Raised LCD Bezel Wrapping Tightly Around Orange M [A] (`uv5r_moonraker.jpg`) ---
    lz_w = 222
    lz_h = int(round(lz_w / 1.38))  # 161px
    lz_x = int(bx + (bw - lz_w) * 0.5)
    lz_y = int(by + 18)

    fx0, fy0, fw0 = bx + 12.0, by + 8.0, bw - 24.0
    m_x, m_y, m_w, m_h = bx + 20.0, lz_y + lz_h + 7.0, 62.0, 29.0
    bz_bot_r = lz_y + lz_h + 9.0
    bz_bot_l = m_y + m_h + 7.0
    bz_step_x = m_x + m_w + 9.0

    # Subtle cast shadow beneath the raised LCD/M-button bezel collar
    cr.save()
    cr.translate(0.0, 2.2)
    cr.new_sub_path()
    cr.move_to(fx0 + 13.0, fy0)
    cr.line_to(fx0 + fw0 - 13.0, fy0)
    cr.curve_to(fx0 + fw0, fy0, fx0 + fw0, fy0 + 5.0, fx0 + fw0, fy0 + 13.0)
    cr.line_to(fx0 + fw0, bz_bot_r - 10.0)
    cr.curve_to(fx0 + fw0, bz_bot_r, fx0 + fw0 - 4.0, bz_bot_r, fx0 + fw0 - 13.0, bz_bot_r)
    cr.line_to(bz_step_x + 12.0, bz_bot_r)
    cr.curve_to(bz_step_x + 2.0, bz_bot_r, bz_step_x, bz_bot_r + 5.0, bz_step_x, bz_bot_r + 13.0)
    cr.line_to(bz_step_x, bz_bot_l - 10.0)
    cr.curve_to(bz_step_x, bz_bot_l, bz_step_x - 4.0, bz_bot_l, bz_step_x - 12.0, bz_bot_l)
    cr.line_to(fx0 + 13.0, bz_bot_l)
    cr.curve_to(fx0, bz_bot_l, fx0, bz_bot_l - 4.0, fx0, bz_bot_l - 12.0)
    cr.line_to(fx0, fy0 + 13.0)
    cr.curve_to(fx0, fy0 + 5.0, fx0, fy0, fx0 + 13.0, fy0)
    cr.close_path()
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.50)
    cr.fill()
    cr.restore()

    # Raised satin charcoal bezel frame
    cr.new_sub_path()
    cr.move_to(fx0 + 13.0, fy0)
    cr.line_to(fx0 + fw0 - 13.0, fy0)
    cr.curve_to(fx0 + fw0, fy0, fx0 + fw0, fy0 + 5.0, fx0 + fw0, fy0 + 13.0)
    cr.line_to(fx0 + fw0, bz_bot_r - 10.0)
    cr.curve_to(fx0 + fw0, bz_bot_r, fx0 + fw0 - 4.0, bz_bot_r, fx0 + fw0 - 13.0, bz_bot_r)
    cr.line_to(bz_step_x + 12.0, bz_bot_r)
    cr.curve_to(bz_step_x + 2.0, bz_bot_r, bz_step_x, bz_bot_r + 5.0, bz_step_x, bz_bot_r + 13.0)
    cr.line_to(bz_step_x, bz_bot_l - 10.0)
    cr.curve_to(bz_step_x, bz_bot_l, bz_step_x - 4.0, bz_bot_l, bz_step_x - 12.0, bz_bot_l)
    cr.line_to(fx0 + 13.0, bz_bot_l)
    cr.curve_to(fx0, bz_bot_l, fx0, bz_bot_l - 4.0, fx0, bz_bot_l - 12.0)
    cr.line_to(fx0, fy0 + 13.0)
    cr.curve_to(fx0, fy0 + 5.0, fx0, fy0, fx0 + 13.0, fy0)
    cr.close_path()
    pat_fr = cairo.LinearGradient(0, fy0, 0, bz_bot_l)
    pat_fr.add_color_stop_rgb(0.0, 0.195, 0.205, 0.225)
    pat_fr.add_color_stop_rgb(0.5, 0.14, 0.148, 0.165)
    pat_fr.add_color_stop_rgb(1.0, 0.095, 0.10, 0.115)
    cr.set_source(pat_fr)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16)
    cr.set_line_width(1.0)
    cr.stroke()

    # Cobalt-blue ST7565 LCD inside glossy black recessed glass
    rend._lcd_rect = _draw_lcd_bezel(cr, lz_x, lz_y, lz_w, lz_h, lcd_st, radius=6.5, chamfer=4.2, glow_alpha=0.26)

    # --- Authentic UV-5R Plus 7×7 Stepped Perforated Speaker Matrix (metallic dark mesh visible inside) ---
    sp_top = bz_bot_r + 7.0
    sp_left = bx + 79.0
    sp_right = bx + bw - 16.0
    cols = 7
    rows = 7
    cell_w = (sp_right - sp_left) / cols
    cell_h = 12.8
    for r in range(rows):
        for c in range(cols):
            # Stepped cutout around the Orange M [A] bezel pocket
            if r == 0 and c < 2:
                continue
            if r == 1 and c < 1:
                continue
            px = sp_left + c * cell_w + 2.0
            py = sp_top + r * cell_h + 1.5
            sw = cell_w - 4.8
            sh = 6.4
            round_rect(cr, px, py, sw, sh, 1.8)
            pat_sl = cairo.LinearGradient(0, py, 0, py + sh)
            pat_sl.add_color_stop_rgb(0.0, 0.025, 0.028, 0.035)
            pat_sl.add_color_stop_rgb(0.65, 0.065, 0.072, 0.088)
            pat_sl.add_color_stop_rgb(1.0, 0.115, 0.125, 0.145)
            cr.set_source(pat_sl)
            cr.fill()
            # Crisp molded bottom lip highlight under each perforation
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
            cr.set_line_width(0.65)
            cr.move_to(px + 1.2, py + sh + 0.65)
            cr.line_to(px + sw - 1.2, py + sh + 0.65)
            cr.stroke()

    # Recessed dark pockets behind Up [B] and Down [C] on the left cheek (matching real molded collars)
    for by_btn in (sp_top + 31.0, sp_top + 69.0):
        round_rect(cr, bx + 15.0, by_btn - 3.0, 54.0, 38.0, 9.0)
        cr.set_source_rgba(0.03, 0.035, 0.042, 0.72)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.08)
        cr.set_line_width(0.75)
        cr.stroke()

    # --- Glossy Recessed QUANSHENG Plaque on Right below Speaker Grille ---
    pl_x = bx + 108.0
    pl_y = sp_top + rows * cell_h + 6.0
    pl_w = (bx + bw - 16.0) - pl_x
    pl_h = 22.0
    round_rect(cr, pl_x, pl_y, pl_w, pl_h, 5.0)
    pat_pl = cairo.LinearGradient(0, pl_y, 0, pl_y + pl_h)
    pat_pl.add_color_stop_rgb(0.0, 0.038, 0.042, 0.050)
    pat_pl.add_color_stop_rgb(1.0, 0.085, 0.092, 0.108)
    cr.set_source(pat_pl)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.15)
    cr.set_line_width(0.8)
    cr.stroke()
    draw_quansheng_logo(cr, pl_x + pl_w * 0.5, pl_y + pl_h * 0.52, scale=0.70)

    # --- Iconic Deep Diagonal S-Curve Waist Channel & Lower Keypad Basin (`uv5r_moonraker.jpg`) ---
    exit_x, exit_y, exit_w, exit_h = bx + skirt_in + 16.0, split_y + 9.0, 58.0, 27.0
    kp_x, kp_y, kp_w = bx + skirt_in + 16.0, split_y + 43.0, bw - (skirt_in + 16.0) * 2.0
    gap_c, gap_r, kh = 5.5, 6.2, 29.0
    kw = (kp_w - gap_c * 3.0) / 4.0
    kp_bot = kp_y + 3 * kh + 2 * gap_r + 10.0

    # Deep dark sculpted S-curve seam groove separating upper deck from lower keypad tray
    cr.new_sub_path()
    cr.move_to(bx + skirt_in + 8.0, exit_y - 7.5)
    cr.line_to(exit_x + exit_w + 10.0, exit_y - 7.5)
    cr.curve_to(exit_x + exit_w + 24.0, exit_y - 7.5, exit_x + exit_w + 26.0, kp_y - 8.5, exit_x + exit_w + 42.0, kp_y - 8.5)
    cr.line_to(bx + bw - skirt_in - 8.0, kp_y - 8.5)
    cr.set_source_rgba(0.015, 0.018, 0.024, 0.90)
    cr.set_line_width(3.6)
    cr.stroke()

    # Recessed satin charcoal keypad basin below the S-curve
    cr.new_sub_path()
    cr.move_to(bx + skirt_in + 10.0, exit_y - 5.0)
    cr.line_to(exit_x + exit_w + 10.0, exit_y - 5.0)
    cr.curve_to(exit_x + exit_w + 22.0, exit_y - 5.0, exit_x + exit_w + 24.0, kp_y - 6.5, exit_x + exit_w + 38.0, kp_y - 6.5)
    cr.line_to(bx + bw - skirt_in - 10.0, kp_y - 6.5)
    cr.curve_to(bx + bw - skirt_in - 6.0, kp_y - 6.5, bx + bw - skirt_in - 6.0, kp_y - 2.0, bx + bw - skirt_in - 6.0, kp_y + 4.0)
    cr.line_to(bx + bw - skirt_in - 6.0, kp_bot - 10.0)
    cr.curve_to(bx + bw - skirt_in - 6.0, kp_bot, bx + bw - skirt_in - 11.0, kp_bot, bx + bw - skirt_in - 18.0, kp_bot)
    cr.line_to(bx + skirt_in + 18.0, kp_bot)
    cr.curve_to(bx + skirt_in + 11.0, kp_bot, bx + skirt_in + 6.0, kp_bot, bx + skirt_in + 6.0, kp_bot - 10.0)
    cr.line_to(bx + skirt_in + 6.0, exit_y + 4.0)
    cr.curve_to(bx + skirt_in + 6.0, exit_y - 2.0, bx + skirt_in + 7.0, exit_y - 5.0, bx + skirt_in + 10.0, exit_y - 5.0)
    cr.close_path()
    pat_kp = cairo.LinearGradient(0, exit_y - 5.0, 0, kp_bot)
    pat_kp.add_color_stop_rgb(0.0, 0.165, 0.172, 0.19)
    pat_kp.add_color_stop_rgb(1.0, 0.105, 0.112, 0.128)
    cr.set_source(pat_kp)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10)
    cr.set_line_width(0.85)
    cr.stroke()

    # Signature UV-5R Plus 5-notch vertical rubber bumper rails down left & right edges of the lower skirt
    for rx in (bx + skirt_in + 0.5, bx + bw - skirt_in - 5.0):
        for ni in range(5):
            ny = split_y + 20.0 + ni * 25.0
            round_rect(cr, rx, ny, 4.5, 17.0, 1.6)
            cr.set_source_rgba(0.025, 0.028, 0.035, 0.84)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
            cr.set_line_width(0.6)
            cr.stroke()

    # --- Signature Colored Keys: Vibrant Orange M [A], Up [B], Down [C], Sky-Blue EXIT [D] ---
    for kn, x, y, w, h, pri, s1, style in (
        ("menu", m_x, m_y, m_w, m_h, "M", "[A]", "k5-orange"),
        ("up", bx + 18.0, sp_top + 31.0, 48.0, 32.0, "_CHEV_UP_", "[B]", "k5"),
        ("down", bx + 18.0, sp_top + 69.0, 48.0, 32.0, "_CHEV_DN_", "[C]", "k5"),
        ("exit", exit_x, exit_y, exit_w, exit_h, "EXIT", "[D]", "k5-blue"),
    ):
        rend.hitboxes[kn] = (x, y, w, h)
        rend._key_specs.append((kn, x, y, w, h, pri, s1, "", 8.0, True, False, style))

    # --- 4×3 Oval Keypad (`K5_BOTTOM_MATRIX`) ---
    for r_i, row_keys in enumerate(K5_BOTTOM_MATRIX):
        ky = kp_y + r_i * (kh + gap_r)
        for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
            kx = kp_x + c_i * (kw + gap_c)
            rend.hitboxes[kn] = (kx, ky, kw, kh)
            rend._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 11.5, False, kn == "5", "k5"))

    # --- Flush Sculpted Chin Bridge (`UV-5R PLUS`) Flanked by Corner Bumper Feet ---
    ch_w = 122.0
    ch_x = bx + (bw - ch_w) * 0.5
    ch_y = by + bh - 20.0
    # Corner bumper notches on left & right of bottom chin
    cr.set_source_rgb(0.055, 0.06, 0.07)
    round_rect(cr, bx + skirt_in + 16.0, by + bh - 3.0, 36.0, 5.5, 2.0)
    round_rect(cr, bx + bw - skirt_in - 52.0, by + bh - 3.0, 36.0, 5.5, 2.0)
    cr.fill()
    # Raised beveled trapezoidal UV-5R PLUS chin bridge
    cr.new_sub_path()
    cr.move_to(ch_x + 7.0, ch_y)
    cr.line_to(ch_x + ch_w - 7.0, ch_y)
    cr.line_to(ch_x + ch_w, by + bh + 1.0)
    cr.line_to(ch_x, by + bh + 1.0)
    cr.close_path()
    pat_ch = cairo.LinearGradient(0, ch_y, 0, by + bh + 1.0)
    pat_ch.add_color_stop_rgb(0.0, 0.14, 0.148, 0.165)
    pat_ch.add_color_stop_rgb(1.0, 0.06, 0.065, 0.075)
    cr.set_source(pat_ch)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
    cr.set_line_width(0.8)
    cr.stroke()
    draw_pango_text(
        cr, "UV-5R PLUS", bx + bw * 0.50, ch_y + 10.0,
        font_desc="Adwaita Sans Bold 7.6", rgba=(0.86, 0.89, 0.93, 0.92), halign="center", valign="center",
    )


# =============================================================================
# 5. Quansheng UV-K10 Pro (Photorealistic front chassis matched to hardware photos)
# =============================================================================
def build_k10_pro(
    rend: Any, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
) -> None:
    """
    Quansheng UV-K10 Pro:
      • Sleek 1.90:1 midnight slate-navy exoskeleton with sloped turret crown & chamfered bottom chin
      • Bright sky-cyan antenna collar + matte U/V rubber boot
      • Center knurled black HF/SMA dust cap with hollow arched pull-loop + right diagonal-knurl volume knob
      • High-contrast brushed champagne-titanium U-fascia with 45° beveled lower chin above keypad basin
      • Contoured glossy-black QUANSHENG brow emblem with oversized 'Q', silver rim & dual RF-arc LED
      • Deep beveled glossy-black LCD lens + warm amber ST7565 viewport
      • 3-key bar ([A|B] dark-A/white-B, white-V/blue-/M, blue Band) separated by bright titanium vertical ribs
      • Recessed slate-navy horizontal pill bar + chamfered black 4×4 keypad with satin-metallic row dividers
      • Sleek matte-black left tactical PTT/SK1/SK2 + lower-left vivid cyan SK3/APRS button next to MENU/1
    """
    import cairo

    # Exact scaled geometry matching real UV-K10 Pro front photographs (W=316, H=594)
    is_clear = spec.id == "k10-pro-clear"
    is_green = spec.id == "k10-pro-green"
    is_orange = spec.id == "k10-pro-orange"

    bx, by, bw, bh = 25.0, 82.0, W - 46.0, H - 96.0  # bw=270, bh=498
    rend._body_bx = bx
    sk3_y = by + 255.0
    rend._side_specs = [
        ("ptt", bx - 10.0, by + 68.0, 15.0, 108.0, True, 0),
        ("side1", bx - 7.5, by + 185.0, 12.5, 29.0, False, 0),
        ("side2", bx - 7.5, by + 220.0, 12.5, 29.0, False, 0),
        ("side3", bx - 7.5, sk3_y, 12.5, 29.0, False, 0),
    ]
    for kn, sx, sy, sw, sh, _p, _d in rend._side_specs:
        rend.hitboxes[kn] = (sx - 4.0, sy, sw + 6.0, sh)

    # --- Back layer: soft drop shadow, unified left flank shroud (PTT/SK1/SK2/SK3-APRS) & right port flap ---
    round_rect(back_cr, bx + 4.0, by + 10.0, bw, bh, 18.0)
    back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.44)
    back_cr.fill()

    # Slim sculpted matte-black left side channel hugging PTT / SK1 / SK2 / SK3 (APRS)
    sh_x = bx - 6.0
    sh_top = by + 56.0
    sh_bot = by + 294.0
    back_cr.new_path()
    back_cr.move_to(bx + 3.0, sh_top - 4.0)
    back_cr.curve_to(bx - 4.0, sh_top - 1.0, sh_x, sh_top + 6.0, sh_x, sh_top + 14.0)
    back_cr.line_to(sh_x, sh_bot - 12.0)
    back_cr.curve_to(sh_x, sh_bot - 2.0, bx - 4.0, sh_bot + 4.0, bx + 3.0, sh_bot + 6.0)
    back_cr.close_path()
    pat_sh = cairo.LinearGradient(sh_x, 0, bx + 3.0, 0)
    pat_sh.add_color_stop_rgb(0.0, 0.04, 0.045, 0.055)
    pat_sh.add_color_stop_rgb(0.45, 0.13, 0.14, 0.16)
    pat_sh.add_color_stop_rgb(1.0, 0.03, 0.035, 0.042)
    back_cr.set_source(pat_sh)
    back_cr.fill()

    # Right flank: slim rubberized Kenwood + USB-C port flap cheek peeking along right edge
    round_rect(back_cr, bx + bw - 5.0, by + 70.0, 10.5, 204.0, 4.2)
    pat_rc = cairo.LinearGradient(bx + bw - 5.0, 0, bx + bw + 5.5, 0)
    pat_rc.add_color_stop_rgb(0.0, 0.04, 0.045, 0.055)
    pat_rc.add_color_stop_rgb(0.55, 0.15, 0.16, 0.18)
    pat_rc.add_color_stop_rgb(1.0, 0.055, 0.06, 0.07)
    back_cr.set_source(pat_rc)
    back_cr.fill()
    back_cr.set_source_rgba(0.015, 0.018, 0.024, 0.85)
    back_cr.rectangle(bx + bw - 2.0, by + 186.0, 8.0, 4.5)
    back_cr.fill()

    # --- Top Hardware: Antenna + bold cyan collar, Center dust cap with hollow loop, Right diagonal-knurl knob ---
    ax = bx + 53.0
    # Matte black U/V antenna lower boot (slightly tapered upward)
    pat_ant = cairo.LinearGradient(ax - 24.0, 0, ax + 24.0, 0)
    pat_ant.add_color_stop_rgb(0.00, 0.055, 0.06, 0.07)
    pat_ant.add_color_stop_rgb(0.28, 0.25, 0.26, 0.28)
    pat_ant.add_color_stop_rgb(0.60, 0.13, 0.14, 0.155)
    pat_ant.add_color_stop_rgb(1.00, 0.04, 0.045, 0.055)
    cr.set_source(pat_ant)
    cr.new_path()
    cr.move_to(ax - 24.5, by - 19.0)
    cr.line_to(ax - 23.0, 2.0)
    cr.line_to(ax + 23.0, 2.0)
    cr.line_to(ax + 24.5, by - 19.0)
    cr.close_path()
    cr.fill()

    # Subtle embossed vertical "U/V" text on antenna boot
    cr.save()
    cr.translate(ax, 23.0)
    cr.rotate(-math.pi * 0.5)
    draw_pango_text(cr, "U/V", 0.0, 0.0, font_desc="Adwaita Sans Bold 8.0", rgba=(0.03, 0.035, 0.045, 0.52), halign="center", valign="center")
    cr.restore()

    # Signature bold anodized sky-cyan antenna base collar (#2ba2f4)
    col_y = by - 32.0
    round_rect(cr, ax - 25.0, col_y, 50.0, 18.0, 2.5)
    pat_col = cairo.LinearGradient(ax - 25.0, 0, ax + 25.0, 0)
    pat_col.add_color_stop_rgb(0.00, 0.06, 0.44, 0.72)
    pat_col.add_color_stop_rgb(0.26, 0.19, 0.72, 0.98)
    pat_col.add_color_stop_rgb(0.45, 0.28, 0.80, 1.00)
    pat_col.add_color_stop_rgb(0.76, 0.11, 0.56, 0.84)
    pat_col.add_color_stop_rgb(1.00, 0.04, 0.34, 0.58)
    cr.set_source(pat_col)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.22)
    cr.set_line_width(0.75)
    cr.stroke()
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.58)
    cr.set_line_width(1.0)
    cr.move_to(ax - 24.5, col_y + 0.4)
    cr.line_to(ax + 24.5, col_y + 0.4)
    cr.stroke()

    # Center turret: domed knurled black waterproof HF/SMA dust cap + signature hollow arched rubber pull-loop!
    cx_m = bx + bw * 0.485
    cap_w, cap_h = 46.0, 25.0
    cap_y = by - 40.0
    # Hollow arched rubber eyelet pull-loop clearly rising above the cap (daylight visible inside the loop!)
    cr.save()
    cr.new_path()
    cr.arc(cx_m, cap_y + 2.5, 13.5, math.pi * 1.04, math.pi * 1.96)
    cr.set_line_width(4.8)
    cr.set_line_cap(cairo.LINE_CAP_ROUND)
    pat_loop = cairo.LinearGradient(cx_m - 14.0, 0, cx_m + 14.0, 0)
    pat_loop.add_color_stop_rgb(0.0, 0.06, 0.065, 0.075)
    pat_loop.add_color_stop_rgb(0.35, 0.25, 0.27, 0.30)
    pat_loop.add_color_stop_rgb(1.0, 0.05, 0.055, 0.065)
    cr.set_source(pat_loop)
    cr.stroke()
    cr.new_path()
    cr.arc(cx_m, cap_y + 1.6, 14.6, math.pi * 1.18, math.pi * 1.82)
    cr.set_line_width(0.9)
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.20)
    cr.stroke()
    cr.restore()

    # Domed ribbed black rubber dust-cap drum
    round_rect(cr, cx_m - cap_w * 0.5, cap_y, cap_w, cap_h, 9.0)
    pat_mc = cairo.LinearGradient(cx_m - cap_w * 0.5, 0, cx_m + cap_w * 0.5, 0)
    pat_mc.add_color_stop_rgb(0.00, 0.05, 0.055, 0.065)
    pat_mc.add_color_stop_rgb(0.30, 0.26, 0.275, 0.30)
    pat_mc.add_color_stop_rgb(0.62, 0.13, 0.14, 0.16)
    pat_mc.add_color_stop_rgb(1.00, 0.04, 0.045, 0.055)
    cr.set_source(pat_mc)
    cr.fill_preserve()
    cr.save()
    cr.clip_preserve()
    for dx in (-17.0, -11.5, -6.0, -0.5, 5.0, 10.5, 16.0):
        cr.set_source_rgba(0.015, 0.018, 0.022, 0.80)
        cr.set_line_width(2.5)
        cr.move_to(cx_m + dx + 2.2, cap_y + 3.0)
        cr.line_to(cx_m + dx - 1.2, cap_y + cap_h - 4.5)
        cr.stroke()
    cr.restore()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
    cr.set_line_width(0.8)
    cr.stroke()

    # Right turret: dynamic flat-topped rotary power/volume knob with rotating diagonal flutes (///)
    kx_r = bx + bw - 56.0
    kw_r, kh_r = 62.0, 36.0
    ky_r = by - 46.5
    rend.register_volume_knob(
        kx_r,
        ky_r,
        kw_r,
        kh_r,
        style="k10-clear" if is_clear else "k10-pro",
        accent=spec.accent,
    )

    # Sloped turret bosses merging cleanly into the top crown deck (themed per K10 Pro variant)
    def _draw_shell_turret(cx_b: float, w_top: float, w_bot: float, y_top: float, y_bot: float, clear_core: str = "dark") -> None:
        cr.new_path()
        cr.move_to(cx_b - w_top * 0.5, y_top + 4.0)
        cr.curve_to(cx_b - w_top * 0.5, y_top, cx_b - w_top * 0.5 + 5.0, y_top, cx_b - w_top * 0.5 + 8.0, y_top)
        cr.line_to(cx_b + w_top * 0.5 - 8.0, y_top)
        cr.curve_to(cx_b + w_top * 0.5 - 5.0, y_top, cx_b + w_top * 0.5, y_top, cx_b + w_top * 0.5, y_top + 4.0)
        cr.line_to(cx_b + w_bot * 0.5, y_bot)
        cr.line_to(cx_b - w_bot * 0.5, y_bot)
        cr.close_path()
        pat_sb = cairo.LinearGradient(cx_b - w_bot * 0.5, y_top, cx_b + w_bot * 0.5, y_top)
        if is_clear:
            pat_sb.add_color_stop_rgba(0.00, 0.82, 0.87, 0.93, 0.42)
            pat_sb.add_color_stop_rgba(0.30, 0.96, 0.98, 1.00, 0.34)
            pat_sb.add_color_stop_rgba(0.65, 0.76, 0.82, 0.88, 0.22)
            pat_sb.add_color_stop_rgba(1.00, 0.64, 0.70, 0.76, 0.40)
        elif is_green:
            pat_sb.add_color_stop_rgb(0.00, 0.34, 0.68, 0.06)
            pat_sb.add_color_stop_rgb(0.30, 0.58, 0.94, 0.16)
            pat_sb.add_color_stop_rgb(0.62, 0.44, 0.80, 0.08)
            pat_sb.add_color_stop_rgb(1.00, 0.28, 0.58, 0.04)
        elif is_orange:
            pat_sb.add_color_stop_rgb(0.00, 0.68, 0.24, 0.03)
            pat_sb.add_color_stop_rgb(0.30, 0.99, 0.50, 0.14)
            pat_sb.add_color_stop_rgb(0.62, 0.88, 0.35, 0.06)
            pat_sb.add_color_stop_rgb(1.00, 0.58, 0.20, 0.02)
        else:
            pat_sb.add_color_stop_rgb(0.00, 0.12, 0.145, 0.20)
            pat_sb.add_color_stop_rgb(0.30, 0.25, 0.285, 0.365)
            pat_sb.add_color_stop_rgb(0.60, 0.17, 0.195, 0.26)
            pat_sb.add_color_stop_rgb(1.00, 0.095, 0.115, 0.16)
        cr.set_source(pat_sb)
        cr.fill_preserve()
        if is_clear:
            # Authentic internal hardware peeking inside clear polycarbonate turrets:
            # gold SMA brass bushing (left), silver steel HF socket (center), dark pot shaft (right)
            cr.save()
            cr.clip_preserve()
            if clear_core == "brass":
                cr.set_source_rgba(0.84, 0.68, 0.22, 0.52)
                round_rect(cr, cx_b - 13.0, y_top + 4.0, 26.0, y_bot - y_top - 5.0, 3.0)
            elif clear_core == "steel":
                cr.set_source_rgba(0.54, 0.58, 0.64, 0.50)
                round_rect(cr, cx_b - 10.0, y_top + 4.0, 20.0, y_bot - y_top - 5.0, 3.0)
            else:
                cr.set_source_rgba(0.18, 0.22, 0.28, 0.44)
                round_rect(cr, cx_b - 13.0, y_top + 4.0, 26.0, y_bot - y_top - 5.0, 3.0)
            cr.fill()
            cr.restore()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.58)
        elif is_green:
            cr.set_source_rgba(0.92, 1.0, 0.72, 0.30)
        else:
            cr.set_source_rgba(0.80, 0.86, 0.98, 0.16)
        cr.set_line_width(0.8)
        cr.stroke()

    _draw_shell_turret(ax, 58.0, 84.0, by - 15.0, by + 6.0, "brass")
    _draw_shell_turret(cx_m, 44.0, 56.0, by - 16.0, by + 6.0, "steel")
    _draw_shell_turret(kx_r, 64.0, 88.0, by - 16.0, by + 6.0, "dark")

    # UV-K10 Pro has NO top flashlight: center turret is the dedicated HF SMA antenna connector
    rend._torch_anchor = None
    rend.probe_zones.append(
        (
            "_hf_sma",
            "HF SMA Antenna Connector",
            "Dedicated shortwave / HF SMA antenna port (protective rubber cap)",
            (cx_m - 22.0, by - 48.0, 44.0, 42.0),
        )
    )

    # --- Sculpted Outer Exoskeleton (Slate Navy / Electric Lime Green / Crystal Clear Polycarbonate) ---
    def _body_path() -> None:
        cr.new_sub_path()
        cr.move_to(bx + 15.0, by)
        cr.line_to(bx + bw - 15.0, by)
        cr.curve_to(bx + bw - 3.0, by, bx + bw, by + 6.0, bx + bw, by + 16.0)
        cr.line_to(bx + bw, by + bh - 20.0)
        cr.curve_to(bx + bw, by + bh - 5.0, bx + bw - 7.0, by + bh, bx + bw - 20.0, by + bh)
        cr.line_to(bx + 20.0, by + bh)
        cr.curve_to(bx + 7.0, by + bh, bx, by + bh - 5.0, bx, by + bh - 20.0)
        cr.line_to(bx, by + 16.0)
        cr.curve_to(bx, by + 6.0, bx + 3.0, by, bx + 15.0, by)
        cr.close_path()

    _body_path()
    pb = cairo.LinearGradient(bx, by, bx + bw, by)
    if is_clear:
        # True translucent clear polycarbonate shell (backdrop & dark internal PCB/shield visible through!)
        pb.add_color_stop_rgba(0.00, 0.86, 0.90, 0.95, 0.46)
        pb.add_color_stop_rgba(0.06, 0.94, 0.97, 1.00, 0.34)
        pb.add_color_stop_rgba(0.15, 0.76, 0.82, 0.88, 0.20)
        pb.add_color_stop_rgba(0.50, 0.58, 0.64, 0.70, 0.16)
        pb.add_color_stop_rgba(0.85, 0.76, 0.82, 0.88, 0.20)
        pb.add_color_stop_rgba(0.94, 0.94, 0.97, 1.00, 0.34)
        pb.add_color_stop_rgba(1.00, 0.82, 0.86, 0.92, 0.46)
    elif is_green:
        pb.add_color_stop_rgb(0.00, 0.34, 0.68, 0.06)
        pb.add_color_stop_rgb(0.05, 0.62, 0.96, 0.18)
        pb.add_color_stop_rgb(0.13, 0.47, 0.85, 0.09)
        pb.add_color_stop_rgb(0.50, 0.42, 0.79, 0.07)
        pb.add_color_stop_rgb(0.87, 0.47, 0.85, 0.09)
        pb.add_color_stop_rgb(0.95, 0.58, 0.93, 0.16)
        pb.add_color_stop_rgb(1.00, 0.30, 0.62, 0.05)
    elif is_orange:
        pb.add_color_stop_rgb(0.00, 0.66, 0.23, 0.03)
        pb.add_color_stop_rgb(0.05, 1.00, 0.54, 0.16)
        pb.add_color_stop_rgb(0.13, 0.94, 0.39, 0.08)
        pb.add_color_stop_rgb(0.50, 0.88, 0.34, 0.06)
        pb.add_color_stop_rgb(0.87, 0.94, 0.39, 0.08)
        pb.add_color_stop_rgb(0.95, 0.99, 0.50, 0.14)
        pb.add_color_stop_rgb(1.00, 0.58, 0.20, 0.02)
    else:
        pb.add_color_stop_rgb(0.00, 0.125, 0.145, 0.195)
        pb.add_color_stop_rgb(0.05, 0.265, 0.295, 0.365)
        pb.add_color_stop_rgb(0.13, 0.165, 0.185, 0.240)
        pb.add_color_stop_rgb(0.50, 0.135, 0.155, 0.205)
        pb.add_color_stop_rgb(0.87, 0.165, 0.185, 0.240)
        pb.add_color_stop_rgb(0.95, 0.245, 0.275, 0.340)
        pb.add_color_stop_rgb(1.00, 0.110, 0.130, 0.175)
    cr.set_source(pb)
    cr.fill_preserve()

    # Sculpted upper brow deck bevel, clear-shell internal structure & horizontal ridge line
    cr.save()
    cr.clip_preserve()
    if is_clear:
        # Translucent polycarbonate internals: dark inner chassis core, diffused green PCB edges & screw standoffs
        round_rect(cr, bx + 11.0, by + 16.0, bw - 22.0, bh - 32.0, 12.0)
        cr.set_source_rgba(0.14, 0.18, 0.21, 0.42)
        cr.fill()
        # Subtle diffused green FR-4 PCB peek along left/right transparent shell walls
        for px_e in (bx + 8.0, bx + bw - 16.0):
            round_rect(cr, px_e, by + 56.0, 8.0, bh - 110.0, 3.0)
            cr.set_source_rgba(0.09, 0.38, 0.18, 0.34)
            cr.fill()
        # Internal metallic screw bosses visible through clear corners
        for sx_c, sy_c in ((bx + 16.0, by + 13.0), (bx + bw - 16.0, by + 13.0), (bx + 15.0, by + bh - 15.0), (bx + bw - 15.0, by + bh - 15.0)):
            cr.new_path()
            cr.arc(sx_c, sy_c, 5.2, 0, 2 * math.pi)
            cr.set_source_rgba(0.24, 0.28, 0.32, 0.45)
            cr.fill()
            cr.new_path()
            cr.arc(sx_c, sy_c, 2.4, 0, 2 * math.pi)
            cr.set_source_rgba(0.84, 0.88, 0.92, 0.72)
            cr.fill()
        # Crisp polycarbonate side refraction ribs
        for rx_c in (bx + 5.0, bx + bw - 9.5):
            round_rect(cr, rx_c, by + 26.0, 4.5, bh - 56.0, 2.0)
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.40)
            cr.fill()

    pat_v = cairo.LinearGradient(0, by, 0, by + 26.0)
    if is_clear:
        pat_v.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.50)
        pat_v.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.16)
        pat_v.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.10)
    elif is_green:
        pat_v.add_color_stop_rgba(0.0, 0.96, 1.0, 0.78, 0.42)
        pat_v.add_color_stop_rgba(0.55, 0.85, 1.0, 0.55, 0.12)
        pat_v.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.14)
    else:
        pat_v.add_color_stop_rgba(0.0, 0.72, 0.80, 0.96, 0.22)
        pat_v.add_color_stop_rgba(0.55, 0.45, 0.52, 0.66, 0.06)
        pat_v.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.12)
    cr.set_source(pat_v)
    cr.rectangle(bx, by, bw, 26.0)
    cr.fill()

    # Crisp horizontal molded bevel crease across the top brow
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.34 if is_clear else 0.48)
    cr.set_line_width(1.6)
    cr.move_to(bx, by + 17.5)
    cr.line_to(bx + bw, by + 17.5)
    cr.stroke()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.36 if is_clear else (0.28 if is_green else 0.16))
    cr.set_line_width(0.8)
    cr.move_to(bx + 2.0, by + 19.0)
    cr.line_to(bx + bw - 2.0, by + 19.0)
    cr.stroke()

    # Subtle bottom chin specular bevel on lower bumper
    pat_chin = cairo.LinearGradient(0, by + bh - 16.0, 0, by + bh)
    pat_chin.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.14)
    pat_chin.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.24 if (is_clear or is_green) else 0.12)
    pat_chin.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.32)
    cr.set_source(pat_chin)
    cr.rectangle(bx, by + bh - 16.0, bw, 16.0)
    cr.fill()
    cr.restore()

    cr.set_source_rgba(1.0, 1.0, 1.0, 0.46 if is_clear else (0.30 if is_green else 0.18))
    cr.set_line_width(1.0)
    cr.stroke()

    # --- Recessed Glossy-Black Chamfered Lower Keypad Bezel (exact 45° corners!) ---
    rail = 14.0
    fx_l, fx_r = bx + rail, bx + bw - rail
    fy_top_outer = by + 23.0
    fy_top_mid = by + 29.0
    fy_bridge_bot = by + 295.0
    kp_basin_bot = by + bh - 14.5
    chamf = 18.0

    def _black_keypad_bezel_path() -> None:
        lx0, rx0 = fx_l - 1.5, fx_r + 1.5
        ty0 = fy_bridge_bot - 22.0
        cr.new_sub_path()
        cr.move_to(lx0, ty0)
        cr.line_to(rx0, ty0)
        cr.line_to(rx0, kp_basin_bot - chamf)
        cr.curve_to(rx0, kp_basin_bot - chamf * 0.45, rx0 - chamf * 0.45, kp_basin_bot, rx0 - chamf, kp_basin_bot)
        cr.line_to(lx0 + chamf, kp_basin_bot)
        cr.curve_to(lx0 + chamf * 0.45, kp_basin_bot, lx0, kp_basin_bot - chamf * 0.45, lx0, kp_basin_bot - chamf)
        cr.close_path()

    _black_keypad_bezel_path()
    pat_kb = cairo.LinearGradient(fx_l, fy_bridge_bot, fx_r, fy_bridge_bot)
    pat_kb.add_color_stop_rgb(0.00, 0.08, 0.09, 0.11)
    pat_kb.add_color_stop_rgb(0.08, 0.03, 0.035, 0.042)
    pat_kb.add_color_stop_rgb(0.92, 0.03, 0.035, 0.042)
    pat_kb.add_color_stop_rgb(1.00, 0.075, 0.085, 0.105)
    cr.set_source(pat_kb)
    cr.fill_preserve()
    cr.set_source_rgba(0.80, 0.86, 0.96, 0.16)
    cr.set_line_width(0.95)
    cr.stroke()

    # --- High-Contrast Brushed Champagne-Titanium U-Fascia (with iconic 45° beveled lower chin!) ---
    def _titanium_fascia_path() -> None:
        chin_cut = 17.0
        cr.new_sub_path()
        # Winged top shoulders flaring out to outer chassis width, dipping slightly for logo brow
        cr.move_to(bx + 1.0, fy_top_outer + 3.0)
        cr.curve_to(bx + 1.0, fy_top_outer, bx + 6.0, fy_top_outer, fx_l + 24.0, fy_top_outer + 3.5)
        cr.line_to(bx + bw * 0.50 - 54.0, fy_top_mid)
        cr.line_to(bx + bw * 0.50 + 54.0, fy_top_mid)
        cr.line_to(fx_r - 24.0, fy_top_outer + 3.5)
        cr.curve_to(bx + bw - 6.0, fy_top_outer, bx + bw - 1.0, fy_top_outer, bx + bw - 1.0, fy_top_outer + 3.0)
        # Sharp stepped shoulder wings tapering inward to expose the dark navy vertical rails
        cr.line_to(bx + bw - 1.0, fy_top_outer + 20.0)
        cr.line_to(fx_r, fy_top_outer + 32.0)
        # Vertical metallic right rail down to 45° beveled chin corner
        cr.line_to(fx_r, fy_bridge_bot - chin_cut)
        cr.curve_to(fx_r, fy_bridge_bot - chin_cut * 0.45, fx_r - chin_cut * 0.45, fy_bridge_bot, fx_r - chin_cut, fy_bridge_bot)
        cr.line_to(fx_l + chin_cut, fy_bridge_bot)
        cr.curve_to(fx_l + chin_cut * 0.45, fy_bridge_bot, fx_l, fy_bridge_bot - chin_cut * 0.45, fx_l, fy_bridge_bot - chin_cut)
        cr.line_to(fx_l, fy_top_outer + 32.0)
        cr.line_to(bx + 1.0, fy_top_outer + 20.0)
        cr.close_path()

    # Deep crisp drop shadow cast by titanium fascia onto the glossy black keypad frame
    cr.save()
    cr.translate(0.0, 3.0)
    _titanium_fascia_path()
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.65)
    cr.fill()
    cr.restore()

    _titanium_fascia_path()
    pa = cairo.LinearGradient(bx, fy_top_outer, bx + bw, fy_top_outer)
    if is_clear:
        # Bright satin brushed silver-titanium shield over crystal-clear shell
        pa.add_color_stop_rgb(0.00, 0.38, 0.39, 0.41)
        pa.add_color_stop_rgb(0.06, 0.70, 0.71, 0.73)
        pa.add_color_stop_rgb(0.14, 0.88, 0.89, 0.91)
        pa.add_color_stop_rgb(0.32, 0.64, 0.65, 0.67)
        pa.add_color_stop_rgb(0.55, 0.52, 0.53, 0.55)
        pa.add_color_stop_rgb(0.84, 0.45, 0.46, 0.48)
        pa.add_color_stop_rgb(0.93, 0.64, 0.65, 0.67)
        pa.add_color_stop_rgb(1.00, 0.32, 0.33, 0.35)
    else:
        pa.add_color_stop_rgb(0.00, 0.28, 0.27, 0.24)
        pa.add_color_stop_rgb(0.06, 0.58, 0.56, 0.51)
        pa.add_color_stop_rgb(0.14, 0.78, 0.76, 0.69)  # Crisp bright champagne-pewter metallic highlight
        pa.add_color_stop_rgb(0.32, 0.54, 0.52, 0.47)
        pa.add_color_stop_rgb(0.55, 0.43, 0.41, 0.37)
        pa.add_color_stop_rgb(0.84, 0.36, 0.34, 0.31)
        pa.add_color_stop_rgb(0.93, 0.52, 0.50, 0.45)
        pa.add_color_stop_rgb(1.00, 0.22, 0.21, 0.19)
    cr.set_source(pa)
    cr.fill_preserve()

    cr.save()
    cr.clip_preserve()
    paint_brushed_metal_grain(cr, bx, fy_top_outer, bw, fy_bridge_bot - fy_top_outer, vertical=False, alpha=0.032)
    # Soft top metallic brow highlight
    pat_brow = cairo.LinearGradient(0, fy_top_outer, 0, fy_top_outer + 30.0)
    pat_brow.add_color_stop_rgba(0.0, 1.0, 0.99, 0.92, 0.28)
    pat_brow.add_color_stop_rgba(1.0, 1.0, 0.99, 0.92, 0.0)
    cr.set_source(pat_brow)
    cr.rectangle(bx, fy_top_outer, bw, 30.0)
    cr.fill()
    # Sculpted metallic lower chin bevel highlight & shadow
    pat_lip = cairo.LinearGradient(0, fy_bridge_bot - 10.0, 0, fy_bridge_bot)
    pat_lip.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0)
    pat_lip.add_color_stop_rgba(0.55, 1.0, 0.99, 0.93, 0.22)
    pat_lip.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.45)
    cr.set_source(pat_lip)
    cr.rectangle(fx_l, fy_bridge_bot - 10.0, fx_r - fx_l, 10.0)
    cr.fill()
    cr.restore()

    cr.set_source_rgba(1.0, 0.99, 0.93, 0.34)
    cr.set_line_width(0.95)
    cr.stroke()

    # --- Contoured Glossy-Black QUANSHENG Brow Emblem + Dynamic RF-Arc LED Anchor ---
    arc_ox, arc_oy, logo_sc = draw_k10_logo_badge(cr, bx + bw * 0.505, by + 31.0, scale=0.92)
    rend._led_anchor = (arc_ox, arc_oy, logo_sc, 0.0, False)

    # --- Deep Sloped Titanium Rim + Glossy-Black LCD Lens Window (exact 40x30 mm caliper ratio!) ---
    lz_w = 198
    lz_h = 149
    lz_x = int(bx + (bw - lz_w) * 0.5)
    lz_y = int(by + 56)

    # Outer 3D sloped titanium chamfer framing the screen
    round_rect(cr, lz_x - 6.5, lz_y - 6.5, lz_w + 13.0, lz_h + 13.0, 14.0)
    pat_ch = cairo.LinearGradient(lz_x, lz_y - 6.5, lz_x, lz_y + lz_h + 6.5)
    pat_ch.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.58)
    pat_ch.add_color_stop_rgba(0.45, 0.0, 0.0, 0.0, 0.16)
    pat_ch.add_color_stop_rgba(0.86, 1.0, 0.98, 0.92, 0.28)
    pat_ch.add_color_stop_rgba(1.0, 1.0, 0.98, 0.92, 0.46)
    cr.set_source(pat_ch)
    cr.fill()

    # Deep glossy jet-black bezel lens
    round_rect(cr, lz_x, lz_y, lz_w, lz_h, 10.0)
    pat_lens = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.6, lz_y + lz_h)
    pat_lens.add_color_stop_rgb(0.0, 0.085, 0.09, 0.105)
    pat_lens.add_color_stop_rgb(0.35, 0.032, 0.036, 0.044)
    pat_lens.add_color_stop_rgb(1.0, 0.018, 0.020, 0.026)
    cr.set_source(pat_lens)
    cr.fill_preserve()

    # Subtle diagonal glass sheen across upper-left corner of glossy black bezel
    cr.save()
    cr.clip_preserve()
    cr.new_sub_path()
    cr.move_to(lz_x, lz_y)
    cr.line_to(lz_x + lz_w * 0.50, lz_y)
    cr.line_to(lz_x + lz_w * 0.20, lz_y + lz_h)
    cr.line_to(lz_x, lz_y + lz_h)
    cr.close_path()
    pat_gl = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.32, lz_y + lz_h)
    pat_gl.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.09)
    pat_gl.add_color_stop_rgba(0.55, 1.0, 1.0, 1.0, 0.02)
    pat_gl.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.0)
    cr.set_source(pat_gl)
    cr.fill()
    cr.restore()

    cr.set_source_rgba(1.0, 0.99, 0.96, 0.18)
    cr.set_line_width(0.95)
    cr.stroke()

    # Active ST7565 LCD window (exact 29x22 mm inside 40x30 mm black lens: 144x109 px, 1.321:1!)
    pad_x, pad_top, pad_bot = 27, 18, 22
    act_x, act_y = lz_x + pad_x, lz_y + pad_top
    act_w, act_h = lz_w - pad_x * 2, lz_h - pad_top - pad_bot
    if lcd_st.backlight_glow and lcd_st.backlight > 0:
        bg_c, _, _, _ = _lcd_colors_norm(lcd_st)
        cr.set_source_rgba(bg_c[0], bg_c[1], bg_c[2], 0.18)
        round_rect(cr, act_x - 2.0, act_y - 2.0, act_w + 4.0, act_h + 4.0, 3.5)
        cr.set_line_width(2.2)
        cr.stroke()
    rend._lcd_rect = (act_x, act_y, act_w, act_h)

    # --- Integrated 3-Key Quick Bar (`[A|B]`, `V/M`, `Band`) — V/M ~10x6 mm (50x30 px) ---
    qk_y = lz_y + lz_h + 14.0
    bar_x = lz_x + 1.0
    bar_w = float(lz_w) - 2.0
    bar_h = 30.0

    # Deeply beveled recessed pocket in titanium fascia
    round_rect(cr, bar_x - 3.5, qk_y - 3.5, bar_w + 7.0, bar_h + 7.0, 10.0)
    pat_qp = cairo.LinearGradient(0, qk_y - 3.5, 0, qk_y + bar_h + 3.5)
    pat_qp.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.65)
    pat_qp.add_color_stop_rgba(0.82, 0.0, 0.0, 0.0, 0.24)
    pat_qp.add_color_stop_rgba(1.0, 1.0, 0.99, 0.94, 0.38)
    cr.set_source(pat_qp)
    cr.fill()

    round_rect(cr, bar_x - 1.5, qk_y - 1.5, bar_w + 3.0, bar_h + 3.0, 8.0)
    cr.set_source_rgb(0.025, 0.028, 0.034)
    cr.fill()

    # Authentic caliper widths: A/B (~13.5mm), V/M (~10mm = 50px), Band (~12mm), separated by titanium ribs!
    # Registered as interactive keys (`ab`, `vm`, `band`) so clicking, hovering, and shortcuts work natively.
    q_gap = 6.5
    avail_w = bar_w - q_gap * 2.0
    q_widths = (avail_w * 0.39, avail_w * 0.275, avail_w * 0.335)
    qx_cur = bar_x
    for qi, ((qkn, qtxt, qstyle), qk_w) in enumerate(
        zip((("ab", "A/B", "k10-ab"), ("vm", "V/M", "k10-vm"), ("band", "Band", "k10-band")), q_widths)
    ):
        qx = qx_cur
        qy = qk_y + 1.0
        qh = bar_h - 2.0
        rend.hitboxes[qkn] = (qx, qy, qk_w, qh)
        rend._key_specs.append((qkn, qx, qy, qk_w, qh, qtxt, "", "", 4.0, True, False, qstyle))

        # Bright brushed metallic vertical divider rib between quick keys
        if qi < 2:
            div_x = qx + qk_w + 1.5
            round_rect(cr, div_x, qy + 0.5, q_gap - 3.0, qh - 1.0, 1.2)
            pat_vd = cairo.LinearGradient(div_x, qy, div_x + q_gap - 3.0, qy)
            if is_clear:
                pat_vd.add_color_stop_rgb(0.0, 0.48, 0.49, 0.51)
                pat_vd.add_color_stop_rgb(0.5, 0.88, 0.89, 0.91)
                pat_vd.add_color_stop_rgb(1.0, 0.40, 0.41, 0.43)
            else:
                pat_vd.add_color_stop_rgb(0.0, 0.36, 0.35, 0.32)
                pat_vd.add_color_stop_rgb(0.5, 0.78, 0.76, 0.70)
                pat_vd.add_color_stop_rgb(1.0, 0.30, 0.29, 0.26)
            cr.set_source(pat_vd)
            cr.fill()

        qx_cur += qk_w + q_gap

    # --- Sculpted Recessed Horizontal Shell Pill Bar (exoskeleton peeking through fascia window) ---
    acc_y = qk_y + bar_h + 10.5
    acc_x = bar_x
    acc_w = bar_w
    acc_h = 16.5

    round_rect(cr, acc_x - 2.5, acc_y - 2.5, acc_w + 5.0, acc_h + 5.0, 9.5)
    cr.set_source_rgb(0.025, 0.028, 0.035)
    cr.fill()
    cr.set_source_rgba(1.0, 0.99, 0.93, 0.30)
    cr.set_line_width(0.8)
    cr.move_to(acc_x + 8.0, acc_y + acc_h + 2.8)
    cr.line_to(acc_x + acc_w - 8.0, acc_y + acc_h + 2.8)
    cr.stroke()

    round_rect(cr, acc_x + 1.2, acc_y + 1.2, acc_w - 2.4, acc_h - 2.4, 6.8)
    pat_bar = cairo.LinearGradient(acc_x, acc_y, acc_x, acc_y + acc_h)
    if is_clear:
        pat_bar.add_color_stop_rgba(0.00, 0.94, 0.96, 0.99, 0.90)
        pat_bar.add_color_stop_rgba(0.45, 0.76, 0.80, 0.85, 0.82)
        pat_bar.add_color_stop_rgba(1.00, 0.58, 0.63, 0.68, 0.86)
    elif is_green:
        pat_bar.add_color_stop_rgb(0.00, 0.64, 0.98, 0.20)
        pat_bar.add_color_stop_rgb(0.45, 0.46, 0.86, 0.09)
        pat_bar.add_color_stop_rgb(1.00, 0.30, 0.64, 0.05)
    elif is_orange:
        pat_bar.add_color_stop_rgb(0.00, 1.00, 0.56, 0.18)
        pat_bar.add_color_stop_rgb(0.45, 0.94, 0.40, 0.08)
        pat_bar.add_color_stop_rgb(1.00, 0.66, 0.24, 0.03)
    else:
        pat_bar.add_color_stop_rgb(0.00, 0.28, 0.31, 0.39)
        pat_bar.add_color_stop_rgb(0.45, 0.175, 0.195, 0.255)
        pat_bar.add_color_stop_rgb(1.00, 0.105, 0.120, 0.165)
    cr.set_source(pat_bar)
    cr.fill_preserve()
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.48 if is_clear else (0.36 if (is_green or is_orange) else 0.22))
    cr.set_line_width(0.75)
    cr.stroke()

    # --- Sculpted Matte-Black 4×4 Keypad Basin (sleek compact horizontal keys + metallic row dividers) ---
    kp_x = fx_l + 9.0
    kp_y = fy_bridge_bot + 13.0
    kp_w = (fx_r - fx_l) - 18.0
    gap_c = 3.5
    gap_r = 5.5
    kw = (kp_w - gap_c * 3.0) / 4.0
    kh_nav = 32.0
    kh_num = 34.5
    total_kp_h = kh_nav + 3.0 * kh_num + 3.0 * gap_r

    # Subtle glossy inner bezel catchlight framing the keypad grid
    round_rect(cr, kp_x - 4.5, kp_y - 4.5, kp_w + 9.0, total_kp_h + 9.0, 14.0)
    cr.set_source_rgb(0.032, 0.035, 0.042)
    cr.fill_preserve()
    cr.set_source_rgba(0.82, 0.88, 0.98, 0.12)
    cr.set_line_width(0.8)
    cr.stroke()

    # Crisp satin-titanium horizontal divider ribs between every row & subtle trim below bottom row
    for r_i in range(4):
        if r_i == 0:
            ry_bar = kp_y + kh_nav + 1.8
        elif r_i < 3:
            ry_bar = kp_y + kh_nav + gap_r + r_i * (kh_num + gap_r) - gap_r + 1.8
        else:
            ry_bar = kp_y + total_kp_h + 2.2
        bar_inset = 10.0 if r_i == 3 else 2.0
        round_rect(cr, kp_x + bar_inset, ry_bar, kp_w - bar_inset * 2.0, 1.9, 0.9)
        pat_div = cairo.LinearGradient(kp_x, ry_bar, kp_x + kp_w, ry_bar)
        pat_div.add_color_stop_rgb(0.0, 0.18, 0.19, 0.22)
        pat_div.add_color_stop_rgb(0.18, 0.50, 0.52, 0.56)
        pat_div.add_color_stop_rgb(0.50, 0.38, 0.40, 0.44)
        pat_div.add_color_stop_rgb(0.82, 0.50, 0.52, 0.56)
        pat_div.add_color_stop_rgb(1.0, 0.18, 0.19, 0.22)
        cr.set_source(pat_div)
        cr.fill()

    corner_map = {(0, 0): "k10-tl", (0, 3): "k10-tr", (3, 0): "k10-bl", (3, 3): "k10-br"}
    for r_i, row_keys in enumerate(K10_PRO_MATRIX):
        ky = kp_y + (0.0 if r_i == 0 else (kh_nav + gap_r + (r_i - 1) * (kh_num + gap_r)))
        kh = kh_nav if r_i == 0 else kh_num
        for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
            kx = kp_x + c_i * (kw + gap_c)
            rend.hitboxes[kn] = (kx, ky, kw, kh)
            kstyle = corner_map.get((r_i, c_i), "k10")
            rend._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 2.6, r_i == 0, kn == "5", kstyle))
