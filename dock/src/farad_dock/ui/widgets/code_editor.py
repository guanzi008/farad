"""Native GTK4 + GtkSourceView 5 Code Editor widget with syntax highlighting & Adwaita themes."""

from __future__ import annotations

import re
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gtk  # noqa: E402

try:
    gi.require_version("GtkSource", "5")
    from gi.repository import GtkSource  # noqa: E402

    HAS_GTKSOURCE = True
except (ImportError, ValueError):
    GtkSource = None  # type: ignore[assignment]
    HAS_GTKSOURCE = False


_EXT_TO_LANG: dict[str, str] = {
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

TEXT_EDITABLE_EXTENSIONS: frozenset[str] = frozenset(_EXT_TO_LANG.keys()) | frozenset({".txt", ".log", ".csv"})


def detect_source_language(filename: str) -> str | None:
    """Map a filename or path to a GtkSourceView language ID (e.g. 'lua', 'toml', 'rust')."""
    ext = Path(filename).suffix.lower()
    return _EXT_TO_LANG.get(ext)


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
        # Strip comments and string literals while tracking unclosed quotes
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

        line_code = "".join(cleaned)
        tokens = word_re.findall(line_code)
        j = 0
        while j < len(tokens):
            tok = tokens[j]
            if tok in ("if", "function", "for", "while"):
                block_stack.append((tok, lineno))
            elif tok == "repeat":
                block_stack.append(("repeat", lineno))
            elif tok == "do":
                # Standalone `do ... end` (not attached to `for`/`while` on same line)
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
            j += 1

    for opener, ln in paren_stack:
        errors.append(f"Line {ln}: unclosed '{opener}'")
    for opener, ln in block_stack:
        closer = "until" if opener == "repeat" else "end"
        errors.append(f"Line {ln}: '{opener}' missing matching '{closer}'")
    return errors


def _pick_style_scheme(dark: bool) -> Any:
    if not HAS_GTKSOURCE or GtkSource is None:
        return None
    mgr = GtkSource.StyleSchemeManager.get_default()
    candidates = ("Adwaita-dark", "oblivion", "cobalt", "classic-dark") if dark else ("Adwaita", "classic", "tango")
    for name in candidates:
        scheme = mgr.get_scheme(name)
        if scheme is not None:
            return scheme
    return None


class CodeEditor(Gtk.Box):
    """Reusable GNOME Text Editor-style GtkSourceView 5 editor with syntax highlighting & search."""

    def __init__(
        self,
        *,
        language: str | None = "lua",
        on_changed: Callable[[], None] | None = None,
        on_save: Callable[[], None] | None = None,
    ) -> None:
        super().__init__(orientation=Gtk.Orientation.VERTICAL, spacing=0, hexpand=True, vexpand=True)
        self._on_changed = on_changed
        self._on_save = on_save
        self._modified = False
        self._suppress_change = False
        self._lang_id: str | None = language

        # Search bar (Ctrl+F)
        search_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self._search_entry = Gtk.SearchEntry(placeholder_text="Find in file…", hexpand=True)
        self._search_prev = Gtk.Button(icon_name="go-up-symbolic", tooltip_text="Previous Match")
        self._search_prev.add_css_class("flat")
        self._search_next = Gtk.Button(icon_name="go-down-symbolic", tooltip_text="Next Match")
        self._search_next.add_css_class("flat")
        search_box.append(self._search_entry)
        search_box.append(self._search_prev)
        search_box.append(self._search_next)
        self.search_bar = Gtk.SearchBar(child=search_box, show_close_button=True)
        self.search_bar.connect_entry(self._search_entry)
        self.append(self.search_bar)

        # Source buffer & view
        if HAS_GTKSOURCE and GtkSource is not None:
            self.buffer: Any = GtkSource.Buffer()
            self.buffer.set_highlight_syntax(True)
            self.buffer.set_highlight_matching_brackets(True)
            self.view: Any = GtkSource.View.new_with_buffer(self.buffer)
            self.view.set_show_line_numbers(True)
            self.view.set_highlight_current_line(True)
            self.view.set_auto_indent(True)
            self.view.set_indent_on_tab(True)
            self.view.set_insert_spaces_instead_of_tabs(True)
            self.view.set_tab_width(2)
            self.view.set_smart_backspace(True)
            self._search_settings = GtkSource.SearchSettings()
            self._search_settings.set_wrap_around(True)
            self._search_ctx = GtkSource.SearchContext.new(self.buffer, self._search_settings)
            self._search_entry.connect("search-changed", self._on_search_changed)
            self._search_entry.connect("activate", lambda _e: self._find_next())
            self._search_next.connect("clicked", lambda _b: self._find_next())
            self._search_prev.connect("clicked", lambda _b: self._find_prev())
        else:
            self.buffer = Gtk.TextBuffer()
            self.view = Gtk.TextView.new_with_buffer(self.buffer)
            self._search_settings = None
            self._search_ctx = None

        self.view.set_monospace(True)
        self.view.set_top_margin(8)
        self.view.set_bottom_margin(8)
        self.view.set_left_margin(10)
        self.view.set_right_margin(10)
        self.view.add_css_class("farad-code-editor")

        scroll = Gtk.ScrolledWindow(hexpand=True, vexpand=True)
        scroll.set_child(self.view)
        self.append(scroll)

        # Clean flat status bar (no pill clutter)
        self.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        foot = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=10,
            margin_top=3,
            margin_bottom=3,
            margin_start=10,
            margin_end=6,
        )
        self._pos_lbl = Gtk.Label(label="Ln 1, Col 1", xalign=0)
        self._pos_lbl.add_css_class("caption")
        self._pos_lbl.add_css_class("dim-label")
        self._pos_lbl.add_css_class("numeric")
        foot.append(self._pos_lbl)

        self._bytes_lbl = Gtk.Label(label="0 B · UTF-8", xalign=0, hexpand=True)
        self._bytes_lbl.add_css_class("caption")
        self._bytes_lbl.add_css_class("dim-label")
        self._bytes_lbl.add_css_class("numeric")
        foot.append(self._bytes_lbl)

        # Native flat syntax language picker button
        self._lang_btn = Gtk.MenuButton(label="Lua", tooltip_text="Syntax Highlighting Language")
        self._lang_btn.add_css_class("flat")
        self._lang_btn.add_css_class("caption")
        lang_pop = Gtk.Popover()
        lang_lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        lang_lb.add_css_class("navigation-sidebar")
        for lid, lname in LANGUAGE_CHOICES:
            row = Gtk.ListBoxRow(child=Gtk.Label(label=lname, xalign=0, margin_start=6, margin_end=6, margin_top=3, margin_bottom=3))
            row._lang_id = lid  # type: ignore[attr-defined]
            lang_lb.append(row)
        lang_lb.connect("row-activated", lambda _lb, r: (lang_pop.popdown(), self.set_language(r._lang_id)))
        lang_pop.set_child(lang_lb)
        self._lang_btn.set_popover(lang_pop)
        foot.append(self._lang_btn)
        self.append(foot)

        # Bindings & theme tracking
        self.buffer.connect("changed", self._handle_buffer_changed)
        self.buffer.connect("notify::cursor-position", lambda *_a: self._update_status())

        kc = Gtk.EventControllerKey()
        kc.connect("key-pressed", self._on_key)
        self.view.add_controller(kc)

        sm = Adw.StyleManager.get_default()
        sm.connect("notify::dark", lambda s, _p: self.sync_theme(s.get_dark()))
        self.sync_theme(sm.get_dark())
        self.set_language(language)
        self._update_status()

    def sync_theme(self, dark: bool) -> None:
        if HAS_GTKSOURCE and hasattr(self.buffer, "set_style_scheme"):
            scheme = _pick_style_scheme(dark)
            if scheme is not None:
                self.buffer.set_style_scheme(scheme)

    def set_language(self, lang_id: str | None) -> None:
        self._lang_id = lang_id
        if HAS_GTKSOURCE and GtkSource is not None:
            lm = GtkSource.LanguageManager.get_default()
            lang = lm.get_language(lang_id) if lang_id else None
            self.buffer.set_language(lang)
            self._lang_btn.set_label(lang.get_name() if lang is not None else "Plain Text")
        else:
            self._lang_btn.set_label(lang_id.upper() if lang_id else "Plain Text")

    def set_language_for_filename(self, filename: str) -> None:
        self.set_language(detect_source_language(filename))

    def get_text(self) -> str:
        start, end = self.buffer.get_bounds()
        return self.buffer.get_text(start, end, True)

    def set_text(self, text: str, *, mark_clean: bool = True) -> None:
        self._suppress_change = True
        try:
            self.buffer.set_text(text)
            if mark_clean:
                self._modified = False
        finally:
            self._suppress_change = False
        self._update_status()

    def insert_snippet(self, snippet: str) -> None:
        """Insert a snippet at the cursor; optional '\\x01' marks final cursor offset."""
        cursor_pos = snippet.find("\x01")
        clean = snippet.replace("\x01", "")
        self.buffer.insert_at_cursor(clean)
        if cursor_pos >= 0:
            back = len(clean) - cursor_pos
            if back > 0:
                it = self.buffer.get_iter_at_mark(self.buffer.get_insert())
                it.backward_chars(back)
                self.buffer.place_cursor(it)
        self.view.grab_focus()

    @property
    def modified(self) -> bool:
        return self._modified

    def mark_saved(self) -> None:
        self._modified = False
        self._update_status()

    def _handle_buffer_changed(self, _buf: Any) -> None:
        if not self._suppress_change:
            self._modified = True
            if self._on_changed is not None:
                self._on_changed()
        self._update_status()

    def _update_status(self) -> None:
        it = self.buffer.get_iter_at_mark(self.buffer.get_insert())
        line = it.get_line() + 1
        col = it.get_line_offset() + 1
        n_bytes = len(self.get_text().encode("utf-8"))
        self._pos_lbl.set_text(f"Ln {line}, Col {col}")
        self._bytes_lbl.set_text(f"{n_bytes:,} B · UTF-8" + (" · Modified" if self._modified else ""))

    def _on_key(self, _c: Any, keyval: int, _kc: int, state: Any) -> bool:
        ctrl = bool(state & Gdk.ModifierType.CONTROL_MASK)
        if ctrl and keyval in (Gdk.KEY_f, Gdk.KEY_F):
            self.search_bar.set_search_mode(True)
            self._search_entry.grab_focus()
            return True
        if ctrl and keyval in (Gdk.KEY_s, Gdk.KEY_S) and self._on_save is not None:
            self._on_save()
            return True
        return False

    def _on_search_changed(self, entry: Any) -> None:
        if self._search_settings is not None:
            self._search_settings.set_search_text(entry.get_text() or None)

    def _find_next(self) -> None:
        if self._search_ctx is None:
            return
        it = self.buffer.get_iter_at_mark(self.buffer.get_insert())
        it.forward_char()
        found, s, e, _wrap = self._search_ctx.forward(it)
        if found:
            self.buffer.select_range(s, e)
            self.view.scroll_to_iter(s, 0.2, False, 0.0, 0.0)

    def _find_prev(self) -> None:
        if self._search_ctx is None:
            return
        it = self.buffer.get_iter_at_mark(self.buffer.get_insert())
        found, s, e, _wrap = self._search_ctx.backward(it)
        if found:
            self.buffer.select_range(s, e)
            self.view.scroll_to_iter(s, 0.2, False, 0.0, 0.0)


