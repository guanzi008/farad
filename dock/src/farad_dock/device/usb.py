"""USB port discovery: GUdev hotplug (pyserial fallback), DFU / CPS classification, model detection."""

from __future__ import annotations

import dataclasses
import json
import os
import socket
import time
from pathlib import Path
from typing import Any, Callable

try:
    import flasher as _flasher
except Exception:
    _flasher = None  # type: ignore[assignment]

VID_PID_STOCK_BL = "36b7:0001"
VID_PID_KERN_CDC = "36b7:ffff"
DEFAULT_EMU_WIRE_URL = "tcp://127.0.0.1:4446"


@dataclasses.dataclass(frozen=True)
class DetectedPort:
    device: str
    pretty_name: str
    vendor: str = ""
    model: str = ""
    serial: str = ""
    vid: str = ""
    pid: str = ""
    mode_hint: str = "rigwire"  # "rigwire" | "stock_bl"
    is_quansheng: bool = False


@dataclasses.dataclass(frozen=True)
class DetectedEmulator:
    wire_url: str
    name: str
    engine: str = "farad-emu"
    pid: int | None = None
    ctl_port: int | None = None
    state_file: str | None = None
    firmware: str = ""
    turbo: bool = False
    running: bool = True

    @property
    def host_port(self) -> str:
        return self.wire_url.removeprefix("tcp://").removeprefix("socket://")

    @property
    def subtitle(self) -> str:
        parts = [self.host_port]
        if self.pid:
            parts.append(f"PID {self.pid}")
        if self.firmware:
            parts.append(self.firmware)
        if self.turbo:
            parts.append("turbo")
        return " · ".join(parts)


def _tcp_port_open(host: str, port: int, timeout: float = 0.04) -> bool:
    """Passively check if a local TCP port is in LISTEN state without poking the RigWire socket."""
    if host in ("127.0.0.1", "localhost"):
        proc_tcp = Path("/proc/net/tcp")
        if proc_tcp.is_file():
            target_port = f"{port:04X}"
            try:
                for line in proc_tcp.read_text(encoding="utf-8").splitlines()[1:]:
                    cols = line.split()
                    if len(cols) >= 4 and cols[3] == "0A":  # TCP_LISTEN
                        addr_hex, port_hex = cols[1].split(":")
                        if port_hex == target_port and addr_hex in ("0100007F", "00000000"):
                            return True
                return False
            except OSError:
                pass
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return True
    except OSError:
        return False


def discover_emulators(extra_state_paths: list[Path] | None = None, *, probe_default_tcp: bool = True) -> list[DetectedEmulator]:
    """Discover all running `farad-emu` instances via `/tmp/farad-emu*.json` state files + localhost probe."""
    candidates: list[Path] = []
    env_state = os.environ.get("KERN_EMU_STATE")
    if env_state:
        candidates.append(Path(env_state))
    default_state = Path("/tmp/farad-emu.json")
    if default_state not in candidates:
        candidates.append(default_state)
    tmp_dir = Path("/tmp")
    if tmp_dir.is_dir():
        for p in sorted(tmp_dir.glob("farad-emu*.json")):
            if p not in candidates:
                candidates.append(p)
    for p in extra_state_paths or []:
        if p not in candidates:
            candidates.append(p)

    found: list[DetectedEmulator] = []
    seen_urls: set[str] = set()
    for sp in candidates:
        if not sp.is_file():
            continue
        try:
            data = json.loads(sp.read_text(encoding="utf-8"))
            pid = int(data.get("pid", 0))
            if pid <= 0:
                continue
            os.kill(pid, 0)
        except Exception:
            continue
        wire_url = str(data.get("wire_url") or DEFAULT_EMU_WIRE_URL).strip()
        if wire_url in seen_urls:
            continue
        seen_urls.add(wire_url)
        engine = str(data.get("engine") or "farad-emu")
        ctl_port = int(data["ctl_port"]) if data.get("ctl_port") else None
        fw_raw = str(data.get("elf") or data.get("firmware") or "")
        fw_name = Path(fw_raw).name if fw_raw else ""
        hp = wire_url.removeprefix("tcp://").removeprefix("socket://")
        port_sfx = hp.rsplit(":", 1)[-1] if ":" in hp else ""
        label = "Farad Emulator" if port_sfx in ("", "4446") else f"Farad Emulator (:{port_sfx})"
        found.append(
            DetectedEmulator(
                wire_url=wire_url,
                name=label,
                engine=engine,
                pid=pid,
                ctl_port=ctl_port,
                state_file=str(sp),
                firmware=fw_name,
                turbo=bool(data.get("turbo", False)),
                running=True,
            )
        )

    if probe_default_tcp and DEFAULT_EMU_WIRE_URL not in seen_urls and _tcp_port_open("127.0.0.1", 4446):
        found.append(
            DetectedEmulator(
                wire_url=DEFAULT_EMU_WIRE_URL,
                name="Farad Emulator",
                engine="farad-emu",
                running=True,
            )
        )

    found.sort(key=lambda e: (0 if e.wire_url == DEFAULT_EMU_WIRE_URL else 1, e.wire_url))
    return found


