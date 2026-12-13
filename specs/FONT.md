# FONT — `.fnt`, kern's real format, and a v2 that costs 25 % less for the same pixels

**Status:** current. Readers and writers in [`impl/cairn/faradcompat.py`](impl/cairn/faradcompat.py);
the alternate-face reader is [`impl/cairn/font.py`](impl/cairn/font.py). Checked against the
fonts kern actually ships by `./impl/run_tests.sh` groups 16 and 20.

**One sentence:** a font is kern's `FNT1` — a 16-byte header, sorted 8-byte glyph entries and a
shared bitmap pool — and v2.0 re-encodes only the index, which is 62 % of the shipped bytes, with
no change to a single pixel.

---

## 1. What kern ships, read from its own bytes

```
 0   4  ident "FNT1"
 4   2  version      0x0101 or 0x0102
 6   2  glyph_count
 8   1  line_height
 9   1  baseline
10   1  encoding     3 = Unicode BMP
11   1  flags        1 = tofu fallback, 2 = bit-packed
12   2  crc16        CRC-16/CCITT-FALSE over entries + pool, header NOT covered
14   2  (zero)
16   N  8-byte entries, sorted by codepoint
    3   bitmap pool, shared: identical glyphs point at one copy
```

Entry: `codepoint u16 | offset_lo u16 | offset_hi u8 | dims u8 | advance u8 | xy u8`, with
`dims = (width-1) << 4 | (height-1)` and `xy` two signed nibbles. A bitmap is
`ceil(w * h / 8)` bytes, MSB-first, **no row padding** — so a 5×7 glyph is 5 bytes, not 7.

| file | glyphs | unique bitmaps | index | pool | total |
|---|---|---|---|---|---|
| `tiny5.fnt` v1.2 | 3,678 | 2,809 | **29,424** | 10,631 | 40,071 |
| `cjk_ja.fnt` v1.1 | 252 | 252 | 2,016 | 2,598 | 4,630 |
| `cjk_zh.fnt` v1.1 | 114 | 114 | 912 | 1,550 | 2,478 |

**The index is 62 % of the shipped bytes.** Every glyph pays 8 bytes for a codepoint and a 23-bit
offset, in a table that is sorted and almost entirely consecutive — `tiny5`'s 3,678 glyphs are
mostly U+0020..U+24FF with gaps. The pool is already good: 3,678 glyphs share 2,809 bitmaps.

`UTF-8 does not store in 8 bits` — the CJK fonts cost 2–3 bytes per character and the stride is
fixed, which is why `cjk_ja`'s index (43 %) is a smaller share than `tiny5`'s (73 %) per file.

## 2. v2.0 — same FourCC, same pool, new index

```
 0  16  header, identical, except:
        the last u16 carries the v1 MINOR version, so v1 bytes are recoverable exactly
16   1  flags   bit0 advance implied as width+1
                bit1 glyphs carry an xy byte
                bits 2..3 the v1 flag byte
17   .. per glyph, in codepoint order:
        varint   cp - prev_cp
        varint   zigzag(off - prev_off) + 1, or 0 for a glyph with no bitmap
        u8       dims
        u8       advance          only when bit0 is clear
        u8       xy               only when bit1 is set
    3   pool, verbatim
```

Measured, and **lossless in both directions** — `font_v1_from_v2(font_v2_from_v1(f)) == f`:

| file | v1 | v2 | saved |
|---|---|---|---|
| `tiny5.fnt` | 40,071 | 30,093 | 25 % |
| `cjk_ja.fnt` | 4,630 | 3,665 | 21 % |
| `cjk_zh.fnt` | 2,478 | 2,072 | 16 % |
| **total** | **47,179** | **35,830** | **24 %** |

