"""Forensic inspector, hardware-revision detector, and safe backup/sanitizer for
Quansheng UV-K1 / UV-K5v3 / UV-K10 Pro 512-byte `/sys/calib.dat` and 2 MiB stock flash dumps.

Mirrors the hardware-safety invariants of `CalibrationBlock::sanitize_in_place()`
(`src/calib/src/lib.rs`) and the 2025 vs 2026 PCB forensic findings from `k1-teardown`.
"""

from __future__ import annotations

import base64
import json
import struct
import zlib
from dataclasses import dataclass, field

CALIB_SIZE = 512
SAFE_TX_PA_BIAS_MAX = 175
# UV-K1 / UV-K5v3: 0x010000 or 0x1E0000; UV-K10 Pro (25Q32 4 MiB): 0x020000
STOCK_FLASH_CALIB_OFFSETS = (0x010000, 0x020000, 0x1E0000)
# UV-K10 Pro factory Si4732 SSB patch range in stock 25Q32 NOR flash (15,832 B)
K10PRO_SSB_PATCH_OFFSET = 0x0A0000
K10PRO_SSB_PATCH_SIZE = 0x3DD8


@dataclass
class CalibInspection:
    pcb_revision: str  # "2025 (Rev A)", "2026 (Rev B, High-Gain LNA/PA)", or "Unknown / Erased"
    xtal_trim: int
    vhf_high_pa_avg: int
    uhf_high_pa_avg: int
    battery_curve: list[int]
    issues: list[str] = field(default_factory=list)
    source_offset: int = 0
    si4732_refclk_hz: int | None = None
    layout: str = "uv-k1"  # "uv-k1" | "uv-k10pro"

    @property
    def is_clean(self) -> bool:
        return len(self.issues) == 0


def extract_calib_block(raw: bytes) -> tuple[bytes, int]:
    """Accept either a 512 B `calib.dat` or a full Quansheng SPI flash dump (1-2 MiB).

    Returns `(calib_512_bytes, source_offset)`.
    """
    if len(raw) == CALIB_SIZE:
        return (raw, 0)
    for off in STOCK_FLASH_CALIB_OFFSETS:
        if len(raw) >= off + CALIB_SIZE:
            chunk = raw[off : off + CALIB_SIZE]
            if any(b not in (0x00, 0xFF) for b in chunk):
                return (chunk, off)
    raise ValueError(
        f"Expected 512 B calib.dat or >= 0x1E0200 stock flash dump (got {len(raw)} B)"
    )


def _check_sql_bank(buf: bytes, base: int, label: str) -> list[str]:
    issues: list[str] = []
    open_rssi = buf[base : base + 10]
    close_rssi = buf[base + 16 : base + 26]
    open_noise = buf[base + 32 : base + 42]
    close_noise = buf[base + 48 : base + 58]
    if open_rssi[0] > 0x60:
        issues.append(f"{label} squelch header clobbered (open_rssi[0]=0x{open_rssi[0]:02X})")
    for i in range(1, 10):
        if open_rssi[i] == 0xFF or close_rssi[i] >= 0xF0 or open_rssi[i] < close_rssi[i]:
            issues.append(f"{label} squelch RSSI level {i} invalid/inverted")
            break
        if i > 1 and open_rssi[i] < open_rssi[i - 1]:
            issues.append(f"{label} squelch RSSI non-monotonic at level {i}")
            break
    for i in range(1, 10):
        if open_noise[i] > 127 or close_noise[i] > 127 or open_noise[i] > close_noise[i]:
            issues.append(f"{label} squelch noise level {i} invalid/inverted")
            break
    return issues


