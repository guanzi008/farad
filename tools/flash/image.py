"""Unified firmware image loader & ARMv6-M vector validator (.xfw, raw .bin, Quansheng XOR-128/16)."""

from __future__ import annotations

import dataclasses
import glob
import os
import struct
from pathlib import Path
from typing import Any

# 16-byte Quansheng UART/USB wire obfuscation key
OBFUS_TBL: bytes = bytes((
    0x16, 0x6C, 0x14, 0xE6, 0x2E, 0x91, 0x0D, 0x40,
    0x21, 0x35, 0xD5, 0x40, 0x13, 0x03, 0xE9, 0x80,
))

# 128-byte Quansheng official publish container XOR mask (K10PRO_ENG_v8.02.xx_publish.bin)
QUANSHENG_XOR128: bytes = bytes.fromhex(
    "4722c0525d574894b16060db6fe34c7cd84ad68b30ec25e04cd9007fbfe35405"
    "e93a976bb06e0cfbb11ae2c9c15647e9baf142b6675f0f96f7c93c841b26e14e"
    "3b6f66e6a06ab0bfc6a5703aba189e271a535b71b1941e18f2d6810222fd5a28"
    "91dbba5d64c6fe86839c501c730311d6af30f42c77b27dbb3f29285722d6928b"
)


@dataclasses.dataclass(frozen=True)
class FirmwareImage:
    path: Path
    data: bytes
    format: str
    target_slug: str | None
    version: str
    initial_sp: int
    reset_vector: int
    expected_base: int | None
    summary: str


def check_armv6m_vectors(raw: bytes) -> tuple[bool, int, int, int | None]:
    """Validate Cortex-M0+ vector table and infer linked flash base (`0x0800_2000` vs `0x0800_2800`)."""
    if len(raw) < 8:
        return False, 0, 0, None
    sp, reset = struct.unpack_from("<II", raw, 0)
    sp_ok = (0x2000_0000 <= sp <= 0x2001_0000) and (sp % 4 == 0)
    reset_ok = (reset & 1 == 1) and (0x0800_0000 <= reset < 0x0804_0000)
    if not (sp_ok and reset_ok):
        return False, sp, reset, None
    if 0x0800_2000 <= reset < 0x0800_2800:
        base = 0x0800_2000
    elif reset >= 0x0800_2800:
        base = 0x0800_2800
    else:
        base = 0x0800_0000
    return True, sp, reset, base


def unpack_quansheng_xor128(data: bytes) -> tuple[bytes, str] | None:
    """Unpack an official Quansheng XOR-128 publish container (`VER_POS = 0x2000`, trailing CRC-16/XMODEM)."""
    if len(data) < 0x2012:
        return None
    buf = bytes(b ^ QUANSHENG_XOR128[i & 0x7F] for i, b in enumerate(data[:-2]))
    ver = buf[0x2000:0x2010].split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip()
    raw = buf[:0x2000] + buf[0x2010:]
    ok, _, _, _ = check_armv6m_vectors(raw)
    return (raw, ver) if ok else None


def discover_default_firmware() -> Path | None:
    """Auto-discover the most recently built firmware artifact in `target/dist`, `target/`, or `dist/`."""
    xfws = sorted(
        glob.glob("target/dist/*.xfw") + glob.glob("target/*.xfw") + glob.glob("dist/*.xfw"),
        key=os.path.getmtime,
        reverse=True,
    )
    if xfws:
        return Path(xfws[0])

    qs_bins = sorted(glob.glob("target/dist/*.qs.bin"), key=os.path.getmtime, reverse=True)
    for cand in qs_bins + [
        "target/firmware_packed.bin",
        "target/firmware.bin",
        "firmware_packed.bin",
        "firmware.bin",
    ]:
        if os.path.isfile(cand):
            return Path(cand)

    bins = sorted(glob.glob("build/*.bin") + glob.glob("target/*.bin"), key=os.path.getmtime, reverse=True)
    for b in bins:
        if not b.endswith("packed.bin") and os.path.isfile(b):
            return Path(b)
    return None


def load_firmware_image(
    file_path: str | Path,
    *,
    target: str | None = None,
    mac_key: str | None = None,
    lms_pubkey: str | None = None,
    decrypt_key: str | None = None,
) -> FirmwareImage:
    """Load, verify, and normalize a `.xfw`, raw `.bin`, Quansheng XOR-128, or XOR-16 packed image."""
    p = Path(file_path)
    if not p.is_file():
        raise FileNotFoundError(f"Firmware file not found: {p}")

    raw_bytes = p.read_bytes()
    if p.suffix.lower() == ".xfw" or raw_bytes[:8] == b"\x89XFW\r\n\x1a\n":
        import xfw

        fw_bytes, tgt, parsed = xfw.select_firmware_for_target(
            str(p),
            target_slug=target,
            mac_key=xfw._parse_hex_key(mac_key, 16),
            lms_pubkey=xfw._parse_hex_key(lms_pubkey, 32),
            decrypt_key=xfw._parse_hex_key(decrypt_key, 16),
        )
        ok, sp, reset, base = check_armv6m_vectors(fw_bytes)
        ver = xfw.format_semver(parsed.fw_version)
        summary = (
            f"Verified .xfw v{ver} (target={tgt.slug}, sec_cnt={parsed.sec_cnt}, "
            f"ascon={parsed.root_digest.hex()[:12]}..)"
        )
        return FirmwareImage(
            path=p,
            data=fw_bytes,
            format="XFW",
            target_slug=tgt.slug,
            version=ver,
            initial_sp=sp,
            reset_vector=reset,
            expected_base=base if ok else None,
            summary=summary,
        )

    ok, sp, reset, base = check_armv6m_vectors(raw_bytes)
    fmt = "Raw BIN"
    ver = p.stem
    slug: str | None = target
    data = raw_bytes

    if not ok:
        unpacked = unpack_quansheng_xor128(raw_bytes)
        if unpacked is not None:
            data, ver = unpacked
            ok, sp, reset, base = check_armv6m_vectors(data)
            fmt = "Quansheng XOR-128"
            if ver.startswith(("8.01", "8.02")):
                slug = slug or "uv-k10pro"
        elif p.name.endswith(("packed.bin", ".qs.bin")) or len(raw_bytes) >= 16:
            deobf = bytes(b ^ OBFUS_TBL[i & 0x0F] for i, b in enumerate(raw_bytes))
            ok2, sp2, reset2, base2 = check_armv6m_vectors(deobf)
            if ok2:
                data, ok, sp, reset, base = deobf, ok2, sp2, reset2, base2
                fmt = "Packed BIN (XOR-16)"

    if slug is None and base == 0x0800_2000:
        slug = "uv-k10pro"
    elif slug is None and base == 0x0800_2800:
        slug = "uv-k1"

    return FirmwareImage(
        path=p,
        data=data,
        format=fmt,
        target_slug=slug,
        version=ver,
        initial_sp=sp,
        reset_vector=reset,
        expected_base=base if ok else None,
        summary=f"{fmt} · {p.name} ({len(data) / 1024:.1f} KB)",
    )
