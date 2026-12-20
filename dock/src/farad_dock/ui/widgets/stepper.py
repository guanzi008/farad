"""Animated GNOME HIG Top Stepper & Mini-LCD Shell Preview Widgets (GTK4 + Cairo)."""

from __future__ import annotations

import math
from typing import Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gtk  # noqa: E402


def _lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def _lerp_rgb(c1: tuple[float, float, float], c2: tuple[float, float, float], t: float) -> tuple[float, float, float]:
    t = max(0.0, min(1.0, t))
    return (_lerp(c1[0], c2[0], t), _lerp(c1[1], c2[1], t), _lerp(c1[2], c2[2], t))


class StepIndicator(Gtk.DrawingArea):
    """Animated filled numbered-circle stepper with smooth connecting progress line.

    Features:
      - Solid opaque-backed filled circles so the connecting line never bleeds through
      - Per-step animated color crossfade (upcoming -> Adwaita accent -> emerald green)
      - Subtle pop scale + animated checkmark stroke draw-in when a step completes
      - Soft breathing halo pulse on the active step circle
      - Pointer hover feedback & click-to-jump-back on completed steps
      - Zero deprecated `get_style_context()` calls; adapts cleanly to Light & Dark themes
    """

    def __init__(
        self,
        steps: list[str],
        *,
        on_step_clicked: Callable[[int], None] | None = None,
    ) -> None:
        super().__init__()
        self._steps = list(steps)
        self._on_step_clicked = on_step_clicked
        self._current = 0
        self._max_reached = 0
        self._completed_all = False

        # Animated state
        self._anim_pos: float = 0.0
        self._pulse_phase: float = 0.0
        self._last_frame_us: int = 0
        self._hover_idx: int = -1
        self._dot_centers: list[tuple[float, float]] = []
        # Per-step animation floats: (done_t, active_t, check_t, pop_t)
        self._step_done: list[float] = [0.0] * len(self._steps)
        self._step_active: list[float] = [1.0 if i == 0 else 0.0 for i in range(len(self._steps))]
        self._step_check: list[float] = [0.0] * len(self._steps)
        self._step_pop: list[float] = [0.0] * len(self._steps)
        self._shimmer_t: float = 0.0
        self._busy_install: bool = False

        self.set_content_height(70)
        self.set_hexpand(True)
        self.set_draw_func(self._on_draw)

        click = Gtk.GestureClick()
        click.connect("released", self._on_click)
        self.add_controller(click)

        motion = Gtk.EventControllerMotion()
        motion.connect("motion", self._on_motion)
        motion.connect("leave", self._on_leave)
        self.add_controller(motion)

        self._tick_id: int = 0
        self._ensure_tick()

    def _ensure_tick(self) -> None:
        if self._tick_id == 0:
            self._last_frame_us = 0
            self._tick_id = self.add_tick_callback(self._on_tick)

    @property
    def current_step(self) -> int:
        return self._current

    def set_busy(self, busy: bool) -> None:
        self._busy_install = bool(busy)
        if self._busy_install:
            self._ensure_tick()
        self.queue_draw()

    def set_steps(self, steps: list[str]) -> None:
        self._steps = list(steps)
        n = len(self._steps)
        self._current = min(self._current, max(0, n - 1))
        self._max_reached = min(self._max_reached, self._current)
        self._anim_pos = float(self._current)
        self._step_done = [1.0 if (self._completed_all or i < self._current) else 0.0 for i in range(n)]
        self._step_active = [1.0 if (not self._completed_all and i == self._current) else 0.0 for i in range(n)]
        self._step_check = [1.0 if (self._completed_all or i < self._current) else 0.0 for i in range(n)]
        self._step_pop = [0.0] * n
        self.queue_draw()

    def set_step(self, index: int, *, completed_all: bool = False) -> None:
        prev = self._current
        idx = max(0, min(len(self._steps) - 1, int(index)))
        self._current = idx
        if idx > self._max_reached:
            self._max_reached = idx
        self._completed_all = bool(completed_all)
        if idx != prev and 0 <= idx < len(self._step_pop):
            self._step_pop[idx] = 1.0
        if idx > prev and 0 <= prev < len(self._step_pop):
            self._step_pop[prev] = 0.8
        self._ensure_tick()
        self.queue_draw()

    def set_completed_all(self, done: bool = True) -> None:
        was_done = self._completed_all
        self._completed_all = done
        if done:
            self._busy_install = False
            self._current = len(self._steps) - 1
            self._max_reached = len(self._steps) - 1
            if not was_done and self._step_pop:
                self._step_pop[-1] = 1.0
        self._ensure_tick()
        self.queue_draw()

    def _on_tick(self, _widget: Gtk.Widget, frame_clock: Gdk.FrameClock) -> bool:
        now_us = frame_clock.get_frame_time()
        dt = 0.016 if self._last_frame_us == 0 else max(0.001, min(0.05, (now_us - self._last_frame_us) / 1e6))
        self._last_frame_us = now_us

        moving = False
        target = float(self._current)
        diff = target - self._anim_pos
        if abs(diff) > 0.002:
            self._anim_pos += diff * min(1.0, dt * 10.5)
            moving = True
        else:
            self._anim_pos = target

        if self._busy_install:
            self._shimmer_t = (self._shimmer_t + dt * 1.4) % 1.0
            moving = True

        for i in range(len(self._steps)):
            tgt_done = 1.0 if (self._completed_all or i < self._current) else 0.0
            tgt_act = 1.0 if (not self._completed_all and i == self._current) else 0.0
            if abs(tgt_done - self._step_done[i]) > 0.004:
                self._step_done[i] += (tgt_done - self._step_done[i]) * min(1.0, dt * 12.0)
                moving = True
            else:
                self._step_done[i] = tgt_done
            if abs(tgt_act - self._step_active[i]) > 0.004:
                self._step_active[i] += (tgt_act - self._step_active[i]) * min(1.0, dt * 12.0)
                moving = True
            else:
                self._step_active[i] = tgt_act
            if tgt_done > 0.5 and self._step_done[i] > 0.35 and self._step_check[i] < 1.0:
                self._step_check[i] = min(1.0, self._step_check[i] + dt * 6.5)
                moving = True
            elif tgt_done < 0.5 and self._step_check[i] > 0.0:
                self._step_check[i] = max(0.0, self._step_check[i] - dt * 9.0)
                moving = True
            if self._step_pop[i] > 0.005:
                self._step_pop[i] *= max(0.0, 1.0 - dt * 8.0)
                moving = True
            else:
                self._step_pop[i] = 0.0

        self.queue_draw()
        if not moving:
            self._tick_id = 0
            return False
        return True

    def _hit_completed(self, x: float, y: float) -> int:
        if not self._on_step_clicked or self._completed_all or self._busy_install:
            return -1
        for idx, (cx, cy) in enumerate(self._dot_centers):
            if idx < self._current and math.hypot(x - cx, y - cy) <= 21.0:
                return idx
        return -1

    def _on_motion(self, _ctrl: Gtk.EventControllerMotion, x: float, y: float) -> None:
        hit = self._hit_completed(x, y)
        if hit != self._hover_idx:
            self._hover_idx = hit
            self.set_cursor_from_name("pointer" if hit >= 0 else None)
            self.queue_draw()

    def _on_leave(self, _ctrl: Gtk.EventControllerMotion) -> None:
        if self._hover_idx != -1:
            self._hover_idx = -1
            self.set_cursor_from_name(None)
            self.queue_draw()

    def _on_click(self, _gesture: Gtk.GestureClick, _n: int, x: float, y: float) -> None:
        hit = self._hit_completed(x, y)
        if hit >= 0 and self._on_step_clicked:
            self._on_step_clicked(hit)

    def _on_draw(self, _area: Gtk.DrawingArea, cr, width: int, height: int) -> None:
        n = len(self._steps)
        if n == 0 or width < 60:
            return

        fg = self.get_color()
        fg_r, fg_g, fg_b = fg.red, fg.green, fg.blue
        is_dark = (0.299 * fg_r + 0.587 * fg_g + 0.114 * fg_b) > 0.5

        # Native Libadwaita palette (no deprecated style_context calls)
        accent = (0.21, 0.52, 0.89)
        success = (0.18, 0.72, 0.45) if is_dark else (0.15, 0.64, 0.41)
        idle_fill = (0.22, 0.22, 0.24) if is_dark else (0.86, 0.86, 0.89)
        idle_ring = (0.38, 0.38, 0.42) if is_dark else (0.68, 0.68, 0.73)
        track_bg = (fg_r, fg_g, fg_b)

        margin_x = max(36.0, min(64.0, width / float(n * 2)))
        cy = 25.0
        base_r = 13.0
        span = max(1.0, float(width) - 2.0 * margin_x)
        step_dx = span / float(max(1, n - 1)) if n > 1 else 0.0

        centers = [(margin_x + i * step_dx, cy) for i in range(n)]
        self._dot_centers = centers

        # 1. Background track line
        if n > 1:
            x0, x1 = centers[0][0], centers[-1][0]
            cr.set_line_cap(1)  # ROUND
            cr.set_line_width(3.4)
            cr.set_source_rgba(track_bg[0], track_bg[1], track_bg[2], 0.14)
            cr.move_to(x0, cy)
            cr.line_to(x1, cy)
            cr.stroke()

            # 2. Animated filled progress line (accent -> emerald when complete)
            fill_x = margin_x + self._anim_pos * step_dx
            if fill_x > x0 + 0.5:
                line_col = success if self._completed_all else accent
                cr.set_line_width(3.6)
                cr.set_source_rgba(line_col[0], line_col[1], line_col[2], 0.96)
                cr.move_to(x0, cy)
                cr.line_to(fill_x, cy)
                cr.stroke()

                # Subtle travelling sheen while actively installing
                if self._busy_install and not self._completed_all:
                    sx = x0 + self._shimmer_t * (fill_x - x0)
                    cr.set_line_width(4.2)
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.35)
                    cr.move_to(max(x0, sx - 16.0), cy)
                    cr.line_to(min(fill_x, sx + 16.0), cy)
                    cr.stroke()

        # 3. Draw each filled circle, border, glyph & label
        for i, (cx, cy_i) in enumerate(centers):
            dt_done = self._step_done[i]
            dt_act = self._step_active[i]
            dt_chk = self._step_check[i]
            pop = self._step_pop[i]
            is_hover = (i == self._hover_idx)

            r = base_r + pop * 2.4 + (1.2 if is_hover else 0.0)

            # Soft breathing halo on active step
            if dt_act > 0.05:
                pulse = 0.5 + 0.5 * math.sin(self._pulse_phase)
                halo_r = r + 4.0 + 3.2 * pulse
                cr.set_source_rgba(accent[0], accent[1], accent[2], dt_act * (0.14 + 0.10 * (1.0 - pulse)))
                cr.arc(cx, cy_i, halo_r, 0, math.tau)
                cr.fill()

            # Compute smoothly morphed circle fill color (opaque so track never bleeds through!)
            fill_rgb = _lerp_rgb(idle_fill, accent, dt_act)
            fill_rgb = _lerp_rgb(fill_rgb, success, dt_done)

            cr.set_source_rgba(fill_rgb[0], fill_rgb[1], fill_rgb[2], 1.0)
            cr.arc(cx, cy_i, r, 0, math.tau)
            cr.fill()

            # Crisp ring border for upcoming steps (fades away once active/done)
            ring_alpha = max(0.0, 1.0 - max(dt_act, dt_done))
            if ring_alpha > 0.02:
                cr.set_source_rgba(idle_ring[0], idle_ring[1], idle_ring[2], ring_alpha * 0.85)
                cr.set_line_width(1.6)
                cr.arc(cx, cy_i, r - 0.8, 0, math.tau)
                cr.stroke()

            # Inner glyph: animated checkmark stroke for done, bold number otherwise
            if dt_done > 0.35:
                cr.set_source_rgba(1.0, 1.0, 1.0, min(1.0, dt_chk * 1.15))
                cr.set_line_width(2.2)
                cr.set_line_cap(1)
                cr.set_line_join(1)
                p0 = (cx - 4.7, cy_i + 0.4)
                p1 = (cx - 1.3, cy_i + 3.8)
                p2 = (cx + 5.0, cy_i - 3.6)
                t = max(0.0, min(1.0, dt_chk))
                if t <= 0.45:
                    s = t / 0.45
                    cr.move_to(*p0)
                    cr.line_to(_lerp(p0[0], p1[0], s), _lerp(p0[1], p1[1], s))
                else:
                    s = (t - 0.45) / 0.55
                    cr.move_to(*p0)
                    cr.line_to(*p1)
                    cr.line_to(_lerp(p1[0], p2[0], s), _lerp(p1[1], p2[1], s))
                cr.stroke()
            else:
                num_txt = str(i + 1)
                cr.select_font_face("Sans", 0, 1)  # NORMAL, BOLD
                cr.set_font_size(11.5)
                ext = cr.text_extents(num_txt)
                # White on active filled circle, crisp foreground on upcoming
                txt_rgb = _lerp_rgb((fg_r, fg_g, fg_b), (1.0, 1.0, 1.0), dt_act)
                txt_a = _lerp(0.68, 0.99, dt_act)
                cr.set_source_rgba(txt_rgb[0], txt_rgb[1], txt_rgb[2], txt_a)
                cr.move_to(cx - (ext.width / 2.0 + ext.x_bearing), cy_i - (ext.height / 2.0 + ext.y_bearing))
                cr.show_text(num_txt)

            # Label underneath circle
            lbl = self._steps[i]
            cr.select_font_face("Sans", 0, 1 if dt_act > 0.5 else 0)
            cr.set_font_size(10.5)
            ext = cr.text_extents(lbl)
            lbl_a = 0.96 if dt_act > 0.5 else (0.80 if dt_done > 0.5 else 0.48)
            cr.set_source_rgba(fg_r, fg_g, fg_b, lbl_a)
            cr.move_to(cx - (ext.width / 2.0 + ext.x_bearing), cy_i + base_r + 18.0)
            cr.show_text(lbl)


