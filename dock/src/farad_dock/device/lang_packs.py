"""Headless Farad OS language pack & bitmap font catalog discovery and compilation."""

from __future__ import annotations

import subprocess
import sys
import tomllib
from pathlib import Path
from typing import Any

from .. import REPO_ROOT

LANG_ASSETS_DIR = REPO_ROOT / "assets" / "lang"
FONT_ASSETS_DIR = REPO_ROOT / "assets" / "media"
PACK_MEDIA_SCRIPT = REPO_ROOT / "tools" / "pack_media.py"
REMOTE_LANG_DIR = "/user/lang"
REMOTE_FONT_DIR = "/user/fonts"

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
