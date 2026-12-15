"""Quansheng UV-K10 Pro 8.0x Bootloader protocol (`0x02C0`/`0x02D8`/`0x02C1`/`0x02C2`, CRC-16/X25).

SWD-verified against 8.01.10 / 8.02.05 bootloaders:
  - 0x02D8 handshake: declared_len=24, 16-byte NUL-padded version matching BL prefix (e.g. "8.02.99")
  - 0x02C1 block write: declared_len=272, 12-byte sub-header (<IHHHH: seq, page, total, 256, 0) + 256-byte page
  - 0x02C2 ack: payload[4..7] = (page:u16, err:u8), err == 0 on success
  - Inter-block settle gap (60-80 ms) on hardware serial since BL ACKs before flash program fully settles
  - Bootloader auto-finalizes & jumps to app (0x0800_2000) after final page (no 0x05DD reboot frame)
"""

from __future__ import annotations

import struct
import time

from .base import BootloaderInfo, FlashProtocol, QuanshengFraming

MSG_HELLO = 0x02BC
MSG_HELLO_RESP = 0x02BD
MSG_PROV_WRITE = 0x02BE
MSG_PROV_RESP = 0x02BF
MSG_DEV_INFO = 0x02C0
MSG_BL_VER = 0x02D8
MSG_PROG_FW = 0x02C1
MSG_PROG_FW_RESP = 0x02C2
MSG_FLASH_READ = 0x02C3
MSG_FLASH_RRESP = 0x02C4
MSG_FLASH_WRITE = 0x02C5
MSG_FLASH_WRESP = 0x02C6


class QuanshengV8Protocol(FlashProtocol):
    id = "qs-v8"
    name = "Quansheng UV-K10 Pro (8.0x)"
    targets = ("uv-k10pro",)
    app_flash_base = 0x0800_2000
    page_size = 256
    beacon_cmd = MSG_DEV_INFO
    default_block_delay_s = 0.0
    adaptive_backoff_s = (0.004, 0.012, 0.030, 0.060)

    def parse_beacon(self, payload: bytes) -> BootloaderInfo:
        uid = payload[:16]
        ver = payload[16:].split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip()
        return BootloaderInfo(
            protocol_id=self.id,
            protocol_name=self.name,
            version=ver,
            uid=uid,
            app_flash_base=self.app_flash_base,
            page_size=self.page_size,
        )

    def handshake(self, wire: QuanshengFraming, info: BootloaderInfo) -> None:
        wire.use_x25 = True
        series = info.version[:4] if info.version.startswith("8.") and len(info.version) >= 4 else "8.01"
        ver_str = (series + ".99").encode("ascii", errors="ignore")[:15]
        ver_payload = ver_str.ljust(16, b"\x00")
        wire.send(MSG_BL_VER, ver_payload, declared_len=24)
        wire.flush()
        time.sleep(0.02 if wire.is_tcp else 0.06)
        wire.drain()

    def build_page_frame(
        self,
        wire: QuanshengFraming,
        *,
        session_id: int,
        page_index: int,
        total_pages: int,
        chunk: bytes,
    ) -> bytes:
        payload = bytearray(268)
        struct.pack_into("<IHHHH", payload, 0, session_id, page_index, total_pages, self.page_size, 0)
        payload[12 : 12 + len(chunk)] = chunk
        return wire.make_packet(MSG_PROG_FW, payload, declared_len=272)

    def is_page_ack(self, msg_type: int, payload: bytes, expected_page: int) -> bool:
        if msg_type != MSG_PROG_FW_RESP or len(payload) < 7:
            return False
        r_page, r_err = struct.unpack_from("<HB", payload, 4)
        return r_page == expected_page and r_err == 0

    def ack_timeout_s(self, page_index: int) -> float:
        # Page 0 erases 120 KiB of internal PY32F071 flash before programming
        return 6.0 if page_index == 0 else 3.0