class ShellPreviewCanvas(Gtk.DrawingArea):
    """Crisp mini-LCD Cairo preview showing Farad OS's Grid (3x2) or Kinetic List home shell."""

    def __init__(self, style: str = "grid") -> None:
        super().__init__()
        self._style = style  # "grid" | "list"
        self.set_content_width(136)
        self.set_content_height(68)
        self.set_draw_func(self._on_draw)

    def _on_draw(self, _area: Gtk.DrawingArea, cr, width: int, height: int) -> None:
        fg = self.get_color()
        r, g, b = fg.red, fg.green, fg.blue

        # Rounded LCD bezel
        rad = 8.0
        cr.new_sub_path()
        cr.arc(width - rad, rad, rad, -math.pi / 2, 0)
        cr.arc(width - rad, height - rad, rad, 0, math.pi / 2)
        cr.arc(rad, height - rad, rad, math.pi / 2, math.pi)
        cr.arc(rad, rad, rad, math.pi, 3 * math.pi / 2)
        cr.close_path()
        cr.set_source_rgba(r, g, b, 0.07)
        cr.fill_preserve()
        cr.set_source_rgba(r, g, b, 0.22)
        cr.set_line_width(1.2)
        cr.stroke()

        # Status bar line at top
        cr.set_source_rgba(r, g, b, 0.55)
        cr.rectangle(8, 7, 16, 3.2)
        cr.rectangle(width - 24, 7, 16, 3.2)
        cr.fill()
        cr.set_source_rgba(r, g, b, 0.16)
        cr.set_line_width(1.0)
        cr.move_to(6, 14.0)
        cr.line_to(width - 6, 14.0)
        cr.stroke()

        if self._style == "grid":
            cols, rows = 3, 2
            pad_x, pad_y = 12.0, 19.0
            cell_w = (width - 2 * pad_x) / cols
            cell_h = (height - pad_y - 7.0) / rows
            for row in range(rows):
                for col in range(cols):
                    x = pad_x + col * cell_w + 4
                    y = pad_y + row * cell_h + 2
                    tw, th = cell_w - 8, cell_h - 5
                    cr.set_source_rgba(r, g, b, 0.88 if (row == 0 and col == 0) else 0.24)
                    cr.rectangle(x, y, tw, th)
                    cr.fill()
        else:
            for idx in range(3):
                y = 19.0 + idx * 14.5
                if idx == 0:
                    cr.set_source_rgba(r, g, b, 0.84)
                    cr.rectangle(8, y, width - 16, 11.5)
                    cr.fill()
                else:
                    cr.set_source_rgba(r, g, b, 0.36)
                    cr.rectangle(11, y + 3, 6.5, 5.5)
                    cr.rectangle(22, y + 3.5, width - 50 - idx * 8, 4.2)
                    cr.fill()
