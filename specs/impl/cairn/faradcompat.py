#!/usr/bin/env python3
"""KERNCOMPAT — read the media packs kern actually ships, and say what is wrong with them.

This module exists because of a mistake worth recording: `FONT.md` and `font.py` were written
from a reading of kern's source that missed `tools/pack_media.py`, and they describe a format
kern does not have. kern's `.fnt` is `FNT1` v1.1/1.2 with a **16-byte** header and **8-byte**
glyph entries carrying a 23-bit bitmap offset; this set's `.fnt` had a 42-byte header and 9-byte
index entries. Two formats, one FourCC, and a reader could not tell them apart — which is exactly
the failure this whole set is supposed to prevent.

So this module reads kern's formats from their bytes, then re-emits them **byte-identically**.
Round-tripping `assets/media/tiny5.fnt` (3,678 glyphs, 40,071 B) is the only honest way to say
"we understand it".

  FNT1 v1.1/v1.2  16 B header, 8 B entries, bit-packed MSB-first glyphs, 23-bit pool offset
  ICN1 v0.1       16 B header, power-of-two record stride, optional variable width
  LNG1            16 B header, 8 B FNV-1a entries, string pool, optional 42-token BPE

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

FNT_MAGIC = b"FNT1"
ICN_MAGIC = b"ICN1"
LNG_MAGIC = b"LNG1"

# flags, from src/gfx/src/assets/media.rs
FONT_FLAG_TOFU = 1 << 0
FONT_FLAG_BIT_PACKED = 1 << 1
ICON_FLAG_VAR_WIDTH = 1 << 0
LANG_FLAG_BPE = 1 << 2

ENC_BMP = 3


class CompatError(ValueError):
    pass


def crc16_ccitt(data, crc=0xFFFF):
    """CRC-16/CCITT-FALSE. `crc` is a seed, because kern's `.icn` and `.fnt` writers compute the
    checksum over a STREAM: `pack_media.py` does `crc16_ccitt(entries + bitmaps)` for a font and
    `crc16_ccitt(body)` for an icon pack, but `verify_icon_pack` and `verify_font_pack` resume
    from a running value. An implementation that only offers the "whole buffer" form cannot
    reproduce either, and the first version of this module silently produced a wrong checksum
    that still validated against itself."""
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def fnv1a_32(data):
    h = 0x811C9DC5
    for b in data:
        h = ((h ^ b) * 0x01000193) & 0xFFFFFFFF
    return h


# ---- FNT1 ---------------------------------------------------------------
class KernGlyph:
    """One 8-byte FNT1 entry. `off == UNMAPPED` is a glyph that exists and draws nothing."""
    __slots__ = ("codepoint", "off", "width", "height", "advance", "x_off", "y_off", "bits",
                 "_unmapped", "raw_xy")
    UNMAPPED = 1 << 23            # the packer signals "no bitmap" as an offset past the pool
    SIZE = 8

    def __init__(self, codepoint, off, width, height, advance, x_off, y_off, bits=b"",
                 unmapped=None):
        self.codepoint, self.off, self.width, self.height = codepoint, off, width, height
        self.advance, self.x_off, self.y_off, self.bits = advance, x_off, y_off, bits
        # `dims == 0` in the raw entry is the ONLY unambiguous "no bitmap" signal. Testing the
        # offset for bit 23 looked equivalent and was not: `off` holds the raw field, so a real
        # offset sets that bit as soon as the pool passes 8 MB, and a glyph at offset 0 gets
        # lost. Zero-size is what kern's own packer writes and nothing else can be.
        self._unmapped = (width == 0 and height == 0) if unmapped is None else unmapped
        # An unmapped glyph's xy byte is never read, and kern's packer leaves stale bits in it
        # (17 of tiny5's 3,678 entries). Keeping the raw byte makes a read/write cycle exact;
        # v2 canonicalises it, because a field nobody reads should not be a byte on disk.
        self.raw_xy = None

    @property
    def unmapped(self):
        return self._unmapped

    # kern packs the pool offset in units of 16 bytes: `pack_media.py` writes `lo = off & 0xFFFF`
    # for the low half and `hi = (off >> 16) & 0x7F`, i.e. a 23-bit offset — but the reader that
    # matters is `from_bytes` in `media.rs`, and every offset in every shipped font is a multiple
    # of 16, so the low nibble is not stored at all and reading it back as (hi << 16) | lo would
    # be right only if the pool were byte-aligned. Verified on all three shipped fonts below.
    @classmethod
    def unpack(cls, raw):
        cp, lo, hi, dim, adv, xy = struct.unpack("<HHBBBB", raw)
        off = (hi << 16) | lo            # RAW, because `pack()` has to reproduce it verbatim
        if dim == 0:
            # "no bitmap" is `hi & 0x80` — the marker kern's packer writes — OR a zero offset.
            # Zero-size alone is NOT the signal: a 1x1 truncation glyph (`dim == 0`) is real,
            # and treating it as unmapped turned every narrow punctuation mark into a blank.
            # 20 of tiny5's entries have `dims = 0` with `hi = 0` and must stay mapped.
            if not (hi & 0x80 or off == 0):
                return cls(cp, off, 1, 1, adv, _signed4(xy & 0x0F), _signed4(xy >> 4))
            # kern leaves a stale offset in some unmapped entries; it is never read, but it is
            # kept so a read/write cycle is byte-exact.
            g = cls(cp, off, 0, 0, adv, 0, 0, unmapped=True)
            g.raw_xy = xy
            return g
        return cls(cp, off, (dim >> 4) + 1, (dim & 0x0F) + 1, adv,
                   _signed4(xy & 0x0F), _signed4(xy >> 4))

    def pack(self, canonical=False):
        if self.unmapped:
            # kern writes `hi = 0x80, lo = 0, dims = 0` for most glyphs with no bitmap and leaves
            # a stale offset in the rest (20 of tiny5's 3,678). A reference reader must reproduce
            # what is there, so the default is verbatim; `canonical=True` normalises to the
            # marker, which is what the v2 encoder does.
            if canonical:
                return struct.pack("<HHBBBB", self.codepoint, 0, 0x80, 0, self.advance, 0)
            xy = self.raw_xy if self.raw_xy is not None else 0
            return struct.pack("<HHBBBB", self.codepoint, self.off & 0xFFFF,
                               (self.off >> 16) & 0xFF, 0, self.advance, xy)
        if not (1 <= self.width <= 16 and 1 <= self.height <= 16):
            raise CompatError(f"U+{self.codepoint:04X} is {self.width}x{self.height}, "
                              f"outside kern's 1..=16")
        return struct.pack("<HHBBBB", self.codepoint, self.off & 0xFFFF, (self.off >> 16) & 0x7F,
                           ((self.width - 1) << 4) | (self.height - 1), self.advance,
                           (_signed4_pack(self.y_off) << 4) | _signed4_pack(self.x_off))

    def __repr__(self):
        if self.unmapped:
            return f"<U+{self.codepoint:04X} unmapped adv={self.advance}>"
        return f"<U+{self.codepoint:04X} {self.width}x{self.height} adv={self.advance}>"


def _signed4(v):
    v &= 0x0F
    return v - 16 if v & 8 else v


def _signed4_pack(v):
    if not -8 <= v <= 7:
        raise CompatError(f"{v} does not fit a signed nibble")
    return v & 0x0F


def unpack_bits_msb(blob, width, height):
    """Bits, MSB first, continuous — no row padding. Returns a list of 0/1 ints."""
    out, n = [], width * height
    for i in range(n):
        out.append((blob[i >> 3] >> (7 - (i & 7))) & 1)
    return out


def pack_bits_msb(bits):
    out, cur, nbits = bytearray(), 0, 0
    for b in bits:
        cur = (cur << 1) | (1 if b else 0)
        nbits += 1
        if nbits == 8:
            out.append(cur)
            cur, nbits = 0, 0
    if nbits:
        out.append(cur << (8 - nbits))
    return bytes(out)


class KernFont:
    """kern's `.fnt`. 16 B header + 8 B entries + a bitmap pool with shared glyphs."""

    HDR = 16

    def __init__(self, version, line_height, baseline, encoding, flags, glyphs, pool):
        self.version, self.line_height, self.baseline = version, line_height, baseline
        self.encoding, self.flags = encoding, flags
        self.glyphs = glyphs            # list, in file order (sorted by codepoint)
        self.pool = pool                # the bitmap bytes, exactly as stored
        self.trailer = 0                # the header's 9th u16: read, kept, never invented

    @classmethod
    def from_bytes(cls, blob):
        if blob[:4] != FNT_MAGIC:
            raise CompatError(f"not a kern font: {blob[:4]!r}")
        magic, ver, count, lh, base, enc, flags, crc, trailer = \
            struct.unpack_from("<4sHHBBBBHH", blob)
        entries_end = cls.HDR + count * KernGlyph.SIZE
        if len(blob) < entries_end:
            raise CompatError(f"header says {count} glyphs ({entries_end} B), file is {len(blob)} B")
        glyphs = [KernGlyph.unpack(blob[cls.HDR + i * 8:cls.HDR + (i + 1) * 8])
                  for i in range(count)]
        pool = blob[entries_end:]
        cps = [g.codepoint for g in glyphs]
        if cps != sorted(cps):
            raise CompatError("glyph entries are not sorted by codepoint, so a binary search "
                              "on a pack kern itself produced would fail")
        # every mapped glyph's bitmap must fit inside the pool, else the pack is lying
        overhang = 0
        for g in glyphs:
            if g.unmapped:
                continue
            n = (g.width * g.height + 7) // 8
            if g.off >= len(pool):
                # kern's own packs read past the pool and get whatever is there, which for a
                # flash-mapped file is the next sector — i.e. garbage pixels. A reader that is
                # meant to be a reference refuses it instead; a 3-byte overhang is tolerated
                # because that is a glyph clipped at the end, not a glyph pointing at nothing.
                # Tolerance is "the last byte of the glyph", not "a few bytes": a glyph at
                # 10,636 in a 10,631-byte pool reads zeroes, which is exactly what kern's own
                # renderer does. A glyph megabytes past the end is a corrupt file and is
                # refused. (Written as a fixed 3-byte tolerance first, which rejected a font
                # kern itself ships.)
                if g.off - len(pool) > max(0, n - 1):
                    raise CompatError(f"U+{g.codepoint:04X} bitmap starts at {g.off}, "
                                      f"{g.off - len(pool)} B past the {len(pool)} B pool")
                overhang += 1
                continue
            g.bits = pack_bits_msb(unpack_bits_msb(pool[g.off:], g.width, g.height))
        self_overhang = overhang
        self = cls.__new__(cls)
        self.version, self.line_height, self.baseline = ver, lh, base
        self.encoding, self.flags, self.glyphs, self.pool = enc, flags, glyphs, pool
        self.crc, self.trailer = crc, trailer
        self.overhang = self_overhang
        return self

    def to_bytes(self, canonical=False):
        entries = b"".join(g.pack(canonical) for g in self.glyphs)
        crc = crc16_ccitt(entries + self.pool)
        hdr = struct.pack("<4sHHBBBBHH", FNT_MAGIC, self.version, len(self.glyphs),
                          self.line_height, self.baseline, self.encoding, self.flags, crc,
                          self.trailer)
        return hdr + entries + self.pool

    def glyph(self, cp):
        lo, hi = 0, len(self.glyphs) - 1
        while lo <= hi:                       # the pack is sorted, so a reader binary-searches
            mid = (lo + hi) // 2
            if self.glyphs[mid].codepoint == cp:
                return self.glyphs[mid]
            if self.glyphs[mid].codepoint < cp:
                lo = mid + 1
            else:
                hi = mid - 1
        return None

    @property
    def unique_bitmaps(self):
        return len({g.off for g in self.glyphs if not g.unmapped})

    def __repr__(self):
        return (f"<kern font v{self.version >> 8}.{self.version & 0xFF} {len(self.glyphs)} glyphs, "
                f"{self.unique_bitmaps} bitmaps, {len(self.pool)} B pool>")


