"""Radio Settings View: GNOME Settings-style editor for all 6 `/pref/*.cfg` domains over `DOMAIN_CONFIG`."""

from __future__ import annotations

import threading
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...device.radio_config import (
    CONFIG_DOMAINS,
    DomainSpec,
    FieldSpec,
    read_field_from_bytes,
    write_field_to_bytes,
)
from ..runtime import DockRuntime


class RadioSettingsView:
    """Native GNOME Settings-style editor for all 6 on-device `/pref/*.cfg` configuration domains."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_open_tab: Callable[[str], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_open_tab = on_open_tab

        self._raw_domains: dict[int, bytearray] = {}
        self._widgets: dict[tuple[int, str], tuple[FieldSpec, Any]] = {}
        self._updating = False
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())
        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_sensitivity(), main_thread=True)

    def _build(self) -> Gtk.Stack:
        self.stack = Gtk.Stack()

        offline = Adw.StatusPage(
            icon_name="preferences-system-symbolic",
            title="No Radio Connected",
            description="Connect a RigWire radio to read and edit on-device /pref/*.cfg settings.",
        )
        offline.add_css_class("compact")
        self.stack.add_named(offline, "offline")

        tb = Adw.ToolbarView()

        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        bar.add_css_class("toolbar")
        self._cat_lbl = Gtk.Label(label="Display", xalign=0, hexpand=True, margin_start=6)
        self._cat_lbl.add_css_class("heading")
        bar.append(self._cat_lbl)

        ref_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Reload Settings from Radio")
        ref_btn.add_css_class("flat")
        ref_btn.connect("clicked", lambda _b: self.reload_all())
        bar.append(ref_btn)

        top_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        top_wrap.append(bar)
        top_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        tb.add_top_bar(top_wrap)

        split = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, hexpand=True, vexpand=True)
        nav = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        nav.add_css_class("navigation-sidebar")
        nav.set_size_request(146, -1)

        self.pages_stack = Gtk.Stack(hexpand=True, vexpand=True, transition_type=Gtk.StackTransitionType.CROSSFADE, transition_duration=100)
        first_row: Gtk.ListBoxRow | None = None

        for dom in CONFIG_DOMAINS:
            page = Adw.PreferencesPage()
            grp = Adw.PreferencesGroup(title=dom.title, description=f"Live CRC32-protected {dom.path}")
            for f in dom.fields:
                row = self._make_field_row(dom, f)
                grp.add(row)
                self._widgets[(dom.index, f.key)] = (f, row)
            if dom.id == "system":
                rtc_row = Adw.ActionRow(title="Real-Time Clock", subtitle="Sync radio RTC to host UTC time")
                rtc_btn = Gtk.Button(label="Sync Clock", valign=Gtk.Align.CENTER)
                rtc_btn.connect("clicked", lambda _b: self._sync_clock())
                rtc_row.add_suffix(rtc_btn)
                grp.add(rtc_row)
            page.add(grp)
            self.pages_stack.add_named(page, dom.id)

            nrow = Gtk.ListBoxRow()
            nrow._dom_id = dom.id  # type: ignore[attr-defined]
            nrow._dom_title = dom.title  # type: ignore[attr-defined]
            nbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            nbox.append(Gtk.Image.new_from_icon_name(dom.icon))
            nbox.append(Gtk.Label(label=dom.title, xalign=0, ellipsize=3))
            nrow.set_child(nbox)
            nav.append(nrow)
            if first_row is None:
                first_row = nrow

        def _on_nav(_lb: Any, r: Any) -> None:
            if r is not None:
                self.pages_stack.set_visible_child_name(r._dom_id)
                self._cat_lbl.set_text(r._dom_title)

        nav.connect("row-selected", _on_nav)
        if first_row is not None:
            nav.select_row(first_row)

        split.append(nav)
        split.append(Gtk.Separator(orientation=Gtk.Orientation.VERTICAL))
        split.append(self.pages_stack)
        tb.set_content(split)
        self.stack.add_named(tb, "online")
        self.stack.set_visible_child_name("offline")
        return self.stack

    def _sync_clock(self) -> None:
        def _w() -> None:
            try:
                self.runtime.link.sync_clock()
                GLib.idle_add(self._on_toast, "Radio RTC synchronized to host clock")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Clock sync failed: {exc}")

        threading.Thread(target=_w, daemon=True, name="farad-dock-rtc").start()

    def _make_field_row(self, dom: DomainSpec, f: FieldSpec) -> Gtk.Widget:
        if f.kind == "switch":
            row = Adw.SwitchRow(title=f.title, subtitle=f.subtitle)
            row.connect("notify::active", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_active())))
            return row
        if f.kind == "choice":
            row = Adw.ComboRow(title=f.title, subtitle=f.subtitle, model=Gtk.StringList.new(list(f.choices)))
            row.connect("notify::selected", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_selected())))
            return row
        if f.kind in ("spin", "u32", "i16", "u16"):
            row = Adw.SpinRow.new_with_range(f.lo, f.hi, f.step)
            row.set_title(f.title)
            if f.subtitle:
                row.set_subtitle(f.subtitle)
            row.connect("notify::value", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_value())))
            return row
        row = Adw.EntryRow(title=f.title, show_apply_button=True)
        row.set_max_length(f.length)
        row.connect("apply", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        row.connect("entry-activated", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        return row

    def _on_mapped(self) -> None:
        if self._dirty:
            self.reload_all()

    def _on_link_change(self) -> None:
        self._dirty = True
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if online and self.widget.get_mapped():
            self.reload_all()

    def _sync_sensitivity(self) -> None:
        editable = not self.runtime.security.policy.read_only
        for _f, w in self._widgets.values():
            w.set_sensitive(editable)

    def reload_all(self) -> None:
        self._dirty = False
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if not online:
            return

        def _worker() -> None:
            loaded: dict[int, bytearray] = {}
            for dom in CONFIG_DOMAINS:
                try:
                    loaded[dom.index] = bytearray(lk.get_config_domain(dom.index))
                except Exception:
                    pass
            GLib.idle_add(self._apply_loaded, loaded)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-read").start()

    def _apply_loaded(self, loaded: dict[int, bytearray]) -> bool:
        self._raw_domains = loaded
        self._updating = True
        try:
            for dom in CONFIG_DOMAINS:
                raw = loaded.get(dom.index)
                if not raw:
                    continue
                for f in dom.fields:
                    val = read_field_from_bytes(raw, f)
                    _fs, w = self._widgets[(dom.index, f.key)]
                    if f.kind == "switch":
                        w.set_active(bool(val))
                    elif f.kind == "choice":
                        w.set_selected(max(0, min(len(f.choices) - 1, int(val))))
                    elif f.kind in ("spin", "u32", "i16", "u16"):
                        w.set_value(max(f.lo, min(f.hi, int(val))))
                    elif f.kind == "str":
                        w.set_text(str(val))
        finally:
            self._updating = False
        self._sync_sensitivity()
        return False

    def _on_field_edited(self, dom: DomainSpec, f: FieldSpec, value: Any) -> None:
        if self._updating:
            return
        raw = self._raw_domains.get(dom.index)
        if raw is None:
            return
        if self.runtime.security.policy.read_only:
            self._on_toast("Safe Mode / Read-Only blocks editing radio settings")
            return
        write_field_to_bytes(raw, f, value)
        payload = bytes(raw)

        def _worker() -> None:
            try:
                self.runtime.link.set_config_domain(dom.index, payload)
                GLib.idle_add(self._on_toast, f"Updated {dom.title}: {f.title}")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Save {dom.path} failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-write").start()
