"""Quansheng UV-K1 / UV-K5v3 7.0x Bootloader protocol (`0x0518`/`0x0530`/`0x0519`/`0x051A`/`0x05DD`, CRC-16/XMODEM)."""

from __future__ import annotations

import struct
import time

from .base import BootloaderInfo, FlashProtocol, QuanshengFraming

MSG_DEV_INFO = 0x0518
MSG_BL_VER = 0x0530
MSG_PROG_FW = 0x0519
MSG_PROG_FW_RESP = 0x051A
MSG_REBOOT = 0x05DD


class QuanshengV7Protocol(FlashProtocol):
    id = "qs-v7"
    name = "Quansheng UV-K1 / K5v3 (7.0x)"
    targets = ("uv-k1", "uv-k5v3", "uv-k6")
    app_flash_base = 0x0800_2800
    page_size = 256
    beacon_cmd = MSG_DEV_INFO
    default_block_delay_s = 0.0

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
        wire.use_x25 = False
        ver_payload = info.version[:4].encode("ascii", errors="ignore")
        wire.send(MSG_BL_VER, ver_payload)
        wire.flush()
        time.sleep(0.02 if wire.is_tcp else 0.05)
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
        struct.pack_into("<IHH", payload, 0, session_id, page_index, total_pages)
        payload[12 : 12 + len(chunk)] = chunk
        return wire.make_packet(MSG_PROG_FW, payload)

    def is_page_ack(self, msg_type: int, payload: bytes, expected_page: int) -> bool:
        if msg_type != MSG_PROG_FW_RESP or len(payload) < 8:
            return False
        r_page, r_err = struct.unpack_from("<HH", payload, 4)
        return r_page == expected_page and r_err == 0

    def finish(self, wire: QuanshengFraming) -> None:
        wire.send(MSG_REBOOT)
        time.sleep(0.05)