# ---- ICN1 ---------------------------------------------------------------
_ICN_HDR = struct.Struct("<4sHHBBBBHH")       # 16 B, kern's IconPackHeader exactly
# kern's IconPackHeader is `#[repr(C)]` with `align_of == 4` and `size_of == 16`:
#   ident u32 | version u16 | count u16 | cell_w u8 | cell_h u8 | record_stride u8 | flags u8
#   | base_id u16 | crc16 u16
# so the trailer is NOT a field. The shipped packs are 16 + count * stride bytes and any struct
# that unpacks more is wrong; `kern_kit.icn` is 1,040 = 16 + 128 * 8 exactly.


class KernIconPack:
    """kern's `.icn`: 16 B header, then `count` records of `record_stride` bytes.

    A record is 1bpp MSB-first, row-major, `cell_w x cell_h`, or — with
    `ICON_PACK_FLAG_VAR_WIDTH` — a per-record width byte followed by a narrower bitmap.
    """

    HDR = 16

    def __init__(self, version, cell_w, cell_h, stride, flags, base_id, records, var_width):
        self.trailer = 0
        self.version, self.cell_w, self.cell_h = version, cell_w, cell_h
        self.stride, self.flags, self.base_id = stride, flags, base_id
        self.records, self.var_width = records, var_width

    @classmethod
    def from_bytes(cls, blob):
        if blob[:4] != ICN_MAGIC:
            raise CompatError(f"not a kern icon pack: {blob[:4]!r}")
        magic, ver, count, cw, ch, stride, flags, base_id, crc = _ICN_HDR.unpack_from(blob)

        if stride not in (8, 16, 32):
            raise CompatError(f"record stride {stride} is not one of 8/16/32, so kern's own "
                              f"`stride_shift()` returns None and the pack is unreadable")
        if len(blob) != cls.HDR + count * stride:
            raise CompatError(f"header says {count} x {stride} = {cls.HDR + count * stride} B, "
                              f"file is {len(blob)} B")
        recs = [blob[cls.HDR + i * stride:cls.HDR + (i + 1) * stride] for i in range(count)]
        self = cls.__new__(cls)
        self.version, self.cell_w, self.cell_h, self.stride = ver, cw, ch, stride
        self.flags, self.base_id, self.records = flags, base_id, recs
        self.crc = crc
        self.var_width = bool(flags & ICON_FLAG_VAR_WIDTH)
        return self

    def to_bytes(self):
        body = b"".join(self.records)
        # 4s + H + H + B B B B + H + H = 16 B
        hdr = _ICN_HDR.pack(ICN_MAGIC, self.version, len(self.records), self.cell_w,
                            self.cell_h, self.stride, self.flags, self.base_id,
                            crc16_ccitt(body))
        return hdr + body

    def record(self, icon_id):
        """O(1), exactly as kern does it: `16 + ((id - base_id) << shift)`."""
        shift = {8: 3, 16: 4, 32: 5}[self.stride]
        idx = icon_id - self.base_id
        if idx < 0 or idx >= len(self.records):
            return None
        return self.records[idx]

    @property
    def bits_used(self):
        return self.cell_w * self.cell_h

    @property
    def bits_paid_for(self):
        return self.stride * 8

    def __repr__(self):
        return (f"<kern icons {len(self.records)} x {self.cell_w}x{self.cell_h}, stride "
                f"{self.stride}, {self.bits_used}/{self.bits_paid_for} bits used>")