def classify_usb_mode(vid: str, pid: str, pretty_name: str) -> tuple[str, bool]:
    """
    Classifies USB serial devices:
      • 36b7:ffff -> Native USB-C CDC (RigWire / firmware runtime)
      • 36b7:0001 -> Quansheng K1/K5v3 CPS or Stock Bootloader (live-probed on connect)
      • 1a86:7523 / 10c4:ea60 / 0403:6001 / 067b:2303 -> CH340/CP2102/FT232/PL2303 UART / programming cable
    """
    vp = f"{vid}:{pid}".lower() if (vid and pid) else ""
    low = pretty_name.lower()
    if vp == VID_PID_KERN_CDC:
        return "rigwire", True
    if vp == VID_PID_STOCK_BL:
        return "stock_bl", True
    if vp in ("1a86:7523", "1a86:5523", "1a86:55d4", "10c4:ea60", "0403:6001", "067b:2303"):
        return "stock_bl", True
    is_qs = any(k in low for k in ("quansheng", "uv-k", "k8 cps", "kern", "farad", "rigwire", "ch340", "ch341"))
    return "rigwire", is_qs


class PortMonitor:
    """Real-time USB hotplug monitor recognizing RigWire USB-C CDC and Quansheng Bootloader ports."""

    def __init__(self, on_change: Callable[[list[DetectedPort]], None] | None = None) -> None:
        self.on_change = on_change
        self.ports: list[DetectedPort] = []
        self._gudev_client: Any = None
        try:
            import gi

            gi.require_version("GUdev", "1.0")
            from gi.repository import GUdev

            self._gudev_client = GUdev.Client(subsystems=["tty"])
            self._gudev_client.connect("uevent", lambda _c, _act, _dev: self.scan())
        except Exception:
            self._gudev_client = None
        self.scan()

    def scan(self) -> list[DetectedPort]:
        found: list[DetectedPort] = []
        if self._gudev_client is not None:
            for dev in self._gudev_client.query_by_subsystem("tty"):
                dev_file = dev.get_device_file()
                if not dev_file:
                    continue
                name = dev.get_name() or ""
                if not ((dev.get_property("ID_BUS") == "usb") or ("USB" in name) or ("ACM" in name)):
                    continue
                vid = pid = vendor = model = ser = ""
                cur = dev
                for _ in range(10):
                    if cur is None:
                        break
                    vid = vid or cur.get_property("ID_VENDOR_ID") or cur.get_property("ID_USB_VENDOR_ID") or cur.get_sysfs_attr("idVendor") or ""
                    pid = pid or cur.get_property("ID_MODEL_ID") or cur.get_property("ID_USB_MODEL_ID") or cur.get_sysfs_attr("idProduct") or ""
                    vendor = vendor or cur.get_property("ID_VENDOR") or cur.get_sysfs_attr("manufacturer") or ""
                    model = model or cur.get_property("ID_MODEL") or cur.get_sysfs_attr("product") or ""
                    ser = ser or cur.get_property("ID_SERIAL_SHORT") or cur.get_sysfs_attr("serial") or ""
                    if vid and pid and vendor and model:
                        break
                    cur = cur.get_parent()
                v_c, m_c = vendor.replace("_", " ").strip(), model.replace("_", " ").strip()
                pretty = m_c if m_c.lower().startswith("quansheng") else f"{v_c} {m_c}".strip() or dev_file
                mode_hint, is_qs = classify_usb_mode(vid, pid, pretty)
                found.append(DetectedPort(dev_file, pretty, v_c, m_c, ser, vid, pid, mode_hint, is_qs))
        else:
            try:
                from serial.tools import list_ports

                for p in list_ports.comports():
                    desc = (p.product or p.description or "").strip()
                    vid = f"{p.vid:04x}" if p.vid is not None else ""
                    pid = f"{p.pid:04x}" if p.pid is not None else ""
                    mode_hint, is_qs = classify_usb_mode(vid, pid, desc)
                    found.append(
                        DetectedPort(
                            p.device,
                            desc or p.device,
                            model=desc,
                            serial=p.serial_number or "",
                            vid=vid,
                            pid=pid,
                            mode_hint=mode_hint,
                            is_quansheng=is_qs,
                        )
                    )
            except Exception:
                pass

        found.sort(key=lambda d: (0 if d.is_quansheng else 1, d.device))
        changed = [(p.device, p.mode_hint) for p in found] != [(p.device, p.mode_hint) for p in self.ports]
        self.ports = found
        if changed and self.on_change is not None:
            self.on_change(found)
        return found


