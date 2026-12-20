"""Animated GNOME HIG Top Stepper & Mini-LCD Shell Preview Widgets (GTK4 + Cairo)."""

from __future__ import annotations

import math
from typing import Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
from gi.repository import Gdk, Gtk  # noqa: E402


class StepIndicator(Gtk.DrawingArea):
    """Animated numbered round-dot stepper with connecting progress track line.

    Features:
      - 60 fps ease-out interpolation for the connecting progress line and active halo
      - Subtle breathing pulse on the active step circle
      - Green completed dots with crisp vector checkmarks
      - Clickable completed dots to jump back smoothly
      - Adapts natively to Libadwaita Light & Dark themes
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
        self._dot_centers: list[tuple[float, float]] = []

        self.set_content_height(66)
        self.set_hexpand(True)
        self.set_draw_func(self._on_draw)

        click = Gtk.GestureClick()
        click.connect("released", self._on_click)
        self.add_controller(click)

        self._tick_id = self.add_tick_callback(self._on_tick)

    @property
    def current_step(self) -> int:
        return self._current

    def set_steps(self, steps: list[str]) -> None:
        self._steps = list(steps)
        self._current = min(self._current, max(0, len(self._steps) - 1))
        self._max_reached = min(self._max_reached, self._current)
        self._anim_pos = float(self._current)
        self.queue_draw()

    def set_step(self, index: int, *, completed_all: bool = False) -> None:
        idx = max(0, min(len(self._steps) - 1, int(index)))
        self._current = idx
        if idx > self._max_reached:
            self._max_reached = idx
        self._completed_all = bool(completed_all)
        self.queue_draw()

    def set_completed_all(self, done: bool = True) -> None:
        self._completed_all = done
        if done:
            self._current = len(self._steps) - 1
            self._max_reached = len(self._steps) - 1
        self.queue_draw()

    def _on_tick(self, _widget: Gtk.Widget, frame_clock: Gdk.FrameClock) -> bool:
        now_us = frame_clock.get_frame_time()
        dt = 0.016 if self._last_frame_us == 0 else max(0.001, min(0.05, (now_us - self._last_frame_us) / 1e6))
        self._last_frame_us = now_us

        target = float(self._current)
        diff = target - self._anim_pos
        if abs(diff) > 0.001:
            self._anim_pos += diff * min(1.0, dt * 11.0)
        else:
            self._anim_pos = target

        self._pulse_phase = (self._pulse_phase + dt * 2.8) % (math.tau)
        self.queue_draw()
        return True

    def _on_click(self, _gesture: Gtk.GestureClick, _n: int, x: float, y: float) -> None:
        if not self._on_step_clicked or self._completed_all:
            return
        for idx, (cx, cy) in enumerate(self._dot_centers):
            if idx < self._current and math.hypot(x - cx, y - cy) <= 20.0:
                self._on_step_clicked(idx)
                return

    def _lookup_rgba(self, name: str, fallback: tuple[float, float, float, float]) -> tuple[float, float, float, float]:
        try:
            ok, col = self.get_style_context().lookup_color(name)
            if ok:
                return (col.red, col.green, col.blue, col.alpha)
        except Exception:
            pass
        return fallback

    def _on_draw(self, _area: Gtk.DrawingArea, cr, width: int, height: int) -> None:
        n = len(self._steps)
        if n == 0 or width < 60:
            return

        fg = self.get_color()
        fg_r, fg_g, fg_b = fg.red, fg.green, fg.blue
        accent = self._lookup_rgba("accent_bg_color", (0.21, 0.52, 0.89, 1.0))
        success = self._lookup_rgba("success_color", (0.18, 0.76, 0.49, 1.0))

        margin_x = max(38.0, min(68.0, width / float(n * 2)))
        cy = 24.0
        radius = 12.5
        span = max(1.0, float(width) - 2.0 * margin_x)
        step_dx = span / float(max(1, n - 1)) if n > 1 else 0.0

        centers = [(margin_x + i * step_dx, cy) for i in range(n)]
        self._dot_centers = centers

        # 1. Background track line
        if n > 1:
            x0, x1 = centers[0][0], centers[-1][0]
            cr.set_line_width(3.0)
            cr.set_line_cap(1)  # ROUND
            cr.set_source_rgba(fg_r, fg_g, fg_b, 0.13)
            cr.move_to(x0, cy)
            cr.line_to(x1, cy)
            cr.stroke()

            # 2. Animated filled progress line
            fill_x = margin_x + self._anim_pos * step_dx
            if fill_x > x0 + 0.5:
                if self._completed_all:
                    cr.set_source_rgba(success[0], success[1], success[2], 0.92)
                else:
                    cr.set_source_rgba(accent[0], accent[1], accent[2], 0.92)
                cr.set_line_width(3.2)
                cr.move_to(x0, cy)
                cr.line_to(fill_x, cy)
                cr.stroke()

        # 3. Draw each numbered dot & label
        for i, (cx, cy_i) in enumerate(centers):
            is_done = self._completed_all or i < self._current
            is_active = (not self._completed_all) and (i == self._current)

            # Soft breathing halo on active step
            if is_active:
                pulse = 0.5 + 0.5 * math.sin(self._pulse_phase)
                halo_r = radius + 4.5 + 2.8 * pulse
                cr.set_source_rgba(accent[0], accent[1], accent[2], 0.14 + 0.10 * (1.0 - pulse))
                cr.arc(cx, cy_i, halo_r, 0, math.tau)
                cr.fill()

            # Circle fill
            if is_done:
                cr.set_source_rgba(success[0], success[1], success[2], 1.0)
                cr.arc(cx, cy_i, radius, 0, math.tau)
                cr.fill()
            elif is_active:
                cr.set_source_rgba(accent[0], accent[1], accent[2], 1.0)
                cr.arc(cx, cy_i, radius, 0, math.tau)
                cr.fill()
            else:
                # Subtle surface-matched dot with crisp border
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.08)
                cr.arc(cx, cy_i, radius, 0, math.tau)
                cr.fill()
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.25)
                cr.set_line_width(1.5)
                cr.arc(cx, cy_i, radius - 0.75, 0, math.tau)
                cr.stroke()

            # Inner glyph: checkmark for done, number for active/upcoming
            if is_done:
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.98)
                cr.set_line_width(2.1)
                cr.set_line_cap(1)
                cr.set_line_join(1)
                cr.move_to(cx - 4.6, cy_i + 0.4)
                cr.line_to(cx - 1.3, cy_i + 3.8)
                cr.line_to(cx + 5.0, cy_i - 3.6)
                cr.stroke()
            else:
                num_txt = str(i + 1)
                cr.select_font_face("Sans", 0, 1)  # NORMAL, BOLD
                cr.set_font_size(11.0)
                ext = cr.text_extents(num_txt)
                if is_active:
                    cr.set_source_rgba(1.0, 1.0, 1.0, 0.98)
                else:
                    cr.set_source_rgba(fg_r, fg_g, fg_b, 0.58)
                cr.move_to(cx - (ext.width / 2.0 + ext.x_bearing), cy_i - (ext.height / 2.0 + ext.y_bearing))
                cr.show_text(num_txt)

            # Label underneath dot
            lbl = self._steps[i]
            cr.select_font_face("Sans", 0, 1 if is_active else 0)
            cr.set_font_size(10.5)
            ext = cr.text_extents(lbl)
            if is_active:
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.96)
            elif is_done:
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.76)
            else:
                cr.set_source_rgba(fg_r, fg_g, fg_b, 0.44)
            cr.move_to(cx - (ext.width / 2.0 + ext.x_bearing), cy_i + radius + 16.5)
            cr.show_text(lbl)


class ShellPreviewCanvas(Gtk.DrawingArea):
    """Crisp mini-LCD Cairo preview showing Farad OS's Grid (3x2) or Kinetic List home shell."""

    def __init__(self, style: str = "grid") -> None:
        super().__init__()
        self._style = style  # "grid" | "list"
        self.set_content_width(128)
        self.set_content_height(64)
        self.set_draw_func(self._on_draw)

    def _on_draw(self, _area: Gtk.DrawingArea, cr, width: int, height: int) -> None:
        fg = self.get_color()
        r, g, b = fg.red, fg.green, fg.blue

        # Rounded LCD bezel
        rad = 7.0
        cr.new_sub_path()
        cr.arc(width - rad, rad, rad, -math.pi / 2, 0)
        cr.arc(width - rad, height - rad, rad, 0, math.pi / 2)
        cr.arc(rad, height - rad, rad, math.pi / 2, math.pi)
        cr.arc(rad, rad, rad, math.pi, 3 * math.pi / 2)
        cr.close_path()
        cr.set_source_rgba(r, g, b, 0.08)
        cr.fill_preserve()
        cr.set_source_rgba(r, g, b, 0.22)
        cr.set_line_width(1.2)
        cr.stroke()

        # Status bar line at top
        cr.set_source_rgba(r, g, b, 0.55)
        cr.rectangle(8, 7, 14, 3)
        cr.rectangle(width - 22, 7, 14, 3)
        cr.fill()
        cr.set_source_rgba(r, g, b, 0.16)
        cr.set_line_width(1.0)
        cr.move_to(6, 13.5)
        cr.line_to(width - 6, 13.5)
        cr.stroke()

        if self._style == "grid":
            # 3x2 icon grid with first tile highlighted
            cols, rows = 3, 2
            pad_x, pad_y = 12.0, 18.0
            cell_w = (width - 2 * pad_x) / cols
            cell_h = (height - pad_y - 6.0) / rows
            for row in range(rows):
                for col in range(cols):
                    x = pad_x + col * cell_w + 4
                    y = pad_y + row * cell_h + 2
                    tw, th = cell_w - 8, cell_h - 5
                    if row == 0 and col == 0:
                        cr.set_source_rgba(r, g, b, 0.85)
                        cr.rectangle(x, y, tw, th)
                        cr.fill()
                    else:
                        cr.set_source_rgba(r, g, b, 0.24)
                        cr.rectangle(x, y, tw, th)
                        cr.fill()
        else:
            # Kinetic 3-row list with inverted selection bar on row 1
            for idx in range(3):
                y = 18.0 + idx * 14.0
                if idx == 0:
                    cr.set_source_rgba(r, g, b, 0.82)
                    cr.rectangle(8, y, width - 16, 11)
                    cr.fill()
                else:
                    cr.set_source_rgba(r, g, b, 0.38)
                    cr.rectangle(11, y + 3, 6, 5)
                    cr.rectangle(22, y + 3.5, width - 48 - idx * 8, 4)
                    cr.fill()