def is_k10pro_calib_layout(calib: bytes) -> bool:
    """Detect Quansheng UV-K10 Pro (`0x020000`) 512 B factory calibration layout."""
    if len(calib) < CALIB_SIZE:
        return False
    batt = struct.unpack_from("<6H", calib, 0x118)
    if not (batt[0] >= 400 and batt[5] <= 4095 and all(batt[i] < batt[i + 1] for i in range(5))):
        return False
    for b in (2, 5):
        off = 0x0A8 + b * 16
        if calib[off + 9] > 63 or any(calib[off + k] in (0x00, 0xFF) for k in range(9)):
            return False
    return True


def convert_k10pro_to_farad_calib(raw: bytes) -> bytes:
    """Translate a 512 B UV-K10 Pro (`0x020000`) factory calibration block into Farad's canonical 512 B layout."""
    calib, _ = extract_calib_block(raw)
    out = bytearray(CALIB_SIZE)
    # 1. Expand K10 Pro linear (base, step) squelch pairs: Band 5 (UHF) -> 0x000, Band 2 (VHF) -> 0x060
    for band_idx, dst_base in ((5, 0x000), (2, 0x060)):
        pairs = calib[band_idx * 24 : band_idx * 24 + 12]
        out[dst_base + 0] = 0
        out[dst_base + 16] = 0
        out[dst_base + 32] = 127
        out[dst_base + 48] = 127
        out[dst_base + 64] = 255
        out[dst_base + 80] = 255
        for lvl in range(1, 10):
            d = lvl - 1
            for i, tbl_off in enumerate((0, 16, 32, 48, 64, 80)):
                v = (pairs[2 * i] + d * pairs[2 * i + 1]) & 0xFF
                if i in (2, 3) and v > 127:
                    v = 127
                out[dst_base + tbl_off + lvl] = v
    # 2. RSSI S-meter (4 x u16): Band 5 -> 0x0C0, Band 2 -> 0x0C8
    out[0x0C0:0x0C8] = calib[5 * 24 + 16 : 5 * 24 + 24]
    out[0x0C8:0x0D0] = calib[2 * 24 + 16 : 2 * 24 + 24]
    # 3. Per-band TX PA bias (7 x 16 B): 0x0A8..0x118 -> 0x0D0..0x140 (preserving bank[9] gain nibble)
    out[0x0D0:0x140] = calib[0x0A8:0x118]
    # 4. Battery curve (6 x u16): 0x118..0x124 -> 0x140..0x14C
    out[0x140:0x14C] = calib[0x118:0x124]
    # 5. VOX1 (0x128..0x13C), VOX0 (0x140..0x154), Mic (0x158..0x15D), XTAL (0x160..0x162)
    out[0x150:0x164] = calib[0x128:0x13C]
    out[0x168:0x17C] = calib[0x140:0x154]
    out[0x180:0x185] = calib[0x158:0x15D]
    out[0x188:0x18A] = calib[0x160:0x162]
    # 6. Si4732 REFCLK Hz (0x162..0x164) preserved at _reserved_end[0..2] (0x190..0x192)
    out[0x190:0x192] = calib[0x162:0x164]
    return bytes(out)


