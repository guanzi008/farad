"""Scripts Studio View: GNOME Builder-style GtkSourceView 5 Lua/Code Editor for `/user/scripts/`."""

from __future__ import annotations

import threading
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ..runtime import DockRuntime
from ..widgets.code_editor import CodeEditor, detect_source_language, lint_lua_source
from ..widgets.util import fmt_size

REMOTE_SCRIPTS_DIR = "/user/scripts"

SCRIPT_TEMPLATES: tuple[tuple[str, str, str], ...] = (
    (
        "smeter.lua",
        "Live S-Meter",
        "-- Live RSSI S-Meter bar for Farad scripts.pkg\n"
        "ui.title(\"S-Meter\")\n"
        "while key() == 0 do\n"
        "  local rssi = rf.rssi()\n"
        "  local pct = math.clamp(rssi + 130, 0, 99)\n"
        "  gfx.clear()\n"
        "  gfx.text(4, 16, \"RSSI dBm:\")\n"
        "  gfx.text(72, 16, rssi)\n"
        "  gfx.bar(4, 34, 120, 10, pct)\n"
        "  sys.wait(60)\n"
        "end\n",
    ),
    (
        "sweep.lua",
        "Band Sweep",
        "-- 8-bin RF spectrum sweep\n"
        "ui.title(\"Sweep\")\n"
        "local base = rf.freq()\n"
        "while key() == 0 do\n"
        "  rf.sweep(base - 100000, 25000, 8)\n"
        "  gfx.clear()\n"
        "  for i = 0, 7 do\n"
        "    local h = math.clamp(rf.bin(i) + 130, 2, 40)\n"
        "    gfx.fill(4 + i * 15, 56 - h, 11, h, 1)\n"
        "  end\n"
        "  sys.wait(100)\n"
        "end\n",
    ),
    (
        "beacon.lua",
        "Tone Beacon",
        "-- Simple CW / Tone Beacon loop\n"
        "ui.title(\"Beacon\")\n"
        "for i = 1, 3 do\n"
        "  sys.tone(880, 120)\n"
        "  sys.wait(80)\n"
        "end\n"
        "ui.toast(\"Beacon done\", 900)\n",
    ),
    (
        "dtmf.lua",
        "DTMF Sequence",
        "-- Send a short DTMF test sequence\n"
        "ui.title(\"DTMF\")\n"
        "for d = 1, 4 do\n"
        "  rf.dtmf(d, 90)\n"
        "  sys.wait(60)\n"
        "end\n"
        "print(\"DTMF sent\")\n",
    ),
)

# Categorized Farad Lua API snippets for the Insert popover (replaces noisy pill bars)
API_SNIPPET_GROUPS: tuple[tuple[str, tuple[tuple[str, str], ...]], ...] = (
    (
        "Radio",
        (
            ("rf.freq() — Current RX frequency", "rf.freq()"),
            ("rf.rssi() — Signal strength (dBm)", "rf.rssi()"),
            ("rf.tune(hz) — Set frequency", "rf.tune(\x01)"),
            ("rf.sweep(base, step, bins)", "rf.sweep(\x01, 25000, 8)"),
            ("rf.dtmf(digit, ms)", "rf.dtmf(\x01, 80)"),
        ),
    ),
    (
        "Graphics & UI",
        (
            ("gfx.clear() — Clear framebuffer", "gfx.clear()\n"),
            ("gfx.text(x, y, text)", "gfx.text(4, 18, \"\x01\")"),
            ("gfx.bar(x, y, w, h, pct)", "gfx.bar(4, 36, 120, 9, \x01)"),
            ("ui.title(text)", "ui.title(\"\x01\")"),
            ("ui.toast(text, ms)", "ui.toast(\"\x01\", 800)"),
        ),
    ),
    (
        "System & Files",
        (
            ("sys.wait(ms) — Sleep", "sys.wait(\x01)"),
            ("sys.tone(hz, ms) — Beep", "sys.tone(880, \x01)"),
            ("key() / waitkey()", "key()"),
            ("fs.read(name)", "fs.read(\"\x01\")"),
            ("fs.write(name, val)", "fs.write(\"\x01\", 0)"),
        ),
    ),
)