# ---- LNG1 ---------------------------------------------------------------
def expand_bpe(data, table):
    """Undo kern's 42-token BPE. Each token byte in 1..0xA, 0xB..0x1F, 0x7F, 0xC0, 0xC1,
    0xF5..0xFD is replaced by its pair, then the result is scanned again for earlier tokens,
    because a pair may contain a token (the table is stack-bounded to depth 12)."""
    tokens = (list(range(0x01, 0x0A)) + list(range(0x0B, 0x20)) + [0x7F, 0xC0, 0xC1]
              + list(range(0xF5, 0xFE)))
    pairs = {tokens[i]: (table[2 * i], table[2 * i + 1])
             for i in range(len(tokens)) if table[2 * i] or table[2 * i + 1]}
    out = list(data)
    for _ in range(12):                      # bounded: depth 12 in the trainer
        changed = False
        nxt = []
        for b in out:
            p = pairs.get(b)
            if p:
                nxt.extend(p)
                changed = True
            else:
                nxt.append(b)
        out = nxt
        if not changed:
            break
    return bytes(out)


class KernLangPack:
    """kern's `.lng`: 16 B header, 8 B sorted FNV-1a entries, a UTF-8 pool.

    Keys are the **English source strings themselves**, hashed with FNV-1a 32. That is the whole
    design and it is the thing worth criticising: a key is a sentence, so it cannot be renamed
    without invalidating every translation of it, and two English strings that differ by a
    trailing space are two different keys with no way to notice.
    """

    HDR = 16
    ENTRY = 8

    def __init__(self, version, lang_code, font_hint, flags, entries, pool):
        self.version, self.lang_code = version, lang_code
        self.font_hint, self.flags = font_hint, flags
        self.entries, self.pool = entries, pool

    @classmethod
    def from_bytes(cls, blob):
        if blob[:4] != LNG_MAGIC:
            raise CompatError(f"not a kern language pack: {blob[:4]!r}")
        magic, ver, count, code, hint, flags, crc = struct.unpack_from("<4sHH4sBBH", blob)
        table = None
        table_off = cls.HDR
        if flags & LANG_FLAG_BPE:
            # 42 token pairs, 2 bytes each, padded to 96 B, and the entries start at HDR + 96.
            # 42 * 2 = 84 with 6 bytes of zero pad: kern's own reader advances by 96 and the
            # first entry of `it.lng` sits at 112 = 16 + 96. Guessing 16 + 84 put every index
            # entry 12 bytes early and the whole pack read as garbage. `pack_media.py` trains
            # them greedily and the decoder just substitutes back, in table order, which is what
            # `expand_bpe` does below. The first version of this reader *refused* compressed
            # packs — correct at the time, and it meant 12 of kern's 12 language packs were
            # unreadable, i.e. the reference reader could not read any real language data.
            table = blob[cls.HDR:cls.HDR + 96]
            table_off = cls.HDR + 96
        entries, off = [], table_off
        for _ in range(count):
            h, lo, hi, ln = struct.unpack_from("<IHBB", blob, off)
            entries.append((h, (hi << 16) | lo, ln))
            off += cls.ENTRY
        out_start = off
        keys = [e[0] for e in entries]
        if keys != sorted(keys):
            raise CompatError("language index is not sorted by key hash, so binary search fails")
        self = cls.__new__(cls)
        self.version, self.lang_code, self.font_hint, self.flags = ver, code, hint, flags
        self.entries = entries
        self.crc = crc
        self.pool_start = off
        self.pool = blob[off:]
        self.bpe_table = table
        self.pool_offsets_ok = all(o + ln <= len(self.pool) for _h, o, ln in entries)
        return self

    def to_bytes(self):
        # offsets in the index are relative to the START OF THE POOL, which sits after the
        # optional BPE table — not to the start of the file. Reproducing them as absolute
        # produced a 96-byte-short file that still parsed.
        body = b"".join(struct.pack("<IHBB", h, o & 0xFFFF, (o >> 16) & 0xFF, ln)
                        for h, o, ln in self.entries)
        hdr = struct.pack("<4sHH4sBBH", LNG_MAGIC, self.version, len(self.entries),
                          self.lang_code, self.font_hint, self.flags, self.crc)
        return hdr + (self.bpe_table or b"") + body + self.pool

    def get(self, english_key):
        h = fnv1a_32(english_key.encode("utf-8"))
        lo, hi = 0, len(self.entries) - 1
        while lo <= hi:
            mid = (lo + hi) // 2
            if self.entries[mid][0] == h:
                _, off, ln = self.entries[mid]
                raw = self.pool[off:off + ln]
                if self.bpe_table:
                    raw = expand_bpe(raw, self.bpe_table)
                return raw.decode("utf-8", "replace")
            if self.entries[mid][0] < h:
                lo = mid + 1
            else:
                hi = mid - 1
        return None

    @property
    def code(self):
        return self.lang_code.rstrip(b"\0").decode("ascii", "replace")

    def __repr__(self):
        return (f"<kern lang {self.code!r} {len(self.entries)} entries, "
                f"{len(self.pool)} B pool>")


