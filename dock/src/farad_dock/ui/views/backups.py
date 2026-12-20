"""Backups View: GNOME-native backup vault, 1-click snapshots, live diff & selective restore."""

from __future__ import annotations

import datetime
import os
import re
import threading
import time
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, Gtk  # noqa: E402

from ...device.chirp import export_chirp_csv, import_chirp_csv
from ...device.firmware import (
    build_xfw_backup_from_backend,
    build_zip_backup_from_backend,
    inspect_backup_file,
    restore_backup_to_backend,
)
from ...device.stock_calib import inspect_calib, pack_calib_backup_json, sanitize_calib_bytes
from ...system.desktop import open_path_in_os
from ..runtime import DockRuntime
from ..widgets.app_icon import inspect_krx_metadata, make_app_icon_widget
from ..widgets.hex_view import detect_binary_format, show_hex_viewer_dialog
from ..widgets.util import fmt_size


def backups_vault_dir() -> Path:
    """XDG_DATA_HOME-compliant local backup vault (~/.local/share/farad-dock/backups)."""
    data = Path(os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local" / "share"))
    return data / "farad-dock" / "backups"


def _fmt_timestamp(ts: float) -> str:
    dt = datetime.datetime.fromtimestamp(ts)
    today = datetime.date.today()
    if dt.date() == today:
        return f"Today, {dt.strftime('%H:%M')}"
    if dt.date() == today - datetime.timedelta(days=1):
        return f"Yesterday, {dt.strftime('%H:%M')}"
    return dt.strftime("%b %d, %Y · %H:%M")


def _describe_vault_file(p: Path) -> tuple[str, str, str]:
    """Return (title, scope_tag, icon_name) from a vault backup filename without parsing the whole archive."""
    stem = p.stem
    ext = p.suffix.lower()
    # Standard naming: <radio_slug>_<kernfs|calib>_YYYYMMDD_HHMMSS.<ext>
    m = re.match(r"^(.+?)_(kernfs|calib)_(\d{8}_\d{6})$", stem)
    if m:
        radio = m.group(1).replace("_", " ").upper()
        scope = "Calibration" if m.group(2) == "calib" else "Full Backup"
        icon = "security-high-symbolic" if m.group(2) == "calib" else "drive-harddisk-symbolic"
        return f"{radio} · {scope}", scope, icon
    if ext == ".dat":
        return p.name, "Calibration", "security-high-symbolic"
    if ext == ".zip":
        return p.name, "Archive", "package-x-generic-symbolic"
    return p.name, "Snapshot", "drive-harddisk-symbolic"


class BackupsView:
    """Dedicated backup manager: managed vault, 1-click snapshots, live diff & selective restore."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_confirm: Callable[[str, str, str, Callable[[], None]], None],
        on_progress: Callable[[bool, float, str], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_confirm = on_confirm
        self._on_progress = on_progress
        self._loaded_backup: dict[str, Any] | None = None
        self._diff_map: dict[str, str] = {}
        self._busy: bool = False
        self._filter_q: str = ""
        self._vault_files: list[Path] = []

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self.refresh_vault())

        runtime.events.subscribe("link.connected", lambda _e: self._sync_sensitivity(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._sync_sensitivity(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_sensitivity(), main_thread=True)
        self.refresh_vault()
        self._sync_sensitivity()

    def _build(self) -> Gtk.Box:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        page = Adw.PreferencesPage()

        # === 1. QUICK BACKUP (1-click into managed vault + menu for calibration / export) ===
        grp_top = Adw.PreferencesGroup(title="Backup")
        self.hero_row = Adw.ActionRow(
            title="Radio Backup",
            subtitle="No backups saved yet",
        )
        self.hero_row.add_prefix(Gtk.Image(icon_name="drive-harddisk-symbolic"))

        self.backup_split = Adw.SplitButton(
            label="Back Up Now",
            valign=Gtk.Align.CENTER,
            tooltip_text="Save a verified .xfw snapshot to the backup vault",
        )
        self.backup_split.add_css_class("suggested-action")
        self.backup_split.connect("clicked", lambda _b: self.create_vault_backup(calib_only=False))

        # Native GMenu for secondary backup & export options
        b_actions = Gio.SimpleActionGroup()
        for name, cb in (
            ("calib-vault", lambda: self.create_vault_backup(calib_only=True)),
            ("export-zip", lambda: self.run_backup(fmt="zip", calib_only=False)),
            ("export-raw", lambda: self.run_backup(fmt="raw", calib_only=True)),
            ("import", self.open_inspect_picker),
        ):
            act = Gio.SimpleAction.new(name, None)
            act.connect("activate", lambda _a, _p, f=cb: f())
            b_actions.add_action(act)
        root.insert_action_group("bkp", b_actions)

        b_menu = Gio.Menu()
        s_vault = Gio.Menu()
        s_vault.append("Calibration Backup (.xfw)", "bkp.calib-vault")
        b_menu.append_section(None, s_vault)
        s_exp = Gio.Menu()
        s_exp.append("Export Archive (.zip)…", "bkp.export-zip")
        s_exp.append("Export Raw Calibration (.dat)…", "bkp.export-raw")
        b_menu.append_section(None, s_exp)
        s_imp = Gio.Menu()
        s_imp.append("Open Backup File…", "bkp.import")
        b_menu.append_section(None, s_imp)
        self.backup_split.set_menu_model(b_menu)

        self.hero_row.add_suffix(self.backup_split)
        grp_top.add(self.hero_row)
        page.add(grp_top)

        # === 1b. MIGRATION & INTEROP (CHIRP CSV + Stock Calibration Forensics) ===
        grp_mig = Adw.PreferencesGroup(
            title="Migration &amp; Interoperability",
            description="Import or export CHIRP channel tables and verify factory Quansheng calibration dumps.",
        )
        chirp_row = Adw.ActionRow(
            title="CHIRP Channels (.csv)",
            subtitle="Bidirectional CHIRP / RepeaterBook CSV ↔ /user/channels.ch",
        )
        chirp_row.add_prefix(Gtk.Image(icon_name="network-wireless-symbolic"))
        chirp_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        self.chirp_import_btn = Gtk.Button(label="Import CSV…")
        self.chirp_import_btn.connect("clicked", lambda _b: self._open_chirp_import())
        self.chirp_export_btn = Gtk.Button(label="Export CSV…")
        self.chirp_export_btn.connect("clicked", lambda _b: self._open_chirp_export())
        chirp_box.append(self.chirp_import_btn)
        chirp_box.append(self.chirp_export_btn)
        chirp_row.add_suffix(chirp_box)
        grp_mig.add(chirp_row)

        calib_row = Adw.ActionRow(
            title="Stock Calibration Inspector",
            subtitle="Detect 2025/2026 PCB rev, check factory corruption &amp; sanitize 512 B or 2 MiB dumps",
        )
        calib_row.add_prefix(Gtk.Image(icon_name="security-high-symbolic"))
        calib_btn = Gtk.Button(label="Inspect / Repair…", valign=Gtk.Align.CENTER)
        calib_btn.connect("clicked", lambda _b: self._open_stock_calib_inspector())
        calib_row.add_suffix(calib_btn)
        grp_mig.add(calib_row)
        page.add(grp_mig)

        # === 2. SAVED BACKUPS (Managed Local Vault) ===
        self.vault_group = Adw.PreferencesGroup(title="Saved Backups")
        vault_hdr_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        imp_b = Gtk.Button(icon_name="list-add-symbolic", tooltip_text="Open or Import Backup File…")
        imp_b.add_css_class("flat")
        imp_b.connect("clicked", lambda _b: self.open_inspect_picker())
        folder_b = Gtk.Button(icon_name="folder-open-symbolic", tooltip_text="Open Backups Folder")
        folder_b.add_css_class("flat")
        folder_b.connect("clicked", lambda _b: self._open_vault_folder())
        vault_hdr_box.append(imp_b)
        vault_hdr_box.append(folder_b)
        self.vault_group.set_header_suffix(vault_hdr_box)

        self.vault_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.vault_list.add_css_class("boxed-list")
        self.vault_group.add(self.vault_list)
        page.add(self.vault_group)

        # === 3. SELECTED BACKUP (Inspect, Compare & Selective Restore) ===
        self.detail_group = Adw.PreferencesGroup(title="Selected Backup", visible=False)
        self.inspect_hdr = Adw.ActionRow(title="", subtitle="", title_lines=1, subtitle_lines=1)
        self.inspect_icon = Gtk.Image(icon_name="drive-harddisk-symbolic")
        self.inspect_hdr.add_prefix(self.inspect_icon)

        self.compare_btn = Gtk.Button(
            icon_name="view-dual-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text="Compare with Connected Radio",
        )
        self.compare_btn.add_css_class("flat")
        self.compare_btn.connect("clicked", lambda _b: self._compare_with_radio())
        self.inspect_hdr.add_suffix(self.compare_btn)

        extract_all = Gtk.Button(
            icon_name="document-save-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text="Extract All Files…",
        )
        extract_all.add_css_class("flat")
        extract_all.connect("clicked", lambda _b: self._extract_all())
        self.inspect_hdr.add_suffix(extract_all)

        self.restore_btn = Gtk.Button(label="Restore", valign=Gtk.Align.CENTER)
        self.restore_btn.add_css_class("suggested-action")
        self.restore_btn.connect("clicked", lambda _b: self._confirm_restore_loaded())
        self.inspect_hdr.add_suffix(self.restore_btn)

        self.close_btn = Gtk.Button(
            icon_name="window-close-symbolic",
            valign=Gtk.Align.CENTER,
            tooltip_text="Close",
        )
        self.close_btn.add_css_class("flat")
        self.close_btn.connect("clicked", lambda _b: self._close_loaded())
        self.inspect_hdr.add_suffix(self.close_btn)
        self.detail_group.add(self.inspect_hdr)

        self.prop_fmt = Adw.ActionRow(title="Format &amp; Integrity", subtitle="")
        self.prop_fmt.add_css_class("property")
        self.detail_group.add(self.prop_fmt)

        self.filter_entry = Gtk.SearchEntry(placeholder_text="Filter backup files…", margin_top=10, margin_bottom=6, visible=False)
        self.filter_entry.connect("search-changed", self._on_filter_changed)
        self.detail_group.add(self.filter_entry)

        self.entries_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE, margin_top=8)
        self.entries_list.add_css_class("boxed-list")
        self.detail_group.add(self.entries_list)
        page.add(self.detail_group)

        root.append(page)
        drop = Gtk.DropTarget.new(Gio.File, Gdk.DragAction.COPY)
        drop.connect("enter", lambda *_a: (root.add_css_class("drop-active"), Gdk.DragAction.COPY)[1])
        drop.connect("leave", lambda *_a: root.remove_css_class("drop-active"))
        drop.connect("drop", self._on_drop)
        root.add_controller(drop)
        return root

    def _open_vault_folder(self) -> None:
        vdir = backups_vault_dir()
        vdir.mkdir(parents=True, exist_ok=True)
        open_path_in_os(vdir)

    def refresh_vault(self) -> None:
        vdir = backups_vault_dir()
        files: list[Path] = []
        if vdir.is_dir():
            for p in vdir.iterdir():
                if p.is_file() and p.suffix.lower() in (".xfw", ".zip", ".dat"):
                    files.append(p)
        files.sort(key=lambda p: p.stat().st_mtime, reverse=True)
        self._vault_files = files

        # Update hero summary
        if files:
            newest = files[0]
            st = newest.stat()
            self.hero_row.set_subtitle(
                GLib.markup_escape_text(f"Last backup: {_fmt_timestamp(st.st_mtime)} · {fmt_size(st.st_size)}")
            )
        else:
            self.hero_row.set_subtitle("No backups saved yet · Verified Ascon-Hash256 snapshots")

        # Rebuild vault list
        c = self.vault_list.get_first_child()
        while c is not None:
            n = c.get_next_sibling()
            self.vault_list.remove(c)
            c = n

        if not files:
            empty = Adw.ActionRow(
                title="No Saved Backups",
                subtitle="Click Back Up Now or drop a .xfw, .zip, or .dat file here",
            )
            empty.set_sensitive(False)
            self.vault_list.append(empty)
            return

        lk = self.runtime.link
        can_restore_online = (
            lk.connected
            and lk.link_mode == "rigwire"
            and lk.fs_backend is not None
            and not self._busy
            and not self.runtime.security.hardened
            and not self.runtime.security.policy.read_only
        )
        loaded_path = Path(self._loaded_backup["path"]) if self._loaded_backup else None

        for p in files:
            try:
                st = p.stat()
            except OSError:
                continue
            title, _scope, icon = _describe_vault_file(p)
            sub = f"{_fmt_timestamp(st.st_mtime)} · {fmt_size(st.st_size)} · {p.suffix.lstrip('.').upper()}"
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(title),
                subtitle=GLib.markup_escape_text(sub),
                activatable=True,
            )
            row.add_prefix(Gtk.Image(icon_name=icon))
            row.connect("activated", lambda _r, path=p: self.load_backup_file(path))

            if loaded_path == p:
                sel = Gtk.Image(icon_name="object-select-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Selected")
                sel.add_css_class("accent")
                row.add_suffix(sel)

            if p.suffix.lower() in (".xfw", ".zip"):
                rb = Gtk.Button(
                    icon_name="document-revert-symbolic",
                    valign=Gtk.Align.CENTER,
                    tooltip_text="Restore to Radio",
                    sensitive=can_restore_online,
                )
                rb.add_css_class("flat")
                rb.connect("clicked", lambda _b, path=p: self._confirm_restore_path(path))
                row.add_suffix(rb)

            db = Gtk.Button(
                icon_name="user-trash-symbolic",
                valign=Gtk.Align.CENTER,
                tooltip_text="Delete Backup",
            )
            db.add_css_class("flat")
            db.connect("clicked", lambda _b, path=p: self._confirm_delete_vault_file(path))
            row.add_suffix(db)
            self.vault_list.append(row)

    def _confirm_delete_vault_file(self, path: Path) -> None:
        def _do() -> None:
            try:
                if self._loaded_backup and Path(self._loaded_backup["path"]) == path:
                    self._close_loaded()
                path.unlink(missing_ok=True)
                self.refresh_vault()
                self._on_toast(f"Deleted {path.name}")
            except Exception as exc:
                self._on_toast(f"Delete failed: {exc}")

        self._on_confirm(
            f"Delete {path.name}?",
            "This backup file will be permanently removed from your local backups folder.",
            "Delete",
            _do,
        )

    def _on_drop(self, _t: Any, value: Any, _x: float, _y: float) -> bool:
        self.widget.remove_css_class("drop-active")
        if isinstance(value, Gio.File) and value.get_path():
            self.load_backup_file(Path(value.get_path()))
            return True
        return False

    def _on_filter_changed(self, entry: Gtk.SearchEntry) -> None:
        self._filter_q = entry.get_text().strip().lower()
        self._render_entries()

    def _close_loaded(self) -> None:
        self._loaded_backup = None
        self._diff_map.clear()
        self._filter_q = ""
        self.filter_entry.set_text("")
        self.detail_group.set_visible(False)
        self.refresh_vault()
        self._sync_sensitivity()

    def _sync_sensitivity(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire" and lk.fs_backend is not None and not self._busy
        self.backup_split.set_sensitive(online)
        self.chirp_export_btn.set_sensitive(online)
        self.chirp_import_btn.set_sensitive(online and not self.runtime.security.policy.read_only)
        self.compare_btn.set_sensitive(online and self._loaded_backup is not None)
        hard = self.runtime.security.hardened
        ro = self.runtime.security.policy.read_only
        can_restore = bool(
            online
            and self._loaded_backup is not None
            and not ro
            and not hard
            and self._loaded_backup["format"] in ("XFW (Ascon-Hash256)", "ZIP Archive")
        )
        self.restore_btn.set_sensitive(can_restore)
        self.restore_btn.set_tooltip_text(
            "Disabled in Safe Mode"
            if hard
            else ("Disabled in Read-Only mode" if ro else ("Connect a RigWire radio first" if not online else "Restore all files to radio"))
        )
        if self._vault_files:
            self.refresh_vault()

    def create_vault_backup(self, *, calib_only: bool = False) -> None:
        """1-click verified .xfw backup directly into the managed local backup vault."""
        if self._busy:
            self._on_toast("A backup or restore is already in progress")
            return
        lk = self.runtime.link
        if not lk.connected or lk.fs_backend is None:
            self._on_toast("Connect a RigWire radio first")
            return
        vdir = backups_vault_dir()
        vdir.mkdir(parents=True, exist_ok=True)
        tag = "calib" if calib_only else "kernfs"
        slug = re.sub(r"[^a-z0-9._-]+", "_", lk.volume_name.lower()).strip("_") or "radio"
        dest = vdir / f"{slug}_{tag}_{time.strftime('%Y%m%d_%H%M%S')}.xfw"
        self._execute_backup(dest=dest, fmt="xfw", calib_only=calib_only, refresh_vault=True)

    def run_backup(self, *, fmt: str, calib_only: bool) -> None:
        """Export a backup (.xfw, .zip, or raw .dat) to a user-chosen path."""
        if self._busy:
            self._on_toast("A backup or restore is already in progress")
            return
        lk = self.runtime.link
        if not lk.connected or lk.fs_backend is None:
            self._on_toast("Connect a RigWire radio first")
            return
        tag = "calib" if calib_only else "kernfs"
        ext = "dat" if fmt == "raw" else fmt
        slug = re.sub(r"[^a-z0-9._-]+", "_", lk.volume_name.lower()).strip("_") or "radio"
        dlg = Gtk.FileDialog(title=f"Export .{ext} Backup")
        dlg.set_initial_name(f"{slug}_{tag}_{time.strftime('%Y%m%d_%H%M%S')}.{ext}")

        def _picked(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if dest:
                self._execute_backup(dest=Path(dest), fmt=fmt, calib_only=calib_only, refresh_vault=False)

        dlg.save(self.win, None, _picked)

    def _execute_backup(self, *, dest: Path, fmt: str, calib_only: bool, refresh_vault: bool) -> None:
        lk = self.runtime.link
        be, vname = lk.fs_backend, lk.volume_name
        if be is None:
            return
        self._busy = True
        self._sync_sensitivity()
        self._on_progress(True, 0.0, "Reading radio files…")

        def _w() -> None:
            try:
                if fmt == "raw":
                    blob = be.read_bytes("/sys/calib.dat")
                elif fmt == "zip":
                    blob = build_zip_backup_from_backend(
                        be,
                        volume_name=vname,
                        calib_only=calib_only,
                        progress_cb=lambda f, m: GLib.idle_add(self._on_progress, True, f, m),
                    )
                else:
                    blob = build_xfw_backup_from_backend(
                        be,
                        volume_name=vname,
                        calib_only=calib_only,
                        progress_cb=lambda f, m: GLib.idle_add(self._on_progress, True, f, m),
                    )
                dest.write_bytes(blob)
                GLib.idle_add(self._on_toast, f"Saved {dest.name} ({fmt_size(len(blob))})")
                if refresh_vault:
                    GLib.idle_add(self.refresh_vault)
                GLib.idle_add(self.load_backup_file, dest)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Backup failed: {exc}")
            finally:
                def _done() -> bool:
                    self._busy = False
                    self._on_progress(False, 0.0, "")
                    self._sync_sensitivity()
                    return False

                GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def open_inspect_picker(self) -> None:
        dlg = Gtk.FileDialog(title="Open Backup (.xfw, .zip, or .dat)")

        def _picked(d: Any, res: Any) -> None:
            try:
                src = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if src:
                self.load_backup_file(Path(src))

        dlg.open(self.win, None, _picked)

    def load_backup_file(self, fpath: Path) -> None:
        try:
            info = inspect_backup_file(fpath)
        except Exception as exc:
            self._on_toast(f"Could not read backup: {exc}")
            return
        self._loaded_backup = info
        self._diff_map.clear()
        entries = info["entries"]
        total_b = sum(int(e["size"]) for e in entries)
        prot_n = sum(1 for e in entries if e.get("protected"))
        ts = f" · {info['timestamp']}" if info.get("timestamp") else ""
        prot_s = f" · {prot_n} /sys shielded" if prot_n else ""

        p_loaded = Path(info["path"])
        nice_title, _scope, icon_name = _describe_vault_file(p_loaded)
        self.inspect_icon.set_from_icon_name(icon_name)
        self.inspect_hdr.set_title(GLib.markup_escape_text(nice_title))
        self.inspect_hdr.set_tooltip_text(p_loaded.name)
        self.inspect_hdr.set_subtitle(GLib.markup_escape_text(f"{len(entries)} file(s) · {fmt_size(total_b)}{prot_s}"))
        self.prop_fmt.set_subtitle(GLib.markup_escape_text(f"{info['format']}{ts}"))

        self.restore_btn.set_visible(info["format"] in ("XFW (Ascon-Hash256)", "ZIP Archive"))
        self.filter_entry.set_visible(len(entries) > 6)
        self.detail_group.set_visible(True)
        self._render_entries()
        self.refresh_vault()
        self._sync_sensitivity()

    def _compare_with_radio(self) -> None:
        if self._busy or not self._loaded_backup:
            return
        lk = self.runtime.link
        if not lk.connected or lk.fs_backend is None:
            self._on_toast("Connect a RigWire radio first")
            return
        be = lk.fs_backend
        entries = list(self._loaded_backup["entries"])
        self._busy = True
        self._sync_sensitivity()
        self._on_progress(True, 0.0, "Comparing backup with radio…")

        def _w() -> None:
            diff: dict[str, str] = {}
            mod = miss = same = 0
            try:
                total = max(1, len(entries))
                for i, e in enumerate(entries):
                    rpath = str(e["path"])
                    if rpath.startswith("/part_") and rpath.endswith(".bin"):
                        continue
                    bdata = bytes(e["data"])
                    GLib.idle_add(self._on_progress, True, (i + 1) / total, f"Checking {rpath}…")
                    try:
                        live = be.read_bytes(rpath)
                        if live == bdata:
                            diff[rpath] = "same"
                            same += 1
                        else:
                            diff[rpath] = "modified"
                            mod += 1
                    except Exception:
                        diff[rpath] = "missing"
                        miss += 1

                def _apply() -> bool:
                    self._diff_map = diff
                    self._render_entries()
                    self._on_toast(f"Compare: {mod} modified, {miss} missing on radio, {same} identical")
                    return False

                GLib.idle_add(_apply)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Compare failed: {exc}")
            finally:
                def _done() -> bool:
                    self._busy = False
                    self._on_progress(False, 0.0, "")
                    self._sync_sensitivity()
                    return False

                GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def _render_entries(self) -> None:
        c = self.entries_list.get_first_child()
        while c is not None:
            n = c.get_next_sibling()
            self.entries_list.remove(c)
            c = n
        if not self._loaded_backup:
            return
        lk = self.runtime.link
        can_write = (
            lk.connected
            and lk.link_mode == "rigwire"
            and lk.fs_backend is not None
            and not self._busy
            and not self.runtime.security.hardened
            and not self.runtime.security.policy.read_only
        )
        q = self._filter_q
        for e in sorted(self._loaded_backup["entries"], key=lambda x: str(x["path"])):
            rpath = str(e["path"])
            if q and q not in rpath.lower():
                continue
            data = bytes(e["data"])
            fmt_tag = detect_binary_format(data, rpath)
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(rpath),
                subtitle=GLib.markup_escape_text(f"{fmt_tag} · {fmt_size(len(data))}"),
            )
            if rpath.startswith("/apps/") or rpath.endswith((".pkg", ".mod")):
                meta = inspect_krx_metadata(data, Path(rpath).name)
                row.add_prefix(
                    make_app_icon_widget(
                        meta["name"],
                        exec_type=meta["exec_type"],
                        icon_asset=int(meta.get("icon_asset", 0) or 0),
                        bitmap=meta.get("bitmap"),
                        size=28,
                    )
                )

            dstate = self._diff_map.get(rpath)
            if dstate == "modified":
                pill = Gtk.Label(label="Modified", valign=Gtk.Align.CENTER)
                pill.add_css_class("status-pill")
                pill.add_css_class("dfu")
                row.add_suffix(pill)
            elif dstate == "missing":
                pill = Gtk.Label(label="Missing", valign=Gtk.Align.CENTER)
                pill.add_css_class("status-pill")
                pill.add_css_class("warn")
                row.add_suffix(pill)
            elif dstate == "same":
                pill = Gtk.Label(label="Same", valign=Gtk.Align.CENTER)
                pill.add_css_class("status-pill")
                row.add_suffix(pill)

            is_prot = bool(e.get("protected"))
            if is_prot:
                lock = Gtk.Image(icon_name="security-high-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Protected /sys file (shielded on restore)")
                lock.add_css_class("dim-label")
                row.add_suffix(lock)
            else:
                rb = Gtk.Button(
                    icon_name="document-revert-symbolic",
                    valign=Gtk.Align.CENTER,
                    tooltip_text=f"Restore {rpath} to Radio",
                    sensitive=can_write,
                )
                rb.add_css_class("flat")
                rb.connect("clicked", lambda _b, p=rpath, d=data: self._confirm_restore_single(p, d))
                row.add_suffix(rb)

            hex_b = Gtk.Button(icon_name="farad-hex-symbolic", valign=Gtk.Align.CENTER, tooltip_text=f"Inspect Hex ({rpath})")
            hex_b.add_css_class("flat")
            hex_b.connect("clicked", lambda _b, d=data, p=rpath: show_hex_viewer_dialog(self.win, d, p))
            row.add_suffix(hex_b)

            ex_b = Gtk.Button(icon_name="document-save-symbolic", valign=Gtk.Align.CENTER, tooltip_text=f"Extract {Path(rpath).name}…")
            ex_b.add_css_class("flat")
            ex_b.connect("clicked", lambda _b, d=data, n=Path(rpath).name: self._extract_entry(d, n))
            row.add_suffix(ex_b)

            self.entries_list.append(row)

    def _confirm_restore_single(self, rpath: str, data: bytes) -> None:
        if self._busy:
            return
        lk = self.runtime.link
        if not lk.connected or lk.fs_backend is None:
            self._on_toast("Connect a RigWire radio first")
            return
        be = lk.fs_backend

        def _do() -> None:
            self._busy = True
            self._sync_sensitivity()
            self._on_progress(True, 0.5, f"Restoring {rpath}…")

            def _w() -> None:
                try:
                    be.write_bytes(rpath, data)
                    GLib.idle_add(self._on_toast, f"Restored {rpath} ({fmt_size(len(data))})")
                    if rpath in self._diff_map:
                        self._diff_map[rpath] = "same"
                        GLib.idle_add(self._render_entries)
                except Exception as exc:
                    GLib.idle_add(self._on_toast, f"Restore failed: {exc}")
                finally:
                    def _done() -> bool:
                        self._busy = False
                        self._on_progress(False, 0.0, "")
                        self._sync_sensitivity()
                        return False

                    GLib.idle_add(_done)

            threading.Thread(target=_w, daemon=True).start()

        self._on_confirm(
            f"Restore {rpath}?",
            f"Overwrite {rpath} ({fmt_size(len(data))}) on the connected radio with the copy from this backup?",
            "Restore File",
            _do,
        )

    def _extract_all(self) -> None:
        if not self._loaded_backup:
            return
        dlg = Gtk.FileDialog(title="Choose Folder to Extract Backup")

        def _picked(d: Any, res: Any) -> None:
            try:
                folder = d.select_folder_finish(res).get_path()
            except GLib.Error:
                return
            if not folder or not self._loaded_backup:
                return
            root = Path(folder)
            count = 0
            try:
                for e in self._loaded_backup["entries"]:
                    rel = str(e["path"]).lstrip("/")
                    dest = (root / rel).resolve()
                    if not str(dest).startswith(str(root.resolve())):
                        continue
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    dest.write_bytes(bytes(e["data"]))
                    count += 1
                self._on_toast(f"Extracted {count} file(s) to {root.name}")
            except Exception as exc:
                self._on_toast(f"Extract failed: {exc}")

        dlg.select_folder(self.win, None, _picked)

    def _extract_entry(self, data: bytes, filename: str) -> None:
        dlg = Gtk.FileDialog(title=f"Extract {filename}")
        dlg.set_initial_name(filename)

        def _picked(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if dest:
                try:
                    Path(dest).write_bytes(data)
                    self._on_toast(f"Extracted {Path(dest).name}")
                except Exception as exc:
                    self._on_toast(f"Extract failed: {exc}")

        dlg.save(self.win, None, _picked)

    def _confirm_restore_loaded(self) -> None:
        if self._loaded_backup:
            self._confirm_restore_path(Path(self._loaded_backup["path"]))

    def _confirm_restore_path(self, path: Path) -> None:
        if self._busy:
            return
        lk = self.runtime.link
        if not lk.connected or lk.fs_backend is None:
            self._on_toast("Connect a RigWire radio first")
            return
        be = lk.fs_backend
        self._on_confirm(
            f"Restore {path.name}?",
            "User, preference and app files on the radio will be replaced. Factory calibration in /sys is shielded.",
            "Restore",
            lambda: self._run_restore(str(path), be),
        )

    def _run_restore(self, src: str, be: Any) -> None:
        self._busy = True
        self._sync_sensitivity()
        self._on_progress(True, 0.0, "Verifying & restoring backup…")

        def _w() -> None:
            try:
                rest, skip = restore_backup_to_backend(
                    src,
                    be,
                    self.runtime.security.policy,
                    progress_cb=lambda f, m: GLib.idle_add(self._on_progress, True, f, m),
                )
                GLib.idle_add(self._on_toast, f"Restored {rest} file(s) ({skip} /sys shielded)")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Restore failed: {exc}")
            finally:
                def _done() -> bool:
                    self._busy = False
                    self._on_progress(False, 0.0, "")
                    self._sync_sensitivity()
                    return False

                GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    # --- CHIRP CSV Import/Export & Stock Calibration Forensic Inspector ---

    def _open_chirp_import(self) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        dlg = Gtk.FileDialog(title="Import CHIRP Channels (.csv)")

        def _picked(d: Any, res: Any) -> None:
            try:
                src = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if not src:
                return
            try:
                imp = import_chirp_csv(Path(src).read_text(encoding="utf-8", errors="replace"))
            except Exception as exc:
                self._on_toast(f"CHIRP import failed: {exc}")
                return
            if not imp.channels:
                self._on_toast("No valid channels found in CHIRP CSV")
                return
            msg = f"Write {len(imp.channels)} channel(s) to /user/channels.ch?"
            if imp.skipped:
                msg += f" ({imp.skipped} row(s) skipped)"

            def _do_write() -> None:
                def _w() -> None:
                    try:
                        be.write_file("/user/channels.ch", imp.table_bytes)
                        GLib.idle_add(self._on_toast, f"Imported {len(imp.channels)} CHIRP channel(s)")
                    except Exception as exc:
                        GLib.idle_add(self._on_toast, f"Write failed: {exc}")

                threading.Thread(target=_w, daemon=True).start()

            self._on_confirm("Import CHIRP CSV", msg, "Import", _do_write)

        dlg.open(self.win, None, _picked)

    def _open_chirp_export(self) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        dlg = Gtk.FileDialog(title="Export CHIRP Channels (.csv)", initial_name="kern_channels.csv")

        def _picked(d: Any, res: Any) -> None:
            try:
                dst = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dst:
                return

            def _w() -> None:
                try:
                    raw = be.read_file("/user/channels.ch")
                    csv_text = export_chirp_csv(raw)
                    Path(dst).write_text(csv_text, encoding="utf-8")
                    count = max(0, len(csv_text.splitlines()) - 1)
                    GLib.idle_add(self._on_toast, f"Exported {count} channel(s) to CHIRP CSV")
                except Exception as exc:
                    GLib.idle_add(self._on_toast, f"CHIRP export failed: {exc}")

            threading.Thread(target=_w, daemon=True).start()

        dlg.save(self.win, None, _picked)

    def _open_stock_calib_inspector(self) -> None:
        dlg = Gtk.FileDialog(title="Inspect Quansheng Calibration (.dat or 2 MiB Flash Dump)")

        def _picked(d: Any, res: Any) -> None:
            try:
                src = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if not src:
                return
            src_path = Path(src)
            try:
                raw = src_path.read_bytes()
                info = inspect_calib(raw)
            except Exception as exc:
                self._on_toast(f"Calibration inspect failed: {exc}")
                return

            summary = (
                f"PCB: {info.pcb_revision}\n"
                f"XTAL trim: {info.xtal_trim} · VHF/UHF High PA: 0x{info.vhf_high_pa_avg:02X} / 0x{info.uhf_high_pa_avg:02X}\n"
            )
            if info.is_clean:
                summary += "Status: Clean factory calibration (0 issues)."
            else:
                summary += "Issues detected:\n• " + "\n• ".join(info.issues[:5])

            def _save_repaired() -> None:
                clean, repairs = sanitize_calib_bytes(raw)
                vault = backups_vault_dir()
                vault.mkdir(parents=True, exist_ok=True)
                out_json = vault / f"{src_path.stem}_sanitized.kcal.json"
                out_dat = vault / f"{src_path.stem}_sanitized.dat"
                out_dat.write_bytes(clean)
                out_json.write_text(pack_calib_backup_json(clean), encoding="utf-8")
                self.refresh_vault()
                self._on_toast(f"Saved sanitized calibration ({len(repairs)} repair(s)) to Vault")

            action_lbl = "Save Verified Backup" if info.is_clean else "Sanitize & Save to Vault"
            self._on_confirm("Calibration Forensics", summary, action_lbl, _save_repaired)

        dlg.open(self.win, None, _picked)
