"""First-Time Radio Setup & Lifecycle Suite — GNOME HIG / Libadwaita 1.8.

A complete, user-friendly OS-style setup wizard supporting every radio lifecycle journey:
  • Install Farad OS (from Factory Stock, IJV, Egzumer, F4HWN, or Bootloader)
  • Personalize & Manage Apps (Shell, Display, Audio, Callsign, Language, RTC, CHIRP CSV, Apps)
  • Restore Factory Firmware (Backup calibration first, download/pick Quansheng stock .bin, revert)
  • Pre-flight Original-Format Calibration & EEPROM/NOR Backup with Forensic Health Verification
"""

from __future__ import annotations

import datetime
import threading
import time
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gio, GLib, Gtk  # noqa: E402

from ... import REPO_ROOT
from ...device.firmware import (
    download_firmware_url,
    fetch_github_releases,
    inspect_firmware_file,
)
from ...device.lang_packs import discover_local_lang_catalogs
from ...device.link import REBOOT_BOOTLOADER
from ...device.model_profiles import firmware_matches_model, model_profile
from ...device.onboarding import (
    GOAL_CONFIGURE,
    GOAL_INSTALL_FARAD,
    GOAL_RESTORE_FACTORY,
    SETUP_FLAVORS,
    STATE_FACTORY_BOOTLOADER,
    STATE_FACTORY_FIRMWARE,
    STATE_FARAD_CONFIGURED,
    STATE_FARAD_FRESH,
    STATE_UNKNOWN,
    RadioProbeResult,
    SetupPlan,
    build_stage_list,
    find_firmware_for_model,
    flavor_by_id,
    local_tz_quarter,
    probe_radio_state,
    run_setup_pipeline,
)
from ...device.packages import discover_workspace_packages
from ...device.stock_ops import (
    DEFAULT_BACKUP_DIR,
    FARAD_GITHUB_REPO,
    BackupResult,
    backup_farad_calib_and_snapshot,
    backup_k1_k5_stock_eeprom,
    backup_k10pro_stock_calib,
    factory_entries_for_model,
    save_backup_bundle,
)
from ...device.usb import DetectedPort, probe_bootloader_beacon
from ...system.icons import make_radio_image
from ..runtime import DockRuntime
from ..widgets.stepper import ShellPreviewCanvas, StepIndicator
from ..widgets.util import clear_container, fmt_size

_FLOW_STEPS: dict[str, list[tuple[str, str]]] = {
    GOAL_INSTALL_FARAD: [
        ("detect", "Radio"),
        ("backup", "Backup"),
        ("flavor", "Flavor"),
        ("shell", "Shell"),
        ("personalize", "Personalize"),
        ("apps", "Apps"),
        ("install", "Install"),
    ],
    GOAL_CONFIGURE: [
        ("detect", "Radio"),
        ("backup", "Backup"),
        ("shell", "Shell"),
        ("personalize", "Personalize"),
        ("apps", "Apps"),
        ("install", "Apply"),
    ],
    GOAL_RESTORE_FACTORY: [
        ("detect", "Radio"),
        ("backup", "Backup"),
        ("factory", "Factory FW"),
        ("install", "Restore"),
    ],
}


