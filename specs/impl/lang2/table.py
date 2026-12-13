#!/usr/bin/env python3
"""table — one language's strings, under the set's one envelope.

The format is `LANG.md`. Three decisions are the whole design and each of them replaced
something worse:

1. **The key is `fnv1a_32` of the English text.** There is no assigned id, no registry, no
   counter to keep in step across twenty languages, and nothing a translator has to be told
   about except the sentence in front of them. The previous format (`STR1`) gave every string
   a `u16` and measured 21.1 B/string on real text against this table's 20.4 -- an assigned
   identity costs more *and* buys less, because adding a string renumbers or appends.

2. **Two orders.** The index is sorted by key so a lookup is a binary search and a duplicate
   is detectable. The pool is sorted by text so front-coding pays: it shares a prefix with
   the previous string in *text* order. One order cannot do both jobs, and a first draft that
   tried saved 0.3 % where this saves 20.7 %.

3. **Whole sentences.** A translation unit is a complete English string. `kern`'s packs store
   fragments -- 84.8 % of its 1,168 stored texts are pieces of a sentence glued together at
   draw time -- and a translator looking at a fragment cannot reorder the sentence they are
   translating. That is not a localisation format, it is a compression format that happens to
   contain words.

Licence: CC0-1.0
"""
from __future__ import annotations

import functools
import struct
import zlib

import kx.envelope as E
from kx.envelope import File, Tlv, EnvelopeError, K_LANG, T_LOCALE, crc32

from . import corpus as C

KIND = K_LANG                    # the family's id for a string table; there is no "STR1"
VERSION = 3

# **Format flags, in the format's own header.** The envelope's flag byte describes the
# envelope (endianness of the body, which seal, whether an extension area follows, whether the
# body streams). These describe the strings. Putting them in the same byte would mean the
# envelope quietly knows what a string is.
F_NOTES = 1 << 0                 # a note table follows the pool
F_FRONT = 1 << 1                 # the pool is front-coded against its predecessor
F_UTF8 = 1 << 2                  # the pool is UTF-8; clear means one byte per glyph
FLAGS_ALL = 0x07

# **The body, not the file.** The file begins with the envelope's 14 bytes; what follows is a
# 7-byte header, and every field in it says something the envelope does not. The first draft
# carried its own 20-byte header with a kind, a version and a CRC-32 in it: a second envelope,
# two hundred lines away from the first one, which is the defect `LANG.md` §7 accuses `STR1` of.
HDR = struct.Struct("<HHHB")     # 7 B: entries, note_count, pool_len, flags
ENTRY = struct.Struct("<IHBB")   # 8 B: key, off, len, shared_prefix
NOTE = struct.Struct("<HH")      # 4 B: entry index, offset of the note text

MAX_TEXT = 255                   # §6: a longer string needs a different form

# `pool_off` is not stored: the pool begins at `4 + HDR + entries * ENTRY`, and a reader that
# computes it cannot be given a wrong one. A stored offset here would be a second copy of
# arithmetic the reader already does, which is how `kern`'s own packs came to have two layouts.
BODY_CRC = struct.Struct("<I")   # the body's own CRC-32, because `F_CRC32` says there is one

assert isinstance(KIND, int)


class LangError(ValueError):
    pass


def _as_lang_error(fn):
    """`EnvelopeError` is the envelope's; a caller of this module should not have to know.

    `functools.wraps` is not decoration: without it `from_bytes` reports its signature as
    `(*a, **k)`, and group 29's whole-file-reader rule -- one required argument -- read that as
    two and failed. A wrapper that erases the interface it wraps has changed the interface.
    """
    @functools.wraps(fn)
    def wrapped(*a, **k):
        try:
            return fn(*a, **k)
        except EnvelopeError as e:
            raise LangError(str(e)) from None
    return wrapped


def _tag_of(blob_tag: bytes) -> str:
    """BCP-47, and the default language is the *absence* of a tag.

    The first draft used a `u16` registered tag and a module `tags.py` to hold the registry.
    A registry of numbers whose only meaning is in another file is the same defect as a table
    of assigned string ids, one level up: somebody has to allocate, somebody has to keep it in
    step, and the file cannot say what language it is without the other file. `it`, `pt-BR`
    and `zh-Hans` are five, seven and seven bytes and readable in a hex dump.
    """
    return blob_tag.decode("ascii") if blob_tag else "en"


