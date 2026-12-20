"""Radio Settings View: GNOME HIG partner for all 6 Farad OS `/pref/*.cfg` domains over `DOMAIN_CONFIG`."""

from __future__ import annotations

import dataclasses
import struct
import threading
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ..runtime import DockRuntime


@dataclasses.dataclass(frozen=True)
class FieldSpec:
    """Declarative field mapping inside one CRC32-protected `/pref/*.cfg` domain struct."""

    key: str
    offset: int
    kind: str  # "choice" | "switch" | "spin" | "str" | "u32" | "i16" | "u16"
    title: str
    subtitle: str = ""
    choices: tuple[str, ...] = ()
    lo: int = 0
    hi: int = 255
    step: int = 1
    length: int = 1


@dataclasses.dataclass(frozen=True)
class DomainSpec:
    index: int
    id: str
    title: str
    icon: str
    path: str
    fields: tuple[FieldSpec, ...]


# Canonical layouts matching `src/firmware/src/config/{display,audio,keys,system,battery,apps}.rs`
CONFIG_DOMAINS: tuple[DomainSpec, ...] = (
    DomainSpec(
        0, "display", "Display", "video-display-symbolic", "/pref/display.cfg",
        (
            FieldSpec("backlight_mode", 1, "choice", "Backlight Timeout", choices=("Off", "5s", "10s", "30s", "1m", "Always On")),
            FieldSpec("backlight_max", 2, "spin", "Max Brightness", lo=1, hi=10),
            FieldSpec("backlight_min", 3, "spin", "Min Brightness", lo=0, hi=10),
            FieldSpec("contrast", 4, "spin", "LCD Contrast (%)", lo=0, hi=100, step=5),
            FieldSpec("inverted", 5, "switch", "Invert Pixels", "Swap black and white pixels"),
            FieldSpec("boot_splash_mode", 7, "switch", "Boot Splash", "Show startup graphic on boot"),
            FieldSpec("boot_splash_anim", 6, "choice", "Splash Animation", choices=("None", "Dither Fill", "Invert Dissolve", "Curtain Wipe", "Center Reveal", "Slide Up")),
            FieldSpec("boot_splash_duration", 8, "choice", "Splash Duration", choices=("Skip", "0.5s", "1.0s", "2.0s", "3.0s")),
            FieldSpec("shading_mode", 9, "choice", "Shading Mode", choices=("Grayscale", "Dither", "Monochrome")),
            FieldSpec("ui_animations", 10, "choice", "UI Animations", choices=("Off", "Fast", "Normal", "Smooth")),
            FieldSpec("refresh_rate", 11, "choice", "Refresh Rate", choices=("Quiet (50ms)", "Standard (18ms)", "Turbo (15ms)", "Ultra (12ms)")),
            FieldSpec("backlight_color", 12, "choice", "RGB Backlight Preset", "UV-K10 Pro PWM color", choices=("Amber", "Ice Cyan", "Emerald", "Cobalt", "Night Red", "Daylight", "Violet", "Custom")),
        ),
    ),
    DomainSpec(
        1, "audio", "Audio", "audio-speakers-symbolic", "/pref/audio.cfg",
        (
            FieldSpec("volume", 1, "spin", "AF Volume", "Preamp / DAC gain", lo=0, hi=10),
            FieldSpec("key_beep", 2, "choice", "Key Beep", choices=("Off", "Tone", "Click", "Double", "Warning", "Scroll", "Custom")),
            FieldSpec("mic_gain", 3, "spin", "Microphone Gain (dB)", lo=0, hi=31),
            FieldSpec("roger_beep", 4, "switch", "Roger Beep", "Play end-of-transmission tone"),
            FieldSpec("voice_prompt", 5, "switch", "Voice / Audio Prompts"),
            FieldSpec("beep_gain", 6, "spin", "Tone Beep Gain", lo=0, hi=10),
            FieldSpec("boot_jingle", 7, "choice", "Boot Jingle", choices=("Off", "Chime", "Nokia", "Chirp", "GameBoy")),
            FieldSpec("audio_profile", 8, "choice", "Audio EQ Profile", choices=("Flat", "Clean", "Mid", "Boost", "Max")),
            FieldSpec("compander", 9, "choice", "Compander", choices=("Off", "RX+TX", "RX Only", "TX Only")),
            FieldSpec("af_filter", 10, "choice", "AF Filter", choices=("Standard", "Flat Data", "Bright")),
            FieldSpec("squelch_tail", 11, "choice", "Squelch Tail Elimination", choices=("Off", "55Hz STE", "120 Deg", "180 Deg")),
        ),
    ),
    DomainSpec(
        2, "keys", "Keys", "input-keyboard-symbolic", "/pref/keys.cfg",
        (
            FieldSpec("nav_layout", 1, "choice", "Navigation Layout", choices=("UV-K1", "UV-K5")),
            FieldSpec("auto_lock", 2, "choice", "Auto Keypad Lock", choices=("Off", "15s", "30s", "1 min", "2 min")),
            FieldSpec("f_key_timeout", 3, "choice", "F-Key Timeout", choices=("Toggle", "1s", "2s", "3s", "5s")),
            FieldSpec("fast_scroll", 4, "switch", "Fast Scroll", "Accelerate list navigation when holding Up/Down"),
            FieldSpec("hold_delay", 5, "choice", "Long-Press Delay", choices=("250ms", "350ms", "500ms", "750ms")),
            FieldSpec("repeat_rate", 6, "choice", "Key Repeat Rate", choices=("30ms (Turbo)", "50ms (Fast)", "80ms (Norm)", "120ms (Slow)")),
            FieldSpec("ptt_mode", 7, "choice", "PTT Mode", choices=("Momentary", "Toggle / Latch", "2x Press Latch")),
            FieldSpec("f_drawer", 8, "switch", "F-Shortcut Drawer", "Show slide-up shortcut badges when F is active"),
        ),
    ),
    DomainSpec(
        3, "system", "System", "preferences-system-symbolic", "/pref/system.cfg",
        (
            FieldSpec("owner", 12, "str", "Owner Callsign", "Up to 12 ASCII characters", length=12),
            FieldSpec("tag", 24, "str", "Device Tag", "Up to 8 ASCII characters", length=8),
            FieldSpec("custom_model", 32, "str", "Custom Model Label", "Up to 12 ASCII characters", length=12),
            FieldSpec("radio_id", 8, "u32", "Radio / DMR ID", lo=0, hi=16_777_215),
            FieldSpec("cpu_clock", 3, "choice", "MCU Clock", choices=("16 MHz", "24 MHz", "32 MHz", "48 MHz", "72 MHz")),
            FieldSpec("uart_baud", 2, "choice", "UART Baud Rate", choices=("115200", "38400", "230400", "460800", "921600", "1.5M")),
            FieldSpec("tx_lock", 4, "switch", "Global TX Lock (RX-Only)", "Hardware-wide transmit inhibit"),
            FieldSpec("tz_quarter", 7, "spin", "Timezone (15m steps + 48)", "48 = UTC+00:00", lo=0, hi=104),
        ),
    ),
    DomainSpec(
        4, "battery", "Battery", "battery-good-symbolic", "/pref/battery.cfg",
        (
            FieldSpec("battery_type", 1, "choice", "Battery Pack", choices=("1600 mAh", "2200 mAh", "3500 mAh", "1500 mAh (K1)", "2500 mAh (K1)", "External")),
            FieldSpec("power_profile", 3, "choice", "Power Profile", choices=("Power Save", "Balanced", "Performance")),
            FieldSpec("auto_power_off_min", 4, "choice", "Auto Power Off", choices=("Off", "15 Mins", "30 Mins", "1 Hour")),
            FieldSpec("charging_detect", 5, "switch", "Charge Detection", "Detect USB-C / cradle charging"),
            FieldSpec("calib_tweak_mv", 6, "i16", "Voltage Calibration Tweak (mV)", lo=-500, hi=500, step=10),
            FieldSpec("low_bat_warn_mv", 8, "u16", "Low Battery Warning (mV)", lo=5500, hi=8400, step=50),
            FieldSpec("low_bat_shut_mv", 10, "u16", "Low Battery Cutoff (mV)", lo=5000, hi=8000, step=50),
        ),
    ),
    DomainSpec(
        5, "apps", "Apps", "application-x-executable-symbolic", "/pref/apps.cfg",
        (
            FieldSpec("launcher_style", 1, "choice", "Home Launcher Style", choices=("Grid (3×2)", "Kinetic List")),
            FieldSpec("show_numbers", 2, "switch", "Show Key Badges (1..6)"),
            FieldSpec("show_labels", 3, "switch", "Show App Labels"),
            FieldSpec("startup_app", 4, "choice", "Startup App", choices=("Home Launcher", "Radio (VFO)", "Custom App")),
            FieldSpec("pager_policy", 6, "choice", "Pager Policy", choices=("Balanced", "Fast (1 KB Window)", "Max Concurrent")),
            FieldSpec("swap_policy", 7, "choice", "Swap Policy", choices=("Off", "SRAM LZSS", "Flash Suspend")),
            FieldSpec("daemon_budget_ms", 12, "spin", "Daemon Tick Budget (ms)", lo=2, hi=16),
            FieldSpec("hook_budget_ms", 13, "spin", "UI/VFO Hook Budget (ms)", lo=2, hi=32),
            FieldSpec("max_strikes", 14, "spin", "Crash-Loop Quarantine Strikes", lo=0, hi=3),
            FieldSpec("zone_b_cache_kb", 15, "spin", "Pager Cache Ceiling (KB)", lo=1, hi=4),
        ),
    ),
)


