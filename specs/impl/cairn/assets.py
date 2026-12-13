"""ASSETS -- `AST1`, the container that makes a set of asset files one artifact.

The payloads are the formats this set already owns and reads byte-exactly: `FNT1` fonts, `ICN1`
icon packs, `LNG1` language packs, `.ton` sequences, `.pal` palettes. Nothing is re-encoded --
a `.fnt` inside a bundle is the same bytes as a `.fnt` on its own.

What the bundle adds, and why loose files cannot:

  * a set version (`set_id` + `set_version`) so "these six files are one release" is a fact;
  * one CRC32 over the whole set;
  * atomic install: the directory is read first, so a bundle that fails its CRC is refused
    before anything is written;
  * a 32-bit member length, so a 40 KB font fits -- `SECTION_ASSETS` in kern's `.krx` uses a
    one-byte length and a hardcoded enum of three icon kinds, which is the right shape with
    the wrong contents;
  * an unknown member type is SKIPPED AND PRESERVED, not an error.
"""

from __future__ import annotations

import struct
import zlib

sys_path_hack = None
import sys as _sys
from pathlib import Path as _Path
_sys.path.insert(0, str(_Path(__file__).resolve().parent.parent))
import kx.envelope as E

# **There is no `AST1`.** A bundle is kind 0x10 in the one envelope (`CAIRN.md` §2.2), and the
# FourCC that used to open this file was a second identity for a thing the envelope already
# named. `KNOWN_TYPES` still compares four-byte *asset* type tags, because those are not
# formats: they are what a directory entry says its member is, and one of those members is a
# file that carries its own kind.
AST_VERSION = 1
ENTRY = struct.Struct("<4sHHII")         # 16 B: type, id, flags, offset, length
COMPACT_ENTRY = struct.Struct("<4sHHH")  # 12 B: type, id, offset, length

# Three forms, one format, and **a flag byte that says which** rather than a length a reader
# has to infer. The first version told them apart by total length -- `8`, `12 + 12n`, `32 + 16n`
# -- which works until two forms agree on a length, and it made every reader compute before it
# could dispatch. A form bit in the format header costs nothing: the header is there anyway.
FORM_EMPTY, FORM_COMPACT, FORM_FULL = 0, 1, 2

# The format's own header, in the envelope's `sub`. Empty is zero bytes: a bundle that carries
# nothing says nothing beyond its kind.
FH_EMPTY = struct.Struct("<BB")            # form, flags
FH_COMPACT = struct.Struct("<BBHHI")        # form, flags, count, dir_off, payload_len
FH_FULL = struct.Struct("<BBHHHHI")        # form, flags, count, set_id, set_version,
                                           # set_flags, payload_len (32-bit)
# **`payload_len` is 32 bits, and the first draft made it 16.** A bundle of one 512 KB voice pack
# or a codeplug's whole asset set does not fit 65,535 bytes -- and the format that discovers this
# at write time has a writer that cannot write, which is worse than one that costs two bytes.
assert (FH_EMPTY.size, FH_COMPACT.size, FH_FULL.size) == (2, 10, 14), \
    (FH_EMPTY.size, FH_COMPACT.size, FH_FULL.size)

FLAG_SEALED = 1 << 0
FLAG_SIGNED = 1 << 1
ASSET_REQUIRED = 1 << 0
ASSET_PATCHABLE = 1 << 1
ASSET_SHARED_POOL = 1 << 2

# the *member* types this reader knows. Anything else is skipped and kept. These are asset
# tags, not format identities: `LNG1` here names a member a kern-era pack can be, and the
# string table this set defines would be `LANG` -- but a member's tag is four bytes chosen by
# its writer, and a bundle does not get to overrule that.
KNOWN_TYPES = {b"FNT1": "font", b"FNT2": "font", b"ICN1": "icons",
               b"LANG": "language", b"LNG1": "language", b"TON1": "tones",
               b"PAL1": "palette", b"SYM1": "symbols", b"BRD1": "board"}


