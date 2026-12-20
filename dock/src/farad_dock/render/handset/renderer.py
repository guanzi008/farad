"""Multi-layer cached Cairo handset renderer for supported Quansheng UV-K hardware."""

from __future__ import annotations

import dataclasses
import math
from typing import Any

from ..lcd import FastLcdState, LcdLayerCache, LcdSettings, _lcd_colors_norm, paint_fast_lcd
from ..paint import clamp1, paint_brushed_metal_grain, round_rect
from .catalog import K1_MATRIX, K5_BOTTOM_MATRIX, compute_handset_geometry, radio_model
from .parts import (
    _draw_boxed_badge,
    draw_3d_keycap,
    draw_frosted_led,
    draw_hex_torx_bolt,
    draw_k1_keycap,
    draw_k1_side_shroud,
    draw_k5_side_shroud,
    draw_k10_keycap,
    draw_k10_logo_led,
    draw_k10_quick_key,
    draw_pango_text,
    draw_pcb_ic,
    draw_pcb_mounting_hole,
    draw_pcb_smd,
    draw_pcb_sot23,
    draw_pcb_trace,
    draw_pcb_via,
    draw_pcb_zif_connector,
    draw_phillips_screw,
    draw_quansheng_logo,
    draw_snap_dome,
    draw_top_flashlight,
)
from .spec import HandsetSpec
from .variants import build_k1_clear, build_k5_99, build_k5_black, build_k10_pro, build_uv5r_plus


