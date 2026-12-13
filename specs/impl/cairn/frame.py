#!/usr/bin/env python3
"""frame — the compatibility face of `kx.envelope`, kept for the formats not yet ported.

**This module used to be a second envelope, and that was the defect.** It had a 24-byte
header with a 4-byte FourCC magic and a 1-byte kind; `LANG` had a 20-byte header with a
4-byte kind. Two conventions for one job, in a set whose unifying claim is one envelope --
which is the same fault `LANG.md` §7 accuses `STR1` of, committed by the replacement.

`kx/envelope.py` is now the only envelope in the set: 14 bytes, a 2-byte kind that *is* the
magic, a packed length, and no reserved byte. This file is what the formats that have not been
ported yet import, and each one that is ported drops its magic and its `F.Frame(...)` call.

It is deliberately thin. Everything load-bearing lives in `kx.envelope`:

- `HDR` is 14, because `F.HDR` is what a format uses to find its own header;
- `MAGIC` is gone: `Frame(magic, kind, ...)` still accepts a magic argument so unported
  callers keep working, and **ignores it**, because the kind already said what the file is;
- `kind_of()` answers from two bytes and refuses rather than guessing.

When the last format is ported this file is deleted, which is the only honest way to finish a
migration: a compatibility shim that outlives its migration is a second implementation.

Licence: CC0-1.0
"""
from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import kx.envelope as E          # noqa: E402

HDR = E.HDR
EXT_ENTRY_HDR = E.TLV.size

# The kind registry, addressed by the *old* names so an unported format reads naturally.
K_CAIRN_TABLE = E.K_CAIRN_TABLE
K_CAIRN_INDEX = E.K_CAIRN_INDEX
K_CAIRN_PACKAGE = E.K_PACKAGE
K_BACKPLANE = E.K_BACKPLANE
K_BOARD = E.K_BOARD
K_SYMBOL = E.K_SYMBOL
K_THEME = E.K_COLOR
K_STRINGTABLE = E.K_LANG
K_KRX = E.K_KRX
K_CODEPLUG = E.K_CODEPLUG
K_SETTINGS = E.K_SETTINGS
K_CALIBRATION = E.K_CALIBRATION
K_IDENTITY = E.K_IDENTITY
K_LOOKUP = E.K_LOOKUP
K_INDEX = E.K_INDEX
K_JOURNAL = E.K_JOURNAL
K_ASSETS = E.K_ASSETS
K_MEDIUM = E.K_MEDIUM
K_FONT = E.K_FONT
K_AUDIO = E.K_AUDIO
K_TONAL = E.K_TONAL
K_RESERVED_TOP = 0xF0

KIND_NAMES = dict(E.KIND_NAMES)

F_BIG_ENDIAN_PAYLOAD = E.F_BIG_ENDIAN_BODY

T_LAYOUT = E.T_LAYOUT
T_STRING_POOL = E.T_STRING_POOL
T_OWNER = E.T_OWNER
T_SOURCE_HASH = E.T_SOURCE_HASH
T_GENERATED_BY = E.T_GENERATED_BY
T_CALIBRATION = E.T_CALIBRATION
T_LOCALE = E.T_LOCALE
T_NEEDS = E.T_NEEDS
T_SIGNATURE = E.T_SIGNATURE
T_COMMENT = E.T_COMMENT

CORE_TLV_NAMES = {
    E.T_LAYOUT: "layout", E.T_STRING_POOL: "pool", E.T_OWNER: "owner",
    E.T_SOURCE_HASH: "source", E.T_GENERATED_BY: "generated", E.T_CALIBRATION: "calib",
    E.T_LOCALE: "locale", E.T_NEEDS: "needs", E.T_SIGNATURE: "signature",
    E.T_COMMENT: "comment",
}

NO_MAGIC = b""       # a ported format passes this: the kind is the identity

crc16 = E.crc16
crc32 = E.crc32
Tlv = E.Tlv
EnvelopeError = E.EnvelopeError


class Frame(E.File):
    """`E.File` with the argument order the unported formats were written against.

    `Frame(magic, kind, version, ...)` -- the magic is accepted and discarded. That is not
    politeness: the two formats that still pass one are the two that have not been ported, and
    deleting the parameter before deleting the call sites would be a bigger diff with the same
    endpoints.
    """

    def __init__(self, magic, kind, version, min_reader=1, flags=0, tlvs=(),
                 body=b"", sub=b"", body_shift=None):
        super().__init__(kind, version, flags, tlvs, body, sub,
                         min_reader=min_reader, body_shift=body_shift)
        self.magic = magic                    # kept so a caller can see what it asked for
        self.header_len = E.HDR
        self.total_len = 0
        self.ext_off = 0

    @property
    def flags_byte(self):
        return self.flags

    def to_bytes(self, body=None, header_extra=b"") -> bytes:
        if body is not None:
            self.body = bytes(body)
        # `header_extra` is how the unported formats spell `sub`. It used to *replace* the
        # format header unconditionally, so a format that passed its header to the constructor
        # and its body to `to_bytes()` silently wrote an empty one -- font did exactly that.
        if header_extra:
            self.sub = bytes(header_extra)
        blob = E.File.to_bytes(self)
        self.total_len = len(blob)
        return blob

    @classmethod
    def parse(cls, blob: bytes, sub: int = 0):
        f = E.File.parse(blob, sub=sub)
        out = cls(b"", f.kind, f.version, f.min_reader, f.flags, f.tlvs, f.body,
                  sub=f.sub, body_shift=f.body_shift)
        out.ext_off, out.ext_count = f.ext_off, f.ext_count
        out.payload_off = f.payload_off
        out.header_len, out.total_len = f.payload_off + len(f.sub), len(blob)
        return out

    def all(self, tid):
        return [t.value for t in self.tlvs if t.id == tid]


def kind_of(blob: bytes):
    """What is this? Two bytes, or `None` -- never a guess."""
    return E.kind_of(blob)


INTEGRITY_RULE = """
Which checksum, and why. Stated once so a future format does not pick arbitrarily:

  CRC-16 in the header      protects the 12 bytes before it, cheaply, so that a corrupt
                            version/geometry field cannot become an out-of-bounds read.
                            Always checked FIRST, before any field is believed.
  CRC-32 per bulk region    protects stored data against bit rot: the record area of a
                            table, the payload blob of a container. The format says so
                            with `F_CRC32` and stores it where its body begins.
  SHA-256 across a trust    protects anything that came from a stranger: a firmware
     boundary               payload, a manifest, a codeplug downloaded from a forum.
                            Also what a signature signs.
  CRC-16 per hot record     only where a 2-byte tax on a 64-byte record is acceptable
                            and record-granular recovery matters. Never on a cold
                            record; a TLV already carries its length.
"""