def inspect_calib(raw: bytes) -> CalibInspection:
    """Analyze a 512 B calibration block or stock flash dump for PCB rev & corruption."""
    calib, src_off = extract_calib_block(raw)
    if is_k10pro_calib_layout(calib):
        issues: list[str] = []
        vhf_hi = [calib[0x0A8 + 2 * 16 + 6 + k] for k in range(3)]
        uhf_hi = [calib[0x0A8 + 5 * 16 + 6 + k] for k in range(3)]
        vhf_avg = sum(vhf_hi) // 3
        uhf_avg = sum(uhf_hi) // 3
        for b in range(7):
            off = 0x0A8 + b * 16
            if calib[off + 9] > 63:
                issues.append(f"K10Pro TX PA band {b} gain nibble invalid ({calib[off + 9]})")
            for k in range(9):
                v = calib[off + k]
                if v in (0x00, 0xFF) or v > SAFE_TX_PA_BIAS_MAX:
                    issues.append(f"K10Pro TX PA bias band {b} byte {k} out-of-range (0x{v:02X})")
                    break
        xtal_trim = struct.unpack_from("<h", calib, 0x160)[0]
        if xtal_trim == -1 or abs(xtal_trim) > 1000:
            issues.append(f"XTAL trim invalid/erased ({xtal_trim})")
        refclk = struct.unpack_from("<H", calib, 0x162)[0]
        if not (31130 <= refclk <= 34406):
            issues.append(f"Si4732 REFCLK out-of-range ({refclk} Hz)")
        batt = list(struct.unpack_from("<6H", calib, 0x118))
        return CalibInspection(
            pcb_revision="UV-K10 Pro (8.0x 25Q32)",
            xtal_trim=xtal_trim,
            vhf_high_pa_avg=vhf_avg,
            uhf_high_pa_avg=uhf_avg,
            battery_curve=batt,
            issues=issues,
            source_offset=src_off,
            si4732_refclk_hz=refclk,
            layout="uv-k10pro",
        )

    issues = []
    issues.extend(_check_sql_bank(calib, 0x000, "UHF"))
    issues.extend(_check_sql_bank(calib, 0x040, "VHF"))

    # TX power bands live at 0x080..0x0F0 (7 bands x 16 B: 3 low, 3 mid, 3 high)
    vhf_hi = [calib[0x080 + 2 * 16 + 6 + k] for k in range(3)]
    uhf_hi = [calib[0x080 + 5 * 16 + 6 + k] for k in range(3)]
    vhf_avg = sum(vhf_hi) // 3
    uhf_avg = sum(uhf_hi) // 3

    for b in range(7):
        off = 0x080 + b * 16
        for k in range(9):
            v = calib[off + k]
            if v == 0xFF or v == 0x00 or v > SAFE_TX_PA_BIAS_MAX:
                issues.append(f"TX PA bias band {b} byte {k} out-of-range (0x{v:02X})")
                break

    xtal_trim = struct.unpack_from("<h", calib, 0x1F8)[0]
    if xtal_trim == -1 or abs(xtal_trim) > 1000:
        issues.append(f"XTAL trim invalid/erased ({xtal_trim})")

    batt = list(struct.unpack_from("<6H", calib, 0x140))
    if any(v == 0 or v > 4095 for v in batt) or any(batt[i] >= batt[i + 1] for i in range(5)):
        issues.append("Battery ADC curve non-monotonic or erased")

    if all(b in (0x00, 0xFF) for b in calib):
        pcb = "Unknown / Erased"
    elif uhf_avg >= 0x82:
        pcb = "2026 (Rev B, High-Gain LNA/PA)"
    elif 0x55 <= uhf_avg <= 0x81:
        pcb = "2025 (Rev A)"
    else:
        pcb = "Custom / Non-Stock"

    return CalibInspection(
        pcb_revision=pcb,
        xtal_trim=xtal_trim,
        vhf_high_pa_avg=vhf_avg,
        uhf_high_pa_avg=uhf_avg,
        battery_curve=batt,
        issues=issues,
        source_offset=src_off,
    )


