"""Radio Control View: live VFO A/B tuning, S-Meter, modulation, squelch & PTT."""

from __future__ import annotations

from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gtk  # noqa: E402

from ..runtime import DockRuntime

MODULATIONS: tuple[str, ...] = ("FM", "NFM", "AM", "USB", "LSB", "CW", "FSK")
STEP_OPTIONS_HZ: tuple[tuple[str, int], ...] = (
    ("2.5 kHz", 2_500),
    ("5 kHz", 5_000),
    ("6.25 kHz", 6_250),
    ("12.5 kHz", 12_500),
    ("25 kHz", 25_000),
    ("100 kHz", 100_000),
    ("1 MHz", 1_000_000),
)
BAND_PRESETS: tuple[tuple[str, int, str], ...] = (
    ("2m Calling", 146_520_000, "FM"),
    ("ISS Voice", 145_800_000, "FM"),
    ("PMR446 Ch 1", 446_006_250, "NFM"),
    ("70cm Calling", 446_000_000, "FM"),
    ("NOAA Weather", 162_550_000, "FM"),
    ("Airband Guard", 121_500_000, "AM"),
    ("CB Channel 19", 27_185_000, "AM"),
)


def parse_freq_mhz_to_hz(text: str) -> int | None:
    """Parse a user frequency string in MHz (e.g. '145.500', '446.00625') into Hz."""
    s = text.strip().replace(",", ".").replace(" ", "")
    if not s:
        return None
    try:
        val = float(s)
    except ValueError:
        return None
    hz = int(round(val * 1_000_000)) if val < 10_000 else int(round(val))
    if 18_000_000 <= hz <= 1_300_000_000:
        return hz
    return None


def fmt_freq_mhz(hz: int) -> str:
    return f"{hz / 1_000_000.0:.5f} MHz"