class ScriptsView:
    """Clean GNOME Text Editor / Builder-style Code Editor & Scripts Studio for Farad."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_confirm: Callable[[str, str, str, Callable[[], None]], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_confirm = on_confirm

        self._remote_scripts: list[dict[str, Any]] = []
        self._active_target: str | None = None
        self._active_local: Path | None = None
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())

        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._update_header(), main_thread=True)
        self._load_template(SCRIPT_TEMPLATES[0])

    def _build(self) -> Adw.ToolbarView:
        view = Adw.ToolbarView()

        # === CLEAN TOP TOOLBAR ===
        top_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        bar.add_css_class("toolbar")

        self.side_toggle = Gtk.ToggleButton(icon_name="sidebar-show-symbolic", active=True, tooltip_text="Toggle Script Explorer")
        self.side_toggle.add_css_class("flat")
        bar.append(self.side_toggle)

        new_btn = Gtk.Button(icon_name="document-new-symbolic", tooltip_text="New Lua Script")
        new_btn.add_css_class("flat")
        new_btn.connect("clicked", lambda _b: self._prompt_new_script())
        bar.append(new_btn)

        open_btn = Gtk.Button(icon_name="document-open-symbolic", tooltip_text="Open Local File…")
        open_btn.add_css_class("flat")
        open_btn.connect("clicked", lambda _b: self._open_local_dialog())
        bar.append(open_btn)

        self.file_lbl = Gtk.Label(label="smeter.lua", xalign=0, ellipsize=3, hexpand=True, margin_start=6)
        self.file_lbl.add_css_class("heading")
        bar.append(self.file_lbl)

        # Clean HIG Insert Snippet popover (zero pill bar clutter)
        insert_btn = Gtk.MenuButton(icon_name="list-add-symbolic", tooltip_text="Insert Farad Lua API Snippet")
        insert_btn.add_css_class("flat")
        insert_btn.set_popover(self._build_snippet_popover())
        bar.append(insert_btn)

        check_btn = Gtk.Button(icon_name="object-select-symbolic", tooltip_text="Check Lua Syntax")
        check_btn.add_css_class("flat")
        check_btn.connect("clicked", lambda _b: self._check_syntax(toast_ok=True))
        bar.append(check_btn)

        self.search_toggle = Gtk.ToggleButton(icon_name="system-search-symbolic", tooltip_text="Find (Ctrl+F)")
        self.search_toggle.add_css_class("flat")
        bar.append(self.search_toggle)

        self.del_btn = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Delete Script from Radio")
        self.del_btn.add_css_class("flat")
        self.del_btn.connect("clicked", lambda _b: self._confirm_delete_remote())
        bar.append(self.del_btn)

        self.save_btn = Gtk.Button(label="Save & Push")
        self.save_btn.add_css_class("suggested-action")
        self.save_btn.set_tooltip_text("Save & push to radio / local file (Ctrl+S)")
        self.save_btn.connect("clicked", lambda _b: self.save_current())
        bar.append(self.save_btn)

        top_wrap.append(bar)

        self.lint_banner = Adw.Banner(revealed=False, button_label="Dismiss")
        self.lint_banner.connect("button-clicked", lambda _b: self.lint_banner.set_revealed(False))
        top_wrap.append(self.lint_banner)

        top_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        view.add_top_bar(top_wrap)

        # === RESIZABLE PANED: COLLAPSIBLE SIDEBAR + CODE EDITOR ===
        paned = Gtk.Paned(orientation=Gtk.Orientation.HORIZONTAL, hexpand=True, vexpand=True, position=196, shrink_start_child=False, shrink_end_child=False)

        side_scroll = Gtk.ScrolledWindow(vexpand=True)
        side_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        side_scroll.set_size_request(160, -1)
        side_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, margin_top=6, margin_bottom=6)

        hdr_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, margin_start=12, margin_end=6, margin_top=2)
        hdr_r = Gtk.Label(label="ON RADIO", xalign=0, hexpand=True)
        hdr_r.add_css_class("caption-heading")
        hdr_r.add_css_class("dim-label")
        ref_b = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Refresh /user/scripts")
        ref_b.add_css_class("flat")
        ref_b.connect("clicked", lambda _b: self.refresh_remote_list())
        hdr_row.append(hdr_r)
        hdr_row.append(ref_b)
        side_box.append(hdr_row)

        self.remote_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        self.remote_list.add_css_class("navigation-sidebar")
        self.remote_list.connect("row-activated", self._on_remote_row)
        side_box.append(self.remote_list)

        hdr_t = Gtk.Label(label="TEMPLATES", xalign=0, margin_start=12, margin_top=10)
        hdr_t.add_css_class("caption-heading")
        hdr_t.add_css_class("dim-label")
        side_box.append(hdr_t)

        self.tpl_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.tpl_list.add_css_class("navigation-sidebar")
        for tpl in SCRIPT_TEMPLATES:
            row = Gtk.ListBoxRow()
            row._tpl = tpl  # type: ignore[attr-defined]
            rbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            rbox.append(Gtk.Image.new_from_icon_name("text-x-script-symbolic"))
            rbox.append(Gtk.Label(label=tpl[1], xalign=0, ellipsize=3))
            row.set_child(rbox)
            self.tpl_list.append(row)
        self.tpl_list.connect("row-activated", lambda _lb, r: self._load_template(r._tpl))
        side_box.append(self.tpl_list)

        side_scroll.set_child(side_box)
        self.side_toggle.bind_property("active", side_scroll, "visible", 2)

        self.editor = CodeEditor(
            language="lua",
            on_changed=self._on_editor_changed,
            on_save=self.save_current,
        )
        self.search_toggle.bind_property("active", self.editor.search_bar, "search-mode-enabled", 2)

        paned.set_start_child(side_scroll)
        paned.set_end_child(self.editor)
        view.set_content(paned)
        return view

    def _build_snippet_popover(self) -> Gtk.Popover:
        pop = Gtk.Popover()
        box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, margin_top=6, margin_bottom=6, margin_start=6, margin_end=6)
        for idx, (cat, items) in enumerate(API_SNIPPET_GROUPS):
            lbl = Gtk.Label(label=cat, xalign=0, margin_start=8, margin_top=(6 if idx > 0 else 2), margin_bottom=2)
            lbl.add_css_class("caption-heading")
            lbl.add_css_class("dim-label")
            box.append(lbl)
            lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            lb.add_css_class("navigation-sidebar")
            for title, snip in items:
                r = Gtk.ListBoxRow(child=Gtk.Label(label=title, xalign=0, margin_start=6, margin_end=8, margin_top=3, margin_bottom=3))
                r._snippet = snip  # type: ignore[attr-defined]
                lb.append(r)
            lb.connect("row-activated", lambda _lb, row: (pop.popdown(), self.editor.insert_snippet(row._snippet)))
            box.append(lb)
        sc = Gtk.ScrolledWindow(propagate_natural_height=True, max_content_height=380)
        sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        sc.set_child(box)
        pop.set_child(sc)
        return pop

    def _on_mapped(self) -> None:
        if self._dirty:
            self.refresh_remote_list()

    def _on_link_change(self) -> None:
        self._dirty = True
        self._update_header()
        if self.widget.get_mapped():
            self.refresh_remote_list()
        else:
            self._rebuild_remote_list()

    def _on_editor_changed(self) -> None:
        self.lint_banner.set_revealed(False)
        self._update_header()

    def _update_header(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        writable = online and not self.runtime.security.policy.read_only
        if self._active_local is not None:
            name = f"{self._active_local.name}"
            self.save_btn.set_label("Save File")
            self.save_btn.set_sensitive(True)
            self.del_btn.set_visible(False)
        else:
            name = self._active_target or f"{REMOTE_SCRIPTS_DIR}/script0.lua"
            self.save_btn.set_label("Save & Push")
            self.save_btn.set_sensitive(writable)
            exists_remote = any(f"{REMOTE_SCRIPTS_DIR}/{e.get('name')}" == name for e in self._remote_scripts)
            self.del_btn.set_visible(exists_remote and writable)
        if self.editor.modified:
            name = f"• {name}"
        self.file_lbl.set_text(name)

    def _check_syntax(self, *, toast_ok: bool = False) -> bool:
        if self.editor._lang_id != "lua":
            self.lint_banner.set_revealed(False)
            if toast_ok:
                self._on_toast("Syntax check applies to Lua files")
            return True
        errs = lint_lua_source(self.editor.get_text())
        if errs:
            self.lint_banner.set_title(errs[0] + (f" (+{len(errs) - 1} more)" if len(errs) > 1 else ""))
            self.lint_banner.set_revealed(True)
            return False
        self.lint_banner.set_revealed(False)
        if toast_ok:
            self._on_toast("Lua syntax OK")
        return True

    def _load_template(self, tpl: tuple[str, str, str]) -> None:
        fname, _title, code = tpl
        self._active_local = None
        self._active_target = f"{REMOTE_SCRIPTS_DIR}/{fname}"
        self.editor.set_language("lua")
        self.editor.set_text(code, mark_clean=False)
        self.lint_banner.set_revealed(False)
        self._update_header()

    def open_local_file(self, path: Path) -> None:
        try:
            text = path.read_text(encoding="utf-8")
        except Exception as exc:
            self._on_toast(f"Could not open {path.name}: {exc}")
            return
        self._active_local = path
        self._active_target = None
        self.editor.set_language_for_filename(path.name)
        self.editor.set_text(text, mark_clean=True)
        self.lint_banner.set_revealed(False)
        self._update_header()

    def open_remote_file(self, remote_path: str) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            self._on_toast("Connect a RigWire radio first")
            return
        be = lk.fs_backend
        self._on_toast(f"Opening {remote_path}…")

        def _worker() -> None:
            try:
                raw = be.read(remote_path)
                text = raw.decode("utf-8", errors="replace")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Read {remote_path} failed: {exc}")
                return

            def _apply() -> bool:
                self._active_local = None
                self._active_target = remote_path
                self.editor.set_language_for_filename(remote_path)
                self.editor.set_text(text, mark_clean=True)
                self.lint_banner.set_revealed(False)
                self._update_header()
                return False

            GLib.idle_add(_apply)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-script-read").start()

    def refresh_remote_list(self) -> None:
        self._dirty = False
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire" and lk.fs_backend is not None):
            self._remote_scripts = []
            self._rebuild_remote_list()
            self._update_header()
            return
        be = lk.fs_backend

        def _worker() -> None:
            items: list[dict[str, Any]] = []
            try:
                for e in be.ls(REMOTE_SCRIPTS_DIR):
                    if not e.get("is_dir"):
                        items.append(e)
            except Exception:
                pass
            GLib.idle_add(self._set_remote_scripts, items)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-script-ls").start()

    def _set_remote_scripts(self, items: list[dict[str, Any]]) -> bool:
        self._remote_scripts = sorted(items, key=lambda x: str(x.get("name", "")).lower())
        self._rebuild_remote_list()
        self._update_header()
        return False

    def _rebuild_remote_list(self) -> None:
        c = self.remote_list.get_first_child()
        while c is not None:
            n = c.get_next_sibling()
            self.remote_list.remove(c)
            c = n
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire"):
            row = Gtk.ListBoxRow(selectable=False, activatable=False)
            lbl = Gtk.Label(label="Connect radio to browse", xalign=0, wrap=True, margin_start=6, margin_end=6, margin_top=4, margin_bottom=4)
            lbl.add_css_class("caption")
            lbl.add_css_class("dim-label")
            row.set_child(lbl)
            self.remote_list.append(row)
            return
        if not self._remote_scripts:
            row = Gtk.ListBoxRow(selectable=False, activatable=False)
            lbl = Gtk.Label(label="No scripts on radio", xalign=0, margin_start=6, margin_top=4, margin_bottom=4)
            lbl.add_css_class("caption")
            lbl.add_css_class("dim-label")
            row.set_child(lbl)
            self.remote_list.append(row)
            return
        for item in self._remote_scripts:
            name = str(item.get("name", ""))
            sz = int(item.get("size", 0))
            rpath = f"{REMOTE_SCRIPTS_DIR}/{name}"
            row = Gtk.ListBoxRow()
            row._remote_path = rpath  # type: ignore[attr-defined]
            rbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
            rbox.append(Gtk.Image.new_from_icon_name("text-x-script-symbolic"))
            rbox.append(Gtk.Label(label=name, xalign=0, ellipsize=3, hexpand=True))
            sz_l = Gtk.Label(label=fmt_size(sz), xalign=1)
            sz_l.add_css_class("file-size")
            rbox.append(sz_l)
            row.set_child(rbox)
            self.remote_list.append(row)

    def _on_remote_row(self, _lb: Any, row: Any) -> None:
        rpath = getattr(row, "_remote_path", None)
        if rpath:
            self.open_remote_file(rpath)

    def _confirm_delete_remote(self) -> None:
        target = self._active_target
        if not target:
            return
        self._on_confirm(
            f"Delete {Path(target).name}?",
            f"{target} will be permanently removed from the radio.",
            "Delete",
            lambda: self._delete_remote(target),
        )

    def _delete_remote(self, remote_path: str) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return
        be = lk.fs_backend

        def _worker() -> None:
            try:
                be.rm(remote_path)
                GLib.idle_add(self._on_toast, f"Deleted {remote_path}")
                GLib.idle_add(self.refresh_remote_list)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Delete failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-script-rm").start()

    def save_current(self) -> None:
        text = self.editor.get_text()
        if self._active_local is not None:
            try:
                self._active_local.write_text(text, encoding="utf-8")
                self.editor.mark_saved()
                self._update_header()
                self._on_toast(f"Saved {self._active_local.name}")
            except Exception as exc:
                self._on_toast(f"Save failed: {exc}")
            return

        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire" and lk.fs_backend is not None):
            self._on_toast("Connect a RigWire radio to push scripts")
            return
        if self.runtime.security.policy.read_only:
            self._on_toast("Safe Mode / Read-Only blocks writing to radio")
            return
        # Show non-blocking syntax hint banner if Lua has obvious block/paren mismatch
        self._check_syntax(toast_ok=False)

        target = self._active_target or f"{REMOTE_SCRIPTS_DIR}/script0.lua"
        payload = text.encode("utf-8")
        be = lk.fs_backend

        def _worker() -> None:
            try:
                be.write(target, payload)
                GLib.idle_add(self._on_save_done, target, len(payload))
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Push failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-script-save").start()

    def _on_save_done(self, target: str, n_bytes: int) -> bool:
        self.editor.mark_saved()
        self._update_header()
        self._on_toast(f"Saved {target} ({fmt_size(n_bytes)})")
        self.refresh_remote_list()
        return False

    def _prompt_new_script(self) -> None:
        dlg = Adw.Dialog(title="New Script", content_width=360)
        tb = Adw.ToolbarView()
        tb.add_top_bar(Adw.HeaderBar())
        body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12, margin_top=6, margin_bottom=18, margin_start=18, margin_end=18)
        lst = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        lst.add_css_class("boxed-list")
        entry = Adw.EntryRow(title="Filename", text="my_script.lua")
        lst.append(entry)
        body.append(lst)

        create_b = Gtk.Button(label="Create", halign=Gtk.Align.CENTER)
        create_b.add_css_class("suggested-action")
        create_b.add_css_class("pill")

        def _create(*_a: Any) -> None:
            name = entry.get_text().strip().lstrip("/")
            if not name:
                return
            if "." not in name:
                name += ".lua"
            self._active_local = None
            self._active_target = f"{REMOTE_SCRIPTS_DIR}/{name}"
            self.editor.set_language(detect_source_language(name) or "lua")
            self.editor.set_text(f"-- {name}\nui.title(\"{Path(name).stem}\")\n", mark_clean=False)
            self.lint_banner.set_revealed(False)
            self._update_header()
            dlg.close()

        entry.connect("entry-activated", _create)
        create_b.connect("clicked", _create)
        body.append(create_b)
        tb.set_content(body)
        dlg.set_child(tb)
        dlg.present(self.win)
        entry.grab_focus()

    def _open_local_dialog(self) -> None:
        fd = Gtk.FileDialog(title="Open Local Script or Config")

        def _done(d: Any, res: Any) -> None:
            try:
                f = d.open_finish(res)
            except Exception:
                return
            if f and f.get_path():
                self.open_local_file(Path(f.get_path()))

        fd.open(self.win, None, _done)
