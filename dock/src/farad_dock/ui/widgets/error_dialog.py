"""Clean Libadwaita / GTK4 error dialogs and friendly error formatting for Farad Dock."""

from __future__ import annotations

import traceback
from typing import Any


def format_friendly_error(exc: BaseException) -> tuple[str, str]:
    """Convert an exception into a concise `(headline, explanation)` pair for users."""
    if isinstance(exc, ImportError):
        return (
            "Missing Required Library",
            f"Farad Dock could not load a required component ({exc}). "
            "Check that GTK4, Libadwaita, and Python dependencies are installed.",
        )
    if isinstance(exc, PermissionError):
        return (
            "Permission Denied",
            f"{exc}. On Linux, ensure your user is in the 'dialout' or 'uucp' group to access USB serial ports.",
        )
    if isinstance(exc, FileNotFoundError):
        return (
            "File or Device Not Found",
            str(exc) or "A required file or serial device could not be found.",
        )
    if isinstance(exc, ValueError):
        return (
            "Invalid Option or Data",
            str(exc) or "One of the provided settings or values is invalid.",
        )
    msg = str(exc).strip()
    return (
        "Something Went Wrong",
        msg or f"An unexpected {type(exc).__name__} occurred.",
    )


def format_traceback(exc: BaseException) -> str:
    """Return a clean formatted traceback string for an exception."""
    return "".join(traceback.format_exception(type(exc), exc, exc.__traceback__)).strip()


def build_error_page(
    headline: str,
    message: str,
    details: str = "",
    *,
    on_copy: Any = None,
    on_close: Any = None,
    close_label: str = "Close",
) -> Any:
    """Build a reusable GNOME HIG `Adw.StatusPage` error view with optional collapsible details."""
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Adw", "1")
    from gi.repository import Adw, Gtk

    page = Adw.StatusPage(
        icon_name="dialog-error-symbolic",
        title=headline,
        description=message,
    )
    page.add_css_class("compact")

    box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)

    if details:
        grp = Adw.PreferencesGroup()
        exp = Adw.ExpanderRow(title="Technical Details", subtitle="View diagnostic traceback")
        exp.add_prefix(Gtk.Image(icon_name="utilities-terminal-symbolic"))

        tv = Gtk.TextView(
            editable=False,
            cursor_visible=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=8,
            bottom_margin=8,
            left_margin=10,
            right_margin=10,
        )
        tv.get_buffer().set_text(details)
        sw = Gtk.ScrolledWindow(
            child=tv,
            min_content_height=110,
            max_content_height=220,
            propagate_natural_height=True,
        )
        exp.add_row(sw)
        grp.add(exp)
        box.append(grp)

    btn_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10, halign=Gtk.Align.CENTER)
    if details and on_copy is not None:
        copy_btn = Gtk.Button(label="Copy Details")
        copy_btn.add_css_class("pill")
        copy_btn.connect("clicked", lambda _b: on_copy(copy_btn))
        btn_row.append(copy_btn)
    if on_close is not None:
        close_btn = Gtk.Button(label=close_label)
        close_btn.add_css_class("pill")
        close_btn.add_css_class("suggested-action")
        close_btn.connect("clicked", lambda _b: on_close())
        btn_row.append(close_btn)
    if btn_row.get_first_child() is not None:
        box.append(btn_row)

    page.set_child(Adw.Clamp(maximum_size=520, child=box))
    return page


def show_runtime_error_dialog(win: Any, headline: str, message: str, details: str = "") -> None:
    """Present a clean, non-fatal Libadwaita error dialog attached to `win`."""
    import gi

    gi.require_version("Gtk", "4.0")
    gi.require_version("Gdk", "4.0")
    gi.require_version("Adw", "1")
    from gi.repository import Adw, Gdk, Gtk

    dlg = Adw.Dialog(title="Farad Dock", content_width=480)
    tv = Adw.ToolbarView()
    tv.add_top_bar(Adw.HeaderBar())

    def _copy(btn: Gtk.Button) -> None:
        disp = Gdk.Display.get_default()
        if disp is not None:
            disp.get_clipboard().set(details)
            btn.set_label("Copied")
            btn.set_sensitive(False)

    tv.set_content(
        build_error_page(
            headline,
            message,
            details,
            on_copy=_copy if details else None,
            on_close=dlg.close,
        )
    )
    dlg.set_child(tv)
    dlg.present(win)


def show_fatal_error_dialog(
    headline: str,
    message: str,
    details: str = "",
    *,
    app_id: str = "org.farad.Dock.Error",
) -> bool:
    """Show a standalone Libadwaita error window when Dock fails before its main UI is ready.

    Returns True if the dialog was presented, or False if GTK4/display could not be initialized.
    """
    try:
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Gdk", "4.0")
        gi.require_version("Adw", "1")
        from gi.repository import Adw, Gdk, Gio, Gtk
    except Exception:
        return False

    try:
        disp = Gdk.Display.get_default()
        if disp is None and not Gtk.init_check():
            return False

        class _ErrorApp(Adw.Application):
            def __init__(self) -> None:
                super().__init__(application_id=app_id, flags=Gio.ApplicationFlags.NON_UNIQUE)

            def do_activate(self) -> None:
                win = Adw.ApplicationWindow(application=self, title="Farad Dock")
                win.set_default_size(520, -1)
                win.set_resizable(False)
                tv = Adw.ToolbarView()
                tv.add_top_bar(Adw.HeaderBar())

                def _copy(btn: Gtk.Button) -> None:
                    d = Gdk.Display.get_default()
                    if d is not None:
                        d.get_clipboard().set(details)
                        btn.set_label("Copied")
                        btn.set_sensitive(False)

                tv.set_content(
                    build_error_page(
                        headline,
                        message,
                        details,
                        on_copy=_copy if details else None,
                        on_close=self.quit,
                        close_label="Quit",
                    )
                )
                win.set_content(tv)
                win.present()

        _ErrorApp().run([])
        return True
    except Exception:
        return False
