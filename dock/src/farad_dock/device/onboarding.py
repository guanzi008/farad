"""First-Time Radio Setup & Provisioning Engine (headless, zero GTK dependencies).

Handles:
  - Live detection of radio state: Farad OS (configured / fresh), Factory Bootloader,
    Factory Stock Firmware (Quansheng K1/K5v3 0x0514 CPS or UV-K10 Pro 0x02BC K8 CPS),
    or uninitialized/offline port.
  - User-friendly Setup Flavors, default app bundles, shell & first-boot preferences.
  - Local UTC timezone offset -> Farad `tz_quarter` (15-min steps + 48) calculation.
  - End-to-end multi-stage provisioning pipeline with live speed (KB/s) & progress callbacks.
"""

from __future__ import annotations

import dataclasses
import datetime
import struct
import tempfile
import threading
import time
from pathlib import Path
from typing import Any, Callable

from .. import REPO_ROOT
from ..render.handset.catalog import radio_model
from .chirp import import_chirp_csv
from .firmware import (
    discover_local_firmware,
    flash_via_stock_bootloader,
    inspect_firmware_file,
    sync_xfw_modules_over_rigwire,
)
from .stock_ops import (
    DEFAULT_BACKUP_DIR,
    BackupResult,
    backup_farad_calib_and_snapshot,
    backup_k1_k5_stock_eeprom,
    backup_k10pro_stock_calib,
    identify_third_party_firmware,
    save_backup_bundle,
)
from .lang_packs import (
    REMOTE_FONT_DIR,
    REMOTE_LANG_DIR,
    compile_toml_to_lng,
    discover_local_fonts,
    discover_local_lang_catalogs,
)
from .link import REBOOT_BOOTLOADER
from .model_profiles import firmware_matches_model, model_profile
from .packages import discover_workspace_packages
from .radio_config import (
    CONFIG_DOMAINS,
    SYS_DOMAIN_IDX,
    SYS_LEN_LANG_PATH,
    SYS_OFF_LANG_ACTIVE,
    SYS_OFF_LANG_PATH,
    read_field_from_bytes,
    write_field_to_bytes,
)
from .usb import DetectedPort, detect_hardware_model, probe_bootloader_beacon

try:
    import flasher as _flasher
except Exception:
    _flasher = None  # type: ignore[assignment]


# ---------------------------------------------------------------------------
# Radio State Classification
# ---------------------------------------------------------------------------

STATE_FARAD_CONFIGURED = "farad_configured"
STATE_FARAD_FRESH = "farad_fresh"
STATE_FACTORY_BOOTLOADER = "factory_bootloader"
STATE_FACTORY_FIRMWARE = "factory_firmware"
STATE_UNKNOWN = "unknown"

GOAL_INSTALL_FARAD = "install_farad"
GOAL_CONFIGURE = "configure"
GOAL_RESTORE_FACTORY = "restore_factory"


@dataclasses.dataclass
class RadioProbeResult:
    state: str  # one of STATE_*
    port: str = ""
    model_id: str = "k1"
    model_name: str = "Quansheng UV-K1"
    firmware_name: str = ""
    firmware_version: str = ""
    bootloader_version: str = ""
    bootloader_protocol: str = ""
    uid: str = ""
    owner_callsign: str = ""
    installed_apps: int = 0
    is_emulated: bool = False

    @property
    def is_factory(self) -> bool:
        return self.state in (STATE_FACTORY_BOOTLOADER, STATE_FACTORY_FIRMWARE)

    @property
    def is_farad(self) -> bool:
        return self.state in (STATE_FARAD_CONFIGURED, STATE_FARAD_FRESH)

    @property
    def needs_flash(self) -> bool:
        return self.is_factory

    @property
    def needs_bootloader_entry(self) -> bool:
        return self.state == STATE_FACTORY_FIRMWARE


# ---------------------------------------------------------------------------
# User-Friendly Setup Flavors
# ---------------------------------------------------------------------------

@dataclasses.dataclass(frozen=True)
class SetupFlavor:
    id: str
    title: str
    subtitle: str
    icon_name: str
    recommended: bool = False
    packages: tuple[str, ...] = ()
    launcher_style: int = 0   # 0 = Grid (3x2), 1 = Kinetic List
    startup_app: int = 0      # 0 = Home Launcher, 1 = Radio (VFO)
    ui_animations: int = 3    # 0=Off, 1=Fast, 2=Normal, 3=Smooth
    boot_jingle: int = 1      # 0=Off, 1=Chime