class AssetError(Exception):
    pass


class Asset:
    __slots__ = ("type", "id", "flags", "data")

    def __init__(self, type_, id_, data, flags=0):
        if len(type_) != 4:
            raise AssetError(f"type {type_!r} is not four bytes")
        self.type, self.id, self.flags = bytes(type_), int(id_), int(flags)
        self.data = bytes(data)

    @property
    def required(self):
        return bool(self.flags & ASSET_REQUIRED)

    @property
    def known(self):
        return self.type in KNOWN_TYPES

    def __repr__(self):
        return f"<{self.type.decode('ascii', 'replace')} #{self.id} {len(self.data)} B>"


class Bundle:
    """A bundle: a directory and a concatenation. Nothing nested, nothing re-encoded.

    `compact` is a *caller's* choice (a 2 KB part that cannot spend four bytes on a seal), and
    it is an instance attribute, not a class one: as a class attribute it read as a default for
    every bundle ever made, and the first draft copied it into a local `flags` and lost it.
    """
    compact = False

    def _wrap(self, sub, body, sealed=False):
        """**One place that builds a bundle**, so all three forms are one format.

        The first version of this method wrote three files in three branches, and the reader
        then had three parsers. That is how a format acquires three dialects: not by deciding
        to have them, but by writing each one where it is needed.
        """
        flags = E.F_CRC32 if sealed else 0
        return E.File(E.K_ASSETS, AST_VERSION, flags=flags, sub=sub, body=body).to_bytes()


    def __init__(self, assets, set_id=0, set_version=1, flags=FLAG_SEALED):
        self.assets = list(assets)
        self.set_id, self.set_version, self.flags = set_id, set_version, flags
        keys = [(a.type, a.id) for a in self.assets]
        if len(keys) != len(set(keys)):
            dup = [k for k in keys if keys.count(k) > 1][0]
            raise AssetError(f"two members are {dup[0]!r} #{dup[1]}")
        self.assets.sort(key=lambda a: (a.type, a.id))

    # -- writing -------------------------------------------------------------
    def to_bytes(self):
        """The bundle, encoded in **the smallest of its three forms that can hold it**.

        An empty bundle used to cost a 32-byte header describing nothing, which was the whole
        flash budget of an ATmega48. The three forms are the same format, not three formats:

          * **empty**   — the envelope and a two-byte form header. A reader learns "nothing"
            and stops. Nothing in it describes data that is not there.
          * **compact** — 12 B per member, no CRC of its own, no per-member flags: for a part
            that cannot spend four bytes on a seal it does not need.
          * **full**    — 16 B per member, flags and a CRC-32 over the directory and payload.

        The form is a field, not an inference. The first version told the three apart by total
        length, so every reader had to compute before it could dispatch, and two encodings that
        happened to agree on a length were one file.
        """
        # the format's own flags: bit 0 is "the set is sealed", which the full form always is
        ff = 1 if self.flags & FLAG_SEALED else 0
        if not self.assets:
            return self._wrap(FH_EMPTY.pack(FORM_EMPTY, ff), b"")
        if getattr(self, "compact", False):
            payload, directory = bytearray(), bytearray()
            for a in self.assets:
                directory += COMPACT_ENTRY.pack(a.type, a.id, len(payload), len(a.data))
                payload += a.data
            sub = FH_COMPACT.pack(FORM_COMPACT, ff, len(self.assets),
                                  FH_COMPACT.size, len(payload))
            return self._wrap(sub, bytes(directory) + bytes(payload))
        payload, directory = bytearray(), bytearray()
        for a in self.assets:
            while len(payload) % 4:
                payload.append(0)
            directory += ENTRY.pack(a.type, a.id, a.flags, len(payload), len(a.data))
            payload += a.data
        while len(payload) % 4:
            payload.append(0)
        body = bytearray(bytes(directory) + bytes(payload))
        # the seal is the first four bytes of the body, because that is where a body's seal
        # belongs -- the envelope seals the header and this format seals its own payload
        sealed = E.crc32(bytes(body))
        # **`payload_off` is from the start of the body.** The body begins with the four-byte
        # seal, then the directory, then the payload -- so the offset counts the seal and the
        # directory and stops there, and the reader adds the seal back when it slices. Getting
        # this wrong is invisible on a one-member bundle and wrong on every member after it.
        # **The body's first four bytes are the seal, and everything after them is measured
        # from there.** So `dir_off` and `payload_len` are offsets into the part of the body
        # that follows the seal, and the body is exactly `4 + payload_off + payload_len`.
        SEAL = 4
        # **no `dir_off`.** The directory follows the seal directly and nothing this format
        # defines can go between them, so an offset that is always one constant is a field a
        # reader cannot check and a writer can get wrong -- the same defect as a stored
        # `pool_off` in the string table. `payload_len` is 32 bits: a bundle of voice packs
        # is not a 64 KiB thing.
        sub = FH_FULL.pack(FORM_FULL, ff, len(self.assets), self.set_id, self.set_version,
                           self.flags, len(payload))
        return self._wrap(sub, struct.pack("<I", sealed) + bytes(body), sealed=True)

    # -- reading -------------------------------------------------------------
    @classmethod
    def from_bytes(cls, blob):
        """Any of the three forms, and the form is the first field of the format header.

        One function, because a format with a small form the reader cannot read is a format
        with a small form nobody uses. The envelope is parsed first and every form is
        validated against it before a byte of payload is trusted.
        """
        # **the envelope, then the form.** `sub` is how many bytes of the payload this format's
        # own header occupies, and for a bundle that depends on the form -- which is the first
        # byte of that header. So the header is read once with no split to find the form field,
        # and once with the split the form asks for. The first draft read it with no split at
        # all and then found a two-byte format header sitting inside a four-byte seal.
        outer = E.File.parse(blob)
        if outer.kind != E.K_ASSETS:
            raise AssetError(f"kind {outer.kind:#04x}, a bundle is {E.K_ASSETS:#04x}")
        if outer.version != AST_VERSION:
            raise AssetError(f"bundle version {outer.version}, this reader speaks {AST_VERSION}")
        payload = outer.sub + outer.body
        if len(payload) < FH_EMPTY.size:
            raise AssetError("shorter than a two-byte form header")
        form = payload[0]
        width = {FORM_EMPTY: FH_EMPTY.size, FORM_COMPACT: FH_COMPACT.size,
                 FORM_FULL: FH_FULL.size}.get(form)
        if width is None:
            raise AssetError(f"form {form} is not one of the three this format has")
        sub, body = payload[:width], payload[width:]
        self = cls.__new__(cls)
        self.compact = False
        self.set_id = self.set_version = self.flags = 0
        self.assets = []
        if form == FORM_EMPTY:
            if len(sub) != FH_EMPTY.size or body:
                raise AssetError("the empty form carries a body")
            return self
        if form == FORM_COMPACT:
            if len(sub) != FH_COMPACT.size:
                raise AssetError(f"a {len(sub)} B compact header; this reader speaks "
                                 f"{FH_COMPACT.size}")
            _, _, count, dir_off, length = FH_COMPACT.unpack(sub)
            self.compact = True
            if dir_off != FH_COMPACT.size:
                raise AssetError(f"the directory is at {dir_off}, not after the header")
            if count * COMPACT_ENTRY.size + length != len(body):
                raise AssetError(f"{count} members and {length} B of payload do not fill "
                                 f"{len(body)} B")
            base = count * COMPACT_ENTRY.size
            for i in range(count):
                typ, ident, off, n = COMPACT_ENTRY.unpack_from(body, i * COMPACT_ENTRY.size)
                if off + n > length:
                    raise AssetError(f"member {i} overruns the payload")
                self.assets.append(Asset(typ, ident, body[base + off:base + off + n]))
            return self
        if form != FORM_FULL:
            raise AssetError(f"form {form} is not one of the three this format has")
        if len(sub) != FH_FULL.size:
            raise AssetError(f"a {len(sub)} B full header; this reader speaks {FH_FULL.size}")
        _, _, count, set_id, set_version, set_flags, payload_len = FH_FULL.unpack(sub)
        self.flags = set_flags
        if not outer.flags & E.F_CRC32:
            raise AssetError("a full bundle without its body seal")
        if len(body) < 4:
            raise AssetError("shorter than its own seal")
        (sealed,) = struct.unpack_from("<I", body)
        if E.crc32(body[4:]) != sealed:
            raise AssetError("bundle CRC32 does not match")
        self.set_id, self.set_version = set_id, set_version
        # the directory follows the seal; there is no offset field to disagree with itself
        dir_off = 0
        # **`dir_off` is where the directory begins, and the payload follows it.** The body is
        # exactly the seal, the directory and the payload -- three length fields would be two
        # too many, so the payload's size is what is left. The first draft stored a
        # `payload_off` as well, and then had to keep an offset and a length in step, which is
        # the same defect this whole set keeps finding: a stored answer to arithmetic.
        if 4 + dir_off + count * ENTRY.size > len(body):
            raise AssetError(f"{count} directory entries do not fit a {len(body)} B body")
        payload_off = dir_off + count * ENTRY.size
        if 4 + payload_off + payload_len != len(body):
            raise AssetError(f"{payload_len} B of payload from {payload_off} does not reach "
                             f"the end of a {len(body)} B body")
        for i in range(count):
            t, aid, aflags, off, ln = ENTRY.unpack_from(body, 4 + dir_off + i * ENTRY.size)
            start = 4 + payload_off + off
            if start + ln > len(body):
                raise AssetError(f"asset {t!r} #{aid} runs past the file")
            self.assets.append(Asset(t, aid, body[start:start + ln], aflags))
        return self

    # -- queries -------------------------------------------------------------
    def get(self, type_, id_):
        for a in self.assets:
            if a.type == type_ and a.id == id_:
                return a
        return None

    def of_type(self, type_):
        return [a for a in self.assets if a.type == type_]

    def unknown(self):
        """Members this reader does not understand. It keeps them; it does not drop them."""
        return [a for a in self.assets if not a.known]

    def missing_required(self):
        """A bundle whose required members are unknown versions is unusable, not partial."""
        return [a for a in self.assets if a.required and not a.known]

    def check_language_fonts(self):
        """Every language's font hint must name a font that is in this bundle.

        This is the cross-reference check that only a *set* can make, and the reason a bundle
        beats twelve loose files: a `LNG1` whose `font_hint` names a font that is not installed
        verifies perfectly on its own and renders nothing at all.
        """
        fonts = {a.id for a in self.assets if a.type in (b"FNT1", b"FNT2")}
        problems = []
        for a in self.of_type(b"LNG1") + self.of_type(b"LANG"):
            if len(a.data) < 13:
                continue
            hint = a.data[12]                      # LNG1 header: font_hint at offset 12
            if hint and fonts and hint not in fonts:
                problems.append((a.id, hint, sorted(fonts)))
        return problems

    def to_formats(self):
        """The asset types present, by name -- what a tool prints and what a radio checks."""
        out = {}
        for a in self.assets:
            out.setdefault(KNOWN_TYPES.get(a.type, "unknown"), []).append(a.id)
        return {k: sorted(v) for k, v in out.items()}

    def __repr__(self):
        return (f"<bundle set {self.set_id} v{self.set_version} "
                f"{len(self.assets)} members {sum(len(a.data) for a in self.assets):,} B>")


def overhead(bundle: "Bundle") -> dict:
    """The honest accounting: what the container costs against the bytes it carries."""
    payload = sum(len(a.data) for a in bundle.assets)
    packed = len(bundle.to_bytes())
    return {"payload": payload, "packed": packed, "overhead": packed - payload,
            "per_member": ENTRY.size, "header": DIRECTORY_OFF,
            "percent": 0.0 if not payload else (packed - payload) * 100.0 / payload}
