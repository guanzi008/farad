"""Languages & Fonts View: GNOME HIG partner for `/user/lang/*.lng` & `/user/fonts/*.fnt`."""

from __future__ import annotations

import tempfile
import threading
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...device.lang_packs import (
    FONT_ASSETS_DIR,
    REMOTE_FONT_DIR,
    REMOTE_LANG_DIR,
    compile_toml_to_lng,
    discover_local_fonts,
    discover_local_lang_catalogs,
    required_fonts_for_hint,
)
from ...device.radio_config import SYS_DOMAIN_IDX, patch_system_lang, read_system_lang_path
from ..runtime import DockRuntime
from ..widgets.util import fmt_size


class LanguagesView:
    """Clean GNOME HIG partner for Farad OS language packs (`/user/lang/*.lng`) and bitmap fonts."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_edit_file: Callable[[Path], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_edit_file = on_edit_file
        self._installed_langs: dict[str, int] = {}
        self._installed_fonts: dict[str, int] = {}
        self._active_lang_path: str = ""
        self._local_langs: list[dict[str, Any]] = []
        self._local_fonts: list[dict[str, Any]] = []
        self._lang_rows: list[Gtk.Widget] = []
        self._font_rows: list[Gtk.Widget] = []
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())
        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_ui(), main_thread=True)
        self._reload_local()

    def _build(self) -> Adw.ToolbarView:
        view = Adw.ToolbarView()

        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        bar.add_css_class("toolbar")
        self.status_lbl = Gtk.Label(label="Connect a RigWire radio to manage on-device languages", xalign=0, hexpand=True, margin_start=6, ellipsize=3)
        self.status_lbl.add_css_class("dim-label")
        self.status_lbl.add_css_class("caption")
        bar.append(self.status_lbl)

        self.en_btn = Gtk.Button(label="Switch to English")
        self.en_btn.set_tooltip_text("Restore built-in English strings on the radio")
        self.en_btn.connect("clicked", lambda _b: self._activate_english())
        bar.append(self.en_btn)

        ref_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Refresh from Radio")
        ref_btn.add_css_class("flat")
        ref_btn.connect("clicked", lambda _b: self.refresh())
        bar.append(ref_btn)

        top_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        top_wrap.append(bar)
        top_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        view.add_top_bar(top_wrap)

        page = Adw.PreferencesPage()
        self.langs_grp = Adw.PreferencesGroup(
            title="Language Packs",
            description="Compile TOML catalogs from assets/lang/, install companion fonts, and activate live on the radio.",
        )
        page.add(self.langs_grp)

        self.fonts_grp = Adw.PreferencesGroup(
            title="Bitmap Fonts",
            description="External /user/fonts/*.fnt packs for extended Latin, Cyrillic, Greek &amp; CJK scripts.",
        )
        page.add(self.fonts_grp)

        view.set_content(page)
        return view

    def _on_mapped(self) -> None:
        if self._dirty:
            self.refresh()

    def _on_link_change(self) -> None:
        self._dirty = True
        if self.widget.get_mapped():
            self.refresh()
        else:
            self._sync_ui()

    def _reload_local(self) -> None:
        self._local_langs = discover_local_lang_catalogs()
        self._local_fonts = discover_local_fonts()
        self._sync_ui()

    def refresh(self) -> None:
        self._dirty = False
        self._local_langs = discover_local_lang_catalogs()
        self._local_fonts = discover_local_fonts()
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire" and lk.fs_backend is not None):
            self._installed_langs.clear()
            self._installed_fonts.clear()
            self._active_lang_path = ""
            self._sync_ui()
            return

        be = lk.fs_backend

        def _worker() -> None:
            langs: dict[str, int] = {}
            fonts: dict[str, int] = {}
            active_path = ""
            for target_dir, dest in ((REMOTE_LANG_DIR, langs), (REMOTE_FONT_DIR, fonts)):
                try:
                    for e in be.ls(target_dir):
                        if not e.get("is_dir"):
                            dest[str(e["name"])] = int(e.get("size", 0))
                except Exception:
                    pass
            try:
                active_path = read_system_lang_path(lk.get_config_domain(SYS_DOMAIN_IDX))
            except Exception:
                pass

            def _apply() -> bool:
                self._installed_langs = langs
                self._installed_fonts = fonts
                self._active_lang_path = active_path
                self._sync_ui()
                return False

            GLib.idle_add(_apply)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-scan").start()

    def _sync_ui(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        writable = online and not self.runtime.security.policy.read_only
        self.en_btn.set_sensitive(writable and bool(self._active_lang_path))

        if not online:
            self.status_lbl.set_text(f"Offline · {len(self._local_langs)} local catalogs ready")
        elif self._active_lang_path:
            self.status_lbl.set_text(
                f"Active: {self._active_lang_path} · {len(self._installed_langs)} packs, {len(self._installed_fonts)} fonts on radio"
            )
        else:
            self.status_lbl.set_text(
                f"Active: English (built-in) · {len(self._installed_langs)} packs, {len(self._installed_fonts)} fonts on radio"
            )

        for r in self._lang_rows:
            self.langs_grp.remove(r)
        self._lang_rows.clear()

        for info in self._local_langs:
            code = info["code"]
            lng_name = f"{code}.lng"
            remote_path = f"{REMOTE_LANG_DIR}/{lng_name}"
            inst_sz = self._installed_langs.get(lng_name)
            is_active = online and self._active_lang_path == remote_path

            sub_parts = [f"{info['ascii']} · {info['string_count']} strings · {info['font_label']}"]
            if is_active:
                sub_parts.append("Active on radio")
            elif inst_sz is not None:
                sub_parts.append(f"Installed ({fmt_size(inst_sz)})")

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(f"{info['name']} ({code})"),
                subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
            )
            if is_active:
                chk = Gtk.Image.new_from_icon_name("object-select-symbolic")
                chk.add_css_class("accent")
                row.add_prefix(chk)

            if self._on_edit_file is not None:
                edit_b = Gtk.Button(icon_name="document-edit-symbolic", valign=Gtk.Align.CENTER, tooltip_text=f"Edit {info['path'].name}")
                edit_b.add_css_class("flat")
                edit_b.connect("clicked", lambda _b, p=info["path"]: self._on_edit_file(p))
                row.add_suffix(edit_b)

            act_b = Gtk.Button(
                label="Reapply" if is_active else ("Activate" if inst_sz is not None else "Install & Activate"),
                valign=Gtk.Align.CENTER,
                sensitive=writable,
            )
            if not is_active and writable:
                act_b.add_css_class("suggested-action")
            act_b.connect("clicked", lambda _b, item=info: self._install_and_activate_lang(item))
            row.add_suffix(act_b)

            if inst_sz is not None and writable:
                rm_b = Gtk.Button(icon_name="user-trash-symbolic", valign=Gtk.Align.CENTER, tooltip_text=f"Remove {remote_path}")
                rm_b.add_css_class("flat")
                rm_b.connect("clicked", lambda _b, rp=remote_path: self._remove_remote(rp))
                row.add_suffix(rm_b)

            self.langs_grp.add(row)
            self._lang_rows.append(row)

        for r in self._font_rows:
            self.fonts_grp.remove(r)
        self._font_rows.clear()

        for finfo in self._local_fonts:
            fname = finfo["name"]
            inst_sz = self._installed_fonts.get(fname)
            sub = f"Local {fmt_size(finfo['size'])}" + (f" · Installed ({fmt_size(inst_sz)})" if inst_sz is not None else " · Not installed")
            row = Adw.ActionRow(title=GLib.markup_escape_text(fname), subtitle=GLib.markup_escape_text(sub))
            row.add_prefix(Gtk.Image.new_from_icon_name("font-x-generic-symbolic"))
            btn = Gtk.Button(label="Update" if inst_sz is not None else "Install", valign=Gtk.Align.CENTER, sensitive=writable)
            btn.connect("clicked", lambda _b, item=finfo: self._install_font(item))
            row.add_suffix(btn)
            self.fonts_grp.add(row)
            self._font_rows.append(row)

    def _install_and_activate_lang(self, item: dict[str, Any]) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            self._on_toast("Connect a RigWire radio first")
            return
        code = item["code"]
        toml_path: Path = item["path"]
        fonts: tuple[str, ...] = item["fonts"]
        remote_path = f"{REMOTE_LANG_DIR}/{code}.lng"
        self._on_toast(f"Compiling & activating {item['name']}…")

        def _worker() -> None:
            try:
                with tempfile.TemporaryDirectory() as td:
                    out_lng = Path(td) / f"{code}.lng"
                    compile_toml_to_lng(toml_path, out_lng, no_bpe=True)
                    data = out_lng.read_bytes()
                for d in ("/user", REMOTE_LANG_DIR, REMOTE_FONT_DIR):
                    try:
                        lk.fs_backend.mkdir(d)
                    except Exception:
                        pass
                lk.push_curated(remote_path, data, kind="lang", label=f"{code}.lng")
                for fnt in fonts:
                    if fnt not in self._installed_fonts:
                        local_fnt = FONT_ASSETS_DIR / fnt
                        if local_fnt.is_file():
                            lk.push_curated(f"{REMOTE_FONT_DIR}/{fnt}", local_fnt.read_bytes(), kind="font", label=fnt)
                patched = patch_system_lang(lk.get_config_domain(SYS_DOMAIN_IDX), active=True, lang_path=remote_path)
                lk.set_config_domain(SYS_DOMAIN_IDX, patched)
                GLib.idle_add(self._on_toast, f"Activated {item['name']} ({fmt_size(len(data))})")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Language install failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-install").start()

    def _install_font(self, item: dict[str, Any]) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return
        fname = item["name"]
        path: Path = item["path"]
        self._on_toast(f"Uploading {fname}…")

        def _worker() -> None:
            try:
                for d in ("/user", REMOTE_FONT_DIR):
                    try:
                        lk.fs_backend.mkdir(d)
                    except Exception:
                        pass
                data = path.read_bytes()
                res = lk.push_curated(f"{REMOTE_FONT_DIR}/{fname}", data, kind="font", label=fname)
                GLib.idle_add(self._on_toast, f"Installed {fname} ({fmt_size(len(data))} · {res['speed_kbs']:.1f} KB/s)")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Font upload failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-font-install").start()

    def _remove_remote(self, remote_path: str) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return

        def _worker() -> None:
            try:
                lk.fs_backend.rm(remote_path)
                GLib.idle_add(self._on_toast, f"Removed {remote_path}")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Remove failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-rm").start()

    def _activate_english(self) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return

        def _worker() -> None:
            try:
                patched = patch_system_lang(lk.get_config_domain(SYS_DOMAIN_IDX), active=False)
                lk.set_config_domain(SYS_DOMAIN_IDX, patched)
                GLib.idle_add(self._on_toast, "Switched radio language to built-in English")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Switch to English failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-en").start()


__all__ = [
    "LanguagesView",
    "compile_toml_to_lng",
    "discover_local_fonts",
    "discover_local_lang_catalogs",
    "required_fonts_for_hint",
]