SETUP_FLAVORS: tuple[SetupFlavor, ...] = (
    SetupFlavor(
        id="standard",
        title="Standard",
        subtitle="Everyday radio with icon launcher, smooth animations, essential apps & system tools",
        icon_name="starred-symbolic",
        recommended=True,
        packages=(
            "vfo.pkg",
            "settings.pkg",
            "explorer.pkg",
            "clock.pkg",
            "power.mod",
            "rtc.mod",
            "pkgman.mod",
            "textinput.mod",
            "notifyd.dmn",
        ),
        launcher_style=0,
        startup_app=0,
        ui_animations=3,
        boot_jingle=1,
    ),
    SetupFlavor(
        id="field_ops",
        title="Field Ops & Digital",
        subtitle="Portable ham toolkit with VFO startup, beacon, scripts, clock, gallery & recovery tools",
        icon_name="network-wireless-symbolic",
        packages=(
            "vfo.pkg",
            "settings.pkg",
            "beacon.pkg",
            "explorer.pkg",
            "scripts.pkg",
            "clock.pkg",
            "gallery.pkg",
            "power.mod",
            "rtc.mod",
            "pkgman.mod",
            "textinput.mod",
            "notifyd.dmn",
            "recovery.mod",
        ),
        launcher_style=1,
        startup_app=1,
        ui_animations=2,
        boot_jingle=1,
    ),
    SetupFlavor(
        id="full",
        title="Full Experience",
        subtitle="Everything included: all essentials, digital tools, USB rig modes, and recovery suite",
        icon_name="applications-other-symbolic",
        packages=(
            "vfo.pkg",
            "settings.pkg",
            "explorer.pkg",
            "clock.pkg",
            "beacon.pkg",
            "scripts.pkg",
            "gallery.pkg",
            "buddy.pkg",
            "power.mod",
            "rtc.mod",
            "pkgman.mod",
            "textinput.mod",
            "notifyd.dmn",
            "dfu.mod",
            "recovery.mod",
            "calib.mod",
            "sysinfo.mod",
            "usb_cat.mod",
        ),
        launcher_style=0,
        startup_app=0,
        ui_animations=3,
        boot_jingle=1,
    ),
    SetupFlavor(
        id="minimal",
        title="Minimal Radio",
        subtitle="Fastest, cleanest radio-first setup — boots straight into VFO with no extras",
        icon_name="radio-symbolic",
        packages=(
            "vfo.pkg",
            "settings.pkg",
            "power.mod",
            "rtc.mod",
        ),
        launcher_style=1,
        startup_app=1,
        ui_animations=1,
        boot_jingle=0,
    ),
)


def flavor_by_id(fid: str) -> SetupFlavor:
    for fl in SETUP_FLAVORS:
        if fl.id == fid:
            return fl
    return SETUP_FLAVORS[0]


# ---------------------------------------------------------------------------
# Timezone & RTC Helpers
# ---------------------------------------------------------------------------

