"""Languages & Fonts View: Farad OS localization partner for `/user/lang/*.lng` & `/user/fonts/*.fnt`."""

from __future__ import annotations

import subprocess
import sys
import tempfile
import threading
import tomllib
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ... import REPO_ROOT
from ..runtime import DockRuntime
from ..widgets.util import fmt_size

LANG_ASSETS_DIR = REPO_ROOT / "assets" / "lang"
FONT_ASSETS_DIR = REPO_ROOT / "assets" / "media"
PACK_MEDIA_SCRIPT = REPO_ROOT / "tools" / "pack_media.py"
REMOTE_LANG_DIR = "/user/lang"
REMOTE_FONT_DIR = "/user/fonts"
REMOTE_ACTIVE_LANG = "/sys/lang.active"

# SystemConfig offsets (`src/firmware/src/config/system.rs`)
_SYS_DOMAIN_IDX = 3
_SYS_OFF_LANG_ACTIVE = 5
_SYS_OFF_LANG_PATH = 44
_SYS_LEN_LANG_PATH = 32

# Companion font bitmask (`tools/pack_media.py` & `src/firmware/src/services/lang.rs`)
LANG_FONT_TINY5 = 1 << 0
LANG_FONT_CJK_JA = 1 << 1
LANG_FONT_CJK_ZH = 1 << 2


def required_fonts_for_hint(font_hint: int) -> tuple[str, ...]:
    """Decode Farad's font_hint bitmask into the required `/user/fonts/*.fnt` filenames."""
    fonts: list[str] = []
    if font_hint & LANG_FONT_TINY5:
        fonts.append("tiny5.fnt")
    if font_hint & LANG_FONT_CJK_JA:
        fonts.append("cjk_ja.fnt")
    if font_hint & LANG_FONT_CJK_ZH:
        fonts.append("cjk_zh.fnt")
    return tuple(fonts)


def discover_local_lang_catalogs(lang_dir: Path | None = None) -> list[dict[str, Any]]:
    """Scan `assets/lang/*.toml` and return parsed metadata, string counts & companion fonts."""
    base = lang_dir or LANG_ASSETS_DIR
    if not base.is_dir():
        return []
    out: list[dict[str, Any]] = []
    for p in sorted(base.glob("*.toml")):
        try:
            data = tomllib.loads(p.read_text(encoding="utf-8"))
        except Exception:
            continue
        meta = data.get("meta", {}) if isinstance(data, dict) else {}
        strings = data.get("strings", {}) if isinstance(data, dict) else {}
        code = str(meta.get("code") or p.stem).strip()
        font_hint = int(meta.get("font_hint", LANG_FONT_TINY5))
        fonts = required_fonts_for_hint(font_hint)
        out.append(
            {
                "code": code,
                "name": str(meta.get("name") or code.upper()),
                "ascii": str(meta.get("ascii") or code.upper()),
                "font_hint": font_hint,
                "fonts": fonts,
                "font_label": ", ".join(fonts) if fonts else "Built-in ASCII",
                "string_count": len(strings) if isinstance(strings, dict) else 0,
                "path": p,
            }
        )
    return out


def discover_local_fonts(media_dir: Path | None = None) -> list[dict[str, Any]]:
    """Scan `assets/media/*.fnt` for compiled bitmap font packs."""
    base = media_dir or FONT_ASSETS_DIR
    if not base.is_dir():
        return []
    out: list[dict[str, Any]] = []
    for p in sorted(base.glob("*.fnt")):
        try:
            size = p.stat().st_size
        except OSError:
            continue
        out.append({"name": p.name, "size": size, "path": p})
    return out


def compile_toml_to_lng(toml_path: Path, out_lng: Path, *, no_bpe: bool = False) -> None:
    """Compile a Farad `.toml` language catalog into a binary `LNG1` pack via `tools/pack_media.py pack-lang`."""
    if not PACK_MEDIA_SCRIPT.is_file():
        raise FileNotFoundError(f"pack_media.py not found at {PACK_MEDIA_SCRIPT}")
    cmd = [sys.executable, str(PACK_MEDIA_SCRIPT), "pack-lang"]
    if no_bpe:
        cmd.append("--no-bpe")
    cmd.extend([str(toml_path), str(out_lng)])
    res = subprocess.run(cmd, capture_output=True, text=True, timeout=30)
    if res.returncode != 0:
        lines = [ln.strip() for ln in (res.stderr or res.stdout or "").splitlines() if ln.strip()]
        msg = lines[-1] if lines else f"exit {res.returncode}"
        raise RuntimeError(f"pack_media pack-lang failed: {msg}")