def sanitize_calib_bytes(raw: bytes) -> tuple[bytes, list[str]]:
    """Repair corrupted/erased calibration fields matching `CalibrationBlock::sanitize_in_place`."""
    calib, _ = extract_calib_block(raw)
    buf = bytearray(calib)
    repairs: list[str] = []

    for base, default_open0, label in ((0x000, 0x0A, "UHF"), (0x040, 0x32, "VHF")):
        if _check_sql_bank(buf, base, label):
            buf[base] = default_open0
            buf[base + 16] = max(0, default_open0 - 3)
            prev_b = default_open0
            for i in range(1, 10):
                b = buf[base + 16 + i] if buf[base + 16 + i] < 0xF0 else min(240, 0x50 + i * 2)
                if b < prev_b:
                    b = min(245, prev_b + 2)
                prev_b = b
                buf[base + 16 + i] = b
                buf[base + i] = min(255, b + 3)
                on, cn = buf[base + 32 + i], buf[base + 48 + i]
                if on > 127 or cn > 127 or on > cn:
                    on = max(0, 62 - i * 4)
                    cn = min(127, on + 4)
                buf[base + 32 + i] = on
                buf[base + 48 + i] = cn
            repairs.append(f"Repaired {label} squelch table")

    tx_fixed = False
    for b in range(7):
        off = 0x080 + b * 16
        for idx, fallback in ((0, 50), (1, 50), (2, 50), (3, 95), (4, 95), (5, 95), (6, 130), (7, 130), (8, 130)):
            v = buf[off + idx]
            if v == 0xFF or v == 0x00 or v > SAFE_TX_PA_BIAS_MAX:
                buf[off + idx] = fallback
                tx_fixed = True
    if tx_fixed:
        repairs.append("Clamped/repaired TX PA bias tables")

    xtal_trim = struct.unpack_from("<h", buf, 0x1F8)[0]
    if xtal_trim == -1 or abs(xtal_trim) > 1000:
        struct.pack_into("<h", buf, 0x1F8, 0)
        repairs.append("Reset erased/out-of-range XTAL trim to 0")

    batt = list(struct.unpack_from("<6H", buf, 0x140))
    if any(v == 0 or v > 4095 for v in batt) or any(batt[i] >= batt[i + 1] for i in range(5)):
        struct.pack_into("<6H", buf, 0x140, 1438, 2050, 2138, 2227, 2314, 2600)
        repairs.append("Restored monotonic 2S Li-Ion battery curve")

    return (bytes(buf), repairs)


def pack_calib_backup_json(calib_512: bytes, model: str = "UV-K1") -> str:
    """Serialize a verified CRC-32 calibration backup bundle (`*.kcal.json`)."""
    calib, _ = extract_calib_block(calib_512)
    info = inspect_calib(calib)
    payload = {
        "format": "kern-calib-backup-v1",
        "model": model,
        "pcb_revision": info.pcb_revision,
        "crc32": f"{zlib.crc32(calib) & 0xFFFFFFFF:08x}",
        "issues_at_backup": info.issues,
        "calib_b64": base64.b64encode(calib).decode("ascii"),
    }
    return json.dumps(payload, indent=2) + "\n"


def extract_si4732_ssb_patch(raw_dump: bytes) -> bytes | None:
    """Extract the factory Si4732 SSB patch (`0x0A0000..0x0A3DD8`, 15,832 B) from a stock
    UV-K10 Pro SPI flash dump so it can be installed into KernFS `/sys/si4732_ssb.bin`.
    """
    end = K10PRO_SSB_PATCH_OFFSET + K10PRO_SSB_PATCH_SIZE
    if len(raw_dump) < end:
        return None
    patch = raw_dump[K10PRO_SSB_PATCH_OFFSET:end]
    # Reject erased (all 0xFF) or blank (all 0x00) regions
    if all(b == 0xFF for b in patch[:64]) or all(b == 0x00 for b in patch[:64]):
        return None
    return patch


def unpack_calib_backup_json(text: str) -> bytes:
    """Verify and unpack a `*.kcal.json` calibration backup bundle back into 512 B."""
    doc = json.loads(text)
    if doc.get("format") != "kern-calib-backup-v1":
        raise ValueError("Unsupported calibration backup format")
    raw = base64.b64decode(doc["calib_b64"])
    if len(raw) != CALIB_SIZE:
        raise ValueError(f"Invalid calibration payload length: {len(raw)}")
    expected = doc.get("crc32", "").lower()
    actual = f"{zlib.crc32(raw) & 0xFFFFFFFF:08x}"
    if expected != actual:
        raise ValueError(f"Calibration backup CRC-32 mismatch ({actual} != {expected})")
    return raw
