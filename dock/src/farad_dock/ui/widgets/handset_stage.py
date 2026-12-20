"""HandsetStage: full-scale interactive 3D radio dock pane with compact hardware icon strip & DnD."""

from __future__ import annotations

import dataclasses
import math
import time
from pathlib import Path
from typing import Any, Callable, Mapping

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Gdk, Gio, GLib, Gtk  # noqa: E402

from ...device.keys import KEY_BINDINGS, keyval_label
from ...device.knobs import KnobEvent, PowerPotentiometer, RotaryEncoderKnob
from ...render.capture import encode_png_rgba, render_lcd_to_rgba
from ...render.handset.catalog import MODELS, compute_handset_geometry, radio_model
from ...render.handset.parts import draw_pango_text
from ...render.handset.renderer import HandsetRenderer
from ...render.lcd import LCD_PALETTES
from ...render.paint import round_rect
from ..runtime import DockRuntime


def hit_test_handset(
    hitboxes: Mapping[str, tuple[float, float, float, float]],
    lx: float,
    ly: float,
) -> str | None:
    """
    Forgiving nearest-button hit-tester in logical handset coordinates:
      1. Exact containment always wins (smallest-area hitbox breaks ties).
      2. Near misses snap to the closest button edge within a size-adaptive
         reach radius (larger halo around small buttons/snap domes/side keys,
         tighter around large keys) without grabbing across empty chassis gaps.
    """
    best_exact: tuple[float, str] | None = None
    best_near: tuple[float, float, str] | None = None

    for kn, (rx, ry, rw, rh) in hitboxes.items():
        if rx <= lx <= rx + rw and ry <= ly <= ry + rh:
            area = rw * rh
            if best_exact is None or area < best_exact[0]:
                best_exact = (area, kn)
            continue

        # Euclidean distance from pointer to clamped rectangle boundary
        dx = rx - lx if lx < rx else (lx - (rx + rw) if lx > rx + rw else 0.0)
        dy = ry - ly if ly < ry else (ly - (ry + rh) if ly > ry + rh else 0.0)
        edge_dist = math.hypot(dx, dy)

        min_dim = min(rw, rh)
        if kn in ("_torch", "_knob_vol"):
            reach = 10.0
        elif min_dim <= 28.0:
            reach = 13.0
        elif min_dim <= 38.0:
            reach = 10.5
        else:
            reach = 7.0

        if edge_dist <= reach:
            cx, cy = rx + rw * 0.5, ry + rh * 0.5
            center_dist = math.hypot(lx - cx, ly - cy)
            cand = (edge_dist, center_dist, kn)
            if best_near is None or cand < best_near:
                best_near = cand

    if best_exact is not None:
        return best_exact[1]
    return best_near[2] if best_near is not None else None