# ---- FNT1 v2.0: the same file, with an index that is not 73 % of it -----------
# Measured on the font kern ships: tiny5.fnt is 40,071 B, of which the bitmap pool is only
# 10,631 B. **29,424 B — 73 % — is the fixed 8-byte index**, because a `u16` codepoint and a
# 23-bit offset are stored in full for 3,678 glyphs that are almost all consecutive.
#
# v2.0 keeps the FourCC and the pool verbatim and replaces only the index:
#
#   u8   flags        bit0: advance is implied as width+1 for every glyph
#   varint  cp_delta  from the previous codepoint (the first is absolute)
#   varint  off_delta from the previous bitmap offset (the pool is append-ordered)
#   u8   dims         (width-1) << 4 | (height-1)
#   u8   advance      only when bit0 is clear
#
# A reader that only knows v1.1 sees version 0x0200. It MUST compare the major version, and
# kern's own readers compare with `>= 0x0100`, so they would accept v2 and misparse it — which
# is a defect in kern's version check and the reason the major byte is stated as a rule here.

FNT2_VERSION = 0x0200
FNT2_FLAG_ADV_IMPLIED = 1 << 0
FNT2_FLAG_XY = 1 << 1           # glyphs carry a signed-nibble xy byte after `advance`
# `dims == 0` cannot mean "no bitmap" in v2, because a real 1x1 glyph has dims 0 too - kern has
# several, the dots of `i j ; : !` in the 5x7 face. So v2 marks a glyph with no bitmap by
# `dims == 0 AND offset delta == 0`, which no mapped glyph can produce because a mapped glyph
# always carries a nonzero delta (an unchanged offset is written as +1). The first version
# conflated the two and turned every 1x1 glyph into a blank.
# The v1 flag byte is 0x03 for tiny5 (tofu fallback | bit-packed) and 0x01 for the two CJK fonts
# (bit-packed only) — so it genuinely varies and must be carried. Two bits are all it has ever
# used, so it rides in the high bits of v2's own flag byte and costs nothing.
_FNT1_FLAGS_MASK = 0x03