class RadioSetupWizard:
    """Native Libadwaita Full-Lifecycle Radio Setup Wizard Dialog."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        initial_probe: RadioProbeResult | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast

        self._step: int = 0
        self._probe: RadioProbeResult = initial_probe or RadioProbeResult(state=STATE_UNKNOWN)
        self._plan = SetupPlan()
        tz_q, tz_lbl = local_tz_quarter()
        self._plan.tz_quarter = tz_q
        self._tz_label = tz_lbl
        self._fw_info: dict[str, Any] | None = None
        self._factory_fw_path: str = ""
        self._farad_fw_path: str = ""

        self._running: bool = False
        self._completed: bool = False
        self._backup_busy: bool = False
        self._dl_busy: bool = False
        self._fw_match_gen: int = 0
        self._cancel_ev = threading.Event()
        self._bl_poll_id: int = 0
        self._clock_tick_id: int = 0
        self._closed: bool = False

        # Dynamic widget maps
        self._goal_cards: dict[str, Gtk.Button] = {}
        self._flavor_cards: dict[str, Gtk.Button] = {}
        self._shell_cards: dict[int, Gtk.Button] = {}
        self._app_switches: dict[str, tuple[Adw.SwitchRow, int]] = {}
        self._stage_widgets: dict[str, tuple[Adw.ActionRow, Gtk.Box]] = {}
        self._lang_codes: list[str] = ["en"]

        self.dialog = self._build_dialog()
        self.dialog.connect("closed", self._on_closed)

        self._select_goal(GOAL_INSTALL_FARAD)
        self._apply_flavor("standard", update_ui=True)
        self._refresh_ports_and_probe(auto_probe=(initial_probe is None))
        if initial_probe is not None:
            self._apply_probe_result(initial_probe)

        self._clock_tick_id = GLib.timeout_add_seconds(1, self._tick_clock_label)

    def present(self) -> None:
        self.dialog.present(self.win)

    def _active_flow(self) -> list[tuple[str, str]]:
        return _FLOW_STEPS.get(self._plan.goal, _FLOW_STEPS[GOAL_INSTALL_FARAD])

    def _current_page_id(self) -> str:
        flow = self._active_flow()
        return flow[min(self._step, len(flow) - 1)][0]

    # ------------------------------------------------------------------
    # Dialog Shell
    # ------------------------------------------------------------------

    def _build_dialog(self) -> Adw.Dialog:
        dlg = Adw.Dialog(title="Radio Setup", content_width=700, content_height=660)
        dlg.set_can_close(True)

        toolbar = Adw.ToolbarView()
        hb = Adw.HeaderBar()
        hb.set_show_end_title_buttons(True)
        toolbar.add_top_bar(hb)

        # Animated top numbered stepper bar
        init_labels = [lbl for _id, lbl in _FLOW_STEPS[GOAL_INSTALL_FARAD]]
        self.stepper = StepIndicator(init_labels, on_step_clicked=self._jump_to_step)
        step_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, margin_start=12, margin_end=12, margin_top=2, margin_bottom=4)
        step_wrap.append(self.stepper)
        step_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        toolbar.add_top_bar(step_wrap)

        # Animated page stack
        self.stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.SLIDE_LEFT_RIGHT,
            transition_duration=280,
            vhomogeneous=False,
        )
        self.stack.add_named(self._build_step_detect(), "detect")
        self.stack.add_named(self._build_step_backup(), "backup")
        self.stack.add_named(self._build_step_flavor(), "flavor")
        self.stack.add_named(self._build_step_factory(), "factory")
        self.stack.add_named(self._build_step_shell(), "shell")
        self.stack.add_named(self._build_step_personalize(), "personalize")
        self.stack.add_named(self._build_step_apps(), "apps")
        self.stack.add_named(self._build_step_install(), "install")
        toolbar.set_content(self.stack)

        # Bottom navigation bar
        nav_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
        nav_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        nav = Gtk.Box(
            orientation=Gtk.Orientation.HORIZONTAL,
            spacing=10,
            margin_start=18,
            margin_end=18,
            margin_top=12,
            margin_bottom=14,
        )
        self.back_btn = Gtk.Button(label="Back")
        self.back_btn.add_css_class("pill")
        self.back_btn.connect("clicked", lambda _b: self._go_back())
        nav.append(self.back_btn)

        self.footer_hint = Gtk.Label(label="", hexpand=True, xalign=0.5, ellipsize=3)
        self.footer_hint.add_css_class("caption")
        self.footer_hint.add_css_class("dim-label")
        nav.append(self.footer_hint)

        self.next_btn = Gtk.Button(label="Continue")
        self.next_btn.add_css_class("pill")
        self.next_btn.add_css_class("suggested-action")
        self.next_btn.connect("clicked", lambda _b: self._go_next())
        nav.append(self.next_btn)

        nav_wrap.append(nav)
        toolbar.add_bottom_bar(nav_wrap)

        dlg.set_child(toolbar)
        self._sync_nav()
        return dlg

    # ------------------------------------------------------------------
    # Step 1: Detect Radio & Choose Goal
    # ------------------------------------------------------------------

    def _build_step_detect(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        hero_grp = Adw.PreferencesGroup()
        hero = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=16)
        hero.add_css_class("card")
        hero.add_css_class("wizard-hero")

        self.detect_img = make_radio_image(52, color=True)
        self.detect_img.set_valign(Gtk.Align.CENTER)
        hero.append(self.detect_img)

        txt = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, hexpand=True, valign=Gtk.Align.CENTER)
        self.detect_title = Gtk.Label(label="Looking for your radio…", xalign=0, wrap=True)
        self.detect_title.add_css_class("title-3")
        self.detect_sub = Gtk.Label(label="Plug in your radio with a USB-C cable.", xalign=0, wrap=True)
        self.detect_sub.add_css_class("dim-label")
        txt.append(self.detect_title)
        txt.append(self.detect_sub)

        self.detect_badge = Gtk.Label(label="Scanning", halign=Gtk.Align.START, margin_top=4)
        self.detect_badge.add_css_class("status-pill")
        txt.append(self.detect_badge)

        self.detect_quirks_lbl = Gtk.Label(label="", xalign=0, wrap=True, visible=False, margin_top=2)
        self.detect_quirks_lbl.add_css_class("caption")
        self.detect_quirks_lbl.add_css_class("dim-label")
        txt.append(self.detect_quirks_lbl)
        hero.append(txt)

        self.detect_spinner = Adw.Spinner(visible=False, valign=Gtk.Align.CENTER)
        hero.append(self.detect_spinner)

        rescan_btn = Gtk.Button(icon_name="view-refresh-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Scan again")
        rescan_btn.add_css_class("flat")
        rescan_btn.add_css_class("circular")
        rescan_btn.connect("clicked", lambda _b: self._refresh_ports_and_probe(auto_probe=True))
        hero.append(rescan_btn)
        hero_grp.add(hero)
        page.add(hero_grp)

        # 3-Mode Goal Selector
        grp_goal = Adw.PreferencesGroup(title="What would you like to do?")
        goal_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10, homogeneous=True)
        for gid, icon_name, title, sub in (
            (GOAL_INSTALL_FARAD, "starred-symbolic", "Install Farad OS", "Back up calibration, flash Farad OS & set up apps"),
            (GOAL_CONFIGURE, "preferences-system-symbolic", "Personalize & Apps", "Update shell, clock, language, channels & apps"),
            (GOAL_RESTORE_FACTORY, "edit-undo-symbolic", "Restore Factory", "Back up radio & revert to official Quansheng stock"),
        ):
            btn = Gtk.Button()
            btn.add_css_class("card")
            btn.add_css_class("wizard-choice-card")
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=5, margin_start=10, margin_end=10, margin_top=10, margin_bottom=10)
            ic = Gtk.Image(icon_name=icon_name, pixel_size=22, halign=Gtk.Align.START)
            ic.add_css_class("accent")
            box.append(ic)
            lbl = Gtk.Label(label=title, xalign=0)
            lbl.add_css_class("heading")
            box.append(lbl)
            desc = Gtk.Label(label=sub, xalign=0, wrap=True)
            desc.add_css_class("caption")
            desc.add_css_class("dim-label")
            box.append(desc)
            btn.set_child(box)
            btn.connect("clicked", lambda _b, g=gid: self._select_goal(g))
            goal_row.append(btn)
            self._goal_cards[gid] = btn
        grp_goal.add(goal_row)
        page.add(grp_goal)

        # Port picker
        self.port_grp = Adw.PreferencesGroup(title="Connected Port")
        self.port_row = Adw.ComboRow(title="USB Port", subtitle="Select the radio's USB cable")
        self.port_row.connect("notify::selected", self._on_port_selected)
        self.port_grp.add(self.port_row)
        page.add(self.port_grp)

        # Contextual guided action card
        self.guide_grp = Adw.PreferencesGroup(title="Bootloader Mode", visible=False)
        self.guide_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        self.guide_box.add_css_class("card")
        self.guide_box.add_css_class("wizard-guide")
        self.guide_grp.add(self.guide_box)
        page.add(self.guide_grp)

        return page

    # ------------------------------------------------------------------
    # Step 2: Safety Backup & Original-Format Calibration
    # ------------------------------------------------------------------

    def _build_step_backup(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        grp_info = Adw.PreferencesGroup(
            title="Protect Your Factory Calibration",
            description="Every radio has unique RF &amp; battery calibration from the factory. Back it up in its original untouched format before flashing.",
        )
        self.bak_source_row = Adw.ActionRow(
            title="Backup Source",
            subtitle="Ready to read original calibration from radio",
        )
        self.bak_source_row.add_prefix(Gtk.Image(icon_name="drive-harddisk-symbolic"))
        self.bak_now_btn = Gtk.Button(label="Back Up Now", valign=Gtk.Align.CENTER)
        self.bak_now_btn.add_css_class("suggested-action")
        self.bak_now_btn.connect("clicked", lambda _b: self._run_immediate_backup())
        self.bak_source_row.add_suffix(self.bak_now_btn)
        grp_info.add(self.bak_source_row)

        self.bak_calib_sw = Adw.SwitchRow(
            title="Save Original 512 B Calibration",
            subtitle="Preserves untouched factory format (.bin) + Farad metadata (.json)",
            active=True,
        )
        self.bak_calib_sw.connect("notify::active", lambda r, _p: setattr(self._plan, "backup_calib", bool(r.get_active())))
        grp_info.add(self.bak_calib_sw)

        self.bak_full_sw = Adw.SwitchRow(
            title="Include Full Radio Dump / Snapshot",
            subtitle="Full EEPROM (Stock/IJV/Egzumer), 2 MiB NOR (K10 Pro), or .xfw snapshot (Farad)",
            active=False,
        )
        self.bak_full_sw.connect("notify::active", lambda r, _p: setattr(self._plan, "backup_full", bool(r.get_active())))
        grp_info.add(self.bak_full_sw)

        self.bak_dir_row = Adw.ActionRow(
            title="Backup Folder",
            subtitle=GLib.markup_escape_text(str(DEFAULT_BACKUP_DIR)),
        )
        dir_btn = Gtk.Button(label="Choose…", valign=Gtk.Align.CENTER)
        dir_btn.connect("clicked", lambda _b: self._pick_backup_dir())
        self.bak_dir_row.add_suffix(dir_btn)
        grp_info.add(self.bak_dir_row)
        page.add(grp_info)

        # Live backup progress & forensic health card (shown when backing up / after backup)
        self.bak_health_grp = Adw.PreferencesGroup(title="Calibration Health", visible=False)
        self.bak_health_row = Adw.ActionRow(title="Checking calibration…", subtitle="")
        self.bak_health_icon = Gtk.Image(icon_name="security-high-symbolic")
        self.bak_health_row.add_prefix(self.bak_health_icon)
        self.bak_health_grp.add(self.bak_health_row)
        self.bak_prog_bar = Gtk.ProgressBar(fraction=0.0, visible=False, margin_top=8)
        self.bak_prog_bar.add_css_class("wizard-bar")
        self.bak_health_grp.add(self.bak_prog_bar)
        page.add(self.bak_health_grp)

        return page

    # ------------------------------------------------------------------
    # Step 3a: Choose Farad Flavor & Firmware
    # ------------------------------------------------------------------

    def _build_step_flavor(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        grp_fl = Adw.PreferencesGroup(
            title="Choose Your Farad OS Flavor",
            description="Pick a starting preset — you can customize every setting and app in the next steps.",
        )
        grid = Gtk.Grid(column_spacing=10, row_spacing=10, column_homogeneous=True)
        for idx, fl in enumerate(SETUP_FLAVORS):
            btn = Gtk.Button()
            btn.add_css_class("card")
            btn.add_css_class("wizard-choice-card")
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6, margin_start=12, margin_end=12, margin_top=12, margin_bottom=12)
            top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            ic = Gtk.Image(icon_name=fl.icon_name, pixel_size=20)
            ic.add_css_class("accent")
            top.append(ic)
            title = Gtk.Label(label=fl.title, xalign=0, hexpand=True)
            title.add_css_class("heading")
            top.append(title)
            if fl.recommended:
                rec = Gtk.Label(label="Recommended")
                rec.add_css_class("status-pill")
                rec.add_css_class("live")
                top.append(rec)
            box.append(top)

            sub = Gtk.Label(label=fl.subtitle, xalign=0, wrap=True)
            sub.add_css_class("caption")
            sub.add_css_class("dim-label")
            box.append(sub)

            meta = Gtk.Label(label=f"{len(fl.packages)} curated apps included", xalign=0, margin_top=2)
            meta.add_css_class("caption")
            box.append(meta)

            btn.set_child(box)
            btn.connect("clicked", lambda _b, fid=fl.id: self._apply_flavor(fid, update_ui=True))
            grid.attach(btn, idx % 2, idx // 2, 1, 1)
            self._flavor_cards[fl.id] = btn
        grp_fl.add(grid)
        page.add(grp_fl)

        grp_fw = Adw.PreferencesGroup(title="Farad OS Firmware Image")
        self.fw_row = Adw.ActionRow(
            title="Firmware Image",
            subtitle="Searching for a compatible Farad OS build…",
        )
        self.fw_row.add_prefix(Gtk.Image(icon_name="application-x-firmware-symbolic"))

        self.dl_farad_btn = Gtk.Button(label="Download Latest", valign=Gtk.Align.CENTER, tooltip_text=f"Download latest release from GitHub ({FARAD_GITHUB_REPO})")
        self.dl_farad_btn.connect("clicked", lambda _b: self._download_latest_farad())
        self.fw_row.add_suffix(self.dl_farad_btn)

        choose_fw = Gtk.Button(label="Choose File…", valign=Gtk.Align.CENTER)
        choose_fw.connect("clicked", lambda _b: self._pick_firmware_file(for_factory=False))
        self.fw_row.add_suffix(choose_fw)
        grp_fw.add(self.fw_row)
        page.add(grp_fw)

        return page

    # ------------------------------------------------------------------
    # Step 3b: Restore Official Quansheng Factory Firmware
    # ------------------------------------------------------------------

    def _build_step_factory(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        grp_cat = Adw.PreferencesGroup(
            title="Official Quansheng Factory Firmware",
            description="Download official firmware from Quansheng or select a local .bin file. Packed Quansheng XOR-128 containers are unpacked and CRC-verified automatically.",
        )
        self.factory_list_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.factory_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.factory_list.add_css_class("boxed-list")
        grp_cat.add(self.factory_list)
        page.add(grp_cat)

        grp_src = Adw.PreferencesGroup(title="Select or Download Stock Image")
        self.factory_url_row = Adw.EntryRow(title="Direct Firmware URL (.bin)")
        self.factory_dl_btn = Gtk.Button(label="Download", valign=Gtk.Align.CENTER)
        self.factory_dl_btn.connect("clicked", lambda _b: self._download_factory_url())
        self.factory_url_row.add_suffix(self.factory_dl_btn)
        grp_src.add(self.factory_url_row)

        self.factory_fw_row = Adw.ActionRow(
            title="No Factory Image Selected",
            subtitle="Choose a downloaded Quansheng .bin file to restore your radio",
        )
        self.factory_fw_row.add_prefix(Gtk.Image(icon_name="application-x-firmware-symbolic"))
        pick_btn = Gtk.Button(label="Choose .bin…", valign=Gtk.Align.CENTER)
        pick_btn.add_css_class("suggested-action")
        pick_btn.connect("clicked", lambda _b: self._pick_firmware_file(for_factory=True))
        self.factory_fw_row.add_suffix(pick_btn)
        grp_src.add(self.factory_fw_row)
        page.add(grp_src)

        self._rebuild_factory_catalog("k1")
        return page

    def _rebuild_factory_catalog(self, model_id: str) -> None:
        clear_container(self.factory_list)
        for idx, entry in enumerate(factory_entries_for_model(model_id)):
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(entry.title),
                subtitle=GLib.markup_escape_text(entry.subtitle),
            )
            row.add_prefix(make_radio_image(20, color=(idx == 0)))
            if idx == 0:
                badge = Gtk.Label(label="Matched Model", valign=Gtk.Align.CENTER)
                badge.add_css_class("status-pill")
                badge.add_css_class("live")
                row.add_suffix(badge)
            open_btn = Gtk.Button(label="Quansheng Portal", valign=Gtk.Align.CENTER, tooltip_text=entry.portal_url)
            open_btn.connect("clicked", lambda _b, url=entry.portal_url: self._open_external_url(url))
            row.add_suffix(open_btn)
            self.factory_list.append(row)

    # ------------------------------------------------------------------
    # Step 4: Home Shell & Feel
    # ------------------------------------------------------------------

    def _build_step_shell(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        grp_sh = Adw.PreferencesGroup(
            title="Home Screen Style",
            description="Choose how apps appear on your radio's screen.",
        )
        sh_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12, homogeneous=True)
        for style_id, style_key, title, desc in (
            (0, "grid", "Icon Grid (3×2)", "Visual app tiles with quick number shortcuts"),
            (1, "list", "Kinetic List", "Fast scrolling list with crisp text labels"),
        ):
            btn = Gtk.Button()
            btn.add_css_class("card")
            btn.add_css_class("wizard-choice-card")
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8, halign=Gtk.Align.CENTER, margin_start=12, margin_end=12, margin_top=12, margin_bottom=12)
            preview = ShellPreviewCanvas(style_key)
            preview.set_halign(Gtk.Align.CENTER)
            box.append(preview)
            lbl = Gtk.Label(label=title)
            lbl.add_css_class("heading")
            box.append(lbl)
            sub = Gtk.Label(label=desc, wrap=True, justify=Gtk.Justification.CENTER)
            sub.add_css_class("caption")
            sub.add_css_class("dim-label")
            box.append(sub)
            btn.set_child(box)
            btn.connect("clicked", lambda _b, sid=style_id: self._select_shell_style(sid))
            sh_row.append(btn)
            self._shell_cards[style_id] = btn
        grp_sh.add(sh_row)
        page.add(grp_sh)

        grp_feel = Adw.PreferencesGroup(title="Startup, Display &amp; Sound")
        self.startup_row = Adw.ComboRow(
            title="Start On",
            subtitle="Which screen opens when you turn the radio on",
            model=Gtk.StringList.new(["Home Launcher", "Radio (VFO)"]),
        )
        self.startup_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "startup_app", int(r.get_selected())))
        grp_feel.add(self.startup_row)

        self.anim_row = Adw.ComboRow(
            title="Screen Animations",
            subtitle="Smooth transitions when scrolling menus",
            model=Gtk.StringList.new(["Off", "Fast", "Normal", "Smooth"]),
        )
        self.anim_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "ui_animations", int(r.get_selected())))
        grp_feel.add(self.anim_row)

        self.bl_row = Adw.ComboRow(
            title="Backlight Timeout",
            model=Gtk.StringList.new(["Off", "5 seconds", "10 seconds", "30 seconds", "1 minute", "Always On"]),
            selected=2,
        )
        self.bl_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "backlight_mode", int(r.get_selected())))
        grp_feel.add(self.bl_row)

        self.rgb_color_row = Adw.ComboRow(
            title="RGB Backlight Color",
            subtitle="UV-K10 Pro hardware PWM color preset",
            model=Gtk.StringList.new(["Amber", "Ice Cyan", "Emerald", "Cobalt", "Night Red", "Daylight", "Violet"]),
            selected=0,
            visible=False,
        )
        self.rgb_color_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "backlight_color", int(r.get_selected())))
        grp_feel.add(self.rgb_color_row)

        self.beep_row = Adw.ComboRow(
            title="Keypad Sound",
            model=Gtk.StringList.new(["Silent", "Soft Tone", "Click", "Double Pip"]),
            selected=1,
        )
        self.beep_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "key_beep", int(r.get_selected())))
        grp_feel.add(self.beep_row)

        self.roger_row = Adw.SwitchRow(
            title="Roger Beep",
            subtitle="Play a brief tone when you finish transmitting",
            active=False,
        )
        self.roger_row.connect("notify::active", lambda r, _p: setattr(self._plan, "roger_beep", bool(r.get_active())))
        grp_feel.add(self.roger_row)

        self.jingle_row = Adw.ComboRow(
            title="Power-On Chime",
            model=Gtk.StringList.new(["Silent", "Farad Chime", "Classic", "Chirp", "Retro"]),
            selected=1,
        )
        self.jingle_row.connect("notify::selected", lambda r, _p: setattr(self._plan, "boot_jingle", int(r.get_selected())))
        grp_feel.add(self.jingle_row)

        page.add(grp_feel)
        return page

    # ------------------------------------------------------------------
    # Step 5: Identity, Language, RTC Clock & CHIRP Channels
    # ------------------------------------------------------------------

    def _build_step_personalize(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()

        grp_id = Adw.PreferencesGroup(
            title="Your Radio",
            description="Shown on the boot screen and when connected to Farad Dock.",
        )
        self.callsign_row = Adw.EntryRow(title="Callsign or Name (optional)")
        self.callsign_row.connect("changed", lambda r: setattr(self._plan, "owner_callsign", r.get_text().strip()[:12]))
        grp_id.add(self.callsign_row)

        self.tag_row = Adw.EntryRow(title="Radio Label (optional, e.g. Field-1)")
        self.tag_row.connect("changed", lambda r: setattr(self._plan, "device_tag", r.get_text().strip()[:8]))
        grp_id.add(self.tag_row)
        page.add(grp_id)

        grp_lang = Adw.PreferencesGroup(
            title="Language",
            description="Companion bitmap fonts are bundled automatically when needed.",
        )
        lang_labels = ["English (Built-in)"]
        self._lang_codes = ["en"]
        for cat in discover_local_lang_catalogs():
            if cat["code"] == "en":
                continue
            self._lang_codes.append(cat["code"])
            lang_labels.append(f"{cat['name']} ({cat['ascii']})")
        self.lang_row = Adw.ComboRow(
            title="Radio Display Language",
            model=Gtk.StringList.new(lang_labels),
            selected=0,
        )
        self.lang_row.connect("notify::selected", self._on_lang_selected)
        grp_lang.add(self.lang_row)
        page.add(grp_lang)

        grp_rtc = Adw.PreferencesGroup(title="Clock &amp; Timezone")
        self.rtc_row = Adw.SwitchRow(
            title="Sync Radio Clock to This Computer",
            subtitle=f"Sets accurate UTC time and local timezone ({self._tz_label})",
            active=True,
        )
        self.rtc_row.connect("notify::active", lambda r, _p: setattr(self._plan, "sync_rtc", bool(r.get_active())))
        self.live_clock_lbl = Gtk.Label(label=time.strftime("%H:%M:%S"), valign=Gtk.Align.CENTER)
        self.live_clock_lbl.add_css_class("monospace")
        self.live_clock_lbl.add_css_class("dim-label")
        self.rtc_row.add_suffix(self.live_clock_lbl)
        grp_rtc.add(self.rtc_row)
        page.add(grp_rtc)

        # Optional CHIRP CSV Channel Import
        grp_ch = Adw.PreferencesGroup(
            title="Channels (Optional)",
            description="Import your existing CHIRP or RepeaterBook CSV channel list right away.",
        )
        self.chirp_row = Adw.ActionRow(
            title="CHIRP CSV Channel List",
            subtitle="None selected — keep existing channels",
        )
        self.chirp_row.add_prefix(Gtk.Image(icon_name="network-wireless-symbolic"))
        clear_ch = Gtk.Button(icon_name="edit-clear-symbolic", valign=Gtk.Align.CENTER, visible=False, tooltip_text="Clear selection")
        clear_ch.add_css_class("flat")
        clear_ch.connect("clicked", lambda _b: self._clear_chirp_csv())
        self.chirp_clear_btn = clear_ch
        self.chirp_row.add_suffix(clear_ch)
        pick_ch = Gtk.Button(label="Import CSV…", valign=Gtk.Align.CENTER)
        pick_ch.connect("clicked", lambda _b: self._pick_chirp_csv())
        self.chirp_row.add_suffix(pick_ch)
        grp_ch.add(self.chirp_row)
        page.add(grp_ch)

        return page

    # ------------------------------------------------------------------
    # Step 6: Select Apps
    # ------------------------------------------------------------------

    def _build_step_apps(self) -> Gtk.Widget:
        page = Adw.PreferencesPage()
        pkgs = [p for p in discover_workspace_packages(REPO_ROOT) if p.get("built_exists")]

        buckets: list[tuple[str, str, list[dict[str, Any]]]] = [
            ("Essentials", "Core daily-driver radio apps and notifications", []),
            ("Field &amp; Utilities", "Tools, scripting, beacons, clock &amp; media", []),
            ("System &amp; USB Modules", "Recovery, calibration, DFU and USB modes", []),
        ]
        for p in pkgs:
            grp = str(p.get("group") or "apps")
            fname = str(p.get("filename") or "")
            if grp == "core" or fname in ("vfo.pkg", "settings.pkg", "notifyd.dmn", "textinput.mod", "power.mod", "rtc.mod"):
                buckets[0][2].append(p)
            elif grp in ("sys", "usb"):
                buckets[2][2].append(p)
            else:
                buckets[1][2].append(p)

        self._app_switches.clear()
        for title, desc, items in buckets:
            if not items:
                continue
            grp = Adw.PreferencesGroup(title=title, description=desc)
            for p in items:
                fname = str(p["filename"])
                sz = int(p.get("size") or 0)
                sub = str(p.get("description") or "").strip() or f"{fname} · {fmt_size(sz)}"
                if sub and fmt_size(sz) not in sub:
                    sub = f"{sub} · {fmt_size(sz)}"
                sw = Adw.SwitchRow(
                    title=GLib.markup_escape_text(str(p.get("name") or fname)),
                    subtitle=GLib.markup_escape_text(sub),
                )
                sw.connect("notify::active", lambda _r, _p: self._sync_selected_apps())
                grp.add(sw)
                self._app_switches[fname] = (sw, sz)
            page.add(grp)

        if not self._app_switches:
            empty = Adw.StatusPage(
                icon_name="package-x-generic-symbolic",
                title="No Built Packages Found",
                description="Run './farad pkg' to build installable apps, or continue to finish radio setup.",
            )
            empty.add_css_class("compact")
            return empty

        return page

    # ------------------------------------------------------------------
    # Step 7: Animated Install Progress & Completion
    # ------------------------------------------------------------------

    def _build_step_install(self) -> Gtk.Widget:
        self.install_stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=280,
        )

        prog_page = Adw.PreferencesPage()
        grp_prog = Adw.PreferencesGroup()
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        card.add_css_class("card")
        card.add_css_class("wizard-progress-card")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        self.prog_headline = Gtk.Label(label="Ready to set up your radio", xalign=0, hexpand=True, ellipsize=3)
        self.prog_headline.add_css_class("heading")
        top.append(self.prog_headline)

        self.prog_speed = Gtk.Label(label="", valign=Gtk.Align.CENTER)
        self.prog_speed.add_css_class("caption")
        self.prog_speed.add_css_class("monospace")
        self.prog_speed.add_css_class("dim-label")
        top.append(self.prog_speed)
        card.append(top)

        self.prog_bar = Gtk.ProgressBar(fraction=0.0)
        self.prog_bar.add_css_class("wizard-bar")
        card.append(self.prog_bar)

        self.prog_sub = Gtk.Label(label="Keep the USB-C cable connected until setup finishes.", xalign=0, wrap=True)
        self.prog_sub.add_css_class("caption")
        self.prog_sub.add_css_class("dim-label")
        card.append(self.prog_sub)
        grp_prog.add(card)
        prog_page.add(grp_prog)

        self.stages_grp = Adw.PreferencesGroup(title="Setup Steps")
        prog_page.add(self.stages_grp)
        self.install_stack.add_named(prog_page, "progress")

        self.done_page = Adw.StatusPage(
            icon_name="emblem-ok-symbolic",
            title="Your Radio Is Ready!",
            description="Farad OS, preferences, and selected apps have been installed.",
        )
        self.done_page.add_css_class("compact")
        self.done_summary_lbl = Gtk.Label(label="", wrap=True, justify=Gtk.Justification.CENTER)
        self.done_summary_lbl.add_css_class("dim-label")
        self.done_page.set_child(self.done_summary_lbl)
        self.install_stack.add_named(self.done_page, "done")

        return self.install_stack

    # ------------------------------------------------------------------
    # Goal Selection & Detection
    # ------------------------------------------------------------------

    def _select_goal(self, goal: str) -> None:
        self._plan.goal = goal
        self._plan.skip_flash = (goal == GOAL_CONFIGURE)
        if goal == GOAL_RESTORE_FACTORY:
            self._plan.firmware_path = self._factory_fw_path
        elif goal == GOAL_INSTALL_FARAD:
            self._plan.firmware_path = self._farad_fw_path
        for gid, btn in self._goal_cards.items():
            if gid == goal:
                btn.add_css_class("selected-card")
            else:
                btn.remove_css_class("selected-card")
        flow = self._active_flow()
        self.stepper.set_steps([lbl for _id, lbl in flow])
        self._sync_nav()

    def _refresh_ports_and_probe(self, *, auto_probe: bool = True) -> None:
        ports = self.runtime.port_monitor.scan()
        self._ports: list[DetectedPort] = list(ports)

        labels: list[str] = []
        if self.runtime.link.connected and self.runtime.link.port:
            if not any(p.device == self.runtime.link.port for p in self._ports):
                self._ports.insert(
                    0,
                    DetectedPort(
                        device=self.runtime.link.port,
                        pretty_name=self.runtime.link.volume_name or self.runtime.link.port,
                        mode_hint="stock_bl" if self.runtime.link.link_mode == "stock_bl" else "rigwire",
                        is_quansheng=True,
                    ),
                )

        for p in self._ports:
            labels.append(f"{p.pretty_name} ({p.device})")
        if not labels:
            labels = ["No USB radio detected"]

        self.port_row.set_model(Gtk.StringList.new(labels))
        self.port_grp.set_visible(len(self._ports) > 0)

        if auto_probe:
            if self._ports:
                self._start_probe(self._ports[0])
            else:
                self._apply_probe_result(RadioProbeResult(state=STATE_UNKNOWN))

    def _on_port_selected(self, row: Adw.ComboRow, _pspec: Any) -> None:
        idx = int(row.get_selected())
        if hasattr(self, "_ports") and 0 <= idx < len(self._ports):
            self._start_probe(self._ports[idx])

    def _start_probe(self, pinfo: DetectedPort) -> None:
        self.detect_spinner.set_visible(True)
        self.detect_title.set_text("Checking radio…")
        self.detect_sub.set_text(f"Probing {pinfo.pretty_name} on {pinfo.device}")
        self.detect_badge.set_text("Probing")

        def _worker() -> None:
            res = probe_radio_state(self.runtime.link, pinfo.device, pinfo)
            GLib.idle_add(self._apply_probe_result, res)

        threading.Thread(target=_worker, daemon=True, name="farad-setup-probe").start()

    def _apply_probe_result(self, res: RadioProbeResult) -> bool:
        if self._closed:
            return False
        self._probe = res
        prof = model_profile(res.model_id)
        self._plan.port = res.port
        self._plan.model_id = res.model_id
        self._plan.nav_layout = prof.nav_layout
        self._plan.backlight_color = prof.default_backlight_color
        self.rgb_color_row.set_visible(prof.has_rgb_backlight)
        self.detect_spinner.set_visible(False)

        if res.state != STATE_UNKNOWN and prof.quirk_notes:
            self.detect_quirks_lbl.set_text(" · ".join(prof.quirk_notes))
            self.detect_quirks_lbl.set_visible(True)
        else:
            self.detect_quirks_lbl.set_visible(False)

        self._stop_bl_poll()
        clear_container(self.guide_box)
        self.guide_grp.set_visible(False)

        for cls in ("live", "dfu", "warn", "headless"):
            self.detect_badge.remove_css_class(cls)

        if res.state == STATE_FACTORY_BOOTLOADER:
            self.detect_title.set_text(f"{res.model_name} Ready to Flash")
            self.detect_sub.set_text(f"Factory Bootloader {res.bootloader_version} detected on {res.port}")
            self.detect_badge.set_text("Bootloader Ready")
            self.detect_badge.add_css_class("dfu")
            self.bak_source_row.set_subtitle("Radio is in bootloader mode (normal-mode CPS needed to read calibration)")
            self.bak_now_btn.set_sensitive(False)
            self.bak_calib_sw.set_active(False)
            self._plan.backup_calib = False
            if self._plan.goal == GOAL_CONFIGURE:
                self._select_goal(GOAL_INSTALL_FARAD)

        elif res.state == STATE_FACTORY_FIRMWARE:
            fw_lbl = res.firmware_name or "Factory Firmware"
            self.detect_title.set_text(f"{res.model_name} · {fw_lbl}")
            self.detect_sub.set_text("Detected running stock or third-party firmware. Back up calibration first, then enter bootloader to flash.")
            self.detect_badge.set_text(fw_lbl)
            self.detect_badge.add_css_class("warn")
            src_desc = "K8 CPS (0x020000 + Si4732 SSB patch)" if "k10" in res.model_id else "CPS EEPROM (0x1E00..0x2000 original 512 B)"
            self.bak_source_row.set_subtitle(GLib.markup_escape_text(f"{fw_lbl} · {src_desc}"))
            self.bak_now_btn.set_sensitive(True)
            self.bak_calib_sw.set_active(True)
            self._plan.backup_calib = True
            self._populate_factory_bootloader_guide()
            self._start_bl_poll()

        elif res.state == STATE_FARAD_FRESH:
            self.detect_title.set_text(f"{res.model_name} · Farad OS")
            self.detect_sub.set_text("Farad OS is installed and ready for personalization, clock sync & apps.")
            self.detect_badge.set_text("Ready to Configure")
            self.detect_badge.add_css_class("live")
            self.bak_source_row.set_subtitle("Farad OS · /sys/calib.dat &amp; KernFS snapshot")
            self.bak_now_btn.set_sensitive(True)
            self._select_goal(GOAL_CONFIGURE)

        elif res.state == STATE_FARAD_CONFIGURED:
            who = f" ({res.owner_callsign})" if res.owner_callsign else ""
            self.detect_title.set_text(f"{res.model_name}{who}")
            self.detect_sub.set_text(f"Running {res.firmware_name} with {res.installed_apps} app(s). Reconfigure, update, or revert to factory.")
            self.detect_badge.set_text("Farad OS Connected")
            self.detect_badge.add_css_class("live")
            self.bak_source_row.set_subtitle("Farad OS · /sys/calib.dat &amp; full .xfw snapshot")
            self.bak_now_btn.set_sensitive(True)
            if res.owner_callsign and not self.callsign_row.get_text():
                self.callsign_row.set_text(res.owner_callsign)
            self._populate_farad_reboot_guide()

        else:
            self.detect_title.set_text("Connect Your Radio")
            self.detect_sub.set_text("Plug your radio in via USB-C and turn it on, or hold PTT while powering on for bootloader mode.")
            self.detect_badge.set_text("Not Connected")
            self.bak_now_btn.set_sensitive(False)

        self._match_firmware_for_model(res.model_id)
        self._rebuild_factory_catalog(res.model_id)
        self._sync_nav()
        return False

    def _populate_factory_bootloader_guide(self) -> None:
        prof = model_profile(self._plan.model_id)
        self.guide_grp.set_title("Bootloader Entry (After Calibration Backup)")
        self.guide_grp.set_visible(True)
        lbl = Gtk.Label(
            label=f"Tip: Back up your original calibration first! When ready to flash:\n{prof.bootloader_steps}",
            xalign=0,
            wrap=True,
        )
        self.guide_box.append(lbl)
        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        row.append(Adw.Spinner())
        wait_lbl = Gtk.Label(label="Auto-detecting bootloader if you enter it now…", xalign=0, hexpand=True)
        wait_lbl.add_css_class("caption")
        wait_lbl.add_css_class("accent")
        row.append(wait_lbl)
        self.guide_box.append(row)

    def _populate_farad_reboot_guide(self) -> None:
        self.guide_grp.set_title("Quick Bootloader Control")
        self.guide_grp.set_visible(True)
        row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        lbl = Gtk.Label(
            label="Farad Dock will reboot your radio into bootloader mode automatically when flashing, or you can enter it now.",
            xalign=0,
            wrap=True,
            hexpand=True,
        )
        lbl.add_css_class("caption")
        lbl.add_css_class("dim-label")
        row.append(lbl)
        btn = Gtk.Button(label="Reboot to Bootloader", valign=Gtk.Align.CENTER)
        btn.connect("clicked", lambda _b: self._reboot_farad_to_bootloader())
        row.append(btn)
        self.guide_box.append(row)

    def _reboot_farad_to_bootloader(self) -> None:
        if not self.runtime.link.is_rigwire:
            return
        try:
            self.runtime.link.reboot(REBOOT_BOOTLOADER)
            self._on_toast("Rebooting radio into bootloader…")
            self._start_bl_poll()
        except Exception as exc:
            self._on_toast(f"Reboot failed: {exc}")

    def _start_bl_poll(self) -> None:
        self._stop_bl_poll()
        self._bl_poll_id = GLib.timeout_add(650, self._poll_bootloader_tick)

    def _stop_bl_poll(self) -> None:
        if self._bl_poll_id:
            GLib.source_remove(self._bl_poll_id)
            self._bl_poll_id = 0

    def _poll_bootloader_tick(self) -> bool:
        if self._closed or self._current_page_id() != "detect" or self._running:
            self._bl_poll_id = 0
            return False

        def _worker() -> None:
            ports = self.runtime.port_monitor.scan()
            cand_port = next((p.device for p in ports if p.mode_hint == "stock_bl" and p.is_quansheng), "") or self._plan.port
            if not cand_port:
                return
            bl = probe_bootloader_beacon(cand_port, duration_s=0.35)
            if bl is not None:
                res = probe_radio_state(self.runtime.link, cand_port)
                if res.state == STATE_FACTORY_BOOTLOADER:
                    GLib.idle_add(self._on_bootloader_auto_detected, res)

        threading.Thread(target=_worker, daemon=True, name="farad-setup-bl-poll").start()
        return True

    def _on_bootloader_auto_detected(self, res: RadioProbeResult) -> bool:
        if self._closed:
            return False
        self._stop_bl_poll()
        self._apply_probe_result(res)
        self._on_toast(f"Bootloader {res.bootloader_version} detected!")
        return False

    # ------------------------------------------------------------------
    # Immediate Calibration Backup & Forensic Health Check
    # ------------------------------------------------------------------

    def _pick_backup_dir(self) -> None:
        dlg = Gtk.FileDialog(title="Choose Backup Folder")

        def _done(d: Gtk.FileDialog, res: Any) -> None:
            try:
                f = d.select_folder_finish(res)
            except Exception:
                return
            if f and f.get_path():
                self._plan.backup_dir = f.get_path()
                self.bak_dir_row.set_subtitle(GLib.markup_escape_text(f.get_path()))

        dlg.select_folder(self.win, None, _done)

    def _run_immediate_backup(self) -> None:
        if self._backup_busy:
            return
        self._backup_busy = True
        self.bak_now_btn.set_sensitive(False)
        self.bak_now_btn.set_label("Backing Up…")
        self.bak_health_grp.set_visible(True)
        self.bak_prog_bar.set_visible(True)
        self.bak_prog_bar.set_fraction(0.05)
        self.bak_health_row.set_title("Reading factory calibration…")
        self.bak_health_row.set_subtitle("Keep the radio powered ON and connected")

        def _prog(f: float, msg: str) -> None:
            GLib.idle_add(lambda: (self.bak_prog_bar.set_fraction(max(0.0, min(1.0, f))), self.bak_health_row.set_subtitle(GLib.markup_escape_text(msg)), False)[2])

        def _worker() -> None:
            try:
                lk = self.runtime.link
                if lk.is_rigwire:
                    res = backup_farad_calib_and_snapshot(lk, full_snapshot=self._plan.backup_full, progress_cb=_prog)
                elif "k10" in self._plan.model_id.lower():
                    res = backup_k10pro_stock_calib(self._plan.port, full_flash=self._plan.backup_full, progress_cb=_prog)
                else:
                    res = backup_k1_k5_stock_eeprom(self._plan.port, full_eeprom=self._plan.backup_full, progress_cb=_prog)
                save_backup_bundle(res, Path(self._plan.backup_dir) if self._plan.backup_dir else DEFAULT_BACKUP_DIR)
                GLib.idle_add(self._on_backup_done, res)
            except Exception as exc:
                GLib.idle_add(self._on_backup_error, str(exc))

        threading.Thread(target=_worker, daemon=True, name="farad-setup-backup").start()

    def _on_backup_done(self, res: BackupResult) -> bool:
        if self._closed:
            return False
        self._backup_busy = False
        self._plan.backup_completed = True
        self.bak_prog_bar.set_visible(False)
        self.bak_now_btn.set_label("Backed Up")
        self.bak_now_btn.set_sensitive(True)

        insp = res.inspection
        if insp.is_clean:
            self.bak_health_icon.set_from_icon_name("emblem-ok-symbolic")
            self.bak_health_icon.add_css_class("success")
            self.bak_health_row.set_title(GLib.markup_escape_text(f"Clean Calibration · {insp.pcb_revision}"))
        else:
            self.bak_health_icon.set_from_icon_name("dialog-warning-symbolic")
            self.bak_health_icon.add_css_class("warning")
            self.bak_health_row.set_title(GLib.markup_escape_text(f"{len(insp.issues)} Issue(s) Detected · {insp.pcb_revision}"))

        files_txt = ", ".join(res.files_written)
        self.bak_health_row.set_subtitle(
            GLib.markup_escape_text(
                f"XTAL trim {insp.xtal_trim:+d} · Saved {files_txt} to {res.saved_dir}"
            )
        )
        self._on_toast(f"Calibration backed up to {res.saved_dir.name if res.saved_dir else 'Farad Backups'}")
        return False

    def _on_backup_error(self, err: str) -> bool:
        if self._closed:
            return False
        self._backup_busy = False
        self.bak_prog_bar.set_visible(False)
        self.bak_now_btn.set_label("Retry Backup")
        self.bak_now_btn.set_sensitive(True)
        self.bak_health_icon.set_from_icon_name("dialog-warning-symbolic")
        self.bak_health_row.set_title("Backup Failed")
        self.bak_health_row.set_subtitle(GLib.markup_escape_text(err))
        self._on_toast(f"Backup failed: {err}")
        return False

    # ------------------------------------------------------------------
    # Firmware, Downloads, Flavor, Shell, Language, CHIRP & Apps
    # ------------------------------------------------------------------

    def _open_external_url(self, url: str) -> None:
        try:
            Gtk.UriLauncher(uri=url).launch(self.win, None, None)
        except Exception as exc:
            self._on_toast(f"Could not open URL: {exc}")

    def _download_latest_farad(self) -> None:
        if self._dl_busy:
            return
        self._dl_busy = True
        self.dl_farad_btn.set_sensitive(False)
        self.dl_farad_btn.set_label("Checking…")

        def _worker() -> None:
            try:
                rels = fetch_github_releases(FARAD_GITHUB_REPO, limit=5)
                want_k10 = "k10" in self._plan.model_id.lower()
                chosen_asset: dict[str, Any] | None = None
                for rel in rels:
                    for a in rel.get("assets", []):
                        nm = str(a.get("name", "")).lower()
                        if want_k10 and "k10" in nm:
                            chosen_asset = a
                            break
                        if not want_k10 and "k10" not in nm:
                            chosen_asset = a
                            break
                    if chosen_asset:
                        break
                if not chosen_asset:
                    raise ValueError(f"No matching release asset found in {FARAD_GITHUB_REPO}")
                dest, info = download_firmware_url(
                    str(chosen_asset["url"]),
                    expected_sha256=str(chosen_asset.get("digest", "")),
                    progress_cb=lambda f, m: GLib.idle_add(lambda: (self.fw_row.set_subtitle(GLib.markup_escape_text(m)), False)[1]),
                )
                GLib.idle_add(self._on_firmware_selected, str(dest), info, False)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Download failed: {exc}")
            finally:
                GLib.idle_add(lambda: (setattr(self, "_dl_busy", False), self.dl_farad_btn.set_sensitive(True), self.dl_farad_btn.set_label("Download Latest"), False)[3])

        threading.Thread(target=_worker, daemon=True, name="farad-setup-dl").start()

    def _download_factory_url(self) -> None:
        url = self.factory_url_row.get_text().strip()
        if not url or self._dl_busy:
            return
        self._dl_busy = True
        self.factory_dl_btn.set_sensitive(False)
        self.factory_dl_btn.set_label("Downloading…")

        def _worker() -> None:
            try:
                dest, info = download_firmware_url(
                    url,
                    progress_cb=lambda f, m: GLib.idle_add(lambda: (self.factory_fw_row.set_subtitle(GLib.markup_escape_text(m)), False)[1]),
                )
                GLib.idle_add(self._on_firmware_selected, str(dest), info, True)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Download failed: {exc}")
            finally:
                GLib.idle_add(lambda: (setattr(self, "_dl_busy", False), self.factory_dl_btn.set_sensitive(True), self.factory_dl_btn.set_label("Download"), False)[3])

        threading.Thread(target=_worker, daemon=True, name="farad-factory-dl").start()

    def _apply_flavor(self, fid: str, *, update_ui: bool = True) -> None:
        fl = flavor_by_id(fid)
        self._plan.flavor_id = fl.id
        self._plan.launcher_style = fl.launcher_style
        self._plan.startup_app = fl.startup_app
        self._plan.ui_animations = fl.ui_animations
        self._plan.boot_jingle = fl.boot_jingle
        self._plan.selected_packages = [p for p in fl.packages if p in self._app_switches]

        if update_ui:
            for k, btn in self._flavor_cards.items():
                if k == fl.id:
                    btn.add_css_class("selected-card")
                else:
                    btn.remove_css_class("selected-card")
            self._select_shell_style(fl.launcher_style)
            self.startup_row.set_selected(fl.startup_app)
            self.anim_row.set_selected(fl.ui_animations)
            self.jingle_row.set_selected(fl.boot_jingle)
            want = set(fl.packages)
            for fname, (sw, _sz) in self._app_switches.items():
                sw.set_active(fname in want)
            self._sync_selected_apps()

    def _select_shell_style(self, style_id: int) -> None:
        self._plan.launcher_style = int(style_id)
        for sid, btn in self._shell_cards.items():
            if sid == style_id:
                btn.add_css_class("selected-card")
            else:
                btn.remove_css_class("selected-card")

    def _match_firmware_for_model(self, model_id: str) -> None:
        self._fw_match_gen += 1
        gen = self._fw_match_gen
        if not self._farad_fw_path:
            self.fw_row.set_title("Searching Firmware…")
            self.fw_row.set_subtitle("Scanning local Farad OS builds…")

        def _worker() -> None:
            found = find_firmware_for_model(model_id, REPO_ROOT)
            GLib.idle_add(self._on_firmware_matched, gen, found)

        threading.Thread(target=_worker, daemon=True, name="farad-setup-fw-match").start()

    def _on_firmware_matched(self, gen: int, found: tuple[Path, dict[str, Any]] | None) -> bool:
        if self._closed or gen != self._fw_match_gen:
            return False
        if found is not None:
            path, info = found
            self._farad_fw_path = str(path)
            if self._plan.goal == GOAL_INSTALL_FARAD:
                self._plan.firmware_path = self._farad_fw_path
            self._fw_info = info
            self.fw_row.set_title(GLib.markup_escape_text(path.name))
            self.fw_row.set_subtitle(
                GLib.markup_escape_text(f"{info.get('format', 'BIN')} · {fmt_size(int(info.get('size', 0)))} · Ready for {self._probe.model_name}")
            )
        else:
            self._fw_info = None
            if not self._farad_fw_path:
                self.fw_row.set_title("No Local Firmware Build Found")
                self.fw_row.set_subtitle("Download Latest from GitHub or choose a local .xfw / .bin file")
        self._sync_nav()
        return False

    def _pick_firmware_file(self, *, for_factory: bool) -> None:
        title = "Select Official Quansheng Factory Firmware (.bin)" if for_factory else "Select Farad OS Firmware (.xfw or .bin)"
        dlg = Gtk.FileDialog(title=title)
        flt = Gtk.FileFilter()
        flt.set_name("Firmware Images (*.xfw, *.bin)")
        flt.add_pattern("*.xfw")
        flt.add_pattern("*.bin")
        store = Gio.ListStore.new(Gtk.FileFilter)
        store.append(flt)
        dlg.set_filters(store)

        def _done(d: Gtk.FileDialog, res: Any) -> None:
            try:
                f = d.open_finish(res)
            except Exception:
                return
            if not f or not f.get_path():
                return
            fpath = f.get_path()
            target_row = self.factory_fw_row if for_factory else self.fw_row
            target_row.set_title(GLib.markup_escape_text(Path(fpath).name))
            target_row.set_subtitle("Verifying firmware image…")

            def _worker() -> None:
                try:
                    info = inspect_firmware_file(fpath, verify_root=False)
                except Exception as exc:
                    GLib.idle_add(self._on_toast, f"Invalid firmware image: {exc}")
                    return
                GLib.idle_add(self._on_firmware_selected, fpath, info, for_factory)

            threading.Thread(target=_worker, daemon=True, name="farad-setup-fw-inspect").start()

        dlg.open(self.win, None, _done)

    def _on_firmware_selected(self, path: str, info: dict[str, Any], for_factory: bool) -> bool:
        if self._closed:
            return False
        compat, warn_msg = firmware_matches_model(self._plan.model_id, info)
        if not compat:
            self._on_toast(warn_msg)
            target_row = self.factory_fw_row if for_factory else self.fw_row
            target_row.set_title(GLib.markup_escape_text(Path(path).name))
            target_row.set_subtitle(GLib.markup_escape_text(f"⚠ {warn_msg}"))
            return False
        name = GLib.markup_escape_text(Path(path).name)
        summary = GLib.markup_escape_text(str(info.get("summary") or fmt_size(int(info.get("size", 0)))))
        if for_factory:
            self._factory_fw_path = path
            if self._plan.goal == GOAL_RESTORE_FACTORY:
                self._plan.firmware_path = path
            self.factory_fw_row.set_title(name)
            self.factory_fw_row.set_subtitle(summary)
        else:
            self._farad_fw_path = path
            if self._plan.goal == GOAL_INSTALL_FARAD:
                self._plan.firmware_path = path
            self._fw_info = info
            self.fw_row.set_title(name)
            self.fw_row.set_subtitle(summary)
        self._sync_nav()
        return False

    def _pick_chirp_csv(self) -> None:
        dlg = Gtk.FileDialog(title="Select CHIRP / RepeaterBook CSV")
        flt = Gtk.FileFilter()
        flt.set_name("CSV Channel Lists (*.csv)")
        flt.add_pattern("*.csv")
        store = Gio.ListStore.new(Gtk.FileFilter)
        store.append(flt)
        dlg.set_filters(store)

        def _done(d: Gtk.FileDialog, res: Any) -> None:
            try:
                f = d.open_finish(res)
            except Exception:
                return
            if f and f.get_path():
                self._plan.chirp_csv_path = f.get_path()
                self.chirp_row.set_subtitle(GLib.markup_escape_text(Path(f.get_path()).name))
                self.chirp_clear_btn.set_visible(True)

        dlg.open(self.win, None, _done)

    def _clear_chirp_csv(self) -> None:
        self._plan.chirp_csv_path = ""
        self.chirp_row.set_subtitle("None selected — keep existing channels")
        self.chirp_clear_btn.set_visible(False)

    def _on_lang_selected(self, row: Adw.ComboRow, _pspec: Any) -> None:
        idx = int(row.get_selected())
        if 0 <= idx < len(self._lang_codes):
            self._plan.lang_code = self._lang_codes[idx]

    def _sync_selected_apps(self) -> None:
        chosen: list[str] = []
        total_bytes = 0
        for fname, (sw, sz) in self._app_switches.items():
            if sw.get_active():
                chosen.append(fname)
                total_bytes += sz
        self._plan.selected_packages = chosen
        if self._current_page_id() == "apps":
            self.footer_hint.set_text(f"{len(chosen)} app{'s' if len(chosen) != 1 else ''} selected · {fmt_size(total_bytes)}")

    def _tick_clock_label(self) -> bool:
        if self._closed:
            self._clock_tick_id = 0
            return False
        self.live_clock_lbl.set_text(datetime.datetime.now().strftime("%H:%M:%S"))
        return True

    # ------------------------------------------------------------------
    # Navigation & Execution
    # ------------------------------------------------------------------

    def _jump_to_step(self, idx: int) -> None:
        if self._running or self._completed:
            return
        self._set_step(idx)

    def _go_back(self) -> None:
        if self._running:
            return
        if self._step > 0:
            self._set_step(self._step - 1)

    def _go_next(self) -> None:
        if self._completed:
            self.dialog.close()
            return
        if self._running:
            return
        flow = self._active_flow()
        if self._step < len(flow) - 1:
            self._set_step(self._step + 1)
            if self._current_page_id() == "install":
                self._start_install()

    def _set_step(self, idx: int) -> None:
        flow = self._active_flow()
        idx = max(0, min(len(flow) - 1, idx))
        self._step = idx
        self.stepper.set_step(idx)
        page_id = flow[idx][0]
        self.stack.set_visible_child_name(page_id)
        if page_id != "detect":
            self._stop_bl_poll()
        self._sync_nav()

    def _sync_nav(self) -> None:
        flow = self._active_flow()
        page_id = self._current_page_id()
        is_penultimate = (self._step == len(flow) - 2)

        if self._completed:
            self.back_btn.set_visible(False)
            self.next_btn.set_label("Done")
            self.next_btn.set_sensitive(True)
            self.footer_hint.set_text("")
            return

        if self._running:
            self.back_btn.set_visible(False)
            self.next_btn.set_label("Working…")
            self.next_btn.set_sensitive(False)
            return

        self.back_btn.set_visible(self._step > 0)

        if page_id == "detect":
            can_go = self._probe.state != STATE_UNKNOWN
            if self._plan.goal == GOAL_CONFIGURE and not self._probe.is_farad:
                can_go = False
            self.next_btn.set_label("Continue")
            self.next_btn.set_sensitive(can_go)
            if self._probe.state == STATE_UNKNOWN:
                self.footer_hint.set_text("Connect a radio to begin")
            elif self._plan.goal == GOAL_CONFIGURE and not self._probe.is_farad:
                self.footer_hint.set_text("Install Farad OS first to personalize this radio")
            else:
                self.footer_hint.set_text(self._probe.model_name)
        elif page_id == "flavor":
            has_fw = bool(self._plan.firmware_path)
            self.next_btn.set_label("Continue")
            self.next_btn.set_sensitive(has_fw)
            self.footer_hint.set_text("" if has_fw else "Download or choose a Farad OS image to continue")
        elif page_id == "factory":
            has_fw = bool(self._plan.firmware_path)
            self.next_btn.set_label("Restore Factory Firmware")
            self.next_btn.set_sensitive(has_fw)
            self.footer_hint.set_text("" if has_fw else "Choose an official Quansheng .bin file to continue")
        elif is_penultimate:
            self.next_btn.set_label("Apply & Finish" if self._plan.goal == GOAL_CONFIGURE else "Install & Finish")
            self.next_btn.set_sensitive(True)
            if page_id == "apps":
                self._sync_selected_apps()
        else:
            self.next_btn.set_label("Continue")
            self.next_btn.set_sensitive(True)
            self.footer_hint.set_text(f"Step {self._step + 1} of {len(flow)}")

    def _start_install(self) -> None:
        self._running = True
        self._completed = False
        self._cancel_ev.clear()
        self.dialog.set_can_close(False)
        self.stepper.set_busy(True)
        self.install_stack.set_visible_child_name("progress")
        self.prog_bar.set_fraction(0.0)
        self.prog_speed.set_text("")
        self.prog_headline.set_text(
            "Restoring factory firmware…" if self._plan.goal == GOAL_RESTORE_FACTORY else "Starting radio setup…"
        )
        self._sync_nav()

        for _sid, (row, _box) in self._stage_widgets.items():
            self.stages_grp.remove(row)
        self._stage_widgets.clear()

        for st in build_stage_list(self._plan):
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(st.title),
                subtitle=GLib.markup_escape_text(st.subtitle),
            )
            icon_box = Gtk.Box(valign=Gtk.Align.CENTER, halign=Gtk.Align.CENTER)
            dot = Gtk.Image(icon_name="radio-symbolic")
            dot.add_css_class("dim-label")
            icon_box.append(dot)
            row.add_prefix(icon_box)
            self.stages_grp.add(row)
            self._stage_widgets[st.id] = (row, icon_box)

        def _on_stage(sid: str, status: str, detail: str) -> None:
            GLib.idle_add(self._ui_update_stage, sid, status, detail)

        def _on_progress(frac: float, headline: str, speed: str) -> None:
            GLib.idle_add(self._ui_update_progress, frac, headline, speed)

        def _worker() -> None:
            try:
                summary = run_setup_pipeline(
                    self._plan,
                    self.runtime,
                    on_stage=_on_stage,
                    on_progress=_on_progress,
                    cancel_ev=self._cancel_ev,
                )
                GLib.idle_add(self._on_install_success, summary)
            except Exception as exc:
                GLib.idle_add(self._on_install_error, str(exc))

        threading.Thread(target=_worker, daemon=True, name="farad-setup-runner").start()

    def _ui_update_stage(self, sid: str, status: str, detail: str) -> bool:
        if self._closed or sid not in self._stage_widgets:
            return False
        row, icon_box = self._stage_widgets[sid]
        clear_container(icon_box)
        if detail:
            row.set_subtitle(GLib.markup_escape_text(detail))
        if status == "active":
            icon_box.append(Adw.Spinner())
        elif status == "done":
            ic = Gtk.Image(icon_name="emblem-ok-symbolic")
            ic.add_css_class("success")
            icon_box.append(ic)
        elif status == "error":
            ic = Gtk.Image(icon_name="dialog-warning-symbolic")
            ic.add_css_class("warning")
            icon_box.append(ic)
        return False

    def _ui_update_progress(self, frac: float, headline: str, speed: str) -> bool:
        if self._closed:
            return False
        self.prog_bar.set_fraction(max(0.0, min(1.0, float(frac))))
        self.prog_headline.set_text(headline)
        self.prog_speed.set_text(speed)
        return False

    def _on_install_success(self, summary: dict[str, Any]) -> bool:
        if self._closed:
            return False
        self._running = False
        self._completed = True
        self.dialog.set_can_close(True)
        self.stepper.set_busy(False)
        self.stepper.set_completed_all(True)

        is_restore = summary.get("goal") == GOAL_RESTORE_FACTORY
        if is_restore:
            self.done_page.set_title("Factory Firmware Restored")
            self.done_page.set_description("Your radio has been reverted to official Quansheng stock firmware.")
        else:
            self.done_page.set_title("Your Radio Is Ready!")
            self.done_page.set_description("Farad OS, preferences, and selected apps have been installed.")

        bits: list[str] = []
        if summary.get("backup_dir"):
            bits.append(f"Backup saved ({Path(summary['backup_dir']).name})")
        if summary.get("flashed"):
            bits.append("Factory FW restored" if is_restore else "Farad OS installed")
        if summary.get("rtc_synced"):
            bits.append("Clock synced")
        if summary.get("language_installed"):
            bits.append(f"Language: {summary['language_installed']}")
        ch_n = int(summary.get("channels_imported") or 0)
        if ch_n:
            bits.append(f"{ch_n} channels imported")
        apps_n = len(summary.get("apps_installed") or [])
        if apps_n:
            bits.append(f"{apps_n} app{'s' if apps_n != 1 else ''} installed")
        elapsed = float(summary.get("elapsed_s") or 0.0)
        bits.append(f"Finished in {elapsed:.1f}s")

        self.done_summary_lbl.set_text(" · ".join(bits))
        self.install_stack.set_visible_child_name("done")
        self._sync_nav()
        self._on_toast("Factory firmware restored!" if is_restore else "Radio setup complete!")
        return False

    def _on_install_error(self, message: str) -> bool:
        if self._closed:
            return False
        self._running = False
        self.dialog.set_can_close(True)
        self.stepper.set_busy(False)
        self.prog_headline.set_text("Setup paused")
        self.prog_sub.set_text(message)
        self.back_btn.set_visible(True)
        self.next_btn.set_label("Retry")
        self.next_btn.set_sensitive(True)
        self._on_toast(f"Setup error: {message}")
        return False

    def _on_closed(self, _dlg: Adw.Dialog) -> None:
        self._closed = True
        self._cancel_ev.set()
        self._stop_bl_poll()
        if self._clock_tick_id:
            GLib.source_remove(self._clock_tick_id)
            self._clock_tick_id = 0


def open_setup_wizard(
    win: Adw.ApplicationWindow,
    runtime: DockRuntime,
    *,
    on_toast: Callable[[str], None],
    initial_probe: RadioProbeResult | None = None,
) -> RadioSetupWizard:
    """Create and present the First-Time Radio Setup & Lifecycle Wizard dialog."""
    wiz = RadioSetupWizard(win, runtime, on_toast=on_toast, initial_probe=initial_probe)
    wiz.present()
    return wiz
