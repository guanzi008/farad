"""DockLink: decoupled, hardened RigWire session, bootloader detection & WebDAV."""

from __future__ import annotations

import json
import queue
import socket
import struct
import subprocess
import threading
import time
from typing import Any

import kernfs_mount
import rigwire

from ..core.events import EventBus
from ..core.security import SecurityController
from ..render.handset.catalog import MODELS, radio_model
from .usb import DetectedPort, detect_hardware_model, discover_emulators, probe_bootloader_beacon
from .wire_console import run_emu_command as _wire_run_emu, run_wire_command as _wire_run_cmd

REBOOT_FIRMWARE, REBOOT_BOOTLOADER, REBOOT_RECOVERY = 0, 1, 2

REBOOT_MODES: dict[int, tuple[str, tuple[str, ...]]] = {
    REBOOT_FIRMWARE: ("Restarting firmware", ("firmware", "fw", "normal", "0")),
    REBOOT_BOOTLOADER: ("Restarting into the bootloader", ("bootloader", "bl", "dfu", "1")),
    REBOOT_RECOVERY: ("Restarting into safe recovery", ("recovery", "safe", "2")),
}


def resolve_firmware_name(hello: dict[str, Any] | None = None, telemetry: dict[str, Any] | None = None) -> str:
    """Resolve the connected radio's advertised firmware/OS name, defaulting to 'RigWire'."""
    for src in (telemetry or {}, hello or {}):
        for key in ("firmware_name", "os_name", "edition", "firmware"):
            val = str(src.get(key) or "").strip()
            if val:
                return val
    return "RigWire"


