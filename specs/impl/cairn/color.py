#!/usr/bin/env python3
"""COLOR — a colour is one tag byte plus its payload, and a symbol never holds a colour.

The user asked for "tons of future space" in colour. The reflex answer is 16-bit RGB in every
pixel, which is not future space: it is today's panel paid for in flash, and it still has nowhere
to put the pixel after next. The requirement underneath the ask is that **an asset written for a
16-colour panel must render, unconverted, on a panel nobody has built yet** — and that is a
property of the indirection, not of the precision.

So two separate things:

  a COLOUR   a tag byte plus a payload in that space. Every colour names its own space, so a
             reader refuses the colours it cannot draw and keeps the ones it can. That is R2
             ("skip and preserve what you do not understand") applied to a value instead of a
             field, and it is why a 2019 radio can draw a 2026 theme.
  a SLOT     a role. A symbol says "this pixel is slot 3"; it never says "this pixel is amber".
             `icon.py` already does this — 4 bits per pixel, `SLOT_ROLES` — and this module is
             the colour side of the same decision, not a competing one.

kern's prior art is `KRX_ICON_*` plus per-panel buffers; OpenRTX has compile-time colour depth.
Neither lets one asset file serve every panel, which is the whole point.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import frame as F
import icon as I


# colour spaces: the TAG is the extension point. A new space is a new tag, never a version bump.
SP_SLOT = 0        # payload: slot index 0..15, resolved by the active theme
SP_GREY = 1        # payload: 1 byte, 0..255 grey
SP_RGB444 = 2      # payload: 2 bytes, 4 bits per channel
SP_RGB565 = 3      # payload: 2 bytes, 5-6-5
SP_RGB888 = 4      # payload: 3 bytes
SP_RGBA8888 = 5    # payload: 4 bytes
SP_NONE = 16       # do not draw
SP_VENDOR = 0x80   # 0x80..0x8F is a vendor's own space, announced in the theme's name TLV

PAYLOAD = {SP_SLOT: 1, SP_GREY: 1, SP_RGB444: 2, SP_RGB565: 2, SP_RGB888: 3,
           SP_RGBA8888: 4, SP_NONE: 0}

SPACE_NAMES = {SP_SLOT: "slot", SP_GREY: "grey", SP_RGB444: "rgb444", SP_RGB565: "rgb565",
               SP_RGB888: "rgb888", SP_RGBA8888: "rgba8888", SP_NONE: "transparent"}


class ColorError(ValueError):
    pass


class Colour:
    """One colour. `to_bytes()` is 1 tag byte plus its payload — always."""

    __slots__ = ("space", "value")

    def __init__(self, space, value=None):
        if space not in PAYLOAD and not (SP_VENDOR <= space <= SP_VENDOR + 0x0F):
            raise ColorError(
                f"{space} is not a colour space; a vendor space is {SP_VENDOR:#04x}.."
                f"{SP_VENDOR + 0x0F:#04x}")
        self.space = space
        if space in PAYLOAD:
            self.value = self._check(value)
        else:
            if value is None:
                raise ColorError("a vendor colour space needs a payload, and this reader "
                                 "has none, so it cannot round-trip one it does not know")
            self.value = bytes(value)

    def _check(self, v):
        s = self.space
        if s == SP_NONE:
            return None
        if s == SP_SLOT:
            if not (isinstance(v, int) and 0 <= v <= 15):
                raise ColorError(f"slot {v!r} outside 0..15 — four bits is the budget an icon "
                                 f"spends per pixel and it is not going to grow")
            return v
        if s == SP_GREY:
            if not 0 <= v <= 255:
                raise ColorError(f"grey {v} outside 0..255")
            return v
        if s == SP_RGB444:
            if not 0 <= v <= 0xFFF:
                raise ColorError(f"{v:#x} is not a 4-4-4 colour")
            return v
        if s == SP_RGB565:
            if not 0 <= v <= 0xFFFF:
                raise ColorError(f"{v:#x} is not a 5-6-5 colour")
            return v
        if s == SP_RGB888:
            if not 0 <= v <= 0xFFFFFF:
                raise ColorError(f"{v:#x} is not an 8-8-8 colour")
            return v
        if s == SP_RGBA8888:
            if not 0 <= v <= 0xFFFFFFFF:
                raise ColorError(f"{v:#x} is not an 8-8-8-8 colour")
            return v
        raise ColorError(f"no payload rule for space {s}")

    def to_bytes(self):
        if self.space == SP_NONE:
            return bytes([SP_NONE])
        if self.space in PAYLOAD:
            n = PAYLOAD[self.space]
            return bytes([self.space]) + int(self.value).to_bytes(n, "little")
        return bytes([self.space, len(self.value)]) + bytes(self.value)

    @classmethod
    def from_bytes(cls, data):
        """One blob, one colour, no offset -- the set-wide signature (FILESYSTEM §10)."""
        c, n = cls._at(data, 0)
        if n != len(data):
            raise ColorError(f"{len(data) - n} bytes after the colour")
        return c

    @classmethod
    def _at(cls, data, off):
        """Read one colour at a cursor inside a larger payload; returns (colour, next offset).
        Named `_at` precisely because it consumes a position -- it is the palette loop's
        helper, not the format's reader."""
        s = data[off]
        n = PAYLOAD.get(s)
        if n is None:
            if not (SP_VENDOR <= s <= SP_VENDOR + 0x0F):
                raise ColorError(f"{s} is not a colour space this reader knows, and it is not "
                                 f"in the vendor range either")
            ln = data[off + 1]
            return cls(s, data[off + 2:off + 2 + ln]), off + 2 + ln
        if s == SP_NONE:
            return cls(SP_NONE), off + 1
        self = cls.__new__(cls)
        self.space = s
        self.value = int.from_bytes(data[off + 1:off + 1 + n], "little")
        return self, off + 1 + n

    @property
    def size(self):
        return len(self.to_bytes())

    def rgb444(self):
        """The colour as 4-4-4, which is what a theme stores and what `icon.py` already
        consumes. Slot colours have no absolute value until a theme resolves them."""
        s, v = self.space, self.value
        if s == SP_RGB444:
            return v
        if s == SP_GREY:
            g = v >> 4
            return (g << 8) | (g << 4) | g
        if s == SP_RGB565:
            return (((v >> 11) & 0x1F) << 7) | (((v >> 5) & 0x3F) << 3) | (v & 0x1F)
        if s == SP_RGB888:
            return ((v >> 20) & 0xF) << 8 | ((v >> 12) & 0xF) << 4 | ((v >> 4) & 0xF)
        if s == SP_RGBA8888:
            return self.__class__(SP_RGB888, (v >> 8) & 0xFFFFFF).rgb444()
        raise ColorError(f"a {SPACE_NAMES.get(s, hex(s))} colour has no absolute value; it is "
                         f"a role and only the theme can say what it looks like")

    def __eq__(self, o):
        return isinstance(o, Colour) and (self.space, self.value) == (o.space, o.value)

    def __repr__(self):
        n = SPACE_NAMES.get(self.space, f"vendor:{self.space:#04x}")
        if self.space == SP_SLOT:
            return f"<{n} {I.SLOT_ROLES[self.value]}>"
        return f"<{n} {self.value}>"


