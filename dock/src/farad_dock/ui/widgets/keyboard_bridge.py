"""Dedicated KeyboardBridge controller: PC keyboard -> radio keypad, Live Typing & Type Text dialog."""

from __future__ import annotations

from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, GLib, Gtk  # noqa: E402

from ...device.keys import DOCK_ACTIONS, binding_index, resolve_binding
from ...device.t9 import T9Planner, T9_GAP_MS, T9_MAX_LEN
from ..runtime import DockRuntime
from .handset_stage import HandsetStage


class KeyboardBridge:
    """Clean standalone controller bridging the PC keyboard & T9 planner to the radio."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        stage: HandsetStage,
        *,
        on_toast: Callable[[str], None],
        on_state_change: Callable[[], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self.stage = stage
        self._on_toast = on_toast
        self._on_state_change = on_state_change

        self.enabled: bool = bool(runtime.config.get("ui.keyboard_bridge", True))
        self.live_typing: bool = False
        self._planner = T9Planner()
        self._key_index = binding_index()
        self._type_queue: list[tuple[str, str, int]] = []
        self._type_timer: int | None = None
        self._type_total = 0
        self._type_progress: Any = None
        self._scroll_accum: float = 0.0

        # Native GTK Input Method context for dead keys (é, ü, ñ), Compose & CJK/Cyrillic IME
        self._im = Gtk.IMMulticontext()
        self._im.connect("commit", self._on_im_commit)
        self._im_committed = False

        kc = Gtk.EventControllerKey(propagation_phase=Gtk.PropagationPhase.CAPTURE)
        kc.set_im_context(self._im)
        kc.connect("key-pressed", self._on_key_pressed)
        kc.connect("key-released", self._on_key_released)
        win.add_controller(kc)

        sc = Gtk.EventControllerScroll(
            flags=Gtk.EventControllerScrollFlags.VERTICAL,
            propagation_phase=Gtk.PropagationPhase.CAPTURE,
        )
        sc.connect("scroll", self._on_scroll)
        sc.connect("scroll-end", lambda _c: setattr(self, "_scroll_accum", 0.0))
        stage.add_controller(sc)

        win.connect("notify::is-active", lambda w, _p: None if w.is_active() else self.on_focus_lost())
        self.stage.update_keyboard_chip(enabled=self.enabled, live_typing=self.live_typing)

    def _on_scroll(self, c: Any, _dx: float, dy: float) -> bool:
        if dy == 0.0 or self.win.get_visible_dialog() is not None:
            return False
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return False
        unit = c.get_unit()
        if unit == Gdk.ScrollUnit.WHEEL or abs(dy) >= 0.99:
            steps = int(round(dy)) if abs(dy) >= 0.99 else (1 if dy > 0 else -1)
            self._scroll_accum = 0.0
            lk.send_encoder(max(-8, min(8, steps)))
            return True
        self._scroll_accum += float(dy)
        if abs(self._scroll_accum) >= 0.6:
            step = 1 if self._scroll_accum > 0 else -1
            self._scroll_accum = 0.0
            lk.send_encoder(step)
        return True

    def _text_focused(self) -> bool:
        foc = self.win.get_focus()
        if foc is None:
            return False
        if isinstance(foc, (Gtk.Text, Gtk.Entry, Gtk.SearchEntry, Gtk.TextView)):
            return True
        # Never intercept keystrokes inside an embedded VTE terminal!
        return type(foc).__name__ == "Terminal"

    def _passthrough(self, state: Any) -> bool:
        chord = Gdk.ModifierType.CONTROL_MASK | Gdk.ModifierType.ALT_MASK | Gdk.ModifierType.SUPER_MASK
        return bool(state & chord) or self._text_focused() or self.win.get_visible_dialog() is not None

    def _key_names(self, keyval: int, keycode: int) -> tuple[str, str | None]:
        name = Gdk.keyval_name(keyval) or ""
        base: str | None = None
        ok, base_kv, _grp, _lvl, _cons = self.win.get_display().translate_key(keycode, 0, 0)
        if ok:
            base = Gdk.keyval_name(base_kv)
        if base is None:
            base = Gdk.keyval_name(Gdk.keyval_to_lower(keyval))
        return name, base

    def _set_alt_hints(self, on: bool) -> None:
        if on != self.stage.alt_hints:
            self.stage.alt_hints = on
            self.stage.area.queue_draw()

    def _on_im_commit(self, _im: Any, text: str) -> None:
        """Receive composed Unicode text (dead keys, accents, CJK/IME) from Gtk.IMMulticontext."""
        if not text:
            return
        lk = self.runtime.link
        if not (self.enabled and lk.connected and lk.link_mode == "rigwire"):
            return
        if self._text_focused() or self.win.get_visible_dialog() is not None:
            return
        self._im_committed = True
        lk.send_text(text)

    def paste_clipboard_to_radio(self) -> None:
        """Read UTF-8 text from the OS clipboard and inject it directly over RigWire."""
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire"):
            self._on_toast("Connect a RigWire radio first")
            return
        clip = self.win.get_clipboard()

        def _done(_cb: Any, res: Any) -> None:
            try:
                text = clip.read_text_finish(res)
            except Exception:
                text = None
            if not text:
                self._on_toast("Clipboard is empty")
                return
            cleaned = text.replace("\r\n", "\n").replace("\r", "\n")[:120]
            lk.send_text(cleaned)
            preview = cleaned.replace("\n", "↵")
            if len(preview) > 28:
                preview = preview[:27] + "…"
            self._on_toast(f"Pasted “{preview}”")

        clip.read_text_async(None, _done)

    def _on_key_pressed(self, _c: Any, keyval: int, keycode: int, state: Any) -> bool:
        if keyval in (Gdk.KEY_Alt_L, Gdk.KEY_Alt_R) and not self._text_focused():
            self._set_alt_hints(True)
            return False
        # Ctrl+V pastes clipboard UTF-8 text straight to the radio when not in a local text entry
        if (
            self.enabled
            and bool(state & Gdk.ModifierType.CONTROL_MASK)
            and keyval in (Gdk.KEY_v, Gdk.KEY_V)
            and not self._text_focused()
            and self.win.get_visible_dialog() is None
            and self.runtime.link.connected
            and self.runtime.link.link_mode == "rigwire"
        ):
            self.paste_clipboard_to_radio()
            return True
        if not self.enabled or self._passthrough(state):
            return False
        if self.live_typing:
            return self._on_live_typing_key(keyval, state)
        name, base = self._key_names(keyval, keycode)
        shift = bool(state & Gdk.ModifierType.SHIFT_MASK)

        action, long_press = resolve_binding(self._key_index, name, base, shift)
        if action is not None:
            if action in DOCK_ACTIONS:
                self.stage._run_quick(action)
            elif action in self.stage.pressed_keys:
                pass
            elif long_press:
                self.stage.long_click_key(action)
            else:
                self.stage.press_key(action)
            return True

        # Unified direct Unicode & control-key input via FACET_INPUT_TEXT
        lk = self.runtime.link
        if lk.connected and lk.link_mode == "rigwire":
            if keyval == Gdk.KEY_BackSpace:
                lk.send_text("\x08")
                return True
            if keyval in (Gdk.KEY_Delete, Gdk.KEY_KP_Delete):
                lk.send_text("\x7f")
                return True
            if keyval == Gdk.KEY_Tab:
                lk.send_text("\t")
                return True
            if self._im_committed:
                self._im_committed = False
                return True
            cp = Gdk.keyval_to_unicode(keyval) or 0
            if cp >= 0x20:
                lk.send_text(chr(cp))
                return True
        return False

    def _on_key_released(self, _c: Any, keyval: int, keycode: int, state: Any) -> None:
        if keyval in (Gdk.KEY_Alt_L, Gdk.KEY_Alt_R):
            self._set_alt_hints(False)
            return
        if self.live_typing:
            return
        name, base = self._key_names(keyval, keycode)
        action, _lp = resolve_binding(self._key_index, name, base, bool(state & Gdk.ModifierType.SHIFT_MASK))
        for cand in (action, self._key_index.get(base or "")):
            if cand and cand in self.stage.pressed_keys and cand not in self.stage.long_pressing:
                self.stage.release_key(cand)

    def _on_live_typing_key(self, keyval: int, state: Any = 0) -> bool:
        lk = self.runtime.link
        if keyval == Gdk.KEY_Escape:
            self.set_live_typing(False)
            return True
        if not lk.connected or lk.link_mode != "rigwire":
            self._on_toast("Connect a RigWire radio first")
            return True
        if keyval == Gdk.KEY_BackSpace:
            lk.send_text("\x08")
            return True
        if keyval in (Gdk.KEY_Delete, Gdk.KEY_KP_Delete):
            lk.send_text("\x7f")
            return True
        if keyval == Gdk.KEY_Tab:
            lk.send_text("\t")
            return True
        if keyval in (Gdk.KEY_Return, Gdk.KEY_KP_Enter):
            # Shift+Enter inserts a literal newline in multiline fields; Enter confirms
            lk.send_text("\n" if (state & Gdk.ModifierType.SHIFT_MASK) else "\r")
            return True
        if self._im_committed:
            self._im_committed = False
            return True
        cp = Gdk.keyval_to_unicode(keyval) or 0
        if cp < 0x20:
            return False
        lk.send_text(chr(cp))
        return True

    def _enqueue_taps(self, seq: list[tuple[str, str, int]]) -> None:
        if not seq:
            return
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._on_toast("Connect a RigWire radio first")
            return
        self._type_queue.extend(seq)
        self._type_total += len(seq)
        if self._type_timer is None:
            self._type_timer = GLib.timeout_add(1, self._type_step)

    def _type_step(self) -> bool:
        self._type_timer = None
        lk = self.runtime.link
        if not self._type_queue or not lk.connected:
            self._type_queue.clear()
            self._type_total = 0
            self._update_type_progress()
            return False
        key, state, delay = self._type_queue.pop(0)
        lk.send_key(key, state)
        if state == "press":
            self.stage.pressed_keys.add(key)
        else:
            self.stage.pressed_keys.discard(key)
        self.stage.ensure_anim_loop()
        if self.stage.on_rec_event:
            self.stage.on_rec_event()
        self._update_type_progress()
        self._type_timer = GLib.timeout_add(max(1, delay), self._type_step)
        return False

    def _update_type_progress(self) -> None:
        bar = self._type_progress
        if bar is None:
            return
        done = self._type_total - len(self._type_queue)
        frac = (done / self._type_total) if self._type_total else 1.0
        bar.set_fraction(frac)
        bar.set_text(f"{int(frac * 100)} %")

    def cancel_typing(self) -> None:
        if self._type_timer is not None:
            GLib.source_remove(self._type_timer)
            self._type_timer = None
        self._type_queue.clear()
        self._type_total = 0
        lk = self.runtime.link
        for k in list(self.stage.pressed_keys):
            self.stage.pressed_keys.discard(k)
            if lk.connected and lk.link_mode == "rigwire":
                lk.send_key(k, "release")
        self.stage.ensure_anim_loop()

    def on_focus_lost(self) -> None:
        self._set_alt_hints(False)
        if not self._type_queue:
            self.stage.release_all_keys()

    def set_enabled(self, on: bool) -> None:
        if on == self.enabled:
            return
        self.enabled = on
        self.runtime.config.set("ui.keyboard_bridge", on)
        if not on and self.live_typing:
            self.set_live_typing(False)
        self.stage.release_all_keys()
        self._emit_state()

    def set_live_typing(self, on: bool) -> None:
        if on == self.live_typing:
            return
        lk = self.runtime.link
        if on and not (lk.connected and lk.link_mode == "rigwire"):
            self._on_toast("Connect a RigWire radio to type on it")
            self._emit_state()
            return
        self.live_typing = on
        self._planner.reset()
        if on:
            if not self.enabled:
                self.enabled = True
            self.stage.release_all_keys()
            self.stage.area.grab_focus()
            self._on_toast("Live typing active · Esc to stop")
        self._emit_state()

    def toggle_chip(self) -> None:
        if self.live_typing:
            self.set_live_typing(False)
        else:
            self.set_enabled(not self.enabled)

    def _emit_state(self) -> None:
        self.stage.update_keyboard_chip(enabled=self.enabled, live_typing=self.live_typing)
        self.runtime.events.emit("keyboard.changed", {"enabled": self.enabled, "live_typing": self.live_typing}, source="keyboard")
        if self._on_state_change:
            self._on_state_change()

    def show_type_dialog(self) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire"):
            self._on_toast("Connect a RigWire radio to type on it")
            return
        max_bytes = 120
        dlg = Adw.Dialog(title="Type on Radio (Unicode)", content_width=460)
        tb = Adw.ToolbarView()
        tb.add_top_bar(Adw.HeaderBar())
        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, margin_top=6, margin_bottom=18, margin_start=18, margin_end=18)
        hint = Gtk.Label(
            label="Open a text field on the radio, then send UTF-8 text (Latin, Cyrillic, Greek, CJK & symbols) directly over RigWire.",
            wrap=True,
            xalign=0,
        )
        hint.add_css_class("dim-label")
        body.append(hint)

        lst = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        lst.add_css_class("boxed-list")
        entry = Adw.EntryRow(title="UTF-8 Text")
        entry.set_max_length(max_bytes)
        lst.append(entry)
        confirm = Adw.SwitchRow(title="Submit on Send", subtitle="Confirm the field immediately (Enter) after sending text", active=True)
        lst.append(confirm)
        body.append(lst)

        info = Gtk.Label(xalign=0, wrap=True)
        info.add_css_class("caption")
        info.add_css_class("dim-label")
        info.add_css_class("numeric")
        body.append(info)

        send = Gtk.Button(label="Send to Radio", sensitive=False, halign=Gtk.Align.CENTER)
        send.add_css_class("suggested-action")
        send.add_css_class("pill")
        body.append(send)

        tb.set_content(body)
        dlg.set_child(tb)

        def _preview(*_a: Any) -> None:
            text = entry.get_text()
            n_bytes = len(text.encode("utf-8"))
            too_long = n_bytes > max_bytes
            info.set_text(
                f"{len(text)} chars · {n_bytes} / {max_bytes} UTF-8 bytes"
                + (" (exceeds field limit)" if too_long else " · direct RigWire UTF-8")
                if text
                else f"Up to {max_bytes} UTF-8 bytes · Ctrl+V also pastes straight to radio"
            )
            send.set_sensitive(bool(text) and not too_long)

        def _send(*_a: Any) -> None:
            text = entry.get_text()
            if not text or len(text.encode("utf-8")) > max_bytes:
                return
            self.stage.release_all_keys()
            payload = text + ("\r" if confirm.get_active() else "")
            lk.send_text(payload)
            self._on_toast(f"Sent “{text}”")
            dlg.close()

        entry.connect("changed", _preview)
        entry.connect("entry-activated", _send)
        send.connect("clicked", _send)
        _preview()
        dlg.present(self.win)
        entry.grab_focus()