**Seeking costs one thing and buys another, and the trade is stated.** v1 finds a glyph by binary
search over fixed 8-byte entries, `16 + 8 * n`; v2's entries are variable, so a seek must either
walk from the start or carry an offset table. On a 3,678-glyph font set in flash with a renderer
that walks a string in codepoint order, the walk is free — the next glyph is the next entry. A
renderer that jumps (a symbol by id, a codepoint from user data) needs the walk, and for those the
right answer is the `ICN1` model: an optional record table at the end of the file, added only when
the font ships one. **v2 as specified has no seek table and does not pretend to.**

## 3. The six constraints the format imposes, found by measuring

Each of these broke the encoder on the way to the table above.

1. **The offset delta must be signed.** The pool deduplicates, so five glyphs in `tiny5` point
   *backwards* at a bitmap an earlier glyph already used (−8,787, −5,670, −3,168, −8,820, −307 B).
   An unsigned LEB128 of a negative delta is an infinite loop in Python and a garbage index in C.
2. **`dims == 0` does not mean "no bitmap".** kern has real 1×1 glyphs — the dots of `i j ; : !`.
   `hi & 0x80` is the unmapped marker. Conflating them blanks every dot in the font.
3. **A mapped glyph can have an offset delta of 0** — the first glyph of any pool starting at 0.
   That is why v2 writes `zigzag(delta) + 1` and reserves 0 for "no bitmap".
4. **A bitmap may read a few bytes past the end of the pool.** `cjk_zh` addresses 1,968 in a
   1,550-byte pool and kern's renderer draws zeroes. A reader that rejects it rejects a font kern
   ships.
5. **The advance is not `width + 1`.** `<U+0031>` is 2 px wide with advance 4; `<U+0320>` has
   advance 0. It is per-glyph data, not a rule.
6. **The CRC covers entries + pool and not the header.** A reader seeded over the whole file
   validates against itself and against nothing kern ships.

## 4. The simple face, and what merging two formats found

This set used to have two font writers. `font.py` wrote a **third** thing: a 24-byte envelope
with the FourCC `"FNT1"` and a format version of **1**, beside kern's `FNT1` (its own version
scheme) and beside this spec's index format. Three fonts, two of them claiming the same name,
neither able to read the other. That is not a harmless extra — it is the exact failure the user
named when they said no version suffix would be accepted as a refactor.

So there is **one font**, and it is this section's format with the simple face as its degenerate
case: one cell, no pool sharing, a 9-byte index entry holding `(codepoint, offset, width)` and a
10-byte format header holding `(cell_w, cell_h, baseline, flags, glyphs, fallback_cp)`. 95 ASCII
glyphs in **1,641 B**, of which the index is 855 B — **52 %**, against `tiny5`'s 62 %.

Two things moved in the merge, and both are corrections rather than choices:

- **the FourCC is gone.** A font is kind `0x11` in the one envelope (`CAIRN.md` §2.2); there is no
  `"FNT1"` anywhere in this implementation, and a tool that wants to know what it is holding asks
  for the kind. Two identifiers for one thing was the defect `LANG.md` §7 found family-wide, and
  this file was one of the two that had it.
- **the index offsets are relative to the first bitmap, not to the file.** They were absolute,
  which made a font's bytes depend on the length of the envelope in front of it. That is invisible
  until the envelope shrinks — and then a shorter envelope silently invalidates every font ever
  written. The reader that found this was reading its own length byte as the first byte of the
  format header, and the only symptom was glyph `0x200000` declaring a width of 0.

The moral is unchanged and now measured on one format instead of two: a fixed 9-byte entry per
glyph is the dominant cost in every bitmap font ever shipped, and it is the easiest thing in the
format to stop paying.

## 5. What is not here

No kerning, no hinting, no anti-aliasing (1bpp only — kern's `2BPP` flag exists in no shipped
font), no vertical metrics beyond one baseline, no vertical writing for the CJK case. A radio's
font is a 5×7 readout; a hinting engine costs more flash than the font.

**No converter.** Nothing turns an `FNT1` v1 font into v2 on a device, and the reason is outside
this set: kern's readers check `version >= 0x0100`, so they would accept a v2 font and misparse
it. The version check must compare the major byte first. That is a one-line fix in kern and a
prerequisite for shipping v2 at all.