class DockLink:
    """Pipelined low-latency RigWire & Bootloader/DFU link publishing typed events to EventBus."""

    def __init__(self, events: EventBus, security: SecurityController) -> None:
        self.events = events
        self.security = security
        self.lock = threading.RLock()
        self.client: rigwire.RigWireClient | None = None
        self.fs_backend: kernfs_mount.FsBackend | None = None
        self.port: str | None = None
        self.baud: int = 115200
        self.link_mode: str = "disconnected"  # "disconnected" | "rigwire" | "stock_bl"
        self.firmware_name: str = "RigWire"
        self.bootloader_info: dict[str, str] = {}
        self.volume_name: str = "Quansheng UV-K1"
        self.detected_model: str = "k1"
        self.hello_info: dict[str, Any] = {}
        self.last_telemetry: dict[str, Any] = {}
        self.connected_at: float = 0.0
        self.radio_state: dict[str, Any] = {}
        self.torch_on: bool = False
        self.keypad_locked: bool = False
        self.headless: bool = False
        self.status_led: str = "off"
        self.bk4829_gpio: int = 0
        self.last_fb: bytes = bytes(1024)
        self.fps: float = 0.0
        self.rtt_ms: float = 0.0
        self.error_count: int = 0
        self.connected: bool = False
        self._cmd_q: queue.Queue[tuple[str, Any]] = queue.Queue()
        self._wake_ev = threading.Event()
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None
        self.dav_server: kernfs_mount.KernWebDAVServer | None = None
        self.dav_port: int = 8765
        self.dav_open_target: str | None = None
        self.dav_unmount_cmd: list[str] | None = None
        self.emu_ctl_port: int | None = None
        self.emu_status: dict[str, Any] = {}
        self.emu_halted: bool = False
        self.emu_backlight_on: bool = True
        self.emu_lcd_source: str = "silicon"  # "silicon" (direct ST7565) | "rigwire" (OP_SCREEN_CAPTURE)
        self.flashing_active: bool = False
        self._transfer_active: bool = False
        self.powered: bool = True
        self.volume_pct: int = 35

    @property
    def policy(self) -> kernfs_mount.SafetyPolicy:
        return self.security.policy

    @property
    def is_rigwire(self) -> bool:
        return self.connected and self.link_mode == "rigwire"

    @property
    def has_torch(self) -> bool:
        return radio_model(self.detected_model).has_torch

    @property
    def is_emulated(self) -> bool:
        return bool(
            self.connected
            and self.port
            and self.port.startswith(("tcp://", "socket://"))
        )

    @property
    def transport_kind(self) -> str:
        if not self.connected:
            return "disconnected"
        if self.link_mode == "stock_bl":
            return "bootloader"
        if self.is_emulated:
            return "emulator"
        return "usb"

    def _emit_log(self, line: str) -> None:
        self.events.emit("log.line", {"line": f"[{time.strftime('%H:%M:%S')}] {line}"}, source="link")

    def _resolve_emu_ctl_port(self, port: str) -> int | None:
        if not port.startswith(("tcp://", "socket://")):
            return None
        norm_url = port.replace("socket://", "tcp://", 1)
        candidates: list[int] = []
        try:
            for emu in discover_emulators(probe_default_tcp=False):
                if emu.wire_url == norm_url and emu.ctl_port:
                    candidates.append(int(emu.ctl_port))
        except Exception:
            pass
        hp = norm_url.removeprefix("tcp://")
        if ":" in hp:
            try:
                ser_port = int(hp.rsplit(":", 1)[-1])
                for cand in (ser_port - 1, ser_port + 1):
                    if 1 <= cand <= 65535 and cand not in candidates:
                        candidates.append(cand)
            except ValueError:
                pass
        for cand in candidates:
            res = self._emu_ctl_call(cand, "status", timeout=0.18)
            if isinstance(res, dict) and res.get("ok"):
                return cand
        return None

    @staticmethod
    def _emu_ctl_call(ctl_port: int, cmd: str, *, timeout: float = 0.35, **params: Any) -> dict[str, Any] | None:
        payload = json.dumps({"cmd": cmd, **params}, separators=(",", ":")).encode("utf-8") + b"\n"
        try:
            with socket.create_connection(("127.0.0.1", ctl_port), timeout=timeout) as sock:
                sock.settimeout(timeout)
                sock.sendall(payload)
                buf = b""
                while b"\n" not in buf and len(buf) < 65536:
                    chunk = sock.recv(4096)
                    if not chunk:
                        break
                    buf += chunk
            line = buf.split(b"\n", 1)[0].decode("utf-8", errors="replace").strip()
            if not line:
                return None
            return json.loads(line)
        except Exception:
            return None

    def emu_ctl(self, cmd: str, *, timeout: float = 0.35, **params: Any) -> dict[str, Any] | None:
        """Send a hardware control JSON-RPC command to the bound `farad-emu` instance."""
        if not self.emu_ctl_port:
            return None
        res = self._emu_ctl_call(self.emu_ctl_port, cmd, timeout=timeout, **params)
        if isinstance(res, dict) and res.get("ok"):
            if cmd in ("halt", "pause", "step"):
                self.emu_halted = True
                fb = self._emu_ctl_call(self.emu_ctl_port, "framebuffer", timeout=0.18)
                if isinstance(fb, dict) and fb.get("ok") and len(str(fb.get("hex", ""))) == 2048:
                    self.last_fb = bytes.fromhex(fb["hex"])
                    self.events.emit("link.frame", {}, source="link")
            elif cmd in ("resume", "continue", "reset", "set_boot_mode", "load_firmware"):
                self.emu_halted = False
            elif "halted" in res:
                self.emu_halted = bool(res["halted"])
        return res

    def _stop_rigwire_transport_keep_emu(self) -> None:
        """Stop the RigWire polling thread and close the TCP serial socket while keeping `emu_ctl_port` live."""
        self._stop.set()
        if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
            self._thread.join(timeout=1.0)
        self._thread = None
        with self.lock:
            if self.client is not None:
                try:
                    self.client.close()
                except Exception:
                    pass
                self.client = None
            self.fs_backend = None
        self.emu_halted = False

    def _stream_emu_boot_and_reconnect(
        self,
        ctl_port: int,
        target_port: str,
        target_baud: int,
        *,
        restore_turbo: bool = True,
        max_boot_s: float = 1.65,
        target_mode: str = "firmware",
    ) -> None:
        """
        Stream live ST7565 boot-splash frames (~30 FPS) and BK4829 boot-jingle tones from
        `farad-emu` at authentic real-time speed while firmware runs `run_boot_splash()`,
        keeping the Handset Stage live (`link_mode = "booting"`), then reconnect RigWire cleanly
        (or stay in live silicon `"recovery"` mode if the radio is in Safe Recovery / panic).
        """
        t_start = time.monotonic()
        last_hex = ""
        last_tone = 0
        last_probe = 0.0
        self.emu_backlight_on = False
        self.last_fb = bytes(1024)
        self.events.emit("link.frame", {}, source="link")
        connected_early = False
        try:
            while (time.monotonic() - t_start) < max_boot_s and self.powered and self.connected:
                fb = self._emu_ctl_call(ctl_port, "framebuffer", timeout=0.18)
                st = self._emu_ctl_call(ctl_port, "status", timeout=0.18)
                if isinstance(fb, dict) and fb.get("ok"):
                    bl = bool(fb.get("backlight", False))
                    disp = bool(fb.get("display", False))
                    hx = str(fb.get("hex", ""))
                    changed = (bl != self.emu_backlight_on)
                    self.emu_backlight_on = bl
                    if disp and len(hx) == 2048 and hx != last_hex:
                        last_hex = hx
                        self.last_fb = bytes.fromhex(hx)
                        changed = True
                    if changed:
                        self.events.emit("link.frame", {}, source="link")
                if isinstance(st, dict) and st.get("ok"):
                    self._apply_emu_status(st)
                    tone = int(st.get("tone1_hz", 0))
                    pa = bool(st.get("audio_pa", False))
                    if pa and tone > 0 and tone != last_tone:
                        last_tone = tone
                        self.events.emit("link.audio_notes", {"notes": [(tone, 70)]}, source="link")
                    elif not pa or tone == 0:
                        last_tone = 0
                    if st.get("boot_mode") == "bootloader" and (time.monotonic() - t_start) > 0.25:
                        break
                # Probe RigWire non-intrusively once splash has had time to finish (~1.05s)
                now = time.monotonic()
                if target_mode != "recovery" and (now - t_start) >= 1.05 and (now - last_probe) >= 0.22:
                    last_probe = now
                    try:
                        cand = rigwire.RigWireClient(target_port, baudrate=target_baud, timeout=0.14)
                        try:
                            cand.hello()
                            cand.close()
                            connected_early = True
                            break
                        except Exception:
                            try:
                                cand.close()
                            except Exception:
                                pass
                    except Exception:
                        pass
                time.sleep(0.030)
        finally:
            self.emu_backlight_on = True
            if restore_turbo:
                self._emu_ctl_call(ctl_port, "set_turbo", turbo=True, timeout=0.25)

        if not self.powered or not self.connected:
            return
        if target_mode == "recovery":
            self._enter_emu_recovery_loop(ctl_port, target_port, target_baud)
            return
        for _ in range(6):
            try:
                self.connect(target_port, baud=target_baud)
                return
            except Exception:
                if connected_early:
                    time.sleep(0.08)
                else:
                    time.sleep(0.18)
        # Fallback: keep ST7565 silicon LCD & GPIO keypad live if firmware stayed in recovery/panic
        self._enter_emu_recovery_loop(ctl_port, target_port, target_baud)

    def _enter_emu_recovery_loop(self, ctl_port: int, target_port: str, target_baud: int) -> None:
        """Keep ST7565 silicon LCD and GPIO keypad live in Safe Recovery until RigWire returns or mode changes."""
        self.link_mode = "recovery"
        self.connected = True
        self.powered = True
        self.emu_ctl_port = ctl_port
        self._emit_log("Emulator in Safe Recovery · live ST7565 & GPIO keypad active")
        self.events.emit("link.telemetry", self.status_snapshot(), source="link")
        self.events.emit("link.frame", {}, source="link")
        last_hex = ""
        last_probe = time.monotonic()
        while self.connected and self.powered and self.link_mode == "recovery" and self.emu_ctl_port == ctl_port:
            fb = self._emu_ctl_call(ctl_port, "framebuffer", timeout=0.20)
            st = self._emu_ctl_call(ctl_port, "status", timeout=0.20)
            if isinstance(fb, dict) and fb.get("ok"):
                bl = bool(fb.get("backlight", True))
                disp = bool(fb.get("display", False))
                hx = str(fb.get("hex", ""))
                changed = bl != self.emu_backlight_on
                self.emu_backlight_on = bl
                if disp and len(hx) == 2048 and hx != last_hex:
                    last_hex = hx
                    self.last_fb = bytes.fromhex(hx)
                    changed = True
                if changed:
                    self.events.emit("link.frame", {}, source="link")
            if isinstance(st, dict) and st.get("ok"):
                self._apply_emu_status(st)
                if st.get("boot_mode") == "bootloader":
                    try:
                        self.connect(target_port, baud=target_baud)
                    except Exception:
                        pass
                    return
            now = time.monotonic()
            if (now - last_probe) >= 1.25:
                last_probe = now
                try:
                    cand = rigwire.RigWireClient(target_port, baudrate=target_baud, timeout=0.14)
                    try:
                        cand.hello()
                        cand.close()
                        self.connect(target_port, baud=target_baud)
                        return
                    except Exception:
                        try:
                            cand.close()
                        except Exception:
                            pass
                except Exception:
                    pass
            time.sleep(0.05)

    def emu_cold_boot(self) -> dict[str, Any] | None:
        """Cold-boot a connected `farad-emu` at real-time speed while streaming the boot splash & jingle live."""
        if not self.emu_ctl_port or not self.port:
            return None
        ctl_port = self.emu_ctl_port
        target_port = self.port
        target_baud = self.baud
        was_turbo = bool(self.emu_status.get("turbo", True))
        self._stop_rigwire_transport_keep_emu()
        self.powered = True
        self.connected = True
        self.emu_ctl_port = ctl_port
        self.link_mode = "booting"
        # Drop to real-time 1x pacing before reset so the boot splash animates authentically
        self._emu_ctl_call(ctl_port, "set_turbo", turbo=False, timeout=0.25)
        res = self._emu_ctl_call(ctl_port, "reset", warm=False, timeout=0.6)
        if not (isinstance(res, dict) and res.get("ok")):
            if was_turbo:
                self._emu_ctl_call(ctl_port, "set_turbo", turbo=True, timeout=0.25)
            return res
        self._emit_log("Cold-booting emulator (streaming live boot splash & jingle)…")
        self.events.emit("link.telemetry", self.status_snapshot(), source="link")
        threading.Thread(
            target=self._stream_emu_boot_and_reconnect,
            args=(ctl_port, target_port, target_baud),
            kwargs={"restore_turbo": was_turbo},
            daemon=True,
            name="farad-dock-emu-coldboot",
        ).start()
        return res

    def _ensure_emu_recovery_modules(self) -> None:
        """If connected to farad-emu over RigWire, ensure `/apps/recovery.mod` & `/apps/dfu.mod` exist on flash."""
        if not (self.connected and self.link_mode == "rigwire" and self.fs_backend is not None):
            return
        from .. import REPO_ROOT
        be = self.fs_backend
        for dest, rel in (
            ("/apps/recovery.mod", "packages/sys/recovery/recovery.mod"),
            ("/apps/dfu.mod", "packages/sys/dfu/dfu.mod"),
            ("/apps/multiboot.mod", "packages/sys/multiboot/multiboot.mod"),
            ("/apps/calib.mod", "packages/sys/calib/calib.mod"),
        ):
            src = REPO_ROOT / rel
            if not src.is_file():
                continue
            try:
                st = be.stat(dest)
                if not (st and st.get("exists") and int(st.get("size", 0)) > 0):
                    be.write_bytes(dest, src.read_bytes())
                    self._emit_log(f"Provisioned {dest} ({src.stat().st_size:,} B) for emulator recovery")
            except Exception:
                pass

    def emu_switch_boot_mode(self, mode: str) -> dict[str, Any] | None:
        """Switch a connected `farad-emu` instance to `firmware`, `bootloader`, or `recovery` and reconnect."""
        if not self.emu_ctl_port or not self.port:
            return None
        if mode == "recovery":
            self._ensure_emu_recovery_modules()
        ctl_port = self.emu_ctl_port
        target_port = self.port
        target_baud = self.baud
        was_turbo = bool(self.emu_status.get("turbo", True))
        self._stop_rigwire_transport_keep_emu()
        self.powered = True
        self.connected = True
        self.emu_ctl_port = ctl_port
        self.link_mode = "booting"
        if mode != "bootloader":
            self._emu_ctl_call(ctl_port, "set_turbo", turbo=False, timeout=0.25)
        res = self._emu_ctl_call(ctl_port, "set_boot_mode", mode=mode, timeout=0.6)
        if not (isinstance(res, dict) and res.get("ok")):
            if was_turbo:
                self._emu_ctl_call(ctl_port, "set_turbo", turbo=True, timeout=0.25)
            return res
        self._emit_log(f"Emulator switched to {res.get('boot_mode', mode)} · streaming boot…")
        self.events.emit("link.telemetry", self.status_snapshot(), source="link")
        threading.Thread(
            target=self._stream_emu_boot_and_reconnect,
            args=(ctl_port, target_port, target_baud),
            kwargs={
                "restore_turbo": was_turbo,
                "max_boot_s": 0.35 if mode == "bootloader" else (1.75 if mode == "recovery" else 1.65),
                "target_mode": mode,
            },
            daemon=True,
            name="farad-dock-emu-boot",
        ).start()
        return res

    def emu_hot_load_firmware(self, path: str) -> dict[str, Any] | None:
        """Hot-load an ELF/BIN/packed BIN directly into `farad-emu` flash and cold-boot into firmware."""
        if not self.emu_ctl_port or not self.port:
            return None
        ctl_port = self.emu_ctl_port
        target_port = self.port
        target_baud = self.baud
        was_turbo = bool(self.emu_status.get("turbo", True))
        self._stop_rigwire_transport_keep_emu()
        self.powered = True
        self.connected = True
        self.emu_ctl_port = ctl_port
        self.link_mode = "booting"
        self._emu_ctl_call(ctl_port, "set_turbo", turbo=False, timeout=0.25)
        res = self._emu_ctl_call(ctl_port, "load_firmware", path=path, timeout=1.5)
        if not (isinstance(res, dict) and res.get("ok")):
            if was_turbo:
                self._emu_ctl_call(ctl_port, "set_turbo", turbo=True, timeout=0.25)
            return res
        self._emit_log(f"Hot-loaded firmware ({res.get('size', 0):,} B) into emulator · streaming boot…")
        self.events.emit("link.telemetry", self.status_snapshot(), source="link")
        threading.Thread(
            target=self._stream_emu_boot_and_reconnect,
            args=(ctl_port, target_port, target_baud),
            kwargs={"restore_turbo": was_turbo},
            daemon=True,
            name="farad-dock-emu-load",
        ).start()
        return res

    def _apply_emu_status(self, st: dict[str, Any]) -> bool:
        """Merge live silicon pin & telemetry status from `farad-emu`. Returns True if visual state changed."""
        self.emu_status = st
        changed = False
        torch = bool(st.get("flashlight", self.torch_on))
        if torch != self.torch_on:
            self.torch_on = torch
            changed = True
        led = str(st.get("led", self.status_led))
        if led in ("off", "tx", "rx", "orange") and led != self.status_led:
            self.status_led = led
            changed = True
        if "battery_mv" in st:
            self.last_telemetry["battery_mv"] = int(st["battery_mv"])
        if "mcu_temp_deci_c" in st:
            self.last_telemetry["mcu_temp_deci_c"] = int(st["mcu_temp_deci_c"])
        if "sysclk_hz" in st:
            self.last_telemetry["sysclk_hz"] = int(st["sysclk_hz"])
        if "boot_mode" in st:
            self.last_telemetry["boot_mode"] = str(st["boot_mode"])
        if "powered" in st:
            self.powered = bool(st["powered"])
        if "halted" in st:
            self.emu_halted = bool(st["halted"])
        if "volume_pct" in st:
            self.volume_pct = int(st["volume_pct"])
        if "is_k10pro" in st or "target" in st:
            emu_model = detect_hardware_model("", emu_status=st)
            if emu_model != self.detected_model:
                self.detected_model = emu_model
                changed = True
        for k in ("stack_peak_used", "hardfault_count", "flash_erases", "flash_program_bytes", "tx_active", "mips"):
            if k in st:
                self.last_telemetry[k] = st[k]
        return changed

    def status_snapshot(self) -> dict[str, Any]:
        return {
            "connected": self.connected,
            "link_mode": self.link_mode,
            "transport_kind": self.transport_kind,
            "is_emulated": self.is_emulated,
            "emu_ctl_port": self.emu_ctl_port,
            "powered": self.powered,
            "volume_pct": self.volume_pct,
            "firmware_name": self.firmware_name,
            "port": self.port,
            "volume_name": self.volume_name,
            "detected_model": self.detected_model,
            "fps": round(self.fps, 1),
            "rtt_ms": round(self.rtt_ms, 2),
            "error_count": self.error_count,
            "torch_on": self.torch_on and self.has_torch,
            "has_torch": self.has_torch,
            "keypad_locked": self.keypad_locked,
            "headless": self.headless,
            "status_led": self.status_led,
            "dav_mounted": self.dav_server is not None,
            "dav_url": f"http://127.0.0.1:{self.dav_port}/" if self.dav_server else None,
            "bootloader": dict(self.bootloader_info),
            "telemetry": dict(self.last_telemetry),
            "emu_status": dict(self.emu_status),
            "radio": dict(self.radio_state),
            "security": self.security.snapshot(),
        }

    def connect(
        self,
        port: str,
        baud: int = 115200,
        model_override: str | None = None,
        port_info: DetectedPort | None = None,
    ) -> None:
        self.disconnect(emit_event=False)
        self.baud = baud
        self.security.disarm_tx("connect")

        self.emu_ctl_port = self._resolve_emu_ctl_port(port)
        if self.emu_ctl_port:
            st = self.emu_ctl("status", timeout=0.35)
            if isinstance(st, dict) and st.get("ok"):
                self.emu_status = st
                if not st.get("powered", True):
                    self.emu_ctl("set_power_knob", powered=True, volume_pct=35, timeout=0.35)
                    time.sleep(0.12)
                if st.get("halted", False):
                    self.emu_ctl("resume", timeout=0.35)
                    time.sleep(0.05)

        with self.lock:
            last_err: Exception | None = None
            cli: rigwire.RigWireClient | None = None
            hello: dict[str, Any] = {}
            telem: dict[str, Any] = {}
            for attempt in range(2):
                cand = rigwire.RigWireClient(port, baudrate=baud, timeout=0.75)
                try:
                    hello = cand.hello()
                    try:
                        telem = cand.get_system_telemetry()
                    except Exception:
                        telem = {}
                    cli = cand
                    break
                except Exception as exc:
                    last_err = exc
                    try:
                        cand.close()
                    except Exception:
                        pass
                    if attempt == 0:
                        time.sleep(0.08)

            if cli is None:
                bl = probe_bootloader_beacon(port, duration_s=0.85)
                if bl is not None:
                    self.port = port
                    self.link_mode = "stock_bl"
                    self.bootloader_info = bl
                    self.volume_name = (
                        f"UV-K10 Pro BL {bl['version']}"
                        if bl.get("protocol") == "k10-8.0x"
                        else f"Bootloader {bl['version']}"
                    )
                    self.detected_model = (
                        "k10-pro"
                        if bl.get("model") == "k10-pro"
                        else detect_hardware_model(
                            f"{port_info.pretty_name if port_info else ''} {bl.get('version', '')}",
                            port_info=port_info,
                            emu_status=self.emu_status if self.emu_ctl_port else None,
                        )
                    )
                    self.connected = True
                    self.last_fb = bytes(1024)
                    self.torch_on = True
                    if self.emu_ctl_port:
                        st = self.emu_ctl("status")
                        if isinstance(st, dict) and st.get("ok"):
                            self._apply_emu_status(st)
                    self.security.record("firmware", "connect_bootloader", "info", f"{port} ({bl['version']})")
                    self._emit_log(
                        f"Bootloader {bl['version']} beacon verified on {port}"
                        + (f" (emu ctl :{self.emu_ctl_port})" if self.emu_ctl_port else "")
                    )
                    if self.emu_ctl_port:
                        self._stop.clear()
                        self._thread = threading.Thread(
                            target=self._emu_bootloader_poll_loop, daemon=True, name="farad-dock-emu-bl"
                        )
                        self._thread.start()
                    self.events.emit("link.connected", self.status_snapshot(), source="link")
                    self.events.emit("link.frame", {}, source="link")
                    self.events.emit("link.telemetry", self.status_snapshot(), source="link")
                    return
                raise last_err or RuntimeError(f"No RigWire or Bootloader response on {port}")

            self.client = cli
            self.client.timeout = 0.45
            self.fs_backend = kernfs_mount.RigWireFsBackend(cli, cache_ttl=2.0, shared_lock=self.lock)
            self.port = port
            self.link_mode = "rigwire"
            self.firmware_name = resolve_firmware_name(hello, telem)
            self.hello_info = hello
            self.last_telemetry = telem
            self.torch_on = bool(telem.get("flashlight", False))
            self.keypad_locked = bool(telem.get("keypad_locked", False))
            self.headless = bool(telem.get("headless", False))
            if self.emu_ctl_port and self.emu_lcd_source == "silicon" and cli is not None:
                try:
                    self.headless = bool(cli.set_headless(0))
                except Exception:
                    pass
            led_map = {0: "off", 1: "tx", 2: "rx", 3: "orange"}
            self.status_led = led_map.get(int(telem.get("status_led_raw", 0)) & 0x03, "off")
            self.bk4829_gpio = int(telem.get("bk4829_gpio", 0))
            self.volume_name = kernfs_mount.resolve_volume_name(port, hello=hello, telemetry=telem)
            self.detected_model = detect_hardware_model(
                self.volume_name,
                hello=hello,
                port_info=port_info,
                emu_status=self.emu_status if self.emu_ctl_port else None,
            )
            self.connected = True
            self.connected_at = time.monotonic()
            self.error_count = 0
            self.rtt_ms = cli.last_rtt_ms

        self.security.record("system", "connect", "allow", f"{port} -> {self.volume_name}")
        self._emit_log(f"Connected {port} -> {self.volume_name} ({self.detected_model.upper()}, RTT {self.rtt_ms:.1f} ms)")
        self._stop.clear()
        self._thread = threading.Thread(target=self._poll_loop, daemon=True, name="farad-dock-poll")
        self._thread.start()
        self.events.emit("link.connected", self.status_snapshot(), source="link")

    def disconnect(self, *, reason: str = "Disconnected", emit_event: bool = True) -> None:
        self.stop_dav()
        self._stop.set()
        if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
            self._thread.join(timeout=1.5)
        self._thread = None
        with self.lock:
            if self.client is not None:
                try:
                    self.client.close()
                except Exception:
                    pass
                self.client = None
            self.fs_backend = None
        was = self.connected
        self.connected = False
        self.link_mode = "disconnected"
        self.firmware_name = "RigWire"
        self.bootloader_info = {}
        self.torch_on = False
        self.keypad_locked = False
        self.headless = False
        self.status_led = "off"
        self.bk4829_gpio = 0
        self.last_fb = bytes(1024)
        self.volume_name = "Quansheng UV-K1"
        self.hello_info = {}
        self.last_telemetry = {}
        self.emu_ctl_port = None
        self.emu_status = {}
        self.powered = True
        self.volume_pct = 35
        self.radio_state = {}
        self.fps = 0.0
        self.rtt_ms = 0.0
        self.security.disarm_tx("disconnect")
        if was:
            self._emit_log(reason)
            if emit_event:
                self.events.emit("link.disconnected", {"reason": reason}, source="link")

    # --- Power & Boot ---
    def reboot(self, mode: int) -> None:
        if mode not in REBOOT_MODES:
            raise ValueError(f"Unknown reboot mode {mode}")
        if mode == REBOOT_BOOTLOADER:
            self.security.check_bootloader_entry()
        if self.connected and self.emu_ctl_port:
            label = REBOOT_MODES[mode][0]
            self.security.record("system", "reboot", "allow", f"emu mode={mode}")
            mode_name = "bootloader" if mode == REBOOT_BOOTLOADER else ("recovery" if mode == REBOOT_RECOVERY else "firmware")
            self.emu_switch_boot_mode(mode_name)
            self._emit_log(f"{label} via emulator boot switcher ({mode_name})")
            return
        if not (self.connected and self.link_mode == "rigwire"):
            raise RuntimeError("Restart needs a connected RigWire radio")
        label = REBOOT_MODES[mode][0]
        self.security.record("system", "reboot", "allow", f"mode={mode}")
        self._stop.set()
        if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
            self._thread.join(timeout=1.5)
        with self.lock:
            if self.client is not None:
                try:
                    self.client.timeout = 0.3
                    self.client.handle_invoke(
                        rigwire.DOMAIN_SYSTEM, 0, rigwire.FACET_SYS_IDENTITY, rigwire.ACTION_SYS_REBOOT, bytes([mode])
                    )
                except Exception:
                    pass
        self._emit_log(f"{label} requested on {self.port}")
        self.disconnect(reason=label)

    # --- Key & RF Control ---
    def send_key(self, key_name: str, state_name: str) -> None:
        if self.link_mode in ("stock_bl", "powered_off", "recovery", "booting") and self.emu_ctl_port:
            if state_name == "release":
                self.emu_ctl("set_key", key=key_name, down=False)
            elif state_name == "hold":
                self.emu_ctl("set_key", key=key_name, down=True)
            else:
                self.emu_ctl("press_key", key=key_name, hold_ms=120)
            return
        if self.link_mode != "rigwire":
            return
        if key_name == "ptt" and state_name in ("press", "hold"):
            self.security.check_tx()
        # K10 Pro dedicated extra buttons: native keycodes on K10 Pro, graceful RigWire/chord fallback on K1/K5
        is_k10 = "k10" in (self.detected_model or "").lower()
        if not is_k10 and key_name in ("ab", "vm", "band"):
            if state_name == "press":
                if key_name == "ab":
                    self.toggle_vfo()
                else:
                    digit = "3" if key_name == "vm" else "1"
                    for kn_s in ("f", digit):
                        self._cmd_q.put(("key", (rigwire.KEY_CODES[kn_s], rigwire.KEY_STATES["press"])))
                        self._cmd_q.put(("key", (rigwire.KEY_CODES[kn_s], rigwire.KEY_STATES["release"])))
                    self._wake_ev.set()
            return
        self._cmd_q.put(("key", (rigwire.KEY_CODES[key_name], rigwire.KEY_STATES[state_name])))
        self._wake_ev.set()

    def send_encoder(self, delta: int) -> None:
        """Send rotary encoder detent delta (-127..127; -1 = up/prev, +1 = down/next)."""
        if self.link_mode != "rigwire":
            return
        d = max(-127, min(127, int(delta)))
        if d == 0:
            return
        self._cmd_q.put(("encoder", d))
        self._wake_ev.set()

    def send_text(self, text: str) -> None:
        """Send direct UTF-8 characters / control keys (BS, Enter, Esc) via FACET_INPUT_TEXT."""
        if self.link_mode != "rigwire" or not text:
            return
        self._cmd_q.put(("text", text))
        self._wake_ev.set()

    def set_frequency_hz(self, hz: int) -> None:
        hz = max(18_000_000, min(1_300_000_000, int(hz)))
        self.radio_state["rx_freq_hz"] = hz
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("freq", hz))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_modulation(self, name: str) -> None:
        code = rigwire.MOD_BY_NAME.get(name.upper())
        if code is None:
            raise ValueError(f"Unknown modulation '{name}'")
        self.radio_state["mod_name"] = rigwire.MOD_NAMES[code]
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("mod", code))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_squelch(self, level: int) -> None:
        level = max(0, min(9, int(level)))
        self.radio_state["squelch"] = level
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("sql", level))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_flashlight(self, enabled: bool) -> None:
        if not self.has_torch:
            self.torch_on = False
            return
        self.torch_on = bool(enabled)
        if self.connected and self.link_mode == "stock_bl" and self.emu_ctl_port:
            self.emu_ctl("set_flashlight", on=self.torch_on)
            self._emit_log(f"Bootloader flashlight {'ON' if self.torch_on else 'OFF'} (PC13)")
            self.events.emit("link.frame", {}, source="link")
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")
            return
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("torch", 1 if self.torch_on else 0))
            self._wake_ev.set()
            self.events.emit("link.frame", {}, source="link")
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_power_knob(self, powered: bool, volume_pct: int) -> None:
        """
        Sync physical top power/volume potentiometer state (`powered` detent switch + `volume_pct` 0..100).
        On `farad-emu`, clicking OFF cuts power while preserving `emu_ctl_port` so clicking back ON
        performs a true cold boot (honoring held physical keys like PTT for Stock Bootloader DFU)
        and reconnects automatically.
        """
        was_powered = self.powered
        self.powered = bool(powered)
        self.volume_pct = max(0, min(100, int(volume_pct))) if self.powered else 0

        if not self.emu_ctl_port:
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")
            return

        res = self.emu_ctl("set_power_knob", powered=self.powered, volume_pct=self.volume_pct)
        if not self.powered and was_powered:
            # Power OFF: stop RigWire polling cleanly, keep `emu_ctl_port` live for power-on!
            self._stop.set()
            if self._thread and self._thread.is_alive() and self._thread is not threading.current_thread():
                self._thread.join(timeout=1.0)
            self._thread = None
            with self.lock:
                if self.client is not None:
                    try:
                        self.client.close()
                    except Exception:
                        pass
                    self.client = None
                self.fs_backend = None
            self.link_mode = "powered_off"
            self.torch_on = False
            self.status_led = "off"
            self.last_fb = bytes(1024)
            self._emit_log("Emulator powered OFF (power knob detent)")
            self.events.emit("link.frame", {}, source="link")
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")
        elif self.powered and not was_powered and self.port:
            boot_mode = (res or {}).get("boot_mode", "firmware")
            self._emit_log(f"Emulator powered ON (vol {self.volume_pct}%, {boot_mode})")
            ctl_port = self.emu_ctl_port
            target_port = self.port
            target_baud = self.baud
            was_turbo = bool(self.emu_status.get("turbo", True))
            self.link_mode = "booting"
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")
            if boot_mode != "bootloader":
                self._emu_ctl_call(ctl_port, "set_turbo", turbo=False, timeout=0.25)
            threading.Thread(
                target=self._stream_emu_boot_and_reconnect,
                args=(ctl_port, target_port, target_baud),
                kwargs={"restore_turbo": was_turbo, "max_boot_s": 0.35 if boot_mode == "bootloader" else 1.65},
                daemon=True,
                name="farad-dock-poweron",
            ).start()
        else:
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_keypad_lock(self, locked: bool) -> None:
        self.keypad_locked = bool(locked)
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("lock", self.keypad_locked))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_headless(self, enabled: bool) -> None:
        self.headless = bool(enabled)
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("headless", 1 if self.headless else 0))
            self._wake_ev.set()
            self.events.emit("link.frame", {}, source="link")
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def toggle_vfo(self) -> None:
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("vfo", None))
            self._wake_ev.set()

    def set_vfo(self, vfo_idx: int) -> None:
        idx = 0 if int(vfo_idx) == 0 else 1
        self.radio_state["active_vfo"] = idx
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("vfo_idx", idx))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_fine_offset_dhz(self, offset_dhz: int) -> None:
        val = max(-5000, min(5000, int(offset_dhz)))
        self.radio_state["fine_offset_dhz"] = val
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("fine_offset", val))
            self._wake_ev.set()
            self.events.emit("link.telemetry", self.status_snapshot(), source="link")

    def set_ptt(self, active: bool) -> None:
        on = bool(active)
        if on:
            self.security.check_tx_allowed()
            self.security.note_tx_activity()
        if self.connected and self.link_mode == "rigwire":
            self._cmd_q.put(("ptt", on))
            self._wake_ev.set()

    def sync_clock(self) -> dict[str, Any]:
        """Synchronize the radio RTC clock to host UTC time over RigWire."""
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            raise RuntimeError("Connect a RigWire radio first")
        with self.lock:
            cli = self.client
            if cli is None:
                raise RuntimeError("Radio link closed")
            res = cli.sync_clock(rounds=3)
            self._emit_log("Synchronized radio RTC clock")
            return res if isinstance(res, dict) else {"ok": True}

    def get_config_domain(self, domain_idx: int) -> bytes:
        """Read raw `/pref/*.cfg` domain struct bytes (0..5) via `DOMAIN_CONFIG`."""
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            raise RuntimeError("Connect a RigWire radio first")
        if not (0 <= int(domain_idx) <= 5):
            raise ValueError(f"Invalid config domain {domain_idx}")
        with self.lock:
            cli = self.client
            if cli is None:
                raise RuntimeError("Radio link closed")
            return bytes(cli.handle_get(rigwire.DOMAIN_CONFIG, int(domain_idx), 0))

    def set_config_domain(self, domain_idx: int, raw: bytes) -> None:
        """Write raw `/pref/*.cfg` domain struct bytes (0..5) via `DOMAIN_CONFIG`."""
        if self.policy.read_only:
            raise PermissionError("Safe Mode / Read-Only blocks modifying radio settings")
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            raise RuntimeError("Connect a RigWire radio first")
        if not (0 <= int(domain_idx) <= 5):
            raise ValueError(f"Invalid config domain {domain_idx}")
        with self.lock:
            cli = self.client
            if cli is None:
                raise RuntimeError("Radio link closed")
            cli.handle_set(rigwire.DOMAIN_CONFIG, int(domain_idx), 0, bytes(raw))
            self._emit_log(f"Updated radio config domain {domain_idx}")

    def push_curated(
        self,
        remote_path: str,
        data: bytes,
        *,
        kind: str = "app_install",
        label: str | None = None,
        on_progress: Any = None,
    ) -> dict[str, Any]:
        """
        Stream a curated package or media asset to KernFS with live minimalist progress toasts
        pushed to the radio's `notifyd.dmn` (0 B resident firmware Flash) and Dock progress callback.

        Curated kinds: ``app_install``, ``app_update``, ``lang``, ``font``, ``splash``, ``roger``, ``jingle``.
        Ordinary raw file uploads (`FilesView`) bypass this helper to avoid notification noise.
        """
        if self.policy.read_only:
            raise PermissionError("Safe Mode / Read-Only blocks writing to the radio")
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            raise RuntimeError("Connect a RigWire radio first")

        meta = {
            "app_install": ("Install App", 84),  # abi::icon::DOWNLOAD
            "app_update": ("Update App", 85),    # abi::icon::SYNC
            "lang": ("Language", 96),            # abi::icon::FONT
            "font": ("Font Pack", 96),           # abi::icon::FONT
            "splash": ("Boot Splash", 123),      # abi::icon::EYE
            "roger": ("Roger Tone", 105),        # abi::icon::FILE_AUDIO
            "jingle": ("Boot Jingle", 105),      # abi::icon::FILE_AUDIO
        }
        title, icon_id = meta.get(kind, ("Transfer", 84))
        short_name = (label or remote_path.rsplit("/", 1)[-1]).strip()
        if len(short_name) > 13:
            short_name = short_name[:12] + "~"

        tag_id = 0x504B  # "PK" coalescing tag
        t0 = time.monotonic()
        last_notify = [0.0]

        def _try_notify(
            body: str,
            pct: int,
            *,
            icon: int = icon_id,
            timeout_ms: int = 4000,
            sticky: bool = True,
            chime: bool = False,
        ) -> None:
            try:
                if self.client is not None:
                    self.client.post_notify(
                        title,
                        body,
                        tag_id=tag_id,
                        icon_id=icon,
                        progress=pct,
                        timeout_ms=timeout_ms,
                        sticky=sticky,
                        wake=True,
                        chime=chime,
                    )
            except Exception:
                pass

        def _on_chunk(sent: int, total: int, speed_kbs: float) -> None:
            pct = int(round((sent / float(max(1, total))) * 100.0))
            if on_progress is not None:
                speed_txt = f" · {speed_kbs:.1f} KB/s" if speed_kbs > 0.05 else ""
                on_progress(sent / float(max(1, total)), f"{title}: {short_name} ({pct}%{speed_txt})")
            now = time.monotonic()
            if sent == 0 or (now - last_notify[0]) >= 0.18:
                last_notify[0] = now
                body = f"{short_name} {speed_kbs:.1f}K/s" if speed_kbs > 0.05 else short_name
                _try_notify(body[:25], pct, sticky=True)

        self._transfer_active = True
        try:
            with self.lock:
                cli = self.client
                if cli is None:
                    raise RuntimeError("Radio link closed")
                try:
                    cli.push_bytes(data, remote_path, progress_cb=_on_chunk, quiet=True)
                except Exception:
                    _try_notify(f"{short_name} failed"[:25], 0, icon=89, timeout_ms=2500, sticky=False)
                    raise
                elapsed = max(time.monotonic() - t0, 0.001)
                avg_kbs = (len(data) / elapsed) / 1024.0
                _try_notify(
                    f"{short_name} {avg_kbs:.1f}K/s"[:25],
                    100,
                    icon=87,  # abi::icon::CHECK
                    timeout_ms=2000,
                    sticky=False,
                    chime=True,
                )
                if self.fs_backend is not None:
                    try:
                        self.fs_backend.invalidate()
                    except Exception:
                        pass
                self._emit_log(f"{title}: {remote_path} ({len(data)} B, {avg_kbs:.1f} KB/s)")
                return {"path": remote_path, "size": len(data), "elapsed_s": elapsed, "speed_kbs": avg_kbs}
        finally:
            self._transfer_active = False

    def get_app_lifecycle(self) -> dict[str, int]:
        """Query active app ID and registered app count over RigWire `DOMAIN_APP`."""
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            return {"active_app_id": 0, "app_count": 0}
        with self.lock:
            cli = self.client
            if cli is None:
                return {"active_app_id": 0, "app_count": 0}
            active_id = 0
            count = 0
            try:
                raw = cli.handle_get(rigwire.DOMAIN_APP, 0, rigwire.FACET_APP_LIFECYCLE)
                if raw:
                    active_id = int(raw[0])
            except Exception:
                pass
            try:
                raw = cli.handle_get(rigwire.DOMAIN_APP, 0, rigwire.FACET_APP_REGISTRY)
                if raw:
                    count = int(raw[0])
            except Exception:
                pass
            return {"active_app_id": active_id, "app_count": count}

    def launch_app_id(self, app_id: int) -> bool:
        """Launch a registered app ID (e.g. `0` = Home Launcher) over RigWire `DOMAIN_APP`."""
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            return False
        with self.lock:
            cli = self.client
            if cli is None:
                return False
            try:
                cli.handle_invoke(
                    rigwire.DOMAIN_APP,
                    0,
                    rigwire.FACET_APP_LIFECYCLE,
                    rigwire.ACTION_APP_LAUNCH,
                    bytes([int(app_id) & 0xFF]),
                )
                return True
            except Exception:
                return False

    def kill_active_app(self) -> bool:
        """Force-close the currently running foreground app over RigWire `DOMAIN_APP`."""
        if not self.connected or self.link_mode != "rigwire" or self.client is None:
            return False
        with self.lock:
            cli = self.client
            if cli is None:
                return False
            try:
                cli.handle_invoke(
                    rigwire.DOMAIN_APP,
                    0,
                    rigwire.FACET_APP_LIFECYCLE,
                    rigwire.ACTION_APP_KILL,
                    b"",
                )
                return True
            except Exception:
                return False

    def run_wire_command(self, cmd_line: str) -> str:
        return _wire_run_cmd(self, cmd_line, REBOOT_MODES)

    def _run_emu_command(self, args: list[str]) -> str:
        return _wire_run_emu(self, args)

    # --- WebDAV OS Mount ---
    def start_dav(self, http_port: int = 8765, read_only: bool | None = None) -> str:
        if self.dav_server is not None:
            return f"http://127.0.0.1:{self.dav_port}/"
        if not self.fs_backend:
            raise RuntimeError("Connect a RigWire radio first")
        if read_only is not None and not self.security.hardened:
            self.security.policy.read_only = read_only
        try:
            srv = kernfs_mount.KernWebDAVServer(
                ("127.0.0.1", http_port), self.fs_backend, self.security.policy, volume_name=self.volume_name
            )
        except OSError:
            if http_port == 0:
                raise
            srv = kernfs_mount.KernWebDAVServer(
                ("127.0.0.1", 0), self.fs_backend, self.security.policy, volume_name=self.volume_name
            )
        self.dav_server = srv
        self.dav_port = srv.server_address[1]
        threading.Thread(target=srv.serve_forever, daemon=True, name="farad-dock-webdav").start()
        url = f"http://127.0.0.1:{self.dav_port}/"
        self.security.record("fs", "webdav_mount", "allow", url)
        self._emit_log(f"Mounted '{self.volume_name}' at {url}")
        self.events.emit("dav.changed", {"mounted": True, "url": url, "dav_url": f"dav://127.0.0.1:{self.dav_port}/"}, source="link")
        return url

    def stop_dav(self) -> None:
        if self.dav_unmount_cmd:
            try:
                subprocess.run(self.dav_unmount_cmd, capture_output=True, timeout=5)
            except Exception:
                pass
            self.dav_unmount_cmd = None
        self.dav_open_target = None
        if self.dav_server is not None:
            try:
                self.dav_server.shutdown()
                self.dav_server.server_close()
            except Exception:
                pass
            self.dav_server = None
            self._emit_log("Unmounted WebDAV drive")
            self.events.emit("dav.changed", {"mounted": False, "url": None}, source="link")

    # --- Background Polling ---
    def _drain_priority_cmds(self) -> None:
        while not self._cmd_q.empty():
            try:
                kind, payload = self._cmd_q.get_nowait()
            except queue.Empty:
                break
            if not self.client:
                break
            for attempt in range(2):
                try:
                    if kind == "key":
                        self.client.inject_key(payload[0], payload[1])
                    elif kind == "text":
                        self.client.inject_text(payload)
                    elif kind == "encoder":
                        self.client.inject_encoder(payload)
                    elif kind == "torch":
                        self.client.set_flashlight(payload)
                    elif kind == "lock":
                        self.client.set_keypad_lock(payload)
                    elif kind == "headless":
                        self.headless = self.client.set_headless(payload)
                    elif kind == "vfo":
                        self.client.toggle_vfo()
                    elif kind == "vfo_idx":
                        self.client.set_vfo(payload)
                    elif kind == "fine_offset":
                        self.client.set_fine_offset_dhz(payload)
                    elif kind == "ptt":
                        self.client.set_ptt(payload)
                    elif kind == "freq":
                        self.client.set_frequency(payload)
                    elif kind == "mod":
                        self.client.set_modulation(payload)
                    elif kind == "sql":
                        self.client.set_squelch(payload)
                    self.rtt_ms = self.client.last_rtt_ms
                    break
                except Exception:
                    if attempt == 0:
                        try:
                            self.client.resync()
                            continue
                        except Exception:
                            pass
                    self.error_count += 1

    def _emu_bootloader_poll_loop(self) -> None:
        """Poll `farad-emu` hardware pins (PC13 flashlight blink/toggle, battery, die temp, boot_mode) while in Stock Bootloader DFU."""
        consec_fail = 0
        while not self._stop.is_set() and self.connected and self.link_mode == "stock_bl" and self.emu_ctl_port:
            st = self.emu_ctl("status", timeout=0.25)
            if isinstance(st, dict) and st.get("ok"):
                consec_fail = 0
                vis_changed = self._apply_emu_status(st)
                if vis_changed:
                    self.events.emit("link.frame", {}, source="link")
                self.events.emit("link.telemetry", self.status_snapshot(), source="link")
                if st.get("boot_mode") == "firmware" and not self.flashing_active:
                    self._emit_log("Emulator exited bootloader into application firmware")
                    self.disconnect(reason="Bootloader exited into firmware")
                    break
            else:
                consec_fail += 1
                if consec_fail >= 10:
                    self.disconnect(reason="Emulator control socket lost")
                    break
            self._stop.wait(0.20)

    def _poll_loop(self) -> None:
        target_dt = 1.0 / 45.0
        frames = 0
        consec_fail = 0
        t_fps = time.monotonic()
        last_telem = time.monotonic()
        last_radio = 0.0
        last_audio = 0.0
        while not self._stop.is_set() and self.connected:
            if self.emu_ctl_port and self.emu_halted:
                # CPU is paused in debugger — stay connected cleanly without timing out RigWire!
                self._stop.wait(0.12)
                continue
            if self._transfer_active:
                # Yield wire bandwidth to active package/media transfer while keeping UI responsive
                self._stop.wait(0.08)
                continue
            t_frame = time.monotonic()
            try:
                use_silicon_lcd = bool(self.emu_ctl_port) and self.emu_lcd_source == "silicon" and not self.headless
                with self.lock:
                    if not self.client:
                        break
                    self._drain_priority_cmds()
                    if not use_silicon_lcd:
                        fb = self.client.screencap(on_between_chunks=self._drain_priority_cmds, pipeline=1, delta=True)
                        self.rtt_ms = self.client.last_rtt_ms
                    else:
                        fb = b""
                    if self.headless and (time.monotonic() - last_audio) >= 0.025:
                        last_audio = time.monotonic()
                        try:
                            notes = self.client.drain_audio_notes()
                            if notes:
                                self.events.emit("link.audio_notes", {"notes": notes}, source="link")
                        except Exception:
                            pass
                if use_silicon_lcd and self.emu_ctl_port:
                    t_fb0 = time.monotonic()
                    fb_res = self._emu_ctl_call(self.emu_ctl_port, "framebuffer", timeout=0.18)
                    self.rtt_ms = (time.monotonic() - t_fb0) * 1000.0
                    if isinstance(fb_res, dict) and fb_res.get("ok"):
                        self.emu_backlight_on = bool(fb_res.get("backlight", True))
                        hx = str(fb_res.get("hex", ""))
                        if len(hx) == 2048:
                            fb = bytes.fromhex(hx)
                consec_fail = 0
                if len(fb) == 1024:
                    changed = fb != self.last_fb
                    self.last_fb = fb
                    frames += 1
                    if changed:
                        self.events.emit("link.frame", {}, source="link")
            except TimeoutError:
                if self.emu_ctl_port:
                    if self.emu_halted:
                        consec_fail = 0
                        continue
                    st_chk = self._emu_ctl_call(self.emu_ctl_port, "status", timeout=0.20)
                    if isinstance(st_chk, dict) and st_chk.get("ok") and st_chk.get("halted"):
                        self.emu_halted = True
                        consec_fail = 0
                        continue
                self.error_count += 1
                consec_fail += 1
                if consec_fail >= 12:
                    if not self._stop.is_set():
                        self.disconnect(reason="Radio stopped responding")
                    break
                self._wake_ev.wait(min(0.50, 0.10 * consec_fail))
                self._wake_ev.clear()
                continue
            except OSError:
                if not self._stop.is_set():
                    self.disconnect(reason="Radio disconnected (USB link lost)")
                break
            except Exception as exc:
                if type(exc).__name__ == "SerialException":
                    if not self._stop.is_set():
                        self.disconnect(reason="Radio disconnected (serial port closed)")
                    break
                recovered = False
                try:
                    with self.lock:
                        if self.client:
                            self.client.resync()
                            recovered = True
                except Exception:
                    pass
                if recovered:
                    consec_fail = 0
                else:
                    if self.emu_ctl_port:
                        st_chk = self._emu_ctl_call(self.emu_ctl_port, "status", timeout=0.20)
                        if isinstance(st_chk, dict) and st_chk.get("ok") and st_chk.get("halted"):
                            self.emu_halted = True
                            consec_fail = 0
                            continue
                    self.error_count += 1
                    consec_fail += 1
                    if consec_fail >= 12:
                        if not self._stop.is_set():
                            self.disconnect(reason="Radio stopped responding")
                        break
                    backoff = min(0.50, 0.10 * consec_fail)
                    self._wake_ev.wait(backoff)
                    self._wake_ev.clear()
                continue

            now = time.monotonic()
            if now - t_fps >= 1.0:
                self.fps = frames / (now - t_fps)
                frames = 0
                t_fps = now
                self.events.emit("link.telemetry", self.status_snapshot(), source="link")

            if now - last_radio >= 1.0:
                last_radio = now
                try:
                    with self.lock:
                        if self.client:
                            self.radio_state.update(self.client.get_radio_telemetry())
                except Exception:
                    pass

            if now - last_telem >= 0.20:
                last_telem = now
                try:
                    prev_led = self.status_led
                    prev_torch = self.torch_on
                    with self.lock:
                        if self.client:
                            met = self.client.handle_get(rigwire.DOMAIN_SYSTEM, 0, rigwire.FACET_SYS_METRICS)
                            if len(met) >= 14:
                                self.last_telemetry["uptime_ms"] = struct.unpack("<I", met[:4])[0]
                                self.last_telemetry["sysclk_hz"] = struct.unpack("<I", met[4:8])[0]
                                self.last_telemetry["battery_mv"] = struct.unpack("<H", met[8:10])[0]
                                self.last_telemetry["battery_pct"] = met[10]
                                self.last_telemetry["active_app"] = met[11]
                                self.keypad_locked = bool(met[12])
                                self.torch_on = bool(met[13])
                                if len(met) >= 15:
                                    led_bits = met[14] & 0x03
                                    self.status_led = ("off", "tx", "rx", "orange")[led_bits]
                                    self.last_telemetry["status_led_raw"] = led_bits
                                    if len(met) >= 17:
                                        self.bk4829_gpio = struct.unpack("<H", met[15:17])[0]
                                        self.last_telemetry["bk4829_gpio"] = self.bk4829_gpio
                                    if len(met) >= 18:
                                        self.headless = bool(met[17])
                                        self.last_telemetry["headless"] = self.headless
                                    if len(met) >= 21:
                                        self.last_telemetry["display_backlight"] = min(10, int(met[18]))
                                        self.last_telemetry["display_contrast_pct"] = min(100, int(met[19]))
                                        self.last_telemetry["display_inverted"] = bool(met[20])
                                    if len(met) >= 24:
                                        rgb = (int(met[21]), int(met[22]), int(met[23]))
                                        self.last_telemetry["display_backlight_rgb"] = rgb if any(rgb) else None
                                else:
                                    tx_b = self.client.handle_get(rigwire.DOMAIN_RADIO, rigwire.RADIO_INSTANCE_ACTIVE, rigwire.FACET_RADIO_TRANSMIT)
                                    sq_b = self.client.handle_get(rigwire.DOMAIN_RADIO, rigwire.RADIO_INSTANCE_ACTIVE, rigwire.FACET_RADIO_SQUELCH)
                                    is_tx = bool(tx_b[0]) if len(tx_b) >= 1 else False
                                    sq_open = bool(sq_b[3]) if len(sq_b) >= 4 else False
                                    self.status_led = "tx" if is_tx else ("rx" if sq_open else "off")
                            if self.headless:
                                try:
                                    notes = self.client.drain_audio_notes()
                                    if notes:
                                        self.events.emit("link.audio_notes", {"notes": notes}, source="link")
                                except Exception:
                                    pass
                    if self.status_led != prev_led or self.torch_on != prev_torch:
                        self.events.emit("link.frame", {}, source="link")
                    self.events.emit("link.telemetry", self.status_snapshot(), source="link")
                except Exception:
                    pass

            rem = target_dt - (time.monotonic() - t_frame)
            if rem > 0.001 and self._cmd_q.empty():
                self._wake_ev.wait(rem)
            self._wake_ev.clear()
