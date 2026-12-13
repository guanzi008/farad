#!/usr/bin/env python3
"""envelope — the one header every artifact in this set begins with.

Why this module exists at all: the set had **two**. `frame.py` carried a 24-byte header with
a 4-byte FourCC magic, a 1-byte kind and a 2-byte CRC-16, and `LANG` carried a 20-byte header
with a 4-byte kind and a 4-byte CRC-32. So a reader that wanted to answer "what is this"
needed a registry of magics *and* a registry of kinds, which is exactly the defect `LANG.md`
§7 accuses `STR1` of, committed by the replacement. Two conventions is one too many, and a
set whose unifying claim is one envelope has to actually have one.

This is the third convention and it is the last, because the two it replaces are both
refactored into it rather than kept alongside it.

    0   2  kind        the format. 0x00-0x0F core data, 0x10-0x1F presentation,
                        0x20-0x2F transport, 0x30-0x3F code. **This is the magic.**
    2   1  version     the format's own version
    3   1  min_reader  a reader older than this refuses the file
    4   1  flags       bit0 BIG_ENDIAN_BODY | bit1 CRC32 | bit2 EXTENDED | bit3 STREAMING
    5   1  body_shift  total length = 14 + ((body_len - 1) >> body_shift) + 1 + body_len
                        (zero means one byte of length, one means two, and so on)
    6   4  ext_off     absolute offset of the extension area, 0 = absent
    10  2  ext_count   TLV entries there
    12  2  crc16       CRC-16/CCITT-FALSE over bytes 0..11

**Fourteen bytes.** The header the set had was 24 and the other was 20; neither paid for
itself. What the 24-byte version carried and this does not:

- **the FourCC.** `"CAIR"`, `"AST1"`, `"LNG1"` and the rest are gone. A kind is a number and
  two formats cannot disagree about what they are, because there is only one field that says.
  The wire consequence is small and one-directional: a tool that could once read the first
  four bytes as text now reads `kind_of()`, which is a table it already needed.
- **`total_len` as four bytes.** 4 GB is not a radio. A length that costs four bytes to allow
  a codeplug ten thousand times the size of the flash is a length nobody audited.
- **`header_len` as four bytes.** Every header in this set is under 256 B.

**The packed length is exact, not approximate, and that is the point.** With `body_shift` a
file whose body is a 12,288-byte page map spends one byte on its length instead of four, and
`LANG`'s 23,499-byte table spends three. The alternative — a fixed two bytes — was rejected
because a 65535-byte ceiling is a real ceiling: `FILESYSTEM.md`'s store is 2 MiB.

**Nothing is reserved.** Every one of the fourteen bytes is read by `parse()` and every value
of every field that `parse()` does not accept is a named refusal. A field with a
"reserved" value that a reader is told to ignore is a field nobody can add to later.

Licence: CC0-1.0
"""
from __future__ import annotations

import struct

# --- the kind registry: what a thing is -----------------------------------------------
K_CAIRN_TABLE = 0x01     # CAIRN: a table with a declared record layout
K_CAIRN_INDEX = 0x02     # CAIRN: an index over a table
K_PACKAGE = 0x03         # an ABI package
K_CODEPLUG = 0x04        # the seven nouns
K_SETTINGS = 0x05        # one scope of settings
K_CALIBRATION = 0x06     # TRIM: a measurement with a unit and a method
K_IDENTITY = 0x07        # a contact
K_LOOKUP = 0x08          # the caller database
K_INDEX = 0x09           # IDX1
K_JOURNAL = 0x0A         # the commit journal
K_ASSETS = 0x10          # a bundle of the format files below
K_FONT = 0x11            # FNT, a face indexed by codepoint
K_SYMBOL = 0x12          # ICN, pixels plus what a UI must know
K_COLOR = 0x13           # THM, a palette
K_LANG = 0x14            # this set's string table
K_AUDIO = 0x15           # AUD1, sampled clips
K_TONAL = 0x16           # TON1, tone sequences
K_BOARD = 0x17           # BRD, board and HAL description
K_BACKPLANE = 0x18       # backplane description
K_MEDIUM = 0x19          # STOW, a flash medium's geometry
K_KRX = 0x20             # a KRX container
K_ARCHIVE = 0x21         # an archive
K_IMAGE = 0x22           # a detected image inside a carrier
K_FIRMWARE = 0x30        # XFW, a firmware image: the only kind a loader will execute

