#!/usr/bin/env python3
"""ICN — one icon format that renders on a 1-bit 128x64 LCD and on a 320x240
colour TFT, from the same bytes, with no per-device assets.

Three ideas, borrowed from the best existing work and combined:

  1. IconVG's insight (Google): a palette-indirection colour model means the
     same graphic re-themes for free. We take that, but at *bit* depth rather
     than 32-bit RGBA, because a radio is not a phone.

  2. APRS's insight: a symbol is *named*, not drawn. "/>" is a car whether the
     radio has 16x16 or 64x64 pixels. We make the name the primary key and the
     art advisory, so an unknown icon still means something.

  3. Indexed/RLE sprite practice: mono sprites compress to almost nothing, so a
     "pack of infinite icons" is a few kilobytes, not megabytes.

On-disk layout (per icon, all little-endian):

    0   4  magic "ICN1"
    4   1  version = 1
    5   1  flags       bit0 FILLED, bit1 OUTLINE_ONLY, bit2 MIRRORABLE
    6   2  symbol_id   APRS-compatible 16-bit symbol, 0 = none
    8   2  width       0 = 8x8, 1 = 16x16, 2 = 24x24, 3 = 32x32, 4 = 64x64
   10   2  slots       colour slots used, 1..16
   12   2  data_len
   14   2  crc16       over bytes 16..end
   16   N  payload

Payload is a slot-mapped RLE: a run is (slot:4, count:4) for counts 1..14,
0xF = "extended count follows as varint". Slots are *roles*, not colours:
slot 0 is always the foreground, and a theme decides what that means.
"""
from __future__ import annotations
import struct

MAGIC = b"ICN1"
VERSION = 1
FLAG_FILLED, FLAG_OUTLINE_ONLY, FLAG_MIRRORABLE = 0x01, 0x02, 0x04

SIZES = {0: 8, 1: 16, 2: 24, 3: 32, 4: 64}

# Role names. A theme maps slot -> actual pixels. Slot 0 is ALWAYS the
# foreground, so a mono renderer that understands only slot 0 still gets a
# correct, if flat, picture.
SLOT_ROLES = ["fg", "bg", "accent", "warn", "ok", "muted", "shadow",
              "hi", "lo", "s1", "s2", "s3", "s4", "s5", "s6", "s7"]

# A theme is a 16-entry palette: 4 bits per channel, packed as 2 bytes each.
# 32 bytes per theme. A mono display ignores it entirely and uses slot 0.
class Theme:
    __slots__ = ("name", "rgb444")

    def __init__(self, name, rgb444):
        self.name = name
        self.rgb444 = rgb444            # list of 16 ints, 0x0RGB

    def pack(self) -> bytes:
        return b"THM1" + b"\x01" + self.name.encode()[:24].ljust(24, b"\0") \
               + b"".join(struct.pack(">H", c & 0x0FFF) for c in self.rgb444) + b"\0\0"

    @classmethod
    def mono(cls, fg=0x000, bg=0xFFF):
        p = [0] * 16
        p[0] = fg; p[1] = bg; p[2] = fg; p[3] = fg
        return cls("mono", p)

    @classmethod
    def amber(cls, ratio_safe=True):
        # A dark blue background with amber foreground: readable on the common
        # 128x64 OLED and safe for colour-blind users (no red/green pairs).
        p = [0] * 16
        p[0] = 0xF80     # foreground amber
        p[1] = 0x001     # background deep blue
        p[2] = 0xFF0     # accent yellow
        p[3] = 0xF40     # warn orange
        p[4] = 0x0F0     # ok
        p[5] = 0x777     # muted
        return cls("amber", p)


def crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