class HandsetStage(Gtk.Box):
    """Self-contained interactive 3D handset stage with 60 FPS animations, quick icon strip and DnD."""

    def __init__(
        self,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_drop_file: Callable[[Path], None],
        on_toggle_keyboard: Callable[[], None],
        on_record: Callable[[], None],
        on_snapshot: Callable[[], None],
        on_open_hardware: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_drop_file = on_drop_file
        self._on_toggle_keyboard = on_toggle_keyboard
        self._on_record = on_record
        self._on_snapshot = on_snapshot
        self._on_open_hardware = on_open_hardware

        self.add_css_class("handset-stage")
        self.set_hexpand(False)
        self.set_vexpand(True)

        self.renderer = HandsetRenderer()
        self.power_knob = PowerPotentiometer(powered=True, volume=runtime.audio.volume)
        self.encoder_knob = RotaryEncoderKnob(mode="tune")
        self._knob_drag_active: bool = False
        self._knob_drag_last_xy: tuple[float, float] = (0.0, 0.0)
        self._knob_last_sync: float = 0.0
        self._knob_osd: Gtk.Label | None = None
        self._knob_osd_timer: int | None = None
        self.pressed_keys: set[str] = set()
        self.long_pressing: set[str] = set()
        self._hovered_key: str | None = None
        self._hovered_probe: tuple[str, str, str, tuple[float, float, float, float]] | None = None
        self._pointer_active_key: str | None = None
        self._press_anim: dict[str, float] = {}
        self._hover_anim: dict[str, float] = {}
        self._anim_timer: int | None = None
        self._hold_timers: dict[str, int] = {}
        self._frame_pending = False
        self.alt_hints = False
        self._sizing = ""
        self._zoom_lcd = False
        self._zoom_t = 0.0
        self._ctx_popover: Gtk.PopoverMenu | None = None
        self.on_rec_event: Callable[[], None] | None = None

        # --- Full-Scale Interactive 3D Handset DrawingArea ---
        self.area = Gtk.DrawingArea(halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER, focusable=True, vexpand=True)
        self.area.update_property([Gtk.AccessibleProperty.LABEL], ["Interactive radio handset"])
        self.area.set_margin_top(6)
        self.area.set_margin_start(10)
        self.area.set_margin_end(10)
        self.area.set_has_tooltip(True)
        self.area.connect("query-tooltip", self._on_query_tooltip)
        self.area.set_draw_func(self._draw)

        g_l = Gtk.GestureClick(button=1)
        g_l.connect("pressed", self._on_press)
        g_l.connect("released", lambda *_a: self.release_pointer_keys())
        g_l.connect("unpaired-release", lambda *_a: self.release_pointer_keys())
        g_l.connect("cancel", lambda *_a: self.release_pointer_keys())
        self.area.add_controller(g_l)

        g_drag = Gtk.GestureDrag(button=1)
        g_drag.connect("drag-begin", self._on_knob_drag_begin)
        g_drag.connect("drag-update", self._on_knob_drag_update)
        g_drag.connect("drag-end", self._on_knob_drag_end)
        self.area.add_controller(g_drag)

        g_scroll = Gtk.EventControllerScroll(flags=Gtk.EventControllerScrollFlags.VERTICAL)
        g_scroll.connect("scroll", self._on_knob_scroll)
        self.area.add_controller(g_scroll)

        g_r = Gtk.GestureClick(button=3)
        g_r.connect("pressed", self._on_right_click)
        self.area.add_controller(g_r)

        g_m = Gtk.EventControllerMotion()
        g_m.connect("motion", self._on_motion)
        g_m.connect("leave", lambda _c: (self._set_hovered(None), self._set_hovered_probe(None)))
        self.area.add_controller(g_m)

        # Drag-and-drop (.xfw, .bin, .pkg, or KernFS files right onto the radio)
        drop = Gtk.DropTarget.new(Gio.File, Gdk.DragAction.COPY)
        drop.connect("enter", lambda *_a: (self.add_css_class("drop-active"), Gdk.DragAction.COPY)[1])
        drop.connect("leave", lambda *_a: self.remove_css_class("drop-active"))
        drop.connect("drop", self._on_drop)
        self.add_controller(drop)

        self.append(self._wrap_stage_overlay(self.area))

        # --- Single Bottom Control Row: [hardware & keyboard pill]  [mic & headphone pill] ---
        controls = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8, halign=Gtk.Align.CENTER, margin_bottom=8)
        self._bottom_row = controls

        strip = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=3)
        strip.add_css_class("stage-toolbar")
        self._quick_btns: dict[str, Gtk.Button] = {}
        for bid, icon, tip, cb in (
            ("torch", "farad-flashlight-symbolic", "Flashlight (F3)", lambda: self._run_quick("torch")),
            ("lock", "system-lock-screen-symbolic", "Keypad Lock (F4)", lambda: self._run_quick("lock")),
            ("headless", "video-display-symbolic", "Headless Mode (F6 · Hold MENU+EXIT 3s on radio to exit)", lambda: self._run_quick("headless")),
            ("record", "media-record-symbolic", "Record GIF (Ctrl+R)", self._on_record),
            ("shot", "camera-photo-symbolic", "Save Snapshot (Ctrl+S)", self._on_snapshot),
            ("keyboard", "input-keyboard-symbolic", "Keyboard → Radio (Ctrl+K)", self._on_toggle_keyboard),
        ):
            b = Gtk.Button(icon_name=icon, tooltip_text=tip)
            b.add_css_class("flat")
            b.add_css_class("circular")
            b.update_property([Gtk.AccessibleProperty.LABEL], [tip])
            b.connect("clicked", lambda _b, f=cb: f())
            strip.append(b)
            self._quick_btns[bid] = b
        self.kbd_btn = self._quick_btns["keyboard"]
        controls.append(strip)

        # Discord-style Mic & Headphone controls (Headless RigWire audio + Kenwood sound card)
        audio_grp = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=3)
        audio_grp.add_css_class("stage-toolbar")

        self.mic_btn = Gtk.Button(icon_name="microphone-sensitivity-muted-symbolic", tooltip_text="Microphone Mute / Unmute (Kenwood TX)")
        self.mic_btn.add_css_class("flat")
        self.mic_btn.add_css_class("circular")
        self.mic_btn.update_property([Gtk.AccessibleProperty.LABEL], ["Toggle Microphone"])
        self.mic_btn.connect("clicked", lambda _b: self._toggle_mic())
        audio_grp.append(self.mic_btn)

        self.hp_btn = Gtk.Button(icon_name="audio-headphones-symbolic", tooltip_text="Headphones / RigWire Audio Monitor")
        self.hp_btn.add_css_class("flat")
        self.hp_btn.add_css_class("circular")
        self.hp_btn.update_property([Gtk.AccessibleProperty.LABEL], ["Toggle Headphones"])
        self.hp_btn.connect("clicked", lambda _b: self._toggle_headphones())
        audio_grp.append(self.hp_btn)

        controls.append(audio_grp)
        self.append(controls)

        # Subscribe to runtime events
        runtime.events.subscribe("link.frame", lambda _e: self.schedule_frame(), main_thread=False)
        runtime.events.subscribe("link.connected", lambda _e: self.refresh_state(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self.refresh_state(), main_thread=True)
        runtime.events.subscribe("link.telemetry", lambda _e: self.refresh_state(), main_thread=True)
        runtime.events.subscribe("audio.changed", lambda _e: self._refresh_audio_btns(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self.refresh_state(), main_thread=True)
        runtime.events.subscribe("handset.changed", lambda _e: self._on_model_changed(), main_thread=True)
        runtime.events.subscribe("lcd.changed", lambda _e: self.queue_redraw(), main_thread=True)

        self.set_sizing("desktop")
        self.refresh_state()
        self._refresh_audio_btns()

    def _wrap_stage_overlay(self, child: Gtk.Widget) -> Gtk.Overlay:
        """Native GTK4/Libadwaita HIG OSD overlay for rotary knob readout (replaces custom canvas HUDs)."""
        overlay = Gtk.Overlay(vexpand=True)
        overlay.set_child(child)
        osd = Gtk.Label(
            halign=Gtk.Align.END,
            valign=Gtk.Align.START,
            margin_top=10,
            margin_end=14,
            visible=False,
            can_target=False,
        )
        osd.add_css_class("osd")
        osd.add_css_class("caption")
        osd.add_css_class("numeric")
        overlay.add_overlay(osd)
        self._knob_osd = osd
        return overlay

    def _show_knob_osd(self, text: str, *, hold_ms: int = 1100) -> None:
        if self._knob_osd is None:
            return
        self._knob_osd.set_text(text)
        self._knob_osd.set_visible(True)
        if self._knob_osd_timer is not None:
            GLib.source_remove(self._knob_osd_timer)
            self._knob_osd_timer = None
        if not self._knob_drag_active:
            def _hide() -> bool:
                self._knob_osd_timer = None
                if self._knob_osd is not None and not self._knob_drag_active:
                    self._knob_osd.set_visible(False)
                return False

            self._knob_osd_timer = GLib.timeout_add(hold_ms, _hide)

    def _on_drop(self, _target: Any, value: Any, _x: float, _y: float) -> bool:
        self.remove_css_class("drop-active")
        if isinstance(value, Gio.File):
            path_str = value.get_path()
            if path_str:
                self._on_drop_file(Path(path_str))
                return True
        return False

    def _run_quick(self, action: str) -> None:
        lk = self.runtime.link
        if action == "torch" and not lk.has_torch:
            self._on_toast(f"{radio_model(self.runtime.active_model).label} has no hardware flashlight")
            return
        if action == "torch" and lk.connected and lk.link_mode == "stock_bl" and lk.emu_ctl_port:
            lk.set_flashlight(not lk.torch_on)
            self.refresh_state()
            self.area.queue_draw()
            return
        if not lk.connected or lk.link_mode != "rigwire":
            self._on_toast("Connect a RigWire radio first")
            return
        if action == "torch":
            lk.set_flashlight(not lk.torch_on)
        elif action == "lock":
            lk.set_keypad_lock(not lk.keypad_locked)
            self._on_toast("Keypad locked" if lk.keypad_locked else "Keypad unlocked")
        elif action == "vfo":
            lk.toggle_vfo()
        elif action == "headless":
            lk.set_headless(not lk.headless)
            self._on_toast(
                "Headless mode on · Hold MENU+EXIT 3s on radio to exit"
                if lk.headless
                else "Headless mode off"
            )
        if self.on_rec_event:
            self.on_rec_event()
        self.refresh_state()
        self.area.queue_draw()

    def set_compact(self, compact: bool) -> None:
        """Mini-Dock: trim side/vertical gutters so the window hugs the handset."""
        side = 2 if compact else 10
        self.area.set_margin_start(side)
        self.area.set_margin_end(side)
        self.area.set_margin_top(2 if compact else 6)
        self.set_spacing(4 if compact else 6)
        self._bottom_row.set_margin_bottom(6 if compact else 8)

    def set_sizing(self, mode: str) -> None:
        """
        Handset sizing policy (drawing always keeps aspect ratio and is centred):
          "mini"    — fixed 1:1 handset; the Mini-Dock window hugs it.
          "desktop" — 1:1 width (fixed side pane), height may shrink to 70 % on short screens.
          "phone"   — fills the page, scaling between 70 % and the available space.
        """
        if mode == self._sizing:
            return
        self._sizing = mode
        phone = mode == "phone"
        self.set_hexpand(phone)
        self.area.set_hexpand(phone)
        self.area.set_halign(Gtk.Align.FILL if phone else Gtk.Align.CENTER)
        self.area.set_valign(Gtk.Align.CENTER if mode == "mini" else Gtk.Align.FILL)
        self.sync_geometry()

    def sync_geometry(self) -> tuple[int, int]:
        lw, lh = compute_handset_geometry(self.runtime.active_model)
        kw = 0.7 if self._sizing == "phone" else 1.0
        kh = 1.0 if self._sizing == "mini" else 0.7
        self.area.set_content_width(int(lw * kw))
        self.area.set_content_height(int(lh * kh))
        return lw, lh

    def _on_model_changed(self) -> None:
        self.sync_geometry()
        self.refresh_state()
        self.queue_redraw()

    def queue_redraw(self) -> None:
        fb, _pr, _led, _torch = self.current_display_state()
        self.runtime.lcd_state.step(fb, self.runtime.lcd_st)
        self.area.queue_draw()

    def refresh_state(self) -> None:
        lk = self.runtime.link
        if lk.connected and not self._knob_drag_active:
            self.power_knob.sync_external(
                powered=(lk.link_mode != "powered_off" and lk.powered),
                volume_pct=lk.volume_pct if lk.emu_ctl_port else None,
            )
        online = lk.connected and lk.link_mode == "rigwire"
        emu_bl = lk.connected and lk.link_mode == "stock_bl" and bool(lk.emu_ctl_port)
        has_torch = radio_model(self.runtime.active_model).has_torch
        for key, active in (
            ("torch", lk.torch_on),
            ("lock", lk.keypad_locked),
            ("headless", lk.headless),
        ):
            btn = self._quick_btns[key]
            if key == "torch":
                btn.set_visible(has_torch)
            can_use = (online or (key == "torch" and emu_bl)) and (key != "torch" or has_torch)
            btn.set_sensitive(can_use)
            pressed = bool(active and can_use)
            btn.update_state([Gtk.AccessibleState.PRESSED], [1 if pressed else 0])
            if pressed:
                btn.add_css_class("active-toggle")
            else:
                btn.remove_css_class("active-toggle")
        self.area.queue_draw()

    def set_recording(self, recording: bool) -> None:
        btn = self._quick_btns.get("record")
        if btn is None:
            return
        btn.update_state([Gtk.AccessibleState.PRESSED], [1 if recording else 0])
        if recording:
            btn.add_css_class("rec-live")
        else:
            btn.remove_css_class("rec-live")

    def _toggle_mic(self) -> None:
        aud = self.runtime.audio
        if not aud.mic_enabled and aud.kenwood_tx_device is None:
            self._on_toast("Pair a Kenwood TX sound card in Preferences → Audio to route mic")
        aud.set_mic(not aud.mic_enabled)

    def _toggle_headphones(self) -> None:
        aud = self.runtime.audio
        aud.set_headphones(not aud.headphones_enabled)

    def _refresh_audio_btns(self) -> None:
        aud = self.runtime.audio
        # Mic toggle (Discord-style: red muted when off, accent/live when unmuted)
        self.mic_btn.set_icon_name("audio-input-microphone-symbolic" if aud.mic_enabled else "microphone-sensitivity-muted-symbolic")
        self.mic_btn.update_state([Gtk.AccessibleState.PRESSED], [1 if aud.mic_enabled else 0])
        if aud.mic_enabled:
            self.mic_btn.remove_css_class("audio-muted")
            self.mic_btn.add_css_class("active-toggle")
        else:
            self.mic_btn.remove_css_class("active-toggle")
            self.mic_btn.add_css_class("audio-muted")

        # Headphone toggle (Discord-style: red deafened when off, normal when listening)
        self.hp_btn.set_icon_name("audio-headphones-symbolic" if aud.headphones_enabled else "audio-volume-muted-symbolic")
        self.hp_btn.update_state([Gtk.AccessibleState.PRESSED], [1 if aud.headphones_enabled else 0])
        if aud.headphones_enabled:
            self.hp_btn.remove_css_class("audio-muted")
        else:
            self.hp_btn.add_css_class("audio-muted")

    def update_keyboard_chip(self, *, enabled: bool, live_typing: bool) -> None:
        """Keyboard bridge state on the single keyboard icon: accent when routing keys, typing tint when live-typing."""
        btn = self.kbd_btn
        for cls in ("active-toggle", "kbd-typing"):
            btn.remove_css_class(cls)
        if live_typing:
            btn.add_css_class("kbd-typing")
            tip = "Live typing · Esc or click to stop"
        elif enabled:
            btn.add_css_class("active-toggle")
            tip = "Keyboard → Radio on · click to turn off (Ctrl+K) · hold Alt for key hints"
        else:
            tip = "Keyboard → Radio off · click to route keyboard & scroll wheel to the radio (Ctrl+K)"
        btn.set_tooltip_text(tip)
        btn.update_state([Gtk.AccessibleState.PRESSED], [1 if (enabled or live_typing) else 0])

    def current_display_state(self) -> tuple[bytes, frozenset[str], str, bool]:
        """Live radio state (never recorded clip frames; those render in the Capture preview)."""
        lk = self.runtime.link
        if not lk.connected or lk.link_mode == "powered_off":
            return bytes(1024), frozenset(self.pressed_keys), "off", False
        if self.runtime.flashing_active or lk.link_mode == "stock_bl":
            return bytes(1024), frozenset(self.pressed_keys), "off", lk.torch_on and lk.has_torch
        if lk.link_mode in ("booting", "recovery"):
            return lk.last_fb, frozenset(self.pressed_keys), lk.status_led, lk.torch_on and lk.has_torch
        led = lk.status_led
        return lk.last_fb, frozenset(self.pressed_keys), led, lk.torch_on and lk.has_torch

    def ensure_anim_loop(self) -> None:
        if self._anim_timer is None:
            self._anim_timer = GLib.timeout_add(16, self._tick_animations)

    def _tick_animations(self) -> bool:
        active = False
        fb, pressed, _led, _torch = self.current_display_state()
        if self.runtime.lcd_state.step(fb, self.runtime.lcd_st):
            active = True

        for kn in set(self._press_anim.keys()) | set(pressed):
            tgt = 1.0 if kn in pressed else 0.0
            cur = self._press_anim.get(kn, 0.0)
            nxt = cur + (tgt - cur) * (0.58 if tgt > cur else 0.30)
            if abs(tgt - nxt) < 0.015:
                self._press_anim.pop(kn, None) if tgt == 0.0 else self._press_anim.__setitem__(kn, 1.0)
            else:
                self._press_anim[kn] = nxt
                active = True

        for kn in set(self._hover_anim.keys()) | ({self._hovered_key} if self._hovered_key else set()):
            tgt = 1.0 if kn == self._hovered_key else 0.0
            cur = self._hover_anim.get(kn, 0.0)
            nxt = cur + (tgt - cur) * 0.35
            if abs(tgt - nxt) < 0.015:
                self._hover_anim.pop(kn, None) if tgt == 0.0 else self._hover_anim.__setitem__(kn, 1.0)
            else:
                self._hover_anim[kn] = nxt
                active = True

        tgt_z = 1.0 if self._zoom_lcd else 0.0
        if abs(tgt_z - self._zoom_t) > 0.008:
            self._zoom_t += (tgt_z - self._zoom_t) * 0.28
            active = True
        else:
            self._zoom_t = tgt_z

        self.area.queue_draw()
        if not active:
            self._anim_timer = None
            return False
        return True

    def schedule_frame(self) -> None:
        if not self._frame_pending:
            self._frame_pending = True
            GLib.idle_add(self._on_new_frame_main)

    def _on_new_frame_main(self) -> bool:
        self._frame_pending = False
        if self.on_rec_event:
            self.on_rec_event()
        fb, _pr, _led, _torch = self.current_display_state()
        settling = self.runtime.lcd_state.step(fb, self.runtime.lcd_st)
        self.area.queue_draw()
        if settling:
            self.ensure_anim_loop()
        return False

    def _view_transform(self, w: int, h: int) -> tuple[float, float, float]:
        """Compute (scale, ox, oy) interpolating smoothly between full handset and zoomed LCD."""
        lw, lh = compute_handset_geometry(self.runtime.active_model)
        fit_scale = min(w / float(lw), h / float(lh))
        fit_ox = (w - lw * fit_scale) * 0.5
        fit_oy = (h - lh * fit_scale) * 0.5
        t = self._zoom_t
        if t <= 0.001:
            return fit_scale, fit_ox, fit_oy
        lx, ly, lr_w, lr_h = self.renderer._lcd_rect
        if lr_w <= 0 or lr_h <= 0:
            return fit_scale, fit_ox, fit_oy
        # Frame the LCD + glossy black surround cleanly inside the stage (~88% fill)
        pad_x, pad_y = lr_w * 0.14, lr_h * 0.16
        z_scale = min(w / float(lr_w + pad_x * 2.0), h / float(lr_h + pad_y * 2.0))
        cx, cy = lx + lr_w * 0.5, ly + lr_h * 0.5
        z_ox = w * 0.5 - cx * z_scale
        z_oy = h * 0.5 - cy * z_scale
        # Smoothstep interpolation
        st = t * t * (3.0 - 2.0 * t)
        return (
            fit_scale + (z_scale - fit_scale) * st,
            fit_ox + (z_ox - fit_ox) * st,
            fit_oy + (z_oy - fit_oy) * st,
        )

    def set_zoom_lcd(self, zoomed: bool) -> None:
        self._zoom_lcd = bool(zoomed)
        self.ensure_anim_loop()

    def _draw(self, _area: Any, cr: Any, w: int, h: int) -> None:
        scale, ox, oy = self._view_transform(w, h)
        cr.save()
        cr.translate(ox, oy)
        cr.scale(scale, scale)
        _fb, _pr, led, torch = self.current_display_state()
        lk = self.runtime.link
        lcd_off = (
            (not lk.connected)
            or self.runtime.flashing_active
            or lk.link_mode in ("stock_bl", "powered_off")
            or (lk.link_mode == "booting" and not lk.emu_backlight_on)
        )
        eff_st = dataclasses.replace(self.runtime.lcd_st, backlight=0) if lcd_off else self.runtime.lcd_st
        self.renderer.paint(
            cr,
            self.runtime.active_model,
            self.runtime.lcd_state,
            eff_st,
            press_anim=self._press_anim,
            hover_anim=self._hover_anim,
            led_state=led,
            torch_on=torch,
            knob_angle_deg=self.power_knob.angle_deg,
            knob_powered=self.power_knob.powered,
            knob_volume_pct=self.power_knob.volume_pct,
            knob_dragging=self._knob_drag_active,
            knob_strain=self.power_knob.detent_strain,
        )
        if self.alt_hints:
            self._draw_key_hints(cr)
        if self._hovered_probe is not None and self._hovered_key is None:
            _pid, _title, _detail, (rx, ry, rw, rh) = self._hovered_probe
            round_rect(cr, rx - 1.5, ry - 1.5, rw + 3.0, rh + 3.0, 4.5)
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.14)
            cr.fill_preserve()
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.65)
            cr.set_line_width(1.1)
            cr.stroke()
        cr.restore()

    _K10_KEY_TIPS: dict[str, tuple[str, str]] = {
        "_knob_vol": (
            "Power / Volume Potentiometer",
            "Drag or scroll to rotate · Detent click switches emulator power ON/OFF & regulates audio gain",
        ),
        "side3": ("APRS / Side Key 3", "Customizable UV-K10 Pro side key · F8"),
        "ab": ("A/B Switch", "Switch active VFO channel · F9"),
        "vm": ("VFO / MR", "Toggle frequency / memory mode · F10"),
        "band": ("Band Switch", "Cycle frequency bands · F11"),
    }

    def _on_query_tooltip(self, _widget: Gtk.Widget, x: int, y: int, _kb: bool, tooltip: Gtk.Tooltip) -> bool:
        """Native GTK4 tooltip for PCB/bench hardware components & K10 Pro extra keys (GNOME HIG)."""
        kn = self._hit_test(float(x), float(y))
        if kn is not None:
            tip = self._K10_KEY_TIPS.get(kn)
            if tip is None:
                return False
            tooltip.set_markup(
                f"<b>{GLib.markup_escape_text(tip[0])}</b>\n"
                f"<small>{GLib.markup_escape_text(tip[1])}</small>"
            )
            return True
        probe = self._hit_test_probe(float(x), float(y))
        if probe is None:
            return False
        _pid, title, detail, _rect = probe
        tooltip.set_markup(
            f"<b>{GLib.markup_escape_text(title)}</b>\n"
            f"<small>{GLib.markup_escape_text(detail)}</small>"
        )
        return True

    def _draw_key_hints(self, cr: Any) -> None:
        hints = {action: keyval_label(names[0]) for action, _d, names in KEY_BINDINGS}
        hints["_torch"] = hints["torch"]
        for kn, (rx, ry, rw, rh) in self.renderer.hitboxes.items():
            label = hints.get(kn)
            if not label or label in (kn, "*"):
                continue
            bw = max(18.0, 7.0 * len(label) + 10.0)
            bx, by = rx + rw * 0.5 - bw * 0.5, ry + rh * 0.5 - 9.0
            round_rect(cr, bx, by, bw, 18.0, 5.0)
            cr.set_source_rgba(0.05, 0.07, 0.10, 0.90)
            cr.fill_preserve()
            cr.set_source_rgba(0.22, 0.74, 0.97, 0.95)
            cr.set_line_width(1.2)
            cr.stroke()
            draw_pango_text(cr, label, bx + bw * 0.5, by + 9.0, font_desc="Sans Bold 8", rgba=(0.95, 0.97, 1.0, 1.0), halign="center")

    def _to_logical(self, x: float, y: float) -> tuple[float, float] | None:
        w, h = self.area.get_width(), self.area.get_height()
        if w <= 0 or h <= 0:
            return None
        scale, ox, oy = self._view_transform(w, h)
        if scale <= 0:
            return None
        return (x - ox) / scale, (y - oy) / scale

    def _is_in_lcd(self, x: float, y: float) -> bool:
        pt = self._to_logical(x, y)
        if pt is None:
            return False
        lx, ly, lw, lh = self.renderer._lcd_rect
        return lx <= pt[0] <= lx + lw and ly <= pt[1] <= ly + lh

    def _hit_test(self, x: float, y: float) -> str | None:
        pt = self._to_logical(x, y)
        if pt is None:
            return None
        return hit_test_handset(self.renderer.hitboxes, pt[0], pt[1])

    def _hit_test_probe(self, x: float, y: float) -> tuple[str, str, str, tuple[float, float, float, float]] | None:
        if not self.renderer.probe_zones:
            return None
        pt = self._to_logical(x, y)
        if pt is None:
            return None
        lx, ly = pt
        for zone in self.renderer.probe_zones:
            rx, ry, rw, rh = zone[3]
            if rx <= lx <= rx + rw and ry <= ly <= ry + rh:
                return zone
        return None

    def _on_motion(self, _c: Any, x: float, y: float) -> None:
        kn = self._hit_test(x, y)
        self._set_hovered(kn)
        self._set_hovered_probe(None if kn else self._hit_test_probe(x, y))

    def _set_hovered(self, kn: str | None) -> None:
        if kn != self._hovered_key:
            self._hovered_key = kn
            if not self._knob_drag_active:
                self.area.set_cursor_from_name("grab" if kn == "_knob_vol" else None)
            self.ensure_anim_loop()

    def _on_knob_drag_begin(self, gesture: Gtk.GestureDrag, start_x: float, start_y: float) -> None:
        if self._hit_test(start_x, start_y) != "_knob_vol":
            gesture.set_state(Gtk.EventSequenceState.DENIED)
            return
        gesture.set_state(Gtk.EventSequenceState.CLAIMED)
        self._knob_drag_active = True
        self._knob_drag_last_xy = (0.0, 0.0)
        self.power_knob.begin_drag()
        self.area.set_cursor_from_name("grabbing")
        self.area.queue_draw()

    def _on_knob_drag_update(self, _gesture: Gtk.GestureDrag, off_x: float, off_y: float) -> None:
        if not self._knob_drag_active:
            return
        lx, ly = self._knob_drag_last_xy
        dx = off_x - lx
        dy = off_y - ly
        self._knob_drag_last_xy = (off_x, off_y)
        # Authentic Quansheng front-view physics: dragging RIGHT -> LEFT (dx < 0) rotates the
        # top knob clockwise (~3 stripes before snapping ON, then ~3/4 turn volume sweep).
        delta_cw = (-dx * 1.0) + (-dy * 0.65)
        ev = self.power_knob.drag_delta(delta_cw)
        self._apply_knob_event(ev)

    def _on_knob_drag_end(self, _gesture: Gtk.GestureDrag, _off_x: float, _off_y: float) -> None:
        if not self._knob_drag_active:
            return
        self._knob_drag_active = False
        self.power_knob.end_drag()
        self.area.set_cursor_from_name("grab" if self._hovered_key == "_knob_vol" else None)
        if self._knob_osd is not None and self._knob_osd.get_visible():
            self._show_knob_osd(self._knob_osd.get_text(), hold_ms=900)
        self.area.queue_draw()

    def _on_knob_scroll(self, _ctrl: Gtk.EventControllerScroll, _dx: float, dy: float) -> bool:
        if self._hovered_key != "_knob_vol" or abs(dy) < 1e-4:
            return False
        ev = self.power_knob.scroll_step(-dy)
        self._apply_knob_event(ev)
        return True

    def _apply_knob_event(self, ev: KnobEvent) -> None:
        if not (ev.clicked_on or ev.clicked_off or ev.volume_changed or ev.strained):
            return
        lk = self.runtime.link
        aud = self.runtime.audio
        if ev.clicked_on:
            aud.play_detent_click(on=True)
            aud.set_volume(self.power_knob.audio_gain)
            if lk.connected:
                lk.set_power_knob(True, self.power_knob.volume_pct)
            self._knob_last_sync = time.monotonic()
            self._show_knob_osd(f"Power On · {self.power_knob.volume_pct}%")
        elif ev.clicked_off:
            aud.play_detent_click(on=False)
            aud.set_volume(0.0)
            if lk.connected:
                lk.set_power_knob(False, 0)
            self._knob_last_sync = time.monotonic()
            self._show_knob_osd("Power Off")
        elif ev.volume_changed:
            aud.set_volume(self.power_knob.audio_gain)
            now = time.monotonic()
            if lk.connected and (now - self._knob_last_sync) >= 0.05:
                self._knob_last_sync = now
                lk.set_power_knob(self.power_knob.powered, self.power_knob.volume_pct)
            self._show_knob_osd(f"Volume {self.power_knob.volume_pct}%")
        elif ev.strained:
            if not self.power_knob.powered:
                self._show_knob_osd("Turn Left to Click On")
            else:
                self._show_knob_osd("Turn Right to Click Off")
        self.area.queue_draw()

    def _set_hovered_probe(self, probe: tuple[str, str, str, tuple[float, float, float, float]] | None) -> None:
        if probe != self._hovered_probe:
            self._hovered_probe = probe
            self.area.set_cursor_from_name("pointer" if (probe is not None and probe[0] == "_swd") else None)
            self.area.queue_draw()

    def _on_press(self, g: Any, n_press: int, x: float, y: float) -> None:
        kn = self._hit_test(x, y)
        if kn == "_knob_vol":
            g.set_state(Gtk.EventSequenceState.DENIED)
            return
        if kn == "_torch":
            self._run_quick("torch")
            return
        if kn:
            self._pointer_active_key = kn
            self.press_key(kn)
            return
        if n_press == 2 and self._is_in_lcd(x, y):
            self.set_zoom_lcd(not self._zoom_lcd)
            return
        probe = self._hit_test_probe(x, y)
        if probe is not None and probe[0] == "_swd" and self._on_open_hardware is not None:
            self._on_open_hardware()
            self._on_toast("Opened SWD Debug Probe")

    def _on_right_click(self, _g: Any, _n: int, x: float, y: float) -> None:
        kn = self._hit_test(x, y)
        if kn and kn not in ("_torch", "_knob_vol"):
            self.long_click_key(kn)
            return
        self._show_device_context_menu(x, y)

    def _copy_lcd_to_clipboard(self) -> None:
        fb, _pr, _led, _torch = self.current_display_state()
        w, h, rgba = render_lcd_to_rgba(fb, dataclasses.replace(self.runtime.lcd_st, ghosting=False), width=540, height=374)
        png = encode_png_rgba(w, h, rgba)
        disp = Gdk.Display.get_default()
        if disp is None:
            return
        tex = Gdk.Texture.new_from_bytes(GLib.Bytes.new(png))
        disp.get_clipboard().set_texture(tex)
        self._on_toast("Copied LCD image to clipboard")

    def _show_device_context_menu(self, x: float, y: float) -> None:
        """Native GNOME HIG nested context menu on handset body/LCD using stateful Gio actions."""
        ag = Gio.SimpleActionGroup()

        # Stateful boolean toggles -> GTK4 renders native checkmarks
        act_zoom = Gio.SimpleAction.new_stateful("zoom", None, GLib.Variant.new_boolean(self._zoom_lcd))

        def _on_zoom(action: Gio.SimpleAction, _param: Any) -> None:
            nxt = not self._zoom_lcd
            action.set_state(GLib.Variant.new_boolean(nxt))
            self.set_zoom_lcd(nxt)

        act_zoom.connect("activate", _on_zoom)
        ag.add_action(act_zoom)

        act_grid = Gio.SimpleAction.new_stateful("grid", None, GLib.Variant.new_boolean(self.runtime.lcd_st.pixel_grid))

        def _on_grid(action: Gio.SimpleAction, _param: Any) -> None:
            nxt = not self.runtime.lcd_st.pixel_grid
            action.set_state(GLib.Variant.new_boolean(nxt))
            self.runtime.set_lcd_setting("pixel_grid", nxt)

        act_grid.connect("activate", _on_grid)
        ag.add_action(act_grid)

        act_follow = Gio.SimpleAction.new_stateful(
            "follow-lcd", None, GLib.Variant.new_boolean(self.runtime.follow_device_display)
        )

        def _on_follow(action: Gio.SimpleAction, _param: Any) -> None:
            nxt = not self.runtime.follow_device_display
            action.set_state(GLib.Variant.new_boolean(nxt))
            self.runtime.set_follow_device_display(nxt)

        act_follow.connect("activate", _on_follow)
        ag.add_action(act_follow)

        act_copy = Gio.SimpleAction.new("copy-lcd", None)
        act_copy.connect("activate", lambda *_a: self._copy_lcd_to_clipboard())
        ag.add_action(act_copy)

        # Stateful string radio actions -> GTK4 renders native radio indicators
        cur_model = self.runtime.forced_model if self.runtime.forced_model is not None else "auto"
        act_model = Gio.SimpleAction.new_stateful("model", GLib.VariantType.new("s"), GLib.Variant.new_string(cur_model))

        def _on_model(action: Gio.SimpleAction, param: GLib.Variant) -> None:
            val = param.get_string()
            action.set_state(GLib.Variant.new_string(val))
            self.runtime.set_model(None if val == "auto" else val)

        act_model.connect("activate", _on_model)
        ag.add_action(act_model)

        cur_pal = self.runtime.lcd_st.palette if self.runtime.user_picked_palette else "auto"
        act_pal = Gio.SimpleAction.new_stateful("palette", GLib.VariantType.new("s"), GLib.Variant.new_string(cur_pal))

        def _on_pal(action: Gio.SimpleAction, param: GLib.Variant) -> None:
            val = param.get_string()
            action.set_state(GLib.Variant.new_string(val))
            self.runtime.set_palette(None if val == "auto" else val)

        act_pal.connect("activate", _on_pal)
        ag.add_action(act_pal)

        self.area.insert_action_group("stage", ag)

        def _radio_item(label: str, action: str, target: str) -> Gio.MenuItem:
            item = Gio.MenuItem.new(label, None)
            item.set_action_and_target_value(action, GLib.Variant.new_string(target))
            return item

        menu = Gio.Menu()

        sec_view = Gio.Menu()
        sec_view.append("Zoom Display", "stage.zoom")
        sec_view.append("Pixel Grid", "stage.grid")
        sec_view.append("Follow Radio Display", "stage.follow-lcd")
        menu.append_section(None, sec_view)

        sec_clip = Gio.Menu()
        sec_clip.append("Copy Display Image", "stage.copy-lcd")
        menu.append_section(None, sec_clip)

        # Compact cascading submenus per series (avoids tall 18-item scrolling tower)
        m_models = Gio.Menu()
        m_auto = Gio.Menu()
        m_auto.append_item(_radio_item("Auto-Detect", "stage.model", "auto"))
        m_models.append_section(None, m_auto)

        m_series = Gio.Menu()
        for title, keys in (
            ("UV-K1 Series", ("k1", "k1-polymer", "k1-orange", "k1-clear")),
            ("UV-K5 & UV-5R", ("k5v3", "k5-orange", "k5-black", "k5-99", "k5-99-red", "uv5r-plus")),
            ("UV-K10 Pro", ("k10-pro", "k10-pro-green", "k10-pro-orange", "k10-pro-clear")),
            ("Hardware Bench", ("k1-naked", "pcb-r51", "pcb-k1")),
        ):
            sub = Gio.Menu()
            for k in keys:
                if k in MODELS:
                    sub.append_item(_radio_item(MODELS[k].label, "stage.model", k))
            m_series.append_submenu(title, sub)
        m_models.append_section(None, m_series)

        m_pals = Gio.Menu()
        m_pal_auto = Gio.Menu()
        m_pal_auto.append_item(_radio_item("Model Default", "stage.palette", "auto"))
        m_pals.append_section(None, m_pal_auto)
        m_pal_list = Gio.Menu()
        for pname in LCD_PALETTES:
            m_pal_list.append_item(_radio_item(pname, "stage.palette", pname))
        m_pals.append_section(None, m_pal_list)

        sec_cfg = Gio.Menu()
        sec_cfg.append_submenu("Handset Model", m_models)
        sec_cfg.append_submenu("LCD Palette", m_pals)
        menu.append_section(None, sec_cfg)

        # Live Emulator Developer Submenu (only shown when connected to farad-emu)
        if self.runtime.link.emu_ctl_port:
            emu_st = self.runtime.link.emu_ctl("status", timeout=0.15) or {}
            halted = bool(emu_st.get("halted", False))

            def _add_emu(name: str, cb: Callable[[], None]) -> None:
                a = Gio.SimpleAction.new(name, None)
                a.connect("activate", lambda *_a: cb())
                ag.add_action(a)

            _add_emu("emu-fw", lambda: self.runtime.link.emu_switch_boot_mode("firmware"))
            _add_emu("emu-bl", lambda: self.runtime.link.emu_switch_boot_mode("bootloader"))
            _add_emu("emu-rec", lambda: self.runtime.link.emu_switch_boot_mode("recovery"))
            _add_emu("emu-step", lambda: self.runtime.link.emu_ctl("step", count=1))
            _add_emu("emu-reset", lambda: self.runtime.link.emu_ctl("reset", warm=False))

            act_halt = Gio.SimpleAction.new_stateful("emu-halt", None, GLib.Variant.new_boolean(halted))

            def _on_halt(action: Gio.SimpleAction, _p: Any) -> None:
                nxt = not halted
                action.set_state(GLib.Variant.new_boolean(nxt))
                self.runtime.link.emu_ctl("halt" if nxt else "resume")

            act_halt.connect("activate", _on_halt)
            ag.add_action(act_halt)

            m_emu = Gio.Menu()
            m_emu_boot = Gio.Menu()
            m_emu_boot.append("Boot Firmware", "stage.emu-fw")
            m_emu_boot.append("Enter Bootloader DFU", "stage.emu-bl")
            m_emu_boot.append("Boot Safe Recovery", "stage.emu-rec")
            m_emu.append_section(None, m_emu_boot)
            m_emu_dbg = Gio.Menu()
            m_emu_dbg.append("Halt CPU", "stage.emu-halt")
            m_emu_dbg.append("Single-Step CPU", "stage.emu-step")
            m_emu_dbg.append("Cold Reset", "stage.emu-reset")
            m_emu.append_section(None, m_emu_dbg)

            sec_emu = Gio.Menu()
            sec_emu.append_submenu("Emulator", m_emu)
            menu.append_section(None, sec_emu)

        if self._ctx_popover is not None:
            self._ctx_popover.unparent()
            self._ctx_popover = None
        pop = Gtk.PopoverMenu.new_from_model_full(menu, Gtk.PopoverMenuFlags.NESTED)
        pop.set_parent(self.area)
        pop.set_has_arrow(False)
        pop.set_halign(Gtk.Align.START)
        rect = Gdk.Rectangle()
        rect.x, rect.y, rect.width, rect.height = int(x), int(y), 1, 1
        pop.set_pointing_to(rect)

        def _on_closed(p: Gtk.PopoverMenu) -> None:
            if self._ctx_popover is p:
                self._ctx_popover = None
            GLib.idle_add(lambda: (p.unparent(), False)[1])

        pop.connect("closed", _on_closed)
        pop.popup()
        self._ctx_popover = pop

    def release_pointer_keys(self) -> None:
        kn = self._pointer_active_key
        if kn:
            self._pointer_active_key = None
            self.release_key(kn)

    def release_all_keys(self) -> None:
        self._pointer_active_key = None
        for kn in list(self.pressed_keys):
            self.release_key(kn)

    def press_key(self, kname: str) -> None:
        if kname in self.pressed_keys:
            return
        lk = self.runtime.link
        if kname == "ptt" and lk.connected:
            try:
                self.runtime.security.check_tx()
            except PermissionError as exc:
                self._on_toast(str(exc))
                return
        self.pressed_keys.add(kname)
        if self.on_rec_event:
            self.on_rec_event()
        self.ensure_anim_loop()
        if not lk.connected:
            return
        if lk.link_mode in ("stock_bl", "powered_off", "recovery", "booting") and lk.emu_ctl_port:
            lk.send_key(kname, "hold")
            return
        if lk.link_mode != "rigwire":
            return
        try:
            lk.send_key(kname, "press")
        except PermissionError as exc:
            self.pressed_keys.discard(kname)
            self._on_toast(str(exc))
            return
        if kname in self._hold_timers:
            GLib.source_remove(self._hold_timers.pop(kname))

        def _hold(k: str = kname) -> bool:
            self._hold_timers.pop(k, None)
            if k in self.pressed_keys and lk.connected:
                try:
                    lk.send_key(k, "hold")
                except PermissionError:
                    pass
            return False

        self._hold_timers[kname] = GLib.timeout_add(450, _hold)

    def release_key(self, kname: str) -> None:
        was = kname in self.pressed_keys
        self.pressed_keys.discard(kname)
        if kname in self._hold_timers:
            GLib.source_remove(self._hold_timers.pop(kname))
        if self.on_rec_event:
            self.on_rec_event()
        self.ensure_anim_loop()
        lk = self.runtime.link
        if was and lk.connected and (
            lk.link_mode == "rigwire" or (lk.link_mode in ("stock_bl", "powered_off", "recovery", "booting") and lk.emu_ctl_port)
        ):
            lk.send_key(kname, "release")

    def long_click_key(self, kname: str) -> None:
        lk = self.runtime.link
        if not lk.connected:
            return
        if lk.link_mode in ("stock_bl", "powered_off", "recovery", "booting") and lk.emu_ctl_port:
            lk.send_key(kname, "hold")
            return
        if lk.link_mode != "rigwire":
            return
        if kname == "ptt":
            try:
                self.runtime.security.check_tx()
            except PermissionError as exc:
                self._on_toast(str(exc))
                return
        self.pressed_keys.add(kname)
        self.long_pressing.add(kname)
        if self.on_rec_event:
            self.on_rec_event()
        self.ensure_anim_loop()
        lk.send_key(kname, "press")
        GLib.timeout_add(120, lambda: (lk.send_key(kname, "hold"), False)[1] if lk.connected else False)

        def _end() -> bool:
            self.long_pressing.discard(kname)
            self.pressed_keys.discard(kname)
            if self.on_rec_event:
                self.on_rec_event()
            self.ensure_anim_loop()
            if lk.connected:
                lk.send_key(kname, "release")
            return False

        GLib.timeout_add(260, _end)
