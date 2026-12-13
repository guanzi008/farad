"""Cross-platform serial & non-blocking TCP transport layer for Farad flashing protocols."""

from __future__ import annotations

import select
import socket
from typing import Any

import serial
from serial.tools import list_ports

import cli_ui

BAUDRATE_DEFAULT = 38400
VID_PID_QUANSHENG = "36b7:0001"


class TcpSerial:
    """Minimal pyserial-compatible non-blocking TCP adapter for `kern-emu` bootloader ports."""

    def __init__(self, host: str, port: int, timeout: float = 0.0001) -> None:
        self._sock = socket.create_connection((host or "127.0.0.1", int(port)), timeout=2.0)
        try:
            self._sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        self._sock.setblocking(False)
        self._rx = bytearray()

    def _pump(self) -> None:
        while True:
            try:
                r, _, _ = select.select([self._sock], [], [], 0.0)
                if not r:
                    break
                chunk = self._sock.recv(4096)
                if not chunk:
                    break
                self._rx.extend(chunk)
            except (BlockingIOError, OSError):
                break

    @property
    def in_waiting(self) -> int:
        self._pump()
        return len(self._rx)

    def read(self, size: int = 1) -> bytes:
        self._pump()
        n = min(max(int(size), 0), len(self._rx))
        if n <= 0:
            return b""
        out = bytes(self._rx[:n])
        del self._rx[:n]
        return out

    def write(self, data: bytes | bytearray) -> int:
        self._sock.sendall(data)
        return len(data)

    def reset_input_buffer(self) -> None:
        self._pump()
        self._rx.clear()

    def fileno(self) -> int:
        return self._sock.fileno()

    def close(self) -> None:
        try:
            self._sock.close()
        except OSError:
            pass


def is_tcp_port(port: str) -> bool:
    return port.startswith(("tcp://", "socket://"))


def wait_readable(ser: Any, timeout_s: float) -> bool:
    """Wait up to `timeout_s` for incoming bytes with sub-millisecond OS wakeup (zero busy-sleep)."""
    if getattr(ser, "in_waiting", 0) > 0:
        return True
    if timeout_s <= 0.0:
        return False
    fileno_fn = getattr(ser, "fileno", None)
    if callable(fileno_fn):
        try:
            fd = fileno_fn()
            if isinstance(fd, int) and fd >= 0:
                r, _, _ = select.select([fd], [], [], timeout_s)
                return bool(r)
        except (OSError, ValueError):
            pass
    # Fallback for platforms/mocks without selectable fileno (e.g. Windows COM)
    import time
    time.sleep(min(timeout_s, 0.002))
    return getattr(ser, "in_waiting", 0) > 0


def open_port(
    port: str,
    baudrate: int = BAUDRATE_DEFAULT,
    timeout: float = 0.0001,
    write_timeout: float = 1.0,
) -> Any:
    """Open either a hardware serial device or a `tcp://host:port` emulator bootloader socket."""
    if is_tcp_port(port):
        host_port = port.split("://", 1)[1].split("/", 1)[0]
        host, _, pstr = host_port.partition(":")
        return TcpSerial(host or "127.0.0.1", int(pstr or "4446"), timeout=timeout)
    return serial.Serial(port, baudrate=baudrate, timeout=timeout, write_timeout=write_timeout)


def find_port(custom_port: str | None = None) -> tuple[str | None, str | None]:
    """Resolve an explicit port or auto-detect a connected radio USB/serial port."""
    if custom_port:
        return custom_port, "Custom"

    ports = list(list_ports.comports())

    # Priority 1: Known radio USB VID:PID
    for p in ports:
        if p.vid is not None and p.pid is not None:
            vid_pid = f"{p.vid:04x}:{p.pid:04x}".lower()
            if vid_pid == VID_PID_QUANSHENG:
                return p.device, f"Auto-Detected ({vid_pid})"

    # Priority 2: Single USB serial candidate (ttyACM/ttyUSB, cu.usb*, COM*)
    candidates = [p for p in ports if cli_ui.is_usb_serial_device(p.device)]
    if len(candidates) == 1:
        return candidates[0].device, "Auto-Detected (USB Serial)"

    return None, None
