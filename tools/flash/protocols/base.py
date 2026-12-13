"""Shared framing, fast table-driven CRCs, and abstract FlashProtocol contract."""

from __future__ import annotations

import abc
import dataclasses
import struct
import time
from typing import Any, Callable

from ..image import OBFUS_TBL
from ..transport import is_tcp_port, wait_readable

# Pre-computed 256-entry CRC-16 lookup tables (zero bit-loop overhead during flashing)
def _build_xmodem_table() -> tuple[int, ...]:
    tbl = []
    for i in range(256):
        c = i << 8
        for _ in range(8):
            c = ((c << 1) ^ 0x1021) & 0xFFFF if (c & 0x8000) else ((c << 1) & 0xFFFF)
        tbl.append(c)
    return tuple(tbl)


def _build_x25_table() -> tuple[int, ...]:
    tbl = []
    for i in range(256):
        c = i
        for _ in range(8):
            c = (c >> 1) ^ 0x8408 if (c & 1) else (c >> 1)
        tbl.append(c)
    return tuple(tbl)


_CRC_XMODEM_TBL = _build_xmodem_table()
_CRC_X25_TBL = _build_x25_table()


def crc16_xmodem(data: bytes | bytearray | memoryview) -> int:
    crc = 0
    tbl = _CRC_XMODEM_TBL
    for b in data:
        crc = ((crc << 8) & 0xFFFF) ^ tbl[((crc >> 8) ^ b) & 0xFF]
    return crc


def crc16_x25(data: bytes | bytearray | memoryview) -> int:
    crc = 0xFFFF
    tbl = _CRC_X25_TBL
    for b in data:
        crc = (crc >> 8) ^ tbl[(crc ^ b) & 0xFF]
    return (~crc) & 0xFFFF


def xor16_inplace(buf: bytearray) -> None:
    tbl = OBFUS_TBL
    for i in range(len(buf)):
        buf[i] ^= tbl[i & 0x0F]


@dataclasses.dataclass(frozen=True)
class BootloaderInfo:
    protocol_id: str
    protocol_name: str
    version: str
    uid: bytes
    app_flash_base: int
    page_size: int = 256


@dataclasses.dataclass(frozen=True)
class FlashResult:
    bootloader: BootloaderInfo
    bytes_written: int
    pages: int
    elapsed_s: float
    rate_kbs: float
    retries_used: int = 0
    final_delay_ms: int = 0


class QuanshengFraming:
    """Shared `AB CD | len:u16 | (body + crc16)^XOR16 | DC BA` wire framing."""

    def __init__(self, ser: Any, port: str, *, use_x25: bool = False, verbose: bool = False) -> None:
        self.ser = ser
        self.port = port
        self.port_name = port  # Alias for callers referencing port_name
        self.use_x25 = use_x25
        self.verbose = verbose
        self.rx_buffer = bytearray()
        self.total_rx = 0

    @property
    def is_tcp(self) -> bool:
        return is_tcp_port(self.port)

    def crc16(self, data: bytes | bytearray | memoryview) -> int:
        return crc16_x25(data) if self.use_x25 else crc16_xmodem(data)

    def make_packet(
        self,
        msg_type: int,
        payload: bytes | bytearray = b"",
        *,
        declared_len: int | None = None,
        use_xor: bool = True,
    ) -> bytearray:
        dlen = len(payload) if declared_len is None else declared_len
        body = bytearray(4 + len(payload))
        struct.pack_into("<HH", body, 0, msg_type, dlen)
        body[4:] = payload
        if len(body) & 1:
            body.append(0)
        crc = self.crc16(body)
        obf = bytearray(body) + struct.pack("<H", crc)
        if use_xor:
            xor16_inplace(obf)
        pkt = bytearray(4 + len(obf) + 2)
        struct.pack_into("<HH", pkt, 0, 0xCDAB, len(body))
        pkt[4 : 4 + len(obf)] = obf
        struct.pack_into("<H", pkt, 4 + len(obf), 0xBADC)
        return pkt

    def send(
        self,
        msg_type: int,
        payload: bytes | bytearray = b"",
        *,
        declared_len: int | None = None,
        use_xor: bool = True,
    ) -> None:
        pkt = self.make_packet(msg_type, payload, declared_len=declared_len, use_xor=use_xor)
        self.ser.write(pkt)

    def fetch_message(self, wait_s: float = 0.0) -> tuple[int, bytes] | None:
        if wait_s > 0.0 and len(self.rx_buffer) < 8:
            wait_readable(self.ser, wait_s)

        if self.ser.in_waiting:
            try:
                chunk = self.ser.read(self.ser.in_waiting)
                if chunk:
                    self.total_rx += len(chunk)
                    self.rx_buffer.extend(chunk)
            except OSError:
                pass

        buf = self.rx_buffer
        while len(buf) >= 8:
            idx = buf.find(b"\xAB\xCD")
            if idx == -1:
                if buf[-1] == 0xAB:
                    del buf[:-1]
                else:
                    buf.clear()
                return None
            if idx > 0:
                del buf[:idx]
            if len(buf) < 4:
                return None

            msg_len = struct.unpack_from("<H", buf, 2)[0]
            if msg_len > 1024:
                del buf[:2]
                continue

            full_size = msg_len + 8
            if len(buf) < full_size:
                return None

            if struct.unpack_from("<H", buf, full_size - 2)[0] != 0xBADC:
                del buf[:2]
                continue

            enc = bytearray(buf[4 : full_size - 2])
            xor16_inplace(enc)
            del buf[:full_size]
            if len(enc) < 6:
                continue

            body = memoryview(enc)[:-2]
            rx_crc = struct.unpack_from("<H", enc, len(enc) - 2)[0]
            # Quansheng USB-CDC / USART1 responses may send 0xFFFF placeholder CRC; otherwise verify strictly
            if rx_crc != 0xFFFF and rx_crc != crc16_x25(body) and rx_crc != crc16_xmodem(body):
                continue

            m_type = struct.unpack_from("<H", enc, 0)[0]
            return m_type, bytes(enc[4:-2])
        return None

    def drain(self) -> None:
        while self.fetch_message() is not None:
            pass