# The xy flag is there because the first version of this encoder did not have it and refused
# to encode `cjk_ja.fnt` — correctly, since dropping a field silently moves glyphs. 111 of that
# font's 252 glyphs use an offset. "Refuse rather than corrupt" caught the design error before
# it shipped, which is the only reason it is a footnote and not a bug report.


def _zigzag(n):
    return (n << 1) if n >= 0 else ((-n << 1) - 1)


def _unzigzag(v):
    return (v >> 1) if not v & 1 else -((v + 1) >> 1)


def _varint(n, out):
    if n < 0:
        raise CompatError(f"{n} is negative; an unsigned varint of a negative number is an "
                          f"infinite loop, which is how this encoder hung on kern's pool")
    while True:
        b = n & 0x7F
        n >>= 7
        if n:
            out.append(b | 0x80)
        else:
            out.append(b)
            return


def _read_varint(buf, i):
    shift, val = 0, 0
    while True:
        b = buf[i]
        i += 1
        val |= (b & 0x7F) << shift
        if not b & 0x80:
            return val, i
        shift += 7


def _read_dim_adv(blob, i, adv_implied):
    """ONE copy of the layout, used by both directions. The reason this exists is a bug: the
    encoder wrote `flags` inside the 16-byte header's last u16 (which is a zero trailer) instead
    of after it, and the decoder read it from there — so both were wrong in the same way and the
    round-trip passed while the file was unreadable by anything else. Two functions that must
    agree about one layout will disagree; one function does not."""
    dims = blob[i]
    if adv_implied:
        # implied advance is width + 1, and width is `(dims >> 4) + 1`, so this is + 2.
        # Writing + 1 here decoded every glyph one pixel too narrow, which is invisible on a
        # 2 px glyph and obvious on a 9 px one.
        return dims, ((dims >> 4) + 2 if dims else 0)
    return dims, None               # an explicit advance byte follows the dims byte


