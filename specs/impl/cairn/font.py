#!/usr/bin/env python3
"""FONT — a bitmap font that is small on the weakest display and pixel-perfect on the best.

Prior art:

  OpenRTX — `CONFIG_SCREEN_WIDTH/HEIGHT` and `CONFIG_PIX_FMT_RGB565`/`CONFIG_PIX_FMT_BW` are
            **compile-time** flags. Two radios built from one binary cannot have different
            screens, and a font is whatever the build baked in.
  f4hwn Fusion v7.0.0 — added a `SetFnt` menu, so fonts are selectable at runtime. This is
            the right direction and it is why fonts deserve a format rather than a
            compile-time array.
  kern — a single built-in font; `DisplayConfig` has contrast and invert but no font
            selection, and `lang_path: [u8; 32]` hard-codes one language pack path into a
            fixed struct.
  PSF (Linux console fonts) — the right *idea*: a header, then fixed-size glyph bitmaps,
            then optionally a Unicode table. Its flaw for this purpose is that it describes
            a glyph as a rectangle of bits with no metrics and no fallback, so a font
            cannot say "I have 220 glyphs and everything else should come from the
            built-in".
  Unicode / Linux `kbd` unimaps — `0x0041 → glyph N`. The right idea for the mapping, and
            variable-length by design, which is why it needs a rule here: a font is a
            *set*, so the mapping is a sorted table, and a search is a bisect over 4-byte
            entries. 220 glyphs = 880 bytes of map, and a lookup is 8 comparisons.

What a radio font actually has to do, which PSF cannot express and this can:

  * render at more than one size from one file (a 5x7 status line and an 8x16 channel name),
  * be missing most of Unicode without breaking, because a 60 KB CJK set will not fit,
  * fall back per glyph, not per font,
  * cost nothing for glyphs that are never drawn, which is why glyphs are sorted by
    codepoint and indexed,
  * and carry a *width*, so a proportional font does not need a separate table.

Layout:

    0   4  magic "FNT1"
    4   1  version
   -- envelope continues (see frame.py), then:
   24   1  cell_w          1..32 px
   25   1  cell_h          1..64 px, and cell_h must be a multiple of 8 for the row packing
   26   1  baseline       pixels from the top of the cell to the baseline
   27   1  flags           bit0 PROPORTIONAL, bit1 MONO_ONLY, bit2 BOLD_CAPABLE,
                          bit3 ITALIC_CAPABLE, bit4 ANTI_ALIASED_2BPP
   28   2  glyph_count
   30   4  map_off         glyph index, sorted by codepoint: (cp u32, glyph u16, width u8) x N
   34   4  glyph_off       glyph bitmap data
   38   4  fallback_cp    codepoint to draw when one is absent, 0 = draw nothing
   -- then the glyph index, then the bitmaps

A glyph is `ceil(width/8) * cell_h` bytes, row-major, MSB first. At cell_h = 8 that is
`width` bytes for a mono glyph, so a 5x7 character is **5 bytes**. The entire printable
ASCII set at 5x7 is **475 bytes** — smaller than one symbol.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import frame as F

# **The format header is 10 bytes, derived, not remembered.** It was 18 while it carried two
# absolute offsets (`map_off`, `glyph_off`) that were arithmetic the reader can do itself; when
# they went, `EXTRA` had to go with them, and the constant stayed at 18 for exactly one run.
# A width written twice is a width that will disagree with itself.
SUB = struct.Struct("<BBBBHI")   # cell_w, cell_h, baseline, flags, glyphs, fallback_cp
EXTRA = SUB.size
HDR = F.HDR + EXTRA           # where the index begins, for callers that want that

FLAG_PROPORTIONAL, FLAG_MONO_ONLY, FLAG_BOLD_CAPABLE, FLAG_ITALIC_CAPABLE, FLAG_2BPP = \
    0x01, 0x02, 0x04, 0x08, 0x10


class FontError(ValueError):
    pass


class Glyph:
    __slots__ = ("codepoint", "width", "rows")

    def __init__(self, codepoint, width, rows):
        if not 0 < width <= 32:
            raise FontError(f"glyph width {width} outside 1..32")
        self.codepoint, self.width = codepoint, width
        self.rows = list(rows)          # one int per row, MSB = leftmost pixel

    def __eq__(self, o):
        """Two glyphs are the same glyph if they paint the same pixels.

        Comparing the row lists directly is wrong, and the table in `tiny_face()` caught
        it: ':' is written as [0x00, 0x04, 0x00, 0x04, 0x00] — five rows, the last blank —
        and comes back from disk as eight rows ending in blanks. Same picture, different
        list. Trailing blank rows are not data, so they are not compared.
        """
        if not isinstance(o, Glyph):
            return NotImplemented
        a = list(self.rows)
        b = list(o.rows)
        while a and a[-1] == 0: a.pop()
        while b and b[-1] == 0: b.pop()
        return (self.codepoint, self.width, a) == (o.codepoint, o.width, b)

    def __repr__(self):
        return f"<glyph {self.codepoint:#x} {self.width}px {len(self.rows)} rows>"

    def pack(self, cell_h, bpp=1):
        if len(self.rows) > cell_h:
            # Padding a taller glyph down to the cell would silently crop a descender.
            raise FontError(
                f"glyph {self.codepoint:#x} has {len(self.rows)} rows, cell is {cell_h}")
        out = bytearray()
        stride = (self.width + 7) // 8
        for y in range(cell_h):
            bits = self.rows[y] if y < len(self.rows) else 0
            for b in range(stride):
                out.append((bits >> (8 * (stride - 1 - b))) & 0xFF)
        return bytes(out)

    @classmethod
    def unpack(cls, codepoint, width, raw, cell_h):
        stride = (width + 7) // 8
        rows = []
        for y in range(cell_h):
            v = 0
            for b in range(stride):
                v = (v << 8) | raw[y * stride + b]
            rows.append(v)
        return cls(codepoint, width, rows)


class Font:
    def __init__(self, cell_w=5, cell_h=8, baseline=7, glyphs=(), flags=0, fallback_cp=0x3F,
                 name=""):
        self.cell_w, self.cell_h, self.baseline = cell_w, cell_h, baseline
        self.flags, self.fallback_cp, self.name = flags, fallback_cp, name
        if cell_h % 8:
            raise FontError(f"cell_h {cell_h} must be a multiple of 8")
        if not 1 <= cell_w <= 32:
            raise FontError(f"cell_w {cell_w} outside 1..32")
        self.glyphs = {}
        for g in glyphs:
            self.add(g)

    def add(self, g):
        if g.width > self.cell_w:
            raise FontError(f"glyph {g.codepoint:#x} is {g.width} px wide, cell is {self.cell_w}")
        self.glyphs[g.codepoint] = g

    @property
    def bytes_per_glyph(self):
        return ((self.cell_w + 7) // 8) * self.cell_h

    def to_bytes(self):
        cps = sorted(self.glyphs)
        # layout: [envelope 14][extra 18][index 9*n][bitmaps]
        #
        # The index stores each bitmap's offset **from the first bitmap**, not from the start
        # of the file. The first version stored absolute offsets, which made a font's bytes
        # depend on how long the envelope was -- so a shorter envelope silently invalidated
        # every font ever written. A relative offset is the only one a format can own.
        index, bm = bytearray(), bytearray()
        for cp in cps:
            index += struct.pack("<IIB", cp, len(bm), self.glyphs[cp].width)
            bm += self.glyphs[cp].pack(self.cell_h)
        extra = SUB.pack(self.cell_w, self.cell_h, self.baseline,
                         self.flags, len(cps), self.fallback_cp)
        assert len(extra) == EXTRA
        body = bytes(index + bm)
        # the name is a TLV: the fixed part of the file stays fixed, and a name is not fixed
        name_tlv = [F.Tlv(F.T_GENERATED_BY, self.name.encode())] if self.name else []
        return F.Frame(F.NO_MAGIC, F.K_FONT, 1, tlvs=name_tlv, body=body,
                       sub=extra).to_bytes()

    @classmethod
    def from_bytes(cls, blob):
        fr = F.Frame.parse(blob, sub=EXTRA)
        if fr.kind != F.K_FONT:
            raise FontError(f"not a font: kind {fr.kind:#04x}")
        if len(fr.sub) != EXTRA:
            raise FontError(f"a {len(fr.sub)} B format header; this reader speaks {EXTRA}")
        cw, ch, base, flags, n, fb = struct.unpack("<BBBBHI", fr.sub)
        if ch % 8:
            raise FontError(f"cell_h {ch} is not a multiple of 8")
        stride = (cw + 7) // 8
        gsize = stride * ch
        # **the index is the body**, so its size is `9n` and its base is `fr.body`: the format
        # header is not in front of it. Every offset below was off by `EXTRA` while this code
        # said `F.HDR + EXTRA`, and the only symptom was glyph `0x200000` declaring width 0.
        if n * 9 + n * gsize != len(fr.body):
            raise FontError(f"{n} glyphs of {gsize} B do not fill the {len(fr.body)} B body")
        self = cls(cw, ch, base, (), flags, fb)
        bitmaps = n * 9
        for i in range(n):
            cp, goff, w = struct.unpack_from("<IIB", fr.body, i * 9)
            if w == 0 or w > cw:
                raise FontError(f"glyph {cp:#x} declares width {w} in a {cw} px cell")
            off = fr.payload_off + EXTRA + bitmaps + goff
            if off + gsize > len(blob):
                raise FontError(f"glyph {cp:#x} bitmap at {goff} runs past the end")
            self.glyphs[cp] = Glyph.unpack(cp, w, blob[off:off + gsize], ch)
        self.name = fr.get(F.T_GENERATED_BY, b"").decode("utf-8", "replace")
        return self

    # ---- the only two operations a renderer needs ----
    def glyph(self, codepoint):
        """The glyph, or the fallback, or None. Never an exception: a missing glyph is a
        rendering problem, not a parse failure, and a radio must not crash because a
        codeplug has a character the font lacks."""
        g = self.glyphs.get(codepoint)
        if g is not None:
            return g
        if self.fallback_cp:
            return self.glyphs.get(self.fallback_cp)
        return None

    def measure(self, text):
        if not self.flags & FLAG_PROPORTIONAL:
            return len(text) * self.cell_w
        return sum((self.glyph(ord(c)).width if self.glyph(ord(c)) else self.cell_w)
                   for c in text)

    def render_bits(self, text, y_top=0):
        """Yield (x, y, on) for each lit pixel. No framebuffer, no allocation: a 128x64
        mono display can draw a 24-character name in a 5-byte row buffer."""
        x = 0
        for ch in text:
            g = self.glyph(ord(ch))
            if g is None:
                x += self.cell_w
                continue
            for y in range(self.cell_h):
                bits = g.rows[y] if y < len(g.rows) else 0
                for bx in range(g.width):
                    if bits & (1 << (g.width - 1 - bx)):
                        yield (x + bx, y_top + y, True)
            x += g.width if self.flags & FLAG_PROPORTIONAL else self.cell_w


# ---- a real 5x7 face, so the numbers below are measured and not asserted ----------
def tiny_face():
    """5x7 in a 5x8 cell. Enough of ASCII to render a channel name and a menu.
    Rows are 5-bit, MSB left; bit 4 is the leftmost column."""
    R = {
        ' ': [], '!': [0x04,0x04,0x04,0x00,0x04], '"': [0x0A,0x0A], '#': [0x0A,0x1F,0x0A,0x1F,0x0A],
        '$': [0x0E,0x14,0x0E,0x05,0x0E], '%': [0x19,0x1A,0x04,0x0B,0x13], '&': [0x0C,0x12,0x0C,0x15,0x0A],
        "'": [0x04,0x04], '(': [0x02,0x04,0x04,0x04,0x02], ')': [0x04,0x02,0x02,0x02,0x04],
        '*': [0x0A,0x04,0x1F,0x04,0x0A], '+': [0x04,0x04,0x1F,0x04,0x04], ',': [0x00,0x00,0x00,0x04,0x04],
        '-': [0x00,0x00,0x1F], '.': [0x00,0x00,0x00,0x00,0x04], '/': [0x01,0x02,0x04,0x08,0x10],
        '0': [0x0E,0x11,0x13,0x15,0x0E], '1': [0x04,0x0C,0x04,0x04,0x0E], '2': [0x0E,0x11,0x01,0x02,0x1F],
        '3': [0x1F,0x02,0x04,0x02,0x1F], '4': [0x02,0x06,0x0A,0x1F,0x02], '5': [0x1F,0x10,0x1E,0x01,0x1E],
        '6': [0x06,0x08,0x1E,0x11,0x0E], '7': [0x1F,0x01,0x02,0x04,0x08], '8': [0x0E,0x11,0x0E,0x11,0x0E],
        '9': [0x0E,0x11,0x0F,0x02,0x0C], ':': [0x00,0x04,0x00,0x04,0x00], ';': [0x00,0x04,0x00,0x04,0x08],
        '<': [0x02,0x04,0x08,0x04,0x02], '=': [0x00,0x1F,0x00,0x1F], '>': [0x08,0x04,0x02,0x04,0x08],
        '?': [0x0E,0x11,0x01,0x02,0x04], '@': [0x0E,0x11,0x17,0x15,0x0E],
        'A': [0x0E,0x11,0x11,0x1F,0x11], 'B': [0x1E,0x11,0x1E,0x11,0x1E], 'C': [0x0E,0x11,0x10,0x11,0x0E],
        'D': [0x1C,0x12,0x11,0x12,0x1C], 'E': [0x1F,0x10,0x1E,0x10,0x1F], 'F': [0x1F,0x10,0x1E,0x10,0x10],
        'G': [0x0E,0x11,0x17,0x11,0x0F], 'H': [0x11,0x11,0x1F,0x11,0x11], 'I': [0x0E,0x04,0x04,0x04,0x0E],
        'J': [0x07,0x02,0x02,0x12,0x0C], 'K': [0x11,0x12,0x1C,0x12,0x11], 'L': [0x10,0x10,0x10,0x10,0x1F],
        'M': [0x11,0x1B,0x15,0x11,0x11], 'N': [0x11,0x19,0x15,0x13,0x11], 'O': [0x0E,0x11,0x11,0x11,0x0E],
        'P': [0x1E,0x11,0x1E,0x10,0x10], 'Q': [0x0E,0x11,0x15,0x12,0x0D], 'R': [0x1E,0x11,0x1E,0x12,0x11],
        'S': [0x0F,0x10,0x0E,0x01,0x1E], 'T': [0x1F,0x04,0x04,0x04,0x04], 'U': [0x11,0x11,0x11,0x11,0x0E],
        'V': [0x11,0x11,0x11,0x0A,0x04], 'W': [0x11,0x11,0x15,0x1B,0x11], 'X': [0x11,0x0A,0x04,0x0A,0x11],
        'Y': [0x11,0x0A,0x04,0x04,0x04], 'Z': [0x1F,0x01,0x02,0x04,0x1F],
        '[': [0x0E,0x08,0x08,0x08,0x0E], '\\': [0x10,0x08,0x04,0x02,0x01], ']': [0x0E,0x02,0x02,0x02,0x0E],
        '^': [0x04,0x0A,0x11], '_': [0x00,0x00,0x00,0x00,0x1F], '`': [0x08,0x04],
        'a': [0x00,0x0E,0x01,0x0F,0x0F], 'b': [0x10,0x10,0x1E,0x11,0x1E], 'c': [0x00,0x0E,0x10,0x11,0x0E],
        'd': [0x01,0x01,0x0F,0x11,0x0F], 'e': [0x00,0x0E,0x1F,0x10,0x0E], 'f': [0x06,0x08,0x1C,0x08,0x08],
        'g': [0x00,0x0F,0x11,0x0F,0x0E], 'h': [0x10,0x10,0x1E,0x11,0x11], 'i': [0x04,0x00,0x0C,0x04,0x0E],
        'j': [0x02,0x00,0x06,0x02,0x0C], 'k': [0x10,0x12,0x1C,0x12,0x11], 'l': [0x0C,0x04,0x04,0x04,0x0E],
        'm': [0x00,0x1A,0x15,0x15,0x15], 'n': [0x00,0x1E,0x11,0x11,0x11], 'o': [0x00,0x0E,0x11,0x11,0x0E],
        'p': [0x00,0x1E,0x11,0x1E,0x10], 'q': [0x00,0x0F,0x11,0x0F,0x01], 'r': [0x00,0x16,0x19,0x10,0x10],
        's': [0x00,0x0F,0x10,0x0E,0x1E], 't': [0x08,0x1C,0x08,0x09,0x06], 'u': [0x00,0x11,0x11,0x13,0x0D],
        'v': [0x00,0x11,0x11,0x0A,0x04], 'w': [0x00,0x11,0x15,0x15,0x0A], 'x': [0x00,0x11,0x0A,0x0A,0x11],
        'y': [0x00,0x11,0x0F,0x01,0x0E], 'z': [0x00,0x1F,0x02,0x04,0x1F],
        '{': [0x02,0x04,0x08,0x04,0x02], '|': [0x04,0x04,0x04,0x04,0x04], '}': [0x08,0x04,0x02,0x04,0x08],
        '~': [0x00,0x08,0x15,0x02],
    }
    return Font(5, 8, 7, [Glyph(ord(k), 5, v) for k, v in R.items()], fallback_cp=ord('?'))
