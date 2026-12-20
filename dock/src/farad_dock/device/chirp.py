"""Bidirectional CHIRP / RepeaterBook CSV <-> KernFS `/user/channels.ch` converter.

Matches the canonical 16-byte `TableHeader` (`CHAN`) and 64-byte naturally aligned
`ChannelRecord` (`src/kernel/src/service/radio/record.rs`) bit-for-bit, including
IEEE CRC-32 header sealing and CRC-16/CCITT-FALSE per-record integrity checks.
"""

from __future__ import annotations

import csv
import io
import struct
import zlib
from dataclasses import dataclass, field

TABLE_ID_CHANNELS = b"CHAN"
TABLE_HEADER_SIZE = 16
CHANNEL_RECORD_SIZE = 64
CHANNEL_STRIDE_SHIFT = 6  # 1 << 6 == 64 B

# ChannelRecord.flags bitmask (src/kernel/src/service/radio/record.rs)
FLAG_BUSY_LOCKOUT = 1 << 0
FLAG_SCAN_SKIP = 1 << 1
FLAG_REVERSE = 1 << 2
FLAG_PRIORITY_1 = 1 << 3
FLAG_PRIORITY_2 = 1 << 4
FLAG_TX_INHIBIT = 1 << 5
FLAG_WIDE_FILTER = 1 << 13

# ModulationMode discriminants (src/kernel/src/service/radio/modulation.rs)
MOD_FM = 0
MOD_AM = 1
MOD_AMB = 2
MOD_USB = 3
MOD_DSB = 4
MOD_CW = 5

SUBAUDIBLE_DCS_FLAG = 0x8000
SUBAUDIBLE_DCS_INV_FLAG = 0x4000
SUBAUDIBLE_VALUE_MASK = 0x3FFF

# Exact #[repr(C)] layout of ChannelRecord (64 B, crc16 at 0x3E)
_REC_STRUCT = struct.Struct("<IIHHBBHHHHHHHB9B16s8sH")
assert _REC_STRUCT.size == CHANNEL_RECORD_SIZE

_HDR_STRUCT = struct.Struct("<4sBBHHHI")
assert _HDR_STRUCT.size == TABLE_HEADER_SIZE

CHIRP_COLUMNS = [
    "Location",
    "Name",
    "Frequency",
    "Duplex",
    "Offset",
    "Tone",
    "rToneFreq",
    "cToneFreq",
    "DtcsCode",
    "DtcsPolarity",
    "RxDtcsCode",
    "CrossMode",
    "Mode",
    "TStep",
    "Skip",
    "Power",
    "Comment",
]


def crc16_ccitt(data: bytes) -> int:
    """CRC-16/CCITT-FALSE matching `crypto::crc::CrcEngine::crc16_ccitt`."""
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            if crc & 0x8000:
                crc = ((crc << 1) ^ 0x1021) & 0xFFFF
            else:
                crc = (crc << 1) & 0xFFFF
    return crc


def crc32_ieee(data: bytes) -> int:
    return zlib.crc32(data) & 0xFFFFFFFF


def encode_ctcss(hz: float) -> int:
    deci = int(round(hz * 10.0))
    if deci <= 0:
        return 0
    return deci & SUBAUDIBLE_VALUE_MASK


def encode_dcs(code: int, inverted: bool = False) -> int:
    if code <= 0:
        return 0
    # Store octal code integer matching Rust `0o023` (convert decimal digits like 23 -> 0o023)
    raw = int(f"{code:03d}", 8) & 0x03FF
    flags = SUBAUDIBLE_DCS_FLAG | (SUBAUDIBLE_DCS_INV_FLAG if inverted else 0)
    return flags | raw