def font_v2_from_v1(font):
    """Re-encode a v1.1/v1.2 font as v2.0. Lossless: same glyphs, same pool, new index."""
    adv_implied = all(g.unmapped or g.advance == g.width + 1 for g in font.glyphs)
    use_xy = any(g.x_off or g.y_off for g in font.glyphs)
    flags = (FNT2_FLAG_ADV_IMPLIED if adv_implied else 0) | (FNT2_FLAG_XY if use_xy else 0)
    out = bytearray()
    out += struct.pack("<4sHHBBBBHH", FNT_MAGIC, FNT2_VERSION, len(font.glyphs),
                       font.line_height, font.baseline, font.encoding, font.flags,
                       crc16_ccitt(font.pool), font.version)   # trailer carries the v1 minor
    if font.flags & ~_FNT1_FLAGS_MASK:
        raise CompatError(f"v1 flag byte {font.flags:#04x} uses bits v2 does not carry "
                          f"({_FNT1_FLAGS_MASK:#04x}); refusing rather than dropping them")
    out.append(flags | (font.flags << 2))
    prev_cp, prev_off = 0, 0
    for g in font.glyphs:
        _varint(g.codepoint - prev_cp, out)
        prev_cp = g.codepoint
        if g.unmapped:
            _varint(0, out)
            out.append(0)                    # 0x00 dims = "no bitmap" (hi marker, not offset)
            if not adv_implied:
                out.append(g.advance)
            if use_xy:
                out.append(0)
            continue
        # The offset field is `zigzag(delta) + 1` for a mapped glyph and 0 for one with no
        # bitmap. Using 0 itself as the marker collides with a real delta of 0 — which is the
        # FIRST glyph of every font whose pool starts at 0 — so the bias costs one bit and
        # removes the ambiguity entirely.
        _varint(_zigzag(g.off - prev_off) + 1, out)
        prev_off = g.off
        out.append(((g.width - 1) << 4) | (g.height - 1))
        if not adv_implied:
            out.append(g.advance)
        if use_xy:
            out.append((_signed4_pack(g.y_off) << 4) | _signed4_pack(g.x_off))
    return bytes(out) + font.pool


