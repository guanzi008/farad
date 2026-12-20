"""Built-in Emulator Studio plugin: live Cortex-M0+ debugger, virtual RF air bench & silicon inspector."""

from __future__ import annotations

import shutil
import subprocess
import tempfile
import threading
from pathlib import Path
from typing import Any

from ... import REPO_ROOT
from ...device.firmware import inspect_firmware_file
from ..api import PluginContext, PluginManifest


def _dbm_to_s_unit(dbm: int) -> str:
    """Convert RSSI dBm to standard VHF/UHF S-unit string (S9 = -73 dBm, 6 dB/S)."""
    if dbm >= -73:
        over = dbm + 73
        return f"S9+{over}" if over >= 3 else "S9"
    s = max(0, min(9, int(round(9 + (dbm + 73) / 6.0))))
    return f"S{s}"


EMU_TARGETS: tuple[tuple[str, str, str], ...] = (
    ("UV-K1", "UV-K1 / K5", "PY32F071 · 0x0800_2800 · Mono ST7565 · 7.0x BL"),
    ("UV-K10Pro", "UV-K10 Pro", "PY32F071 · 0x0800_2000 · RGB ST7565 · PB7 · 8.0x BL"),
)


def _find_target_firmware(target: str) -> Path | None:
    """Return the newest local ELF/BIN firmware matching `target` (`UV-K1` or `UV-K10Pro`)."""
    dist = REPO_ROOT / "target" / "dist"
    if target == "UV-K10Pro":
        if dist.is_dir():
            for pat in ("*uv-k10pro*.elf", "*uv-k10pro*.bin"):
                hits = sorted(dist.glob(pat), key=lambda p: p.stat().st_mtime, reverse=True)
                if hits:
                    return hits[0]
        return None
    if dist.is_dir():
        for pat in ("*uv-k1-*.elf", "*uv-k1-*.bin"):
            hits = sorted(dist.glob(pat), key=lambda p: p.stat().st_mtime, reverse=True)
            if hits:
                return hits[0]
    for rel in (
        "target/thumbv6m-none-eabi/release/firmware",
        "target/firmware.bin",
        "target/farad.elf",
    ):
        p = REPO_ROOT / rel
        if p.is_file():
            return p
    return None


class _ElfSymbolResolver:
    """Cached ARMv6-M ELF symbol/source-line resolver using llvm-addr2line or arm-none-eabi-addr2line."""

    def __init__(self) -> None:
        self._tool = shutil.which("llvm-addr2line") or shutil.which("arm-none-eabi-addr2line") or shutil.which("addr2line")
        self._cache: dict[tuple[str, float, int], str] = {}
        self.target: str = "UV-K1"

    def _find_elf(self) -> Path | None:
        p = _find_target_firmware(self.target)
        if p is not None and (p.suffix == ".elf" or p.name == "firmware"):
            return p
        for rel in (
            "target/thumbv6m-none-eabi/release/firmware",
            "target/farad.elf",
            "target/thumbv6m-none-eabi/debug/firmware",
        ):
            cand = REPO_ROOT / rel
            if cand.is_file():
                return cand
        return None

    def resolve(self, addr: int) -> str:
        if not self._tool or addr < 0x0800_0000 or addr >= 0x0804_0000:
            return ""
        elf = self._find_elf()
        if elf is None:
            return ""
        try:
            mtime = elf.stat().st_mtime
        except OSError:
            return ""
        key = (str(elf), mtime, addr & ~1)
        if key in self._cache:
            return self._cache[key]
        try:
            res = subprocess.run(
                [self._tool, "-f", "-C", "-s", "-e", str(elf), f"0x{addr & ~1:08x}"],
                capture_output=True,
                text=True,
                timeout=0.35,
            )
            lines = [ln.strip() for ln in res.stdout.splitlines() if ln.strip()]
            if len(lines) >= 2 and lines[0] != "??":
                fn = lines[0]
                loc = "" if lines[1].startswith("?") else f" ({lines[1]})"
                out = f"{fn}{loc}"
            else:
                out = ""
        except Exception:
            out = ""
        if len(self._cache) > 512:
            self._cache.clear()
        self._cache[key] = out
        return out


class EmulatorStudioPlugin:
    """First-party developer studio for deep live inspection and control of `farad-emu`."""

    manifest = PluginManifest(
        id="farad.emulator-studio",
        name="Emulator Studio",
        version="2.0.0",
        description="Live Cortex-M0+ debugger, virtual RF air bench, snapshots & PY32F071 silicon inspector.",
        capabilities=("events.subscribe", "ui.page", "ui.action", "radio.read", "emu.debug"),
        icon="applications-engineering-symbolic",
        builtin=True,
    )

    def __init__(self) -> None:
        self._ctx: PluginContext | None = None
        self._page: _EmulatorStudioPage | None = None

    def activate(self, ctx: PluginContext) -> None:
        self._ctx = ctx
        ctx.register_page(
            "studio",
            "Emulator",
            "applications-engineering-symbolic",
            self._build_page,
            section="Device & Hardware",
            order=49,
            subtitle="Live CPU debugger, virtual RF air & silicon inspector",
        )
        ctx.register_action(
            "boot-firmware",
            "Emulator: Boot Application Firmware",
            lambda: self._switch_boot("firmware"),
            subtitle="Cold-boot farad-emu cleanly into firmware",
            mutates=True,
        )
        ctx.register_action(
            "boot-bootloader",
            "Emulator: Enter Bootloader DFU",
            lambda: self._switch_boot("bootloader"),
            subtitle="Switch farad-emu into Stock Bootloader DFU mode",
            mutates=True,
        )
        ctx.register_action(
            "boot-recovery",
            "Emulator: Boot Safe Recovery",
            lambda: self._switch_boot("recovery"),
            subtitle="Cold-boot farad-emu with Side1+Side2 recovery chord",
            mutates=True,
        )
        ctx.register_action(
            "toggle-halt",
            "Emulator: Halt / Resume CPU",
            self._toggle_halt,
            subtitle="Freeze or resume live Cortex-M0+ execution",
            mutates=True,
        )
        ctx.register_action(
            "step-cpu",
            "Emulator: Single-Step CPU",
            lambda: self._step_cpu(1),
            subtitle="Execute 1 Thumb instruction while halted",
            mutates=True,
        )
        ctx.register_action(
            "snap-save",
            "Emulator: Save Quick Snapshot",
            lambda: self._snap_op("snapshot_save"),
            subtitle="Capture full CPU, SRAM, LCD & RF state in < 1 ms",
            mutates=True,
        )
        ctx.register_action(
            "snap-restore",
            "Emulator: Restore Quick Snapshot",
            lambda: self._snap_op("snapshot_restore"),
            subtitle="Rewind virtual radio to saved quick snapshot",
            mutates=True,
        )
        ctx.subscribe("link.connected", lambda _e: self._refresh_page(), main_thread=True)
        ctx.subscribe("link.disconnected", lambda _e: self._refresh_page(), main_thread=True)

    def deactivate(self) -> None:
        if self._page is not None:
            self._page.stop_timer()
        self._page = None
        self._ctx = None

    def _switch_boot(self, mode: str) -> None:
        assert self._ctx is not None
        if not self._ctx.is_emulated:
            self._ctx.toast("Connect to a farad-emu instance first")
            return
        res = self._ctx.link.emu_switch_boot_mode(mode)
        if res and res.get("ok"):
            self._ctx.toast(f"Emulator switching to {mode}…")
        else:
            self._ctx.toast(f"Failed to switch boot mode ({mode})")

    def _toggle_halt(self) -> None:
        assert self._ctx is not None
        if not self._ctx.is_emulated:
            self._ctx.toast("Connect to a farad-emu instance first")
            return
        st = self._ctx.emu_ctl("status") or {}
        cmd = "resume" if st.get("halted") else "halt"
        res = self._ctx.emu_ctl(cmd)
        if res and res.get("ok"):
            self._ctx.toast(f"CPU {'resumed' if cmd == 'resume' else 'halted'} at 0x{int(res.get('pc', 0)):08X}")
            self._refresh_page()

    def _step_cpu(self, count: int = 1) -> None:
        assert self._ctx is not None
        if not self._ctx.is_emulated:
            self._ctx.toast("Connect to a farad-emu instance first")
            return
        res = self._ctx.emu_ctl("step", count=count)
        if res and res.get("ok"):
            self._ctx.toast(f"Stepped {count} → PC 0x{int(res.get('pc', 0)):08X}")
            self._refresh_page()

    def _snap_op(self, cmd: str) -> None:
        assert self._ctx is not None
        if not self._ctx.is_emulated:
            self._ctx.toast("Connect to a farad-emu instance first")
            return
        res = self._ctx.emu_ctl(cmd, name="quick")
        if res and res.get("ok"):
            self._ctx.toast("Saved quick silicon snapshot" if cmd == "snapshot_save" else "Restored quick silicon snapshot")
            self._refresh_page()
        else:
            self._ctx.toast((res or {}).get("error", f"{cmd} failed"))

    def _refresh_page(self) -> None:
        if self._page is not None:
            self._page.request_poll()

    def _build_page(self) -> Any:
        assert self._ctx is not None
        self._page = _EmulatorStudioPage(self._ctx)
        return self._page.widget