class Table:
    """One language's strings. Sorted on write, verified on read."""

    def __init__(self, lang, pairs, notes=None, front=True, utf8=True):
        """`pairs` is `[(english, translated)]`; the key is computed, never supplied.

        `lang` is a BCP-47 tag. It used to be a `u16` in a registry kept in another file, and
        a number that means something only elsewhere is the defect this format replaced one
        level down, so a number here now gets the name it would have had: `432` is not a
        language, and the format refuses rather than inventing a tag for it.
        """
        if isinstance(lang, int):
            raise LangError(
                f"{lang} is a registered number, not a language: pass a BCP-47 tag such as "
                f"'es' or 'pt-BR', because a table that cannot say what language it is "
                f"without a second file has the defect this format exists to remove")
        self.lang = lang or "en"
        self.front = front
        self.utf8 = utf8
        self.notes = notes or {}          # {english: note}
        items = {}
        for english, translated in pairs:
            key = C.fnv1a32(english)
            if key in items and items[key][0] != english:
                raise LangError(
                    f"two different strings hash to {key:#010x}: "
                    f"{items[key][0]!r} and {english!r}")
            items[key] = (english, translated)
        self.items = items                # {key: (english, translated)}

    def __len__(self):
        return len(self.items)

    # -- writing ----------------------------------------------------------
    def to_bytes(self):
        """Index by key, pool by text. Two orders, because there are two jobs."""
        keys = sorted(self.items)
        texts = [(k, self.items[k][1].encode("utf-8" if self.utf8 else "latin-1"))
                 for k in keys]
        for k, text in texts:
            if len(text) > MAX_TEXT:
                raise LangError(f"{len(text)} B is over the {MAX_TEXT} B entry limit: "
                                f"{self.items[k][0]!r}")
        pool = bytearray()
        offs = []
        prev = b""
        if self.front:
            for k, text in sorted(texts, key=lambda kt: kt[1]):
                shared = 0
                limit = min(len(prev), len(text))
                while shared < limit and prev[shared] == text[shared]:
                    shared += 1
                # A text that is an exact prefix of its predecessor must still consume a
                # byte: with a zero-length suffix the pool offsets of two entries coincide
                # and the reader cannot tell which one it is looking at. This bit me on 47 of
                # RadioFoundry's 1,152 strings (`No se pudo guardar` after `Not saved`).
                if shared == len(text):
                    shared -= 1
                offs.append((len(pool), len(text) - shared, shared))
                pool += text[shared:]
                prev = text
        else:
            for k, text in sorted(texts, key=lambda kt: kt[1]):
                offs.append((len(pool), len(text), 0))
                pool += text
        # the pool order above decided the offsets; the index records them in *key* order
        index = bytearray()
        pool_off = {k: i for i, (k, _t) in enumerate(sorted(texts, key=lambda kt: kt[1]))}
        for k, _text in texts:
            off, ln, shared = offs[pool_off[k]]
            index += ENTRY.pack(k, off, ln, shared)
        flags = (F_FRONT if self.front else 0) | (F_UTF8 if self.utf8 else 0)
        note_blob = b""
        note_count = 0
        if self.notes:
            flags |= F_NOTES
            idx = bytearray()
            text = bytearray()
            for i, (k, _t) in enumerate(texts):
                english = self.items[k][0]
                if english in self.notes:
                    idx += NOTE.pack(i, len(text))
                    text += self.notes[english].encode("utf-8") + b"\x00"
            note_count = len(idx) // NOTE.size
            note_blob = bytes(idx) + bytes(text)
        packed = bytes(index) + bytes(pool) + note_blob
        head = HDR.pack(len(keys), note_count, len(pool), flags)
        body = BODY_CRC.pack(crc32(packed)) + head + packed
        # the default language carries **no tag**: absence is the default, so a radio with one
        # language spends zero bytes saying so and a reader defaults to English
        tlvs = [] if self.lang == "en" else [Tlv(T_LOCALE, self.lang.encode("ascii"))]
        return File(KIND, VERSION, flags=E.F_CRC32, tlvs=tlvs, body=body).to_bytes()

    # -- reading ----------------------------------------------------------
    @classmethod
    @_as_lang_error
    def from_bytes(cls, blob):
        outer = File.parse(blob, sub=BODY_CRC.size + HDR.size)
        if outer.kind != KIND:
            raise LangError(f"kind {outer.kind:#04x}, this reader speaks {KIND:#04x}")
        if outer.version != VERSION:
            # **A different version is a different file, not a file to interpret.** The set's
            # rule (`CAIRN.md` §2.4): a reader refuses what it does not know rather than
            # reading the fields it recognises out of a layout that has moved.
            raise LangError(f"version {outer.version}, this reader speaks {VERSION}")
        if not outer.flags & E.F_CRC32:
            raise LangError("a language table without its body seal")
        sub, body = outer.sub, outer.body
        if len(sub) != BODY_CRC.size + HDR.size:
            raise LangError("shorter than its own 11-byte body header")
        (crc,) = BODY_CRC.unpack_from(sub)
        packed = body
        if zlib.crc32(packed) & 0xFFFFFFFF != crc:
            # The seal covers the index, the pool *and* the notes. The first draft sealed up
            # to the note table, so a file with notes failed its own check -- found by group
            # 46, which writes a table with notes and reads it back.
            raise LangError("crc32 mismatch over the index, pool and notes")
        n, note_count, pool_len, flags = HDR.unpack_from(sub, BODY_CRC.size)
        if flags & ~FLAGS_ALL:
            raise LangError(f"flags {flags:#04x} include an unstated format bit")
        if note_count > n:
            raise LangError(f"{note_count} notes for {n} entries")
        base = 0
        index_end = base + n * ENTRY.size
        if index_end + pool_len > len(body):
            raise LangError(f"a {pool_len} B pool does not fit after the index")
        pool = []
        for i in range(n):
            k, off, ln, shared = ENTRY.unpack_from(body, i * ENTRY.size)
            if off + ln > pool_len:
                raise LangError(f"entry {i} runs past the pool")
            pool.append((off, k, shared, ln))
        rebuilt = {}
        prev = b""
        for off, k, shared, ln in sorted(pool):
            if shared > len(prev):
                raise LangError(f"entry {k:#010x} shares {shared} B of a {len(prev)} B text")
            text = prev[:shared] + body[index_end + off:index_end + off + ln]
            rebuilt[k] = text
            prev = text
        for i in range(1, n):
            if pool[i][1] <= pool[i - 1][1]:
                raise LangError("keys out of order or duplicated at entry %d (%#010x, %#010x)"
                                % (i, pool[i - 1][1], pool[i][1]))
        self = cls.__new__(cls)
        self.lang = _tag_of(outer.get(T_LOCALE, b""))
        self.front = bool(flags & F_FRONT)
        self.utf8 = bool(flags & F_UTF8)
        self.notes = {}
        codec = "utf-8" if self.utf8 else "latin-1"
        self.items = {k: (None, t.decode(codec)) for k, t in rebuilt.items()}
        if note_count and flags & F_NOTES:
            table = index_end + pool_len             # notes are last, by construction
            text_base = table + note_count * NOTE.size
            for i in range(note_count):
                idx, noff = NOTE.unpack_from(body, table + i * NOTE.size)
                if idx >= n:
                    raise LangError(f"note {i} addresses entry {idx} of {n}")
                end = body.index(b"\x00", text_base + noff)
                self.notes[int(idx)] = body[text_base + noff:end].decode("utf-8")
        return self

    # -- using ------------------------------------------------------------
    def lookup(self, english):
        hit = self.items.get(C.fnv1a32(english))
        return hit[1] if hit else None

    def note(self, english):
        """The translator's note, addressed by the entry's position in the sorted index."""
        k = C.fnv1a32(english)
        if k not in self.items:
            return None
        return self.notes.get(sorted(self.items).index(k))

    def keys(self):
        return sorted(self.items)


class Chain:
    """`LANG.md` §8's lookup order, and the fallback that is a hash and not a number."""

    def __init__(self, tables, builtin=None):
        self.tables = list(tables)
        self.builtin = builtin or {}

    def get(self, english):
        for t in self.tables:
            got = t.lookup(english)
            if got is not None:
                return got
        if english in self.builtin:
            return self.builtin[english]
        return "[%d]" % C.fnv1a32(english)