class LanguagesView:
    """Clean GNOME HIG partner for Farad OS language packs (`/user/lang/*.lng`) and bitmap fonts (`/user/fonts/*.fnt`)."""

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
            try:
                for e in be.ls(REMOTE_LANG_DIR):
                    if not e.get("is_dir"):
                        langs[str(e["name"])] = int(e.get("size", 0))
            except Exception:
                pass
            try:
                for e in be.ls(REMOTE_FONT_DIR):
                    if not e.get("is_dir"):
                        fonts[str(e["name"])] = int(e.get("size", 0))
            except Exception:
                pass
            try:
                raw_sys = lk.get_config_domain(_SYS_DOMAIN_IDX)
                if len(raw_sys) >= _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH and raw_sys[_SYS_OFF_LANG_ACTIVE] != 0:
                    active_path = (
                        raw_sys[_SYS_OFF_LANG_PATH : _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH]
                        .split(b"\x00", 1)[0]
                        .decode("ascii", errors="ignore")
                    )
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
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(fname),
                subtitle=GLib.markup_escape_text(sub),
            )
            row.add_prefix(Gtk.Image.new_from_icon_name("font-x-generic-symbolic"))
            btn = Gtk.Button(
                label="Update" if inst_sz is not None else "Install",
                valign=Gtk.Align.CENTER,
                sensitive=writable,
            )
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
                    out_flat = Path(td) / f"{code}.flat.lng"
                    compile_toml_to_lng(toml_path, out_lng, no_bpe=False)
                    compile_toml_to_lng(toml_path, out_flat, no_bpe=True)
                    data = out_lng.read_bytes()
                    flat_data = out_flat.read_bytes()
                # Ensure target directories exist on fresh KernFS images
                for d in ("/user", REMOTE_LANG_DIR, REMOTE_FONT_DIR, "/sys"):
                    try:
                        lk.fs_backend.mkdir(d)
                    except Exception:
                        pass
                # 1. Install compact BPE pack in /user/lang/<code>.lng (for lang.mod & full i18n)
                lk.push_curated(remote_path, data, kind="lang", label=f"{code}.lng")
                # 2. Materialize flat uncompressed LNG1 to /sys/lang.active (for lean default firmware!)
                with lk.lock:
                    if lk.client is not None:
                        lk.client.push_bytes(flat_data, REMOTE_ACTIVE_LANG, quiet=True)
                # 3. Install all required companion fonts from the bitmask if missing
                for fnt in fonts:
                    if fnt not in self._installed_fonts:
                        local_fnt = FONT_ASSETS_DIR / fnt
                        if local_fnt.is_file():
                            lk.push_curated(f"{REMOTE_FONT_DIR}/{fnt}", local_fnt.read_bytes(), kind="font", label=fnt)
                # 4. Activate live in SystemConfig (domain 3) -> triggers HW_DIRTY_SYSTEM -> reload_os()
                raw_sys = bytearray(lk.get_config_domain(_SYS_DOMAIN_IDX))
                if len(raw_sys) >= _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH:
                    raw_sys[_SYS_OFF_LANG_ACTIVE] = 1
                    enc = remote_path.encode("ascii")[: _SYS_LEN_LANG_PATH - 1].ljust(_SYS_LEN_LANG_PATH, b"\x00")
                    raw_sys[_SYS_OFF_LANG_PATH : _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH] = enc
                    lk.set_config_domain(_SYS_DOMAIN_IDX, bytes(raw_sys))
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
                raw_sys = bytearray(lk.get_config_domain(_SYS_DOMAIN_IDX))
                if len(raw_sys) >= _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH:
                    raw_sys[_SYS_OFF_LANG_ACTIVE] = 0
                    raw_sys[_SYS_OFF_LANG_PATH : _SYS_OFF_LANG_PATH + _SYS_LEN_LANG_PATH] = bytes(_SYS_LEN_LANG_PATH)
                    lk.set_config_domain(_SYS_DOMAIN_IDX, bytes(raw_sys))
                try:
                    lk.fs_backend.rm(REMOTE_ACTIVE_LANG)
                except Exception:
                    pass
                GLib.idle_add(self._on_toast, "Switched radio language to built-in English")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Switch to English failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-en").start()
