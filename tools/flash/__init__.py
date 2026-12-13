"""Modular Farad firmware flashing suite (transport, image verification, multi-protocol engines)."""

from __future__ import annotations

from .image import (
    OBFUS_TBL,
    QUANSHENG_XOR128,
    FirmwareImage,
    check_armv6m_vectors,
    discover_default_firmware,
    load_firmware_image,
    unpack_quansheng_xor128,
)
from .protocols import PROTOCOLS, detect_bootloader, get_protocol, list_protocols
from .protocols.base import (
    BootloaderInfo,
    FlashProtocol,
    FlashResult,
    QuanshengFraming,
    crc16_x25,
    crc16_xmodem,
    xor16_inplace,
)
from .transport import BAUDRATE_DEFAULT, TcpSerial, find_port, is_tcp_port, open_port

__all__ = [
    "BAUDRATE_DEFAULT",
    "BootloaderInfo",
    "FirmwareImage",
    "FlashProtocol",
    "FlashResult",
    "OBFUS_TBL",
    "PROTOCOLS",
    "QUANSHENG_XOR128",
    "QuanshengFraming",
    "TcpSerial",
    "check_armv6m_vectors",
    "crc16_x25",
    "crc16_xmodem",
    "detect_bootloader",
    "discover_default_firmware",
    "find_port",
    "get_protocol",
    "is_tcp_port",
    "list_protocols",
    "load_firmware_image",
    "open_port",
    "unpack_quansheng_xor128",
    "xor16_inplace",
]