class HandsetRenderer:
    """Photorealistic cached Cairo handset renderer (~0.7 ms/frame animated)."""

    def __init__(self) -> None:
        self._chassis_key: Any = None
        self._back_surf: Any = None
        self._chassis_surf: Any = None
        self._body_bx: float = 30.0
        self._lcd_rect: tuple[int, int, int, int] = (0, 0, 100, 60)
        self._torch_anchor: tuple[float, float, bool] | None = (180.0, 60.0, False)
        # (cx, top_y, width, height, style, accent_rgb)
        self._knob_anchor: tuple[float, float, float, float, str, tuple[float, float, float] | None] | None = None
        self._led_anchor: tuple[float, float, float, float, bool] = (96.0, 50.0, 22.0, 10.5, True)
        # (key_name, x, y, w, h, primary, sub1, sub2, radius, is_nav, homing, style)
        self._key_specs: list[tuple[str, float, float, float, float, str, str, str, float, bool, bool, str]] = []
        self._side_specs: list[tuple[str, float, float, float, float, bool, int]] = []
        self.hitboxes: dict[str, tuple[float, float, float, float]] = {}
        # Interactive bench/PCB hardware inspection hotspots: (id, title, detail, (x, y, w, h))
        self.probe_zones: list[tuple[str, str, str, tuple[float, float, float, float]]] = []
        self.lcd_cache = LcdLayerCache()
        self._spec: HandsetSpec = radio_model("k1")

    def _ensure_chassis(self, model: str, lcd_st: LcdSettings) -> None:
        import cairo

        spec = radio_model(model)
        self._spec = spec
        key = (spec.id, lcd_st.palette, lcd_st.backlight, lcd_st.backlight_glow, lcd_st.backlight_rgb)
        if key == self._chassis_key and self._chassis_surf is not None and self._back_surf is not None:
            return
        self._chassis_key = key
        W, H = compute_handset_geometry(model)
        back_surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, W, H)
        back_cr = cairo.Context(back_surf)
        surf = cairo.ImageSurface(cairo.FORMAT_ARGB32, W, H)
        cr = cairo.Context(surf)
        self.hitboxes.clear()
        self.probe_zones.clear()
        self._key_specs.clear()
        self._side_specs.clear()
        self._torch_anchor = None
        self._knob_anchor = None

        if spec.chassis == "k5v3":
            self._build_k5v3(back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k1-clear":
            build_k1_clear(self, back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k5-black":
            build_k5_black(self, back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k5-99":
            build_k5_99(self, back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "uv5r-plus":
            build_uv5r_plus(self, back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k10-pro":
            build_k10_pro(self, back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k1-naked":
            self._build_k1_naked(back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "pcb-r51":
            self._build_pcb_r51(back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "pcb-k1":
            self._build_pcb_k1(back_cr, cr, W, H, lcd_st, spec)
        elif spec.chassis == "k1-polymer":
            build_k1_clear(self, back_cr, cr, W, H, lcd_st, spec, transparent=False)
        else:
            self._build_k1(back_cr, cr, W, H, lcd_st, spec, metallic_armor=True)

        # Bake idle keycaps onto the cached chassis surface so steady streaming skips 16 text layouts/frame.
        for _kn, kx, ky, kw, kh, pri, s1, s2, rad, is_nav, nub, kstyle in self._key_specs:
            self._paint_key(cr, kx, ky, kw, kh, pri, s1, s2, rad, is_nav, nub, kstyle, 0.0, 0.0, spec)
        self._back_surf = back_surf
        self._chassis_surf = surf

    # =========================================================================
    # 1. Quansheng UV-K1(8) (Metallic Armor) & UV-K1 (Base Polymer) — Compact Mini-Kong
    # =========================================================================
    def _build_k1(
        self, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec, *, metallic_armor: bool
    ) -> None:
        """
        Studio-grade Quansheng UV-K1(8) faithfully matched to official orthographic CAD (`UV-K1（8）前视图.png`):
          • Smooth die-cast satin warm-titanium 4-lug armor plate with continuous S-curve waist transitions,
            refined calm satin flat front face, and soft 3D-shaded sloped outer screw cheeks
          • Sculpted ergonomic matte-black rubber side bumpers curving gently along both flanks
          • Sleek flush-contoured PTT (subtle blue outer edge) & low-profile SK1/SK2
          • Rectangular glossy-black QUANSHENG plaque with diagonal reflection
          • Pillowed metallic bezel around 194×144 glossy black LCD lens + 166×118 (1.40:1) ST7565 viewport
          • Stepped `"UHF/VHF Transceiver"` bar + dual-pip mic vent + full-width 4×4 keypad aligned with lower bolts
        """
        import cairo

        bx, by, bw, bh = 26.0, 62.0, W - 52.0, H - 74.0  # bw=276, bh=466
        self._body_bx = bx

        # Slim flush-contoured side keys matching real front-view CAD silhouette
        self._side_specs = [
            ("ptt",   bx - 5.0, by + 56.0, 8.0, 108.0, True, 0),
            ("side1", bx - 4.0, by + 186.0, 7.0, 32.0, False, 0),
            ("side2", bx - 4.0, by + 228.0, 7.0, 32.0, False, 0),
        ]
        for kn, sx, sy, sw, sh, _, _ in self._side_specs:
            self.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

        # Soft drop shadow
        round_rect(back_cr, bx + 3.0, by + 10.0, bw, bh, 12.0)
        back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.44)
        back_cr.fill()

        # Sculpted ergonomic matte-black textured rubber side bumpers (left & right flanks)
        grip_top, grip_bot = by + 40.0, by + bh - 114.0
        for is_right in (False, True):
            back_cr.new_path()
            if not is_right:
                back_cr.move_to(bx + 26.0, grip_top)
                back_cr.line_to(bx + 4.0, grip_top)
                back_cr.curve_to(bx - 3.0, grip_top + 14.0, bx - 3.5, grip_top + 60.0, bx - 2.5, grip_top + 140.0)
                back_cr.curve_to(bx - 1.5, grip_bot - 45.0, bx + 1.0, grip_bot - 12.0, bx + 5.0, grip_bot)
                back_cr.line_to(bx + 26.0, grip_bot)
                back_cr.close_path()
                pat_g = cairo.LinearGradient(bx - 3.5, 0, bx + 24.0, 0)
                pat_g.add_color_stop_rgb(0.00, 0.05, 0.055, 0.062)
                pat_g.add_color_stop_rgb(0.32, 0.165, 0.17, 0.185)
                pat_g.add_color_stop_rgb(0.70, 0.11, 0.115, 0.125)
                pat_g.add_color_stop_rgb(1.00, 0.04, 0.045, 0.052)
            else:
                back_cr.move_to(bx + bw - 26.0, grip_top)
                back_cr.line_to(bx + bw - 4.0, grip_top)
                back_cr.curve_to(bx + bw + 3.0, grip_top + 14.0, bx + bw + 3.5, grip_top + 60.0, bx + bw + 2.5, grip_top + 140.0)
                back_cr.curve_to(bx + bw + 1.5, grip_bot - 45.0, bx + bw - 1.0, grip_bot - 12.0, bx + bw - 5.0, grip_bot)
                back_cr.line_to(bx + bw - 26.0, grip_bot)
                back_cr.close_path()
                pat_g = cairo.LinearGradient(bx + bw - 24.0, 0, bx + bw + 3.5, 0)
                pat_g.add_color_stop_rgb(0.00, 0.04, 0.045, 0.052)
                pat_g.add_color_stop_rgb(0.30, 0.11, 0.115, 0.125)
                pat_g.add_color_stop_rgb(0.68, 0.165, 0.17, 0.185)
                pat_g.add_color_stop_rgb(1.00, 0.05, 0.055, 0.062)
            back_cr.set_source(pat_g)
            back_cr.fill_preserve()
            back_cr.set_source_rgba(1.0, 1.0, 1.0, 0.07)
            back_cr.set_line_width(0.8)
            back_cr.stroke()

        # Top hardware: stubby ribbed A1 rubber antenna + dark crown deck + tall fluted blue-stripe knob
        ax = bx + 48.0
        pat_ant = cairo.LinearGradient(ax - 24, 0, ax + 24, 0)
        pat_ant.add_color_stop_rgb(0.00, 0.06, 0.065, 0.075)
        pat_ant.add_color_stop_rgb(0.28, 0.27, 0.28, 0.30)
        pat_ant.add_color_stop_rgb(0.58, 0.16, 0.17, 0.19)
        pat_ant.add_color_stop_rgb(1.00, 0.045, 0.05, 0.06)
        cr.set_source(pat_ant)
        round_rect(cr, ax - 19.0, 2.0, 38.0, by + 2.0, 4.5)
        cr.fill()
        round_rect(cr, ax - 23.0, by - 20.0, 46.0, 22.0, 3.5)
        cr.fill()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.42)
        cr.set_line_width(1.0)
        for ry in (by - 15.0, by - 9.0):
            cr.move_to(ax - 22.0, ry)
            cr.line_to(ax + 22.0, ry)
            cr.stroke()
        round_rect(cr, ax - 9.0, 6.0, 18.0, 22.0, 3.8)
        cr.set_source_rgba(0.03, 0.035, 0.045, 0.56)
        cr.fill()
        draw_pango_text(cr, spec.antenna_label, ax, 17.0, font_desc="Adwaita Sans Bold 8.0", rgba=(0.74, 0.76, 0.80, 0.56), halign="center")

        # Top crown bridge & compact dark flashlight bezel (`k1_cad_tight.png`)
        round_rect(cr, bx + 12.0, by - 8.0, bw - 24.0, 14.0, 4.0)
        cr.set_source_rgb(0.08, 0.085, 0.095)
        cr.fill()
        tx = bx + bw * 0.49
        round_rect(cr, tx - 14.0, by - 14.0, 28.0, 14.0, 4.0)
        pat_tb = cairo.LinearGradient(tx - 14.0, 0, tx + 14.0, 0)
        pat_tb.add_color_stop_rgb(0.0, 0.07, 0.075, 0.085)
        pat_tb.add_color_stop_rgb(0.45, 0.22, 0.23, 0.25)
        pat_tb.add_color_stop_rgb(1.0, 0.06, 0.065, 0.075)
        cr.set_source(pat_tb)
        cr.fill()
        self._torch_anchor = (tx, by - 2.0, False)
        self.hitboxes["_torch"] = (tx - 18.0, by - 16.0, 36.0, 20.0)

        kx = bx + bw - 54.0
        self.register_volume_knob(
            kx,
            by - 36.0,
            58.0,
            40.0,
            style="k1-metal" if metallic_armor else "k1-polymer",
            accent=spec.accent if metallic_armor else None,
        )

        # Dark matte-black inner chassis & subtle bottom battery lip
        round_rect(cr, bx + 2.0, by + 3.0, bw - 4.0, bh - 3.0, 9.0)
        cr.set_source_rgb(0.075, 0.08, 0.09)
        cr.fill()

        # Frosted trapezoid status LED tucked neatly above left side of QUANSHENG plaque
        self._led_anchor = (bx + 60.0, by - 4.0, 22.0, 7.5, True)

        # --- Smooth Die-Cast Satin Warm-Titanium 4-Lug Armor Plate (`k1_cad_tight.png`) ---
        fx_l, fx_r = bx + 27.0, bx + bw - 27.0
        fy_t, fy_b = by + 2.0, by + bh - 8.0
        top_lug_y = fy_t + 36.0
        top_step_y = fy_t + 54.0
        bot_step_y = fy_b - 116.0
        bot_lug_y = fy_b - 96.0

        def _k1_armor_path() -> None:
            cr.new_sub_path()
            # Slightly arched top crown with smooth machined corner curves
            cr.move_to(bx + 10.0, fy_t + 1.5)
            cr.curve_to(bx + bw * 0.22, fy_t, bx + bw * 0.78, fy_t, bx + bw - 10.0, fy_t + 1.5)
            cr.curve_to(bx + bw - 2.5, fy_t + 2.5, bx + bw, fy_t + 5.5, bx + bw, fy_t + 12.0)
            # Upper-right ear -> smooth S-curve bevel sweeping inward into right waist rail
            cr.line_to(bx + bw, top_lug_y - 3.0)
            cr.curve_to(bx + bw, top_lug_y + 5.0, fx_r + 14.0, top_lug_y + 8.0, fx_r + 5.0, top_step_y - 4.0)
            cr.curve_to(fx_r + 1.0, top_step_y + 1.0, fx_r, top_step_y + 4.0, fx_r, top_step_y + 10.0)
            # Right waist rail -> smooth S-curve flare outward into lower-right ear
            cr.line_to(fx_r, bot_step_y - 8.0)
            cr.curve_to(fx_r, bot_step_y + 2.0, fx_r + 6.0, bot_step_y + 8.0, bx + bw - 6.0, bot_lug_y - 4.0)
            cr.curve_to(bx + bw - 1.0, bot_lug_y + 1.0, bx + bw, bot_lug_y + 5.0, bx + bw, bot_lug_y + 12.0)
            # Straight lower-right ear down to softly rounded bottom corner & flat bottom edge
            cr.line_to(bx + bw, fy_b - 8.0)
            cr.curve_to(bx + bw, fy_b - 2.0, bx + bw - 3.0, fy_b, bx + bw - 9.0, fy_b)
            cr.line_to(bx + 9.0, fy_b)
            cr.curve_to(bx + 3.0, fy_b, bx, fy_b - 2.0, bx, fy_b - 8.0)
            cr.line_to(bx, bot_lug_y + 12.0)
            cr.curve_to(bx, bot_lug_y + 5.0, bx + 1.0, bot_lug_y + 1.0, bx + 6.0, bot_lug_y - 4.0)
            cr.curve_to(fx_l - 6.0, bot_step_y + 8.0, fx_l, bot_step_y + 2.0, fx_l, bot_step_y - 8.0)
            cr.line_to(fx_l, top_step_y + 10.0)
            cr.curve_to(fx_l, top_step_y + 4.0, fx_l - 1.0, top_step_y + 1.0, fx_l - 5.0, top_step_y - 4.0)
            cr.curve_to(fx_l - 14.0, top_lug_y + 8.0, bx, top_lug_y + 5.0, bx, top_lug_y - 3.0)
            cr.line_to(bx, fy_t + 12.0)
            cr.curve_to(bx, fy_t + 5.5, bx + 2.5, fy_t + 2.5, bx + 10.0, fy_t + 1.5)
            cr.close_path()

        cr.save()
        cr.translate(0.0, 2.5)
        _k1_armor_path()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.56)
        cr.fill()
        cr.restore()

        # Calm, refined bead-blasted warm satin titanium-pewter base (NOT a striped tube!)
        _k1_armor_path()
        pat_m = cairo.LinearGradient(bx, fy_t, bx, fy_b)
        pat_m.add_color_stop_rgb(0.00, 0.65, 0.63, 0.59)
        pat_m.add_color_stop_rgb(0.14, 0.59, 0.57, 0.53)
        pat_m.add_color_stop_rgb(0.48, 0.62, 0.60, 0.56)
        pat_m.add_color_stop_rgb(0.84, 0.57, 0.55, 0.51)
        pat_m.add_color_stop_rgb(1.00, 0.50, 0.48, 0.44)
        cr.set_source(pat_m)
        cr.fill_preserve()

        cr.save()
        cr.clip_preserve()
        paint_brushed_metal_grain(cr, bx, fy_t, bw, fy_b - fy_t, vertical=False, alpha=0.018)

        # Soft 3D sloped outer screw cheeks (darker satin gunmetal-bronze outside fx_l / fx_r, zero harsh black lines!)
        pat_l = cairo.LinearGradient(bx, 0, fx_l + 4.0, 0)
        pat_l.add_color_stop_rgba(0.00, 0.08, 0.07, 0.06, 0.48)
        pat_l.add_color_stop_rgba(0.55, 0.08, 0.07, 0.06, 0.30)
        pat_l.add_color_stop_rgba(0.86, 0.08, 0.07, 0.06, 0.14)
        pat_l.add_color_stop_rgba(0.94, 1.00, 0.99, 0.94, 0.24)
        pat_l.add_color_stop_rgba(1.00, 1.00, 0.99, 0.94, 0.00)
        cr.set_source(pat_l)
        cr.rectangle(bx, fy_t, (fx_l - bx) + 4.0, fy_b - fy_t)
        cr.fill()

        pat_r = cairo.LinearGradient(fx_r - 4.0, 0, bx + bw, 0)
        pat_r.add_color_stop_rgba(0.00, 1.00, 0.99, 0.94, 0.00)
        pat_r.add_color_stop_rgba(0.06, 1.00, 0.99, 0.94, 0.24)
        pat_r.add_color_stop_rgba(0.14, 0.08, 0.07, 0.06, 0.14)
        pat_r.add_color_stop_rgba(0.45, 0.08, 0.07, 0.06, 0.30)
        pat_r.add_color_stop_rgba(1.00, 0.08, 0.07, 0.06, 0.50)
        cr.set_source(pat_r)
        cr.rectangle(fx_r - 4.0, fy_t, (bx + bw - fx_r) + 4.0, fy_b - fy_t)
        cr.fill()

        # Subtle top brow specular sheen & bottom chin bevel shadow
        pat_top = cairo.LinearGradient(0, fy_t, 0, fy_t + 14.0)
        pat_top.add_color_stop_rgba(0.0, 1.0, 0.99, 0.95, 0.34)
        pat_top.add_color_stop_rgba(1.0, 1.0, 0.99, 0.95, 0.0)
        cr.set_source(pat_top)
        cr.rectangle(bx, fy_t, bw, 14.0)
        cr.fill()

        pat_bot = cairo.LinearGradient(0, fy_b - 12.0, 0, fy_b)
        pat_bot.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0)
        pat_bot.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.32)
        cr.set_source(pat_bot)
        cr.rectangle(bx, fy_b - 12.0, bw, 12.0)
        cr.fill()
        cr.restore()

        cr.set_source_rgba(1.0, 0.99, 0.95, 0.34)
        cr.set_line_width(1.0)
        cr.stroke()

        # 4 machined silver-champagne hex-socket bolts seated in circular countersinks
        # (lower bolts aligned right beside the bottom-most keypad row, matching `k1_cad_tight.png`!)
        for bx_b, by_b in (
            (bx + 14.0, fy_t + 20.0),
            (bx + bw - 14.0, fy_t + 20.0),
            (bx + 14.0, fy_b - 50.0),
            (bx + bw - 14.0, fy_b - 50.0),
        ):
            cr.new_path()
            cr.arc(bx_b, by_b, 8.8, 0, 2 * math.pi)
            cr.set_source_rgba(0.06, 0.055, 0.05, 0.45)
            cr.fill()
            cr.new_path()
            cr.arc(bx_b, by_b, 8.8, 0, 2 * math.pi)
            cr.set_source_rgba(1.0, 0.99, 0.94, 0.22)
            cr.set_line_width(0.8)
            cr.stroke()
            draw_hex_torx_bolt(cr, bx_b, by_b, 5.8)

        # Rectangular glossy jet-black QUANSHENG plaque with diagonal glass sheen (`k1_cad_tight.png`)
        np_x, np_y, np_w, np_h = fx_l + 12.0, fy_t + 7.0, (fx_r - fx_l) - 24.0, 26.0
        round_rect(cr, np_x, np_y, np_w, np_h, 4.5)
        cr.set_source_rgb(0.04, 0.045, 0.055)
        cr.fill_preserve()
        cr.save()
        cr.clip_preserve()
        cr.new_sub_path()
        cr.move_to(np_x, np_y)
        cr.line_to(np_x + np_w * 0.56, np_y)
        cr.line_to(np_x + np_w * 0.42, np_y + np_h)
        cr.line_to(np_x, np_y + np_h)
        cr.close_path()
        gl = cairo.LinearGradient(np_x, np_y, np_x + np_w * 0.5, np_y + np_h)
        gl.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.16)
        gl.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, 0.02)
        cr.set_source(gl)
        cr.fill()
        cr.restore()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.78)
        cr.set_line_width(1.0)
        cr.stroke()
        draw_quansheng_logo(cr, np_x + np_w * 0.5, np_y + np_h * 0.53, scale=0.88)

        # Pillowed metallic bezel around glossy jet-black LCD lens (`k1_cad_tight.png`: wide, balanced, clean!)
        lz_w, lz_h = 192, 142
        lz_x = int(bx + (bw - lz_w) * 0.5)
        lz_y = int(fy_t + 44)

        # Deep sculpted pillowed cast-alloy bezel surround
        round_rect(cr, lz_x - 9.0, lz_y - 9.0, lz_w + 18.0, lz_h + 18.0, 15.0)
        pat_ch = cairo.LinearGradient(lz_x, lz_y - 9.0, lz_x, lz_y + lz_h + 9.0)
        pat_ch.add_color_stop_rgba(0.00, 0.04, 0.04, 0.04, 0.62)
        pat_ch.add_color_stop_rgba(0.35, 0.04, 0.04, 0.04, 0.22)
        pat_ch.add_color_stop_rgba(0.84, 1.00, 0.99, 0.94, 0.34)
        pat_ch.add_color_stop_rgba(1.00, 1.00, 0.99, 0.94, 0.52)
        cr.set_source(pat_ch)
        cr.fill()

        round_rect(cr, lz_x, lz_y, lz_w, lz_h, 9.5)
        pat_kl = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.6, lz_y + lz_h)
        pat_kl.add_color_stop_rgb(0.0, 0.085, 0.09, 0.105)
        pat_kl.add_color_stop_rgb(0.38, 0.032, 0.036, 0.044)
        pat_kl.add_color_stop_rgb(1.0, 0.018, 0.020, 0.026)
        cr.set_source(pat_kl)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 0.99, 0.95, 0.18)
        cr.set_line_width(0.95)
        cr.stroke()

        # Crisp balanced active ST7565 viewport inside glossy black lens (168×118 = 1.424:1, clean ~12px borders!)
        pad_x, pad_top, pad_bot = 12, 11, 13
        act_x, act_y = lz_x + pad_x, lz_y + pad_top
        act_w, act_h = lz_w - pad_x * 2, lz_h - pad_top - pad_bot
        if lcd_st.backlight_glow and lcd_st.backlight > 0:
            bg_c, _, _, _ = _lcd_colors_norm(lcd_st)
            cr.set_source_rgba(bg_c[0], bg_c[1], bg_c[2], 0.16)
            round_rect(cr, act_x - 2.0, act_y - 2.0, act_w + 4.0, act_h + 4.0, 3.5)
            cr.set_line_width(2.0)
            cr.stroke()
        self._lcd_rect = (act_x, act_y, act_w, act_h)

        # Stepped mid-bar ("UHF/VHF Transceiver") + dark horizontal shelf + dual-pip mic vent
        bar_y = lz_y + lz_h + 10.0
        pat_bar = cairo.LinearGradient(0, bar_y, 0, bar_y + 18.0)
        pat_bar.add_color_stop_rgb(0.00, 0.72, 0.70, 0.65)
        pat_bar.add_color_stop_rgb(0.25, 0.63, 0.61, 0.56)
        pat_bar.add_color_stop_rgb(1.00, 0.56, 0.54, 0.50)
        cr.set_source(pat_bar)
        cr.rectangle(fx_l + 2.0, bar_y, (fx_r - fx_l) - 4.0, 18.0)
        cr.fill()
        draw_pango_text(
            cr, spec.tagline, fx_r - 8.0, bar_y + 9.0,
            font_desc="Adwaita Sans Medium 8.4", rgba=(0.06, 0.06, 0.07, 0.90), halign="right", valign="center",
        )
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.68)
        cr.rectangle(fx_l + 2.0, bar_y + 18.0, (fx_r - fx_l) - 4.0, 3.2)
        cr.fill()

        mic_x, mic_y, mic_w, mic_h = fx_r - 36.0, bar_y + 23.0, 26.0, 6.2
        round_rect(cr, mic_x, mic_y, mic_w, mic_h, 2.8)
        cr.set_source_rgb(0.025, 0.03, 0.036)
        cr.fill()
        for px_m in (mic_x + 5.5, mic_x + 15.5):
            round_rect(cr, px_m, mic_y + 1.4, 5.2, 3.4, 1.0)
            cr.set_source_rgba(0.62, 0.60, 0.58, 0.76)
            cr.fill()

        # Full-width 4×4 flush-milled K1 keypad aligned cleanly with lower bolts
        kp_x, kp_y, kp_w = fx_l + 2.0, bar_y + 34.0, (fx_r - fx_l) - 4.0
        gap_c = 5.0
        gap_r = 9.5
        kw = (kp_w - gap_c * 3.0) / 4.0
        kh_nav, kh_num = 35.5, 32.5

        for r_i, row_keys in enumerate(K1_MATRIX):
            ky = kp_y + (0.0 if r_i == 0 else (kh_nav + gap_r + (r_i - 1) * (kh_num + gap_r)))
            kh = kh_nav if r_i == 0 else kh_num
            for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
                kx = kp_x + c_i * (kw + gap_c)
                self.hitboxes[kn] = (kx, ky, kw, kh)
                self._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 4.8, r_i == 0, kn == "5", "k1"))
                if r_i < 3:
                    sl_w = kw * 0.72
                    sl_x = kx + (kw - sl_w) * 0.5
                    sl_y = ky + kh + 3.0
                    round_rect(cr, sl_x, sl_y, sl_w, 4.2, 1.6)
                    cr.set_source_rgb(0.03, 0.035, 0.04)
                    cr.fill()
                    cr.set_source_rgba(1.0, 0.99, 0.95, 0.22)
                    cr.set_line_width(0.65)
                    cr.move_to(sl_x + 2, sl_y + 4.7)
                    cr.line_to(sl_x + sl_w - 2, sl_y + 4.7)
                    cr.stroke()

    # =========================================================================
    # 2. Quansheng UV-K5 v3 / UV-K5(8) / UV-K6 (Brushed Metallic Upper Armor)
    # =========================================================================
    def _build_k5v3(self, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec) -> None:
        import cairo

        bx, by, bw, bh = 31.0, 62.0, W - 47.0, H - 76.0
        self._body_bx = bx

        self._side_specs = [
            ("ptt",   bx - 7.0, by + 58.0, 10.5, 118.0, True, 0),
            ("side1", bx - 5.5, by + 188.0, 9.0, 34.0, False, 0),
            ("side2", bx - 5.5, by + 232.0, 9.0, 34.0, False, 0),
        ]
        for kn, sx, sy, sw, sh, _, _ in self._side_specs:
            self.hitboxes[kn] = (sx - 5.0, sy, sw + 7.0, sh)

        round_rect(back_cr, bx + 4, by + 11, bw, bh, 20)
        back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.42)
        back_cr.fill()
        draw_k5_side_shroud(back_cr, bx, by, bh, self._side_specs)

        round_rect(back_cr, bx + bw - 7.0, by + 48.0, 13.5, bh - 188.0, 5.5)
        pat_rb = cairo.LinearGradient(bx + bw - 7.0, 0, bx + bw + 6.5, 0)
        pat_rb.add_color_stop_rgb(0.0, 0.05, 0.055, 0.065)
        pat_rb.add_color_stop_rgb(0.62, 0.17, 0.18, 0.20)
        pat_rb.add_color_stop_rgb(1.0, 0.06, 0.065, 0.075)
        back_cr.set_source(pat_rb)
        back_cr.fill()

        # Tapered whip antenna + torch + iconic orange-capped V-notch knob + shoulder guard ear
        ax = bx + 62.0
        pat_ant = cairo.LinearGradient(ax - 24, 0, ax + 24, 0)
        pat_ant.add_color_stop_rgb(0.0, 0.07, 0.08, 0.09)
        pat_ant.add_color_stop_rgb(0.32, 0.29, 0.30, 0.32)
        pat_ant.add_color_stop_rgb(0.65, 0.17, 0.18, 0.19)
        pat_ant.add_color_stop_rgb(1.0, 0.05, 0.06, 0.07)
        cr.set_source(pat_ant)
        cr.new_path()
        cr.move_to(ax - 25, by + 4)
        cr.line_to(ax - 21, 2)
        cr.line_to(ax + 21, 2)
        cr.line_to(ax + 25, by + 4)
        cr.close_path()
        cr.fill()

        tx = bx + bw * 0.49
        self._torch_anchor = (tx, by, True)
        self.hitboxes["_torch"] = (tx - 18, by - 16, 36, 20)

        kx = bx + bw - 62.0
        self.register_volume_knob(kx, by - 44.0, 62.0, 48.0, style="v-notch", accent=spec.accent)

        br, bg_t, bb = spec.body_tone
        is_bright_body = max(br, bg_t, bb) > 0.40

        cr.new_path()
        cr.move_to(bx + bw - 22, by + 6)
        cr.line_to(bx + bw - 22, by - 14)
        cr.curve_to(bx + bw - 14, by - 16, bx + bw - 12, by - 36, bx + bw - 9, by - 40)
        cr.line_to(bx + bw - 2, by - 40)
        cr.line_to(bx + bw + 2, by + 6)
        cr.close_path()
        cr.set_source_rgb(br * 0.94, bg_t * 0.94, bb * 0.94)
        cr.fill()

        self._led_anchor = (bx + 86.0, by - 7.5, 20.0, 9.5, True)

        # Contoured waist body (`UVK6.1.png` charcoal / `media_1795271400430` safety orange)
        waist_in = 5.0
        wy_t, wy_b = by + 238.0, by + 360.0
        cr.new_sub_path()
        cr.move_to(bx + 20, by)
        cr.line_to(bx + bw - 20, by)
        cr.curve_to(bx + bw, by, bx + bw, by + 10, bx + bw, by + 22)
        cr.line_to(bx + bw, wy_t - 10)
        cr.curve_to(bx + bw, wy_t + 6, bx + bw - waist_in, wy_t + 14, bx + bw - waist_in, wy_t + 26)
        cr.line_to(bx + bw - waist_in, wy_b - 18)
        cr.curve_to(bx + bw - waist_in, wy_b, bx + bw - 1.5, wy_b + 10, bx + bw - 1.5, wy_b + 24)
        cr.line_to(bx + bw - 1.5, by + bh - 20)
        cr.curve_to(bx + bw - 1.5, by + bh, bx + bw - 16, by + bh, bx + bw - 24, by + bh)
        cr.line_to(bx + 24, by + bh)
        cr.curve_to(bx + 16, by + bh, bx + 1.5, by + bh, bx + 1.5, by + bh - 20)
        cr.line_to(bx + 1.5, wy_b + 24)
        cr.curve_to(bx + 1.5, wy_b + 10, bx + waist_in, wy_b, bx + waist_in, wy_b - 18)
        cr.line_to(bx + waist_in, wy_t + 26)
        cr.curve_to(bx + waist_in, wy_t + 14, bx, wy_t + 6, bx, wy_t - 10)
        cr.line_to(bx, by + 22)
        cr.curve_to(bx, by + 10, bx, by, bx + 20, by)
        cr.close_path()
        pat_b = cairo.LinearGradient(bx, by, bx + bw, by)
        if is_bright_body:
            pat_b.add_color_stop_rgb(0.00, clamp1(br * 0.82), clamp1(bg_t * 0.78), clamp1(bb * 0.74))
            pat_b.add_color_stop_rgb(0.05, clamp1(br * 1.08), clamp1(bg_t * 1.22), clamp1(bb * 1.40))
            pat_b.add_color_stop_rgb(0.14, br, bg_t, bb)
            pat_b.add_color_stop_rgb(0.50, br * 0.94, bg_t * 0.92, bb * 0.90)
            pat_b.add_color_stop_rgb(0.86, br * 0.96, bg_t * 0.94, bb * 0.92)
            pat_b.add_color_stop_rgb(0.95, clamp1(br * 1.05), clamp1(bg_t * 1.15), clamp1(bb * 1.30))
            pat_b.add_color_stop_rgb(1.00, clamp1(br * 0.74), clamp1(bg_t * 0.68), clamp1(bb * 0.62))
        else:
            pat_b.add_color_stop_rgb(0.00, clamp1(br * 1.25), clamp1(bg_t * 1.25), clamp1(bb * 1.25))
            pat_b.add_color_stop_rgb(0.05, clamp1(br * 2.35), clamp1(bg_t * 2.35), clamp1(bb * 2.35))
            pat_b.add_color_stop_rgb(0.14, br * 1.08, bg_t * 1.08, bb * 1.08)
            pat_b.add_color_stop_rgb(0.50, br * 0.90, bg_t * 0.90, bb * 0.90)
            pat_b.add_color_stop_rgb(0.86, br * 1.05, bg_t * 1.05, bb * 1.05)
            pat_b.add_color_stop_rgb(0.95, clamp1(br * 2.20), clamp1(bg_t * 2.20), clamp1(bb * 2.20))
            pat_b.add_color_stop_rgb(1.00, clamp1(br * 1.15), clamp1(bg_t * 1.15), clamp1(bb * 1.15))
        cr.set_source(pat_b)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 if is_bright_body else 0.12)
        cr.set_line_width(1.0)
        cr.stroke()

        for fi in range(3):
            round_rect(cr, bx + bw - 16.0 + fi * 3.8, wy_t + 14.0, 2.0, 96.0, 1.0)
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.25 if is_bright_body else 0.45)
            cr.fill()

        cr.set_source_rgb(br * 0.78, bg_t * 0.78, bb * 0.78)
        round_rect(cr, bx + 28, by + bh - 2, 26, 6, 2)
        round_rect(cr, bx + bw - 54, by + bh - 2, 26, 6, 2)
        cr.fill()

        # Brushed metallic upper armor plate
        ux, uy, uw, uh = bx + 5.0, by + 4.0, bw - 10.0, 230.0
        cr.new_sub_path()
        cr.move_to(ux + 14, uy)
        cr.line_to(ux + uw - 14, uy)
        cr.line_to(ux + uw, uy + 14)
        cr.line_to(ux + uw, uy + uh - 26)
        cr.line_to(ux + uw - 22, uy + uh)
        cr.line_to(ux + 22, uy + uh)
        cr.line_to(ux, uy + uh - 26)
        cr.line_to(ux, uy + 14)
        cr.close_path()
        pat_u = cairo.LinearGradient(ux, uy, ux + uw, uy)
        for stop, rgb in spec.armor_stops:
            pat_u.add_color_stop_rgb(stop, *rgb)
        cr.set_source(pat_u)
        cr.fill_preserve()
        cr.save()
        cr.clip_preserve()
        paint_brushed_metal_grain(cr, ux, uy, uw, uh, vertical=True, alpha=0.025)
        cr.restore()
        cr.set_source_rgba(1.0, 0.99, 0.96, 0.34)
        cr.set_line_width(1.1)
        cr.stroke()

        lz_w = int(uw - 74)
        lz_h = int(round(lz_w / 1.38))
        lz_x = int(ux + (uw - lz_w) * 0.5)
        lz_y = int(uy + 26)
        round_rect(cr, lz_x - 6.5, lz_y - 6.5, lz_w + 13.0, lz_h + 13.0, 12.5)
        pat_k5ch = cairo.LinearGradient(lz_x, lz_y - 6.5, lz_x, lz_y + lz_h + 6.5)
        pat_k5ch.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.52)
        pat_k5ch.add_color_stop_rgba(0.55, 0.0, 0.0, 0.0, 0.12)
        pat_k5ch.add_color_stop_rgba(1.0, 1.0, 0.99, 0.96, 0.38)
        cr.set_source(pat_k5ch)
        cr.fill()
        round_rect(cr, lz_x, lz_y, lz_w, lz_h, 8.5)
        pat_k5l = cairo.LinearGradient(lz_x, lz_y, lz_x + lz_w * 0.6, lz_y + lz_h)
        pat_k5l.add_color_stop_rgb(0.0, 0.09, 0.095, 0.11)
        pat_k5l.add_color_stop_rgb(0.42, 0.036, 0.040, 0.050)
        pat_k5l.add_color_stop_rgb(1.0, 0.020, 0.023, 0.030)
        cr.set_source(pat_k5l)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22)
        cr.set_line_width(0.95)
        cr.stroke()
        if lcd_st.backlight_glow and lcd_st.backlight > 0:
            bg_c, _, _, _ = _lcd_colors_norm(lcd_st)
            cr.set_source_rgba(bg_c[0], bg_c[1], bg_c[2], 0.20)
            round_rect(cr, lz_x + 8, lz_y + 8, lz_w - 16, lz_h - 16, 4.5)
            cr.set_line_width(2.2)
            cr.stroke()
        self._lcd_rect = (lz_x + 10, lz_y + 9, lz_w - 20, lz_h - 20)

        m_w, m_h = 62.0, 32.0
        m_x, m_y = ux + 28.0, lz_y + lz_h + 11.0
        np_x, np_y, np_w, np_h = m_x + m_w + 14.0, m_y + 1.0, uw - (m_w + 92.0), 32.0
        round_rect(cr, np_x, np_y, np_w, np_h, 6)
        cr.set_source_rgb(0.20, 0.21, 0.23)
        cr.fill_preserve()
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.50)
        cr.set_line_width(1.0)
        cr.stroke()
        draw_quansheng_logo(cr, np_x + np_w * 0.5, np_y + np_h * 0.52, scale=0.72)

        for bx_s, by_s in (
            (lz_x + 4.0, uy + 16.0),
            (lz_x + lz_w - 4.0, uy + 16.0),
            (ux + 20.0, lz_y + lz_h - 12.0),
            (ux + uw - 24.0, np_y + np_h * 0.5),
        ):
            cr.new_path()
            cr.arc(bx_s, by_s, 10.6, 0, 2 * math.pi)
            cr.set_source_rgba(0.26, 0.26, 0.27, 0.52)
            cr.fill()
            draw_hex_torx_bolt(cr, bx_s, by_s, 5.8)

        # Two deep horizontal pill speaker bars (colored to match body polymer on UV-K5(8) Safety Orange!)
        mid_y = uy + uh + 14.0
        col_x, col_w = bx + 22.0, 44.0
        gx = col_x + col_w + 18.0
        gw = (bx + bw - 26.0) - gx
        for i in range(2):
            gy = mid_y + 2.0 + i * 40.0
            round_rect(cr, gx - 4, gy, gw + 4, 28.0, 10.0)
            cr.set_source_rgba(0.035, 0.04, 0.045, 0.72 if is_bright_body else 1.0)
            cr.fill()
            round_rect(cr, gx + 1, gy + 4.5, gw - 6, 19.0, 6.5)
            pat_sl = cairo.LinearGradient(0, gy + 4.5, 0, gy + 23.5)
            if is_bright_body:
                pat_sl.add_color_stop_rgb(0.0, clamp1(br * 1.08), clamp1(bg_t * 1.18), clamp1(bb * 1.32))
                pat_sl.add_color_stop_rgb(0.55, br * 0.96, bg_t * 0.94, bb * 0.92)
                pat_sl.add_color_stop_rgb(1.0, br * 0.76, bg_t * 0.72, bb * 0.68)
            else:
                pat_sl.add_color_stop_rgb(0.0, 0.27, 0.28, 0.30)
                pat_sl.add_color_stop_rgb(0.55, 0.17, 0.18, 0.20)
                pat_sl.add_color_stop_rgb(1.0, 0.10, 0.11, 0.12)
            cr.set_source(pat_sl)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 if is_bright_body else 0.12)
            cr.set_line_width(0.8)
            cr.stroke()

        round_rect(cr, bx + bw - 42.0, mid_y + 92.0, 14.0, 7.0, 3.5)
        cr.set_source_rgb(0.035, 0.04, 0.045)
        cr.fill()

        self._build_k5_keypad_dish(cr, bx, by, bw, bh, mid_y, m_x, m_y, m_w, m_h, col_x, col_w, is_bright_body=is_bright_body)

    # =========================================================================
    # 3. Shared UV-K5 Keypad Dish Helper
    # =========================================================================
    def _build_k5_keypad_dish(
        self,
        cr: Any,
        bx: float,
        by: float,
        bw: float,
        bh: float,
        mid_y: float,
        m_x: float,
        m_y: float,
        m_w: float,
        m_h: float,
        col_x: float,
        col_w: float,
        *,
        is_bright_body: bool = False,
    ) -> None:
        dish_top = mid_y + 84.0
        dish_step = dish_top + 26.0
        dish_bot = by + bh - 14.0
        cr.new_path()
        cr.move_to(bx + 20, dish_top)
        cr.line_to(bx + 78, dish_top)
        cr.curve_to(bx + 94, dish_top, bx + 100, dish_step, bx + 116, dish_step)
        cr.line_to(bx + bw - 20, dish_step)
        cr.curve_to(bx + bw - 12, dish_step, bx + bw - 10, dish_step + 8, bx + bw - 10, dish_step + 16)
        cr.line_to(bx + bw - 10, dish_bot - 14)
        cr.curve_to(bx + bw - 10, dish_bot, bx + bw - 20, dish_bot, bx + bw - 30, dish_bot)
        cr.line_to(bx + 30, dish_bot)
        cr.curve_to(bx + 18, dish_bot, bx + 12, dish_bot - 6, bx + 12, dish_bot - 16)
        cr.line_to(bx + 12, dish_top + 10)
        cr.curve_to(bx + 12, dish_top, bx + 16, dish_top, bx + 20, dish_top)
        cr.close_path()
        if is_bright_body:
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.09)
        else:
            cr.set_source_rgba(0.035, 0.04, 0.05, 0.68)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 if is_bright_body else 0.10)
        cr.set_line_width(1.0)
        cr.stroke()

        nav_specs = [
            ("menu", m_x, m_y, m_w, m_h, "M", "[A]", "", 8.0, True, False, "k5"),
            ("up",   col_x, mid_y, col_w, 35.0, "_CHEV_UP_", "[B]", "", 9.0, True, False, "k5"),
            ("down", col_x, mid_y + 41.0, col_w, 35.0, "_CHEV_DN_", "[C]", "", 9.0, True, False, "k5"),
            ("exit", bx + 20.0, dish_top + 4.0, 62.0, 25.0, "EXIT", "[D]", "", 10.0, True, False, "k5"),
        ]
        for sp in nav_specs:
            self.hitboxes[sp[0]] = (sp[1], sp[2], sp[3], sp[4])
            self._key_specs.append(sp)

        kp_x, kp_y, kp_w = bx + 20.0, dish_step + 8.0, bw - 40.0
        gap_c, gap_r, kh = 6.0, 6.5, 29.0
        kw = (kp_w - gap_c * 3.0) / 4.0
        for r_i, row_keys in enumerate(K5_BOTTOM_MATRIX):
            ky = kp_y + r_i * (kh + gap_r)
            for c_i, (kn, pri, s1, s2) in enumerate(row_keys):
                kx = kp_x + c_i * (kw + gap_c)
                self.hitboxes[kn] = (kx, ky, kw, kh)
                self._key_specs.append((kn, kx, ky, kw, kh, pri, s1, s2, 12.0, False, kn == "5", "k5"))

    # =========================================================================
    # 3. Developer View: UV-K1 Open Shell (No Top Cover — `K1_VIEW_D_FRONT.png`)
    # =========================================================================
    def _build_k1_naked(
        self, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
    ) -> None:
        import cairo

        bx, by, bw, bh = 32.0, 58.0, W - 48.0, H - 70.0
        self._body_bx = bx
        self._side_specs = [
            ("ptt", 9.0, by + 56.0, 26.0, 114.0, True, 0),
            ("side1", 12.0, by + 180.0, 23.0, 35.0, False, 2),
            ("side2", 12.0, by + 223.0, 23.0, 35.0, False, 1),
        ]
        for kn, sx, sy, sw, sh, _p, _d in self._side_specs:
            self.hitboxes[kn] = (sx - 2.0, sy, sw + 4.0, sh)

        # Exposed stubby antenna base + top rotary shaft (no decorative outer collar)
        ant_cx = bx + 54.0
        round_rect(back_cr, ant_cx - 19.0, 4.0, 38.0, by + 8.0, 5.0)
        pat_ant = cairo.LinearGradient(ant_cx - 19.0, 0, ant_cx + 19.0, 0)
        pat_ant.add_color_stop_rgb(0.0, 0.08, 0.085, 0.095)
        pat_ant.add_color_stop_rgb(0.5, 0.19, 0.20, 0.22)
        pat_ant.add_color_stop_rgb(1.0, 0.06, 0.065, 0.075)
        back_cr.set_source(pat_ant)
        back_cr.fill()

        kn_x, kn_w = bx + bw - 82.0, 52.0
        self.register_volume_knob(kn_x + kn_w * 0.5, 16.0, kn_w, by - 8.0, style="k1-naked", accent=None)

        # Left side shroud
        draw_k1_side_shroud(back_cr, bx, by, bh, self._side_specs)

        # Matte-black molded inner housing (exposed without anodized armor plate)
        round_rect(cr, bx, by, bw, bh, 18.0)
        pat_b = cairo.LinearGradient(bx, by, bx + bw, by + bh)
        pat_b.add_color_stop_rgb(0.0, 0.135, 0.14, 0.15)
        pat_b.add_color_stop_rgb(0.5, 0.095, 0.10, 0.11)
        pat_b.add_color_stop_rgb(1.0, 0.07, 0.075, 0.085)
        cr.set_source(pat_b)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.09)
        cr.set_line_width(1.0)
        cr.stroke()

        # 4 exposed black screw bosses where the top armor plate mounts
        for sx, sy in ((bx + 18.0, by + 22.0), (bx + bw - 18.0, by + 22.0), (bx + 18.0, by + bh - 34.0), (bx + bw - 18.0, by + bh - 34.0)):
            cr.new_path()
            cr.arc(sx, sy, 6.2, 0, 2 * math.pi)
            cr.set_source_rgb(0.05, 0.055, 0.06)
            cr.fill()
            cr.new_path()
            cr.arc(sx, sy, 2.8, 0, 2 * math.pi)
            cr.set_source_rgb(0.55, 0.44, 0.22)  # Brass threaded insert
            cr.fill()

        # Exposed mic pinhole above LCD right
        cr.new_path()
        cr.arc(bx + bw - 48.0, by + 32.0, 4.5, 0, 2 * math.pi)
        cr.set_source_rgb(0.03, 0.032, 0.036)
        cr.fill()

        self._torch_anchor = (bx + bw * 0.50, by + 2.0, True)
        self.hitboxes["_torch"] = (bx + bw * 0.50 - 20.0, by - 14.0, 40.0, 26.0)
        self._led_anchor = (ant_cx + 30.0, by - 9.0, 22.0, 9.0, True)

        # Exposed ST7565 LCD plastic carrier frame (exact 1.50:1 glass ratio)
        lz_w = 228
        lz_h = int(round(lz_w / 1.46))  # 156 -> inner 216x144
        lz_x = int(bx + (bw - lz_w) * 0.5)
        lz_y = int(by + 48)
        round_rect(cr, lz_x - 6, lz_y - 6, lz_w + 12, lz_h + 12, 6.0)
        cr.set_source_rgb(0.15, 0.16, 0.175)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12)
        cr.set_line_width(1.0)
        cr.stroke()
        round_rect(cr, lz_x, lz_y, lz_w, lz_h, 4.0)
        cr.set_source_rgb(0.045, 0.05, 0.058)
        cr.fill()
        self._lcd_rect = (lz_x + 6, lz_y + 6, lz_w - 12, lz_h - 12)
        lcd_y, lcd_h = lz_y + 6, lz_h - 12

        # Exposed white/copper snap-dome keypad sheet (exact `K1_VIEW_D_FRONT.png` right half!)
        kp_x, kp_y, kp_w, kp_h = bx + 20.0, lcd_y + lcd_h + 24.0, bw - 40.0, bh - (lcd_y - by + lcd_h + 38.0)
        # Molded black chassis recess lip framing the snap-dome sheet
        round_rect(cr, kp_x - 3.5, kp_y - 3.5, kp_w + 7.0, kp_h + 7.0, 8.5)
        cr.set_source_rgb(0.035, 0.038, 0.045)
        cr.fill()
        round_rect(cr, kp_x, kp_y, kp_w, kp_h, 6.0)
        pat_sheet = cairo.LinearGradient(kp_x, kp_y, kp_x + kp_w, kp_y + kp_h)
        pat_sheet.add_color_stop_rgb(0.0, 0.94, 0.95, 0.92)
        pat_sheet.add_color_stop_rgb(1.0, 0.87, 0.88, 0.84)
        cr.set_source(pat_sheet)
        cr.fill_preserve()
        cr.set_source_rgba(0.68, 0.44, 0.16, 0.72)
        cr.set_line_width(1.3)
        cr.stroke()

        # Translucent amber-copper Kapton flex ribbon tail peeking on left + routed row/column traces
        cr.set_source_rgb(0.74, 0.45, 0.15)
        cr.rectangle(kp_x + 1.5, kp_y + 18.0, 9.0, kp_h - 36.0)
        cr.fill()
        cr.set_source_rgba(0.76, 0.48, 0.16, 0.42)
        cr.set_line_width(1.3)
        for row_i in range(4):
            ry = kp_y + 24.0 + row_i * ((kp_h - 48.0) / 3.0)
            cr.move_to(kp_x + 11.0, ry)
            cr.line_to(kp_x + kp_w - 11.0, ry)
        cr.stroke()

        # 6 horizontal black acoustic speaker slots with fine metallic mesh & dual golden SMD backlight LEDs
        col_step = (kp_w - 28.0) / 4.0
        row_step = (kp_h - 24.0) / 4.0
        slot_w = (kp_w - 42.0) * 0.46
        for r_slot in range(3):
            sy = kp_y + 12.0 + (r_slot + 1) * row_step - 4.0
            for c_slot in range(2):
                sx = kp_x + 16.0 + c_slot * (slot_w + 10.0)
                round_rect(cr, sx, sy, slot_w, 8.0, 3.2)
                cr.set_source_rgb(0.04, 0.045, 0.055)
                cr.fill()
                cr.set_source_rgba(0.50, 0.54, 0.58, 0.22)
                cr.set_line_width(0.55)
                for mx in range(int(sx + 5), int(sx + slot_w - 4), 5):
                    cr.move_to(mx, sy + 1.2)
                    cr.line_to(mx, sy + 6.8)
                cr.stroke()
                # Amber-copper bridge tab + glowing warm SMD backlight LED (`K1_VIEW_D_FRONT.png`)
                round_rect(cr, sx + slot_w * 0.5 - 6.0, sy + 1.0, 12.0, 6.0, 1.2)
                cr.set_source_rgb(0.70, 0.44, 0.14)
                cr.fill()
                round_rect(cr, sx + slot_w * 0.5 - 3.2, sy + 1.8, 6.4, 4.4, 0.8)
                cr.set_source_rgb(0.98, 0.84, 0.30)
                cr.fill()

        self.probe_zones.extend(
            [
                ("_fpc_sheet", "4×4 Metal Snap-Dome Flex Sheet", "Tactile stainless domes + 6× SMD backlight LEDs", (kp_x, kp_y, 26.0, kp_h)),
                ("_mic_port", "Front Acoustic Mic Port", "Molded sound channel to electret capsule", (bx + bw - 56.0, by + 24.0, 18.0, 18.0)),
            ]
        )

        # 4×4 interactive stainless snap domes
        for r_i, row_keys in enumerate(K1_MATRIX):
            cy = kp_y + 12.0 + (r_i + 0.5) * row_step
            for c_i, (kn, pri, _s1, _s2) in enumerate(row_keys):
                cx = kp_x + 14.0 + (c_i + 0.5) * col_step
                d_sz = 33.0
                lbl = "<" if pri == "_K1_LT_" else (">" if pri == "_K1_GT_" else pri[:1] if len(pri) > 2 else pri)
                self.hitboxes[kn] = (cx - d_sz * 0.5, cy - d_sz * 0.5, d_sz, d_sz)
                self._key_specs.append((kn, cx - d_sz * 0.5, cy - d_sz * 0.5, d_sz, d_sz, lbl, "", "", 16.5, r_i == 0, False, "dome"))

    # =========================================================================
    # 4. Developer View: Bare R51-V2.1 Green PCB + Mounted ST7565 LCD (`media_1795270657071`)
    # =========================================================================
    def _build_pcb_r51(
        self, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
    ) -> None:
        import cairo

        bx, by, bw, bh = 38.0, 56.0, W - 76.0, H - 68.0
        self._body_bx = bx

        # Bare tactile side-switch micro-buttons soldered along the left PCB edge
        self._side_specs = [
            ("ptt", bx - 10.0, by + 162.0, 12.0, 26.0, True, 0),
            ("side1", bx - 10.0, by + 206.0, 12.0, 19.0, False, 0),
            ("side2", bx - 10.0, by + 236.0, 12.0, 19.0, False, 0),
        ]
        for kn, sx, sy, sw, sh, _p, _d in self._side_specs:
            self.hitboxes[kn] = (sx - 4.0, sy - 2.0, sw + 8.0, sh + 4.0)

        # Soft workbench drop shadow beneath PCB
        round_rect(back_cr, bx + 4, by + 10, bw, bh, 20.0)
        back_cr.set_source_rgba(0.0, 0.0, 0.0, 0.45)
        back_cr.fill()

        # Top-edge exposed hardware: Brass threaded SMA bulkhead + knurled nut, amber Kapton LED tab, steel encoder shaft
        sma_x = bx + 42.0
        round_rect(back_cr, sma_x - 16.0, 24.0, 32.0, by - 16.0, 3.0)
        pat_sma = cairo.LinearGradient(sma_x - 16.0, 0, sma_x + 16.0, 0)
        pat_sma.add_color_stop_rgb(0.0, 0.48, 0.38, 0.16)
        pat_sma.add_color_stop_rgb(0.32, 0.96, 0.84, 0.48)
        pat_sma.add_color_stop_rgb(0.68, 0.72, 0.58, 0.28)
        pat_sma.add_color_stop_rgb(1.0, 0.38, 0.28, 0.12)
        back_cr.set_source(pat_sma)
        back_cr.fill()
        back_cr.set_source_rgba(0.22, 0.14, 0.03, 0.68)
        back_cr.set_line_width(1.15)
        for ty in range(28, int(by - 4), 4):
            back_cr.move_to(sma_x - 15.0, ty)
            back_cr.line_to(sma_x + 15.0, ty)
        back_cr.stroke()
        round_rect(back_cr, sma_x - 19.5, by - 11.0, 39.0, 13.0, 2.0)
        back_cr.set_source(pat_sma)
        back_cr.fill()

        # Golden Kapton flex bridge + translucent 5mm clear glass dome LED at top center
        led_cx = bx + bw * 0.49
        round_rect(back_cr, led_cx - 17.0, by - 14.0, 34.0, 18.0, 3.0)
        back_cr.set_source_rgb(0.74, 0.45, 0.10)
        back_cr.fill()
        back_cr.new_path()
        back_cr.arc(led_cx, by - 25.0, 11.0, math.pi, 2 * math.pi)
        back_cr.line_to(led_cx + 11.0, by - 11.0)
        back_cr.line_to(led_cx - 11.0, by - 11.0)
        back_cr.close_path()
        pat_dome = cairo.LinearGradient(led_cx - 11.0, 0, led_cx + 11.0, 0)
        pat_dome.add_color_stop_rgba(0.0, 0.68, 0.72, 0.76, 0.78)
        pat_dome.add_color_stop_rgba(0.35, 0.96, 0.98, 1.0, 0.92)
        pat_dome.add_color_stop_rgba(0.75, 0.72, 0.76, 0.80, 0.82)
        pat_dome.add_color_stop_rgba(1.0, 0.50, 0.54, 0.58, 0.74)
        back_cr.set_source(pat_dome)
        back_cr.fill_preserve()
        back_cr.set_source_rgba(1.0, 1.0, 1.0, 0.55)
        back_cr.set_line_width(0.8)
        back_cr.stroke()
        # Internal metallic anvil + post lead frame inside clear glass LED
        back_cr.set_source_rgb(0.48, 0.52, 0.56)
        back_cr.rectangle(led_cx - 4.2, by - 23.0, 2.8, 10.0)
        back_cr.rectangle(led_cx + 1.4, by - 25.0, 2.8, 12.0)
        back_cr.fill()

        # Bare brushed stainless cylindrical rotary potentiometer shaft (top right, animated dynamically)
        sh_x = bx + bw - 32.0
        self.register_volume_knob(sh_x, 8.0, 22.0, by, style="bare-shaft", accent=None)

        # Right-edge exposed chrome Kenwood 3.5mm + 2.5mm audio jacks & steel USB-C shell
        for jy, jh, is_usb in ((by + 88.0, 20.0, False), (by + 120.0, 17.0, False), (by + 150.0, 24.0, True)):
            round_rect(back_cr, bx + bw - 3.0, jy, 10.5 if not is_usb else 7.5, jh, 2.5)
            back_cr.set_source_rgb(0.76, 0.78, 0.80) if is_usb else back_cr.set_source_rgb(0.62, 0.64, 0.67)
            back_cr.fill_preserve()
            back_cr.set_source_rgba(0.12, 0.14, 0.16, 0.72)
            back_cr.set_line_width(0.8)
            back_cr.stroke()
            if not is_usb:
                round_rect(back_cr, bx + bw + 3.0, jy + 3.5, 3.8, jh - 7.0, 1.0)
                back_cr.set_source_rgb(0.11, 0.12, 0.14)
                back_cr.fill()

        # Dark translucent fiberglass FR-4 base substrate (etch-trench color)
        round_rect(cr, bx, by, bw, bh, 20.0)
        pat_fr4 = cairo.LinearGradient(bx, by, bx + bw, by + bh)
        pat_fr4.add_color_stop_rgb(0.00, 0.065, 0.285, 0.140)
        pat_fr4.add_color_stop_rgb(0.50, 0.052, 0.235, 0.115)
        pat_fr4.add_color_stop_rgb(1.00, 0.042, 0.195, 0.095)
        cr.set_source(pat_fr4)
        cr.fill_preserve()
        cr.set_source_rgba(0.52, 0.82, 0.56, 0.58)
        cr.set_line_width(1.6)
        cr.stroke()

        # Raised brighter-green copper ground-pour islands & realistic routed 45° traces under solder mask!
        cr.save()
        round_rect(cr, bx + 2.5, by + 2.5, bw - 5.0, bh - 5.0, 18.0)
        cr.clip()

        # Continuous glossy emerald-green R51 copper ground pour (NO artificial parallel sample stripes!)
        pat_cu = cairo.LinearGradient(bx, by, bx + bw, by + bh)
        pat_cu.add_color_stop_rgb(0.0, 0.155, 0.535, 0.255)
        pat_cu.add_color_stop_rgb(0.45, 0.115, 0.445, 0.215)
        pat_cu.add_color_stop_rgb(1.0, 0.085, 0.355, 0.175)
        cr.set_source(pat_cu)
        round_rect(cr, bx + 4.5, by + 4.5, bw - 9.0, bh - 9.0, 17.0)
        cr.fill()

        # Subtle glossy diagonal solder-mask specular sheen across real fiberglass board
        pat_gl = cairo.LinearGradient(bx, by + 120.0, bx + bw, by + 380.0)
        pat_gl.add_color_stop_rgba(0.00, 1.0, 1.0, 1.0, 0.0)
        pat_gl.add_color_stop_rgba(0.46, 1.0, 1.0, 1.0, 0.065)
        pat_gl.add_color_stop_rgba(0.54, 1.0, 1.0, 1.0, 0.0)
        cr.set_source(pat_gl)
        cr.rectangle(bx, by, bw, bh)
        cr.fill()

        # Real organic point-to-point copper traces (dark etch-clearance trenches + raised copper trace inside)
        real_traces = [
            # MENU dome to MCU/under-LCD bus
            [(bx + 54, by + 180), (bx + 66, by + 180), (bx + 66, by + 158)],
            # SPI flash 25Q64 pins to upper-left decoupling & MCU vias
            [(bx + 84, by + 272), (bx + 84, by + 248), (bx + 102, by + 230), (bx + 102, by + 206)],
            [(bx + 96, by + 280), (bx + 114, by + 280), (bx + 128, by + 266), (bx + 128, by + 244)],
            # Audio amp LM4890 to SP+/SP- speaker pads & electret mic
            [(bx + 174, by + 300), (bx + 202, by + 300), (bx + 216, by + 288), (bx + 240, by + 288)],
            [(bx + 174, by + 306), (bx + 214, by + 306), (bx + 226, by + 318)],
            # Right-side Kenwood audio jack routing into upper-right SMD cluster
            [(bx + 258, by + 168), (bx + 228, by + 168), (bx + 216, by + 180), (bx + 216, by + 206)],
            [(bx + 258, by + 184), (bx + 236, by + 184), (bx + 224, by + 196), (bx + 224, by + 230)],
            # Keypad matrix column bus feeding bottom domes
            [(bx + 76, by + 312), (bx + 76, by + 344), (bx + 91, by + 356)],
            [(bx + 144, by + 316), (bx + 144, by + 346)],
        ]
        for pts in real_traces:
            draw_pcb_trace(cr, pts, width=1.35)
        # Additional fine 45° copper signal buses between MCU/Flash/Audio/Keypad
        for pts in (
            [(bx + 80, by + 258), (bx + 108, by + 258), (bx + 122, by + 244), (bx + 148, by + 244)],
            [(bx + 80, by + 264), (bx + 112, by + 264), (bx + 126, by + 250), (bx + 154, by + 250)],
            [(bx + 158, by + 256), (bx + 184, by + 256), (bx + 196, by + 268), (bx + 196, by + 292)],
            [(bx + 162, by + 262), (bx + 180, by + 262), (bx + 190, by + 272), (bx + 190, by + 292)],
            [(bx + 104, by + 312), (bx + 104, by + 338), (bx + 116, by + 350)],
            [(bx + 198, by + 318), (bx + 198, by + 346)],
        ):
            draw_pcb_trace(cr, pts, width=1.0)

        # Left-edge exposed tin-plated ground shield castellations & solder fillets
        for cy_tab in (by + 98.0, by + 128.0, by + 188.0, by + 266.0):
            round_rect(cr, bx - 1.0, cy_tab, 9.0, 12.0, 2.2)
            pat_sn = cairo.LinearGradient(bx, cy_tab, bx + 8.5, cy_tab + 11.5)
            pat_sn.add_color_stop_rgb(0.0, 0.94, 0.96, 0.98)
            pat_sn.add_color_stop_rgb(0.55, 0.72, 0.75, 0.78)
            pat_sn.add_color_stop_rgb(1.0, 0.48, 0.52, 0.56)
            cr.set_source(pat_sn)
            cr.fill()

        # Asymmetric brushed ENIG gold ground plane polygon directly under LCD with drilled thermal vias!
        cr.new_path()
        cr.move_to(bx + 72.0, by + 162.0)
        cr.line_to(bx + 144.0, by + 162.0)
        cr.line_to(bx + 144.0, by + 194.0)
        cr.line_to(bx + 122.0, by + 206.0)
        cr.line_to(bx + 72.0, by + 206.0)
        cr.close_path()
        pat_au = cairo.LinearGradient(bx + 72.0, by + 162.0, bx + 144.0, by + 206.0)
        pat_au.add_color_stop_rgb(0.0, 0.94, 0.82, 0.48)
        pat_au.add_color_stop_rgb(0.50, 0.80, 0.66, 0.34)
        pat_au.add_color_stop_rgb(1.0, 0.60, 0.48, 0.22)
        cr.set_source(pat_au)
        cr.fill_preserve()
        cr.set_source_rgba(1.0, 0.96, 0.82, 0.28)
        cr.set_line_width(0.6)
        cr.stroke()

        # Stitched ENIG gold thermal vias + solder-mask-tented emerald micro-vias
        for vx, vy in (
            (bx + 82, by + 171), (bx + 98, by + 171), (bx + 114, by + 171), (bx + 132, by + 171),
            (bx + 82, by + 188), (bx + 132, by + 188), (bx + 112, by + 199),
        ):
            draw_pcb_via(cr, vx, vy, gold=True, r=2.3)
        for vx, vy in (
            (bx + 168, by + 216), (bx + 186, by + 228), (bx + 208, by + 246),
            (bx + 124, by + 258), (bx + 140, by + 276), (bx + 224, by + 278),
            (bx + 240, by + 240), (bx + 240, by + 256), (bx + 240, by + 274),
            (bx + 152, by + 278), (bx + 166, by + 282), (bx + 112, by + 306),
            (bx + 132, by + 318), (bx + 186, by + 324), (bx + 208, by + 306),
        ):
            draw_pcb_via(cr, vx, vy, gold=False, r=2.0)

        # Bright circular ENIG/tin test points along right speaker/debug edge
        for tpx, tpy in ((bx + 242, by + 294), (bx + 242, by + 306), (bx + 144, by + 244), (bx + 214, by + 218)):
            cr.new_path()
            cr.arc(tpx, tpy, 3.6, 0, 2 * math.pi)
            cr.set_source_rgb(0.90, 0.78, 0.40)
            cr.fill_preserve()
            cr.set_source_rgba(0.28, 0.22, 0.08, 0.55)
            cr.set_line_width(0.6)
            cr.stroke()
        cr.restore()

        # Crisp white PCB silkscreen (`R51-V2.1`, `YL13`, `XHR 2547`, `SP`)
        draw_pango_text(cr, "R51-V2.1", bx + bw * 0.54, by + 216.0, font_desc="Monospace Bold 7.6", rgba=(0.96, 0.99, 0.96, 0.94), halign="center")
        draw_pango_text(cr, "YL13", bx + bw * 0.54, by + 227.0, font_desc="Monospace Bold 6.2", rgba=(0.92, 0.96, 0.92, 0.84), halign="center")
        draw_pango_text(cr, "XHR 2547", bx + bw * 0.62, by + 244.0, font_desc="Monospace 6.8", rgba=(0.90, 0.96, 0.90, 0.78), halign="center")
        draw_pango_text(cr, "SP", bx + bw - 22.0, by + 286.0, font_desc="Monospace Bold 6.0", rgba=(0.94, 0.98, 0.94, 0.88), halign="center")

        # Macro-photo black SMD ICs (SPI Flash 25Q64, Audio Amp LM4890, LDO) with white courtyards & shiny gull-wing leads
        draw_pcb_ic(cr, bx + 72.0, by + 272.0, 23.0, 21.0, n_pins=4, vertical_pins=False, line1="PUYA", line2="25Q64")
        draw_pcb_ic(cr, bx + 152.0, by + 294.0, 22.0, 15.0, n_pins=4, vertical_pins=False, line1="4890")
        draw_pcb_ic(cr, bx + 190.0, by + 204.0, 15.0, 15.0, n_pins=3, vertical_pins=False)

        # SOT-23 transistors & regulators scattered across audio/power rail
        for sx_t, sy_t, fl_t in (
            (bx + 118.0, by + 240.0, False),
            (bx + 178.0, by + 276.0, True),
            (bx + 218.0, by + 236.0, False),
            (bx + 114.0, by + 292.0, True),
        ):
            draw_pcb_sot23(cr, sx_t, sy_t, flip=fl_t)

        # Dense 0402 SMD ceramic capacitors & black chip resistors with silkscreen courtyards & tin fillets
        smd_parts = [
            (bx + 156, by + 168, True, False), (bx + 166, by + 168, False, False), (bx + 178, by + 176, True, True),
            (bx + 198, by + 168, False, False), (bx + 212, by + 168, True, False), (bx + 158, by + 186, True, True),
            (bx + 72, by + 226, False, False), (bx + 84, by + 226, True, False), (bx + 72, by + 238, True, False),
            (bx + 84, by + 238, False, True), (bx + 98, by + 234, True, False), (bx + 110, by + 250, False, False),
            (bx + 102, by + 276, True, True), (bx + 102, by + 286, False, True), (bx + 138, by + 294, True, False),
            (bx + 138, by + 304, False, False), (bx + 182, by + 298, True, False), (bx + 194, by + 298, False, True),
            (bx + 212, by + 262, True, False), (bx + 224, by + 262, True, False), (bx + 218, by + 296, False, False),
            (bx + 116, by + 274, True, False), (bx + 126, by + 274, False, False), (bx + 164, by + 270, True, True),
            (bx + 180, by + 270, False, True), (bx + 196, by + 272, True, False), (bx + 206, by + 226, False, True),
        ]
        for px_s, py_s, is_cap, horiz in smd_parts:
            draw_pcb_smd(cr, px_s, py_s, is_cap=is_cap, horiz=horiz)

        # Electret microphone brushed silver can + dark acoustic felt mesh (lower right)
        mic_cx, mic_cy = bx + bw - 32.0, by + 322.0
        cr.new_path()
        cr.arc(mic_cx, mic_cy, 15.0, 0, 2 * math.pi)
        cr.set_source_rgb(0.74, 0.76, 0.78)
        cr.fill()
        cr.new_path()
        cr.arc(mic_cx, mic_cy, 11.8, 0, 2 * math.pi)
        cr.set_source_rgb(0.14, 0.15, 0.165)
        cr.fill()
        cr.new_path()
        cr.arc(mic_cx, mic_cy, 11.8, 0, 2 * math.pi)
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18)
        cr.set_line_width(0.8)
        cr.stroke()

        # 3 machined silver Phillips pan-head mounting screws (matching exact R51 screw locations!)
        for scx, scy in ((bx + 90.0, by + 208.0), (bx + bw - 25.0, by + 188.0), (bx + bw * 0.50, by + bh - 14.0)):
            draw_phillips_screw(cr, scx, scy, 7.0)

        # Gold SWD Debug Test Pads (`GND`, `CLK`, `DIO`, `3V3`) along lower-right PCB edge!
        swd_x = bx + bw - 12.5
        swd_y0 = by + bh - 108.0
        for idx_p, (pad_lbl, is_sq) in enumerate((("GND", True), ("CLK", False), ("DIO", False), ("3V3", False))):
            py = swd_y0 + idx_p * 21.5
            cr.set_source_rgb(0.90, 0.76, 0.36)
            if is_sq:
                cr.rectangle(swd_x - 4.6, py - 4.6, 9.2, 9.2)
            else:
                cr.new_path()
                cr.arc(swd_x, py, 4.6, 0, 2 * math.pi)
            cr.fill_preserve()
            cr.set_source_rgba(0.32, 0.24, 0.08, 0.65)
            cr.set_line_width(0.6)
            cr.stroke()
            draw_pango_text(cr, pad_lbl, swd_x - 8.0, py, font_desc="Monospace Bold 5.2", rgba=(0.94, 0.98, 0.94, 0.88), halign="right", valign="center")

        # Register interactive bench probe zones (hover for pinout HUD; click SWD to open Hardware/SWD)
        self.probe_zones.extend(
            [
                ("_swd", "SWD Debug Header (Click to open SWD)", "PY32F071 · PA13 SWDIO · PA14 SWCLK · GND · 3V3", (swd_x - 28.0, swd_y0 - 8.0, 36.0, 82.0)),
                ("_flash", "PY25Q16HB / 25Q64 · SPI2 NOR Flash", "KernFS v2.1 storage · 4 KB erase sectors · DMA1", (bx + 68.0, by + 268.0, 31.0, 29.0)),
                ("_amp", "LM4890 · 1W BTL Audio Power Amp", "AF speaker driver -> SP+ / SP- pads", (bx + 148.0, by + 290.0, 30.0, 22.0)),
                ("_mic", "Electret Condenser Microphone", "Front acoustic felt capsule -> BK4829 MIC_IN", (mic_cx - 16.0, mic_cy - 16.0, 32.0, 32.0)),
                ("_sma", "50 Ω SMA RF Bulkhead", "VHF/UHF PA & LNA feed (BK4829)", (sma_x - 20.0, 22.0, 40.0, by - 18.0)),
            ]
        )

        # Flush top-mounted ST7565 LCD module in white polycarbonate carrier + glossy black stamped top lip!
        self._torch_anchor = (led_cx, by - 14.0, True)
        self.hitboxes["_torch"] = (led_cx - 16.0, by - 36.0, 32.0, 30.0)
        self._led_anchor = (bx + 24.0, by + 154.0, 11.0, 6.5, True)

        lcd_w, lcd_h = 208, 140  # Exact 1.485:1 physical ST7565 glass window!
        lcd_x = int(bx + (bw - lcd_w) * 0.5)
        lcd_y = int(by + 12)
        self._lcd_rect = (lcd_x, lcd_y, lcd_w, lcd_h)
        round_rect(cr, lcd_x - 10, lcd_y - 10, lcd_w + 20, lcd_h + 18, 4.0)
        cr.set_source_rgb(0.94, 0.95, 0.93)
        cr.fill_preserve()
        cr.set_source_rgba(0.12, 0.14, 0.16, 0.45)
        cr.set_line_width(0.9)
        cr.stroke()
        round_rect(cr, lcd_x - 6, lcd_y - 10, lcd_w + 12, lcd_h + 14, 2.0)
        cr.set_source_rgb(0.075, 0.08, 0.09)
        cr.fill()
        cr.set_source_rgb(0.95, 0.96, 0.94)
        cr.rectangle(lcd_x - 10, lcd_y - 2, 4, lcd_h + 6)
        cr.rectangle(lcd_x + lcd_w + 6, lcd_y - 2, 4, lcd_h + 6)
        cr.fill()

        # 4 Left-column snap domes (MENU, UP, DOWN, EXIT) with individual white circular silkscreen rings
        left_x = bx + 38.0
        for kn, pri, ly in (("menu", "M", by + 180.0), ("up", "▲", by + 230.0), ("down", "▼", by + 272.0), ("exit", "E", by + 322.0)):
            d_sz = 32.0
            self.hitboxes[kn] = (left_x - d_sz * 0.5, ly - d_sz * 0.5, d_sz, d_sz)
            self._key_specs.append((kn, left_x - d_sz * 0.5, ly - d_sz * 0.5, d_sz, d_sz, pri, "", "", 16.0, True, False, "dome"))

        # Signature R51 tight vertical white silkscreen stadium capsules wrapping each 3-dome numeric column!
        kp_x0 = bx + 38.0
        col_gap = 53.0
        row_y0 = by + 368.0
        row_gap = 42.0
        for c_i in range(4):
            cx_col = kp_x0 + c_i * col_gap
            round_rect(cr, cx_col - 19.0, row_y0 - 19.0, 38.0, row_gap * 2.0 + 38.0, 19.0)
            cr.set_source_rgba(0.96, 0.98, 0.96, 0.92)
            cr.set_line_width(2.0)
            cr.stroke()

        for r_i, row_keys in enumerate(K5_BOTTOM_MATRIX):
            cy = row_y0 + r_i * row_gap
            for c_i, (kn, pri, _s1, _s2) in enumerate(row_keys):
                cx = kp_x0 + c_i * col_gap
                d_sz = 31.0
                self.hitboxes[kn] = (cx - d_sz * 0.5, cy - d_sz * 0.5, d_sz, d_sz)
                self._key_specs.append((kn, cx - d_sz * 0.5, cy - d_sz * 0.5, d_sz, d_sz, pri, "", "", 15.5, False, kn == "5", "dome-col"))

        # Tiny glowing amber/warm-white 0603 SMD keypad LEDs beside domes
        led_alpha = 0.92 if lcd_st.backlight > 0 else 0.30
        for lx_smd, ly_smd in (
            (bx + 24.0, by + 206.0), (bx + 24.0, by + 298.0),
            (bx + 65.0, by + 388.0), (bx + 65.0, by + 430.0),
            (bx + 171.0, by + 388.0), (bx + 171.0, by + 430.0),
        ):
            round_rect(cr, lx_smd - 4.0, ly_smd - 2.5, 8.0, 5.0, 1.0)
            cr.set_source_rgb(0.90, 0.92, 0.90)
            cr.fill()
            round_rect(cr, lx_smd - 2.3, ly_smd - 1.5, 4.6, 3.0, 0.6)
            cr.set_source_rgba(0.98, 0.86, 0.34, led_alpha)
            cr.fill()

    # =========================================================================
    # 5. Developer View: Authentic K1-V5.0 Bare Green PCB (`K1_VIEW_B_RECTO.png`)
    # =========================================================================
    def _build_pcb_k1(
        self, back_cr: Any, cr: Any, W: int, H: int, lcd_st: LcdSettings, spec: HandsetSpec
    ) -> None:
        """
        Authentic compact Quansheng UV-K1 (`K1-V5.0 / ZG13`) Bare Front PCB traced from `K1_VIEW_B_RECTO.png`:
          • True compact 1:1.56 CNC-routed FR-4 emerald solder-mask board (stops cleanly below PY25Q16HB & ZIF)
          • Squat silver/brass SMA bulkhead, 5mm clear glass LED on Kapton flex, tall stainless D-shaft on brass collar
          • Full-width white LCD carrier with thick glossy-black top bezel bar
          • Exact component layout: BK1080 (mid-left), SS14 diode, LM4890 (mid-right), SP pads, K1-V5.0/ZG13 silkscreen,
            PUYA PY25Q16HB SPI Flash (bottom-left), white vertical ZIF FPC connector (bottom-right), and 4 gold SWD pads
        """
        import cairo

        bx, by, bw, bh = 42.0, 62.0, W - 84.0, H - 80.0  # 244 × 388 true compact K1-V5.0 proportions
        self._body_bx = bx

        # Bare tactile side-switch micro-buttons along left PCB edge
        self._side_specs = [
            ("ptt", bx - 9.0, by + 114.0, 10.5, 24.0, True, 0),
            ("side1", bx - 9.0, by + 150.0, 10.5, 16.0, False, 0),
            ("side2", bx - 9.0, by + 176.0, 10.5, 16.0, False, 0),
        ]
        for kn, sx, sy, sw, sh, _p, _d in self._side_specs:
            self.hitboxes[kn] = (sx - 4.0, sy - 2.0, sw + 8.0, sh + 4.0)

        # Authentic K1-V5.0 CNC-routed notched PCB perimeter path (`K1_VIEW_B_RECTO.png`)
        def _pcb_outline(target_cr: Any, pad: float = 0.0, dy: float = 0.0) -> None:
            x0, y0, w0, h0 = bx - pad, by + dy - pad * 0.5, bw + pad * 2.0, bh + pad
            target_cr.new_sub_path()
            target_cr.move_to(x0 + 10.0, y0)
            target_cr.line_to(x0 + w0 - 12.0, y0)
            target_cr.curve_to(x0 + w0 - 5.0, y0, x0 + w0 - 4.0, y0 + 4.0, x0 + w0 - 4.0, y0 + 10.0)
            target_cr.line_to(x0 + w0 - 4.0, y0 + 24.0)
            # Top-right mounting ear bulge
            target_cr.line_to(x0 + w0 + 3.0, y0 + 29.0)
            target_cr.line_to(x0 + w0 + 3.0, y0 + 54.0)
            target_cr.line_to(x0 + w0 - 4.0, y0 + 60.0)
            target_cr.line_to(x0 + w0 - 4.0, y0 + h0 - 32.0)
            # Bottom-right rounded cutout around battery latch tab
            target_cr.line_to(x0 + w0 - 22.0, y0 + h0 - 32.0)
            target_cr.curve_to(x0 + w0 - 32.0, y0 + h0 - 32.0, x0 + w0 - 34.0, y0 + h0 - 24.0, x0 + w0 - 34.0, y0 + h0 - 14.0)
            target_cr.line_to(x0 + w0 - 34.0, y0 + h0 - 4.0)
            target_cr.curve_to(x0 + w0 - 34.0, y0 + h0, x0 + w0 - 38.0, y0 + h0, x0 + w0 - 44.0, y0 + h0)
            target_cr.line_to(x0 + 38.0, y0 + h0)
            target_cr.curve_to(x0 + 32.0, y0 + h0, x0 + 28.0, y0 + h0 - 4.0, x0 + 28.0, y0 + h0 - 10.0)
            target_cr.line_to(x0 + 28.0, y0 + h0 - 20.0)
            target_cr.curve_to(x0 + 28.0, y0 + h0 - 30.0, x0 + 20.0, y0 + h0 - 32.0, x0 + 10.0, y0 + h0 - 32.0)
            target_cr.line_to(x0 + 4.0, y0 + h0 - 32.0)
            target_cr.curve_to(x0, y0 + h0 - 32.0, x0, y0 + h0 - 38.0, x0, y0 + h0 - 44.0)
            target_cr.line_to(x0, y0 + 34.0)
            target_cr.line_to(x0 + 6.0, y0 + 28.0)
            target_cr.line_to(x0 + 6.0, y0 + 8.0)
            target_cr.curve_to(x0 + 6.0, y0 + 2.0, x0 + 7.5, y0, x0 + 10.0, y0)
            target_cr.close_path()

        # Symmetric two-pass ambient shadow matching exact CNC board contour
        for spad, salpha in ((3.5, 0.16), (1.5, 0.24)):
            _pcb_outline(back_cr, pad=spad, dy=6.5)
            back_cr.set_source_rgba(0.0, 0.0, 0.0, salpha)
            back_cr.fill()

        # Top-edge exposed hardware (`K1_VIEW_B_RECTO.png`):
        # 1) Squat stepped silver threaded SMA barrel on wider brass collar (top-left)
        sma_x = bx + 36.0
        pat_br = cairo.LinearGradient(sma_x - 22.0, 0, sma_x + 22.0, 0)
        pat_br.add_color_stop_rgb(0.00, 0.48, 0.36, 0.14)
        pat_br.add_color_stop_rgb(0.32, 0.95, 0.84, 0.48)
        pat_br.add_color_stop_rgb(0.68, 0.72, 0.58, 0.26)
        pat_br.add_color_stop_rgb(1.00, 0.38, 0.28, 0.10)
        pat_ag = cairo.LinearGradient(sma_x - 16.0, 0, sma_x + 16.0, 0)
        pat_ag.add_color_stop_rgb(0.00, 0.44, 0.46, 0.48)
        pat_ag.add_color_stop_rgb(0.34, 0.92, 0.94, 0.96)
        pat_ag.add_color_stop_rgb(0.68, 0.66, 0.68, 0.70)
        pat_ag.add_color_stop_rgb(1.00, 0.36, 0.38, 0.40)
        round_rect(back_cr, sma_x - 16.0, by - 22.0, 32.0, 14.0, 2.5)
        back_cr.set_source(pat_ag)
        back_cr.fill()
        back_cr.set_source_rgba(0.18, 0.20, 0.22, 0.58)
        back_cr.set_line_width(1.0)
        for ty in (by - 19.0, by - 15.5, by - 12.0):
            back_cr.move_to(sma_x - 15.5, ty)
            back_cr.line_to(sma_x + 15.5, ty)
        back_cr.stroke()
        round_rect(back_cr, sma_x - 23.0, by - 11.0, 46.0, 12.0, 2.2)
        back_cr.set_source(pat_br)
        back_cr.fill()

        # 2) Golden Kapton flex bridge + clear 5mm glass dome LED (top-center)
        led_cx = bx + bw * 0.49
        round_rect(back_cr, led_cx - 21.0, by - 10.0, 42.0, 14.0, 2.5)
        back_cr.set_source_rgb(0.76, 0.48, 0.12)
        back_cr.fill()
        back_cr.new_path()
        back_cr.arc(led_cx, by - 26.0, 10.0, math.pi, 2 * math.pi)
        back_cr.line_to(led_cx + 10.0, by - 8.0)
        back_cr.line_to(led_cx - 10.0, by - 8.0)
        back_cr.close_path()
        pat_dome = cairo.LinearGradient(led_cx - 10.0, 0, led_cx + 10.0, 0)
        pat_dome.add_color_stop_rgba(0.0, 0.66, 0.70, 0.75, 0.78)
        pat_dome.add_color_stop_rgba(0.35, 0.96, 0.98, 1.0, 0.92)
        pat_dome.add_color_stop_rgba(0.75, 0.72, 0.76, 0.80, 0.82)
        pat_dome.add_color_stop_rgba(1.0, 0.48, 0.52, 0.56, 0.74)
        back_cr.set_source(pat_dome)
        back_cr.fill_preserve()
        back_cr.set_source_rgba(1.0, 1.0, 1.0, 0.55)
        back_cr.set_line_width(0.8)
        back_cr.stroke()
        back_cr.set_source_rgb(0.46, 0.50, 0.54)
        back_cr.rectangle(led_cx - 3.8, by - 23.0, 2.5, 11.0)
        back_cr.rectangle(led_cx + 1.3, by - 25.0, 2.5, 13.0)
        back_cr.fill()

        # 3) Tall brushed stainless D-shaft potentiometer + squat brass nut collar (top-right)
        sh_x = bx + bw - 34.0
        self.register_volume_knob(sh_x, 8.0, 19.0, by - 6.0, style="bare-shaft", accent=None)
        pat_sh_br = cairo.LinearGradient(sh_x - 16.0, 0, sh_x + 16.0, 0)
        pat_sh_br.add_color_stop_rgb(0.0, 0.48, 0.36, 0.14)
        pat_sh_br.add_color_stop_rgb(0.35, 0.95, 0.84, 0.48)
        pat_sh_br.add_color_stop_rgb(1.0, 0.38, 0.28, 0.10)
        round_rect(back_cr, sh_x - 16.5, by - 11.5, 33.0, 12.5, 2.0)
        back_cr.set_source(pat_sh_br)
        back_cr.fill()

        # Right-edge exposed chrome Kenwood 3.5mm + 2.5mm audio jacks & USB-C metal edge
        for jy, jh, is_usb in ((by + 74.0, 22.0, False), (by + 126.0, 20.0, False), (by + 216.0, 28.0, True)):
            round_rect(back_cr, bx + bw - 5.0, jy, 11.0 if not is_usb else 6.5, jh, 2.2)
            back_cr.set_source_rgb(0.78, 0.80, 0.82) if is_usb else back_cr.set_source_rgb(0.68, 0.70, 0.74)
            back_cr.fill_preserve()
            back_cr.set_source_rgba(0.12, 0.14, 0.16, 0.72)
            back_cr.set_line_width(0.8)
            back_cr.stroke()
            if not is_usb:
                round_rect(back_cr, bx + bw + 2.5, jy + 3.5, 3.5, jh - 7.0, 1.0)
                back_cr.set_source_rgb(0.10, 0.11, 0.13)
                back_cr.fill()

        # Left-edge metallic RF shield can lip peeking behind board (`K1_VIEW_B_RECTO.png`)
        round_rect(back_cr, bx - 3.5, by + 84.0, 6.0, 184.0, 1.5)
        back_cr.set_source_rgb(0.56, 0.59, 0.62)
        back_cr.fill()

        # Emerald-green FR-4 PCB body & continuous copper ground plane
        _pcb_outline(cr)
        pat_fr4 = cairo.LinearGradient(bx, by, bx + bw, by + bh)
        pat_fr4.add_color_stop_rgb(0.00, 0.13, 0.51, 0.25)
        pat_fr4.add_color_stop_rgb(0.50, 0.095, 0.42, 0.20)
        pat_fr4.add_color_stop_rgb(1.00, 0.070, 0.34, 0.165)
        cr.set_source(pat_fr4)
        cr.fill_preserve()
        cr.save()
        cr.clip_preserve()

        # Glossy solder-mask diagonal specular sheen
        pat_gl = cairo.LinearGradient(bx, by + 90.0, bx + bw, by + 310.0)
        pat_gl.add_color_stop_rgba(0.00, 1.0, 1.0, 1.0, 0.0)
        pat_gl.add_color_stop_rgba(0.46, 1.0, 1.0, 1.0, 0.08)
        pat_gl.add_color_stop_rgba(0.54, 1.0, 1.0, 1.0, 0.0)
        cr.set_source(pat_gl)
        cr.rectangle(bx, by, bw, bh)
        cr.fill()

        # Dense parallel 45° copper signal buses matching `K1_VIEW_B_RECTO.png` & `K1_VIEW_C_RECTO.png`
        k1_traces = [
            # SPI2 Flash bus fanning cleanly from PY25Q16HB up-right toward MCU & ZIF
            [(bx + 64, by + 332), (bx + 64, by + 318), (bx + 112, by + 270), (bx + 152, by + 270)],
            [(bx + 70, by + 332), (bx + 70, by + 322), (bx + 116, by + 276), (bx + 156, by + 276)],
            [(bx + 76, by + 332), (bx + 76, by + 326), (bx + 120, by + 282), (bx + 160, by + 282)],
            [(bx + 82, by + 332), (bx + 124, by + 290), (bx + 164, by + 290), (bx + 184, by + 310)],
            [(bx + 88, by + 338), (bx + 128, by + 298), (bx + 166, by + 298), (bx + 184, by + 316)],
            # BK1080 I2C & audio routing
            [(bx + 44, by + 224), (bx + 68, by + 224), (bx + 82, by + 210), (bx + 82, by + 184)],
            [(bx + 54, by + 244), (bx + 104, by + 244), (bx + 118, by + 230), (bx + 118, by + 194)],
            [(bx + 54, by + 250), (bx + 108, by + 250), (bx + 122, by + 236), (bx + 122, by + 196)],
            # Audio PA & SP+ / SP- speaker traces
            [(bx + 178, by + 238), (bx + 206, by + 238), (bx + 218, by + 226)],
            [(bx + 178, by + 246), (bx + 200, by + 246), (bx + 214, by + 260)],
            # Keypad matrix bus into ZIF FPC connector
            [(bx + 140, by + 326), (bx + 168, by + 326), (bx + 184, by + 342)],
            [(bx + 136, by + 334), (bx + 164, by + 334), (bx + 184, by + 348)],
        ]
        for pts in k1_traces:
            draw_pcb_trace(cr, pts, width=1.15)

        # Left-edge shiny tin-soldered RF shield castellation blobs (`K1_VIEW_B_RECTO.png`)
        for cy_tab in (by + 98.0, by + 132.0, by + 166.0, by + 202.0, by + 244.0):
            round_rect(cr, bx - 1.0, cy_tab, 10.0, 12.0, 2.5)
            pat_sn = cairo.LinearGradient(bx, cy_tab, bx + 9.5, cy_tab + 11.5)
            pat_sn.add_color_stop_rgb(0.0, 0.95, 0.97, 0.99)
            pat_sn.add_color_stop_rgb(0.55, 0.72, 0.75, 0.78)
            pat_sn.add_color_stop_rgb(1.0, 0.46, 0.50, 0.54)
            cr.set_source(pat_sn)
            cr.fill()

        # Stitched solder-mask-tented emerald micro-vias & ENIG test vias
        for vx, vy in (
            (bx + 68, by + 188), (bx + 86, by + 188), (bx + 104, by + 188), (bx + 136, by + 202),
            (bx + 154, by + 202), (bx + 174, by + 212), (bx + 110, by + 258), (bx + 132, by + 270),
            (bx + 152, by + 270), (bx + 172, by + 270), (bx + 86, by + 292), (bx + 142, by + 312),
            (bx + 166, by + 322), (bx + 212, by + 276), (bx + 220, by + 292), (bx + 100, by + 318),
            (bx + 118, by + 316), (bx + 148, by + 338), (bx + 160, by + 344), (bx + 36, by + 274),
        ):
            draw_pcb_via(cr, vx, vy, gold=False, r=2.0)
        # Signature ENIG gold circular test points (`K1_VIEW_B_RECTO.png` near ZG13 & lower-right)
        for tpx, tpy in ((bx + 22.0, by + 318.0), (bx + 34.0, by + 328.0), (bx + bw - 14.0, by + 328.0)):
            draw_pcb_via(cr, tpx, tpy, gold=True, r=3.2)

        # Brushed ENIG Gold Plated Mounting Holes (`K1_VIEW_B_RECTO.png`)
        for mx, my in ((bx + 10.5, by + 56.0), (bx + bw - 8.5, by + 40.0), (bx + bw - 13.0, by + 296.0), (bx + 62.0, by + bh - 12.0)):
            draw_pcb_mounting_hole(cr, mx, my, r_outer=8.4, r_inner=4.4)

        # Gold SP+ / SP- oval speaker solder pads on mid-right (`K1_VIEW_B_RECTO.png`)
        for sp_x in (bx + bw - 31.0, bx + bw - 17.0):
            round_rect(cr, sp_x - 3.8, by + 196.0, 7.6, 12.0, 2.8)
            pat_sp = cairo.LinearGradient(sp_x - 3.8, by + 196.0, sp_x + 3.8, by + 208.0)
            pat_sp.add_color_stop_rgb(0.0, 0.95, 0.84, 0.48)
            pat_sp.add_color_stop_rgb(1.0, 0.68, 0.54, 0.24)
            cr.set_source(pat_sp)
            cr.fill()
        cr.restore()

        cr.set_source_rgba(0.56, 0.86, 0.60, 0.60)
        cr.set_line_width(1.4)
        cr.stroke()

        # Authentic `K1-V5.0 / ZG13` & `SP` white PCB silkscreen
        draw_pango_text(cr, "K1-V5.0", bx + 26.0, by + 296.0, font_desc="Monospace Bold 7.4", rgba=(0.96, 0.99, 0.96, 0.94), halign="left")
        draw_pango_text(cr, "ZG13", bx + 38.0, by + 308.0, font_desc="Monospace Bold 6.4", rgba=(0.94, 0.98, 0.94, 0.88), halign="left")
        draw_pango_text(cr, "SP", bx + bw - 24.0, by + 216.0, font_desc="Monospace Bold 6.0", rgba=(0.96, 0.99, 0.96, 0.92), halign="center")

        # Horizontal SMD Schottky diode `SS14` right beneath lower-right of LCD (`K1_VIEW_B_RECTO.png`)
        dd_x, dd_y = bx + bw - 82.0, by + 186.0
        cr.set_source_rgba(0.95, 0.99, 0.95, 0.68)
        cr.set_line_width(0.7)
        cr.rectangle(dd_x - 4.2, dd_y - 1.2, 28.4, 14.4)
        cr.stroke()
        round_rect(cr, dd_x - 3.0, dd_y, 26.0, 12.0, 1.5)
        cr.set_source_rgb(0.86, 0.88, 0.90)
        cr.fill()
        round_rect(cr, dd_x, dd_y + 0.5, 20.0, 11.0, 1.5)
        cr.set_source_rgb(0.08, 0.085, 0.095)
        cr.fill()
        draw_pango_text(cr, "SS14", dd_x + 10.0, dd_y + 6.0, font_desc="Monospace 4.2", rgba=(0.76, 0.78, 0.82, 0.74), halign="center", valign="center")

        # Macro-photo K1-V5.0 ICs (vertical-pin SOIC-8 matching `K1_VIEW_B_RECTO.png` & `K1_VIEW_C_RECTO.png`!)
        draw_pcb_ic(cr, bx + 32.0, by + 224.0, 24.0, 20.0, n_pins=4, vertical_pins=True, line1="BK1080")
        draw_pcb_ic(cr, bx + 162.0, by + 226.0, 20.0, 22.0, n_pins=4, vertical_pins=True, line1="4890")
        draw_pcb_ic(cr, bx + 58.0, by + 332.0, 25.0, 21.0, n_pins=4, vertical_pins=True, line1="PUYA", line2="25Q16")

        # SOT-23 transistors & voltage regulators (`K1_VIEW_B_RECTO.png` & `K1_VIEW_C_RECTO.png`)
        for sx_t, sy_t, fl_t in (
            (bx + 76.0, by + 196.0, False),
            (bx + 114.0, by + 252.0, True),
            (bx + 138.0, by + 236.0, False),
            (bx + 92.0, by + 286.0, True),
            (bx + 36.0, by + 336.0, False),
        ):
            draw_pcb_sot23(cr, sx_t, sy_t, flip=fl_t)

        # Macro-photo white vertical ZIF FPC Keypad Connector (lower-right, `K1_VIEW_B_RECTO.png`)
        fpc_x, fpc_y, fpc_w, fpc_h = bx + bw - 58.0, by + 286.0, 24.0, 62.0
        draw_pcb_zif_connector(cr, fpc_x, fpc_y, fpc_w, fpc_h)

        # Dense 0402 SMD ceramic capacitors & chip resistors with white courtyards & shiny tin fillets
        for px_s, py_s, is_cap, horiz in (
            (bx + 70, by + 186, True, False), (bx + 94, by + 188, False, False), (bx + 106, by + 192, True, True),
            (bx + 122, by + 188, False, False), (bx + 134, by + 194, True, True), (bx + 148, by + 190, True, False),
            (bx + 74, by + 214, False, False), (bx + 88, by + 216, True, False), (bx + 106, by + 212, False, True),
            (bx + 124, by + 214, True, False), (bx + 142, by + 216, False, False), (bx + 152, by + 216, True, False),
            (bx + 74, by + 242, True, True), (bx + 92, by + 244, False, False), (bx + 110, by + 236, True, False),
            (bx + 128, by + 244, False, True), (bx + 148, by + 246, True, False), (bx + 98, by + 264, False, False),
            (bx + 136, by + 266, False, False), (bx + 154, by + 264, True, False), (bx + 178, by + 264, False, True),
            (bx + 198, by + 256, True, False), (bx + 94, by + 332, True, False), (bx + 104, by + 332, False, False),
            (bx + 44, by + 350, True, True), (bx + 96, by + 350, False, True),
        ):
            draw_pcb_smd(cr, px_s, py_s, is_cap=is_cap, horiz=horiz)

        # Gold SWD Debug Test Pads (`GND`, `CLK`, `DIO`, `3V3`) along bottom-center PCB chin (`K1_VIEW_B_RECTO.png`!)
        swd_y = by + bh - 12.0
        swd_x0 = bx + 84.0
        for idx_p, (pad_lbl, is_sq) in enumerate((("GND", True), ("CLK", False), ("DIO", False), ("3V3", False))):
            px_p = swd_x0 + idx_p * 18.0
            cr.set_source_rgb(0.92, 0.78, 0.38)
            if is_sq:
                cr.rectangle(px_p - 4.4, swd_y - 4.4, 8.8, 8.8)
            else:
                cr.new_path()
                cr.arc(px_p, swd_y, 4.4, 0, 2 * math.pi)
            cr.fill_preserve()
            cr.set_source_rgba(0.30, 0.22, 0.06, 0.65)
            cr.set_line_width(0.6)
            cr.stroke()
            draw_pango_text(cr, pad_lbl, px_p, swd_y - 9.5, font_desc="Monospace Bold 4.4", rgba=(0.94, 0.98, 0.94, 0.90), halign="center", valign="center")

        # Unpopulated 8-pin SOIC silkscreen outline on bottom-right chin (`K1_VIEW_B_RECTO.png`)
        cr.set_source_rgba(0.92, 0.96, 0.92, 0.70)
        cr.set_line_width(0.8)
        cr.rectangle(bx + bw - 82.0, by + bh - 26.0, 22.0, 14.0)
        cr.stroke()

        # Full-width top-mounted ST7565 LCD module in white polycarbonate carrier + thick glossy-black top bezel bar
        self._torch_anchor = (led_cx, by - 14.0, True)
        self.hitboxes["_torch"] = (led_cx - 16.0, by - 36.0, 32.0, 30.0)
        self._led_anchor = (bx + 20.0, by + 168.0, 10.0, 6.0, True)

        lcd_w, lcd_h = 178, 126
        lcd_x = int(bx + (bw - lcd_w) * 0.5)
        lcd_y = int(by + 36)
        self._lcd_rect = (lcd_x, lcd_y, lcd_w, lcd_h)
        # White polycarbonate LCD carrier frame
        round_rect(cr, lcd_x - 10, lcd_y - 22, lcd_w + 20, lcd_h + 30, 3.5)
        cr.set_source_rgb(0.94, 0.95, 0.93)
        cr.fill_preserve()
        cr.set_source_rgba(0.12, 0.14, 0.16, 0.45)
        cr.set_line_width(0.9)
        cr.stroke()
        # Glossy-black inner LCD glass surround with thick top brow bar (`K1_VIEW_B_RECTO.png`)
        round_rect(cr, lcd_x - 6, lcd_y - 20, lcd_w + 12, lcd_h + 25, 2.0)
        cr.set_source_rgb(0.065, 0.07, 0.08)
        cr.fill()
        # Crisp white side rails framing the black LCD glass
        cr.set_source_rgb(0.95, 0.96, 0.94)
        cr.rectangle(lcd_x - 10, lcd_y - 20, 4, lcd_h + 26)
        cr.rectangle(lcd_x + lcd_w + 6, lcd_y - 20, 4, lcd_h + 26)
        cr.fill()

        # Interactive bench hardware inspection hotspots
        self.probe_zones.extend(
            [
                ("_swd", "SWD Debug Pads (Click to open SWD)", "PY32F071 · PA13 SWDIO · PA14 SWCLK · GND · 3V3", (swd_x0 - 8.0, swd_y - 16.0, 74.0, 24.0)),
                ("_bk1080", "BK1080 · FM Broadcast Receiver", "I2C bus · 64–108 MHz WBFM demodulator", (bx + 28.0, by + 220.0, 32.0, 28.0)),
                ("_amp", "LM4890 · 1W BTL Audio Power Amp", "Drives SP+ / SP- speaker solder pads", (bx + 158.0, by + 222.0, 28.0, 30.0)),
                ("_flash", "PY25Q16HB · 2 MiB SPI2 NOR Flash", "KernFS v2.1 storage · DMA1 burst I/O", (bx + 54.0, by + 328.0, 32.0, 28.0)),
                ("_fpc", "Keypad ZIF FPC Connector", "4×4 matrix + keypad backlight ribbon", (fpc_x - 3.0, fpc_y - 3.0, fpc_w + 6.0, fpc_h + 6.0)),
                ("_sma", "50 Ω SMA RF Bulkhead", "VHF/UHF PA & LNA feed (BK4829)", (sma_x - 23.0, by - 24.0, 46.0, 28.0)),
            ]
        )

    def register_volume_knob(
        self,
        cx: float,
        top_y: float,
        width: float,
        height: float,
        *,
        style: str = "v-notch",
        accent: tuple[float, float, float] | None = None,
    ) -> None:
        self._knob_anchor = (cx, top_y, width, height, style, accent)
        self.hitboxes["_knob_vol"] = (cx - width * 0.5, top_y, width, height)

    # =========================================================================
    # Paint Pass (Cached back + animated side keys + cached chassis + dynamic LED/torch/LCD/active keys)
    # =========================================================================
    def paint(
        self,
        cr: Any,
        model: str,
        lcd_state: FastLcdState,
        lcd_st: LcdSettings,
        *,
        press_anim: dict[str, float],
        hover_anim: dict[str, float],
        led_state: str = "off",
        torch_on: bool = False,
        knob_angle_deg: float = -20.0,
        knob_powered: bool = True,
        knob_volume_pct: int = 35,
        knob_dragging: bool = False,
        knob_strain: float = 0.0,
    ) -> None:
        import cairo

        self._ensure_chassis(model, lcd_st)
        spec = self._spec
        accent = spec.accent
        bx = self._body_bx
        is_k1_collar = spec.chassis in ("k1-metal", "k1-clear")
        is_k5_side = spec.chassis in ("k5v3", "k5-black", "k5-99", "uv5r-plus")

        cr.set_source_surface(self._back_surf, 0, 0)
        cr.paint()

        for kn, sx, sy, sw, sh, is_ptt, dots in self._side_specs:
            p = clamp1(press_anim.get(kn, 0.0))
            hv = clamp1(hover_anim.get(kn, 0.0))
            dx = (2.4 if kn == "side3" else 3.2) * p
            rad_s = 8 if is_ptt else (3.6 if kn == "side3" else 6)
            round_rect(cr, sx + dx - 1.4, sy + 2.2, sw, sh, rad_s)
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.52 * (1.0 - 0.5 * p))
            cr.fill()

            round_rect(cr, sx + dx, sy, sw, sh, rad_s)
            pat_s = cairo.LinearGradient(sx + dx, sy, sx + dx + sw, sy)
            if kn == "side3":
                # Signature UV-K10 Pro vivid sky-cyan APRS / SK3 lower side button
                lift = 0.08 * hv - 0.08 * p
                pat_s.add_color_stop_rgb(0.0, clamp1(0.10 + lift), clamp1(0.58 + lift), clamp1(0.88 + lift))
                pat_s.add_color_stop_rgb(0.42, clamp1(0.26 + lift), clamp1(0.80 + lift), clamp1(1.00))
                pat_s.add_color_stop_rgb(1.0, clamp1(0.06 + lift * 0.5), clamp1(0.42 + lift * 0.5), clamp1(0.70 + lift * 0.5))
            elif is_ptt:
                pat_s.add_color_stop_rgb(0.0, 0.25 + 0.38 * p + 0.06 * hv, 0.26 - 0.10 * p + 0.06 * hv, 0.29 - 0.12 * p + 0.06 * hv)
                pat_s.add_color_stop_rgb(0.45, 0.15 + 0.42 * p, 0.16 - 0.04 * p, 0.18 - 0.05 * p)
                pat_s.add_color_stop_rgb(0.85, 0.07 + 0.25 * p, 0.075, 0.085)
                pat_s.add_color_stop_rgb(1.0, 0.03, 0.03, 0.04)
            else:
                v = 0.23 + 0.06 * hv - 0.07 * p
                pat_s.add_color_stop_rgb(0.0, v, v + 0.01, v + 0.02)
                pat_s.add_color_stop_rgb(0.55, v * 0.65, v * 0.67, v * 0.71)
                pat_s.add_color_stop_rgb(1.0, v * 0.30, v * 0.31, v * 0.34)
            cr.set_source(pat_s)
            cr.fill_preserve()

            if is_ptt:
                if is_k1_collar or spec.chassis == "k10-pro":
                    k10_cyan = (0.17, 0.64, 0.96) if spec.chassis == "k10-pro" else accent
                    c_r = k10_cyan[0] * (1.0 - p) + 0.98 * p
                    c_g = k10_cyan[1] * (1.0 - p) + 0.28 * p
                    c_b = k10_cyan[2] * (1.0 - p) + 0.26 * p
                    pat_c = cairo.LinearGradient(sx + dx, sy, sx + dx, sy + sh)
                    pat_c.add_color_stop_rgb(0.0, min(1.0, c_r * 1.12), min(1.0, c_g * 1.12), min(1.0, c_b * 1.12))
                    pat_c.add_color_stop_rgb(0.5, c_r * 0.84, c_g * 0.84, c_b * 0.84)
                    pat_c.add_color_stop_rgb(1.0, c_r * 0.52, c_g * 0.52, c_b * 0.52)
                    cr.set_source(pat_c)
                    cr.set_line_width(1.35 if spec.chassis == "k10-pro" else 1.75)
                    cr.stroke()
                    # Authentic side-profile sculpted PTT grip texture (horizontal raised ribs viewed
                    # edge-on in 3/4 profile with recessed valleys & top bevel catchlights)
                    cr.save()
                    round_rect(cr, sx + 1.5 + dx, sy + 4.0, sw - 5.0, sh - 8.0, 4.5)
                    cr.clip()
                    rib_y = sy + 14.0
                    rib_end = sy + sh - 14.0
                    while rib_y <= rib_end:
                        # Recessed valley shadow
                        cr.set_source_rgba(0.01, 0.012, 0.016, 0.78)
                        cr.set_line_width(1.5)
                        cr.move_to(sx + 2.0 + dx, rib_y)
                        cr.line_to(sx + sw - 6.5 + dx, rib_y + 0.6)
                        cr.stroke()
                        # Raised rubber ridge catchlight
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 + 0.08 * hv)
                        cr.set_line_width(0.85)
                        cr.move_to(sx + 2.0 + dx, rib_y + 1.4)
                        cr.line_to(sx + sw - 7.0 + dx, rib_y + 2.0)
                        cr.stroke()
                        rib_y += 5.2
                    cr.restore()
                else:
                    if p > 0.05:
                        cr.set_source_rgba(0.98, 0.30, 0.28, 0.92 * p)
                        cr.set_line_width(1.7)
                    else:
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 + 0.10 * hv)
                        cr.set_line_width(1.05)
                    cr.stroke()
                    round_rect(cr, sx + 2.5 + dx, sy + 5.0, sw - 9.0, sh - 10.0, 4.5)
                    pat_in = cairo.LinearGradient(sx + 2.5 + dx, sy, sx + 2.5 + dx + (sw - 9.0), sy)
                    pat_in.add_color_stop_rgb(0.0, 0.27 + 0.06 * hv - 0.05 * p, 0.28 + 0.06 * hv - 0.05 * p, 0.30 + 0.06 * hv - 0.05 * p)
                    pat_in.add_color_stop_rgb(0.65, 0.16, 0.17, 0.19)
                    pat_in.add_color_stop_rgb(1.0, 0.09, 0.10, 0.11)
                    cr.set_source(pat_in)
                    cr.fill_preserve()
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.10)
                    cr.set_line_width(0.75)
                    cr.stroke()
                    # Fine horizontal grip ribs on K5 / UV-5R side-profile PTT paddle
                    rib_y = sy + 16.0
                    while rib_y <= sy + sh - 16.0:
                        cr.set_source_rgba(0.02, 0.022, 0.028, 0.72)
                        cr.set_line_width(1.3)
                        cr.move_to(sx + 3.4 + dx, rib_y)
                        cr.line_to(sx + sw - 7.8 + dx, rib_y)
                        cr.stroke()
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.11 + 0.06 * hv)
                        cr.set_line_width(0.75)
                        cr.move_to(sx + 3.4 + dx, rib_y + 1.3)
                        cr.line_to(sx + sw - 8.0 + dx, rib_y + 1.3)
                        cr.stroke()
                        rib_y += 5.4
            elif kn == "side3":
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.42 if p > 0.05 else (0.28 + 0.14 * hv))
                cr.set_line_width(0.85)
                cr.stroke()
            else:
                if p > 0.05:
                    cr.set_source_rgba(accent[0], accent[1], accent[2], 0.90 * p)
                    cr.set_line_width(1.3)
                else:
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 + 0.10 * hv)
                    cr.set_line_width(1.0)
                cr.stroke()
                if is_k5_side:
                    round_rect(cr, sx + 2.6 + dx, sy + 4.0, sw - 9.5, sh - 8.0, 3.8)
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.07 + 0.06 * hv)
                    cr.fill_preserve()
                    cr.set_source_rgba(0.02, 0.02, 0.03, 0.55)
                    cr.set_line_width(0.8)
                    cr.stroke()
                    mx_s = sx + 5.6 + dx
                    cr.set_source_rgba(0.76, 0.79, 0.84, 0.56 if p < 0.05 else 0.92)
                    cr.set_line_width(1.05)
                    if dots == 1:
                        round_rect(cr, mx_s, sy + sh * 0.5 - 3.0, 4.4, 6.0, 1.1)
                        cr.stroke()
                    elif dots == 2:
                        round_rect(cr, mx_s, sy + sh * 0.5 - 6.8, 4.4, 5.4, 1.0)
                        cr.stroke()
                        round_rect(cr, mx_s, sy + sh * 0.5 + 1.4, 4.4, 5.4, 1.0)
                        cr.stroke()
                elif dots > 0:
                    cr.set_source_rgba(0.84, 0.87, 0.90, 0.72)
                    if dots == 2:
                        for cy_d in (sy + sh * 0.37, sy + sh * 0.63):
                            cr.new_path()
                            cr.arc(sx + 8.0 + dx, cy_d, 1.9, 0, 2 * math.pi)
                            cr.fill()
                    else:
                        cr.new_path()
                        cr.arc(sx + 8.0 + dx, sy + sh * 0.50, 1.9, 0, 2 * math.pi)
                        cr.fill()

            sh_ov = cairo.LinearGradient(bx - 7.5, 0, bx + 1.0, 0)
            sh_ov.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0)
            sh_ov.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.78)
            cr.set_source(sh_ov)
            cr.rectangle(bx - 7.5, sy - 1.0, 8.5, sh + 2.0)
            cr.fill()

        if self._knob_anchor is not None:
            self._paint_rotating_knob(
                cr,
                self._knob_anchor,
                angle_deg=knob_angle_deg,
                powered=knob_powered,
                hover_t=clamp1(hover_anim.get("_knob_vol", 0.0)),
                dragging=knob_dragging,
                accent_fallback=accent,
            )

        cr.set_source_surface(self._chassis_surf, 0, 0)
        cr.paint()

        if self._torch_anchor is not None:
            tx, ty_base, is_compact = self._torch_anchor
            draw_top_flashlight(cr, tx, ty_base, torch_on, compact=is_compact, bare_led=(spec.chassis in ("pcb-r51", "pcb-k1")))
        lx_led, ly_led, lw_led, lh_led, rect_led = self._led_anchor
        if spec.chassis == "k10-pro":
            draw_k10_logo_led(cr, lx_led, ly_led, lw_led, led_state)
        else:
            draw_frosted_led(cr, lx_led, ly_led, lw_led, lh_led, led_state, rectangular=rect_led)

        lx, ly, lw, lh = self._lcd_rect
        eff_lcd_st = dataclasses.replace(lcd_st, pixel_aspect=spec.pixel_aspect) if lcd_st.pixel_aspect != spec.pixel_aspect else lcd_st
        paint_fast_lcd(cr, lx, ly, lw, lh, lcd_state, eff_lcd_st, self.lcd_cache)

        for kn, kx, ky, kw, kh, pri, s1, s2, rad, is_nav, nub, kstyle in self._key_specs:
            pt = press_anim.get(kn, 0.0)
            ht = hover_anim.get(kn, 0.0)
            if pt > 0.005 or ht > 0.005:
                self._paint_key(cr, kx, ky, kw, kh, pri, s1, s2, rad, is_nav, nub, kstyle, pt, ht, spec)

        if self._knob_anchor is not None:
            ht_k = clamp1(hover_anim.get("_knob_vol", 0.0))
            if ht_k > 0.02 or knob_dragging:
                cx_k, top_k, kw_k, kh_k, _st_k, _ac_k = self._knob_anchor
                a = 0.65 if knob_dragging else 0.36 * ht_k
                round_rect(cr, cx_k - kw_k * 0.5 - 1.0, top_k - 1.0, kw_k + 2.0, kh_k + 1.0, 7.0)
                cr.set_source_rgba(accent[0], accent[1], accent[2], a)
                cr.set_line_width(1.35 if knob_dragging else 0.95)
                cr.stroke()

    @staticmethod
    def _paint_rotating_knob(
        cr: Any,
        anchor: tuple[float, float, float, float, str, tuple[float, float, float] | None],
        *,
        angle_deg: float,
        powered: bool,
        hover_t: float,
        dragging: bool,
        accent_fallback: tuple[float, float, float],
    ) -> None:
        """
        Full dynamic 3D rotating knob renderer for all 10 handset models (painted behind the
        chassis top lip so the body/turret seam overlaps naturally with zero static ghosting).
        Increasing `angle_deg` (0° OFF -> 45° click ON = 3 stripes -> 285° max) physically rolls
        the front cylindrical flutes, V-notch, accent stripe, or D-shaft flat from RIGHT -> LEFT.
        """
        import cairo

        cx, top_y, kw, kh, style, k_accent = anchor
        hw = kw * 0.5
        r_cyl = kw * 0.48
        rad_rot = math.radians(angle_deg)
        lift = 0.04 * hover_t + (0.04 if dragging else 0.0)

        if style == "bare-shaft":
            # Brushed stainless D-shaft where the machined flat shadow band rotates RIGHT -> LEFT
            sw = min(18.0, kw - 3.0)
            shw = sw * 0.5
            round_rect(cr, cx - shw, top_y, sw, kh, 3.5)
            pat_sh = cairo.LinearGradient(cx - shw, 0, cx + shw, 0)
            pat_sh.add_color_stop_rgb(0.0, 0.38 + lift, 0.40 + lift, 0.44 + lift)
            pat_sh.add_color_stop_rgb(0.34, 0.94, 0.96, 0.98)
            pat_sh.add_color_stop_rgb(0.70, 0.60, 0.62, 0.66)
            pat_sh.add_color_stop_rgb(1.0, 0.32, 0.34, 0.36)
            cr.set_source(pat_sh)
            cr.fill_preserve()
            cr.save()
            cr.clip_preserve()
            # Rotating D-cut flat & fine knurl splines
            for idx in range(12):
                th = (math.radians(idx * 30.0) - rad_rot + math.pi) % (2.0 * math.pi) - math.pi
                if abs(th) > 1.45:
                    continue
                sx = cx + math.sin(th) * (shw * 0.92)
                facing = max(0.0, math.cos(th))
                cr.set_source_rgba(0.18, 0.20, 0.24, 0.45 * facing)
                cr.set_line_width(1.0)
                cr.move_to(sx, top_y + 2.0)
                cr.line_to(sx, top_y + kh - 6.0)
                cr.stroke()
            # Machined D-flat dark facet starts dead-center at OFF (0°), rolls LEFT & around back
            flat_th = (-rad_rot + math.pi) % (2.0 * math.pi) - math.pi
            if abs(flat_th) <= 1.38:
                fx = cx + math.sin(flat_th) * (shw * 0.78)
                fw = max(2.2, 6.2 * math.cos(flat_th))
                cr.set_source_rgba(0.16, 0.18, 0.22, 0.58)
                cr.rectangle(fx - fw * 0.5, top_y + 1.5, fw, kh * 0.62)
                cr.fill()
            cr.restore()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.22)
            cr.set_line_width(0.75)
            cr.stroke()
            return

        # Standard dark fluted cylindrical knob barrel + recessed lower neck collar
        neck_h = 8.0 if style in ("v-notch", "uv5r") else 0.0
        if neck_h > 0.0:
            nw = kw * 0.78
            round_rect(cr, cx - nw * 0.5, top_y + kh - neck_h - 2.0, nw, neck_h + 4.0, 2.5)
            pat_nk = cairo.LinearGradient(cx - nw * 0.5, 0, cx + nw * 0.5, 0)
            pat_nk.add_color_stop_rgb(0.00, 0.035, 0.04, 0.048)
            pat_nk.add_color_stop_rgb(0.32, 0.18, 0.19, 0.21)
            pat_nk.add_color_stop_rgb(0.70, 0.09, 0.095, 0.11)
            pat_nk.add_color_stop_rgb(1.00, 0.03, 0.035, 0.042)
            cr.set_source(pat_nk)
            cr.fill()

        barrel_top = top_y + (8.5 if style == "v-notch" else 0.0)
        barrel_h = kh - (8.5 if style == "v-notch" else 0.0) - neck_h
        round_rect(cr, cx - hw, barrel_top, kw, barrel_h, 5.5)
        pat_kb = cairo.LinearGradient(cx - hw, 0, cx + hw, 0)
        pat_kb.add_color_stop_rgb(0.00, 0.055 + lift, 0.06 + lift, 0.07 + lift)
        pat_kb.add_color_stop_rgb(0.28, 0.25 + lift, 0.265 + lift, 0.29 + lift)
        pat_kb.add_color_stop_rgb(0.60, 0.135 + lift * 0.5, 0.145 + lift * 0.5, 0.165 + lift * 0.5)
        pat_kb.add_color_stop_rgb(1.00, 0.04, 0.045, 0.055)
        cr.set_source(pat_kb)
        cr.fill_preserve()

        cr.save()
        cr.clip_preserve()
        if style in ("k10-pro", "k10-clear"):
            # Authentic UV-K10 Pro diagonal flutes (///) rolling RIGHT -> LEFT
            for idx in range(24):
                th = (math.radians(idx * 15.0) - rad_rot + math.pi) % (2.0 * math.pi) - math.pi
                if abs(th) > 1.50:
                    continue
                sx = cx + math.sin(th) * r_cyl
                facing = max(0.0, math.cos(th))
                cr.set_source_rgba(0.015, 0.018, 0.024, 0.78 * facing + 0.15)
                cr.set_line_width(max(1.2, 3.2 * facing))
                cr.move_to(sx + 5.5, barrel_top + 5.0)
                cr.line_to(sx - 3.5, barrel_top + barrel_h - 1.0)
                cr.stroke()
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.14 * facing)
                cr.set_line_width(0.8)
                cr.move_to(sx + 7.2, barrel_top + 5.0)
                cr.line_to(sx - 1.8, barrel_top + barrel_h - 1.0)
                cr.stroke()
            # Top flat cap (sky-blue anodized on k10-clear, dark gunmetal on others)
            if style == "k10-clear":
                pat_cap = cairo.LinearGradient(cx - hw, top_y, cx + hw, top_y)
                pat_cap.add_color_stop_rgb(0.0, 0.08, 0.48, 0.80)
                pat_cap.add_color_stop_rgb(0.42, 0.24, 0.78, 1.00)
                pat_cap.add_color_stop_rgb(1.0, 0.06, 0.40, 0.70)
                cr.set_source(pat_cap)
                cr.rectangle(cx - hw, top_y, kw, 6.2)
                cr.fill()
            else:
                cr.set_source_rgba(0.32, 0.34, 0.38, 0.58)
                cr.rectangle(cx - hw, top_y, kw, 4.8)
                cr.fill()
        elif style == "uv5r":
            # Authentic UV-5R Plus broad sculpted finger-grip flutes (10 wide recessed pockets, no fake white stripe)
            for idx in range(10):
                th = (math.radians(idx * 36.0) - rad_rot + math.pi) % (2.0 * math.pi) - math.pi
                if abs(th) > 1.48:
                    continue
                sx = cx + math.sin(th) * r_cyl
                facing = max(0.0, math.cos(th))
                rib_w = max(2.2, 8.2 * facing)
                round_rect(cr, sx - rib_w * 0.5, barrel_top + 8.5, rib_w, barrel_h - 13.0, 2.2)
                cr.set_source_rgba(0.018, 0.02, 0.026, 0.74 * facing + 0.14)
                cr.fill()
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.13 * facing)
                cr.set_line_width(0.75)
                cr.move_to(sx - rib_w * 0.5, barrel_top + 9.0)
                cr.line_to(sx - rib_w * 0.5, barrel_top + barrel_h - 5.5)
                cr.stroke()
            # Subtle chamfered top rim highlight
            pat_top = cairo.LinearGradient(0, barrel_top, 0, barrel_top + 7.0)
            pat_top.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.18)
            pat_top.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.18)
            cr.set_source(pat_top)
            cr.rectangle(cx - hw, barrel_top, kw, 7.0)
            cr.fill()
        else:
            # 16 crisp vertical knurl flutes (22.5° pitch) rolling RIGHT -> LEFT
            for idx in range(16):
                th = (math.radians(idx * 22.5) - rad_rot + math.pi) % (2.0 * math.pi) - math.pi
                if abs(th) > 1.48:
                    continue
                sx = cx + math.sin(th) * r_cyl
                facing = max(0.0, math.cos(th))
                rib_w = max(1.5, 4.6 * facing)
                round_rect(cr, sx - rib_w * 0.5, barrel_top + 3.0, rib_w, barrel_h - 6.0, 1.4)
                cr.set_source_rgba(0.015, 0.018, 0.024, 0.72 * facing + 0.14)
                cr.fill()
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.13 * facing)
                cr.set_line_width(0.75)
                cr.move_to(sx - rib_w * 0.5, barrel_top + 3.5)
                cr.line_to(sx - rib_w * 0.5, barrel_top + barrel_h - 3.5)
                cr.stroke()

        # Rotating primary index feature: dead-center (0°) at OFF, moves LEFT -> around back (315° total)
        idx_th = (-rad_rot + math.pi) % (2.0 * math.pi) - math.pi
        if style == "k1-metal":
            ar, ag, ab = k_accent or accent_fallback
            if abs(idx_th) <= 1.45:
                ix = cx + math.sin(idx_th) * r_cyl
                ivis = max(0.25, math.cos(idx_th))
                sw = 7.4 * ivis
                pat_bl = cairo.LinearGradient(ix - sw * 0.5, top_y, ix + sw * 0.5, top_y)
                pat_bl.add_color_stop_rgb(0.0, ar * 0.68, ag * 0.74, ab * 0.94)
                pat_bl.add_color_stop_rgb(0.5, clamp1(ar * 1.4), clamp1(ag * 1.15), clamp1(ab * 1.0))
                pat_bl.add_color_stop_rgb(1.0, ar * 0.52, ag * 0.62, ab * 0.86)
                cr.set_source(pat_bl)
                round_rect(cr, ix - sw * 0.5, top_y, sw, kh - 4.0, 2.0)
                cr.fill()
        elif style in ("k1-polymer", "k1-naked", "k10-pro", "k10-clear"):
            if abs(idx_th) <= 1.45:
                ix = cx + math.sin(idx_th) * r_cyl
                ivis = max(0.25, math.cos(idx_th))
                nw = 3.6 * ivis
                cr.set_source_rgba(0.92, 0.94, 0.98, 0.86 if powered else 0.50)
                round_rect(cr, ix - nw * 0.5, top_y + 2.5, nw, 13.0, 1.2)
                cr.fill()
        cr.restore()

        cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
        cr.set_line_width(0.8)
        cr.stroke()

        # Colored beveled top cap + refined rotating V-notch tongue for K5 / K1-Clear / K5-Black / K5-99
        if style == "v-notch" and k_accent is not None:
            ar, ag, ab = k_accent
            pat_o = cairo.LinearGradient(cx - hw, top_y, cx + hw, top_y + 18.0)
            pat_o.add_color_stop_rgb(0.00, ar * 0.72, ag * 0.60, ab * 0.50)
            pat_o.add_color_stop_rgb(0.32, clamp1(ar * 1.10), clamp1(ag * 1.15), clamp1(ab * 1.28))
            pat_o.add_color_stop_rgb(0.70, ar * 0.92, ag * 0.86, ab * 0.80)
            pat_o.add_color_stop_rgb(1.00, ar * 0.62, ag * 0.48, ab * 0.36)
            cr.set_source(pat_o)
            round_rect(cr, cx - hw + 1.5, top_y + 1.0, kw - 3.0, 9.5, 4.2)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 0.97, 0.92, 0.28)
            cr.set_line_width(0.75)
            cr.stroke()

            # Clip refined V-notch tongue cleanly to the barrel width
            cr.save()
            round_rect(cr, cx - hw, top_y + 8.0, kw, barrel_h, 4.5)
            cr.clip()
            cr.set_source(pat_o)
            if abs(idx_th) <= 1.46:
                vx = cx + math.sin(idx_th) * r_cyl
                vvis = max(0.22, math.cos(idx_th))
                cr.new_path()
                cr.move_to(vx - 6.4 * vvis, top_y + 8.0)
                cr.line_to(vx + 6.4 * vvis, top_y + 8.0)
                cr.line_to(vx + 2.6 * vvis, top_y + 20.5)
                cr.line_to(vx - 2.6 * vvis, top_y + 20.5)
                cr.close_path()
                cr.fill()
            cr.restore()
        elif style == "uv5r":
            # Subtle recessed horizontal step ring just below the top lip
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.45)
            cr.set_line_width(1.1)
            cr.move_to(cx - hw + 2.0, top_y + 7.2)
            cr.line_to(cx + hw - 2.0, top_y + 7.2)
            cr.stroke()

    @staticmethod
    def _paint_key(
        cr: Any, kx: float, ky: float, kw: float, kh: float,
        pri: str, s1: str, s2: str, rad: float, is_nav: bool, nub: bool,
        kstyle: str, pt: float, ht: float, spec: HandsetSpec,
    ) -> None:
        if kstyle == "k1":
            draw_k1_keycap(cr, kx, ky, kw, kh, pri, s1, s2, press_t=pt, hover_t=ht, is_nav=is_nav, homing_pip=nub, accent=spec.accent)
        elif kstyle in ("k10-ab", "k10-vm", "k10-band"):
            draw_k10_quick_key(cr, kx, ky, kw, kh, kstyle, press_t=pt, hover_t=ht, accent=spec.accent)
        elif kstyle.startswith("k10"):
            corner = kstyle[4:] if len(kstyle) > 4 else ""
            draw_k10_keycap(
                cr, kx, ky, kw, kh, pri, s1, s2,
                press_t=pt, hover_t=ht, is_nav=is_nav, homing_pip=nub, corner=corner, accent=spec.accent,
            )
        elif kstyle in ("dome", "dome-col"):
            draw_snap_dome(
                cr, kx + kw * 0.5, ky + kh * 0.5, min(kw, kh) * 0.44, pri,
                press_t=pt, hover_t=ht, accent=spec.accent,
                white_ring=(kstyle == "dome" and spec.chassis == "pcb-r51"),
            )
        elif kstyle in ("k5-diag-top", "k5-diag-bot"):
            import cairo

            dy = 1.4 * pt
            cut = 16.0
            def _diag_path(ox: float, oy: float, ow: float, oh: float) -> None:
                cr.new_sub_path()
                if kstyle == "k5-diag-top":
                    cr.move_to(ox + 6.0, oy)
                    cr.line_to(ox + ow - 4.0, oy)
                    cr.line_to(ox + ow, oy + 4.0)
                    cr.line_to(ox + ow - cut, oy + oh)
                    cr.line_to(ox + 6.0, oy + oh)
                    cr.curve_to(ox, oy + oh, ox, oy + oh - 6.0, ox, oy + oh - 6.0)
                    cr.line_to(ox, oy + 6.0)
                    cr.curve_to(ox, oy, ox + 6.0, oy, ox + 6.0, oy)
                else:
                    cr.move_to(ox + 6.0, oy)
                    cr.line_to(ox + ow - cut, oy)
                    cr.line_to(ox + ow, oy + oh - 4.0)
                    cr.line_to(ox + ow - 4.0, oy + oh)
                    cr.line_to(ox + 6.0, oy + oh)
                    cr.curve_to(ox, oy + oh, ox, oy + oh - 6.0, ox, oy + oh - 6.0)
                    cr.line_to(ox, oy + 6.0)
                    cr.curve_to(ox, oy, ox + 6.0, oy, ox + 6.0, oy)
                cr.close_path()

            _diag_path(kx - 1.2, ky - 1.2, kw + 2.4, kh + 2.4)
            cr.set_source_rgb(0.03, 0.035, 0.04)
            cr.fill()
            ix, iy, iw, ih = kx + 1.8, ky + 1.8 + dy, kw - 3.6, kh - 3.6
            _diag_path(ix, iy, iw, ih)
            t_l = 0.24 + 0.06 * ht - 0.09 * pt
            b_l = 0.12 + 0.025 * ht - 0.02 * pt
            pat_d = cairo.LinearGradient(ix, iy, ix, iy + ih)
            pat_d.add_color_stop_rgb(0.0, t_l, t_l, t_l + 0.01)
            pat_d.add_color_stop_rgb(1.0, b_l, b_l, b_l + 0.01)
            cr.set_source(pat_d)
            cr.fill_preserve()
            if pt > 0.02:
                cr.set_source_rgba(spec.accent[0], spec.accent[1], spec.accent[2], 0.90 * pt)
                cr.set_line_width(1.3)
            else:
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.16 + 0.10 * ht)
                cr.set_line_width(0.9)
            cr.stroke()
            is_exit = pri == "EXIT"
            draw_pango_text(
                cr, pri, ix + iw * (0.30 if is_exit else 0.30), iy + ih * 0.50,
                font_desc="Adwaita Sans Bold Italic 8.0" if is_exit else "Adwaita Sans Bold Italic 12.6",
                rgba=(0.95, 0.96, 0.98, 0.98), halign="center", valign="center",
            )
            if s1.startswith("[") and s1.endswith("]") and len(s1) == 3:
                _draw_boxed_badge(cr, s1[1], ix + iw * (0.68 if is_exit else 0.62), iy + ih * 0.50, 8.2 if is_exit else 8.8)
        elif kstyle in ("k5-orange", "k5-blue"):
            import cairo

            tint = (0.94, 0.42, 0.10) if kstyle == "k5-orange" else (0.14, 0.54, 0.96)
            dy = 1.4 * pt
            round_rect(cr, kx - 1.0, ky - 1.0, kw + 2.0, kh + 2.0, rad + 1.0)
            cr.set_source_rgb(0.035, 0.04, 0.048)
            cr.fill()
            ix, iy, iw, ih = kx + 1.8, ky + 1.8 + dy, kw - 3.6, kh - 3.6
            round_rect(cr, ix, iy, iw, ih, max(3.0, rad - 1.2))
            pat_c = cairo.LinearGradient(ix, iy, ix, iy + ih)
            pat_c.add_color_stop_rgb(0.0, clamp1(tint[0] * (1.12 + 0.08 * ht - 0.16 * pt)), clamp1(tint[1] * (1.14 + 0.08 * ht - 0.16 * pt)), clamp1(tint[2] * (1.16 + 0.08 * ht - 0.16 * pt)))
            pat_c.add_color_stop_rgb(1.0, tint[0] * (0.78 - 0.12 * pt), tint[1] * (0.76 - 0.12 * pt), tint[2] * (0.78 - 0.12 * pt))
            cr.set_source(pat_c)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.28 + 0.16 * ht)
            cr.set_line_width(0.95)
            cr.stroke()
            is_exit = pri == "EXIT"
            draw_pango_text(
                cr, pri, ix + iw * (0.34 if is_exit else 0.36), iy + ih * 0.50,
                font_desc="Adwaita Sans Bold Italic 8.1" if is_exit else "Adwaita Sans Bold Italic 12.8",
                rgba=(1.0, 1.0, 1.0, 0.98), halign="center", valign="center",
            )
            if s1.startswith("[") and s1.endswith("]") and len(s1) == 3:
                _draw_boxed_badge(cr, s1[1], ix + iw * (0.80 if is_exit else 0.76), iy + ih * 0.50, 8.3 if is_exit else 9.0)
        else:
            draw_3d_keycap(cr, kx, ky, kw, kh, pri, s1, s2, press_t=pt, hover_t=ht, radius=rad, is_nav=is_nav, homing_nub=nub, accent=spec.accent)