def colour(v):
    """The short form the presets use: a `slot` name, a `(space, value)` pair, or an int
    meaning 4-4-4."""
    if isinstance(v, Colour):
        return v
    if isinstance(v, str):
        if v not in SLOT_ID:
            raise ColorError(f"{v!r} is not a slot role; known: {' '.join(SLOT_ID)}")
        return Colour(SP_SLOT, SLOT_ID[v])
    if isinstance(v, tuple):
        return Colour(v[0], v[1])
    return Colour(SP_RGB444, v)


SLOT_ID = {name: i for i, name in enumerate(I.SLOT_ROLES)}


class Palette:
    """16 colours, each with its own space, in one file.

    Measured: a purely-role palette is 16 B of colour, a 4-4-4 palette 32 B, and a palette that
    mixes them costs exactly the sum. That is what "space" should cost — a tag byte per colour
    and not a byte per pixel or a second header per panel.
    """

    def __init__(self, name, colours):
        if len(colours) != 16:
            raise ColorError(f"a palette is 16 slots, got {len(colours)}")
        self.name = name
        self.colours = [colour(c) for c in colours]

    def pack(self):
        payload = b"".join(c.to_bytes() for c in self.colours)
        # the palette's own name goes in a TLV, so the fixed part of the file is fixed
        return F.Frame(F.NO_MAGIC, F.K_THEME, 1, tlvs=[F.Tlv(0x0010, self.name.encode()[:24])],
                       body=payload).to_bytes()

    @classmethod
    def unpack(cls, blob):
        fr = F.Frame.parse(blob)
        if fr.kind != F.K_THEME:
            raise ColorError(f"not a palette: kind {fr.kind:#04x}")
        out, off = [], 0
        while off < len(fr.body) and len(out) < 16:
            c, off = Colour._at(fr.body, off)
            out.append(c)
        if len(out) != 16:
            raise ColorError(f"palette holds {len(out)} colours, not 16")
        if off != len(fr.body):
            raise ColorError(f"{len(fr.body) - off} bytes after the 16th colour")
        nm = fr.get(0x0010)
        return cls(nm.decode() if nm else "", out)

    def resolve(self, slot, bpp):
        """The pixel for a slot on a panel with `bpp` bits per pixel.

        This one function is the whole porting problem, and it is short because the symbol
        never stores a colour: a symbol says slot 3, the panel says how many bits it has, and
        the palette is the only thing that knows both.

        | bpp | panel | rule |
        |---|---|---|
        | 1 | mono LCD/OLED | slot 1 is background (off), every other slot is drawn |
        | 4 | 16-colour STN | the palette IS the hardware palette, so the slot index is the pixel |
        | 16 | RGB565 TFT | 5-6-5 from the 4-4-4 lattice, which is exact for every value a 4-4-4 theme can hold |
        | 24 | RGB888 | 4-4-4 widened by nibble replication (`0xF` -> `0xFF`), so white is white |
        | 32 | RGBA8888 | 888 with an opaque alpha |

        8 bpp is refused rather than guessed at: a 256-entry palette is a different file, and
        inventing a nearest-neighbour map for it would be inventing a colour that the designer
        did not choose.
        """
        c = self.colours[slot]
        if bpp == 1:
            return 0 if slot == 1 else 1
        if bpp == 4:
            return slot
        if c.space == SP_SLOT:
            raise ColorError(f"slot {slot} is itself a role ({I.SLOT_ROLES[c.value]}): a palette "
                             f"entry may not point at another slot")
        v = c.rgb444()
        r, g, b = (v >> 8) & 0xF, (v >> 4) & 0xF, v & 0xF
        if bpp == 16:
            return ((r << 1 | r >> 3) << 11) | ((g << 2 | g >> 2) << 5) | (b << 1 | b >> 3)
        if bpp == 24:
            return ((r * 17) << 16) | ((g * 17) << 8) | (b * 17)
        if bpp == 32:
            return (((r * 17) << 24) | ((g * 17) << 16) | ((b * 17) << 8) | 0xFF)
        raise ColorError(f"no rule for a {bpp} bpp panel; a new depth is a new rule in this "
                         f"table, not a new format")