class RadioView:
    """Focused, uncluttered GNOME HIG transceiver workbench over RigWire."""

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
        self._updating = False
        self._step_hz = 12_500

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self.refresh(force=True))

        runtime.events.subscribe("link.connected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.telemetry", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self.refresh(), main_thread=True)
        self.refresh(force=True)

    def _build(self) -> Gtk.Stack:
        self.stack = Gtk.Stack()

        offline = Adw.StatusPage(
            icon_name="network-wireless-symbolic",
            title="No Radio Connected",
            description="Connect a RigWire radio or start the hardware emulator for live RF control.",
        )
        offline.add_css_class("compact")
        self.stack.add_named(offline, "offline")

        page = Adw.PreferencesPage()

        # --- VFO & S-Meter Card ---
        hero_grp = Adw.PreferencesGroup()
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        card.add_css_class("card")
        card.add_css_class("device-hero")

        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        vfo_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        vfo_box.add_css_class("linked")
        self.vfo_a_btn = Gtk.ToggleButton(label="VFO A", active=True)
        self.vfo_b_btn = Gtk.ToggleButton(label="VFO B", group=self.vfo_a_btn)
        self.vfo_a_btn.connect("toggled", lambda b: self._on_vfo_btn(0) if b.get_active() and not self._updating else None)
        self.vfo_b_btn.connect("toggled", lambda b: self._on_vfo_btn(1) if b.get_active() and not self._updating else None)
        vfo_box.append(self.vfo_a_btn)
        vfo_box.append(self.vfo_b_btn)
        top.append(vfo_box)

        self.freq_readout = Gtk.Label(label="145.50000 MHz", xalign=0.5, hexpand=True)
        self.freq_readout.add_css_class("emu-freq-readout")
        top.append(self.freq_readout)

        presets_btn = Gtk.MenuButton(label="Presets", tooltip_text="Quick band presets")
        presets_btn.set_popover(self._build_presets_popover())
        top.append(presets_btn)
        card.append(top)

        # S-Meter bar
        s_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.s_lbl = Gtk.Label(label="S0 · -127 dBm", xalign=0)
        self.s_lbl.add_css_class("caption")
        self.s_lbl.add_css_class("dim-label")
        self.s_lbl.add_css_class("numeric")
        self.s_bar = Gtk.LevelBar(min_value=0.0, max_value=100.0, hexpand=True, valign=Gtk.Align.CENTER)
        self.s_bar.add_css_class("stat-bar")
        self.s_bar.add_offset_value("low", 25.0)
        self.s_bar.add_offset_value("high", 65.0)
        self.s_bar.add_offset_value("full", 90.0)
        s_row.append(self.s_lbl)
        s_row.append(self.s_bar)
        card.append(s_row)

        # Step tuning & PTT row
        ctrl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        step_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        step_box.add_css_class("linked")
        dn_b = Gtk.Button(icon_name="go-previous-symbolic", tooltip_text="Step Down")
        dn_b.connect("clicked", lambda _b: self._nudge(-1))
        self.step_dd = Gtk.DropDown.new_from_strings([lbl for lbl, _ in STEP_OPTIONS_HZ])
        self.step_dd.set_selected(3)  # 12.5 kHz
        self.step_dd.connect("notify::selected", lambda d, _p: setattr(self, "_step_hz", STEP_OPTIONS_HZ[d.get_selected()][1]))
        up_b = Gtk.Button(icon_name="go-next-symbolic", tooltip_text="Step Up")
        up_b.connect("clicked", lambda _b: self._nudge(1))
        step_box.append(dn_b)
        step_box.append(self.step_dd)
        step_box.append(up_b)

        self.ptt_btn = Gtk.ToggleButton(label="PTT")
        self.ptt_btn.add_css_class("destructive-action")
        self.ptt_btn.connect("toggled", self._on_ptt_toggled)

        ctrl.append(step_box)
        ctrl.append(Gtk.Box(hexpand=True))
        ctrl.append(self.ptt_btn)
        card.append(ctrl)

        hero_grp.add(card)
        page.add(hero_grp)

        # --- Direct Tuning & Demodulation ---
        tune_grp = Adw.PreferencesGroup(title="Tuning &amp; Demodulation")

        self.freq_entry = Adw.EntryRow(title="Frequency (MHz)", show_apply_button=True)
        self.freq_entry.connect("apply", lambda _r: self._apply_freq_entry())
        self.freq_entry.connect("entry-activated", lambda _r: self._apply_freq_entry())
        tune_grp.add(self.freq_entry)

        self.mod_row = Adw.ComboRow(title="Modulation", model=Gtk.StringList.new(list(MODULATIONS)))
        self.mod_row.connect("notify::selected", self._on_mod_selected)
        tune_grp.add(self.mod_row)

        self.sql_row = Adw.SpinRow.new_with_range(0, 9, 1)
        self.sql_row.set_title("Squelch")
        self.sql_row.set_subtitle("0 = Open / Monitor, 9 = Tight")
        self.sql_row.connect("notify::value", self._on_sql_changed)
        tune_grp.add(self.sql_row)

        self.fine_row = Adw.SpinRow.new_with_range(-5000, 5000, 10)
        self.fine_row.set_title("Fine Offset (10 Hz)")
        self.fine_row.set_subtitle("RIT / SSB BFO fine tuning")
        self.fine_row.connect("notify::value", self._on_fine_changed)
        tune_grp.add(self.fine_row)
        page.add(tune_grp)

        self.stack.add_named(page, "online")
        return self.stack

    def _build_presets_popover(self) -> Gtk.Popover:
        pop = Gtk.Popover()
        lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        lb.add_css_class("navigation-sidebar")
        for label, hz, mod in BAND_PRESETS:
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12, margin_start=6, margin_end=6, margin_top=3, margin_bottom=3)
            box.append(Gtk.Label(label=label, xalign=0, hexpand=True))
            sub = Gtk.Label(label=f"{hz / 1_000_000.0:.4f} {mod}", xalign=1)
            sub.add_css_class("caption")
            sub.add_css_class("dim-label")
            sub.add_css_class("numeric")
            box.append(sub)
            row = Gtk.ListBoxRow(child=box)
            row._preset = (hz, mod)  # type: ignore[attr-defined]
            lb.append(row)
        lb.connect("row-activated", lambda _lb, r: (pop.popdown(), self._tune_preset(r._preset[0], r._preset[1])))
        pop.set_child(lb)
        return pop

    def refresh(self, *, force: bool = False) -> None:
        if not force and not self.widget.get_mapped():
            return
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if not online:
            return
        rs = lk.radio_state or {}
        hz = int(rs.get("rx_freq_hz") or 145_500_000)
        mod = str(rs.get("mod_name") or "FM").upper()
        sql = int(rs.get("squelch") or 0)
        rssi = int(rs.get("rssi_dbm") if rs.get("rssi_dbm") is not None else -127)
        active_vfo = int(rs.get("active_vfo") or 0)
        fine = int(rs.get("fine_offset_dhz") or 0)

        self._updating = True
        try:
            self.freq_readout.set_text(f"{fmt_freq_mhz(hz)}  ·  {mod}")
            if not self.freq_entry.has_focus():
                self.freq_entry.set_text(f"{hz / 1_000_000.0:.5f}")
            if mod in MODULATIONS:
                self.mod_row.set_selected(MODULATIONS.index(mod))
            self.sql_row.set_value(max(0, min(9, sql)))
            self.fine_row.set_value(max(-5000, min(5000, fine)))
            self.vfo_a_btn.set_active(active_vfo == 0)
            self.vfo_b_btn.set_active(active_vfo == 1)

            pct = max(0.0, min(100.0, (rssi + 130.0) * 1.1))
            s_unit = f"S9+{rssi + 73}" if rssi >= -70 else f"S{max(0, min(9, int(round(9 + (rssi + 73) / 6.0))))}"
            self.s_lbl.set_text(f"{s_unit} · {rssi} dBm")
            self.s_bar.set_value(pct)

            tx_ok = self.runtime.security.allow_usb_tx
            self.ptt_btn.set_sensitive(tx_ok)
            self.ptt_btn.set_tooltip_text(
                "Transmit over USB (PTT)" if tx_ok else "Enable 'Allow USB TX' on Home to unlock PTT"
            )
        finally:
            self._updating = False

    def _on_vfo_btn(self, idx: int) -> None:
        self.runtime.link.set_vfo(idx)

    def _nudge(self, direction: int) -> None:
        cur = int((self.runtime.link.radio_state or {}).get("rx_freq_hz") or 145_500_000)
        self.runtime.link.set_frequency_hz(cur + direction * self._step_hz)

    def _apply_freq_entry(self) -> None:
        hz = parse_freq_mhz_to_hz(self.freq_entry.get_text())
        if hz is None:
            self._on_toast("Enter a valid frequency between 18.000 and 1300.000 MHz")
            return
        self.runtime.link.set_frequency_hz(hz)
        self._on_toast(f"Tuned to {fmt_freq_mhz(hz)}")

    def _on_mod_selected(self, row: Adw.ComboRow, _p: Any) -> None:
        if self._updating:
            return
        mod = MODULATIONS[row.get_selected()]
        try:
            self.runtime.link.set_modulation(mod)
        except Exception as exc:
            self._on_toast(str(exc))

    def _on_sql_changed(self, row: Adw.SpinRow, _p: Any) -> None:
        if not self._updating:
            self.runtime.link.set_squelch(int(row.get_value()))

    def _on_fine_changed(self, row: Adw.SpinRow, _p: Any) -> None:
        if not self._updating:
            self.runtime.link.set_fine_offset_dhz(int(row.get_value()))

    def _tune_preset(self, hz: int, mod: str) -> None:
        self.runtime.link.set_frequency_hz(hz)
        self.runtime.link.set_modulation(mod)
        self._on_toast(f"Tuned {fmt_freq_mhz(hz)} ({mod})")

    def _on_ptt_toggled(self, btn: Gtk.ToggleButton) -> None:
        if self._updating:
            return
        want = btn.get_active()
        try:
            self.runtime.link.set_ptt(want)
            self._on_toast("TX Active (PTT ON)" if want else "RX (PTT OFF)")
        except PermissionError as exc:
            self._on_toast(str(exc))
            self._updating = True
            btn.set_active(False)
            self._updating = False