def show_code_editor_dialog(
    win: Adw.ApplicationWindow,
    title: str,
    filename: str,
    initial_text: str,
    *,
    read_only: bool = False,
    on_save: Callable[[str], None] | None = None,
) -> None:
    """Present a standalone GNOME HIG modal Code Editor dialog for any remote or local text file."""
    dlg = Adw.Dialog(title=title, content_width=760, content_height=560)
    tb = Adw.ToolbarView()
    hdr = Adw.HeaderBar()

    def _do_save() -> None:
        if read_only or on_save is None:
            return
        on_save(editor.get_text())
        editor.mark_saved()
        save_btn.set_sensitive(False)

    editor = CodeEditor(
        language=detect_source_language(filename),
        on_changed=lambda: save_btn.set_sensitive(not read_only and on_save is not None),
        on_save=_do_save,
    )
    editor.set_text(initial_text, mark_clean=True)
    editor.view.set_editable(not read_only)

    save_btn = Gtk.Button(label="Save", sensitive=False, visible=(not read_only and on_save is not None))
    save_btn.add_css_class("suggested-action")
    save_btn.connect("clicked", lambda _b: _do_save())
    hdr.pack_end(save_btn)

    search_btn = Gtk.ToggleButton(icon_name="system-search-symbolic", tooltip_text="Find (Ctrl+F)")
    search_btn.add_css_class("flat")
    search_btn.bind_property("active", editor.search_bar, "search-mode-enabled", 2)
    hdr.pack_start(search_btn)

    tb.add_top_bar(hdr)
    tb.set_content(editor)
    dlg.set_child(tb)
    dlg.present(win)
    editor.view.grab_focus()
