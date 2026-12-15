"""Apps View: GNOME Software-style radio app manager, RigWire controls & workspace package browser."""

from __future__ import annotations

import threading
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, Gtk  # noqa: E402

import kernfs_mount

from ... import REPO_ROOT
from ...device.packages import (
    GROUP_LABELS,
    build_workspace_package,
    discover_workspace_packages,
    inspect_package_path,
)
from ..runtime import DockRuntime
from ..widgets.app_icon import inspect_krx_metadata, make_app_icon_widget
from ..widgets.hex_view import show_hex_viewer_dialog, show_remote_hex_viewer_dialog
from ..widgets.util import fmt_size


def _find_scrolled_window(widget: Gtk.Widget) -> Gtk.ScrolledWindow | None:
    """Locate the internal `Gtk.ScrolledWindow` inside an `Adw.PreferencesPage`."""
    if isinstance(widget, Gtk.ScrolledWindow):
        return widget
    child = widget.get_first_child()
    while child is not None:
        found = _find_scrolled_window(child)
        if found is not None:
            return found
        child = child.get_next_sibling()
    return None


def _preserve_scroll(page: Adw.PreferencesPage, rebuild_fn: Callable[[], None]) -> None:
    """Run `rebuild_fn` while preserving the exact vertical scroll offset of `page`."""
    sw = _find_scrolled_window(page)
    saved = sw.get_vadjustment().get_value() if sw is not None else 0.0
    rebuild_fn()
    if sw is not None and saved > 0.0:
        adj = sw.get_vadjustment()

        def _restore() -> bool:
            upper = max(0.0, adj.get_upper() - adj.get_page_size())
            adj.set_value(min(saved, upper))
            return False

        GLib.idle_add(_restore)


def _clear_listbox(lb: Gtk.ListBox) -> None:
    c = lb.get_first_child()
    while c is not None:
        n = c.get_next_sibling()
        lb.remove(c)
        c = n