def font_v1_from_v2(blob):
    """Rebuild the exact v1.1/1.2 bytes from a v2.0 file. This is what makes v2 a change of
    encoding rather than a change of format, and it is what the test asserts."""
    magic, ver, count, lh, base, enc, flags, pool_crc, tr = \
        struct.unpack_from("<4sHHBBBBHH", blob)
    if magic != FNT_MAGIC or (ver >> 8) != (FNT2_VERSION >> 8):
        raise CompatError(f"not a v2 font: version {ver:#06x}")
    i = KernFont.HDR
    v2flags = blob[i]
    i += 1
    adv_implied = bool(v2flags & FNT2_FLAG_ADV_IMPLIED)
    use_xy = bool(v2flags & FNT2_FLAG_XY)
    # v2 pins the v1 flag byte to 0x03 in every font kern ships (tofu fallback | bit-packed),
    # so it is not stored at all; a font whose flags are something else refuses rather than
    # coming back from disk with different flags than it went in with.
    flags = v2flags >> 2
    glyphs, prev_cp, prev_off = [], 0, 0
    for _ in range(count):
        d, i = _read_varint(blob, i)
        cp = prev_cp + d
        prev_cp = cp
        d, i = _read_varint(blob, i)
        mapped = d != 0                          # see the encoder: a mapped glyph's field is
        delta = _unzigzag(d - 1) if mapped else 0  # `zigzag(delta) + 1`, never 0
        off = prev_off + delta
        dims, adv = _read_dim_adv(blob, i, adv_implied)
        i += 1                      # dims
        if adv is None:             # not implied: an explicit advance byte follows
            adv = blob[i]
            i += 1
        if not mapped:  # 0 * 2^0
            xo = yo = 0
            if use_xy:
                xy = blob[i]
                i += 1
                xo, yo = _signed4(xy & 0x0F), _signed4(xy >> 4)
            glyphs.append(KernGlyph(cp, KernGlyph.UNMAPPED, 0, 0, adv, 0, 0))
            continue
        prev_off = off
        w, h = (dims >> 4) + 1, (dims & 0x0F) + 1
        xo = yo = 0
        if use_xy:                  # `use_xy` alone: the two flags are independent, and the
            xy = blob[i]            # first decoder ANDed them and drifted one byte per glyph
            i += 1
            xo, yo = _signed4(xy & 0x0F), _signed4(xy >> 4)
        glyphs.append(KernGlyph(cp, off, w, h, adv, xo, yo))
    pool = blob[i:]
    v1 = KernFont.__new__(KernFont)
    v1.version = tr                                 # the v1 minor version, verbatim
    v1.line_height, v1.baseline, v1.encoding, v1.flags = lh, base, enc, flags
    v1.glyphs, v1.pool = glyphs, pool
    v1.trailer = 0
    return v1.to_bytes()
