"""Shared framing, C-accelerated CRCs/XOR, pre-built page frames, and abstract FlashProtocol contract."""

from __future__ import annotations

import abc
import binascii
import dataclasses
import functools
import struct
import time
from typing import Any, Callable

from ..image import OBFUS_TBL
from ..transport import is_tcp_port, read_available, wait_readable


def _build_x25_table() -> tuple[int, ...]:
    tbl = []
    for i in range(256):
        c = i
        for _ in range(8):
            c = (c >> 1) ^ 0x8408 if (c & 1) else (c >> 1)
        tbl.append(c)
    return tuple(tbl)


_CRC_X25_TBL = _build_x25_table()


def crc16_xmodem(data: bytes | bytearray | memoryview) -> int:
    """C-speed CRC-16/XMODEM (poly=0x1021, init=0x0000) via stdlib `binascii.crc_hqx`."""
    return binascii.crc_hqx(data, 0) & 0xFFFF


def crc16_x25(data: bytes | bytearray | memoryview) -> int:
    """256-entry lookup-table CRC-16/X25 (poly=0x8408 reflected, init=0xFFFF, xorout=0xFFFF)."""
    crc = 0xFFFF
    tbl = _CRC_X25_TBL
    for b in data:
        crc = (crc >> 8) ^ tbl[(crc ^ b) & 0xFF]
    return (~crc) & 0xFFFF


@functools.lru_cache(maxsize=32)
def _xor16_mask_int(length: int) -> int:
    reps = (length + 15) // 16
    mask_bytes = (OBFUS_TBL * reps)[:length]
    return int.from_bytes(mask_bytes, "little")


def xor16_bytes(data: bytes | bytearray | memoryview) -> bytes:
    """C-speed 16-byte repeating XOR via big-int XOR (30-40x faster than Python byte loops)."""
    n = len(data)
    if n == 0:
        return b""
    return (int.from_bytes(data, "little") ^ _xor16_mask_int(n)).to_bytes(n, "little")


def xor16_inplace(buf: bytearray) -> None:
    """In-place 16-byte repeating XOR using C-speed big-int XOR."""
    n = len(buf)
    if n == 0:
        return
    buf[:] = (int.from_bytes(buf, "little") ^ _xor16_mask_int(n)).to_bytes(n, "little")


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
        self.last_rx_crc_strict = False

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
    ) -> bytes:
        dlen = len(payload) if declared_len is None else declared_len
        body_len = 4 + len(payload)
        padded_len = body_len + (body_len & 1)
        raw = bytearray(padded_len + 2)
        struct.pack_into("<HH", raw, 0, msg_type, dlen)
        raw[4:body_len] = payload
        crc = self.crc16(memoryview(raw)[:padded_len])
        struct.pack_into("<H", raw, padded_len, crc)
        obf = xor16_bytes(raw) if use_xor else bytes(raw)
        return struct.pack("<HH", 0xCDAB, padded_len) + obf + b"\xDC\xBA"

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

    def flush(self) -> None:
        fn = getattr(self.ser, "flush", None)
        if callable(fn):
            try:
                fn()
            except OSError:
                pass

    def fetch_message(self, wait_s: float = 0.0) -> tuple[int, bytes] | None:
        ready = False
        if wait_s > 0.0 and len(self.rx_buffer) < 8:
            ready = wait_readable(self.ser, wait_s)

        try:
            chunk = read_available(self.ser, 4096, already_readable=ready)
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

            raw_crc = struct.unpack_from("<H", buf, full_size - 4)[0]
            enc = xor16_bytes(memoryview(buf)[4 : full_size - 2])
            del buf[:full_size]
            if len(enc) < 6:
                continue

            body = memoryview(enc)[:-2]
            rx_crc = struct.unpack_from("<H", enc, len(enc) - 2)[0]
            # Quansheng bootloaders may send raw wire 0xFFFF placeholder CRC (before XOR-16)
            # or post-XOR 0xFFFF; otherwise verify strictly against X25 / XMODEM.
            if raw_crc == 0xFFFF or rx_crc == 0xFFFF:
                self.last_rx_crc_strict = False
            elif rx_crc == crc16_x25(body) or rx_crc == crc16_xmodem(body):
                self.last_rx_crc_strict = True
            else:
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
    adaptive_backoff_s: tuple[float, ...] = (0.004, 0.012, 0.030, 0.060)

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
    ) -> bytes:
        """Build the wire frame for programming a single page."""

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
        """Execute handshake + zero-allocation pre-built frame ACK-locked programming + finalize."""
        self.handshake(wire, info)
        page_sz = self.page_size
        total_pages = max(1, (len(fw_data) + page_sz - 1) // page_sz)
        session_id = (int(time.time()) & 0x7FFF_FFFF) or 1

        # Pre-encode all wire frames upfront (< 2 ms for 128 KiB) so the ACK -> TX turnaround
        # has zero Python allocation, struct packing, CRC, or XOR overhead.
        frames = [
            self.build_page_frame(
                wire,
                session_id=session_id,
                page_index=page,
                total_pages=total_pages,
                chunk=fw_data[page * page_sz : (page + 1) * page_sz],
            )
            for page in range(total_pages)
        ]

        adaptive = (block_delay_s is None) and not wire.is_tcp
        delay = (
            0.0
            if wire.is_tcp
            else (self.default_block_delay_s if block_delay_s is None else max(0.0, block_delay_s))
        )
        backoff_idx = 0
        retries_used = 0
        write_fn = wire.ser.write
        fetch_fn = wire.fetch_message
        is_ack_fn = self.is_page_ack
        mono = time.monotonic
        t0 = mono()

        for page, pkt in enumerate(frames):
            ok = False
            timeout_s = self.ack_timeout_s(page)
            for attempt in range(retries):
                if attempt > 0:
                    retries_used += 1
                    wire.drain()
                    if adaptive and backoff_idx < len(self.adaptive_backoff_s):
                        delay = max(delay, self.adaptive_backoff_s[backoff_idx])
                        backoff_idx += 1
                    time.sleep(max(delay, 0.015))
                write_fn(pkt)
                deadline = mono() + timeout_s
                while True:
                    rem = deadline - mono()
                    if rem <= 0.0:
                        break
                    resp = fetch_fn(min(rem, 0.05))
                    if resp is None:
                        continue
                    if is_ack_fn(resp[0], resp[1], page):
                        ok = True
                        break
                if ok:
                    break
            if not ok:
                raise RuntimeError(f"Write failed at page {page + 1}/{total_pages}")

            if delay > 0.0:
                time.sleep(delay)

            if progress_cb is not None:
                elapsed = mono() - t0
                written = min(len(fw_data), (page + 1) * page_sz)
                rate = (written / elapsed / 1024.0) if elapsed > 0.0 else 0.0
                progress_cb(page + 1, total_pages, elapsed, rate, retries_used)

        self.finish(wire)
        elapsed = mono() - t0
        rate = (len(fw_data) / elapsed / 1024.0) if elapsed > 0.0 else 0.0
        return FlashResult(
            bootloader=info,
            bytes_written=len(fw_data),
            pages=total_pages,
            elapsed_s=elapsed,
            rate_kbs=rate,
            retries_used=retries_used,
            final_delay_ms=int(round(delay * 1000.0)),
        )