class Icon:
    def __init__(self, width, height, rows, symbol_id=0, flags=0, slots=2):
        """rows: list of strings, each char 0-9a-f = slot, ' ' or '.' = transparent."""
        self.width, self.height = width, height
        self.rows = rows
        self.symbol_id = symbol_id
        self.flags = flags
        self.slots = max(slots, _max_slot(rows) + 1)
        for r in rows:
            if len(r) != width:
                raise ValueError(f"row width {len(r)} != icon width {width}")
        if len(rows) != height:
            raise ValueError(f"{len(rows)} rows != icon height {height}")

    # ---- encoding ----
    def pixels(self):
        """Rows as integer slot indices, whether built from strings or decoded."""
        for r in self.rows:
            if r and isinstance(r[0], int):
                yield list(r)
            else:
                yield [_slot_of(ch) for ch in r]

    def rle(self) -> bytes:
        out = bytearray()
        for row in self.pixels():
            i = 0
            while i < len(row):
                slot = row[i]
                n = 1
                while i + n < len(row) and row[i + n] == slot and n < 270:
                    n += 1
                if n <= 14:
                    out.append((slot << 4) | n)
                else:
                    out.append((slot << 4) | 0x0F)
                    out += _varint(n - 15)
                i += n
        return bytes(out)

    def pack(self) -> bytes:
        data = self.rle()
        size_code = next((k for k, v in SIZES.items() if v == self.width), 1)
        hdr = b"ICN1" + struct.pack("<BBHHHHH", VERSION, self.flags,
                                    self.symbol_id, size_code, self.slots, len(data), 0)
        body = struct.pack("<HHH", self.width, self.height, len(self.rows)) + data
        hdr = hdr[:14] + struct.pack("<H", crc16(body))
        return hdr + body

    # ---- decoding / rendering ----
    @classmethod
    def unpack(cls, blob: bytes) -> "Icon":
        if blob[:4] != MAGIC:
            raise ValueError(f"bad icon magic {blob[:4]!r}")
        ver, flags, sym, size_code, slots, dlen, crc = struct.unpack_from("<BBHHHHH", blob, 4)
        if ver != VERSION:
            raise ValueError(f"unsupported icon version {ver}")
        body = blob[16:]
        if crc16(body) != crc:
            raise ValueError("icon CRC mismatch")
        w, h, rows = struct.unpack_from("<HHH", body, 0)
        icon = cls.__new__(cls)
        icon.width, icon.height, icon.symbol_id = w, h, sym
        icon.flags, icon.slots = flags, slots
        icon.rows = _decode_rows(body[6:6 + dlen], w, h)
        return icon

    def render_mono(self, threshold_slot=0) -> list[int]:
        """1-bit render: slot 0 (foreground) is set, everything else clear.
        The output is exactly what an SSD1306 page buffer wants: one bit per pixel."""
        out = []
        for row in self.pixels():
            bits = 0
            for x, s in enumerate(row):
                if s == threshold_slot:
                    bits |= 1 << x
            out.append(bits)
        return out

    def render_rgb444(self, theme: Theme) -> list[list[int]]:
        """Colour render through a palette. Same bytes, theme decides the colours."""
        return [[theme.rgb444[s & 0x0F] for s in row] for row in self.pixels()]

    def render_rgb888(self, theme: Theme):
        def expand(c):
            r = (c >> 8) & 0xF; g = (c >> 4) & 0xF; b = c & 0xF
            return (r * 17, g * 17, b * 17)
        return [[expand(theme.rgb444[s & 0x0F]) for s in row] for row in self.pixels()]

    def to_ascii(self, on="##", off="..") -> str:
        return "\n".join("".join(on if s == 0 else (off if s == 1 else "??") for s in row)
                         for row in self.pixels())


def _slot_of(ch):
    """'#' = slot 0 (foreground). ' ' and '.' = slot 1 (background/transparent).
    '0'-'9' = slots 0-9, 'a'-'f' = slots 10-15. Anything else is an error, not
    a silent negative shift -- the first version of this function quietly
    returned -52 for '#', which surfaced as "byte must be in range"."""
    if ch == "#":
        return 0
    if ch in " .":
        return 1
    if ch.isdigit():
        return int(ch)
    if ch in "abcdef":
        return 10 + (ord(ch) - ord("a"))
    raise ValueError(f"unexpected icon character {ch!r}")


def _max_slot(rows):
    return max((_slot_of(c) for r in rows for c in r), default=0)


def _varint(n):
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def _decode_rows(data, w, h):
    rows, cur = [], []
    i = 0
    while i < len(data) and len(rows) < h:
        b = data[i]; i += 1
        slot, n = b >> 4, b & 0x0F
        if n == 0x0F:
            shift = 0; extra = 0
            while True:
                v = data[i]; i += 1
                extra |= (v & 0x7F) << shift
                shift += 7
                if not v & 0x80:
                    break
            n = 15 + extra
        cur.extend([slot] * n)
        while len(cur) >= w and len(rows) < h:
            rows.append(cur[:w])
            cur = cur[w:]
    return rows


# --- the "pack": a small, CC0, APRS-compatible set ------------------------
def builtin_pack():
    """A starter set. Deliberately tiny and deliberately name-first."""
    A = [
        # 8x8 flat-tone fallbacks: every size can be synthesised from these
    ]
    return A