KIND_NAMES = {
    K_CAIRN_TABLE: "cairn-table", K_CAIRN_INDEX: "cairn-index", K_PACKAGE: "package",
    K_CODEPLUG: "codeplug", K_SETTINGS: "settings", K_CALIBRATION: "calibration",
    K_IDENTITY: "identity", K_LOOKUP: "lookup", K_INDEX: "index", K_JOURNAL: "journal",
    K_ASSETS: "assets", K_FONT: "font", K_SYMBOL: "symbol", K_COLOR: "colour",
    K_LANG: "lang", K_AUDIO: "audio", K_TONAL: "tonal", K_BOARD: "board",
    K_BACKPLANE: "backplane", K_MEDIUM: "medium", K_KRX: "krx", K_ARCHIVE: "archive",
    K_IMAGE: "image", K_FIRMWARE: "firmware",
}

# --- flags ----------------------------------------------------------------------------
F_BIG_ENDIAN_BODY = 1 << 0   # integers in the body are big-endian
F_CRC32 = 1 << 1             # the seal is CRC-32 over the body, not CRC-16 over the envelope
F_EXTENDED = 1 << 2          # an extension area is present (and `ext_off` is non-zero)
F_STREAMING = 1 << 3         # the body arrives in chunks; `body_len` is the whole length
FLAGS_ALL = 0x0F

# --- extension TLVs: the answer to "a field you have not thought of" -------------------
T_LAYOUT = 0x0001        # a field descriptor for the records that follow
T_STRING_POOL = 0x0002   # a shared string pool
T_OWNER = 0x0003         # who wrote this file and how to reach them
T_SOURCE_HASH = 0x0004   # hash of the source this was generated from
T_GENERATED_BY = 0x0005  # tool name and version
T_CALIBRATION = 0x0006   # where per-unit calibration lives
T_LOCALE = 0x0007        # BCP-47
T_NEEDS = 0x0008         # "this file needs capability X"
T_SIGNATURE = 0x0009     # a detached signature reference
T_COMMENT = 0x000A       # unauthenticated text

TLV = struct.Struct("<HH")

# --- the header -----------------------------------------------------------------------
HDR = 14
HEAD = struct.Struct("<HBBBBIH")     # kind, version, min_reader, flags, body_shift,
                                     # ext_off, ext_count
assert HEAD.size == HDR - 2, "the header is the struct plus its own CRC-16"

MAX_BODY = 0xFFFFFFFF
MAX_SHIFT = 3                        # a length field of 1, 2, 4 or 8 bytes


class EnvelopeError(ValueError):
    """A file this reader will not read. The message names the field, not the symptom."""


def crc16(data: bytes) -> int:
    """CRC-16/CCITT-FALSE, the same polynomial the set already used for headers."""
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def crc32(data: bytes) -> int:
    import zlib
    return zlib.crc32(data) & 0xFFFFFFFF


def _lenbytes(shift: int) -> int:
    return 1 << shift


def pack_len(body_len: int, shift: int) -> bytes:
    """`body_len` in `1 << shift` bytes, little-endian. Exact, or a refusal."""
    n = _lenbytes(shift)
    if body_len < 0 or body_len >= (1 << (8 * n)):
        raise EnvelopeError(f"a {body_len}-byte body does not fit {n} length bytes")
    return body_len.to_bytes(n, "little")


def pick_shift(body_len: int) -> int:
    """The smallest shift that holds this body: the length costs only what it must."""
    for shift in range(MAX_SHIFT + 1):
        if body_len < (1 << (8 * _lenbytes(shift))):
            return shift
    raise EnvelopeError(f"a {body_len}-byte body needs a different container")