def decode_subaudible(raw: int) -> tuple[str, float | int, bool]:
    """Decode 16-bit `ChannelRecord` subaudible word into `(kind, value, inverted)`.

    `kind` is `"none"`, `"ctcss"` (value in Hz float), or `"dcs"` (value as decimal-octal int e.g. 23).
    """
    if raw == 0:
        return ("none", 0, False)
    if raw & SUBAUDIBLE_DCS_FLAG:
        code_oct = int(f"{raw & 0x03FF:03o}")
        inv = bool(raw & SUBAUDIBLE_DCS_INV_FLAG)
        return ("dcs", code_oct, inv)
    return ("ctcss", (raw & SUBAUDIBLE_VALUE_MASK) / 10.0, False)


@dataclass
class ChannelEntry:
    location: int
    name: str
    rx_hz: int
    tx_hz: int
    step_hz: int = 12_500
    bandwidth_hz: int = 12_500
    modulation: int = MOD_FM
    squelch_level: int = 4
    rx_subaudible: int = 0
    tx_subaudible: int = 0
    zone_mask: int = 0x0001
    flags: int = 0
    power_mw: int = 5000

    def to_bytes(self) -> bytes:
        nm = self.name.encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
        step_x10 = max(1, min(65535, self.step_hz // 10))
        bw_50 = max(1, min(65535, self.bandwidth_hz // 50))
        body = _REC_STRUCT.pack(
            self.rx_hz & 0xFFFFFFFF,
            self.tx_hz & 0xFFFFFFFF,
            step_x10,
            bw_50,
            self.modulation & 0xFF,
            self.squelch_level & 0xFF,
            self.rx_subaudible & 0xFFFF,
            self.tx_subaudible & 0xFFFF,
            self.zone_mask & 0xFFFF,
            self.flags & 0xFFFF,
            self.power_mw & 0xFFFF,
            0,  # proto_ref
            self.location & 0xFFFF,  # uid
            0,  # proto
            0, 0, 0, 0, 0, 1, 0, 0, 0,  # audio block (ste=Tone55Hz=1)
            nm,
            b"\x00" * 8,  # user_tag
            0,  # placeholder crc
        )
        crc = crc16_ccitt(body[:0x3E])
        return body[:0x3E] + struct.pack("<H", crc)

    @classmethod
    def from_bytes(cls, data: bytes, index: int = 0) -> "ChannelEntry":
        if len(data) != CHANNEL_RECORD_SIZE:
            raise ValueError(f"Expected {CHANNEL_RECORD_SIZE} B channel record, got {len(data)}")
        fields = _REC_STRUCT.unpack(data)
        rx_hz, tx_hz, step_x10, bw_50, mod, sql, rx_sub, tx_sub, zmask, flags, pwr = fields[:11]
        uid = fields[12]
        name_raw = fields[23]
        stored_crc = fields[25]
        if stored_crc != 0 and stored_crc != crc16_ccitt(data[:0x3E]):
            raise ValueError(f"Channel #{index} CRC-16 mismatch")
        name = name_raw.split(b"\x00", 1)[0].decode("ascii", errors="ignore")
        return cls(
            location=uid if uid else index,
            name=name,
            rx_hz=rx_hz,
            tx_hz=tx_hz if tx_hz else rx_hz,
            step_hz=max(100, step_x10 * 10),
            bandwidth_hz=max(2500, bw_50 * 50),
            modulation=mod,
            squelch_level=sql,
            rx_subaudible=rx_sub,
            tx_subaudible=tx_sub,
            zone_mask=zmask,
            flags=flags,
            power_mw=pwr if pwr else 5000,
        )


@dataclass
class ChirpImportResult:
    table_bytes: bytes
    channels: list[ChannelEntry]
    warnings: list[str] = field(default_factory=list)
    skipped: int = 0


def encode_channels_table(channels: list[ChannelEntry]) -> bytes:
    """Pack a list of `ChannelEntry` objects into a sealed `/user/channels.ch` binary table."""
    count = min(len(channels), 0xFFFF)
    hdr_body = struct.pack(
        "<4sBBHHH",
        TABLE_ID_CHANNELS,
        1,
        CHANNEL_STRIDE_SHIFT,
        0,
        count,
        count,
    )
    hdr = hdr_body + struct.pack("<I", crc32_ieee(hdr_body))
    buf = bytearray(hdr)
    for ch in channels[:count]:
        buf.extend(ch.to_bytes())
    return bytes(buf)


def decode_channels_table(data: bytes) -> list[ChannelEntry]:
    """Decode and validate a `/user/channels.ch` binary table."""
    if len(data) < TABLE_HEADER_SIZE:
        raise ValueError("Truncated channels.ch header")
    ident, _ver, stride_shift, _flags, _cap, count, stored_crc = _HDR_STRUCT.unpack_from(data, 0)
    if ident != TABLE_ID_CHANNELS:
        raise ValueError(f"Invalid table FourCC: {ident!r} (expected b'CHAN')")
    if stride_shift != CHANNEL_STRIDE_SHIFT:
        raise ValueError(f"Unexpected channel stride shift {stride_shift} (expected 6)")
    if stored_crc != crc32_ieee(data[:12]):
        raise ValueError("TableHeader CRC-32 mismatch")
    out: list[ChannelEntry] = []
    max_records = (len(data) - TABLE_HEADER_SIZE) // CHANNEL_RECORD_SIZE
    for i in range(min(count, max_records)):
        off = TABLE_HEADER_SIZE + (i << CHANNEL_STRIDE_SHIFT)
        rec = data[off : off + CHANNEL_RECORD_SIZE]
        if any(rec):
            out.append(ChannelEntry.from_bytes(rec, index=i))
    return out


def _parse_power_mw(raw: str) -> int:
    s = raw.strip().lower()
    if not s or s in ("high", "hi", "h"):
        return 5000
    if s in ("mid", "med", "medium", "m"):
        return 2500
    if s in ("low", "lo", "l"):
        return 1000
    if s.endswith("w"):
        try:
            watts = float(s[:-1].strip())
            if watts <= 1.5:
                return 1000
            if watts <= 3.5:
                return 2500
            return 5000
        except ValueError:
            pass
    return 5000


def _parse_mode(raw: str) -> tuple[int, int, int]:
    """Return `(modulation, bandwidth_hz, extra_flags)` from a CHIRP Mode string."""
    m = raw.strip().upper()
    if m in ("NFM", "FMN"):
        return (MOD_FM, 12_500, 0)
    if m in ("FM", "WFM"):
        return (MOD_FM, 25_000, FLAG_WIDE_FILTER)
    if m == "NAM":
        return (MOD_AM, 12_500, 0)
    if m == "AM":
        return (MOD_AM, 25_000, FLAG_WIDE_FILTER)
    if m in ("USB", "LSB", "SSB"):
        return (MOD_USB, 6_250, 0)
    if m == "CW":
        return (MOD_CW, 6_250, 0)
    return (MOD_FM, 12_500, 0)


def _parse_tones(row: dict[str, str]) -> tuple[int, int]:
    """Parse CHIRP Tone / rToneFreq / cToneFreq / DtcsCode / DtcsPolarity / CrossMode."""
    tone_mode = (row.get("Tone") or "").strip()
    if not tone_mode:
        return (0, 0)

    def _f(key: str, default: float = 88.5) -> float:
        try:
            return float((row.get(key) or "").strip())
        except ValueError:
            return default

    def _i(key: str, default: int = 23) -> int:
        try:
            return int((row.get(key) or "").strip(), 10)
        except ValueError:
            return default

    pol = (row.get("DtcsPolarity") or "NN").strip().upper().ljust(2, "N")
    tx_inv = pol[0] == "R"
    rx_inv = pol[1] == "R"

    if tone_mode == "Tone":
        return (0, encode_ctcss(_f("rToneFreq")))
    if tone_mode == "TSQL":
        c = encode_ctcss(_f("cToneFreq", _f("rToneFreq")))
        return (c, c)
    if tone_mode == "DTCS":
        code = _i("DtcsCode")
        return (encode_dcs(code, rx_inv), encode_dcs(code, tx_inv))
    if tone_mode == "Cross":
        cross = (row.get("CrossMode") or "Tone->Tone").strip()
        tx_part, _, rx_part = cross.partition("->")
        tx_sub = 0
        rx_sub = 0
        if tx_part == "Tone":
            tx_sub = encode_ctcss(_f("rToneFreq"))
        elif tx_part == "DTCS":
            tx_sub = encode_dcs(_i("DtcsCode"), tx_inv)
        if rx_part == "Tone":
            rx_sub = encode_ctcss(_f("cToneFreq", _f("rToneFreq")))
        elif rx_part == "DTCS":
            rx_code = _i("RxDtcsCode", _i("DtcsCode"))
            rx_sub = encode_dcs(rx_code, rx_inv)
        return (rx_sub, tx_sub)
    return (0, 0)


def import_chirp_csv(csv_text: str) -> ChirpImportResult:
    """Import a CHIRP `.csv` file into a sealed KernFS `/user/channels.ch` binary table."""
    reader = csv.DictReader(io.StringIO(csv_text.lstrip("\ufeff")))
    channels: list[ChannelEntry] = []
    warnings: list[str] = []
    skipped = 0

    for row_num, raw_row in enumerate(reader, start=2):
        # Normalize keys in case of whitespace
        row = {(k or "").strip(): (v or "").strip() for k, v in raw_row.items()}
        freq_s = row.get("Frequency") or ""
        if not freq_s:
            skipped += 1
            continue
        try:
            rx_hz = int(round(float(freq_s) * 1_000_000.0))
        except ValueError:
            warnings.append(f"Row {row_num}: invalid frequency {freq_s!r}")
            skipped += 1
            continue
        if rx_hz < 18_000_000 or rx_hz > 1_300_000_000:
            warnings.append(f"Row {row_num}: {rx_hz / 1e6:.4f} MHz outside 18-1300 MHz range")
            skipped += 1
            continue

        duplex = row.get("Duplex", "")
        try:
            offset_hz = int(round(float(row.get("Offset") or "0") * 1_000_000.0))
        except ValueError:
            offset_hz = 0

        flags = 0
        if duplex == "+":
            tx_hz = rx_hz + offset_hz
        elif duplex == "-":
            tx_hz = max(0, rx_hz - offset_hz)
        elif duplex.lower() == "split":
            tx_hz = offset_hz if offset_hz >= 18_000_000 else rx_hz
        elif duplex.lower() == "off":
            tx_hz = rx_hz
            flags |= FLAG_TX_INHIBIT
        else:
            tx_hz = rx_hz

        mod, bw_hz, mode_flags = _parse_mode(row.get("Mode", "FM"))
        flags |= mode_flags
        if row.get("Skip", "").upper() == "S":
            flags |= FLAG_SCAN_SKIP

        try:
            step_hz = int(round(float(row.get("TStep") or "12.5") * 1000.0))
        except ValueError:
            step_hz = 12_500

        rx_sub, tx_sub = _parse_tones(row)
        try:
            loc = int(row.get("Location") or len(channels))
        except ValueError:
            loc = len(channels)
        name = (row.get("Name") or f"CH {loc}")[:16]

        channels.append(
            ChannelEntry(
                location=loc,
                name=name,
                rx_hz=rx_hz,
                tx_hz=tx_hz,
                step_hz=step_hz,
                bandwidth_hz=bw_hz,
                modulation=mod,
                rx_subaudible=rx_sub,
                tx_subaudible=tx_sub,
                flags=flags,
                power_mw=_parse_power_mw(row.get("Power", "5.0W")),
            )
        )

    return ChirpImportResult(
        table_bytes=encode_channels_table(channels),
        channels=channels,
        warnings=warnings,
        skipped=skipped,
    )


def export_chirp_csv(table_bytes: bytes) -> str:
    """Export a KernFS `/user/channels.ch` binary table to standard CHIRP `.csv`."""
    channels = decode_channels_table(table_bytes)
    buf = io.StringIO()
    writer = csv.writer(buf, lineterminator="\n")
    writer.writerow(CHIRP_COLUMNS)

    for idx, ch in enumerate(channels):
        rx_mhz = f"{ch.rx_hz / 1_000_000.0:.6f}"
        if ch.flags & FLAG_TX_INHIBIT:
            duplex, offset = "off", "0.000000"
        elif ch.tx_hz == ch.rx_hz:
            duplex, offset = "", "0.000000"
        else:
            diff = ch.tx_hz - ch.rx_hz
            if abs(diff) <= 15_000_000:
                duplex = "+" if diff > 0 else "-"
                offset = f"{abs(diff) / 1_000_000.0:.6f}"
            else:
                duplex = "split"
                offset = f"{ch.tx_hz / 1_000_000.0:.6f}"

        rx_k, rx_v, rx_inv = decode_subaudible(ch.rx_subaudible)
        tx_k, tx_v, tx_inv = decode_subaudible(ch.tx_subaudible)
        tone = ""
        rtone = "88.5"
        ctone = "88.5"
        dtcs = "023"
        rx_dtcs = "023"
        pol = ("R" if tx_inv else "N") + ("R" if rx_inv else "N")
        cross = "Tone->Tone"

        if tx_k == "ctcss" and rx_k == "none":
            tone, rtone = "Tone", f"{tx_v:.1f}"
        elif tx_k == "ctcss" and rx_k == "ctcss" and abs(float(tx_v) - float(rx_v)) < 0.05:
            tone, rtone, ctone = "TSQL", f"{tx_v:.1f}", f"{rx_v:.1f}"
        elif tx_k == "dcs" and rx_k == "dcs" and tx_v == rx_v:
            tone, dtcs, rx_dtcs = "DTCS", f"{int(tx_v):03d}", f"{int(rx_v):03d}"
        elif tx_k != "none" or rx_k != "none":
            tone = "Cross"
            tx_s = "Tone" if tx_k == "ctcss" else ("DTCS" if tx_k == "dcs" else "")
            rx_s = "Tone" if rx_k == "ctcss" else ("DTCS" if rx_k == "dcs" else "")
            cross = f"{tx_s}->{rx_s}"
            if tx_k == "ctcss":
                rtone = f"{tx_v:.1f}"
            elif tx_k == "dcs":
                dtcs = f"{int(tx_v):03d}"
            if rx_k == "ctcss":
                ctone = f"{rx_v:.1f}"
            elif rx_k == "dcs":
                rx_dtcs = f"{int(rx_v):03d}"

        if ch.modulation == MOD_AM:
            mode = "AM" if (ch.flags & FLAG_WIDE_FILTER) or ch.bandwidth_hz >= 20_000 else "NAM"
        elif ch.modulation == MOD_USB:
            mode = "USB"
        elif ch.modulation == MOD_CW:
            mode = "CW"
        else:
            mode = "FM" if (ch.flags & FLAG_WIDE_FILTER) or ch.bandwidth_hz >= 20_000 else "NFM"

        power = "1.0W" if ch.power_mw <= 1500 else ("2.5W" if ch.power_mw <= 3500 else "5.0W")
        skip = "S" if (ch.flags & FLAG_SCAN_SKIP) else ""
        writer.writerow([
            ch.location if ch.location else idx,
            ch.name,
            rx_mhz,
            duplex,
            offset,
            tone,
            rtone,
            ctone,
            dtcs,
            pol,
            rx_dtcs,
            cross,
            mode,
            f"{ch.step_hz / 1000.0:.2f}",
            skip,
            power,
            "",
        ])

    return buf.getvalue()