class FlashProtocol(abc.ABC):
    """Abstract bootloader flashing protocol (implement once per bootloader family)."""

    id: str
    name: str
    targets: tuple[str, ...]
    app_flash_base: int
    page_size: int = 256
    beacon_cmd: int
    default_block_delay_s: float = 0.0
    adaptive_backoff_s: tuple[float, ...] = (0.015, 0.040, 0.080)

    @abc.abstractmethod
    def parse_beacon(self, payload: bytes) -> BootloaderInfo:
        """Decode a received bootloader beacon payload into `BootloaderInfo`."""

    @abc.abstractmethod
    def handshake(self, wire: QuanshengFraming, info: BootloaderInfo) -> None:
        """Perform bootloader version handshake prior to page 0."""

    @abc.abstractmethod
    def build_page_frame(
        self,
        wire: QuanshengFraming,
        *,
        session_id: int,
        page_index: int,
        total_pages: int,
        chunk: bytes,
    ) -> bytearray:
        """Build the wire frame for programming a single 256-byte page."""

    @abc.abstractmethod
    def is_page_ack(self, msg_type: int, payload: bytes, expected_page: int) -> bool:
        """Return True if `(msg_type, payload)` is a clean ACK for `expected_page`."""

    def ack_timeout_s(self, page_index: int) -> float:
        return 3.0

    def finish(self, wire: QuanshengFraming) -> None:
        """Optional post-flash reboot/finalize command."""
        return None

    def flash(
        self,
        wire: QuanshengFraming,
        info: BootloaderInfo,
        fw_data: bytes,
        *,
        block_delay_s: float | None = None,
        retries: int = 4,
        progress_cb: Callable[[int, int, float, float, int], None] | None = None,
    ) -> FlashResult:
        """Execute full handshake + event-driven ACK-locked page programming + finalize loop."""
        self.handshake(wire, info)
        total_pages = max(1, (len(fw_data) + self.page_size - 1) // self.page_size)
        session_id = (int(time.time()) & 0x7FFF_FFFF) or 1
        adaptive = (block_delay_s is None) and not wire.is_tcp
        delay = (
            0.0
            if wire.is_tcp
            else (self.default_block_delay_s if block_delay_s is None else max(0.0, block_delay_s))
        )
        backoff_idx = 0
        retries_used = 0
        t0 = time.monotonic()

        for page in range(total_pages):
            off = page * self.page_size
            chunk = fw_data[off : off + self.page_size]
            pkt = self.build_page_frame(
                wire,
                session_id=session_id,
                page_index=page,
                total_pages=total_pages,
                chunk=chunk,
            )
            ok = False
            timeout_s = self.ack_timeout_s(page)
            for attempt in range(retries):
                if attempt > 0:
                    retries_used += 1
                    wire.drain()
                    if adaptive and backoff_idx < len(self.adaptive_backoff_s):
                        delay = max(delay, self.adaptive_backoff_s[backoff_idx])
                        backoff_idx += 1
                    time.sleep(max(delay, 0.02))
                wire.ser.write(pkt)
                deadline = time.monotonic() + timeout_s
                while True:
                    rem = deadline - time.monotonic()
                    if rem <= 0.0:
                        break
                    resp = wire.fetch_message(wait_s=min(rem, 0.05))
                    if resp is None:
                        continue
                    if self.is_page_ack(resp[0], resp[1], page):
                        ok = True
                        break
                if ok:
                    break
            if not ok:
                raise RuntimeError(f"Write failed at page {page + 1}/{total_pages}")

            if delay > 0.0:
                time.sleep(delay)

            elapsed = time.monotonic() - t0
            written = min(len(fw_data), off + len(chunk))
            rate = (written / elapsed / 1024.0) if elapsed > 0 else 0.0
            if progress_cb is not None:
                progress_cb(page + 1, total_pages, elapsed, rate, retries_used)

        self.finish(wire)
        elapsed = time.monotonic() - t0
        rate = (len(fw_data) / elapsed / 1024.0) if elapsed > 0 else 0.0
        return FlashResult(
            bootloader=info,
            bytes_written=len(fw_data),
            pages=total_pages,
            elapsed_s=elapsed,
            rate_kbs=rate,
            retries_used=retries_used,
            final_delay_ms=int(round(delay * 1000.0)),
        )