def local_tz_quarter(now: datetime.datetime | None = None) -> tuple[int, str]:
    """Return `(tz_quarter, human_label)` matching Farad `SystemConfig.tz_quarter` (15-min steps + 48)."""
    dt = now or datetime.datetime.now().astimezone()
    off = dt.utcoffset() or datetime.timedelta(0)
    total_min = int(off.total_seconds() // 60)
    q = max(0, min(104, (total_min // 15) + 48))
    sign = "+" if total_min >= 0 else "-"
    abs_min = abs(total_min)
    label = f"UTC{sign}{abs_min // 60:02d}:{abs_min % 60:02d}"
    return q, label


# ---------------------------------------------------------------------------
# Stock Factory CPS Probe (Read-Only)
# ---------------------------------------------------------------------------

def probe_stock_cps(port: str, timeout_s: float = 0.75) -> dict[str, str] | None:
    """Safely probe a USB/UART port for running Quansheng stock firmware (K1/K5 0x0514 or K10 Pro 0x02BC)."""
    if _flasher is None or not port or port.startswith(("tcp://", "socket://")):
        return None
    try:
        ser = _flasher.open_port(port, baudrate=_flasher.BAUDRATE, timeout=0.0, write_timeout=0.5)
    except Exception:
        return None
    try:
        # 1. Try Quansheng UV-K1 / UV-K5v3 stock CPS hello (0x0514 -> 0x0515)
        proto = _flasher.Protocol(port)
        proto.ser = ser
        ser.reset_input_buffer()
        ts = struct.pack("<I", int(time.time()) & 0xFFFFFFFF)
        proto.send(0x0514, ts)
        deadline = time.monotonic() + min(0.40, timeout_s)
        while time.monotonic() < deadline:
            msg = proto.fetch_message(wait_s=0.05)
            if msg and msg[0] == 0x0515 and len(msg[1]) >= 4:
                ver = msg[1][:16].split(b"\x00")[0].decode("ascii", errors="ignore").strip()
                return {
                    "version": ver or "Stock K1/K5",
                    "model": "k1",
                    "protocol": "qs-cps-v7",
                }
            if msg and msg[0] in (_flasher.MSG_NOTIFY_DEV_INFO, _flasher.MSG_K10_DEV_INFO):
                # Caught a bootloader beacon instead!
                return None

        # 2. Try Quansheng UV-K10 Pro K8 CPS hello (0x02BC -> 0x02BD, CRC-16/X25)
        proto.use_x25 = True
        ser.reset_input_buffer()
        session = int(time.time()) & 0xFFFFFFFF
        hello_payload = struct.pack("<II", session, session) + bytes(16)
        proto.send(_flasher.MSG_K10_HELLO, hello_payload, declared_len=4, use_xor=True)
        deadline = time.monotonic() + min(0.40, timeout_s)
        while time.monotonic() < deadline:
            msg = proto.fetch_message(wait_s=0.05)
            if msg and msg[0] == _flasher.MSG_K10_HELLO_RESP and len(msg[1]) >= 4:
                ver = msg[1][:16].split(b"\x00")[0].decode("ascii", errors="ignore").strip()
                return {
                    "version": ver or "Stock K10 Pro",
                    "model": "k10-pro",
                    "protocol": "k8-cps-v8",
                }
    except Exception:
        return None
    finally:
        try:
            ser.close()
        except Exception:
            pass
    return None


def probe_radio_state(
    link: Any,
    port: str = "",
    port_info: DetectedPort | None = None,
) -> RadioProbeResult:
    """Classify the currently connected or specified radio port into a `RadioProbeResult`."""
    # Case 1: Already connected via DockLink
    if link is not None and link.connected and (not port or port == link.port):
        mdl = radio_model(link.detected_model)
        if link.link_mode == "stock_bl":
            bl = link.bootloader_info or {}
            return RadioProbeResult(
                state=STATE_FACTORY_BOOTLOADER,
                port=link.port or port,
                model_id=mdl.id,
                model_name=f"Quansheng {mdl.label}",
                firmware_name="Factory Bootloader",
                bootloader_version=str(bl.get("version") or "Unknown"),
                bootloader_protocol=str(bl.get("protocol") or ""),
                uid=str(bl.get("uid") or ""),
                is_emulated=bool(link.is_emulated),
            )
        if link.link_mode == "rigwire":
            owner = ""
            installed_apps = 0
            try:
                sys_raw = link.get_config_domain(SYS_DOMAIN_IDX)
                owner_field = next(f for f in CONFIG_DOMAINS[SYS_DOMAIN_IDX].fields if f.key == "owner")
                owner = str(read_field_from_bytes(sys_raw, owner_field) or "").strip()
            except Exception:
                pass
            try:
                entries = link.list_dir("/apps")
                installed_apps = sum(
                    1 for e in entries
                    if not e.get("is_dir") and str(e.get("name", "")).lower().endswith((".pkg", ".mod", ".dmn"))
                )
            except Exception:
                pass
            is_fresh = (not owner) and (installed_apps <= 2)
            hello = link.hello_info or {}
            return RadioProbeResult(
                state=STATE_FARAD_FRESH if is_fresh else STATE_FARAD_CONFIGURED,
                port=link.port or port,
                model_id=mdl.id,
                model_name=f"Quansheng {mdl.label}",
                firmware_name=link.firmware_name or "Farad OS",
                firmware_version=str(hello.get("firmware_version") or hello.get("version") or ""),
                owner_callsign=owner,
                installed_apps=installed_apps,
                is_emulated=bool(link.is_emulated),
            )

    # Case 2: Unconnected port — probe bootloader beacon first, then stock CPS
    target_port = port or (port_info.device if port_info else "")
    if not target_port:
        return RadioProbeResult(state=STATE_UNKNOWN)

    bl = probe_bootloader_beacon(target_port, duration_s=0.65)
    if bl is not None:
        mid = "k10-pro" if bl.get("model") == "k10-pro" else detect_hardware_model(
            f"{port_info.pretty_name if port_info else ''} {bl.get('version', '')}",
            port_info=port_info,
        )
        mdl = radio_model(mid)
        return RadioProbeResult(
            state=STATE_FACTORY_BOOTLOADER,
            port=target_port,
            model_id=mdl.id,
            model_name=f"Quansheng {mdl.label}",
            firmware_name="Factory Bootloader",
            bootloader_version=str(bl.get("version") or ""),
            bootloader_protocol=str(bl.get("protocol") or ""),
            uid=str(bl.get("uid") or ""),
        )

    cps = probe_stock_cps(target_port, timeout_s=0.75)
    if cps is not None:
        mid = cps.get("model") or detect_hardware_model(
            f"{port_info.pretty_name if port_info else ''} {cps.get('version', '')}",
            port_info=port_info,
        )
        mdl = radio_model(mid)
        ver = str(cps.get("version") or "")
        return RadioProbeResult(
            state=STATE_FACTORY_FIRMWARE,
            port=target_port,
            model_id=mdl.id,
            model_name=f"Quansheng {mdl.label}",
            firmware_name=identify_third_party_firmware(ver),
            firmware_version=ver or "Stock",
            bootloader_protocol=str(cps.get("protocol") or ""),
        )

    # Fallback: port hint says stock_bl (e.g. 36b7:0001) even if CPS timed out
    if port_info and port_info.mode_hint == "stock_bl":
        mid = detect_hardware_model(port_info.pretty_name, port_info=port_info)
        mdl = radio_model(mid)
        return RadioProbeResult(
            state=STATE_FACTORY_FIRMWARE,
            port=target_port,
            model_id=mdl.id,
            model_name=f"Quansheng {mdl.label}",
            firmware_name="Factory Radio",
        )

    return RadioProbeResult(state=STATE_UNKNOWN, port=target_port)


# ---------------------------------------------------------------------------
# Firmware Discovery & Matching
# ---------------------------------------------------------------------------

def find_firmware_for_model(model_id: str, repo_root: Path | None = None) -> tuple[Path, dict[str, Any]] | None:
    """Find the best local `.xfw` or `.bin` firmware image matching `model_id`."""
    root = repo_root or REPO_ROOT
    candidates = discover_local_firmware(root)
    if not candidates:
        return None
    prof = model_profile(model_id)
    want_k10 = prof.family_id == "k10-pro"
    best: tuple[int, Path, dict[str, Any]] | None = None
    for path in candidates:
        try:
            info = inspect_firmware_file(path, verify_root=False)
        except Exception:
            continue
        if not info.get("vector_ok", True):
            continue
        compat, _warn = firmware_matches_model(model_id, info)
        if not compat:
            continue
        targets = [str(t).lower() for t in info.get("targets", ())]
        name_low = path.name.lower()
        score = 10
        if info.get("format") == "XFW":
            score += 5
        if want_k10 and (any("k10" in t for t in targets) or "k10" in name_low):
            score += 20
        elif not want_k10 and (any("k1" in t or "k5" in t for t in targets) or "k10" not in name_low):
            score += 15
        if best is None or score > best[0]:
            best = (score, path, info)
    return (best[1], best[2]) if best is not None else None


# ---------------------------------------------------------------------------
# Setup Plan & Multi-Stage Provisioning Pipeline
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class SetupPlan:
    goal: str = GOAL_INSTALL_FARAD  # GOAL_INSTALL_FARAD | GOAL_CONFIGURE | GOAL_RESTORE_FACTORY
    port: str = ""
    model_id: str = "k1"
    flavor_id: str = "standard"
    skip_flash: bool = False
    firmware_path: str = ""
    # Safety backup before flashing
    backup_calib: bool = True
    backup_full: bool = False
    backup_dir: str = str(DEFAULT_BACKUP_DIR)
    backup_completed: bool = False
    # Shell & UI feel
    launcher_style: int = 0   # 0 = Grid (3x2), 1 = Kinetic List
    startup_app: int = 0      # 0 = Home Launcher, 1 = Radio (VFO)
    ui_animations: int = 3    # 0..3
    backlight_mode: int = 2   # 10s
    backlight_color: int = 0  # UV-K10 Pro RGB PWM preset (0=Amber..6=Violet)
    key_beep: int = 1         # Tone
    roger_beep: bool = False
    boot_jingle: int = 1      # Chime
    nav_layout: int = 0       # 0 = UV-K1, 1 = UV-K5
    # Identity, language, clock & channels
    owner_callsign: str = ""
    device_tag: str = ""
    lang_code: str = "en"
    sync_rtc: bool = True
    tz_quarter: int = 48
    chirp_csv_path: str = ""
    # Packages to install
    selected_packages: list[str] = dataclasses.field(default_factory=list)


@dataclasses.dataclass
class SetupStageSpec:
    id: str
    title: str
    subtitle: str


def build_stage_list(plan: SetupPlan) -> list[SetupStageSpec]:
    """Compute the exact ordered stages that `run_setup_pipeline` will execute."""
    stages: list[SetupStageSpec] = []
    if plan.backup_calib and not plan.backup_completed:
        sub = "Save original calibration & full radio backup" if plan.backup_full else "Save untouched 512 B factory calibration"
        stages.append(SetupStageSpec("backup", "Safety Backup", sub))

    if plan.goal == GOAL_RESTORE_FACTORY:
        stages.append(SetupStageSpec("flash", "Restore Factory Firmware", "Flash official Quansheng stock image"))
        return stages

    if not plan.skip_flash and plan.firmware_path:
        stages.append(SetupStageSpec("flash", "Install Farad OS", "Flash firmware and verify boot"))
    if plan.sync_rtc:
        stages.append(SetupStageSpec("rtc", "Sync Radio Clock", "Set UTC time and local timezone"))
    stages.append(SetupStageSpec("settings", "Apply Preferences", "Configure shell, display, audio & callsign"))
    if plan.lang_code and plan.lang_code != "en":
        stages.append(SetupStageSpec("language", "Install Language Pack", f"Compile & upload {plan.lang_code.upper()} + font"))
    if plan.chirp_csv_path:
        stages.append(SetupStageSpec("channels", "Import Channels", Path(plan.chirp_csv_path).name))
    if plan.selected_packages:
        n = len(plan.selected_packages)
        stages.append(SetupStageSpec("apps", "Install Applications", f"Transfer {n} selected package{'s' if n != 1 else ''}"))
    return stages


def _wait_for_rigwire_reconnect(
    runtime: Any,
    preferred_port: str,
    timeout_s: float = 16.0,
    cancel_ev: threading.Event | None = None,
) -> bool:
    """Poll USB ports after flashing until Farad OS RigWire USB CDC comes online."""
    deadline = time.monotonic() + timeout_s
    while time.monotonic() < deadline:
        if cancel_ev and cancel_ev.is_set():
            return False
        if runtime.link.is_rigwire:
            return True
        ports = runtime.port_monitor.scan()
        candidates: list[tuple[str, DetectedPort | None]] = []
        for p in ports:
            if p.mode_hint == "rigwire" and p.is_quansheng:
                candidates.append((p.device, p))
        if preferred_port and all(c[0] != preferred_port for c in candidates):
            candidates.append((preferred_port, None))
        for dev, pinfo in candidates:
            try:
                runtime.link.connect(dev, port_info=pinfo)
                if runtime.link.is_rigwire:
                    return True
            except Exception:
                pass
        time.sleep(0.45)
    return runtime.link.is_rigwire


def _apply_first_settings(link: Any, plan: SetupPlan) -> None:
    """Patch `/pref/{display,audio,keys,system,apps}.cfg` cleanly without clobbering unrelated fields."""
    prof = model_profile(plan.model_id)
    display_updates: dict[str, Any] = {
        "backlight_mode": plan.backlight_mode,
        "ui_animations": plan.ui_animations,
    }
    if prof.has_rgb_backlight:
        display_updates["backlight_color"] = plan.backlight_color
    domain_updates: dict[int, dict[str, Any]] = {
        0: display_updates,
        1: {  # audio
            "key_beep": plan.key_beep,
            "roger_beep": 1 if plan.roger_beep else 0,
            "boot_jingle": plan.boot_jingle,
        },
        2: {  # keys
            "nav_layout": plan.nav_layout,
        },
        3: {  # system
            "tz_quarter": plan.tz_quarter,
            **({"owner": plan.owner_callsign.strip()[:12]} if plan.owner_callsign.strip() else {}),
            **({"tag": plan.device_tag.strip()[:8]} if plan.device_tag.strip() else {}),
        },
        5: {  # apps
            "launcher_style": plan.launcher_style,
            "startup_app": plan.startup_app,
        },
    }
    for dom_idx, updates in domain_updates.items():
        if not updates:
            continue
        dom = CONFIG_DOMAINS[dom_idx]
        raw = bytearray(link.get_config_domain(dom_idx))
        for key, val in updates.items():
            fspec = next((f for f in dom.fields if f.key == key), None)
            if fspec is not None:
                write_field_to_bytes(raw, fspec, val)
        link.set_config_domain(dom_idx, bytes(raw))


def run_setup_pipeline(
    plan: SetupPlan,
    runtime: Any,
    *,
    on_stage: Callable[[str, str, str], None],  # (stage_id, status: "active"|"done"|"error", detail)
    on_progress: Callable[[float, str, str], None],  # (overall_frac, headline, speed_label)
    cancel_ev: threading.Event | None = None,
) -> dict[str, Any]:
    """Execute the full onboarding pipeline synchronously (call from a background worker thread)."""
    stages = build_stage_list(plan)
    total_stages = max(1, len(stages))
    stage_idx = 0
    t_start = time.monotonic()
    summary: dict[str, Any] = {
        "goal": plan.goal,
        "backup_dir": "",
        "flashed": False,
        "rtc_synced": False,
        "settings_applied": False,
        "language_installed": "",
        "channels_imported": 0,
        "apps_installed": [],
        "apps_failed": [],
        "elapsed_s": 0.0,
    }

    def _check_cancel() -> None:
        if cancel_ev and cancel_ev.is_set():
            raise InterruptedError("Setup cancelled")

    def _emit_overall(sub_frac: float, headline: str, speed: str = "") -> None:
        base = stage_idx / float(total_stages)
        span = 1.0 / float(total_stages)
        on_progress(min(1.0, max(0.0, base + span * min(1.0, max(0.0, sub_frac)))), headline, speed)

    # ── Stage 0: Safety Backup (Original Calibration + Optional Full Dump) ─
    if plan.backup_calib and not plan.backup_completed:
        _check_cancel()
        on_stage("backup", "active", "Reading original radio calibration…")
        _emit_overall(0.05, "Backing up factory calibration…", "")
        try:
            bak_res: BackupResult | None = None
            target_port = plan.port or runtime.link.port or ""
            if runtime.link.is_rigwire:
                bak_res = backup_farad_calib_and_snapshot(
                    runtime.link,
                    full_snapshot=plan.backup_full,
                    progress_cb=lambda f, m: _emit_overall(f, m, ""),
                )
            elif target_port and runtime.link.link_mode != "stock_bl":
                if "k10" in plan.model_id.lower():
                    bak_res = backup_k10pro_stock_calib(
                        target_port,
                        full_flash=plan.backup_full,
                        progress_cb=lambda f, m: _emit_overall(f, m, ""),
                    )
                else:
                    bak_res = backup_k1_k5_stock_eeprom(
                        target_port,
                        full_eeprom=plan.backup_full,
                        progress_cb=lambda f, m: _emit_overall(f, m, ""),
                    )
            if bak_res is not None:
                save_backup_bundle(bak_res, Path(plan.backup_dir) if plan.backup_dir else DEFAULT_BACKUP_DIR)
                summary["backup_dir"] = str(bak_res.saved_dir or "")
                on_stage("backup", "done", f"Saved to {bak_res.saved_dir.name if bak_res.saved_dir else 'Backups'}")
            else:
                on_stage("backup", "done", "Skipped (bootloader mode)")
        except Exception as exc:
            on_stage("backup", "error", f"Skipped ({exc})")
        stage_idx += 1

    # ── Stage 1: Flash Farad OS or Restore Factory Firmware ────────────────
    if (plan.goal == GOAL_RESTORE_FACTORY or not plan.skip_flash) and plan.firmware_path:
        _check_cancel()
        is_restore = plan.goal == GOAL_RESTORE_FACTORY
        on_stage("flash", "active", "Preparing factory image…" if is_restore else "Preparing firmware image…")
        _emit_overall(0.02, "Preparing firmware image…", "")
        fw_info = inspect_firmware_file(plan.firmware_path)
        fw_bytes = fw_info["fw_bytes"]
        target_port = plan.port or runtime.link.port or ""

        # If currently on RigWire, automatically reboot into bootloader first
        if runtime.link.is_rigwire:
            _emit_overall(0.06, "Rebooting radio into bootloader…", "")
            runtime.link.reboot(REBOOT_BOOTLOADER)
            time.sleep(0.35)
            runtime.link.disconnect()
            bl_deadline = time.monotonic() + 8.0
            while time.monotonic() < bl_deadline:
                _check_cancel()
                ports = runtime.port_monitor.scan()
                bl_port = next((p.device for p in ports if p.mode_hint == "stock_bl" and p.is_quansheng), "")
                if bl_port:
                    target_port = bl_port
                    break
                if target_port and probe_bootloader_beacon(target_port, duration_s=0.35) is not None:
                    break
                time.sleep(0.25)
        elif runtime.link.connected:
            runtime.link.disconnect()

        if not target_port:
            raise RuntimeError("No serial port available for flashing")

        runtime.flashing_active = True
        try:
            def _flash_prog(frac: float, msg: str) -> None:
                speed = ""
                if "KB/s" in msg:
                    parts = msg.split("·")
                    speed = parts[-1].strip() if len(parts) > 1 else ""
                _emit_overall(0.10 + (0.88 if is_restore else 0.72) * frac, msg, speed)

            res = flash_via_stock_bootloader(target_port, fw_bytes, progress_cb=_flash_prog)
            summary["flashed"] = True
            summary["flash_rate_kbs"] = res.get("rate_kbs", 0.0)
        finally:
            runtime.flashing_active = False

        if is_restore:
            on_stage("flash", "done", f"Factory firmware restored ({summary.get('flash_rate_kbs', 0.0):.1f} KB/s)")
            summary["elapsed_s"] = time.monotonic() - t_start
            on_progress(1.0, "Factory firmware restored!", f"{summary['elapsed_s']:.1f}s")
            return summary

        _emit_overall(0.86, "Waiting for Farad OS to boot…", "")
        if not _wait_for_rigwire_reconnect(runtime, target_port, timeout_s=16.0, cancel_ev=cancel_ev):
            raise RuntimeError("Firmware flashed, but radio did not reconnect on USB yet. Reconnect and re-run setup to finish apps.")

        # Sync embedded .xfw modules if present
        if fw_info.get("format") == "XFW" and int(fw_info.get("modules_count", 0)) > 0 and runtime.link.client is not None:
            try:
                _emit_overall(0.94, "Provisioning firmware companion modules…", "")
                with runtime.link.lock:
                    sync_xfw_modules_over_rigwire(runtime.link.client, plan.firmware_path)
            except Exception:
                pass

        on_stage("flash", "done", f"Installed ({summary.get('flash_rate_kbs', 0.0):.1f} KB/s)")
        stage_idx += 1

    # Ensure we have a live RigWire connection for post-flash stages
    if not runtime.link.is_rigwire and plan.port:
        runtime.link.connect(plan.port)
    if not runtime.link.is_rigwire:
        raise RuntimeError("Connect a radio running Farad OS to apply settings and install apps.")

    # ── Stage 2: Sync RTC Clock ────────────────────────────────────────────
    if plan.sync_rtc:
        _check_cancel()
        on_stage("rtc", "active", "Synchronizing clock…")
        _emit_overall(0.3, "Synchronizing radio RTC clock…", "")
        try:
            runtime.link.sync_clock()
            summary["rtc_synced"] = True
            on_stage("rtc", "done", "Synced to computer time")
        except Exception as exc:
            on_stage("rtc", "error", f"Skipped ({exc})")
        stage_idx += 1

    # ── Stage 3: Apply First Settings ──────────────────────────────────────
    _check_cancel()
    on_stage("settings", "active", "Writing preferences…")
    _emit_overall(0.4, "Applying shell, display & audio settings…", "")
    _apply_first_settings(runtime.link, plan)
    summary["settings_applied"] = True
    on_stage("settings", "done", "Preferences saved")
    stage_idx += 1

    # ── Stage 4: Language Pack & Companion Font ────────────────────────────
    if plan.lang_code and plan.lang_code != "en":
        _check_cancel()
        on_stage("language", "active", f"Preparing {plan.lang_code.upper()}…")
        catalogs = {c["code"]: c for c in discover_local_lang_catalogs()}
        cat = catalogs.get(plan.lang_code)
        if cat is None:
            on_stage("language", "error", f"Language '{plan.lang_code}' not found")
        else:
            with tempfile.TemporaryDirectory(prefix="farad-setup-lang-") as tmp:
                out_lng = Path(tmp) / f"{plan.lang_code}.lng"
                _emit_overall(0.15, f"Compiling {cat['name']} language pack…", "")
                compile_toml_to_lng(cat["path"], out_lng, no_bpe=True)
                lng_bytes = out_lng.read_bytes()

                # Install companion bitmap fonts first
                local_fonts = {f["name"]: f for f in discover_local_fonts()}
                for fname in cat.get("fonts", ()):
                    finfo = local_fonts.get(fname)
                    if finfo is not None:
                        fdata = finfo["path"].read_bytes()
                        t0 = time.monotonic()
                        runtime.link.push_curated(
                            f"{REMOTE_FONT_DIR}/{fname}",
                            fdata,
                            title="Setup Font",
                            notify_progress=True,
                        )
                        dt = max(0.01, time.monotonic() - t0)
                        _emit_overall(0.45, f"Installed font {fname}", f"{len(fdata) / 1024.0 / dt:.1f} KB/s")

                t0 = time.monotonic()
                remote_lng = f"{REMOTE_LANG_DIR}/{plan.lang_code}.lng"
                runtime.link.push_curated(
                    remote_lng,
                    lng_bytes,
                    title=f"Lang {plan.lang_code.upper()}",
                    notify_progress=True,
                )
                dt = max(0.01, time.monotonic() - t0)
                spd = f"{len(lng_bytes) / 1024.0 / dt:.1f} KB/s"
                _emit_overall(0.85, f"Activating {cat['name']}…", spd)

                # Activate in /pref/system.cfg
                sys_raw = bytearray(runtime.link.get_config_domain(SYS_DOMAIN_IDX))
                if len(sys_raw) >= SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH:
                    sys_raw[SYS_OFF_LANG_ACTIVE] = 1
                    path_b = remote_lng.encode("ascii")[: SYS_LEN_LANG_PATH - 1]
                    sys_raw[SYS_OFF_LANG_PATH : SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH] = (
                        path_b + bytes(SYS_LEN_LANG_PATH - len(path_b))
                    )
                    runtime.link.set_config_domain(SYS_DOMAIN_IDX, bytes(sys_raw))
                summary["language_installed"] = cat["name"]
                on_stage("language", "done", f"{cat['name']} active ({spd})")
        stage_idx += 1

    # ── Stage 4b: Import CHIRP CSV Channels ───────────────────────────────
    if plan.chirp_csv_path:
        _check_cancel()
        on_stage("channels", "active", "Converting CHIRP CSV…")
        _emit_overall(0.25, "Converting CHIRP channel list…", "")
        try:
            csv_text = Path(plan.chirp_csv_path).read_text(encoding="utf-8", errors="replace")
            ch_bytes, count, _warnings = import_chirp_csv(csv_text)
            t0 = time.monotonic()
            runtime.link.push_curated(
                "/user/channels.ch",
                ch_bytes,
                title="Channels",
                notify_progress=True,
            )
            dt = max(0.01, time.monotonic() - t0)
            spd = f"{len(ch_bytes) / 1024.0 / dt:.1f} KB/s"
            summary["channels_imported"] = count
            on_stage("channels", "done", f"{count} channels imported ({spd})")
        except Exception as exc:
            on_stage("channels", "error", f"Skipped ({exc})")
        stage_idx += 1

    # ── Stage 5: Install Selected Applications ─────────────────────────────
    if plan.selected_packages:
        _check_cancel()
        ws_pkgs = {p["filename"]: p for p in discover_workspace_packages(REPO_ROOT)}
        total_apps = len(plan.selected_packages)
        on_stage("apps", "active", f"Installing 0/{total_apps}…")
        for i, fname in enumerate(plan.selected_packages):
            _check_cancel()
            info = ws_pkgs.get(fname)
            if not info or not info.get("built_exists") or not info.get("built_path"):
                summary["apps_failed"].append(fname)
                continue
            bpath = Path(info["built_path"])
            data = bpath.read_bytes()
            t0 = time.monotonic()
            _emit_overall(i / float(total_apps), f"Installing {info.get('name', fname)} ({i + 1}/{total_apps})…", "")
            try:
                runtime.link.sideload(
                    data,
                    fname,
                    notify_progress=True,
                    progress_cb=lambda cur, tot, _i=i, _t0=t0, _nm=info.get("name", fname): _emit_overall(
                        (_i + (cur / float(max(1, tot)))) / float(total_apps),
                        f"Installing {_nm} ({_i + 1}/{total_apps})…",
                        f"{(cur / 1024.0) / max(0.05, time.monotonic() - _t0):.1f} KB/s",
                    ),
                )
                dt = max(0.01, time.monotonic() - t0)
                spd = f"{len(data) / 1024.0 / dt:.1f} KB/s"
                summary["apps_installed"].append(fname)
                on_stage("apps", "active", f"Installed {len(summary['apps_installed'])}/{total_apps} · {spd}")
            except Exception:
                summary["apps_failed"].append(fname)
        done_n = len(summary["apps_installed"])
        on_stage("apps", "done", f"{done_n} of {total_apps} installed")
        stage_idx += 1

    summary["elapsed_s"] = time.monotonic() - t_start
    on_progress(1.0, "Setup complete!", f"{summary['elapsed_s']:.1f}s")
    return summary