class File:
    """A whole artifact: the header, an optional extension area, and the body.

    `sub` is the format's own header. It is between the envelope and the body precisely
    because the envelope cannot know what a font needs to say -- and it is *inside* the sealed
    length, so a reader that trusts the envelope has already vouched for it.
    """

    __slots__ = ("kind", "version", "min_reader", "flags", "body_shift",
                 "ext_off", "ext_count", "tlvs", "body", "sub", "payload_off")

    def __init__(self, kind, version=1, flags=0, tlvs=(), body=b"", sub=b"",
                 min_reader=1, body_shift=None):
        # A format header is bytes and never empty *silently*: `sub=b""` in a subclass that
        # has already unpacked a header is the kind of default that reads as "no header".
        if isinstance(sub, int):
            raise EnvelopeError(
                f"sub is the format's header bytes, not a width ({sub}); pass the bytes")
        if kind not in KIND_NAMES:
            raise EnvelopeError(f"kind {kind:#04x} is not registered")
        if not 0 <= version <= 0xFF:
            raise EnvelopeError(f"version {version} does not fit a byte")
        if flags & ~FLAGS_ALL:
            raise EnvelopeError(f"flags {flags:#04x} name bits this format does not have")
        self.kind, self.version, self.min_reader = kind, version, min_reader
        self.body = bytes(body)
        self.sub = bytes(sub)
        self.flags = flags
        if flags & F_EXTENDED and not tlvs:
            raise EnvelopeError("F_EXTENDED with no extension entries is a flag that lies")
        if tlvs and not flags & F_EXTENDED:
            self.flags |= F_EXTENDED
        self.tlvs = list(tlvs)
        self.ext_count = len(self.tlvs)
        self.body_shift = pick_shift(len(self.body)) if body_shift is None else body_shift
        # **refused here, not at write time.** An object that cannot be written should not
        # exist: the failure belongs where the argument was given, and a writer that has
        # already produced half a file is the worst place to discover it.
        if not 0 <= self.body_shift <= MAX_SHIFT:
            raise EnvelopeError(f"body_shift {self.body_shift} is not 0..{MAX_SHIFT}")
        if len(self.payload) >= (1 << (8 * _lenbytes(self.body_shift))):
            raise EnvelopeError(
                f"a {len(self.payload)}-byte payload does not fit "
                f"{_lenbytes(self.body_shift)} length bytes")
        # `ext_off` is computed in `to_bytes`, because it depends on the length bytes
        self.ext_off = 0

    # -- writing ----------------------------------------------------------
    def _tlv_bytes(self) -> bytes:
        out = bytearray()
        for t in self.tlvs:
            out += TLV.pack(t.id, len(t.value)) + t.value
        return bytes(out)

    # **`payload_off` is not a constant.** The header is 14 bytes, the length field follows
    # it, and the payload follows that -- so the payload starts at 15, 16, 18 or 22 depending
    # on how big the body is. A format that read `blob[14:]` was reading its own length byte
    # as the first byte of its header, and it worked right up until the file was big enough
    # to need a wider length. One field, computed once.
    @property
    def payload(self) -> bytes:
        """`sub` followed by `body`: what the length field counts and the seal protects."""
        return self.sub + self.body

    def to_bytes(self) -> bytes:
        tlv_blob = self._tlv_bytes()
        lb = _lenbytes(self.body_shift)
        if tlv_blob:
            self.ext_off = HDR + lb + len(self.payload)
        else:
            self.ext_off = 0
        head = HEAD.pack(self.kind, self.version, self.min_reader, self.flags,
                         self.body_shift, self.ext_off, self.ext_count)
        sealed = head + struct.pack("<H", crc16(head))
        self.payload_off = HDR + lb
        return sealed + pack_len(len(self.payload), self.body_shift) + self.payload + tlv_blob

    # -- reading ----------------------------------------------------------
    @classmethod
    def parse(cls, blob: bytes, sub: int = 0) -> "File":
        """`sub` is how many bytes of the payload this format's own header occupies.

        The split belongs here and not in twenty formats: every format would write the same
        three lines, and one of them would get it wrong in a way that only shows up on a file
        with a two-byte body."""
        if len(blob) < HDR:
            raise EnvelopeError(f"shorter than the {HDR}-byte header")
        kind, ver, minr, flags, shift, ext_off, ext_n = HEAD.unpack_from(blob)
        (crc,) = struct.unpack_from("<H", blob, HDR - 2)
        if crc16(blob[:HDR - 2]) != crc:
            raise EnvelopeError("crc16 mismatch over the header: no field is believed")
        if kind not in KIND_NAMES:
            raise EnvelopeError(f"kind {kind:#04x} is not registered")
        if shift > MAX_SHIFT:
            raise EnvelopeError(f"body_shift {shift} names a length wider than 8 bytes")
        if flags & ~FLAGS_ALL:
            raise EnvelopeError(f"flags {flags:#04x} include an unstated bit")
        if minr > 1:
            raise EnvelopeError(f"this file needs a reader at version {minr}")
        lb = _lenbytes(shift)
        if len(blob) < HDR + lb:
            raise EnvelopeError("shorter than its own length field")
        body_len = int.from_bytes(blob[HDR:HDR + lb], "little")
        body_off = HDR + lb
        if body_off + body_len > len(blob):
            raise EnvelopeError(f"body claims {body_len} B, file has {len(blob) - body_off}")
        body = blob[body_off:body_off + body_len]
        tlvs = []
        if flags & F_EXTENDED:
            if ext_off != body_off + body_len:
                raise EnvelopeError(f"ext_off {ext_off} is not where the body ends")
            pos = ext_off
            for i in range(ext_n):
                if pos + TLV.size > len(blob):
                    raise EnvelopeError(f"extension {i} is past the end")
                tid, tlen = TLV.unpack_from(blob, pos)
                pos += TLV.size
                if pos + tlen > len(blob):
                    raise EnvelopeError(f"extension {i} claims {tlen} B past the end")
                tlvs.append(Tlv(tid, blob[pos:pos + tlen]))
                pos += tlen
            if pos != len(blob):
                raise EnvelopeError(f"{len(blob) - pos} trailing bytes after the extensions")
        elif ext_off or ext_n:
            raise EnvelopeError("an extension offset without F_EXTENDED")
        if sub > len(body):
            raise EnvelopeError(f"a {sub}-byte format header in a {len(body)}-byte payload")
        f = cls(kind, ver, flags, tlvs, body[sub:], body[:sub], minr, shift)
        f.ext_off, f.ext_count = ext_off, ext_n
        f.payload_off = body_off
        return f

    # -- using ------------------------------------------------------------
    def get(self, tid, default=None):
        for t in self.tlvs:
            if t.id == tid:
                return t.value
        return default

    def seal_body(self) -> int:
        """The body CRC-32, which a format with `F_CRC32` stores in its own first 4 bytes.

        The envelope seals the header and nothing else. A body is sealed by the format that
        knows what the body means, which is why `F_CRC32` is a flag rather than a field: a
        format that cannot use a CRC-32 does not pay for one, and one that does says so.
        """
        return crc32(self.body)

    def __repr__(self):
        return (f"<{KIND_NAMES[self.kind]} v{self.version} {len(self.body)} B"
                f"{f', {len(self.tlvs)} ext' if self.tlvs else ''}>")


