"""Cross-platform low-latency serial & non-blocking TCP transport layer for Farad flashing protocols."""

from __future__ import annotations

import errno
import os
import select
import socket
import struct
import sys
from typing import Any

import serial
from serial.tools import list_ports

import cli_ui

BAUDRATE_DEFAULT = 38400
VID_PID_QUANSHENG = "36b7:0001"

# Linux `TIOCGSERIAL`/`TIOCSSERIAL` low-latency flag (cuts FTDI USB bulk timer from 16 ms -> 1 ms)
_TIOCGSERIAL = 0x541E
_TIOCSSERIAL = 0x541F
_ASYNC_LOW_LATENCY = 1 << 13


def enable_low_latency(ser: Any) -> bool:
    """Best-effort kernel low-latency serial tuning (Linux `ASYNC_LOW_LATENCY`, no-op elsewhere)."""
    if not sys.platform.startswith("linux"):
        return False
    fileno_fn = getattr(ser, "fileno", None)
    if not callable(fileno_fn):
        return False
    try:
        import fcntl

        fd = fileno_fn()
        if not isinstance(fd, int) or fd < 0:
            return False
        # struct serial_struct (72 bytes on x86_64/arm64; flags is int at offset 16)
        buf = bytearray(fcntl.ioctl(fd, _TIOCGSERIAL, bytes(72)))
        (flags,) = struct.unpack_from("i", buf, 16)
        if not (flags & _ASYNC_LOW_LATENCY):
            struct.pack_into("i", buf, 16, flags | _ASYNC_LOW_LATENCY)
            fcntl.ioctl(fd, _TIOCSSERIAL, buf)
        return True
    except OSError:
        return False


class TcpSerial:
    """Minimal pyserial-compatible non-blocking TCP adapter for `farad-emu` bootloader ports."""

    def __init__(self, host: str, port: int, timeout: float = 0.0) -> None:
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
                chunk = self._sock.recv(8192)
                if not chunk:
                    break
                self._rx.extend(chunk)
            except BlockingIOError:
                break
            except OSError:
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

    def read_nonblocking(self, max_bytes: int = 4096) -> bytes:
        """Single-syscall non-blocking drain directly from the TCP socket."""
        self._pump()
        if not self._rx:
            return b""
        n = min(max_bytes, len(self._rx))
        out = bytes(self._rx[:n])
        del self._rx[:n]
        return out

    def write(self, data: bytes | bytearray | memoryview) -> int:
        self._sock.sendall(data)
        return len(data)

    def flush(self) -> None:
        return None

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


def read_available(ser: Any, max_bytes: int = 4096, *, already_readable: bool = False) -> bytes:
    """Read currently buffered bytes with minimal syscall overhead (skips `ioctl(FIONREAD)` on POSIX)."""
    nb = getattr(ser, "read_nonblocking", None)
    if callable(nb):
        return nb(max_bytes)

    fileno_fn = getattr(ser, "fileno", None)
    if callable(fileno_fn):
        try:
            fd = fileno_fn()
            if isinstance(fd, int) and fd >= 0:
                if not already_readable:
                    r, _, _ = select.select([fd], [], [], 0.0)
                    if not r:
                        return b""
                try:
                    return os.read(fd, max_bytes)
                except BlockingIOError:
                    return b""
                except OSError as exc:
                    if exc.errno in (errno.EAGAIN, errno.EWOULDBLOCK):
                        return b""
                    raise
        except (OSError, ValueError):
            pass

    avail = getattr(ser, "in_waiting", 0)
    if avail > 0:
        return ser.read(min(avail, max_bytes))
    return b""


def wait_readable(ser: Any, timeout_s: float) -> bool:
    """Wait up to `timeout_s` for incoming bytes with sub-millisecond OS wakeup (zero busy-sleep)."""
    if isinstance(ser, TcpSerial) and ser._rx:
        return True
    if timeout_s <= 0.0:
        return bool(getattr(ser, "in_waiting", 0))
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

    if getattr(ser, "in_waiting", 0) > 0:
        return True
    time.sleep(min(timeout_s, 0.001))
    return getattr(ser, "in_waiting", 0) > 0


def open_port(
    port: str,
    baudrate: int = BAUDRATE_DEFAULT,
    timeout: float = 0.0,
    write_timeout: float = 1.0,
) -> Any:
    """Open either a low-latency hardware serial device or a `tcp://host:port` emulator bootloader socket."""
    if is_tcp_port(port):
        host_port = port.split("://", 1)[1].split("/", 1)[0]
        host, _, pstr = host_port.partition(":")
        return TcpSerial(host or "127.0.0.1", int(pstr or "4446"), timeout=timeout)
    ser = serial.Serial(port, baudrate=baudrate, timeout=timeout, write_timeout=write_timeout)
    enable_low_latency(ser)
    return ser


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
