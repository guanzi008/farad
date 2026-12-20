"""Farad Dock GTK4 + Libadwaita 1.8 Application Shell.

Native 2-pane GTK4 layout:
  • Left Pane: Full-scale interactive 3D radio handset with a GNOME HIG device connection
    popover, Mini-Dock toggle, and compact bottom hardware icon strip.
  • Right Pane: Native Adw.TabView + Adw.TabBar with a pinned non-closable Home tab,
    closable tool & plugin tabs opened from Home or the '+' tab button, and top-right
    Preferences (Dock, Plugins, OS, Security) + Primary Menu.
  • Compact Mini-Dock Mode (Ctrl+M): Floating hardware handset only.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, Gtk  # noqa: E402

from .. import APP_ID, APP_NAME, ASSETS_DIR
from ..core.events import Event
from ..core.i18n import set_language, tr
from ..core.options import DockOptions
from ..core.registry import ActionSpec, PageSpec
from ..device.keys import APP_SHORTCUTS
from ..device.link import REBOOT_BOOTLOADER, REBOOT_FIRMWARE, REBOOT_MODES, REBOOT_RECOVERY
from ..system.icons import make_radio_image, register_icon_theme_paths
from .runtime import DockRuntime
from .views import (
    AppsView,
    BackupsView,
    CaptureView,
    FilesView,
    FirmwareView,
    HardwareView,
    LanguagesView,
    OverviewView,
    RadioSettingsView,
    RadioView,
    ScriptsView,
    TerminalView,
    open_setup_wizard,
)
from .widgets.command_palette import CommandPaletteDialog
from .widgets.dialogs import show_about_dialog, show_preferences_dialog, show_shortcuts_dialog
from .widgets.error_dialog import (
    format_friendly_error,
    format_traceback,
    show_fatal_error_dialog,
    show_runtime_error_dialog,
)
from .widgets.handset_stage import HandsetStage
from .widgets.keyboard_bridge import KeyboardBridge
from .widgets.util import battery_icon_name, make_section_heading


class DockApp(Adw.Application):
    """Compact, native GTK4 + Libadwaita 1.8 tabbed shell bound to DockRuntime."""

    def __init__(self, opts: DockOptions) -> None:
        super().__init__(application_id=APP_ID, flags=Gio.ApplicationFlags.NON_UNIQUE)
        self.opts = opts
        self.runtime = DockRuntime(opts)
        self.runtime.events.set_main_dispatcher(GLib.idle_add)
        self.runtime.notifier.bind_application(self)

        self.win: Adw.ApplicationWindow | None = None
        self._page_widgets: dict[str, Gtk.Widget] = {}
        self._open_tabs: dict[str, Adw.TabPage] = {}
        self._tab_to_id: dict[Adw.TabPage, str] = {}
        self._mini_mode = opts.mini or bool(self.runtime.config.get("ui.mini_mode", False))
        self._handset_visible = bool(self.runtime.config.get("ui.show_handset", True))
        self._quitting = False
        self._updating_nav = False
        self._phone = False
        self._startup_error: BaseException | None = None
        self._error_dialog_open = False
        self._last_chrome_sig: tuple[Any, ...] | None = None

    def do_activate(self) -> None:
        if self.win is not None:
            self.win.present()
            return
        try:
            self._activate_inner()
        except Exception as exc:
            self._startup_error = exc
            try:
                self.runtime.shutdown()
            except Exception:
                pass
            if self.win is not None:
                try:
                    self.win.close()
                except Exception:
                    pass
                self.win = None
            self.quit()

    def _activate_inner(self) -> None:
        display = Gdk.Display.get_default()
        register_icon_theme_paths(display)
        Gtk.Window.set_default_icon_name(APP_ID)
        set_language(str(self.runtime.config.get("ui.language", "auto")))
        self._apply_color_scheme(str(self.runtime.config.get("ui.color_scheme", "dark")))

        # Ensure desktop launcher & hicolor SVG app icon exist so Wayland/X11 docks show the icon.
        def _ensure_desktop_icon() -> None:
            try:
                from ..system.desktop import desktop_integration_status, install_desktop_integration

                if not desktop_integration_status().get("installed"):
                    install_desktop_integration()
            except Exception:
                pass

        import threading as _threading

        _threading.Thread(target=_ensure_desktop_icon, daemon=True, name="farad-icon-install").start()

        css = Gtk.CssProvider()
        css.load_from_path(str(ASSETS_DIR / "style.css"))
        Gtk.StyleContext.add_provider_for_display(display, css, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)

        theme = Gtk.IconTheme.get_for_display(display)
        if not all(theme.has_icon(n) for n in ("computer-symbolic", "network-wireless-symbolic", "input-keyboard-symbolic")):
            Gtk.Settings.get_default().set_property("gtk-icon-theme-name", "Adwaita")

        self.win = Adw.ApplicationWindow(application=self, title=APP_NAME)
        self.win.set_icon_name(APP_ID)
        self.win.set_size_request(360, 480)
        self._shift_held = False
        mod_kc = Gtk.EventControllerKey(propagation_phase=Gtk.PropagationPhase.CAPTURE)
        mod_kc.connect("key-pressed", self._on_mod_key_press)
        mod_kc.connect("key-released", self._on_mod_key_release)
        self.win.add_controller(mod_kc)
        self.win.connect("notify::is-active", lambda w, _p: setattr(self, "_shift_held", False) if not w.is_active() else None)

        self.runtime.on_present_window = lambda: GLib.idle_add(self._present_window)
        self.runtime.on_hide_window = lambda: GLib.idle_add(lambda: (self.win.set_visible(False), False)[1])
        self.runtime.on_toggle_mini = lambda: GLib.idle_add(lambda: (self._set_mini_mode(not self._mini_mode), False)[1])
        self.runtime.mini_mode_state = lambda: self._mini_mode
        self.runtime.on_navigate_page = lambda pid: GLib.idle_add(lambda: (self._open_tab(pid), False)[1])
        self.runtime.on_quit = lambda: GLib.idle_add(self._force_quit)

        # --- Build Core Stage & Keyboard Controller ---
        self.stage = HandsetStage(
            self.runtime,
            on_toast=self._toast,
            on_drop_file=self._handle_dropped_file,
            on_toggle_keyboard=lambda: self.keyboard.toggle_chip(),
            on_record=lambda: self.capture_view.toggle_record(),
            on_snapshot=lambda: self.capture_view.save_screenshot(),
            on_open_hardware=lambda: self._open_tab("hardware"),
        )
        self.keyboard = KeyboardBridge(self.win, self.runtime, self.stage, on_toast=self._toast)

        # --- Build Core Modular Views ---
        self.overview_view = OverviewView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_open_tab=self._open_tab,
            on_confirm_reboot=self._confirm_reboot,
            on_open_setup=self._open_setup_wizard,
        )
        self.hardware_view = HardwareView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
        )
        self.radio_view = RadioView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_open_tab=self._open_tab,
        )
        self.radio_settings_view = RadioSettingsView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_open_tab=self._open_tab,
        )
        self.scripts_view = ScriptsView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
        )
        self.languages_view = LanguagesView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_edit_file=self._open_local_in_editor,
        )
        self.files_view = FilesView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
            on_edit_remote=self._open_remote_in_editor,
        )
        self.firmware_view = FirmwareView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
            on_confirm_reboot=self._confirm_reboot,
            on_progress=self._set_progress,
            on_stage_redraw=lambda: self.stage.area.queue_draw(),
            on_open_tab=self._open_tab,
        )
        self.apps_view = AppsView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
            on_progress=self._set_progress,
        )
        self.backups_view = BackupsView(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_confirm=self._confirm,
            on_progress=self._set_progress,
        )
        self.capture_view = CaptureView(
            self.win,
            self.runtime,
            self.stage,
            on_toast=self._toast,
            on_recording_changed=self._on_recording_changed,
        )
        self.terminal_view = TerminalView(self.runtime, on_toast=self._toast)

        # Handset stage always mirrors the live radio; clip scrubbing/playback lives in the Capture preview.
        self.stage.on_rec_event = self.capture_view.capture_event

        # --- Register Core Declarative Pages (organized into clean GNOME HIG domains) ---
        for spec in (
            PageSpec("overview", "Home", "go-home-symbolic", "Radio & Control", lambda: self.overview_view.widget, order=5, subtitle="Device status, identity & security"),
            PageSpec("radio", "Radio", "network-wireless-symbolic", "Radio & Control", lambda: self.radio_view.widget, order=10, subtitle="Live VFO A/B tuning, S-Meter, squelch & PTT"),
            PageSpec("radio-settings", "Settings", "preferences-system-symbolic", "Radio & Control", lambda: self.radio_settings_view.widget, order=15, subtitle="All 6 /pref/*.cfg domains (Display, Audio, Keys, System, Battery, Apps)"),
            PageSpec("scripts", "Scripts", "text-x-script-symbolic", "Content & Code", lambda: self.scripts_view.widget, order=25, subtitle="Lua code editor with syntax highlighting & /user/scripts sync"),
            PageSpec("files", "Files", "folder-symbolic", "Content & Code", lambda: self.files_view.widget, order=30, subtitle="KernFS browser, code editor, hex viewer & WebDAV"),
            PageSpec("languages", "Languages", "preferences-desktop-locale-symbolic", "Content & Code", lambda: self.languages_view.widget, order=35, subtitle="Compile & install /user/lang/*.lng packs & bitmap fonts"),
            PageSpec("apps", "Apps", "application-x-executable-symbolic", "Content & Code", lambda: self.apps_view.widget, order=38, subtitle="Install, launch & build .pkg / .mod packages"),
            PageSpec("firmware", "Flasher", "application-x-firmware-symbolic", "Device & Hardware", lambda: self.firmware_view.widget, order=40, subtitle="Firmware & bootloader flashing"),
            PageSpec("backups", "Backups", "drive-harddisk-symbolic", "Device & Hardware", lambda: self.backups_view.widget, order=45, subtitle="Snapshots & calibration backups"),
            PageSpec("hardware", "Hardware", "preferences-other-symbolic", "Device & Hardware", lambda: self.hardware_view.widget, order=48, subtitle="SWD probe, USB power & raw UART"),
            PageSpec("terminal", "Terminal", "utilities-terminal-symbolic", "Tools & Bridges", lambda: self.terminal_view.widget, order=50, subtitle="Shell & RigWire console"),
            PageSpec("capture", "Capture", "camera-photo-symbolic", "Tools & Bridges", lambda: self.capture_view.widget, order=55, subtitle="Snapshots & GIF recorder"),
        ):
            self.runtime.pages.register(spec)

        # --- Assemble Compact 2-Pane Tabbed GTK4 Shell ---
        self._build_shell()
        self._register_core_actions()

        self.runtime.start_services()
        self.runtime.pages.on_change(lambda: GLib.idle_add(lambda: (self._sync_pages(), False)[1]))
        self._sync_pages()

        # Open pinned non-closable Home tab
        self._open_tab("overview", pinned=True, reveal=False)

        # Event subscriptions
        self.runtime.events.subscribe("link.connected", lambda _e: (self._stop_connect_pulse(), self._refresh_chrome(), self._check_onboarding_banner()), main_thread=True)
        self.runtime.events.subscribe("link.disconnected", lambda _e: (self._stop_connect_pulse(), self._refresh_chrome(), self.overview_view.hide_setup_prompt()), main_thread=True)
        self.runtime.events.subscribe("link.connecting", self._on_link_connecting, main_thread=True)
        self.runtime.events.subscribe("link.error", self._on_link_error, main_thread=True)
        self.runtime.events.subscribe("link.telemetry", lambda _e: self._refresh_chrome(), main_thread=True)
        self.runtime.events.subscribe("security.changed", lambda _e: self._refresh_chrome(), main_thread=True)
        self.runtime.events.subscribe("ports.changed", self._on_ports_changed_ui, main_thread=True)
        self.runtime.events.subscribe("emulators.changed", lambda _e: (self.overview_view.rebuild_port_list() if not self.runtime.link.connected else None), main_thread=True)
        self.runtime.events.subscribe("ui.toast", lambda e: self._toast(str(e.payload.get("message", ""))), main_thread=True)
        self.runtime.events.subscribe("handset.changed", lambda _e: self._sync_window_size(), main_thread=True)

        self._connect_pulse_id: int = 0
        self.win.connect("close-request", self._on_close_request)
        self._refresh_chrome()
        self._set_mini_mode(self._mini_mode, initial=True)
        self._sync_window_size()
        self._last_emu_sig: tuple[tuple[str, int | None, str], ...] = ()
        GLib.timeout_add_seconds(3, self._poll_emulators)

        if self.opts.port:
            GLib.timeout_add(70, lambda: (self.runtime.connect_async(self.opts.port or ""), False)[1])
        elif self.runtime.auto_connect_usb and any(p.is_quansheng for p in self.runtime.port_monitor.ports):
            first_qs = next(p for p in self.runtime.port_monitor.ports if p.is_quansheng)
            GLib.timeout_add(120, lambda: (self.runtime.connect_async(first_qs.device, first_qs), False)[1])

        if not self.opts.start_hidden:
            self.win.present()

    def _build_shell(self) -> None:
        assert self.win is not None

        # === LEFT PANE: FULL-SCALE INTERACTIVE RADIO HANDSET ===
        self.left_pane = Adw.ToolbarView()
        self.left_pane.add_css_class("handset-pane")
        left_hdr = Adw.HeaderBar(show_end_title_buttons=False)
        self.left_hdr = left_hdr

        # GNOME HIG Radio Connection MenuButton
        self.switcher_btn = Gtk.MenuButton(tooltip_text="Select radio connection")
        self.switcher_btn.add_css_class("flat")
        conn_in = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        self.conn_dot = Gtk.Box(valign=Gtk.Align.CENTER)
        self.conn_dot.add_css_class("status-dot")
        self.conn_lbl = Gtk.Label(label="No Radio", ellipsize=3, max_width_chars=18)
        self.conn_lbl.add_css_class("heading")
        self.conn_kind_pill = Gtk.Label(label="", valign=Gtk.Align.CENTER, visible=False)
        self.conn_kind_pill.add_css_class("device-badge")
        self.hdr_batt_icon = Gtk.Image(icon_name="battery-missing-symbolic", visible=False)
        conn_in.append(self.conn_dot)
        conn_in.append(self.conn_lbl)
        conn_in.append(self.conn_kind_pill)
        conn_in.append(self.hdr_batt_icon)
        conn_in.append(Gtk.Image.new_from_icon_name("pan-down-symbolic"))
        self.switcher_btn.set_child(conn_in)
        self.switcher_popover = Gtk.Popover()
        self.switcher_popover.add_css_class("device-popover")
        self.switcher_popover.connect("show", lambda _p: self._rebuild_device_popover())
        self.switcher_btn.set_popover(self.switcher_popover)
        left_hdr.set_title_widget(self.switcher_btn)

        self.mini_btn = Gtk.ToggleButton(icon_name="view-restore-symbolic", tooltip_text="Mini-Dock Mode (Ctrl+M)")
        self.mini_btn.connect("toggled", lambda b: None if self._updating_nav else self._set_mini_mode(b.get_active()))
        left_hdr.pack_end(self.mini_btn)

        self.left_pane.add_top_bar(left_hdr)
        self.left_stage_slot = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, vexpand=True)
        self.left_stage_slot.append(self.stage)
        self.left_pane.set_content(self.left_stage_slot)

        # === RIGHT PANE: LEFT-ALIGNED TOP TABS + CLEAN HAMBURGER MENU ON TOP RIGHT ===
        ws_view = Adw.ToolbarView()
        ws_view.set_hexpand(True)

        self.tab_view = Adw.TabView(hexpand=True, vexpand=True)
        self.tab_view.connect("close-page", self._on_tab_close_request)

        # Full-width top TabBar: fixed-width tabs starting flush-left across the whole top bar
        self.tab_bar = Adw.TabBar(view=self.tab_view, autohide=False, expand_tabs=False, hexpand=True)
        self.tab_bar.add_css_class("inline")

        # Native '+' New Tab launcher (quick access to Integrations, Tables, Hardware, etc., online or offline)
        self.new_tab_btn = Gtk.MenuButton(icon_name="tab-new-symbolic", tooltip_text="Open Tool Tab")
        self.new_tab_btn.add_css_class("flat")
        self.new_tab_popover = Gtk.Popover()
        self.new_tab_btn.set_popover(self.new_tab_popover)
        self.tab_bar.set_end_action_widget(self.new_tab_btn)

        # Only the primary hamburger menu + native window controls on the top right
        menu_b = Gtk.MenuButton(icon_name="open-menu-symbolic", primary=True, tooltip_text="Main Menu")
        menu_b.add_css_class("flat")
        menu_b.update_property([Gtk.AccessibleProperty.LABEL], ["Main Menu"])
        menu_b.set_menu_model(self._build_primary_menu())

        self.hdr_rec_dot = Gtk.Box(valign=Gtk.Align.CENTER, visible=False, tooltip_text="Recording GIF")
        self.hdr_rec_dot.add_css_class("status-dot")
        self.hdr_rec_dot.add_css_class("rec")

        # Phone header (Phosh / narrow): tab overview button + active page title replace the inline TabBar
        self.phone_tab_btn = Adw.TabButton(view=self.tab_view, action_name="overview.open", visible=False, margin_start=6, valign=Gtk.Align.CENTER)
        self.phone_tab_btn.set_tooltip_text("Show Tabs")
        self.phone_title = Adw.WindowTitle(title="Home", hexpand=True, visible=False)
        self.phone_new_tab_btn = Gtk.MenuButton(icon_name="tab-new-symbolic", tooltip_text="Open Tool Tab", visible=False)
        self.phone_new_tab_btn.add_css_class("flat")
        self.phone_new_tab_popover = Gtk.Popover()
        self.phone_new_tab_btn.set_popover(self.phone_new_tab_popover)
        self.tab_view.connect("notify::selected-page", lambda tv, _p: self.phone_title.set_title(tv.get_selected_page().get_title() if tv.get_selected_page() else ""))

        end_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER, margin_start=4, margin_end=6)
        end_box.append(self.hdr_rec_dot)
        end_box.append(self.phone_new_tab_btn)
        end_box.append(menu_b)
        end_box.append(Gtk.WindowControls(side=Gtk.PackType.END))

        top_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, hexpand=True)
        top_row.add_css_class("top-tab-header")
        top_row.append(self.phone_tab_btn)
        top_row.append(self.phone_title)
        top_row.append(self.tab_bar)
        top_row.append(end_box)
        self.ws_hdr = Gtk.WindowHandle(child=top_row)

        # Contextual Banner + Progress Bar
        self.dfu_banner = Adw.Banner(revealed=False, button_label="Flash…")
        self.dfu_banner.connect("button-clicked", lambda _b: self._open_tab("firmware"))
        self.op_prog = Gtk.ProgressBar(show_text=True, visible=False, margin_start=12, margin_end=12, margin_top=6)

        ws_body = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, vexpand=True)
        ws_body.append(self.dfu_banner)
        ws_body.append(self.op_prog)
        ws_body.append(self.tab_view)

        ws_view.add_top_bar(self.ws_hdr)
        ws_view.set_content(ws_body)

        # Clean 2-Pane Split: Left Big Radio + Right Native Tabbed Workspace
        self.tab_overview = Adw.TabOverview(view=self.tab_view, child=ws_view, enable_new_tab=False, hexpand=True)
        self.full_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, hexpand=True, vexpand=True)
        self.full_box.append(self.left_pane)
        self.full_box.append(self.tab_overview)

        # Phone navigation (Phosh / narrow windows): bottom view switcher flips between Radio and Tools.
        # The view stack only holds empty placeholders; the switcher drives pane visibility so no
        # widget is ever reparented during breakpoint allocation.
        self.phone_pages = Adw.ViewStack()
        self.phone_pages.add_titled_with_icon(Gtk.Box(), "radio", "Radio", "org.farad.Dock-symbolic")
        self.phone_pages.add_titled_with_icon(Gtk.Box(), "tools", "Tools", "view-grid-symbolic")
        self.phone_pages.connect("notify::visible-child-name", lambda *_a: self._sync_layout())
        self.phone_switcher = Adw.ViewSwitcherBar(stack=self.phone_pages, reveal=False)
        full_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, vexpand=True)
        full_wrap.append(self.full_box)
        full_wrap.append(self.phone_switcher)

        # Compact Mini-Dock Mode
        self.mini_box = Adw.ToolbarView()
        mini_hdr = Adw.HeaderBar()
        self.mini_title = Adw.WindowTitle(title=APP_NAME, subtitle="Mini-Dock")
        mini_hdr.set_title_widget(self.mini_title)
        expand_btn = Gtk.Button(icon_name="view-fullscreen-symbolic", tooltip_text="Expand Full Dock (Ctrl+M)")
        expand_btn.connect("clicked", lambda _b: self._set_mini_mode(False))
        mini_hdr.pack_start(expand_btn)
        mini_pal = Gtk.Button(icon_name="system-search-symbolic", tooltip_text="Command Palette (Ctrl+P)")
        mini_pal.connect("clicked", lambda _b: self._show_command_palette())
        mini_hdr.pack_end(mini_pal)
        self.mini_box.add_top_bar(mini_hdr)
        self.mini_stage_slot = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True, vexpand=True)
        self.mini_box.set_content(self.mini_stage_slot)

        # Non-homogeneous: the mini page must not inherit the full 2-pane layout's minimum width.
        self.root_stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=120,
            hhomogeneous=False,
            vhomogeneous=False,
        )
        self.root_stack.add_named(full_wrap, "full")
        self.root_stack.add_named(self.mini_box, "mini")
        self.root_stack.set_visible_child_name("full")

        self.toast_overlay = Adw.ToastOverlay(child=self.root_stack)
        self.win.set_content(self.toast_overlay)

        # Adaptive breakpoint: below the 2-pane minimum switch to phone navigation
        bp = Adw.Breakpoint.new(Adw.BreakpointCondition.parse("max-width: 800sp"))
        for widget, prop, value in (
            (self.phone_switcher, "reveal", True),
            (self.tab_bar, "visible", False),
            (self.phone_tab_btn, "visible", True),
            (self.phone_title, "visible", True),
            (self.phone_new_tab_btn, "visible", True),
            (self.mini_btn, "visible", False),
            (self.left_hdr, "show-end-title-buttons", True),
        ):
            bp.add_setter(widget, prop, value)
        bp.connect("apply", lambda _b: self._set_phone_layout(True))
        bp.connect("unapply", lambda _b: self._set_phone_layout(False))
        self.win.add_breakpoint(bp)

    # =========================================================================
    # Tab Lifecycle & Page Registry
    # =========================================================================
    def _active_tab_id(self) -> str:
        page = self.tab_view.get_selected_page()
        return self._tab_to_id.get(page, "overview") if page is not None else "overview"

    def _on_tab_close_request(self, tv: Any, page: Adw.TabPage) -> bool:
        pid = self._tab_to_id.get(page)
        if pid == "overview" or page.get_pinned():
            tv.close_page_finish(page, False)
            return True
        if pid:
            self._open_tabs.pop(pid, None)
        self._tab_to_id.pop(page, None)
        tv.close_page_finish(page, True)
        return True

    def _close_active_tab(self) -> None:
        page = self.tab_view.get_selected_page()
        if page is not None and not page.get_pinned():
            self.tab_view.close_page(page)

    def _open_tab(self, page_id: str, *, pinned: bool = False, reveal: bool = True) -> None:
        if reveal and self._mini_mode:
            self._set_mini_mode(False)
        if reveal and self._phone:
            self.phone_pages.set_visible_child_name("tools")
        existing = self._open_tabs.get(page_id)
        if existing is not None:
            self.tab_view.set_selected_page(existing)
            return
        spec = self.runtime.pages.get(page_id)
        if spec is None:
            return
        widget = self._page_widgets.get(page_id)
        if widget is None:
            try:
                widget = spec.builder()
            except Exception as exc:
                widget = Adw.StatusPage(icon_name="dialog-error-symbolic", title=spec.title, description=str(exc))
            self._page_widgets[page_id] = widget

        tab = self.tab_view.append_pinned(widget) if (pinned or page_id == "overview") else self.tab_view.append(widget)
        tab.set_title(tr(spec.title))
        tab.set_icon(Gio.ThemedIcon.new(spec.icon))
        self._open_tabs[page_id] = tab
        self._tab_to_id[tab] = page_id
        self.tab_view.set_selected_page(tab)

    def _sync_pages(self) -> None:
        pages = self.runtime.pages.ordered()
        # Close tabs for removed/disabled plugin pages
        valid_ids = {p.id for p in pages}
        for pid in list(self._open_tabs.keys()):
            if pid not in valid_ids and pid != "overview":
                self.tab_view.close_page(self._open_tabs[pid])

        # Refresh Home tab's Tools launcher list & '+' new-tab popover
        self.overview_view.rebuild_tools()
        self._rebuild_new_tab_popover()

        # Register actions & Ctrl+1..9
        for i, p in enumerate(pages):
            accel = f"<Control>{i + 1}" if i < 9 else None
            self.runtime.actions.register(
                ActionSpec(
                    id=f"nav.{p.id}",
                    title=f"Open {p.title}",
                    handler=lambda pid=p.id: self._open_tab(pid),
                    category="Tabs",
                    subtitle=p.subtitle or p.section,
                    accel=accel,
                    icon=p.icon,
                )
            )
            if accel:
                self._bind_gtk_action(f"page-{i + 1}", lambda pid=p.id: self._open_tab(pid), accel)

    def _register_core_actions(self) -> None:
        handlers: dict[str, tuple[str, str, Callable[[], None], bool]] = {
            "command-palette": ("Application", "system-search-symbolic", self._show_command_palette, False),
            "type-text": ("Radio", "input-keyboard-symbolic", self.keyboard.show_type_dialog, True),
            "live-typing": ("Radio", "input-keyboard-symbolic", lambda: self.keyboard.set_live_typing(not self.keyboard.live_typing), True),
            "toggle-keyboard": ("Radio", "input-keyboard-symbolic", lambda: self.keyboard.set_enabled(not self.keyboard.enabled), False),
            "toggle-handset": ("Layout", "sidebar-show-symbolic", lambda: self._set_handset_visible(not self._handset_visible), False),
            "toggle-mini": ("Layout", "view-restore-symbolic", lambda: self._set_mini_mode(not self._mini_mode), False),
            "open-terminal": ("System", "utilities-terminal-symbolic", self._open_external_terminal, False),
            "screenshot": ("Capture", "camera-photo-symbolic", self.capture_view.save_screenshot, False),
            "toggle-record": ("Capture", "media-record-symbolic", self.capture_view.toggle_record, False),
            "preferences": ("Application", "preferences-system-symbolic", self._show_preferences, False),
            "shortcuts": ("Application", "input-keyboard-symbolic", lambda: show_shortcuts_dialog(self.win), False),
            "quit": ("Application", "application-exit-symbolic", self._force_quit, False),
        }
        self.runtime.actions.register(
            ActionSpec(
                id="setup.wizard",
                title="Set Up New Radio…",
                handler=lambda: self._open_setup_wizard(None),
                category="Hardware",
                subtitle="Guided first-time setup: detect factory radio, install Farad OS, shell, clock & apps",
                icon="starred-symbolic",
            )
        )
        self._bind_gtk_action("setup-wizard", lambda: self._open_setup_wizard(None), None)

        for name, desc, accel in APP_SHORTCUTS:
            cat, icon, fn, mut = handlers[name]
            self._bind_gtk_action(name, fn, accel)
            self.runtime.actions.register(
                ActionSpec(id=name, title=desc, handler=fn, category=cat, accel=accel, icon=icon, mutates=mut)
            )

        self._bind_gtk_action("close-tab", self._close_active_tab, "<Control>w")
        self.runtime.actions.register(
            ActionSpec(id="close-tab", title="Close Active Tab", handler=self._close_active_tab, category="Tabs", accel="<Control>w", icon="window-close-symbolic")
        )

        extra_actions: list[tuple[str, str, str, str, Callable[[], None], bool]] = [
            ("connect-emu", "Connect Hardware Emulator", "Radio", "computer-symbolic", lambda: self.runtime.connect_or_start_emulator_async(), True),
            ("disconnect", "Disconnect Radio", "Radio", "media-eject-symbolic", lambda: self.runtime.link.disconnect(), True),
            ("paste-radio", "Paste Clipboard to Radio (UTF-8)", "Radio", "edit-paste-symbolic", self.keyboard.paste_clipboard_to_radio, True),
            ("sync-clock", "Synchronize Radio Clock (RTC)", "Radio", "preferences-system-time-symbolic", self._sync_clock_action, True),
            ("mount-drive", "Mount / Unmount Radio Drive", "Files", "drive-harddisk-symbolic", self._toggle_mount_from_palette, True),
            ("reboot", "Restart Radio", "Hardware", "system-reboot-symbolic", lambda: self._confirm_reboot(REBOOT_FIRMWARE), True),
            ("reboot-recovery", "Restart into Safe Recovery", "Hardware", "applications-engineering-symbolic", lambda: self._confirm_reboot(REBOOT_RECOVERY), True),
            ("reboot-bootloader", "Restart into Bootloader", "Hardware", "application-x-firmware-symbolic", lambda: self._confirm_reboot(REBOOT_BOOTLOADER), True),
            ("toggle-safe-mode", "Toggle Safe Mode", "Safety", "security-high-symbolic", self._toggle_safe_mode, False),
            ("about", "About Farad Dock", "Application", "help-about-symbolic", lambda: show_about_dialog(self.win), False),
        ]
        for aid, title, cat, icon, fn, mut in extra_actions:
            self._bind_gtk_action(aid, fn, None)
            self.runtime.actions.register(ActionSpec(id=aid, title=title, handler=fn, category=cat, icon=icon, mutates=mut))

    def _bind_gtk_action(self, name: str, cb: Callable[[], None], accel: str | None) -> None:
        if self.lookup_action(name) is None:
            act = Gio.SimpleAction.new(name, None)
            act.connect("activate", lambda _a, _p: cb())
            self.add_action(act)
        if accel:
            self.set_accels_for_action(f"app.{name}", [accel])

    def _build_primary_menu(self) -> Gio.Menu:
        menu = Gio.Menu()
        s1 = Gio.Menu()
        s1.append("Command Palette…", "app.command-palette")
        s1.append("Type Text on Radio…", "app.type-text")
        s1.append("Open External Terminal", "app.open-terminal")
        menu.append_section(None, s1)

        s2 = Gio.Menu()
        s2.append("Set Up New Radio…", "app.setup-wizard")
        s2.append("Restart Radio", "app.reboot")
        s2.append("Safe Recovery", "app.reboot-recovery")
        s2.append("Enter Bootloader", "app.reboot-bootloader")
        menu.append_section("Hardware", s2)

        s3 = Gio.Menu()
        s3.append("Preferences", "app.preferences")
        s3.append("Keyboard Shortcuts", "app.shortcuts")
        s3.append("About Farad Dock", "app.about")
        s3.append("Quit", "app.quit")
        menu.append_section(None, s3)
        return menu

    # =========================================================================
    # GNOME HIG Device Connection Popover
    # =========================================================================
    def _rebuild_device_popover(self) -> None:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10, margin_top=12, margin_bottom=12, margin_start=12, margin_end=12)
        root.set_size_request(310, -1)

        def _badge(text: str, kind: str) -> Gtk.Label:
            lbl = Gtk.Label(label=text, valign=Gtk.Align.CENTER)
            lbl.add_css_class("device-badge")
            lbl.add_css_class(kind)
            return lbl

        lk = self.runtime.link

        # Active connection card (if connected)
        if lk.connected:
            active_lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
            active_lb.add_css_class("boxed-list")
            if lk.is_emulated:
                host_port = (lk.port or "").removeprefix("tcp://")
                sub = f"Emulated · {host_port}" if host_port else "Emulated"
            else:
                sub = lk.port or "Connected"
            if lk.link_mode == "stock_bl":
                sub = f"{sub} · Bootloader"
            arow = Adw.ActionRow(
                title=GLib.markup_escape_text(lk.volume_name),
                subtitle=GLib.markup_escape_text(sub),
            )
            if lk.is_emulated:
                arow.add_prefix(Gtk.Image(icon_name="computer-symbolic", pixel_size=20))
                arow.add_suffix(_badge("Emulated", "emu"))
            else:
                arow.add_prefix(make_radio_image(20, color=True))
            disc = Gtk.Button(icon_name="media-eject-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Disconnect")
            disc.add_css_class("flat")
            disc.add_css_class("destructive-action")
            disc.connect("clicked", lambda _b: (self.switcher_popover.popdown(), lk.disconnect()))
            arow.add_suffix(disc)
            active_lb.append(arow)
            root.append(active_lb)

        # USB Radios section (with inline Rescan button)
        usb_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        usb_lbl = Gtk.Label(label="USB Radios", xalign=0, hexpand=True)
        usb_lbl.add_css_class("caption-heading")
        usb_lbl.add_css_class("dim-label")
        rescan = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Rescan USB Radios & Emulators")
        rescan.add_css_class("flat")
        rescan.connect("clicked", lambda _b: (self.runtime.port_monitor.scan(), self._rebuild_device_popover()))
        usb_hdr.append(usb_lbl)
        usb_hdr.append(rescan)
        root.append(usb_hdr)

        usb_lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        usb_lb.add_css_class("boxed-list")
        ports = self.runtime.port_monitor.ports
        if not ports:
            empty = Adw.ActionRow(title="No USB radio found", subtitle="Plug in via USB-C or cable")
            empty.add_prefix(Gtk.Image(icon_name="network-wired-symbolic"))
            empty.set_sensitive(False)
            usb_lb.append(empty)
        else:
            for p in ports:
                is_cur = lk.connected and lk.port == p.device
                row = Adw.ActionRow(
                    title=GLib.markup_escape_text(p.pretty_name),
                    subtitle=GLib.markup_escape_text(f"{p.device} · {'Bootloader' if p.mode_hint == 'stock_bl' else 'USB Serial'}"),
                    activatable=not is_cur,
                )
                row.add_prefix(make_radio_image(18) if p.is_quansheng else Gtk.Image(icon_name="network-wired-symbolic"))
                if is_cur:
                    chk = Gtk.Image(icon_name="object-select-symbolic")
                    chk.add_css_class("accent")
                    row.add_suffix(chk)
                else:
                    row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
                    row.connect("activated", lambda _r, po=p: (self.switcher_popover.popdown(), self.runtime.connect_async(po.device, po)))
                usb_lb.append(row)
        root.append(usb_lb)

        # Emulated & Virtual section (clearly separated from physical USB hardware)
        virt_lbl = Gtk.Label(label="Emulated & Virtual", xalign=0)
        virt_lbl.add_css_class("caption-heading")
        virt_lbl.add_css_class("dim-label")
        root.append(virt_lbl)

        virt_lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        virt_lb.add_css_class("boxed-list")

        est = self.runtime.emulator_status()
        instances = est.get("instances") or []
        if instances:
            for emu in instances:
                is_cur = lk.connected and lk.port == emu.wire_url
                emu_row = Adw.ActionRow(
                    title=GLib.markup_escape_text(emu.name),
                    subtitle=GLib.markup_escape_text(emu.subtitle),
                    activatable=not is_cur,
                )
                emu_row.add_prefix(Gtk.Image(icon_name="computer-symbolic"))
                emu_row.add_suffix(_badge("Emulated", "emu"))
                if emu.pid is not None or emu.state_file is not None:
                    stop_e = Gtk.Button(
                        icon_name="media-playback-stop-symbolic",
                        valign=Gtk.Align.CENTER,
                        tooltip_text=f"Stop {emu.name}",
                    )
                    stop_e.add_css_class("flat")
                    stop_e.connect(
                        "clicked",
                        lambda _b, sf=emu.state_file, url=emu.wire_url, nm=emu.name: (
                            self.switcher_popover.popdown(),
                            self._toast(f"Stopping {nm}…"),
                            self.runtime.stop_emulator_daemon_async(
                                state_file=sf,
                                wire_url=url,
                                on_done=lambda _ok, name=nm: GLib.idle_add(self._toast, f"{name} stopped"),
                            ),
                        ),
                    )
                    emu_row.add_suffix(stop_e)
                if is_cur:
                    chk = Gtk.Image(icon_name="object-select-symbolic")
                    chk.add_css_class("accent")
                    emu_row.add_suffix(chk)
                else:
                    emu_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
                    emu_row.connect(
                        "activated",
                        lambda _r, url=emu.wire_url: (
                            self.switcher_popover.popdown(),
                            self.runtime.connect_or_start_emulator_async(
                                wire_url=url,
                                on_status=lambda m: GLib.idle_add(self._toast, m),
                            ),
                        ),
                    )
                virt_lb.append(emu_row)
        else:
            eurl = est["wire_url"]
            esub = f"Auto-start · {eurl.removeprefix('tcp://')}" if est["can_launch"] else eurl
            emu_row = Adw.ActionRow(
                title="Hardware Emulator",
                subtitle=GLib.markup_escape_text(esub),
                activatable=True,
            )
            emu_row.add_prefix(Gtk.Image(icon_name="computer-symbolic"))
            emu_row.add_suffix(_badge("Emulated", "emu"))
            emu_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
            emu_row.connect(
                "activated",
                lambda _r: (
                    self.switcher_popover.popdown(),
                    self.runtime.connect_or_start_emulator_async(
                        on_status=lambda m: GLib.idle_add(self._toast, m),
                    ),
                ),
            )
            virt_lb.append(emu_row)

        root.append(virt_lb)

        self.switcher_popover.set_child(root)

    def _rebuild_new_tab_popover(self) -> None:
        sections: list[tuple[str, list[Any]]] = []
        by_sec: dict[str, list[Any]] = {}
        for spec in self.runtime.pages.ordered():
            if spec.id == "overview":
                continue
            sec = spec.section or "Tools"
            if sec not in by_sec:
                by_sec[sec] = []
                sections.append((sec, by_sec[sec]))
            by_sec[sec].append(spec)

        for pop in (self.new_tab_popover, self.phone_new_tab_popover):
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, margin_top=6, margin_bottom=6, margin_start=6, margin_end=6)
            for idx, (sec, specs) in enumerate(sections):
                box.append(make_section_heading(tr(sec), margin_top=(6 if idx > 0 else 2)))
                lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
                lb.add_css_class("navigation-sidebar")
                for spec in specs:
                    r = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8, margin_top=3, margin_bottom=3, margin_start=6, margin_end=8)
                    r.append(Gtk.Image.new_from_icon_name(spec.icon))
                    r.append(Gtk.Label(label=tr(spec.title), xalign=0, hexpand=True))
                    row = Gtk.ListBoxRow(child=r)
                    row._page_id = spec.id  # type: ignore[attr-defined]
                    lb.append(row)
                lb.connect("row-activated", lambda _lb, row, p=pop: (p.popdown(), self._open_tab(row._page_id)))
                box.append(lb)
            sc = Gtk.ScrolledWindow(propagate_natural_height=True, max_content_height=460)
            sc.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
            sc.set_child(box)
            pop.set_child(sc)

    def _set_handset_visible(self, visible: bool) -> None:
        self._handset_visible = visible
        self.runtime.config.set("ui.show_handset", visible)
        self._sync_layout()
        self._sync_window_size()

    def _set_phone_layout(self, phone: bool) -> None:
        self._phone = phone
        self._sync_layout()

    def _sync_layout(self) -> None:
        """Single source of truth for pane visibility & stage sizing across desktop, phone and mini modes."""
        if self._phone:
            on_radio = self.phone_pages.get_visible_child_name() == "radio"
            self.left_pane.set_visible(on_radio)
            self.left_pane.set_hexpand(on_radio)
            self.tab_overview.set_visible(not on_radio)
        else:
            self.left_pane.set_visible(self._handset_visible)
            self.left_pane.set_hexpand(False)
            self.tab_overview.set_visible(True)
        self.stage.set_compact(self._mini_mode or self._phone)
        self.stage.set_sizing("mini" if self._mini_mode else ("phone" if self._phone else "desktop"))

    def _set_mini_mode(self, mini: bool, *, initial: bool = False) -> None:
        self._mini_mode = mini
        if not initial:
            self.runtime.config.set("ui.mini_mode", mini)
        parent = self.stage.get_parent()
        if mini:
            if self.win is not None and self.win.is_maximized():
                self.win.unmaximize()
            if parent is self.left_stage_slot:
                self.left_stage_slot.remove(self.stage)
            if self.stage.get_parent() is not self.mini_stage_slot:
                self.mini_stage_slot.append(self.stage)
            self.stage.set_visible(True)
            self.root_stack.set_visible_child_name("mini")
        else:
            if parent is self.mini_stage_slot:
                self.mini_stage_slot.remove(self.stage)
            if self.stage.get_parent() is not self.left_stage_slot:
                self.left_stage_slot.append(self.stage)
            self.stage.set_visible(True)
            self.root_stack.set_visible_child_name("full")
        self._sync_layout()

        self._updating_nav = True
        self.mini_btn.set_active(mini)
        self._updating_nav = False
        self._sync_window_size()
        self.runtime.refresh_tray()

    def _sync_window_size(self) -> None:
        if self.win is None:
            return
        lw, lh = self.stage.sync_geometry()
        if self._mini_mode:
            # Hug the handset: width = stage natural width, height = full mini page at that width.
            self.win.set_size_request(-1, -1)
            stage_w = self.stage.measure(Gtk.Orientation.HORIZONTAL, -1)[1]
            page_h = self.mini_box.measure(Gtk.Orientation.VERTICAL, stage_w)[1]
            self.win.set_default_size(stage_w, page_h)
        else:
            # GNOME mobile HIG minimum (360 px wide) so the phone breakpoint can engage on Phosh
            self.win.set_size_request(360, 480)
            left_w = (lw + 24) if self._handset_visible else 0
            self.win.set_default_size(left_w + 680, max(lh + 128, 700))

    def _refresh_chrome(self) -> None:
        lk = self.runtime.link
        sec = self.runtime.security
        pct = lk.last_telemetry.get("battery_pct") if lk.connected else None
        hz = int(lk.radio_state.get("rx_freq_hz") or 0) if lk.connected else 0
        sig = (
            lk.connected,
            lk.link_mode,
            lk.port,
            lk.volume_name,
            lk.is_emulated,
            lk.headless,
            sec.hardened,
            lk.bootloader_info.get("version") if lk.link_mode == "stock_bl" else "",
            pct,
            hz,
        )
        if sig == self._last_chrome_sig:
            return
        self._last_chrome_sig = sig

        for cls in ("online", "emu", "headless", "dfu", "hardened"):
            self.conn_dot.remove_css_class(cls)
        self.conn_kind_pill.remove_css_class("emu")

        if not lk.connected:
            self.conn_lbl.set_text("No Radio")
            self.conn_kind_pill.set_visible(False)
            self.switcher_btn.set_tooltip_text("Select radio connection")
            self.hdr_batt_icon.set_visible(False)
            self.dfu_banner.set_revealed(False)
            if self.win:
                self.win.set_title(APP_NAME)
            self.mini_title.set_subtitle("No Radio")
        elif lk.link_mode == "stock_bl":
            ver = lk.bootloader_info.get("version", "BL")
            self.conn_dot.add_css_class("dfu")
            self.conn_lbl.set_text(f"Bootloader {ver}")
            self.conn_kind_pill.set_visible(False)
            self.switcher_btn.set_tooltip_text(f"Bootloader on {lk.port}")
            self.hdr_batt_icon.set_visible(False)
            self.dfu_banner.set_title(f"Bootloader {ver} ready on {lk.port}")
            self.dfu_banner.set_revealed(True)
            if self.win:
                self.win.set_title(f"{APP_NAME} — Bootloader {ver}")
            self.mini_title.set_subtitle(f"Bootloader {ver}")
        else:
            short = lk.volume_name.removeprefix("Quansheng ")
            self.conn_lbl.set_text(short)
            if lk.is_emulated:
                self.conn_kind_pill.set_text("EMU")
                self.conn_kind_pill.add_css_class("emu")
                self.conn_kind_pill.set_visible(True)
                self.switcher_btn.set_tooltip_text(f"Emulated radio ({lk.port}) — click to switch")
            else:
                self.conn_kind_pill.set_visible(False)
                self.switcher_btn.set_tooltip_text(f"USB radio ({lk.port}) — click to switch")

            if sec.hardened:
                self.conn_dot.add_css_class("hardened")
            elif lk.is_emulated:
                self.conn_dot.add_css_class("emu")
            elif lk.headless:
                self.conn_dot.add_css_class("headless")
            else:
                self.conn_dot.add_css_class("online")
            pct = lk.last_telemetry.get("battery_pct")
            self.hdr_batt_icon.set_visible(pct is not None)
            if pct is not None:
                self.hdr_batt_icon.set_from_icon_name(battery_icon_name(pct))
                self.hdr_batt_icon.set_tooltip_text(f"Battery {pct}%")
            self.dfu_banner.set_revealed(False)
            if self.win:
                suffix = " (Emulated)" if lk.is_emulated else ""
                self.win.set_title(f"{APP_NAME} — {lk.volume_name}{suffix}")
            hz = int(lk.radio_state.get("rx_freq_hz") or 0)
            freq_s = f"{hz / 1e6:.3f} MHz" if hz else (lk.port or lk.firmware_name)
            prefix = "EMU · " if lk.is_emulated else ""
            self.mini_title.set_subtitle(f"{prefix}{short} · {freq_s}")

    def _on_link_connecting(self, ev: Event) -> None:
        msg = str(ev.payload.get("message") or "Connecting…")
        self.conn_lbl.set_text(msg)
        self.conn_kind_pill.set_visible(False)
        if ev.payload.get("emulated"):
            self._start_connect_pulse(msg)

    def _start_connect_pulse(self, text: str) -> None:
        self._stop_connect_pulse()
        self.op_prog.set_text(text)
        self.op_prog.set_visible(True)
        self.op_prog.pulse()

        def _tick() -> bool:
            if not self.runtime._connecting:
                self._stop_connect_pulse()
                return False
            self.op_prog.pulse()
            return True

        self._connect_pulse_id = GLib.timeout_add(90, _tick)

    def _stop_connect_pulse(self) -> None:
        if self._connect_pulse_id:
            GLib.source_remove(self._connect_pulse_id)
            self._connect_pulse_id = 0
            self.op_prog.set_visible(False)

    def _poll_emulators(self) -> bool:
        if self._quitting:
            return False
        emus = self.runtime.discover_emulators()
        sig = tuple((e.wire_url, e.pid, e.firmware) for e in emus)
        if sig != self._last_emu_sig:
            self._last_emu_sig = sig
            if not self.runtime.link.connected:
                self.overview_view.rebuild_port_list()
        return True

    def _on_ports_changed_ui(self, _ev: Event) -> None:
        if self.runtime.auto_connect_usb and not self.runtime.link.connected and not self.runtime._connecting:
            for p in self.runtime.port_monitor.ports:
                if p.is_quansheng:
                    GLib.timeout_add(
                        280,
                        lambda dev=p.device, pi=p: (
                            self.runtime.connect_async(dev, pi) if (not self.runtime.link.connected and not self.runtime._connecting) else None,
                            False,
                        )[1],
                    )
                    break

    def _open_setup_wizard(self, initial_probe: Any = None) -> None:
        if self.win is None:
            return
        if self._mini_mode:
            self._set_mini_mode(False)
        open_setup_wizard(self.win, self.runtime, on_toast=self._toast, initial_probe=initial_probe)

    def _check_onboarding_banner(self) -> None:
        import threading
        from ..device.onboarding import (
            STATE_FACTORY_BOOTLOADER,
            STATE_FACTORY_FIRMWARE,
            STATE_FARAD_FRESH,
            probe_radio_state,
        )

        lk = self.runtime.link
        if not lk.connected or lk.is_emulated:
            return

        def _worker() -> None:
            res = probe_radio_state(lk, lk.port or "")
            if res.state == STATE_FACTORY_BOOTLOADER:
                title = f"{res.model_name} in Bootloader mode — ready to install Farad OS"
                GLib.idle_add(self.overview_view.show_setup_prompt, title, res)
            elif res.state == STATE_FACTORY_FIRMWARE:
                title = f"Factory {res.model_name} detected — ready to install Farad OS"
                GLib.idle_add(self.overview_view.show_setup_prompt, title, res)
            elif res.state == STATE_FARAD_FRESH:
                title = f"New {res.model_name} ready — set up callsign, clock, language & apps"
                GLib.idle_add(self.overview_view.show_setup_prompt, title, res)
            else:
                GLib.idle_add(self.overview_view.hide_setup_prompt)

        threading.Thread(target=_worker, daemon=True, name="farad-onboarding-check").start()

    def _on_link_error(self, ev: Event) -> None:
        self._stop_connect_pulse()
        self._refresh_chrome()
        # If a factory Quansheng USB port failed RigWire/BL handshake, it may be running stock factory firmware.
        ports = self.runtime.port_monitor.ports
        stock_port = next((p for p in ports if p.is_quansheng and p.mode_hint == "stock_bl"), None)
        if stock_port is not None:
            import threading
            from ..device.onboarding import STATE_FACTORY_FIRMWARE, probe_radio_state

            def _probe_factory() -> None:
                res = probe_radio_state(self.runtime.link, stock_port.device, stock_port)
                if res.state == STATE_FACTORY_FIRMWARE:
                    GLib.idle_add(
                        self.overview_view.show_setup_prompt,
                        f"Factory {res.model_name} detected — ready to install Farad OS",
                        res,
                    )

            threading.Thread(target=_probe_factory, daemon=True, name="farad-factory-probe").start()
        self._toast(f"Connection failed: {ev.payload.get('error', 'unknown error')}")

    def _handle_dropped_file(self, path: Path) -> None:
        ext = path.suffix.lower()
        if ext in (".xfw", ".bin"):
            # Inspect whether .xfw is a backup or firmware image
            if ext == ".xfw":
                try:
                    from ..device.firmware import inspect_backup_file

                    binfo = inspect_backup_file(path)
                    if not any(e["path"] == "/firmware.bin" for e in binfo["entries"]):
                        self._open_tab("backups")
                        self.backups_view.load_backup_file(path)
                        return
                except Exception:
                    pass
            self._open_tab("firmware")
            self.firmware_view.load_firmware_path(path)
        elif ext == ".zip":
            self._open_tab("backups")
            self.backups_view.load_backup_file(path)
        elif ext in (".pkg", ".mod") or path.name.lower() == "krx.toml" or (path.is_dir() and (path / "krx.toml").is_file()):
            self._open_tab("apps")
            self.apps_view.load_package_path(path)
        elif ext in (".lua", ".luau"):
            self._open_local_in_editor(path)
        else:
            self._open_tab("files")
            self.files_view.upload_local_file(path)

    def _open_remote_in_editor(self, remote_path: str) -> None:
        self._open_tab("scripts")
        self.scripts_view.open_remote_file(remote_path)

    def _open_local_in_editor(self, local_path: Path) -> None:
        self._open_tab("scripts")
        self.scripts_view.open_local_file(local_path)

    def _sync_clock_action(self) -> None:
        import threading as _threading

        def _w() -> None:
            try:
                self.runtime.link.sync_clock()
                GLib.idle_add(self._toast, "Radio RTC synchronized to host clock")
            except Exception as exc:
                GLib.idle_add(self._toast, f"Clock sync failed: {exc}")

        _threading.Thread(target=_w, daemon=True, name="farad-dock-rtc").start()

    def _on_language_changed(self, _lang: str) -> None:
        for pid, tab in self._open_tabs.items():
            spec = self.runtime.pages.get(pid)
            if spec is not None:
                tab.set_title(tr(spec.title))
        self.overview_view.rebuild_tools()
        self._rebuild_new_tab_popover()
        self._refresh_chrome()

    def _confirm_reboot(self, mode: int) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire"):
            self._toast("Connect a RigWire radio first")
            return
        if mode == REBOOT_BOOTLOADER and self.runtime.security.hardened:
            self._toast("Safe Mode blocks bootloader entry")
            return
        heading, body, verb = {
            REBOOT_FIRMWARE: ("Restart Radio?", "The radio restarts and Dock reconnects once USB re-enumerates.", "Restart"),
            REBOOT_RECOVERY: ("Restart into Safe Recovery?", "Boots the minimal recovery shell; normal apps stay off until reboot.", "Restart"),
            REBOOT_BOOTLOADER: ("Restart into Bootloader?", "Leaves firmware runtime for flashing. LCD stays dark until flashed or power cycled.", "Enter Bootloader"),
        }[mode]
        self._confirm(heading, body, verb, lambda: self._do_reboot(mode), destructive=(mode == REBOOT_BOOTLOADER))

    def _do_reboot(self, mode: int) -> None:
        self.keyboard.cancel_typing()
        self.stage.release_all_keys()
        port = self.runtime.link.port
        try:
            self.runtime.link.reboot(mode)
        except Exception as exc:
            self._toast(str(exc))
            return
        self._toast(REBOOT_MODES[mode][0] + "…")
        if port and not port.startswith("tcp://"):
            GLib.timeout_add(
                2200,
                lambda: (self.runtime.connect_async(port) if (not self.runtime.link.connected and not self.runtime._connecting) else None, False)[1],
            )

    def _toggle_safe_mode(self) -> None:
        on = not self.runtime.security.hardened
        self.runtime.set_hardened(on)
        self._toast("Safe Mode ON" if on else "Safe Mode OFF")

    def _toggle_mount_from_palette(self) -> None:
        self._open_tab("files")
        self.files_view.mount_btn.set_active(not self.files_view.mount_btn.get_active())

    def _open_external_terminal(self) -> None:
        try:
            term = self.runtime.open_external_terminal()
            self._toast(f"Opened {term}")
        except Exception as exc:
            self._toast(str(exc))

    def _show_command_palette(self) -> None:
        dlg = CommandPaletteDialog(self.runtime.actions)
        dlg.present(self.win)
        dlg.search.grab_focus()

    def _show_preferences(self) -> None:
        show_preferences_dialog(
            self.win,
            self.runtime,
            on_toast=self._toast,
            on_scheme=self._apply_color_scheme,
            on_language=self._on_language_changed,
        )

    def _apply_color_scheme(self, scheme: str) -> None:
        sm = Adw.StyleManager.get_default()
        if scheme == "light":
            sm.set_color_scheme(Adw.ColorScheme.FORCE_LIGHT)
        elif scheme == "system":
            sm.set_color_scheme(Adw.ColorScheme.DEFAULT)
        else:
            sm.set_color_scheme(Adw.ColorScheme.PREFER_DARK)

    def _on_recording_changed(self, recording: bool) -> None:
        self.hdr_rec_dot.set_visible(recording)
        self.stage.set_recording(recording)

    def _set_progress(self, visible: bool, frac: float, text: str) -> None:
        self.op_prog.set_visible(visible)
        self.op_prog.set_fraction(max(0.0, min(1.0, frac)))
        self.op_prog.set_text(text)

    def _toast(self, msg: str) -> None:
        t = Adw.Toast.new(msg)
        t.set_timeout(2)
        self.toast_overlay.add_toast(t)

    def _on_mod_key_press(self, _c: Any, keyval: int, _kc: int, state: Any) -> bool:
        if keyval in (Gdk.KEY_Shift_L, Gdk.KEY_Shift_R) or bool(state & Gdk.ModifierType.SHIFT_MASK):
            self._shift_held = True
        return False

    def _on_mod_key_release(self, _c: Any, keyval: int, _kc: int, _state: Any) -> None:
        if keyval in (Gdk.KEY_Shift_L, Gdk.KEY_Shift_R):
            self._shift_held = False

    def _is_shift_held(self) -> bool:
        if self._shift_held:
            return True
        try:
            disp = Gdk.Display.get_default()
            seat = disp.get_default_seat() if disp else None
            dev = seat.get_keyboard() if seat else None
            if dev is not None:
                return bool(dev.get_modifier_state() & Gdk.ModifierType.SHIFT_MASK)
        except Exception:
            pass
        return False

    def _confirm(self, heading: str, body: str, verb: str, on_ok: Callable[[], None], destructive: bool = True) -> None:
        if self._is_shift_held():
            on_ok()
            return
        dlg = Adw.AlertDialog(heading=heading, body=body)
        dlg.add_response("cancel", "Cancel")
        dlg.add_response("ok", verb)
        dlg.set_response_appearance("ok", Adw.ResponseAppearance.DESTRUCTIVE if destructive else Adw.ResponseAppearance.SUGGESTED)
        dlg.set_default_response("cancel")
        dlg.set_close_response("cancel")
        dlg.connect("response", lambda _d, r: on_ok() if r == "ok" else None)
        dlg.present(self.win)

    def _present_window(self) -> bool:
        if self.win is not None:
            self.win.set_visible(True)
            self.win.present()
        return False

    def _force_quit(self) -> bool:
        self._quitting = True
        if hasattr(self, "capture_view"):
            self.capture_view.stop_playback()
        if hasattr(self, "hardware_view"):
            self.hardware_view.shutdown()
        self.runtime.shutdown()
        if self.win is not None:
            self.win.close()
        self.quit()
        return False

    def _handle_uncaught(self, exc_type: type[BaseException], exc: BaseException, tb: Any) -> None:
        import cli_ui

        if issubclass(exc_type, KeyboardInterrupt):
            self._force_quit()
            return
        exc.__traceback__ = tb
        headline, msg = format_friendly_error(exc)
        details = format_traceback(exc)
        cli_ui.err(f"{headline}: {msg}")
        if self.opts.debug:
            print(details, file=__import__("sys").stderr)
        if self.win is not None and not self._quitting and not self._error_dialog_open:
            self._error_dialog_open = True

            def _show() -> bool:
                try:
                    show_runtime_error_dialog(self.win, headline, msg, details)
                finally:
                    self._error_dialog_open = False
                return False

            GLib.idle_add(_show)

    def _on_close_request(self, win: Any) -> bool:
        if not self._quitting and self.runtime.tray.active and bool(self.runtime.config.get("os.close_to_tray", False)):
            win.set_visible(False)
            self.runtime.notifier.send(APP_NAME, "Minimized to system tray — click the radio icon to restore", notif_id="farad-dock-tray")
            return True
        if hasattr(self, "capture_view"):
            self.capture_view.stop_playback()
        if hasattr(self, "hardware_view"):
            self.hardware_view.shutdown()
        self.runtime.shutdown()
        return False


def launch(opts: DockOptions) -> int:
    import signal as _signal
    import sys as _sys
    import cli_ui

    app = DockApp(opts)
    prev_hook = _sys.excepthook
    _sys.excepthook = app._handle_uncaught
    for sig in (_signal.SIGINT, _signal.SIGTERM):
        try:
            GLib.unix_signal_add(GLib.PRIORITY_DEFAULT, sig, app._force_quit)
        except Exception:
            pass
    try:
        rc = int(app.run([]))
    except KeyboardInterrupt:
        app.runtime.shutdown()
        return 0
    finally:
        _sys.excepthook = prev_hook

    if app._startup_error is not None:
        exc = app._startup_error
        headline, msg = format_friendly_error(exc)
        details = format_traceback(exc)
        cli_ui.err(f"{headline}: {msg}")
        if opts.debug:
            print(details, file=_sys.stderr)
        else:
            cli_ui.info("Re-run with --debug to print the full traceback.")
        show_fatal_error_dialog(headline, msg, details)
        return cli_ui.EXIT_ERR
    return rc