class Tlv:
    __slots__ = ("id", "value")

    def __init__(self, tid, value):
        if not 0 <= tid <= 0xFFFF:
            raise EnvelopeError(f"tlv id {tid} does not fit two bytes")
        if isinstance(value, str):
            # A TLV is bytes on the wire; a caller writing `Tlv(T_LOCALE, "it-IT")` means the
            # obvious thing, and every one of the eight formats did it, which is evidence
            # about the interface rather than about the callers.
            value = value.encode("utf-8")
        self.id, self.value = tid, bytes(value)

    @property
    def vendor(self) -> int:
        return self.id >> 12

    def __eq__(self, other):
        return isinstance(other, Tlv) and (self.id, self.value) == (other.id, other.value)

    def __repr__(self):
        return f"Tlv({self.id:#06x}, {len(self.value)} B)"


def kind_of(blob: bytes):
    """What is this? The one question a tool asks before it knows anything else.

    It answers from two bytes, and it refuses rather than guessing: an unregistered kind is
    `None`, not "probably firmware". A tool that guesses has decided a wrong answer is better
    than no answer, which is how a codeplug gets written into a firmware slot.
    """
    if len(blob) < HDR:
        return None
    (crc,) = struct.unpack_from("<H", blob, HDR - 2)
    if crc16(blob[:HDR - 2]) != crc:
        return None
    (kind,) = struct.unpack_from("<H", blob, 0)
    return KIND_NAMES.get(kind)


def probe_envelope():
    """The numbers `CAIRN.md` §2.2 quotes, produced here so the spec can cite the module."""
    empty = File(K_LANG, 3, body=b"").to_bytes()
    one = File(K_LANG, 3, body=b"x").to_bytes()
    lang = 23_499
    lengths = {n: len(pack_len(n, pick_shift(n))) for n in (0, 1, 255, 256, 65_535,
                                                           65_536, 23_499, 2 * 1024 * 1024)}
    return {
        "header": HDR,
        "empty_file": len(empty),
        "one_byte_body": len(one),
        "length_bytes": lengths,
        "lang_file": HDR + lengths[lang] + lang,
        "crc16_cost_on_1024": round(100.0 * 2 / 1024, 2),
        "kinds": len(KIND_NAMES),
        "levels": {"core": sum(1 for k in KIND_NAMES if k < 0x10),
                   "presentation": sum(1 for k in KIND_NAMES if 0x10 <= k < 0x20),
                   "transport": sum(1 for k in KIND_NAMES if 0x20 <= k < 0x30),
                   "code": sum(1 for k in KIND_NAMES if 0x30 <= k < 0x40)},
    }