def read_field_from_bytes(buf: bytes, f: FieldSpec) -> Any:
    """Decode one FieldSpec value from raw `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        return buf[f.offset] if f.offset < len(buf) else 0
    if f.kind == "u32":
        return struct.unpack_from("<I", buf, f.offset)[0] if f.offset + 4 <= len(buf) else 0
    if f.kind == "i16":
        return struct.unpack_from("<h", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "u16":
        return struct.unpack_from("<H", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "str":
        raw = buf[f.offset : f.offset + f.length]
        return raw.split(b"\x00", 1)[0].decode("ascii", errors="ignore").rstrip(" ")
    return 0


def write_field_to_bytes(buf: bytearray, f: FieldSpec, value: Any) -> None:
    """Encode one FieldSpec value in-place into mutable `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        if f.offset < len(buf):
            buf[f.offset] = max(0, min(255, int(value)))
    elif f.kind == "u32":
        if f.offset + 4 <= len(buf):
            struct.pack_into("<I", buf, f.offset, max(0, int(value)))
    elif f.kind == "i16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<h", buf, f.offset, max(-32768, min(32767, int(value))))
    elif f.kind == "u16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<H", buf, f.offset, max(0, min(65535, int(value))))
    elif f.kind == "str":
        if f.offset + f.length <= len(buf):
            enc = str(value).encode("ascii", errors="ignore")[: f.length]
            padded = enc.ljust(f.length, b"\x00")
            buf[f.offset : f.offset + f.length] = padded


class RadioSettingsView:
    """Native GNOME HIG editor for all 6 on-device `/pref/*.cfg` configuration domains."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_open_tab: Callable[[str], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_open_tab = on_open_tab

        self._raw_domains: dict[int, bytearray] = {}
        self._widgets: dict[tuple[int, str], tuple[FieldSpec, Any]] = {}
        self._updating = False
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())
        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_sensitivity(), main_thread=True)

    def _build(self) -> Gtk.Stack:
        self.stack = Gtk.Stack()

        offline = Adw.StatusPage(
            icon_name="preferences-system-symbolic",
            title="No Radio Connected",
            description="Connect a RigWire radio to read and edit on-device /pref/*.cfg settings.",
        )
        offline.add_css_class("compact")
        self.stack.add_named(offline, "offline")

        tb = Adw.ToolbarView()

        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        bar.add_css_class("toolbar")
        self._cat_lbl = Gtk.Label(label="Display", xalign=0, hexpand=True, margin_start=6)
        self._cat_lbl.add_css_class("heading")
        bar.append(self._cat_lbl)

        ref_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text="Reload Settings from Radio")
        ref_btn.add_css_class("flat")
        ref_btn.connect("clicked", lambda _b: self.reload_all())
        bar.append(ref_btn)

        top_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        top_wrap.append(bar)
        top_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        tb.add_top_bar(top_wrap)

        # GNOME Settings-style left navigation sidebar + right PreferencesPage stack (no nested tab bars)
        split = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, hexpand=True, vexpand=True)
        nav = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE)
        nav.add_css_class("navigation-sidebar")
        nav.set_size_request(146, -1)

        self.pages_stack = Gtk.Stack(hexpand=True, vexpand=True, transition_type=Gtk.StackTransitionType.CROSSFADE, transition_duration=100)
        first_row: Gtk.ListBoxRow | None = None

        for dom in CONFIG_DOMAINS:
            page = Adw.PreferencesPage()
            grp = Adw.PreferencesGroup(title=dom.title, description=f"Live CRC32-protected {dom.path}")
            for f in dom.fields:
                row = self._make_field_row(dom, f)
                grp.add(row)
                self._widgets[(dom.index, f.key)] = (f, row)
            if dom.id == "system":
                rtc_row = Adw.ActionRow(title="Real-Time Clock", subtitle="Sync radio RTC to host UTC time")
                rtc_btn = Gtk.Button(label="Sync Clock", valign=Gtk.Align.CENTER)
                rtc_btn.connect("clicked", lambda _b: self._sync_clock())
                rtc_row.add_suffix(rtc_btn)
                grp.add(rtc_row)
            page.add(grp)
            self.pages_stack.add_named(page, dom.id)

            nrow = Gtk.ListBoxRow()
            nrow._dom_id = dom.id  # type: ignore[attr-defined]
            nrow._dom_title = dom.title  # type: ignore[attr-defined]
            nbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
            nbox.append(Gtk.Image.new_from_icon_name(dom.icon))
            nbox.append(Gtk.Label(label=dom.title, xalign=0, ellipsize=3))
            nrow.set_child(nbox)
            nav.append(nrow)
            if first_row is None:
                first_row = nrow

        def _on_nav(_lb: Any, r: Any) -> None:
            if r is not None:
                self.pages_stack.set_visible_child_name(r._dom_id)
                self._cat_lbl.set_text(r._dom_title)

        nav.connect("row-selected", _on_nav)
        if first_row is not None:
            nav.select_row(first_row)

        split.append(nav)
        split.append(Gtk.Separator(orientation=Gtk.Orientation.VERTICAL))
        split.append(self.pages_stack)
        tb.set_content(split)
        self.stack.add_named(tb, "online")
        self.stack.set_visible_child_name("offline")
        return self.stack

    def _sync_clock(self) -> None:
        def _w() -> None:
            try:
                self.runtime.link.sync_clock()
                GLib.idle_add(self._on_toast, "Radio RTC synchronized to host clock")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Clock sync failed: {exc}")

        threading.Thread(target=_w, daemon=True, name="farad-dock-rtc").start()

    def _make_field_row(self, dom: DomainSpec, f: FieldSpec) -> Gtk.Widget:
        if f.kind == "switch":
            row = Adw.SwitchRow(title=f.title, subtitle=f.subtitle)
            row.connect("notify::active", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_active())))
            return row
        if f.kind == "choice":
            row = Adw.ComboRow(title=f.title, subtitle=f.subtitle, model=Gtk.StringList.new(list(f.choices)))
            row.connect("notify::selected", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_selected())))
            return row
        if f.kind in ("spin", "u32", "i16", "u16"):
            row = Adw.SpinRow.new_with_range(f.lo, f.hi, f.step)
            row.set_title(f.title)
            if f.subtitle:
                row.set_subtitle(f.subtitle)
            row.connect("notify::value", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_value())))
            return row
        # "str"
        row = Adw.EntryRow(title=f.title, show_apply_button=True)
        row.set_max_length(f.length)
        row.connect("apply", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        row.connect("entry-activated", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        return row

    def _on_mapped(self) -> None:
        if self._dirty:
            self.reload_all()

    def _on_link_change(self) -> None:
        self._dirty = True
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if online and self.widget.get_mapped():
            self.reload_all()

    def _sync_sensitivity(self) -> None:
        editable = not self.runtime.security.policy.read_only
        for _f, w in self._widgets.values():
            w.set_sensitive(editable)

    def reload_all(self) -> None:
        self._dirty = False
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if not online:
            return

        def _worker() -> None:
            loaded: dict[int, bytearray] = {}
            for dom in CONFIG_DOMAINS:
                try:
                    loaded[dom.index] = bytearray(lk.get_config_domain(dom.index))
                except Exception:
                    pass
            GLib.idle_add(self._apply_loaded, loaded)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-read").start()

    def _apply_loaded(self, loaded: dict[int, bytearray]) -> bool:
        self._raw_domains = loaded
        self._updating = True
        try:
            for dom in CONFIG_DOMAINS:
                raw = loaded.get(dom.index)
                if not raw:
                    continue
                for f in dom.fields:
                    val = read_field_from_bytes(raw, f)
                    _fs, w = self._widgets[(dom.index, f.key)]
                    if f.kind == "switch":
                        w.set_active(bool(val))
                    elif f.kind == "choice":
                        w.set_selected(max(0, min(len(f.choices) - 1, int(val))))
                    elif f.kind in ("spin", "u32", "i16", "u16"):
                        w.set_value(max(f.lo, min(f.hi, int(val))))
                    elif f.kind == "str":
                        w.set_text(str(val))
        finally:
            self._updating = False
        self._sync_sensitivity()
        return False

    def _on_field_edited(self, dom: DomainSpec, f: FieldSpec, value: Any) -> None:
        if self._updating:
            return
        raw = self._raw_domains.get(dom.index)
        if raw is None:
            return
        if self.runtime.security.policy.read_only:
            self._on_toast("Safe Mode / Read-Only blocks editing radio settings")
            return
        write_field_to_bytes(raw, f, value)
        payload = bytes(raw)

        def _worker() -> None:
            try:
                self.runtime.link.set_config_domain(dom.index, payload)
                GLib.idle_add(self._on_toast, f"Updated {dom.title}: {f.title}")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Save {dom.path} failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-write").start()
