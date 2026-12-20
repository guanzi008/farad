"""Headless Lua/code language detection, offline Lua syntax linter & Farad `scripts.pkg` templates."""

from __future__ import annotations

import re
from pathlib import Path

EXT_TO_LANG: dict[str, str] = {
    ".lua": "lua",
    ".luau": "lua",
    ".toml": "toml",
    ".json": "json",
    ".c": "c",
    ".h": "chdr",
    ".cpp": "cpp",
    ".rs": "rust",
    ".py": "python3",
    ".sh": "sh",
    ".md": "markdown",
    ".xml": "xml",
    ".yaml": "yaml",
    ".yml": "yaml",
    ".ini": "ini",
    ".cfg": "ini",
    ".css": "css",
    ".js": "js",
    ".ts": "typescript",
    ".zig": "c",
}

LANGUAGE_CHOICES: tuple[tuple[str | None, str], ...] = (
    ("lua", "Lua"),
    ("toml", "TOML"),
    ("json", "JSON"),
    ("rust", "Rust"),
    ("c", "C"),
    ("python3", "Python"),
    ("sh", "Shell"),
    ("markdown", "Markdown"),
    (None, "Plain Text"),
)

TEXT_EDITABLE_EXTENSIONS: frozenset[str] = frozenset(EXT_TO_LANG.keys()) | frozenset({".txt", ".log", ".csv"})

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


def detect_source_language(filename: str) -> str | None:
    """Map a filename or path to a GtkSourceView language ID (e.g. 'lua', 'toml', 'rust')."""
    return EXT_TO_LANG.get(Path(filename).suffix.lower())


def is_text_editable(filename: str) -> bool:
    """Return True if a file extension is suitable for opening in the Code Editor."""
    return Path(filename).suffix.lower() in TEXT_EDITABLE_EXTENSIONS


def lint_lua_source(source: str) -> list[str]:
    """Lightweight offline Lua syntax sanity check (unclosed strings, parens, and block/end balance)."""
    errors: list[str] = []
    block_stack: list[tuple[str, int]] = []
    paren_stack: list[tuple[str, int]] = []
    pairs = {"(": ")", "[": "]", "{": "}"}
    closers = {")": "(", "]": "[", "}": "{"}
    word_re = re.compile(r"\b(?:function|if|for|while|repeat|do|then|end|until)\b")

    for lineno, raw_line in enumerate(source.splitlines(), start=1):
        cleaned: list[str] = []
        i, n = 0, len(raw_line)
        while i < n:
            ch = raw_line[i]
            if ch == "-" and i + 1 < n and raw_line[i + 1] == "-":
                break
            if ch in ('"', "'"):
                q = ch
                i += 1
                closed = False
                while i < n:
                    if raw_line[i] == "\\" and i + 1 < n:
                        i += 2
                        continue
                    if raw_line[i] == q:
                        closed = True
                        i += 1
                        break
                    i += 1
                if not closed:
                    errors.append(f"Line {lineno}: unclosed string literal")
                cleaned.append(" ")
                continue
            if ch in pairs:
                paren_stack.append((ch, lineno))
            elif ch in closers:
                if not paren_stack or paren_stack[-1][0] != closers[ch]:
                    errors.append(f"Line {lineno}: unexpected '{ch}'")
                else:
                    paren_stack.pop()
            cleaned.append(ch)
            i += 1

        tokens = word_re.findall("".join(cleaned))
        for j, tok in enumerate(tokens):
            if tok in ("if", "function", "for", "while", "repeat"):
                block_stack.append((tok, lineno))
            elif tok == "do":
                if not (j > 0 and tokens[j - 1] in ("for", "while")):
                    if not (block_stack and block_stack[-1][0] in ("for", "while") and block_stack[-1][1] == lineno):
                        block_stack.append(("do", lineno))
            elif tok == "end":
                if not block_stack or block_stack[-1][0] == "repeat":
                    errors.append(f"Line {lineno}: unexpected 'end'")
                else:
                    block_stack.pop()
            elif tok == "until":
                if not block_stack or block_stack[-1][0] != "repeat":
                    errors.append(f"Line {lineno}: 'until' without matching 'repeat'")
                else:
                    block_stack.pop()

    for opener, ln in paren_stack:
        errors.append(f"Line {ln}: unclosed '{opener}'")
    for opener, ln in block_stack:
        closer = "until" if opener == "repeat" else "end"
        errors.append(f"Line {ln}: '{opener}' missing matching '{closer}'")
    return errors
