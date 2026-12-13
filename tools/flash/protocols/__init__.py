"""Protocol registry and automatic bootloader beacon detector."""

from __future__ import annotations

import time
from typing import Callable

from .base import BootloaderInfo, FlashProtocol, QuanshengFraming
from .quansheng_v7 import QuanshengV7Protocol
from .quansheng_v8 import QuanshengV8Protocol

PROTOCOLS: dict[str, FlashProtocol] = {
    "qs-v7": QuanshengV7Protocol(),
    "qs-v8": QuanshengV8Protocol(),
}

_BEACON_MAP: dict[int, FlashProtocol] = {p.beacon_cmd: p for p in PROTOCOLS.values()}


def get_protocol(protocol_id: str) -> FlashProtocol:
    if protocol_id not in PROTOCOLS:
        raise ValueError(f"Unknown protocol '{protocol_id}'. Available: {', '.join(PROTOCOLS)}")
    return PROTOCOLS[protocol_id]


def list_protocols() -> list[FlashProtocol]:
    return list(PROTOCOLS.values())


def detect_bootloader(
    wire: QuanshengFraming,
    *,
    protocol_id: str | None = None,
    timeout_s: float = 15.0,
    required_beacons: int = 2,
    on_wait: Callable[[float], None] | None = None,
) -> tuple[FlashProtocol, BootloaderInfo]:
    """Wait for and classify a connected radio bootloader beacon using event-driven RX."""
    allowed = {get_protocol(protocol_id).beacon_cmd: get_protocol(protocol_id)} if protocol_id else _BEACON_MAP
    start = time.monotonic()
    last_ts = 0.0
    acc = 0
    matched_proto: FlashProtocol | None = None
    needed = 1 if wire.is_tcp else max(1, required_beacons)

    while True:
        elapsed = time.monotonic() - start
        if elapsed >= timeout_s:
            break
        msg = wire.fetch_message(wait_s=min(0.05, timeout_s - elapsed))
        if msg is None:
            if on_wait is not None:
                on_wait(time.monotonic() - start)
            continue

        m_type, payload = msg
        proto = allowed.get(m_type)
        if proto is None:
            continue

        now = time.monotonic()
        dt_ms = (now - last_ts) * 1000.0 if last_ts > 0 else 100.0
        last_ts = now
        if matched_proto is proto and (5.0 <= dt_ms <= 1000.0):
            acc += 1
        else:
            matched_proto = proto
            acc = 1
        if acc >= needed:
            return proto, proto.parse_beacon(payload)

    raise TimeoutError("Bootloader not found (hold PTT while turning radio ON)")
