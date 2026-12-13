#!/usr/bin/env python3
"""tfld — the CAIRN record descriptor language.

The problem this solves. A fixed C struct is the fastest possible record layout and
the worst possible extensibility story: adding a field means a format revision, a
migration tool, and a new spec version. Answering
that with a field literally named "reserved / fields you have not thought of", which
is not a design, it is a deferred decision.

This is the design instead: **the record layout is data.**

A table declares its own field list in its header. A reader walks that list. Nothing
is hardcoded, so:

  - adding a field is a data change, not a spec revision;
  - a reader that does not know a field SKIPS it and can still write it back
    (protobuf's rule, learned the hard way over ten years);
  - two records in one table can have different field sets (a VFO channel and a
    memory channel share a stride, not a schema);
  - the same descriptor generates the C struct for a firmware build and drives the
    Python tooling, so they cannot drift apart.

A field descriptor is 8 bytes:

    0  2  id        stable numeric field id, never reused
    2  1  offset    byte offset inside the record
    3  1  type      see TYPES
    4  1  count     array length, 0 = scalar (1)
    5  1  flags     F_REQUIRED | F_SIGNED | F_ENUM | F_DERIVED | F_HIDDEN
    6  1  param     enum id / unit code / referenced field id for F_DERIVED
    7  1  reserved

Sizes: u8/i8 1, u16/i16 2, u24/i24 3, u32/i32 4, u40 5, u48 6, u56 7, u64 8.
Every type is available so that a field can be placed to avoid padding instead of
padding to fit a field.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

# --- types -----------------------------------------------------------------
U8, I8, U16, I16, U24, I24, U32, I32, U40, U48, U56, U64, I64 = range(1, 14)
CHARS, BYTES, NIBBLES = 14, 15, 16

TYPE_SIZE = {U8: 1, I8: 1, U16: 2, I16: 2, U24: 3, I24: 3, U32: 4, I32: 4,
             U40: 5, U48: 6, U56: 7, U64: 8, I64: 8,
             CHARS: 1, BYTES: 1, NIBBLES: 1}
TYPE_NAME = {U8: "u8", I8: "i8", U16: "u16", I16: "i16", U24: "u24", I24: "i24",
             U32: "u32", I32: "i32", U40: "u40", U48: "u48", U56: "u56",
             U64: "u64", I64: "i64", CHARS: "str<char>", BYTES: "bytes",
             NIBBLES: "nibbles"}
NAME_TYPE = {v: k for k, v in TYPE_NAME.items()}

F_REQUIRED = 1 << 0   # a reader MUST understand this field or reject the record
F_SIGNED   = 1 << 1   # two's complement (redundant with I8..I64, kept for clarity)
F_ENUM     = 1 << 2   # value is an index into a named enum in `param`
F_DERIVED  = 1 << 3   # recomputable from another field (e.g. a length); `param` = source id
F_HIDDEN   = 1 << 4   # stored, not shown in a UI


class Field:
    __slots__ = ("id", "offset", "type", "count", "flags", "param", "name", "unit")

    def __init__(self, id, offset, type, count=0, flags=0, param=0, name="", unit=""):
        self.id, self.offset, self.type = id, offset, type
        self.count, self.flags, self.param = count, flags, param
        self.name, self.unit = name, unit

    @property
    def n(self):                     # element count
        return self.count or 1

    @property
    def size(self):
        return TYPE_SIZE[self.type] * self.n

    @property
    def end(self):
        return self.offset + self.size

    @property
    def span(self):
        """(width, decimals) for display, from the unit code in `param` when F_ENUM
        is clear. unit code: 1 Hz, 2 tenths, 3 hundredths, 4 permille, 5 seconds."""
        return {1: (1, 0), 2: (10, 1), 3: (100, 2), 4: (1000, 3), 5: (1000, 0)}.get(
            self.param if not self.flags & F_ENUM else 0, (1, 0))

    def pack(self) -> bytes:
        return struct.pack("<HBBBBBB", self.id, self.offset, self.type,
                           self.count, self.flags, self.param, 0)

    @classmethod
    def from_bytes(cls, b: bytes) -> "Field":
        """One record, one buffer, no position -- the set-wide reader signature
        (FILESYSTEM 10)."""
        if len(b) != 8:
            raise ValueError("%d bytes for an 8-byte field record" % len(b))
        return cls._at(b, 0)

    @classmethod
    def _at(cls, b: bytes, i: int) -> "Field":
        """Read the record at a cursor; the table loop's helper, not the format's reader."""
        id, off, tp, cnt, fl, pr, _ = struct.unpack_from("<HBBBBBB", b, i)
        return cls(id, off, tp, cnt, fl, pr)

    def __repr__(self):
        nm = self.name or f"f{self.id}"
        arr = f"[{self.n}]" if self.count else ""
        return f"{nm}:{TYPE_NAME[self.type]}{arr}@{self.offset}"


class Enum:
    """A named set of values. Referenced by F_ENUM fields via `param` = enum id."""

    def __init__(self, id, name, values):
        self.id, self.name = id, name
        self.values = dict(values)          # value -> label
        self.by_label = {v: k for k, v in self.values.items()}

    def __repr__(self):
        return f"enum {self.id} {self.name} {self.values}"


class Layout:
    """An ordered field list plus the enums it references."""

    def __init__(self, fields, enums=None, name=""):
        self.fields = sorted(fields, key=lambda f: f.offset)
        self.enums = {e.id: e for e in (enums or [])}
        self.name = name
        self._validate()

    # ---- validation: the descriptor is checked, never trusted -----------
    def _validate(self):
        seen_ids, seen_names = set(), set()
        pos = 0
        for f in self.fields:
            if f.id == 0:
                raise ValueError(f"{self.name}: field id 0 is reserved")
            if f.id in seen_ids:
                raise ValueError(f"{self.name}: duplicate field id {f.id}")
            seen_ids.add(f.id)
            if f.name:
                if f.name in seen_names:
                    raise ValueError(f"{self.name}: duplicate field name {f.name!r}")
                seen_names.add(f.name)
            if f.type not in TYPE_SIZE:
                raise ValueError(f"{self.name}: field {f.id} has unknown type {f.type}")
            if f.offset < pos:
                raise ValueError(
                    f"{self.name}: field {f.id} at {f.offset} overlaps the previous field "
                    f"ending at {pos}")
            pos = f.end
            if f.flags & F_ENUM and f.param not in self.enums:
                raise ValueError(f"{self.name}: field {f.id} references missing enum {f.param}")
            if f.flags & F_DERIVED and f.param not in seen_ids | {x.id for x in self.fields}:
                raise ValueError(f"{self.name}: field {f.id} derives from missing field {f.param}")

    @property
    def used(self):
        return max((f.end for f in self.fields), default=0)

    @property
    def holes(self):
        """Unused byte ranges. These are NOT 'reserved for the future' - the whole
        point of this design is that you do not need them. They are alignment slack,
        and a descriptor that leaves a large hole is a descriptor to be fixed."""
        out, pos = [], 0
        for f in self.fields:
            if f.offset > pos:
                out.append((pos, f.offset - pos))
            pos = f.end
        return out

    def get(self, name):
        for f in self.fields:
            if f.name == name:
                return f
        raise KeyError(name)

    def by_id(self, fid):
        for f in self.fields:
            if f.id == fid:
                return f
        raise KeyError(fid)

    # ---- (de)serialisation of the descriptor itself ---------------------
    def pack(self) -> bytes:
        out = bytearray()
        out += struct.pack("<HH", len(self.fields), len(self.enums))
        for f in self.fields:
            out += f.pack()
        for e in self.enums.values():
            out += struct.pack("<HH", e.id, len(e.values))
            for v, label in e.values.items():
                lb = label.encode()[:31]
                out += struct.pack("<BB", v, len(lb)) + lb
        return bytes(out)

    @classmethod
    def unpack(cls, b: bytes):
        nf, ne = struct.unpack_from("<HH", b, 0)
        i = 4
        fields = []
        for _ in range(nf):
            fields.append(Field._at(b, i)); i += 8
        enums = []
        for _ in range(ne):
            eid, nv = struct.unpack_from("<HH", b, i); i += 4
            vals = {}
            for _ in range(nv):
                v, ln = struct.unpack_from("<BB", b, i); i += 2
                vals[v] = b[i:i + ln].decode(); i += ln
            enums.append(Enum(eid, f"e{eid}", vals))
        return cls(fields, enums)

    # ---- record access --------------------------------------------------
    def encode(self, values: dict) -> bytes:
        """values: name -> int | str | bytes | list[int]. Unknown names are refused."""
        buf = bytearray(self.used)
        known = {f.name for f in self.fields if f.name}
        for k in values:
            if k not in known:
                raise KeyError(f"{self.name}: no field named {k!r}")
        for f in self.fields:
            if not f.name or f.name not in values:
                if f.flags & F_REQUIRED and f.name:
                    raise ValueError(f"{self.name}: required field {f.name!r} missing")
                continue
            v = values[f.name]
            buf[f.offset:f.end] = _enc(f, v)
        return bytes(buf)

    def decode(self, rec: bytes) -> dict:
        out = {}
        for f in self.fields:
            if not f.name:
                continue
            out[f.name] = _dec(f, rec)
        return out

    # ---- interop with a future reader -----------------------------------
    def compatible_with(self, other: "Layout"):
        """What THIS layout's owner can read out of `other`.

        Direction matters and is easy to get backwards: `self` is what the reader
        expects, `other` is what the file declares. So `reader_layout.compatible_with(
        file_layout)` answers "can I serve this file", and returns a list of problems
        (empty list = fine). It is not a symmetric relation and must not be used as
        one; `a.compatible_with(b)` being empty says nothing about `b.compatible_with(a)`.

        E-3 rule: a mismatch is a REFUSAL only when a field I need is missing or has
        changed meaning (same id, different offset/type/count). A field I do not know
        is skipped and preserved by the record layer, never an error.
        """
        problems = []
        for f in self.fields:
            try:
                g = other.by_id(f.id)
            except KeyError:
                if f.flags & F_REQUIRED:
                    problems.append(f"required field {f.id} ({f.name}) absent")
                continue
            if g.offset != f.offset or g.type != f.type or g.n != f.n:
                problems.append(
                    f"field {f.id} ({f.name}) changed: "
                    f"{TYPE_NAME[f.type]}[{f.n}]@{f.offset} -> "
                    f"{TYPE_NAME[g.type]}[{g.n}]@{g.offset}")
        return problems


def _enc(f, v):
    n = f.n
    if f.type in (CHARS, BYTES):
        raw = v.encode() if isinstance(v, str) else bytes(v)
        if len(raw) > n:
            raise ValueError(f"{f.name}: {len(raw)} bytes exceeds {n}")
        return raw.ljust(n, b"\x00")
    vals = list(v) if isinstance(v, (list, tuple)) else [v]
    if len(vals) > n:
        raise ValueError(f"{f.name}: {len(vals)} values exceed count {n}")
    vals += [0] * (n - len(vals))
    out = bytearray()
    for x in vals:
        if f.type in (U8, I8, U16, I16, U24, I24, U32, I32, U40, U48, U56, U64, I64):
            w = TYPE_SIZE[f.type]
            sgn = f.type in (I8, I16, I24, I32, I64)
            v = int(x)
            lo = -(1 << (w * 8 - 1)) if sgn else 0
            hi = (1 << (w * 8 - 1)) - 1 if sgn else (1 << (w * 8)) - 1
            if not lo <= v <= hi:
                # The descriptor knows the width, so the encoder must refuse rather
                # than silently truncate. A truncating writer is how a 1.3 GHz
                # frequency becomes a 145 MHz one on a 24-bit field.
                raise ValueError(
                    f"{f.name or 'field'}: value {v} does not fit {TYPE_NAME[f.type]} "
                    f"(range {lo}..{hi})")
            out += v.to_bytes(w, "little", signed=sgn)
        elif f.type == NIBBLES:
            raise ValueError("nibbles are packed by the caller")
    return bytes(out)


def _dec(f, rec):
    n = f.n
    if f.type in (CHARS, BYTES):
        raw = rec[f.offset:f.end][:n]
        if f.type == CHARS:
            return raw.rstrip(b"\x00").decode("utf-8", "replace")
        return raw
    w = TYPE_SIZE[f.type]
    sgn = f.type in (I8, I16, I24, I32, I64)
    vals = [int.from_bytes(rec[f.offset + i * w: f.offset + (i + 1) * w], "little", signed=sgn)
            for i in range(n)]
    return vals if f.count else vals[0]


# ---- the actual CAIRN channel, described as data -------------------------
# Unit codes used in `param` when F_ENUM is clear:
#   1 Hz   2 tenths-of-Hz   3 hundredths   4 plain integer/index
#   5 permille   6 slot id (0xFFFF = none)   7 milliwatts
def channel_sidecar_layout():
    """The 16-byte sidecar: per-channel settings that are rare, not absent.

    Found by auditing the 64-byte channel rather than by guessing: it had no
    transmit timeout and no way to name an encryption key. Both belong to a channel,
    but neither is set on most channels — a TOT is normally a radio-wide setting and
    a key is normally inherited from a zone.

    Three ways to fix that, and why this one:
      * widen the channel to 68 B          — breaks the power-of-two stride, which is
                                             the one shift that makes addressing cheap.
      * squeeze them in by shrinking name  — trades the field users actually type for
                                             one they almost never change.
      * a 16-byte sidecar, present only where needed — costs 4 B per table for the
                                             index of which channels have one, and
                                             nothing at all for the other 59,900.
    The third is what the descriptor mechanism is FOR. A field that is rare goes in a
    companion table, not in a padded pad.

    `ext_ref` in the channel points at this record, or 0xFFFF for "no sidecar".
    """
    F = [
        Field(1,  0, U16, name="tot_s",        param=4),   # 0 = inherit the radio's
        Field(2,  2, U8,  name="key_ref",      param=4),   # 0 = clear, 1.. = key table
        Field(3,  3, U8,  name="bclo",         param=4),   # 0 off 1 rx 2 tx 3 both
        Field(4,  4, U16, name="tx_delay_ms",  param=4),
        Field(5,  6, U16, name="rx_delay_ms",  param=4),
        Field(6,  8, U16, name="flags",        param=4),
        Field(7, 10, U16, name="tx_limit_mw",  param=7),   # per-channel power cap
        Field(8, 12, U16, name="rx_only_mhz_guard", param=4),
        Field(9, 14, U16, name="crc16",        flags=F_HIDDEN),
    ]
    return Layout(F, [], name="channel-sidecar")


def contact_layout():
    """32-byte contact. No slack, every byte designed — and protocol-agnostic.

    One rule with three consequences: **an identity is not a callsign.**

    1. **A `callsign` field cannot be REQUIRED.** That asserts that every user of every protocol
       has an amateur callsign. A PMR446 user has none; a DMR business radio has none in the
       amateur sense; a M17 identity is a 48-bit hash of one. A REQUIRED callsign means half the
       world's contacts cannot be stored at all.
    2. **8 bytes of display name is not an alias.** An amateur display name is a callsign; an alias
       is "Mum". Eight bytes holds neither comfortably.
    3. **One `address`, 24 bits.** DMR is 24-bit, P25 24-bit, NXDN 16-bit, M17 48-bit, and an
       internet node id is arbitrarily long. A single width silently truncates M17.

    So the contact is an identity *type* plus a union of the widths the protocols actually use,
    and the display name is separate from all of it.
    """
    e_type = Enum(5, "identity", {0: "callsign", 1: "numeric", 2: "alias",
                                  3: "node", 4: "gateway", 5: "service"})
    e_kind = Enum(7, "contact_kind", {0: "individual", 1: "group", 2: "all",
                                      3: "broadcast", 4: "gateway", 5: "service"})
    F = [
        # 0..1: what the identity IS, and how long
        Field(1,  0, U8,  name="identity_type", flags=F_ENUM, param=5),
        Field(2,  1, U8,  name="identity_len",  param=4),   # significant BYTES, 0 = none
        # 2..9: the identity, as a number. Two widths, both real:
        #   24-bit covers DMR / P25 Phase 1 / NXDN / dPMR / Tetra
        #   48-bit covers M17 (hash of the callsign) and every 6-byte vendor id
        Field(3,  2, U24, name="id24",     param=4),
        # 5..10: the rest of the identity for widths over 24 bits. `id24` is the low three
        # bytes of the same value, so a 24-bit reader reads one field and an M17 reader reads
        # five bytes; neither pays for the other's width.
        Field(4,  5, U8,  count=6, name="id_hi", param=4),
        # 11..22: the name a human reads. NOT the identity, and never required.
        Field(6, 11, CHARS, count=12, name="alias", param=4),
        Field(7, 23, U8,  name="kind",  flags=F_ENUM, param=7),
        Field(8, 24, U8,  name="flags", param=4),
        Field(9, 25, U8,  name="symbol", param=4),
        Field(10, 26, U8, name="priority", param=4),
        Field(11, 27, U8, name="theme_color", param=4),
        Field(12, 28, U16, name="group_ref", param=6),      # talkgroup parent, 0xFFFF none
        Field(13, 30, U16, name="crc16", flags=F_HIDDEN),
    ]
    return Layout(F, [e_type, e_kind], name="contact")


def zone_layout():
    """32-byte zone. A zone is the thing a thumbwheel actually selects."""
    e_zflags = Enum(6, "zone_flags", {0: "none", 1: "scan", 2: "lock",
                                      4: "hide_from_list", 8: "auto_scan"})
    F = [
        Field(1,  0, CHARS, count=16, name="name", flags=F_REQUIRED),
        Field(2, 16, U16, name="members_ref",  param=6),  # into the membership table
        Field(3, 18, U16, name="member_count", param=4),
        Field(4, 20, U8,  name="flags",        flags=F_ENUM, param=6),
        Field(5, 21, U8,  name="icon",         param=4),
        Field(6, 22, U8,  name="theme_color",  param=4),
        Field(7, 23, U8,  name="priority",     param=4),
        Field(8, 24, U8,  name="scan_dwell",   param=5),
        Field(9, 25, U8,  name="squelch",      param=5),
        Field(10, 26, U16, name="parent_zone", param=6),  # nesting, 0xFFFF = top
        Field(11, 28, U16, name="contact_ref", param=6),  # default TX contact
        Field(12, 30, U16, name="crc16",       flags=F_HIDDEN),
    ]
    return Layout(F, [e_zflags], name="zone")


def channel_layout():
    """The 64-byte channel record, every byte accounted for.

    There is no field named "reserved". There is no "fields we have not thought of".
    When this record needs a 25th field, someone adds a descriptor entry and bumps
    the layout version; an older reader skips the field and preserves it. That is
    the whole extensibility story, and it costs 8 bytes per field in a descriptor
    that is stored once per table, not once per record.
    """
    e_flags = Enum(2, "chan_flags", {0: "none"})
    e_flags.values = {0: "none", 1: "rx_invert", 2: "tx_inhibit", 4: "skip_scan",
                      8: "talkaround", 16: "lone_worker", 32: "encrypted",
                      64: "compressed", 128: "emergency"}
    e_flags.by_label = {v: k for k, v in e_flags.values.items()}
    e_enc = Enum(3, "text_enc", {0: "ascii", 1: "utf-8", 2: "shift_jis", 3: "binary"})
    F = [
        # REQUIRED means "a reader that cannot locate this must refuse the table,
        # not guess". It is on the three fields that make a record a channel at all:
        # where it listens, where it transmits, and the preset that says what kind of
        # signal that is. Everything else has a defined default and may be absent.
        # Without these flags E-3 could never fire, and a channel table that had lost
        # its frequency field would load as 60,000 silent channels — the exact class
        # of silent failure this format exists to prevent.
        Field(1,  0,  U32, name="rx_hz",        flags=F_REQUIRED, param=1),
        Field(2,  4,  U32, name="tx_hz",        flags=F_REQUIRED, param=1),
        Field(3,  8,  U16, name="tone_tx",      param=2),
        Field(4, 10,  U16, name="tone_rx",      param=2),
        Field(5, 12,  U8,  name="preset",       flags=F_REQUIRED, param=4),
        Field(6, 13,  U8,  name="power",        param=5),
        Field(7, 14,  U8,  name="profile",      param=4),
        Field(8, 15,  U8,  name="bw",           param=4),
        Field(9, 16,  U16, name="zone_slot",    param=6),
        Field(10, 18, U16, name="contact_slot", param=6),
        Field(11, 20, U16, name="flags",        flags=F_ENUM, param=2),
        Field(12, 22, U16, name="ext_ref",      param=6),
        Field(13, 24, U8,  name="name_len",     flags=F_DERIVED, param=16),
        Field(14, 25, U8,  name="name_enc",     flags=F_ENUM, param=3),
        Field(15, 26, U8,  name="symbol",    param=4),
        Field(16, 27, CHARS, count=24, name="name"),
        Field(17, 51, U8,  name="theme_color",  param=4),
        Field(18, 52, U16, name="label_ref",    param=6),
        Field(19, 54, U16, name="scan_list",    param=6),
        Field(20, 56, U8,  name="priority",     param=4),
        Field(21, 57, U8,  name="squelch",      param=5),
        Field(22, 58, U8,  name="tx_dev",       param=4),
        Field(23, 59, U8,  name="rx_dev",       param=4),
        Field(24, 60, U16, name="route",        param=6),   # antenna/chain selector
        Field(25, 62, U16, name="crc16",        flags=F_HIDDEN),
    ]
    return Layout(F, [e_flags, e_enc], name="channel")