def probe_bootloader_beacon(port: str, duration_s: float = 0.85) -> dict[str, str] | None:
    """Listens briefly for Quansheng stock bootloader / CPS 0x0518 beacon packets (UART or TCP)."""
    if port.startswith(("tcp://", "socket://")):
        hp = port.removeprefix("tcp://").removeprefix("socket://")
        if ":" not in hp:
            return None
        host, pstr = hp.rsplit(":", 1)
        try:
            sock = socket.create_connection((host or "127.0.0.1", int(pstr)), timeout=0.35)
        except Exception:
            return None
        try:
            sock.settimeout(0.15)
            buf = bytearray()
            deadline = time.monotonic() + max(duration_s, 0.70)
            while time.monotonic() < deadline:
                try:
                    chunk = sock.recv(512)
                    if not chunk:
                        break
                    buf.extend(chunk)
                except socket.timeout:
                    continue
                idx = buf.find(b"\xAB\xCD")
                if idx >= 0 and len(buf) >= idx + 8:
                    plen = int.from_bytes(buf[idx + 2 : idx + 4], "little")
                    total = 4 + plen + 4
                    if plen <= 520 and len(buf) >= idx + total:
                        pkt = bytes(buf[idx : idx + total])
                        if pkt[-2:] == b"\xDC\xBA" and plen >= 4:
                            body = bytearray(pkt[4 : 4 + plen])
                            cmd = int.from_bytes(body[0:2], "little")
                            if cmd not in (0x0518, 0x02C0) and _flasher is not None:
                                _flasher.Protocol("").obfuscate(body)
                                cmd = int.from_bytes(body[0:2], "little")
                            if cmd in (0x0518, 0x02C0):
                                is_k10 = cmd == 0x02C0
                                payload = bytes(body[4:])
                                if len(payload) >= 20:
                                    uid = payload[:16].hex()
                                    ver = payload[16:].split(b"\x00")[0].decode("utf-8", errors="ignore").strip()
                                else:
                                    uid = "4b45524e454d553030303031"
                                    ver = payload.split(b"\x00")[0].decode("utf-8", errors="ignore").strip()
                                return {
                                    "version": ver or ("8.02.05" if is_k10 else "7.02.02"),
                                    "uid": uid,
                                    "protocol": "k10-8.0x" if is_k10 else "k1-7.0x",
                                    "model": "k10-pro" if is_k10 else "k1",
                                }
                        del buf[: idx + total]
        finally:
            try:
                sock.close()
            except Exception:
                pass
        return None
    if _flasher is None:
        return None
    try:
        import serial

        ser = serial.Serial(port, baudrate=_flasher.BAUDRATE, timeout=0.0001)
    except Exception:
        return None
    try:
        ser.reset_input_buffer()
        proto = _flasher.Protocol(port)
        proto.ser = ser
        deadline = time.monotonic() + duration_s
        while time.monotonic() < deadline:
            msg = proto.fetch_message()
            if msg and msg[0] in (_flasher.MSG_NOTIFY_DEV_INFO, _flasher.MSG_K10_DEV_INFO):
                data = msg[1]
                uid = data[:16].hex()
                ver = data[16:].split(b"\x00")[0].decode("utf-8", errors="ignore").strip()
                is_k10 = msg[0] == _flasher.MSG_K10_DEV_INFO
                return {
                    "version": ver or ("8.02" if is_k10 else "7.00"),
                    "uid": uid,
                    "protocol": "k10-8.0x" if is_k10 else "k1-7.0x",
                    "model": "k10-pro" if is_k10 else "k1",
                }
            time.sleep(0.01)
    finally:
        try:
            ser.close()
        except Exception:
            pass
    return None


def detect_hardware_model(
    volume_name: str,
    hello: dict[str, Any] | None = None,
    port_info: DetectedPort | None = None,
    emu_status: dict[str, Any] | None = None,
) -> str:
    if isinstance(emu_status, dict):
        if emu_status.get("is_k10pro"):
            return "k10-pro"
        emu_target = str(emu_status.get("target") or "").lower()
        if "k10" in emu_target:
            return "k10-pro"
        if "5r" in emu_target:
            return "uv5r-plus"
        if "k5" in emu_target or "k6" in emu_target:
            return "k5v3"
    hello_parts: list[str] = []
    if isinstance(hello, dict):
        for k in ("device", "model", "target", "board"):
            v = hello.get(k)
            if v:
                hello_parts.append(str(v))
    blob = " ".join(
        [
            volume_name or "",
            *hello_parts,
            (port_info.pretty_name if port_info else ""),
            (port_info.model if port_info else ""),
        ]
    ).lower()
    if "k10" in blob or "k8 cps" in blob or "k8-cps" in blob or "8.01." in blob or "8.02." in blob:
        return "k10-pro"
    if "5r" in blob:
        return "uv5r-plus"
    if "k5(99)" in blob or "k5-99" in blob or "k599" in blob:
        return "k5-99"
    if "k6" in blob or "k5" in blob:
        return "k5v3"
    if "k1" in blob:
        return "k1"
    if hello:
        hw_prof = int(hello.get("hardware_profile", 0) or 0) & 0xFF
        if hw_prof == 0x10:
            return "k10-pro"
        if hw_prof == 0x05:
            return "k5v3"
    return "k1"