class _EmulatorStudioPage:
    """Clean, tabbed Libadwaita hardware-lab panel for live `farad-emu` debugging and virtual RF control."""

    def __init__(self, ctx: PluginContext) -> None:
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Adw", "1")
        from gi.repository import Adw, Gio, GLib, Gtk

        self._Adw = Adw
        self._Gio = Gio
        self._GLib = GLib
        self._Gtk = Gtk
        self._ctx = ctx
        self._syncing = False
        self._building = False
        self._switching_target = False
        self._polling = False
        self._halted = False
        self._powered = True
        self._turbo = False
        self._target = "UV-K1"
        self._syms = _ElfSymbolResolver()
        self._timer_id: int | None = None
        self._prev_regs: dict[str, int] = {}
        self._snap_sig: tuple[str, ...] = ()
        self._station_sig: tuple[tuple[int, int, int, str], ...] = ()
        self._bp_wp_sig: tuple[Any, ...] = ()

        self.widget = self._build()
        self.widget.connect("map", self._on_map)
        self.widget.connect("unmap", self._on_unmap)
        self.request_poll()

    def is_visible(self) -> bool:
        return bool(self.widget.get_mapped())

    def stop_timer(self) -> None:
        if self._timer_id is not None:
            self._GLib.source_remove(self._timer_id)
            self._timer_id = None

    def _on_map(self, _w: Any) -> None:
        self.request_poll()
        if self._timer_id is None:
            self._timer_id = self._GLib.timeout_add(650, self._on_tick)

    def _on_unmap(self, _w: Any) -> None:
        self.stop_timer()

    def _on_tick(self) -> bool:
        if not self.widget.get_mapped():
            self._timer_id = None
            return False
        self.request_poll()
        return True

    # ------------------------------------------------------------------ UI Build
    def _build(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk

        self.root_stack = Gtk.Stack()

        # --- 1. Offline StatusPage (Native Libadwaita) ---
        offline = Adw.StatusPage(
            icon_name="applications-engineering-symbolic",
            title="Emulator",
            description="Select a radio target and start farad-emu.",
        )
        offline.add_css_class("compact")
        off_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=16, halign=Gtk.Align.CENTER)
        off_box.set_size_request(340, -1)

        off_grp = Adw.PreferencesGroup()
        self.off_target_combo = Adw.ComboRow(
            title="Target",
            model=Gtk.StringList.new([lbl for _tid, lbl, _spec in EMU_TARGETS]),
        )
        self.off_target_combo.set_selected(0)
        self.off_target_combo.connect("notify::selected", self._on_offline_combo_changed)
        off_grp.add(self.off_target_combo)
        off_box.append(off_grp)

        self.btn_start_offline = Gtk.Button(label="Start Emulator")
        self.btn_start_offline.add_css_class("pill")
        self.btn_start_offline.add_css_class("suggested-action")
        self.btn_start_offline.set_halign(Gtk.Align.CENTER)
        self.btn_start_offline.connect("clicked", lambda _b: self._start_selected_target())
        off_box.append(self.btn_start_offline)

        offline.set_child(off_box)
        self.root_stack.add_named(offline, "offline")

        # --- 2. Online Shell (Clean Native Libadwaita) ---
        shell = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        bar_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        bar_wrap.set_margin_top(10)
        bar_wrap.set_margin_bottom(6)
        bar_wrap.set_margin_start(16)
        bar_wrap.set_margin_end(16)
        bar_wrap.append(self._build_top_bar())
        shell.append(Adw.Clamp(maximum_size=760, child=bar_wrap))
        shell.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))

        # Tab Switcher Bar
        self.view_stack = Adw.ViewStack(vexpand=True)
        switcher = Adw.ViewSwitcher(stack=self.view_stack, policy=Adw.ViewSwitcherPolicy.WIDE)
        sw_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, halign=Gtk.Align.CENTER)
        sw_bar.add_css_class("emu-tab-bar")
        sw_bar.append(switcher)
        shell.append(sw_bar)

        self.view_stack.add_titled_with_icon(self._build_tab_control(), "control", "Control", "media-playback-start-symbolic")
        self.view_stack.add_titled_with_icon(self._build_tab_rf(), "rf", "RF & Air", "network-wireless-symbolic")
        self.view_stack.add_titled_with_icon(self._build_tab_cpu(), "cpu", "CPU & Mem", "utilities-terminal-symbolic")
        self.view_stack.add_titled_with_icon(self._build_tab_silicon(), "silicon", "Silicon", "applications-system-symbolic")
        shell.append(self.view_stack)

        self.root_stack.add_named(shell, "online")
        return self.root_stack

    def _build_top_bar(self) -> Any:
        Gtk = self._Gtk
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)

        self.hero_dot = Gtk.Box(valign=Gtk.Align.CENTER)
        self.hero_dot.add_css_class("status-dot")
        self.hero_dot.add_css_class("online")
        bar.append(self.hero_dot)

        titles = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1, hexpand=True, valign=Gtk.Align.CENTER)
        self.hero_title = Gtk.Label(label="farad-emu", xalign=0, ellipsize=3)
        self.hero_title.add_css_class("heading")
        self.hero_sub = Gtk.Label(label="Connecting…", xalign=0, ellipsize=3)
        self.hero_sub.add_css_class("caption")
        self.hero_sub.add_css_class("dim-label")
        titles.append(self.hero_title)
        titles.append(self.hero_sub)
        bar.append(titles)

        pwr_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, valign=Gtk.Align.CENTER)
        pwr_seg.add_css_class("linked")
        self.btn_power = Gtk.Button(icon_name="system-shutdown-symbolic", tooltip_text="Power OFF / ON")
        self.btn_power.connect("clicked", lambda _b: self._toggle_power_click())
        pwr_seg.append(self.btn_power)

        self.btn_reboot = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Cold Reboot")
        self.btn_reboot.connect("clicked", lambda _b: self._cold_reboot_click())
        pwr_seg.append(self.btn_reboot)
        bar.append(pwr_seg)

        exec_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, valign=Gtk.Align.CENTER)
        exec_seg.add_css_class("linked")
        self.btn_halt_toggle = Gtk.Button(icon_name="media-playback-pause-symbolic", tooltip_text="Pause / Resume CPU")
        self.btn_halt_toggle.connect("clicked", lambda _b: self._toggle_halt_click())
        exec_seg.append(self.btn_halt_toggle)

        self.btn_step = Gtk.Button(icon_name="media-skip-forward-symbolic", tooltip_text="Step 1 instruction")
        self.btn_step.connect("clicked", lambda _b: self._ctl_and_poll("step", count=1))
        exec_seg.append(self.btn_step)
        bar.append(exec_seg)

        self.btn_speed = Gtk.Button(label="1× Real", valign=Gtk.Align.CENTER, tooltip_text="Toggle 1× Real-Time vs Turbo")
        self.btn_speed.connect("clicked", lambda _b: self._toggle_speed_click())
        bar.append(self.btn_speed)
        return bar

    # ------------------------------------------------------------ Tab 1: Control
    def _build_tab_control(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        page = Adw.PreferencesPage()

        # Hardware & Firmware
        grp_hw = Adw.PreferencesGroup(title="Hardware &amp; Firmware")

        self.target_combo = Adw.ComboRow(
            title="Hardware Target",
            subtitle="Auto-switches board pinout, bootloader offset, and LCD bus",
            model=Gtk.StringList.new([lbl for _tid, lbl, _spec in EMU_TARGETS]),
        )
        self.target_combo.connect("notify::selected", self._on_online_combo_changed)
        grp_hw.add(self.target_combo)

        fw_row = Adw.ActionRow(title="Firmware Image", subtitle="Build the selected target or load an .elf, .bin, or .xfw file")
        fw_btns = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        self.btn_build_load = Gtk.Button(label="Build & Load")
        self.btn_build_load.add_css_class("suggested-action")
        self.btn_build_load.connect("clicked", lambda _b: self._build_and_hotload())
        fw_btns.append(self.btn_build_load)
        btn_file = Gtk.Button(label="Load File…")
        btn_file.connect("clicked", lambda _b: self._pick_hotload())
        fw_btns.append(btn_file)
        fw_row.add_suffix(fw_btns)
        grp_hw.add(fw_row)

        boot_row = Adw.ActionRow(title="Boot Mode", subtitle="Cold-boot into application firmware, bootloader DFU, or recovery")
        seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, valign=Gtk.Align.CENTER)
        seg.add_css_class("linked")
        self._boot_btns: dict[str, Any] = {}
        for lbl, mode in (("Firmware", "firmware"), ("Bootloader", "bootloader"), ("Recovery", "recovery")):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, m=mode: self._switch_boot(m))
            seg.append(b)
            self._boot_btns[mode] = b
        boot_row.add_suffix(seg)
        grp_hw.add(boot_row)

        lcd_src_row = Adw.ActionRow(title="Display Source", subtitle="Direct ST7565 silicon or RigWire screen capture")
        lcd_seg = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, valign=Gtk.Align.CENTER)
        lcd_seg.add_css_class("linked")
        cur_src = getattr(self._ctx.link, "emu_lcd_source", "silicon")
        self.btn_lcd_sil = Gtk.ToggleButton(label="ST7565", active=(cur_src != "rigwire"))
        self.btn_lcd_rw = Gtk.ToggleButton(label="RigWire", group=self.btn_lcd_sil, active=(cur_src == "rigwire"))
        self.btn_lcd_sil.connect("toggled", lambda b: self._set_lcd_source("silicon") if b.get_active() else None)
        self.btn_lcd_rw.connect("toggled", lambda b: self._set_lcd_source("rigwire") if b.get_active() else None)
        lcd_seg.append(self.btn_lcd_sil)
        lcd_seg.append(self.btn_lcd_rw)
        lcd_src_row.add_suffix(lcd_seg)
        grp_hw.add(lcd_src_row)

        self.sw_qsb = Adw.SwitchRow(title="QSB Multipath Fading", subtitle="Simulate ±6 dB slow mobile RF signal fading")
        self.sw_qsb.connect("notify::active", self._on_qsb_toggled)
        grp_hw.add(self.sw_qsb)

        stop_row = Adw.ActionRow(title="Emulator Daemon", subtitle="Stop the background farad-emu process")
        btn_stop = Gtk.Button(label="Stop", valign=Gtk.Align.CENTER)
        btn_stop.add_css_class("destructive-action")
        btn_stop.connect("clicked", lambda _b: self._stop_daemon_click())
        stop_row.add_suffix(btn_stop)
        grp_hw.add(stop_row)
        page.add(grp_hw)

        # Quiet Native Telemetry Summary
        grp_stat = Adw.PreferencesGroup(title="Status")
        self.row_stat_rf = Adw.ActionRow(title="Transceiver &amp; CPU", subtitle="—")
        self.row_stat_rf.add_css_class("property")
        grp_stat.add(self.row_stat_rf)
        self.row_stat_mem = Adw.ActionRow(title="Memory &amp; Power", subtitle="—")
        self.row_stat_mem.add_css_class("property")
        grp_stat.add(self.row_stat_mem)
        page.add(grp_stat)

        # Silicon Snapshots
        grp_snap = Adw.PreferencesGroup(title="Snapshots", description="Capture and restore full CPU, SRAM, LCD, and RF state")
        self.snap_entry = Adw.EntryRow(title="Snapshot name", show_apply_button=True)
        self.snap_entry.connect("apply", self._on_snap_save)
        self.snap_entry.connect("entry-activated", self._on_snap_save)
        b_qsave = Gtk.Button(label="Quick Save", valign=Gtk.Align.CENTER)
        b_qsave.connect("clicked", lambda _b: self._ctl_and_poll("snapshot_save", name="quick"))
        self.snap_entry.add_suffix(b_qsave)
        grp_snap.add(self.snap_entry)

        self.snap_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.snap_list.add_css_class("boxed-list")
        grp_snap.add(self.snap_list)
        page.add(grp_snap)

        return page

    # ------------------------------------------------------------ Tab 2: RF & Air
    def _build_tab_rf(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        page = Adw.PreferencesPage()

        # Live Transceiver Readout Card
        grp_rx = Adw.PreferencesGroup(title="BK4829 Transceiver &amp; BK1080 FM")
        rf_card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        rf_card.add_css_class("card")
        rf_card.add_css_class("device-hero")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.rf_freq_lbl = Gtk.Label(label="---.---- MHz", xalign=0, hexpand=True)
        self.rf_freq_lbl.add_css_class("emu-freq-readout")
        top.append(self.rf_freq_lbl)

        self.rf_mode_chip = Gtk.Label(label="FM 25k", valign=Gtk.Align.CENTER)
        self.rf_mode_chip.add_css_class("cap-chip")
        top.append(self.rf_mode_chip)

        self.rf_sq_pill = Gtk.Label(label="SQUELCHED", valign=Gtk.Align.CENTER)
        self.rf_sq_pill.add_css_class("status-pill")
        top.append(self.rf_sq_pill)
        rf_card.append(top)

        self.rf_smeter = Gtk.LevelBar(min_value=0.0, max_value=1.0, value=0.0)
        self.rf_smeter.add_css_class("stat-bar")
        rf_card.append(self.rf_smeter)

        self.rf_metrics_lbl = Gtk.Label(label="RSSI — · Noise — · Glitch — · AF — · PA —", xalign=0, ellipsize=3)
        self.rf_metrics_lbl.add_css_class("caption")
        self.rf_metrics_lbl.add_css_class("dim-label")
        self.rf_metrics_lbl.add_css_class("monospace")
        rf_card.append(self.rf_metrics_lbl)
        grp_rx.add(rf_card)

        self.per_fm = Adw.ActionRow(title="BK1080 FM Broadcast (I2C 0x40)", subtitle="—")
        self.per_fm.add_css_class("property")
        grp_rx.add(self.per_fm)
        page.add(grp_rx)

        # Virtual RF Airwaves
        grp_air = Adw.PreferencesGroup(
            title="Virtual RF Airwaves",
            description="Simulated transmitters with ±25 kHz IF selectivity, REG_78 squelch hysteresis &amp; REG_68 CTCSS",
        )
        preset_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        for lbl, fhz, rssi, ct in (
            ("+2m", 145_500_000, -70, 0),
            ("+70cm", 433_500_000, -66, 885),
            ("+NOAA", 162_550_000, -62, 0),
            ("Clear", 0, 0, 0),
        ):
            b = Gtk.Button(label=lbl)
            b.add_css_class("quick-chip")
            if fhz == 0:
                b.connect("clicked", lambda _b: self._ctl_and_poll("rf_station_clear"))
            else:
                b.connect(
                    "clicked",
                    lambda _b, f=fhz, r=rssi, c=ct, n=lbl[1:]: self._ctl_and_poll(
                        "rf_station_add", freq_hz=f, rssi_dbm=r, ctcss_deci_hz=c, label=n
                    ),
                )
            preset_box.append(b)
        grp_air.set_header_suffix(preset_box)

        self.station_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.station_list.add_css_class("boxed-list")
        grp_air.add(self.station_list)

        add_exp = Adw.ExpanderRow(title="Add Custom Transmitter", subtitle="Inject a station at any VHF/UHF frequency")
        self.st_freq_entry = Adw.EntryRow(title="Frequency (MHz, e.g. 146.520)")
        self.st_freq_entry.set_text("146.520")
        self.st_rssi_spin = Adw.SpinRow.new_with_range(-125, -30, 2)
        self.st_rssi_spin.set_title("Signal Strength (dBm)")
        self.st_rssi_spin.set_value(-72)
        self.st_ctcss_entry = Adw.EntryRow(title="CTCSS Tone (Hz, 0 = none, e.g. 88.5)")
        self.st_ctcss_entry.set_text("0")
        self.st_label_entry = Adw.EntryRow(title="Station Label")
        self.st_label_entry.set_text("Simplex")
        add_btn_row = Adw.ActionRow(title="Transmit on Virtual Air")
        b_add_st = Gtk.Button(label="Add Station", valign=Gtk.Align.CENTER)
        b_add_st.add_css_class("suggested-action")
        b_add_st.connect("clicked", lambda _b: self._on_add_custom_station())
        add_btn_row.add_suffix(b_add_st)
        for r in (self.st_freq_entry, self.st_rssi_spin, self.st_ctcss_entry, self.st_label_entry, add_btn_row):
            add_exp.add_row(r)
        grp_air.add(add_exp)
        page.add(grp_air)

        # Digital Modem (DTMF Keypad + FSK FIFO)
        grp_mod = Adw.PreferencesGroup(title="Digital Modem (DTMF &amp; FSK)")
        dtmf_row = Adw.ActionRow(title="DTMF Tone Injector", subtitle="Tap a key to latch BK4829 REG_0B + IRQ 11")
        dtmf_grid = Gtk.Grid(row_spacing=3, column_spacing=3, valign=Gtk.Align.CENTER)
        keys = (
            ("1", "2", "3", "A"),
            ("4", "5", "6", "B"),
            ("7", "8", "9", "C"),
            ("*", "0", "#", "D"),
        )
        for ri, row_k in enumerate(keys):
            for ci, ch in enumerate(row_k):
                kb = Gtk.Button(label=ch)
                kb.add_css_class("emu-dtmf-btn")
                kb.connect("clicked", lambda _b, c=ch: self._inject_dtmf(c))
                dtmf_grid.attach(kb, ci, ri, 1, 1)
        dtmf_row.add_suffix(dtmf_grid)
        grp_mod.add(dtmf_row)

        self.fsk_entry = Adw.EntryRow(title="Inject FSK RX Packet (hex, e.g. a55a1234)", show_apply_button=True)
        self.fsk_entry.connect("apply", self._on_fsk_inject)
        self.fsk_entry.connect("entry-activated", self._on_fsk_inject)
        b_fsk_tx = Gtk.Button(label="Drain TX", valign=Gtk.Align.CENTER, tooltip_text="Read FSK TX FIFO written by firmware")
        b_fsk_tx.connect("clicked", lambda _b: self._drain_fsk_tx())
        self.fsk_entry.add_suffix(b_fsk_tx)
        grp_mod.add(self.fsk_entry)
        page.add(grp_mod)

        return page

    # ------------------------------------------------------------ Tab 3: CPU & Mem
    def _build_tab_cpu(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        page = Adw.PreferencesPage()

        # ARMv6-M Register Grid
        grp_regs = Adw.PreferencesGroup(title="ARMv6-M Core Registers")
        step_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4)
        for lbl, cnt in (("Step 1", 1), ("Step 10", 10), ("Step 100", 100)):
            b = Gtk.Button(label=lbl)
            b.add_css_class("quick-chip")
            b.connect("clicked", lambda _b, c=cnt: self._ctl_and_poll("step", count=c))
            step_box.append(b)
        grp_regs.set_header_suffix(step_box)

        reg_grid = Gtk.Grid(row_spacing=5, column_spacing=6, column_homogeneous=True)
        self._reg_labels: dict[str, Any] = {}
        reg_names = [
            "R0", "R1", "R2", "R3",
            "R4", "R5", "R6", "R7",
            "R8", "R9", "R10", "R11",
            "R12", "SP", "LR", "PC",
            "xPSR", "FLAGS", "PRIMASK", "IPSR",
        ]
        for idx, name in enumerate(reg_names):
            lbl = Gtk.Label(label=f"{name:<4} —", xalign=0)
            lbl.add_css_class("emu-reg-cell")
            reg_grid.attach(lbl, idx % 4, idx // 4, 1, 1)
            self._reg_labels[name] = lbl
        grp_regs.add(reg_grid)
        page.add(grp_regs)

        # Breakpoints & SRAM Watchpoints
        grp_bp = Adw.PreferencesGroup(
            title="Breakpoints &amp; Data Watchpoints",
            description="Enter 0x08002808 for PC breakpoint, or w:0x20000100 / rw:0x20000100 for SRAM watchpoint",
        )
        self.bp_entry = Adw.EntryRow(title="Add Breakpoint or Watchpoint", show_apply_button=True)
        self.bp_entry.connect("apply", self._on_bp_or_wp_add)
        self.bp_entry.connect("entry-activated", self._on_bp_or_wp_add)
        clr_all = Gtk.Button(icon_name="edit-clear-all-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Clear all breakpoints & watchpoints")
        clr_all.add_css_class("flat")
        clr_all.connect("clicked", lambda _b: (self._ctx.emu_ctl("bp_clear"), self._ctx.emu_ctl("wp_clear"), self.request_poll()))
        self.bp_entry.add_suffix(clr_all)
        grp_bp.add(self.bp_entry)

        self.bp_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.bp_list.add_css_class("boxed-list")
        grp_bp.add(self.bp_list)
        page.add(grp_bp)

        # Memory Inspector
        grp_mem = Adw.PreferencesGroup(title="Memory Inspector")
        quick_mem = Adw.ActionRow(title="Live Hex Dumps", subtitle="Open 4 KB memory snapshot in Hex Viewer")
        mb = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        for lbl, addr in (("SRAM 4KB", 0x2000_0000), ("Flash 4KB", 0x0800_2800)):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, a=addr, t=lbl: self._open_peek_hex(a, 4096, t))
            mb.append(b)
        quick_mem.add_suffix(mb)
        grp_mem.add(quick_mem)

        self.peek_entry = Adw.EntryRow(title="Peek Address (e.g. 0x20000400)", show_apply_button=True)
        self.peek_entry.connect("apply", self._on_custom_peek)
        self.peek_entry.connect("entry-activated", self._on_custom_peek)
        grp_mem.add(self.peek_entry)

        self.poke_entry = Adw.EntryRow(title="Poke SRAM (e.g. 0x20000000 deadbeef)", show_apply_button=True)
        self.poke_entry.connect("apply", self._on_poke)
        self.poke_entry.connect("entry-activated", self._on_poke)
        grp_mem.add(self.poke_entry)
        page.add(grp_mem)

        # PC Branch Trace & Crash Forensics
        grp_tr = Adw.PreferencesGroup(title="Branch Trace &amp; Crash Forensics")
        self.trace_buf = Gtk.TextBuffer()
        ttv = Gtk.TextView(
            buffer=self.trace_buf,
            editable=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.NONE,
        )
        ttv.add_css_class("wire-console")
        tsw = Gtk.ScrolledWindow(child=ttv, min_content_height=140, max_content_height=180)
        tsw.add_css_class("console-frame")
        grp_tr.add(tsw)
        page.add(grp_tr)

        return page

    # ------------------------------------------------------------ Tab 4: Silicon
    def _build_tab_silicon(self) -> Any:
        Adw, Gtk = self._Adw, self._Gtk
        page = Adw.PreferencesPage()

        # Environment & Fault Injection
        grp_env = Adw.PreferencesGroup(
            title="Environment &amp; Fault Injection",
            description="Test low-battery shutoff, thermal limits, PVD brownout TX quench &amp; NOR power-cut recovery",
        )
        self.spin_batt = Adw.SpinRow.new_with_range(5800, 8500, 100)
        self.spin_batt.set_title("Battery Voltage (mV)")
        self.spin_batt.set_value(7600)
        self.spin_batt.connect("notify::value", self._on_batt_changed)
        grp_env.add(self.spin_batt)

        self.spin_temp = Adw.SpinRow.new_with_range(-20, 110, 5)
        self.spin_temp.set_title("MCU Die Temperature (°C)")
        self.spin_temp.set_value(25)
        self.spin_temp.connect("notify::value", self._on_temp_changed)
        grp_env.add(self.spin_temp)

        self.sw_usb = Adw.SwitchRow(title="USB-C VBUS &amp; Charging", subtitle="Simulate 5 V USB connection")
        self.sw_usb.connect("notify::active", self._on_usb_changed)
        grp_env.add(self.sw_usb)

        self.sw_brownout = Adw.SwitchRow(title="VDD Brownout (&lt; 2.8 V)", subtitle="Assert PVD IRQ 1 for instant TX PA quench")
        self.sw_brownout.connect("notify::active", self._on_brownout_changed)
        grp_env.add(self.sw_brownout)

        pcut_row = Adw.ActionRow(title="NOR Flash Power-Cut Fault", subtitle="Drop SPI flash writes mid-commit to test KernFS recovery")
        pb = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        b_arm = Gtk.Button(label="Arm (4 writes)")
        b_arm.connect("clicked", lambda _b: self._ctl_and_poll("set_power_cut", writes=4))
        b_clr = Gtk.Button(label="Clear")
        b_clr.connect("clicked", lambda _b: self._ctl_and_poll("set_power_cut", writes=-1))
        pb.append(b_arm)
        pb.append(b_clr)
        pcut_row.add_suffix(pb)
        grp_env.add(pcut_row)
        page.add(grp_env)

        # Hardware Subsystems + Direct BK4829 Register R/W
        grp_hw = Adw.PreferencesGroup(title="Silicon Subsystems")
        self.per_lcd = Adw.ActionRow(title="ST7565 LCD Controller", subtitle="—")
        self.per_lcd.add_css_class("property")
        self.per_flash = Adw.ActionRow(title="PY25Q16 NOR Flash", subtitle="—")
        self.per_flash.add_css_class("property")
        self.per_nvic = Adw.ActionRow(title="NVIC, SysTick &amp; IWDG", subtitle="—")
        self.per_nvic.add_css_class("property")
        self.per_gpio = Adw.ActionRow(title="GPIO, PWM Backlight &amp; Audio PA", subtitle="—")
        self.per_gpio.add_css_class("property")
        for r in (self.per_lcd, self.per_flash, self.per_nvic, self.per_gpio):
            grp_hw.add(r)

        self.bk_reg_entry = Adw.EntryRow(title="BK4829 Register (read: 0x38, write: 0x36 0x0055)", show_apply_button=True)
        self.bk_reg_entry.connect("apply", self._on_bk_reg)
        self.bk_reg_entry.connect("entry-activated", self._on_bk_reg)
        grp_hw.add(self.bk_reg_entry)
        page.add(grp_hw)

        # Live Serial & Boot Log
        grp_log = Adw.PreferencesGroup(title="Emulator Serial &amp; Boot Log")
        self.log_buf = Gtk.TextBuffer()
        tv = Gtk.TextView(
            buffer=self.log_buf,
            editable=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
        )
        tv.add_css_class("wire-console")
        sw = Gtk.ScrolledWindow(child=tv, min_content_height=130, max_content_height=180)
        sw.add_css_class("console-frame")
        grp_log.add(sw)
        page.add(grp_log)

        return page

    # ------------------------------------------------------------ Actions
    def _ctl_and_poll(self, cmd: str, **params: Any) -> None:
        res = self._ctx.emu_ctl(cmd, **params)
        if not (res and res.get("ok")):
            self._ctx.toast((res or {}).get("error", f"Emulator {cmd} failed"))
        self.request_poll()

    def _toggle_halt_click(self) -> None:
        self._ctl_and_poll("resume" if self._halted else "halt")

    def _toggle_power_click(self) -> None:
        want = not self._powered
        self._ctx.link.set_power_knob(want, 35 if want else 0)
        self._ctx.toast("Powering ON virtual radio…" if want else "Virtual radio powered OFF")
        self.request_poll()

    def _cold_reboot_click(self) -> None:
        res = self._ctx.link.emu_cold_boot()
        if res and res.get("ok"):
            self._ctx.toast("Cold-booting emulator (streaming live boot splash)…")
        else:
            self._ctx.toast("Cold reboot failed")

    def _toggle_speed_click(self) -> None:
        self._ctl_and_poll("set_turbo", turbo=not self._turbo)

    def _stop_daemon_click(self) -> None:
        self._ctx.toast("Stopping farad-emu daemon…")
        self._ctx.stop_emulator(
            on_done=lambda ok: self._GLib.idle_add(
                self._ctx.toast, "Emulator daemon stopped" if ok else "Failed to stop emulator daemon"
            )
        )

    def _switch_boot(self, mode: str) -> None:
        self._ctx.toast(f"Switching emulator to {mode}…")

        def _worker() -> None:
            res = self._ctx.link.emu_switch_boot_mode(mode)

            def _done() -> bool:
                if not (res and res.get("ok")):
                    self._ctx.toast(f"Failed to switch boot mode ({mode})")
                self.request_poll()
                return False

            self._GLib.idle_add(_done)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-emu-boot-mode").start()

    def _do_reset(self, warm: bool) -> None:
        res = self._ctx.emu_ctl("reset", warm=warm)
        if res and res.get("ok"):
            self._ctx.toast(f"Emulator {'warm' if warm else 'cold'} reset ({res.get('boot_mode', '')})")
            self.request_poll()

    def _on_offline_combo_changed(self, combo: Any, _p: Any) -> None:
        idx = int(combo.get_selected())
        if 0 <= idx < len(EMU_TARGETS):
            self._target = EMU_TARGETS[idx][0]
            self._syms.target = self._target

    def _on_online_combo_changed(self, combo: Any, _p: Any) -> None:
        if self._syncing:
            return
        idx = int(combo.get_selected())
        if 0 <= idx < len(EMU_TARGETS):
            self._switch_target_click(EMU_TARGETS[idx][0])

    def _start_selected_target(self) -> None:
        target = self._target
        fw = _find_target_firmware(target)
        if fw is not None:
            self._ctx.connect_or_start_emulator(
                firmware_path=str(fw),
                on_status=lambda m: self._GLib.idle_add(self._ctx.toast, m),
            )
            return
        # Target not built yet: build it first, then start farad-emu on it
        farad_cli = REPO_ROOT / "farad"
        if not farad_cli.is_file():
            self._ctx.connect_or_start_emulator(on_status=lambda m: self._GLib.idle_add(self._ctx.toast, m))
            return
        self.btn_start_offline.set_sensitive(False)
        self.btn_start_offline.set_label(f"Building {target}…")
        self._ctx.toast(f"Building {target} firmware before starting emulator…")

        def _worker() -> None:
            cmd = [str(farad_cli), "build"]
            if target != "UV-K1":
                cmd.extend(["--target", target])
            err_msg = ""
            try:
                proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True, timeout=180)
                if proc.returncode != 0:
                    tail = [ln.strip() for ln in (proc.stderr or proc.stdout or "").splitlines() if ln.strip()]
                    err_msg = f"Build failed: {(tail[-1] if tail else 'error')[:120]}"
            except Exception as exc:
                err_msg = f"Build error: {exc}"
            built = _find_target_firmware(target) if not err_msg else None

            def _done() -> bool:
                self.btn_start_offline.set_sensitive(True)
                self.btn_start_offline.set_label("Start Emulator")
                if err_msg:
                    self._ctx.toast(err_msg)
                else:
                    self._ctx.connect_or_start_emulator(
                        firmware_path=str(built) if built else None,
                        on_status=lambda m: self._GLib.idle_add(self._ctx.toast, m),
                    )
                return False

            self._GLib.idle_add(_done)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-emu-start-target").start()

    def _switch_target_click(self, target: str) -> None:
        if target == self._target and not self._building:
            return
        self._target = target
        self._syms.target = target
        fw = _find_target_firmware(target)
        if fw is not None:
            self._switching_target = True
            self._ctx.toast(f"Switching emulator to {target} ({fw.name})…")

            def _worker() -> None:
                r = self._ctx.link.emu_hot_load_firmware(str(fw))

                def _done() -> bool:
                    self._switching_target = False
                    if r and r.get("ok"):
                        self._ctx.toast(f"Switched emulator to {target} ({fw.name})")
                    else:
                        self._ctx.toast(f"Switch to {target} failed: {(r or {}).get('error', 'error')}")
                    self.request_poll()
                    return False

                self._GLib.idle_add(_done)

            threading.Thread(target=_worker, daemon=True, name="farad-dock-switch-target").start()
            return
        # No cached binary for this target yet — build & hot-load it
        self._build_and_hotload(target_override=target)

    def _build_and_hotload(self, target_override: str | None = None) -> None:
        if self._building:
            return
        target = target_override or self._target
        farad_cli = REPO_ROOT / "farad"
        if not farad_cli.is_file():
            self._ctx.toast("./farad build script not found in workspace")
            return
        self._building = True
        self.btn_build_load.set_sensitive(False)
        self.btn_build_load.set_label(f"Building {target}…")
        self._ctx.toast(f"Building {target} firmware for hot-load…")

        def _worker() -> None:
            ok_msg, err_msg = "", ""
            try:
                cmd = [str(farad_cli), "build"]
                if target != "UV-K1":
                    cmd.extend(["--target", target])
                proc = subprocess.run(cmd, cwd=str(REPO_ROOT), capture_output=True, text=True, timeout=180)
                if proc.returncode != 0:
                    tail = [ln.strip() for ln in (proc.stderr or proc.stdout or "").splitlines() if ln.strip()]
                    err_msg = f"Build failed: {(tail[-1] if tail else 'error')[:120]}"
                else:
                    fw_bin = _find_target_firmware(target) or (REPO_ROOT / "target" / "firmware.bin")
                    r = self._ctx.link.emu_hot_load_firmware(str(fw_bin))
                    if r and r.get("ok"):
                        ok_msg = f"Built & loaded {target} ({fw_bin.name}, {r.get('size', 0):,} B)"
                    else:
                        err_msg = f"Hot-load failed: {(r or {}).get('error', 'error')}"
            except Exception as exc:
                err_msg = f"Build error: {exc}"

            def _done() -> bool:
                self._building = False
                self.btn_build_load.set_label("Build & Load")
                self.btn_build_load.set_sensitive(True)
                self._ctx.toast(ok_msg or err_msg)
                self.request_poll()
                return False

            self._GLib.idle_add(_done)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-build-hotload").start()

    def _pick_hotload(self) -> None:
        dlg = self._Gtk.FileDialog(title="Hot-Load Firmware into farad-emu (.elf, .bin, .xfw)")
        win = self.widget.get_root()

        def _picked(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except self._GLib.Error:
                return
            if not fpath:
                return
            p = Path(fpath)
            load_path = str(p)
            if p.suffix.lower() == ".xfw":
                try:
                    info = inspect_firmware_file(p)
                    tmp = Path(tempfile.gettempdir()) / f"farad-emu-hotload-{p.stem}.bin"
                    tmp.write_bytes(info["fw_bytes"])
                    load_path = str(tmp)
                except Exception as exc:
                    self._ctx.toast(f"Invalid .xfw: {exc}")
                    return
            r = self._ctx.link.emu_hot_load_firmware(load_path)
            if r and r.get("ok"):
                self._ctx.toast(f"Hot-loaded {p.name} ({r.get('size', 0):,} B)")
                self.request_poll()
            else:
                self._ctx.toast(f"Hot-load failed: {(r or {}).get('error', 'error')}")

        dlg.open(win, None, _picked)

    def _on_turbo_toggled(self, sw: Any, _p: Any) -> None:
        if not self._syncing:
            self._ctx.emu_ctl("set_turbo", turbo=bool(sw.get_active()))

    def _on_qsb_toggled(self, sw: Any, _p: Any) -> None:
        if not self._syncing:
            self._ctx.emu_ctl("set_qsb", enabled=bool(sw.get_active()))

    def _set_lcd_source(self, source: str) -> None:
        self._ctx.set_emu_lcd_source(source)
        self._ctx.toast(
            "LCD source: Direct ST7565 Silicon (zero-overhead)"
            if source == "silicon"
            else "LCD source: RigWire Screencap (USB parity)"
        )

    def _on_snap_save(self, row: Any) -> None:
        name = row.get_text().strip() or "quick"
        res = self._ctx.emu_ctl("snapshot_save", name=name)
        if res and res.get("ok"):
            self._ctx.toast(f"Saved silicon snapshot '{name}'")
            row.set_text("")
            self.request_poll()

    def _on_add_custom_station(self) -> None:
        try:
            mhz = float(self.st_freq_entry.get_text().strip())
            fhz = int(round(mhz * 1_000_000))
            rssi = int(self.st_rssi_spin.get_value())
            ctcss_hz = float(self.st_ctcss_entry.get_text().strip() or "0")
            ctcss_deci = max(0, int(round(ctcss_hz * 10)))
            lbl = self.st_label_entry.get_text().strip() or f"{mhz:.3f}"
        except ValueError:
            self._ctx.toast("Enter valid numeric frequency / CTCSS tone")
            return
        self._ctl_and_poll("rf_station_add", freq_hz=fhz, rssi_dbm=rssi, ctcss_deci_hz=ctcss_deci, label=lbl)

    def _inject_dtmf(self, ch: str) -> None:
        res = self._ctx.emu_ctl("inject_dtmf", code=ch)
        if res and res.get("ok"):
            self._ctx.toast(f"DTMF '{ch}' → BK4829 REG_0B")
            self.request_poll()

    def _on_fsk_inject(self, row: Any) -> None:
        hx = "".join(row.get_text().strip().split())
        if not hx:
            return
        res = self._ctx.emu_ctl("inject_fsk", hex=hx)
        if res and res.get("ok"):
            self._ctx.toast(f"Pushed {res.get('words', 0)} word(s) into FSK RX FIFO")
            row.set_text("")
            self.request_poll()

    def _drain_fsk_tx(self) -> None:
        res = self._ctx.emu_ctl("fsk_tx_drain")
        hx = (res or {}).get("hex", "")
        self._ctx.toast(f"FSK TX FIFO: {hx[:64]}" if hx else "FSK TX FIFO is empty")

    def _on_bp_or_wp_add(self, row: Any) -> None:
        txt = row.get_text().strip()
        if not txt:
            return
        low = txt.lower()
        if low.startswith(("w:", "r:", "rw:")):
            mode, addr = txt.split(":", 1)
            res = self._ctx.emu_ctl("wp_add", addr=addr.strip(), len=4, mode=mode.lower())
        else:
            res = self._ctx.emu_ctl("bp_add", addr=txt)
        if res and res.get("ok"):
            row.set_text("")
            self.request_poll()
        else:
            self._ctx.toast(f"Invalid address '{txt}'")

    def _open_peek_hex(self, addr: int, length: int, title: str) -> None:
        from ...ui.widgets.hex_view import show_hex_viewer_dialog

        res = self._ctx.emu_ctl("peek", addr=addr, len=length, timeout=1.0)
        if not (res and res.get("ok") and res.get("hex")):
            self._ctx.toast("Memory peek failed")
            return
        win = self.widget.get_root()
        if win is not None:
            show_hex_viewer_dialog(win, bytes.fromhex(res["hex"]), title)

    def _on_custom_peek(self, row: Any) -> None:
        txt = row.get_text().strip()
        if not txt:
            return
        try:
            addr = int(txt, 0)
        except ValueError:
            self._ctx.toast(f"Invalid address '{txt}'")
            return
        self._open_peek_hex(addr, 512, f"Memory @ 0x{addr:08X}")

    def _on_poke(self, row: Any) -> None:
        parts = row.get_text().strip().split()
        if len(parts) < 2:
            self._ctx.toast("Usage: 0x20000000 deadbeef")
            return
        res = self._ctx.emu_ctl("poke", addr=parts[0], hex="".join(parts[1:]))
        if res and res.get("ok"):
            self._ctx.toast(f"Wrote {res.get('written', 0)} byte(s) to SRAM")
            row.set_text("")
        else:
            self._ctx.toast("SRAM poke failed")

    def _on_bk_reg(self, row: Any) -> None:
        parts = row.get_text().strip().split()
        if not parts:
            return
        params: dict[str, Any] = {"reg": parts[0]}
        if len(parts) >= 2:
            params["val"] = parts[1]
        res = self._ctx.emu_ctl("bk4829_reg", **params)
        if res and res.get("ok"):
            self._ctx.toast(f"BK4829 REG_{int(res['reg']):02X} = 0x{int(res['val']):04X}")
            self.request_poll()
        else:
            self._ctx.toast("BK4829 register access failed")

    def _on_batt_changed(self, sp: Any, _p: Any) -> None:
        if not self._syncing:
            self._ctx.emu_ctl("set_battery_mv", mv=int(sp.get_value()))

    def _on_temp_changed(self, sp: Any, _p: Any) -> None:
        if not self._syncing:
            self._ctx.emu_ctl("set_temp", deci_c=int(round(sp.get_value() * 10.0)))

    def _on_usb_changed(self, sw: Any, _p: Any) -> None:
        if not self._syncing:
            v = bool(sw.get_active())
            self._ctx.emu_ctl("set_usb", connected=v, charging=v)

    def _on_brownout_changed(self, sw: Any, _p: Any) -> None:
        if not self._syncing:
            self._ctx.emu_ctl("set_brownout", active=bool(sw.get_active()))

    # --------------------------------------------------- Non-Blocking Polling
    def request_poll(self) -> None:
        if not self._ctx.is_emulated:
            self.root_stack.set_visible_child_name("offline")
            return
        self.root_stack.set_visible_child_name("online")
        if self._polling:
            return
        self._polling = True

        def _worker() -> None:
            data = self._ctx.emu_ctl("studio_state", timeout=0.6)
            sym_pc = ""
            trace_lines: list[str] = []
            if isinstance(data, dict) and data.get("ok"):
                regs = data.get("regs", {})
                pc = int(regs.get("pc", 0))
                sym_pc = self._syms.resolve(pc)
                for idx, addr in enumerate(data.get("trace", [])[:16]):
                    a = int(addr)
                    s = self._syms.resolve(a)
                    trace_lines.append(f"#{idx:02d}  0x{a:08X}  {s}" if s else f"#{idx:02d}  0x{a:08X}")
            self._GLib.idle_add(self._apply_state, data, sym_pc, trace_lines)

        threading.Thread(target=_worker, daemon=True, name="farad-emu-studio-poll").start()

    def _apply_state(self, data: Any, sym_pc: str, trace_lines: list[str]) -> bool:
        self._polling = False
        if not self._ctx.is_emulated:
            self.root_stack.set_visible_child_name("offline")
            return False
        if not (isinstance(data, dict) and data.get("ok")):
            return False

        Adw, Gtk = self._Adw, self._Gtk
        mode = str(data.get("boot_mode", "firmware"))
        halted = bool(data.get("halted", False))
        self._halted = halted
        reason = str(data.get("halt_reason", ""))
        regs = data.get("regs", {})
        pc = int(regs.get("pc", 0))
        bk = data.get("bk4829", {})
        fm = data.get("bk1080", {})
        pwr = data.get("power", {})
        lcd = data.get("st7565", {})
        fl = data.get("spiflash", {})
        nv = data.get("nvic", {})
        iw = data.get("iwdg", {})
        gp = data.get("gpio", {})

        # 1. Top Bar
        reported_target: str | None = None
        if "target" in data or "is_k10pro" in data:
            reported_target = str(data.get("target") or ("UV-K10Pro" if data.get("is_k10pro") else "UV-K1"))
        if reported_target is not None and not self._building and not self._switching_target:
            self._target = reported_target
            self._syms.target = reported_target
        emu_target = self._target

        powered = bool(data.get("powered", True))
        turbo = bool(data.get("turbo", False))
        self._powered = powered
        self._turbo = turbo
        if not powered:
            state_lbl = "Off"
            dot_cls = "off"
        elif halted:
            state_lbl = f"Paused ({reason or 'user'})"
            dot_cls = "dfu"
        else:
            state_lbl = "Running"
            dot_cls = "online"
        board_lbl = "UV-K10 Pro" if emu_target == "UV-K10Pro" else "UV-K1"
        self.hero_title.set_label(f"{board_lbl} · {state_lbl}")
        self.hero_sub.set_label(f"0x{pc:08X} · {sym_pc}" if sym_pc else f"0x{pc:08X} · {mode}")
        self.hero_dot.set_css_classes(["status-dot", dot_cls])
        self.btn_halt_toggle.set_icon_name("media-playback-start-symbolic" if halted else "media-playback-pause-symbolic")
        self.btn_halt_toggle.set_tooltip_text("Resume CPU" if halted else "Pause CPU")
        self.btn_halt_toggle.set_sensitive(powered)
        self.btn_step.set_sensitive(powered)
        if powered:
            self.btn_power.remove_css_class("suggested-action")
            self.btn_power.set_tooltip_text("Power OFF")
        else:
            self.btn_power.add_css_class("suggested-action")
            self.btn_power.set_tooltip_text("Power ON")
        self.btn_speed.set_label("Turbo" if turbo else "1× Real")
        if turbo:
            self.btn_speed.add_css_class("suggested-action")
        else:
            self.btn_speed.remove_css_class("suggested-action")

        # 2. Quiet Native Telemetry Rows
        tuned_hz = int(bk.get("tuned_hz", 0))
        rssi = int(bk.get("rssi_dbm", -124))
        s_unit = _dbm_to_s_unit(rssi)
        s_frac = max(0.0, min(1.0, (rssi + 124) / 74.0))
        load_pct = int(data.get("cpu_load_pct", 0))
        mips = float(data.get("mips", 0.0))
        stk = int(data.get("stack_peak_used", 0))
        eff_mv = int(pwr.get("effective_battery_mv", 7600))
        temp_c = int(pwr.get("mcu_temp_deci_c", 250)) / 10.0

        freq_str = f"{tuned_hz / 1e6:.3f} MHz ({s_unit})" if tuned_hz else "RF Idle"
        self.row_stat_rf.set_subtitle(f"{freq_str} · CPU {load_pct}% ({mips:.1f} MIPS)")
        self.row_stat_mem.set_subtitle(
            f"Stack {stk / 1024.0:.1f} / 16 KB · Faults {data.get('hardfault_count', 0)} · "
            f"{eff_mv / 1000.0:.2f} V · {temp_c:.1f} °C"
        )

        # 3. Sync Target Combo, Switches & Spins
        self._syncing = True
        try:
            tgt_idx = 1 if emu_target == "UV-K10Pro" else 0
            if int(self.target_combo.get_selected()) != tgt_idx:
                self.target_combo.set_selected(tgt_idx)
            self.sw_qsb.set_active(bool(bk.get("qsb_fading", False)))
            self.spin_batt.set_value(int(pwr.get("battery_mv", 7600)))
            self.spin_temp.set_value(int(round(temp_c)))
            self.sw_usb.set_active(bool(pwr.get("usb_vbus", False)))
            self.sw_brownout.set_active(bool(pwr.get("brownout", False)))
        finally:
            self._syncing = False

        # Highlight active boot mode button
        for m, btn in self._boot_btns.items():
            if m == mode:
                btn.add_css_class("suggested-action")
            else:
                btn.remove_css_class("suggested-action")

        # 4. Tab 1: Snapshots List (rebuild only when changed)
        snaps = tuple(str(s) for s in data.get("snapshots", []))
        if snaps != self._snap_sig:
            self._snap_sig = snaps
            while (child := self.snap_list.get_first_child()) is not None:
                self.snap_list.remove(child)
            if not snaps:
                self.snap_list.append(Adw.ActionRow(title="No Snapshots Yet", subtitle="Click Quick Save above to capture full silicon state"))
            else:
                for name in snaps:
                    row = Adw.ActionRow(title=name, subtitle="Full CPU, SRAM, LCD & RF checkpoint")
                    box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
                    b_r = Gtk.Button(label="Restore")
                    b_r.add_css_class("suggested-action")
                    b_r.connect("clicked", lambda _b, n=name: self._ctl_and_poll("snapshot_restore", name=n))
                    b_d = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Delete snapshot")
                    b_d.add_css_class("flat")
                    b_d.connect("clicked", lambda _b, n=name: self._ctl_and_poll("snapshot_del", name=n))
                    box.append(b_r)
                    box.append(b_d)
                    row.add_suffix(box)
                    self.snap_list.append(row)

        # 5. Tab 2: RF Readout & Virtual Air Stations
        self.rf_freq_lbl.set_label(f"{tuned_hz / 1e6:.4f} MHz" if tuned_hz else "Unprogrammed")
        self.rf_mode_chip.set_label(f"{bk.get('mod', 'FM')} · {bk.get('bw_khz', 25)} kHz")
        tx_on = bool(bk.get("tx_active", False))
        carrier = bool(bk.get("carrier", False))
        if tx_on:
            self.rf_sq_pill.set_label(f"TX {bk.get('tx_power_mw', 0)} mW")
            self.rf_sq_pill.set_css_classes(["status-pill", "warn"])
        elif carrier:
            self.rf_sq_pill.set_label("RX OPEN")
            self.rf_sq_pill.set_css_classes(["status-pill", "live"])
        else:
            self.rf_sq_pill.set_label("SQUELCHED")
            self.rf_sq_pill.set_css_classes(["status-pill"])
        self.rf_smeter.set_value(s_frac)
        self.rf_metrics_lbl.set_label(
            f"RSSI {rssi} dBm ({s_unit}) · Noise {bk.get('noise', 0)} · Glitch {bk.get('glitch', 0)} · "
            f"AF {bk.get('af_amp', 0)} · FSK RX/TX {bk.get('fsk_rx_words', 0)}/{bk.get('fsk_tx_words', 0)} · SPI {bk.get('spi_ops', 0):,}"
        )
        self.per_fm.set_subtitle(
            f"{int(fm.get('tuned_khz', 87500)) / 1000.0:.1f} MHz · RSSI {fm.get('rssi', 0)} · "
            f"{'Stereo Lock' if fm.get('stereo') else 'Mono'}"
        )

        stations = data.get("stations", [])
        st_sig = tuple((int(s["freq_hz"]), int(s["rssi_dbm"]), int(s.get("ctcss_deci_hz", 0)), str(s["label"])) for s in stations)
        if st_sig != self._station_sig:
            self._station_sig = st_sig
            while (child := self.station_list.get_first_child()) is not None:
                self.station_list.remove(child)
            if not stations:
                self.station_list.append(Adw.ActionRow(title="Airwaves Quiet", subtitle="Use presets above or Add Custom Transmitter below"))
            else:
                for s in stations:
                    fhz = int(s["freq_hz"])
                    ct = int(s.get("ctcss_deci_hz", 0))
                    sub = f"{s['rssi_dbm']} dBm ({_dbm_to_s_unit(int(s['rssi_dbm']))})"
                    if ct > 0:
                        sub += f" · CTCSS {ct / 10.0:.1f} Hz"
                    row = Adw.ActionRow(title=f"{fhz / 1e6:.4f} MHz · {s['label']}", subtitle=sub)
                    b_rm = Gtk.Button(icon_name="list-remove-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Remove station")
                    b_rm.add_css_class("flat")
                    b_rm.connect("clicked", lambda _b, f=fhz: self._ctl_and_poll("rf_station_del", freq_hz=f))
                    row.add_suffix(b_rm)
                    self.station_list.append(row)

        # 6. Tab 3: Register Grid + BPs/WPs + Trace
        r_arr = regs.get("r", [0] * 13)
        xpsr = int(regs.get("xpsr", 0))
        flags_str = "".join(ch if (xpsr & bit) else "-" for ch, bit in (("N", 1 << 31), ("Z", 1 << 30), ("C", 1 << 29), ("V", 1 << 28)))
        reg_map: dict[str, tuple[str, int]] = {f"R{i}": (f"{int(r_arr[i]):08X}", int(r_arr[i])) for i in range(min(13, len(r_arr)))}
        reg_map["SP"] = (f"{int(regs.get('sp', 0)):08X}", int(regs.get("sp", 0)))
        reg_map["LR"] = (f"{int(regs.get('lr', 0)):08X}", int(regs.get("lr", 0)))
        reg_map["PC"] = (f"{pc:08X}", pc)
        reg_map["xPSR"] = (f"{xpsr:08X}", xpsr)
        reg_map["FLAGS"] = (flags_str, xpsr >> 28)
        reg_map["PRIMASK"] = (f"{int(regs.get('primask', 0))}", int(regs.get("primask", 0)))
        reg_map["IPSR"] = (f"{int(regs.get('ipsr', 0))}", int(regs.get("ipsr", 0)))
        for k, (txt, num) in reg_map.items():
            lbl = self._reg_labels.get(k)
            if lbl is None:
                continue
            lbl.set_label(f"{k:<4} {txt}")
            changed = k in self._prev_regs and self._prev_regs[k] != num
            if changed:
                lbl.add_css_class("changed")
            else:
                lbl.remove_css_class("changed")
            self._prev_regs[k] = num

        bps = [int(a) for a in data.get("breakpoints", [])]
        wps = data.get("watchpoints", [])
        bp_wp_sig = (tuple(bps), tuple((int(w["addr"]), int(w["len"]), str(w["mode"])) for w in wps))
        if bp_wp_sig != self._bp_wp_sig:
            self._bp_wp_sig = bp_wp_sig
            while (child := self.bp_list.get_first_child()) is not None:
                self.bp_list.remove(child)
            if not bps and not wps:
                self.bp_list.append(Adw.ActionRow(title="No Active Breakpoints or Watchpoints"))
            else:
                for addr in bps:
                    row = Adw.ActionRow(title=f"BP  0x{addr:08X}", subtitle="PC execution breakpoint")
                    b_rm = Gtk.Button(icon_name="window-close-symbolic", valign=Gtk.Align.CENTER)
                    b_rm.add_css_class("flat")
                    b_rm.connect("clicked", lambda _b, a=addr: self._ctl_and_poll("bp_del", addr=a))
                    row.add_suffix(b_rm)
                    self.bp_list.append(row)
                for w in wps:
                    a = int(w["addr"])
                    row = Adw.ActionRow(title=f"WP  0x{a:08X} ({w['mode'].upper()}, {w['len']} B)", subtitle="SRAM data watchpoint")
                    b_rm = Gtk.Button(icon_name="window-close-symbolic", valign=Gtk.Align.CENTER)
                    b_rm.add_css_class("flat")
                    b_rm.connect("clicked", lambda _b, addr=a: self._ctl_and_poll("wp_del", addr=addr))
                    row.add_suffix(b_rm)
                    self.bp_list.append(row)

        tr_head: list[str] = []
        wp_hit = data.get("wp_hit")
        if isinstance(wp_hit, dict):
            tr_head.append(
                f"WATCHPOINT HIT: {'WRITE' if wp_hit.get('write') else 'READ'} "
                f"0x{int(wp_hit['addr']):08X} = 0x{int(wp_hit['val']):08X}"
            )
        ff = data.get("fault_frame")
        if isinstance(ff, list) and len(ff) >= 8:
            tr_head.append(f"HARDFAULT: PC=0x{ff[6]:08X} LR=0x{ff[5]:08X} R0=0x{ff[0]:08X} xPSR=0x{ff[7]:08X}")
        self.trace_buf.set_text("\n".join(tr_head + (trace_lines or ["(no branches recorded)"])))

        # 7. Tab 4: Silicon Subsystems & Logs
        self.per_lcd.set_subtitle(
            f"{'ON' if lcd.get('display') else 'OFF'} · Contrast {lcd.get('contrast', 0)} · "
            f"{'Inverted' if lcd.get('invert') else 'Normal'} · Frame #{lcd.get('frame_seq', 0)}"
        )
        self.per_flash.set_subtitle(
            f"Erases {fl.get('erases', 0)} · Programmed {fl.get('program_bytes', 0):,} B · "
            f"PowerCut {'TRIPPED' if fl.get('power_cut_triggered') else 'Ready'}"
        )
        self.per_nvic.set_subtitle(
            f"ISER 0x{int(nv.get('iser', 0)):08X} · ISPR 0x{int(nv.get('ispr', 0)):08X} · "
            f"IWDG {'ON' if iw.get('enabled') else 'OFF'} ({iw.get('feeds', 0):,} feeds)"
        )
        self.per_gpio.set_subtitle(
            f"Backlight {'ON' if gp.get('backlight') else 'OFF'} ({gp.get('backlight_pwm_pct', 0)}% PWM) · "
            f"Torch {'ON' if gp.get('flashlight') else 'OFF'} · Audio PA {'ON' if gp.get('audio_pa') else 'OFF'}"
        )
        logs = data.get("logs", [])
        self.log_buf.set_text("\n".join(logs) if logs else "(no UART serial lines yet)")

        return False
