#!/usr/bin/env python3
"""sdr — self-describing records, for the rare records that need it.

A record whose fields are hard-coded in the reader has only two ways to grow: a wider record, or a
`reserved` field waiting to be claimed. Both are refusals to model the problem.

There are two populations of record in this format and they have opposite needs.

**Hot records** (channels, memories, contacts, zones): millions of them, read in
scan loops, written by hosts, never edited by a human field by field. These want the
fastest possible layout: fixed stride, aligned fields, one shift to address. A
self-describing record here would roughly double the size and destroy the addressing
property that makes the whole format work. So they stay fixed-stride, and the
*table* carries a descriptor (tfld.py) so the layout is still data rather than spec
text.

**Cold records** (settings, per-radio state, extension entries, anything a firmware
invents): a few hundred per radio, edited rarely, wildly heterogeneous, and — this
is the point — frequently owned by a firmware nobody consulted when the format was
written. For these, a fixed layout is the wrong answer and a pool of "reserved"
bytes is a worse one, because it silently caps how much a firmware can store and
gives no way to find what it stored.

So: one wire format for cold records, TLV, and the reason it is not made-up is that
this is what every system that survived did — protobuf's field numbers, EBML's
element ids, SQLite's record format, CBOR's maps. The rules that took those systems
ten years to learn are the rules implemented here:

  R1  A field id is permanent. Never reused, never renumbered. (protobuf's cardinal
      sin: recycling an id corrupts data with no detection.)
  R2  An unknown field is SKIPPED and PRESERVED, never dropped and never an error.
      (protobuf removed this in early proto3 and had to walk it back in v3.5.)
  R3  A field that has a default is omitted when it holds that default, so the
      common record is 6 bytes and the exotic one is 200. (EBML's design principle:
      "use default values as much as possible".)
  R4  Unknown-sized or open-ended structures are not allowed. Every record knows its
      own length, so a reader can always skip it. (EBML permits unknown sizes for
      streaming; a 6 KB RAM radio cannot afford that ambiguity.)
  R5  A required field is a compatibility break, not a convenience. If a reader
      needs a field, it says so in the descriptor and a writer that omits it is
      rejected. Optional is the default, always.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

MAGIC = 0xA7            # one byte, so a record is never ambiguous with padding

# Wire types. Three bits, room for five more that cost nothing until needed.
T_VARINT = 0            # unsigned LEB128, also the natural encoding for small ints
T_SVARINT = 1           # zigzag LEB128, signed
T_FIXED32 = 2
T_FIXED64 = 3
T_BYTES = 4             # length-prefixed, also used for UTF-8
T_RECORD = 5            # length-prefixed nested record
T_PACKED = 6            # length-prefixed run of varints (arrays of small ints)

WIRE_NAME = {T_VARINT: "varint", T_SVARINT: "svarint", T_FIXED32: "f32",
             T_FIXED64: "f64", T_BYTES: "bytes", T_RECORD: "record",
             T_PACKED: "packed"}


class SdrError(ValueError):
    pass


def _varint(n: int) -> bytes:
    if n < 0:
        raise SdrError(f"varint is unsigned, got {n}")
    out = bytearray()
    while True:
        b = n & 0x7F
        n >>= 7
        out.append(b | (0x80 if n else 0))
        if not n:
            return bytes(out)


def _read_varint(b: bytes, i: int):
    shift = 0
    val = 0
    while True:
        if i >= len(b):
            raise SdrError("truncated varint")
        c = b[i]; i += 1
        val |= (c & 0x7F) << shift
        if not c & 0x80:
            return val, i
        shift += 7
        if shift > 63:
            raise SdrError("varint longer than 64 bits")


def _zigzag(n: int) -> int:   return (n << 1) ^ (n >> 63)
def _unzigzag(n: int) -> int: return (n >> 1) ^ -(n & 1)


class Field:
    """A schema declaration. IDs are permanent; wire type may not change for an ID."""

    __slots__ = ("id", "name", "wire", "required", "default", "enum", "unit", "repeat")

    def __init__(self, id, name, wire=T_VARINT, required=False, default=0,
                 enum=None, unit="", repeat=False):
        self.id, self.name, self.wire = id, name, wire
        self.required, self.default = required, default
        self.enum, self.unit, self.repeat = enum, unit, repeat

    def __repr__(self):
        r = "[]" if self.repeat else ""
        return f"{self.id}:{self.name}<{WIRE_NAME[self.wire]}{r}>" + \
               ("" if not self.required else "!")


class Schema:
    """A named set of field declarations. Purely a reader-side convenience: the
    wire format does not need it, which is the entire point."""

    def __init__(self, name, fields, version=1):
        self.name, self.version = name, version
        self.fields = {f.id: f for f in fields}
        self.by_name = {f.name: f for f in fields}
        if len(self.fields) != len(fields):
            raise SdrError(f"{name}: duplicate field id")
        if len(self.by_name) != len(fields):
            raise SdrError(f"{name}: duplicate field name")

    def __getitem__(self, k):
        return self.fields[k] if isinstance(k, int) else self.by_name[k]


class Message:
    """A decoded record that remembers what it did not understand.

    `unknown` holds raw (id, wire, bytes) triples. `encode()` writes them back
    verbatim, so a round trip through an older reader is lossless. This is the one
    behaviour that makes a format survive a decade.
    """

    __slots__ = ("values", "unknown")

    def __init__(self, values=None, unknown=None):
        self.values = dict(values or {})
        self.unknown = list(unknown or [])

    def __getitem__(self, k):  return self.values[k]
    def get(self, k, d=None):  return self.values.get(k, d)
    def __contains__(self, k): return k in self.values
    def __eq__(self, o):       return isinstance(o, Message) and \
                                      self.values == o.values and self.unknown == o.unknown
    def __repr__(self):
        u = f" +{len(self.unknown)} preserved" if self.unknown else ""
        return f"<Message {self.values}{u}>"


def _wire_for(v) -> int:
    if isinstance(v, bool):        return T_VARINT
    if isinstance(v, int):         return T_VARINT if v >= 0 else T_SVARINT
    if isinstance(v, float):       return T_FIXED64
    if isinstance(v, (bytes, str)): return T_BYTES
    if isinstance(v, Message):     return T_RECORD
    if isinstance(v, (list, tuple)): return T_PACKED
    raise SdrError(f"cannot encode {type(v)}")


def encode(msg, schema=None) -> bytes:
    """Encode a Message. Fields equal to their schema default are omitted (R3)."""
    if schema is not None:
        missing = [f.name for f in schema.fields.values()
                   if f.required and f.id not in msg.values]
        if missing:
            raise SdrError(f"{schema.name}: required field(s) missing: {', '.join(missing)}")

    out = bytearray([MAGIC])
    body = bytearray()
    for fid in sorted(msg.values):
        v = msg.values[fid]
        if schema is not None and fid in schema.fields:
            f = schema.fields[fid]
            if f.required is False and not f.repeat and v == f.default:
                continue
            wire = f.wire
        else:
            wire = _wire_for(v)
        body += _varint((fid << 3) | wire)
        body += _encode_value(wire, v)
    # R2: preserved unknown fields go back out unchanged, in id order
    for fid, wire, raw in sorted(msg.unknown, key=lambda t: t[0]):
        body += _varint((fid << 3) | wire) + raw
    out += _varint(len(body)) + body
    return bytes(out)


def _encode_value(wire, v) -> bytes:
    if wire == T_VARINT:   return _varint(int(v))
    if wire == T_SVARINT:  return _varint(_zigzag(int(v)))
    if wire == T_FIXED32:  return struct.pack("<I", int(v) & 0xFFFFFFFF)
    if wire == T_FIXED64:  return struct.pack("<d", float(v))
    if wire == T_BYTES:
        b = v.encode() if isinstance(v, str) else bytes(v)
        return _varint(len(b)) + b
    if wire == T_RECORD:
        b = encode(v) if isinstance(v, Message) else bytes(v)
        return _varint(len(b)) + b
    if wire == T_PACKED:
        inner = b"".join(_varint(int(x)) for x in v)
        return _varint(len(inner)) + inner
    raise SdrError(f"unknown wire type {wire}")


def decode(blob: bytes, schema=None) -> Message:
    if not blob:
        raise SdrError("empty")
    if blob[0] != MAGIC:
        raise SdrError(f"bad magic {blob[0]:#04x}")
    i = 1
    total, i = _read_varint(blob, i)
    if total != len(blob) - i:
        raise SdrError(f"length prefix says {total}, have {len(blob) - i}")
    end = i + total
    values, unknown = {}, []
    while i < end:
        key, i = _read_varint(blob, i)
        fid, wire = key >> 3, key & 0x07
        if fid == 0:
            raise SdrError("field id 0 is reserved")
        v, i, raw = _decode_value(blob, i, wire, schema, fid)
        if v is _UNKNOWN:
            unknown.append((fid, wire, raw))
        else:
            values[fid] = v
    return Message(values, unknown)


_UNKNOWN = object()


def _need_varint(v: int) -> int:
    """Byte length of a varint holding v. Used to slice the raw span back out."""
    n = 1
    v >>= 7
    while v:
        n += 1
        v >>= 7
    return n


def _decode_value(blob, i, wire, schema, fid):
    # R2 applies to EVERY wire type, not just the length-delimited ones. An earlier
    # version of this function only consulted the schema inside the BYTES/RECORD
    # branch, so an unknown varint field was decoded into `values` and "understood"
    # by a reader that had no schema for it -- silently, and with the wrong
    # semantics. If a later schema assigns that id to something else, the old
    # reader misinterprets it. Uniform detection is the whole point.
    known = (schema is None) or (fid in schema.fields)
    if known and schema is not None:
        declared = schema.fields[fid].wire
        if declared != wire:
            # A known id arriving with a different wire type is not a
            # forward-compatibility case, it is a disagreement about what the field
            # MEANS, and reinterpreting it silently is how 120 becomes -60.
            # protobuf has this exact footgun: int32 and sint32 share a wire type
            # only by accident of encoding, and swapping them is wire-compatible
            # but semantically destructive. Here the tag is checked against the
            # declaration and a mismatch is a refusal.
            raise SdrError(
                f"field {fid} ({schema.fields[fid].name}) declared "
                f"{WIRE_NAME[declared]} but arrived as {WIRE_NAME[wire]}")
    if wire == T_VARINT:
        v, i = _read_varint(blob, i)
        return (v, i, blob[i - _need_varint(v):i]) if known else (_UNKNOWN, i, blob[i - _need_varint(v):i])
    if wire == T_SVARINT:
        j = i
        v, i = _read_varint(blob, i)
        if known:
            return _unzigzag(v), i, blob[j:i]
        return _UNKNOWN, i, blob[j:i]
    if wire == T_FIXED32:
        if known:
            return struct.unpack_from("<I", blob, i)[0], i + 4, blob[i:i + 4]
        return _UNKNOWN, i + 4, blob[i:i + 4]
    if wire == T_FIXED64:
        if known:
            return struct.unpack_from("<d", blob, i)[0], i + 8, blob[i:i + 8]
        return _UNKNOWN, i + 8, blob[i:i + 8]
    if wire in (T_BYTES, T_RECORD, T_PACKED):
        n, j = _read_varint(blob, i)
        body = blob[j:j + n]
        if len(body) != n:
            raise SdrError("truncated length-delimited field")
        raw = blob[i:j + n]
        # R2: decide *after* reading the length, so an unknown field is skipped
        # correctly no matter how large it is.
        if not known:
            return _UNKNOWN, j + n, raw
        if wire == T_PACKED:
            items, k = [], 0
            while k < len(body):
                x, k = _read_varint(body, k); items.append(x)
            return items, j + n, raw
        if wire == T_RECORD:
            return decode(body, schema), j + n, raw
        try:
            return body.decode("utf-8"), j + n, raw
        except UnicodeDecodeError:
            return body, j + n, raw
    raise SdrError(f"unknown wire type {wire}")


def strip(blob: bytes) -> bytes:
    """Remove preserved unknown fields, for a publisher that wants a minimal file."""
    m = decode(blob)
    m.unknown = []
    return encode(m)


# ---- the actual cold-record schemas --------------------------------------
def radio_settings():
    """One record per radio. Every field optional, so the common case is tiny and a
    firmware that adds its own fields does not break anything."""
    return Schema("radio_settings", [
        # The radio's OWN identity. It is a setting and not contact slot 0, because slot 0 is
        # a contact like any other and "delete all contacts" must not delete the user's own
        # identity. Three fields rather than a `callsign` string: see IDENTITY.md §4 and
        # tfld.contact_layout(), which uses the same identity_type / id24 / id_hi shape.
        Field(1,  "identity_type", T_VARINT, default=0),
        Field(15, "id24",         T_VARINT, default=0),
        Field(16, "id_hi",        T_BYTES,  default=b""),
        Field(17, "alias",     T_BYTES,  default=""),
        Field(2,  "volume",       T_VARINT, default=128),
        Field(3,  "squelch",      T_VARINT, default=90),
        Field(4,  "backlight",    T_VARINT, default=200),
        Field(5,  "tx_power",     T_VARINT, default=100, unit="permille"),
        Field(6,  "vox_enabled",  T_VARINT, default=0),
        Field(7,  "vox_level",    T_VARINT, default=128),
        Field(8,  "brightness",   T_VARINT, default=200),
        Field(9,  "tz_offset_min", T_SVARINT, default=0),
        Field(10, "lang",         T_BYTES, default="en"),
        Field(11, "theme",        T_VARINT, default=0),
        Field(12, "channel_slot", T_VARINT, default=0),
        Field(13, "rx_gain",      T_VARINT, default=0),
        Field(14, "aprs_interval", T_VARINT, default=0),
    ])


def vfo_state():
    """VFO state for one VFO. Deliberately a cold record: a radio has two of them."""
    return Schema("vfo_state", [
        Field(1, "vfo",     T_VARINT, required=True),
        Field(2, "rx_hz",   T_VARINT),
        Field(3, "tx_hz",   T_VARINT),
        Field(4, "preset",  T_VARINT),
        Field(5, "band",    T_VARINT),
        Field(6, "step_hz", T_VARINT),
        Field(7, "offset",  T_FIXED32),
    ])