class AppsView:
    """Clean, 2-tab GNOME HIG Libadwaita radio app manager with scroll-preserving updates & RigWire controls."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_confirm: Callable[[str, str, str, Callable[[], None]], None],
        on_progress: Callable[[bool, float, str], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_confirm = on_confirm
        self._on_progress = on_progress

        self.staged: dict[str, Any] | None = None
        self._installed_apps: list[dict[str, Any]] = []
        self._installed_by_name: dict[str, dict[str, Any]] = {}
        self._workspace_pkgs: list[dict[str, Any]] = []
        self._workspace_by_fname: dict[str, dict[str, Any]] = {}
        self._meta_cache: dict[tuple[str, str, int], dict[str, Any]] = {}
        self._lifecycle: dict[str, int] = {"active_app_id": 0, "app_count": 0}
        self._installed_query: str = ""
        self._filter_group: str = "all"
        self._filter_query: str = ""
        self._dirty: bool = True
        self._refresh_gen: int = 0
        self._busy: bool = False
        self._active_dialog: Adw.Dialog | None = None

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())

        runtime.events.subscribe("link.connected", lambda _e: self._on_link_changed(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_changed(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._refresh_all_ui(), main_thread=True)
        runtime.events.subscribe("apps.changed", lambda _e: self._on_apps_changed(), main_thread=True)

        self._scan_workspace()
        self._refresh_all_ui()

    # ------------------------------------------------------------------ UI Build
    def _build(self) -> Gtk.Box:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        # Quiet GNOME HIG ViewSwitcher bar
        self.view_stack = Adw.ViewStack(vexpand=True)
        switcher = Adw.ViewSwitcher(stack=self.view_stack, policy=Adw.ViewSwitcherPolicy.WIDE)
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, halign=Gtk.Align.CENTER)
        bar.add_css_class("emu-tab-bar")
        bar.append(switcher)
        root.append(bar)

        # Subtle inline busy banner (never jumps scroll!)
        self.busy_banner = Adw.Banner(title="", revealed=False)
        root.append(self.busy_banner)

        self.page_installed = self._build_installed_tab()
        self.page_catalog = self._build_catalog_tab()
        self.view_stack.add_titled_with_icon(
            self.page_installed, "installed", "Installed", "applications-system-symbolic"
        )
        self.view_stack.add_titled_with_icon(
            self.page_catalog, "catalog", "Catalog", "system-software-install-symbolic"
        )
        root.append(self.view_stack)

        # Drag-and-drop .krx / .mod / krx.toml anywhere on the view opens the Inspector Dialog
        drop = Gtk.DropTarget.new(Gio.File, Gdk.DragAction.COPY)
        drop.connect("enter", lambda *_a: (root.add_css_class("drop-active"), Gdk.DragAction.COPY)[1])
        drop.connect("leave", lambda *_a: root.remove_css_class("drop-active"))
        drop.connect("drop", self._on_drop)
        root.add_controller(drop)
        return root

    def _build_installed_tab(self) -> Adw.PreferencesPage:
        page = Adw.PreferencesPage()

        # ── 1. Live RigWire App Session Controls ──
        self.grp_session = Adw.PreferencesGroup(title="Radio Session")
        sess_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        b_pick = Gtk.Button(label="Sideload…", tooltip_text="Install or inspect a local .krx, .mod, or krx.toml")
        b_pick.connect("clicked", lambda _b: self.open_sideload_picker())
        sess_hdr.append(b_pick)
        self.grp_session.set_header_suffix(sess_hdr)

        self.session_row = Adw.ActionRow(
            title="Offline",
            subtitle="Connect a RigWire radio to manage installed apps and lifecycle",
        )
        self.session_row.add_prefix(Gtk.Image(icon_name="application-x-executable-symbolic", pixel_size=24))

        ctrl_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        self.btn_update_all = Gtk.Button(label="Update All", visible=False)
        self.btn_update_all.add_css_class("suggested-action")
        self.btn_update_all.connect("clicked", lambda _b: self._confirm_update_all())
        ctrl_box.append(self.btn_update_all)

        self.btn_go_home = Gtk.Button(
            icon_name="go-home-symbolic",
            tooltip_text="Return radio to Home Launcher over RigWire",
            sensitive=False,
        )
        self.btn_go_home.add_css_class("flat")
        self.btn_go_home.connect("clicked", lambda _b: self._rigwire_go_home())
        ctrl_box.append(self.btn_go_home)

        self.btn_kill_active = Gtk.Button(
            icon_name="process-stop-symbolic",
            tooltip_text="Force-close running foreground app over RigWire",
            sensitive=False,
        )
        self.btn_kill_active.add_css_class("flat")
        self.btn_kill_active.connect("clicked", lambda _b: self._rigwire_kill_active())
        ctrl_box.append(self.btn_kill_active)

        self.session_row.add_suffix(ctrl_box)
        self.grp_session.add(self.session_row)
        page.add(self.grp_session)

        # ── 2. Installed Packages (/apps) ──
        self.grp_installed = Adw.PreferencesGroup(title="Installed on Radio (/apps)")
        ref_a = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Refresh installed apps from radio")
        ref_a.add_css_class("flat")
        ref_a.connect("clicked", lambda _b: self.refresh_apps(force_headers=True))
        self.grp_installed.set_header_suffix(ref_a)

        self.inst_search = Gtk.SearchEntry(placeholder_text="Filter installed apps…", margin_bottom=8)
        self.inst_search.connect("search-changed", self._on_installed_search_changed)
        self.grp_installed.add(self.inst_search)

        self.apps_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.apps_list.add_css_class("boxed-list")
        self.grp_installed.add(self.apps_list)
        page.add(self.grp_installed)

        return page

    def _build_catalog_tab(self) -> Adw.PreferencesPage:
        page = Adw.PreferencesPage()

        # ── 1. Curated Bundles ──
        self.bundles_section = Adw.PreferencesGroup(title="Bundles", visible=False)
        self.bundles_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.bundles_list.add_css_class("boxed-list")
        self.bundles_section.add(self.bundles_list)
        page.add(self.bundles_section)

        # ── 2. Workspace Packages ──
        self.ws_section = Adw.PreferencesGroup(title="Workspace Packages")
        ws_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
        b_side = Gtk.Button(label="Sideload…", tooltip_text="Open a .krx, .mod, or krx.toml file from disk")
        b_side.connect("clicked", lambda _b: self.open_sideload_picker())
        ref_ws = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Rescan workspace packages")
        ref_ws.add_css_class("flat")
        ref_ws.connect("clicked", lambda _b: (self._scan_workspace(), self._refresh_all_ui()))
        ws_hdr.append(b_side)
        ws_hdr.append(ref_ws)
        self.ws_section.set_header_suffix(ws_hdr)

        fbar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, margin_bottom=8)
        self.search_entry = Gtk.SearchEntry(placeholder_text="Search packages…", hexpand=True)
        self.search_entry.connect("search-changed", self._on_search_changed)
        fbar.append(self.search_entry)

        groups = (("all", "All"), ("core", "Core"), ("sys", "System"), ("usb", "USB"), ("apps", "Apps"), ("examples", "Examples"))
        grp_dd = Gtk.DropDown.new_from_strings([g[1] for g in groups])
        grp_dd.set_tooltip_text("Filter by package group")
        grp_dd.set_valign(Gtk.Align.CENTER)
        grp_dd.connect("notify::selected", lambda d, _p: self._set_group_filter(groups[d.get_selected()][0]))
        fbar.append(grp_dd)
        self.ws_section.add(fbar)

        self.ws_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.ws_list.add_css_class("boxed-list")
        self.ws_section.add(self.ws_list)
        page.add(self.ws_section)

        return page

    # ------------------------------------------------------------------ Events & Scanning
    def _on_drop(self, _t: Any, value: Any, _x: float, _y: float) -> bool:
        self.widget.remove_css_class("drop-active")
        if isinstance(value, Gio.File) and value.get_path():
            self.load_package_path(Path(value.get_path()))
            return True
        return False

    def _on_link_changed(self) -> None:
        self._dirty = True
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._installed_apps = []
            self._installed_by_name = {}
            self._lifecycle = {"active_app_id": 0, "app_count": 0}
            self._refresh_all_ui()
            return
        if self.widget.get_mapped():
            self.refresh_apps()

    def _on_apps_changed(self) -> None:
        self._dirty = True
        if self.widget.get_mapped():
            self.refresh_apps(force_headers=True)

    def _on_mapped(self) -> None:
        self._scan_workspace()
        if self._dirty:
            self.refresh_apps()

    def _device_cache_key(self) -> str:
        lk = self.runtime.link
        return str(lk.last_telemetry.get("serial_str") or lk.port or lk.volume_name or "radio")

    def _scan_workspace(self) -> None:
        self._workspace_pkgs = discover_workspace_packages(REPO_ROOT)
        self._workspace_by_fname = {str(p.get("filename", "")): p for p in self._workspace_pkgs if p.get("filename")}
        _preserve_scroll(self.page_catalog, lambda: (self._render_bundles(), self._render_workspace_list()))

    def _on_installed_search_changed(self, entry: Gtk.SearchEntry) -> None:
        self._installed_query = entry.get_text().strip().lower()
        _preserve_scroll(self.page_installed, self._render_apps)

    def _on_search_changed(self, entry: Gtk.SearchEntry) -> None:
        self._filter_query = entry.get_text().strip().lower()
        _preserve_scroll(self.page_catalog, self._render_workspace_list)

    def _set_group_filter(self, group: str) -> None:
        self._filter_group = group
        _preserve_scroll(self.page_catalog, self._render_workspace_list)

    def _outdated_packages(self) -> list[dict[str, Any]]:
        """Return built workspace packages whose binary size differs from the installed radio copy."""
        out: list[dict[str, Any]] = []
        for fname, inst in self._installed_by_name.items():
            ws = self._workspace_by_fname.get(fname)
            if not ws or not ws.get("built_exists"):
                continue
            ws_sz = int(ws.get("size", 0))
            inst_sz = int(inst.get("size", 0))
            ws_ver = str(ws.get("version", "")).strip()
            inst_ver = str((inst.get("meta") or {}).get("version", "")).strip()
            if (ws_sz > 0 and ws_sz != inst_sz) or (ws_ver and inst_ver and ws_ver != inst_ver):
                out.append(ws)
        return out

    def refresh_apps(self, *, force_headers: bool = False) -> None:
        lk = self.runtime.link
        self._refresh_gen += 1
        gen = self._refresh_gen
        if not lk.connected or lk.link_mode != "rigwire" or lk.fs_backend is None:
            self._dirty = False
            self._installed_apps = []
            self._installed_by_name = {}
            self._lifecycle = {"active_app_id": 0, "app_count": 0}
            self._refresh_all_ui()
            return
        self._dirty = False
        be = lk.fs_backend
        dev_key = self._device_cache_key()
        if force_headers:
            for k in [k for k in self._meta_cache if k[0] == dev_key]:
                self._meta_cache.pop(k, None)

        def _w() -> None:
            lc = lk.get_app_lifecycle()
            try:
                entries = be.ls("/apps")
            except Exception:
                entries = []

            files: list[dict[str, Any]] = []
            pending: list[tuple[int, str, str, int]] = []
            for e in entries:
                if e.get("is_dir"):
                    continue
                item = dict(e)
                name = str(e["name"])
                size = int(e.get("size", 0))
                full = f"/apps/{name}"
                ckey = (dev_key, full, size)
                cached = self._meta_cache.get(ckey)
                if cached is not None:
                    item["meta"] = cached
                else:
                    item["meta"] = inspect_krx_metadata(b"", name)
                    if Path(name).suffix.lower() in kernfs_mount.PKG_EXTS and size >= 24:
                        pending.append((len(files), full, name, size))
                files.append(item)

            GLib.idle_add(self._set_apps, gen, [dict(x) for x in files], lc)

            if not pending:
                return
            updated = False
            for idx, full, name, size in pending:
                if gen != self._refresh_gen:
                    return
                try:
                    head = be.read_head(full, 1024)
                    meta = inspect_krx_metadata(head, name)
                except Exception:
                    meta = inspect_krx_metadata(b"", name)
                self._meta_cache[(dev_key, full, size)] = meta
                files[idx]["meta"] = meta
                updated = True
            if updated and gen == self._refresh_gen:
                GLib.idle_add(self._set_apps, gen, [dict(x) for x in files], lc)

        threading.Thread(target=_w, daemon=True, name="kern-dock-apps-refresh").start()

    def _set_apps(self, gen: int, entries: list[dict[str, Any]], lifecycle: dict[str, int]) -> bool:
        if gen != self._refresh_gen:
            return False
        self._installed_apps = [e for e in entries if not e.get("is_dir")]
        self._installed_by_name = {str(e["name"]): e for e in self._installed_apps}
        self._lifecycle = lifecycle
        self._refresh_all_ui()
        return False

    def _refresh_all_ui(self) -> None:
        _preserve_scroll(self.page_installed, lambda: (self._render_session_header(), self._render_apps()))
        _preserve_scroll(self.page_catalog, lambda: (self._render_bundles(), self._render_workspace_list()))

    # ------------------------------------------------------------------ Rendering (Scroll-Preserving)
    def _render_session_header(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        can_radio = online and not hard

        self.btn_go_home.set_sensitive(online and not self._busy)
        self.btn_kill_active.set_sensitive(online and not self._busy)

        if not online:
            self.session_row.set_title("Radio Offline")
            self.session_row.set_subtitle("Connect a RigWire radio to manage installed apps &amp; lifecycle")
            self.btn_update_all.set_visible(False)
            return

        total_bytes = sum(int(e.get("size", 0)) for e in self._installed_apps)
        active_id = int(self._lifecycle.get("active_app_id", 0))
        running = "Home Launcher" if active_id == 0 else f"Active App #{active_id}"
        outdated = self._outdated_packages()
        upd_note = f" · {len(outdated)} update(s) ready" if outdated else ""
        self.session_row.set_title(GLib.markup_escape_text(f"{lk.volume_name} · {running}"))
        self.session_row.set_subtitle(
            GLib.markup_escape_text(f"{len(self._installed_apps)} installed ({fmt_size(total_bytes)}){upd_note}")
        )
        self.btn_update_all.set_visible(bool(outdated))
        self.btn_update_all.set_label(f"Update All ({len(outdated)})")
        self.btn_update_all.set_sensitive(bool(can_radio and not self._busy))

    def _render_apps(self) -> None:
        _clear_listbox(self.apps_list)
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            row = Adw.ActionRow(
                title="No Radio Connected",
                subtitle="Connect a RigWire radio to browse, update, or uninstall /apps",
            )
            row.set_sensitive(False)
            self.apps_list.append(row)
            return

        if not self._installed_apps:
            row = Adw.ActionRow(
                title="No Installed Apps",
                subtitle="Switch to Catalog or click Sideload… to install .krx / .mod packages",
            )
            row.set_sensitive(False)
            self.apps_list.append(row)
            return

        hard = self.runtime.security.hardened
        can_radio = not hard and not self._busy
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}

        shown = 0
        for e in sorted(self._installed_apps, key=lambda x: x["name"].lower()):
            name = str(e["name"])
            size = int(e.get("size", 0))
            full = f"/apps/{name}"
            protected = full in kernfs_mount.PROTECTED_RECOVERY_MODS
            meta = e.get("meta") or inspect_krx_metadata(b"", name)
            disp_name = str(meta.get("name") or Path(name).stem.replace("_", " ").replace("-", " ").title())
            ver = str(meta.get("version") or "")
            exec_type = str(meta.get("exec_type") or "App")
            if self._installed_query:
                hay = f"{disp_name} {name} {exec_type} {meta.get('author', '')}".lower()
                if self._installed_query not in hay:
                    continue

            shown += 1
            has_update = name in outdated_names
            status_tag = "Update available" if has_update else ("System" if protected else exec_type)
            title_s = f"{disp_name} {ver}".strip()
            sub_s = f"{status_tag} · {name} · {fmt_size(size)}"

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(title_s),
                subtitle=GLib.markup_escape_text(sub_s),
                activatable=True,
            )
            row.connect("activated", lambda _r, ent=e: self._open_installed_inspector(ent))
            row.add_prefix(
                make_app_icon_widget(
                    disp_name,
                    exec_type=exec_type,
                    icon_asset=int(meta.get("icon_asset", 0) or 0),
                    bitmap=meta.get("bitmap"),
                    size=28,
                )
            )

            if has_update:
                ws_pkg = self._workspace_by_fname[name]
                upd_b = Gtk.Button(label="Update", valign=Gtk.Align.CENTER)
                upd_b.add_css_class("suggested-action")
                upd_b.set_sensitive(can_radio)
                upd_b.connect("clicked", lambda _b, pkg=ws_pkg: self._install_package(pkg))
                row.add_suffix(upd_b)

            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
            self.apps_list.append(row)

        if shown == 0:
            row = Adw.ActionRow(title="No matching installed apps", subtitle="Try clearing the search query")
            row.set_sensitive(False)
            self.apps_list.append(row)

    def _render_workspace_list(self) -> None:
        _clear_listbox(self.ws_list)
        if not self._workspace_pkgs:
            empty = Adw.ActionRow(title="No workspace packages found", subtitle="Drop a .krx/.mod file or click Sideload…")
            empty.set_sensitive(False)
            self.ws_list.append(empty)
            return

        lk = self.runtime.link
        hard = self.runtime.security.hardened
        online = lk.connected and lk.link_mode == "rigwire"
        can_radio = online and not hard
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}

        filtered: list[dict[str, Any]] = []
        for p in self._workspace_pkgs:
            if self._filter_group != "all" and p.get("group") != self._filter_group:
                continue
            if self._filter_query:
                hay = f"{p.get('name', '')} {p.get('pkg_id', '')} {p.get('filename', '')} {p.get('author', '')}".lower()
                if self._filter_query not in hay:
                    continue
            filtered.append(p)

        if not filtered:
            empty = Adw.ActionRow(title="No matching packages", subtitle="Try clearing the search or category filter")
            empty.set_sensitive(False)
            self.ws_list.append(empty)
            return

        for p in filtered:
            built = bool(p.get("built_exists"))
            fname = str(p.get("filename", ""))
            installed = fname in self._installed_by_name
            needs_update = fname in outdated_names
            grp_lbl = GROUP_LABELS.get(str(p.get("group", "")), "")
            sz_txt = fmt_size(int(p.get("size", 0))) if built else "Not built"
            state_txt = "Update available" if needs_update else ("Installed" if installed else "")
            sub_parts = [x for x in (grp_lbl, fname, sz_txt, state_txt) if x]

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(f"{p['name']} {p.get('version', '')}".strip()),
                subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
                activatable=True,
            )
            row.connect("activated", lambda _r, pkg=p: self._open_workspace_inspector(pkg))
            row.add_prefix(
                make_app_icon_widget(
                    str(p["name"]),
                    exec_type=str(p.get("exec_type", "App")),
                    icon_asset=int(p.get("icon_asset", 0) or 0),
                    bitmap=p.get("bitmap"),
                    size=28,
                )
            )

            if built:
                lbl = "Update" if needs_update else ("Reinstall" if installed else "Install")
                act_b = Gtk.Button(label=lbl, valign=Gtk.Align.CENTER)
                if needs_update or not installed:
                    act_b.add_css_class("suggested-action")
                else:
                    act_b.add_css_class("flat")
                act_b.set_sensitive(bool(can_radio and not self._busy))
                act_b.set_tooltip_text(
                    "Disabled in Safe Mode" if hard else ("Connect a RigWire radio first" if not online else None)
                )
                act_b.connect("clicked", lambda _b, pkg=p: self._install_package(pkg))
            else:
                act_b = Gtk.Button(label="Build", valign=Gtk.Align.CENTER)
                act_b.set_sensitive(not self._busy)
                act_b.connect("clicked", lambda _b, pkg=p: self._build_and_maybe_install(pkg, then_install=False))
            row.add_suffix(act_b)
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
            self.ws_list.append(row)

    def _render_bundles(self) -> None:
        _clear_listbox(self.bundles_list)
        by_group: dict[str, list[dict[str, Any]]] = {}
        for p in self._workspace_pkgs:
            by_group.setdefault(str(p.get("group", "")), []).append(p)

        bundles: list[tuple[str, str, list[dict[str, Any]]]] = []
        if by_group.get("core"):
            bundles.append(("Core Bundle", "Essential radio applications", by_group["core"]))
        if by_group.get("sys"):
            bundles.append(("System Modules", "DFU, recovery, calibration & diagnostics", by_group["sys"]))

        self.bundles_section.set_visible(bool(bundles))
        lk = self.runtime.link
        hard = self.runtime.security.hardened
        online = lk.connected and lk.link_mode == "rigwire"
        can_radio = online and not hard

        for title, desc, pkgs in bundles:
            built = [p for p in pkgs if p.get("built_exists")]
            names = ", ".join(p["name"] for p in pkgs[:4]) + ("…" if len(pkgs) > 4 else "")
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(title),
                subtitle=GLib.markup_escape_text(f"{len(built)}/{len(pkgs)} built · {names or desc}"),
            )
            row.add_prefix(Gtk.Image(icon_name="package-x-generic-symbolic", pixel_size=24))
            btn = Gtk.Button(label=f"Sync ({len(built)})", valign=Gtk.Align.CENTER)
            btn.set_sensitive(bool(can_radio and built and not self._busy))
            btn.set_tooltip_text(
                "Disabled in Safe Mode" if hard else ("Connect a RigWire radio first" if not online else None)
            )
            btn.connect("clicked", lambda _b, t=title, ps=built: self._confirm_install_bundle(t, ps))
            row.add_suffix(btn)
            self.bundles_list.append(row)

    # ------------------------------------------------------------------ Native Adw.Dialog Inspector
    def load_package_path(self, fpath: Path) -> None:
        try:
            info = inspect_package_path(fpath)
        except Exception as exc:
            self._on_toast(f"Cannot read package: {exc}")
            return
        self.staged = info
        self._present_inspector_dialog(info)

    def _open_workspace_inspector(self, pkg: dict[str, Any]) -> None:
        mpath = pkg.get("manifest_path") or pkg.get("path")
        if mpath and Path(mpath).is_file():
            try:
                fresh = inspect_package_path(Path(mpath))
                fresh["group"] = pkg.get("group", "")
                fresh["pkg_id"] = pkg.get("pkg_id", "")
                pkg = fresh
            except Exception:
                pkg = dict(pkg)
        else:
            pkg = dict(pkg)
        self.staged = pkg
        self._present_inspector_dialog(pkg)

    def _open_installed_inspector(self, entry: dict[str, Any]) -> None:
        name = str(entry["name"])
        full = f"/apps/{name}"
        ws = self._workspace_by_fname.get(name)
        meta = entry.get("meta") or inspect_krx_metadata(b"", name)
        info: dict[str, Any] = dict(ws) if ws else {}
        info.setdefault("name", str(meta.get("name") or Path(name).stem.replace("_", " ").replace("-", " ").title()))
        info.setdefault("version", str(meta.get("version") or ""))
        info.setdefault("author", str(meta.get("author") or ""))
        info.setdefault("exec_type", str(meta.get("exec_type") or "App"))
        info.setdefault("icon_asset", int(meta.get("icon_asset", 0) or 0))
        info.setdefault("bitmap", meta.get("bitmap"))
        info.setdefault("cap_list", list(meta.get("cap_list", [])))
        info.setdefault("profile_label", str(meta.get("profile_label") or ""))
        info["filename"] = name
        info["remote_path"] = full
        info["installed_size"] = int(entry.get("size", 0))
        info["protected"] = full in kernfs_mount.PROTECTED_RECOVERY_MODS
        self.staged = info
        self._present_inspector_dialog(info)

    def _present_inspector_dialog(self, pkg: dict[str, Any]) -> None:
        if self._active_dialog is not None:
            try:
                self._active_dialog.close()
            except Exception:
                pass

        fname = str(pkg.get("filename", ""))
        remote_path = str(pkg.get("remote_path") or (f"/apps/{fname}" if fname else ""))
        installed_entry = self._installed_by_name.get(fname)
        is_installed = installed_entry is not None
        built_ok = bool(pkg.get("built_exists"))
        protected = bool(pkg.get("protected")) or (remote_path in kernfs_mount.PROTECTED_RECOVERY_MODS)
        has_manifest = bool(pkg.get("pkg_id"))
        stem = Path(fname).stem

        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        ro = self.runtime.security.policy.read_only
        can_radio = online and not hard

        dlg = Adw.Dialog(title=str(pkg.get("name", "Package")), content_width=460, content_height=540)
        self._active_dialog = dlg
        dlg.connect("closed", lambda _d: setattr(self, "_active_dialog", None))

        tv = Adw.ToolbarView()
        tv.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        # ── Header & Actions ──
        grp_head = Adw.PreferencesGroup()
        ver = str(pkg.get("version", ""))
        title_s = f"{pkg.get('name', 'App')} {ver}".strip()
        state_s = (
            "Protected system module"
            if protected
            else ("Installed on radio" if is_installed else ("Ready to install" if built_ok else "Source manifest"))
        )
        sub_parts = [x for x in (str(pkg.get("author", "")), state_s) if x]
        hrow = Adw.ActionRow(
            title=GLib.markup_escape_text(title_s),
            subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
        )
        hrow.add_prefix(
            make_app_icon_widget(
                str(pkg.get("name", "App")),
                exec_type=str(pkg.get("exec_type", "App")),
                icon_asset=int(pkg.get("icon_asset", 0) or 0),
                bitmap=pkg.get("bitmap"),
                size=40,
            )
        )
        grp_head.add(hrow)

        act_row = Adw.ActionRow(title="Package Actions")
        act_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)

        if built_ok or has_manifest:
            if not built_ok and has_manifest:
                prim = Gtk.Button(label="Build & Install" if can_radio else "Build")
                prim.add_css_class("suggested-action")
                prim.set_sensitive(not self._busy)
                prim.connect(
                    "clicked",
                    lambda _b: (dlg.close(), self._build_and_maybe_install(pkg, then_install=can_radio)),
                )
            else:
                prim = Gtk.Button(label="Update" if is_installed else "Install")
                prim.add_css_class("suggested-action")
                prim.set_sensitive(bool(can_radio and built_ok and not self._busy))
                prim.connect("clicked", lambda _b: (dlg.close(), self._install_package(pkg)))
            act_box.append(prim)

        if has_manifest and built_ok:
            b_reb = Gtk.Button(label="Rebuild", sensitive=not self._busy)
            b_reb.connect("clicked", lambda _b: (dlg.close(), self._build_and_maybe_install(pkg, then_install=False)))
            act_box.append(b_reb)

        if is_installed and online:
            b_dl = Gtk.Button(icon_name="document-save-symbolic", tooltip_text="Download .krx from radio")
            b_dl.add_css_class("flat")
            b_dl.connect("clicked", lambda _b: self._download_radio_app(remote_path, fname))
            act_box.append(b_dl)

        if built_ok or (is_installed and online):
            b_hex = Gtk.Button(icon_name="kern-hex-symbolic", tooltip_text="Inspect Package Hex")
            b_hex.add_css_class("flat")
            if built_ok:
                b_hex.connect("clicked", lambda _b: self._inspect_pkg_hex(pkg))
            else:
                b_hex.connect("clicked", lambda _b: self._inspect_app_hex(remote_path, fname))
            act_box.append(b_hex)

        if is_installed and not protected and online:
            b_rm = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Uninstall from radio")
            b_rm.add_css_class("destructive-action")
            b_rm.set_sensitive(not ro and not self._busy)
            b_rm.connect(
                "clicked",
                lambda _b: (
                    dlg.close(),
                    self._on_confirm(
                        f"Remove {fname}?",
                        f"{remote_path} will be uninstalled from the radio.",
                        "Remove",
                        lambda: self._remove_app(remote_path),
                    ),
                ),
            )
            act_box.append(b_rm)

        act_row.add_suffix(act_box)
        grp_head.add(act_row)
        page.add(grp_head)

        # ── Metadata & Properties ──
        grp_meta = Adw.PreferencesGroup(title="Package Info")
        meta_parts = [str(pkg.get("exec_type", "App"))]
        if pkg.get("profile_label"):
            meta_parts.append(str(pkg["profile_label"]))
        if built_ok:
            meta_parts.append(fmt_size(int(pkg.get("size", 0))))
            if "crc_ok" in pkg:
                meta_parts.append("CRC-32 verified" if pkg.get("crc_ok") else "CRC mismatch")
        elif is_installed:
            meta_parts.append(fmt_size(int(pkg.get("installed_size", 0))))

        for k_lbl, v_lbl in (
            ("Format", " · ".join(meta_parts)),
            ("Radio Path", remote_path or "—"),
        ):
            r = Adw.ActionRow(title=k_lbl, subtitle=GLib.markup_escape_text(v_lbl))
            r.add_css_class("property")
            grp_meta.add(r)

        extra_parts = list(pkg.get("lifecycle", [])) + [f"Action: {a}" for a in pkg.get("actions", [])]
        if extra_parts:
            r_ex = Adw.ActionRow(title="Lifecycle &amp; Actions", subtitle=GLib.markup_escape_text(" · ".join(extra_parts)))
            r_ex.add_css_class("property")
            grp_meta.add(r_ex)
        page.add(grp_meta)

        # ── Permissions & RigWire Controls ──
        grp_perm = Adw.PreferencesGroup(title="Permissions &amp; RigWire Controls")
        cap_list = list(pkg.get("cap_list", []))
        cap_txt = ", ".join(c["label"] for c in cap_list) if cap_list else "None requested"
        r_caps = Adw.ActionRow(title="Capabilities", subtitle=GLib.markup_escape_text(cap_txt), subtitle_selectable=True)
        r_caps.add_css_class("property")
        if any(c.get("sensitive") for c in cap_list):
            warn = Gtk.Image(icon_name="dialog-warning-symbolic", tooltip_text="Requests sensitive hardware/storage permissions")
            warn.add_css_class("warning")
            r_caps.add_suffix(warn)
        grp_perm.add(r_caps)

        if is_installed and online:
            cfg_path = f"/pref/app/{stem}.cfg"
            r_cfg = Adw.ActionRow(
                title="App Data",
                subtitle=GLib.markup_escape_text(f"Reset stored settings at {cfg_path}"),
            )
            b_clr = Gtk.Button(label="Clear Data", valign=Gtk.Align.CENTER, sensitive=not ro)
            b_clr.connect("clicked", lambda _b: self._clear_app_data(cfg_path))
            r_cfg.add_suffix(b_clr)
            grp_perm.add(r_cfg)

            r_ctrl = Adw.ActionRow(title="Foreground Control", subtitle="Send lifecycle control over RigWire")
            c_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
            b_hm = Gtk.Button(label="Home")
            b_hm.connect("clicked", lambda _b: self._rigwire_go_home())
            b_kl = Gtk.Button(label="Force Close")
            b_kl.connect("clicked", lambda _b: self._rigwire_kill_active())
            c_box.append(b_hm)
            c_box.append(b_kl)
            r_ctrl.add_suffix(c_box)
            grp_perm.add(r_ctrl)

        page.add(grp_perm)
        tv.set_content(page)
        dlg.set_child(tv)
        dlg.present(self.win)

    # ------------------------------------------------------------------ RigWire Actions
    def _rigwire_go_home(self) -> None:
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return

        def _w() -> None:
            ok = lk.launch_app_id(0)
            GLib.idle_add(self._on_toast, "Returned radio to Home Launcher" if ok else "Home launch failed")

        threading.Thread(target=_w, daemon=True).start()

    def _rigwire_kill_active(self) -> None:
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return

        def _w() -> None:
            ok = lk.kill_active_app()
            GLib.idle_add(self._on_toast, "Sent force-close to active app" if ok else "Force-close failed")

        threading.Thread(target=_w, daemon=True).start()

    def _clear_app_data(self, cfg_path: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return

        def _w() -> None:
            try:
                be.remove(cfg_path)
                GLib.idle_add(self._on_toast, f"Cleared {cfg_path}")
            except Exception:
                GLib.idle_add(self._on_toast, f"No saved config at {cfg_path}")

        threading.Thread(target=_w, daemon=True).start()

    def _download_radio_app(self, remote_path: str, fname: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        dlg = Gtk.FileDialog(title=f"Save {fname}")
        dlg.set_initial_name(fname)

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dest:
                return

            def _w() -> None:
                try:
                    data = be.read_bytes(remote_path)
                    Path(dest).write_bytes(data)
                    GLib.idle_add(self._on_toast, f"Saved {Path(dest).name} ({fmt_size(len(data))})")
                except Exception as exc:
                    GLib.idle_add(self._on_toast, f"Download failed: {exc}")

            threading.Thread(target=_w, daemon=True).start()

        dlg.save(self.win, None, _done)

    def _inspect_pkg_hex(self, pkg: dict[str, Any]) -> None:
        bpath = pkg.get("built_path")
        raw = pkg.get("raw_bytes")
        if raw is None and bpath and Path(bpath).is_file():
            try:
                raw = Path(bpath).read_bytes()
            except OSError as exc:
                self._on_toast(f"Read failed: {exc}")
                return
        if raw:
            show_hex_viewer_dialog(self.win, raw, str(pkg.get("filename", "package.krx")))

    def _inspect_app_hex(self, remote_path: str, name: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        show_remote_hex_viewer_dialog(self.win, be, remote_path, name)

    def _remove_app(self, remote_path: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return

        def _w() -> None:
            try:
                clean = self.runtime.security.check_delete(remote_path)
                be.remove(clean)
                GLib.idle_add(self._on_toast, f"Removed {clean}")
                GLib.idle_add(self.refresh_apps)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Remove failed: {exc}")

        threading.Thread(target=_w, daemon=True).start()

    def open_sideload_picker(self) -> None:
        dlg = Gtk.FileDialog(title="Select Package (.krx, .mod, or krx.toml)")

        def _done(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if fpath:
                self.load_package_path(Path(fpath))

        dlg.open(self.win, None, _done)

    def sideload_path(self, fpath: Path) -> None:
        self.load_package_path(fpath)

    def _set_busy(self, busy: bool, text: str = "", frac: float = 0.0) -> None:
        self._busy = busy
        self.busy_banner.set_title(text or "Working…")
        self.busy_banner.set_revealed(busy)
        if self._on_progress is not None:
            self._on_progress(busy, frac, text)
        self._refresh_all_ui()

    def _build_and_maybe_install(self, pkg: dict[str, Any], *, then_install: bool) -> None:
        pkg_id = str(pkg.get("pkg_id", ""))
        if not pkg_id or self._busy:
            return
        self._set_busy(True, f"Building {pkg['name']}…", 0.25)

        def _w() -> None:
            ok, out = build_workspace_package(pkg_id, REPO_ROOT)

            def _done() -> bool:
                self._set_busy(False)
                self._scan_workspace()
                if not ok:
                    first_err = next((ln for ln in reversed(out.splitlines()) if ln.strip()), "Build failed")
                    self._on_toast(f"Build failed: {first_err}")
                    return False
                self._on_toast(f"Built {pkg['name']}")
                if then_install:
                    refreshed = next((x for x in self._workspace_pkgs if x.get("pkg_id") == pkg_id), pkg)
                    self._install_package(refreshed)
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def _install_package(self, pkg: dict[str, Any]) -> None:
        try:
            self.runtime.security.check_sideload()
        except PermissionError as exc:
            self._on_toast(str(exc))
            return
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._on_toast("Connect a RigWire radio first")
            return
        bpath = Path(str(pkg.get("built_path") or pkg.get("path") or ""))
        if not bpath.is_file():
            self._on_toast("Package binary not found — build it first")
            return
        if self._busy:
            return

        self._set_busy(True, f"Installing {pkg['name']}…", 0.35)

        def _w() -> None:
            try:
                if not lk.client:
                    raise RuntimeError("No active RigWire client")
                with lk.lock:
                    info = lk.client.sideload(str(bpath), verify=True, force=True)  # type: ignore[union-attr]
                msg = f"Installed {pkg['name']} -> {info['remote_path']}"
                GLib.idle_add(self._on_toast, msg)
                GLib.idle_add(lambda: (self.runtime.events.emit("apps.changed", {"path": str(bpath)}, source="apps"), False)[1])
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Install failed: {exc}")
            finally:
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh_apps(), False)[2])

        threading.Thread(target=_w, daemon=True).start()

    def _confirm_update_all(self) -> None:
        pkgs = self._outdated_packages()
        if not pkgs:
            return
        names = ", ".join(p["name"] for p in pkgs)
        self._on_confirm(
            f"Update {len(pkgs)} App(s)?",
            f"Push updated binaries to /apps:\n{names}",
            "Update All",
            lambda: self._install_bundle("Updates", pkgs),
        )

    def _confirm_install_bundle(self, title: str, pkgs: list[dict[str, Any]]) -> None:
        names = ", ".join(p["name"] for p in pkgs)
        self._on_confirm(
            f"Sync {title}?",
            f"Install or update {len(pkgs)} package(s) in /apps:\n{names}",
            "Sync All",
            lambda: self._install_bundle(title, pkgs),
        )

    def _install_bundle(self, title: str, pkgs: list[dict[str, Any]]) -> None:
        try:
            self.runtime.security.check_sideload()
        except PermissionError as exc:
            self._on_toast(str(exc))
            return
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire" or self._busy:
            return

        self._set_busy(True, f"Syncing {title}…", 0.05)

        def _w() -> None:
            installed = 0
            total = max(1, len(pkgs))
            try:
                for i, pkg in enumerate(pkgs):
                    bpath = Path(str(pkg.get("built_path") or ""))
                    if not bpath.is_file():
                        continue
                    frac = (i + 0.5) / float(total)
                    GLib.idle_add(self._set_busy, True, f"Installing {pkg['name']} ({i + 1}/{total})…", frac)
                    if not lk.client:
                        raise RuntimeError("No active RigWire client")
                    with lk.lock:
                        lk.client.sideload(str(bpath), verify=True, force=True)  # type: ignore[union-attr]
                    installed += 1
                GLib.idle_add(self._on_toast, f"Synced {installed}/{len(pkgs)} packages ({title})")
                GLib.idle_add(lambda: (self.runtime.events.emit("apps.changed", {"bundle": title}, source="apps"), False)[1])
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Sync failed after {installed}: {exc}")
            finally:
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh_apps(), False)[2])

        threading.Thread(target=_w, daemon=True).start()
