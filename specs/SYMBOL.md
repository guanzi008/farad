# SYMBOL — an icon is pixels plus what a UI has to know about it

**Status:** current. The pixel payload is `ICN1`, read and written byte-exactly by
[`impl/cairn/faradcompat.py`](impl/cairn/faradcompat.py); the per-symbol metadata below is this
spec's, checked by `./impl/run_tests.sh` group 23.

**One sentence:** a symbol is a bitmap **and** a small sheet of facts about how to draw it — whether
it scales, where its optical centre is, what it mirrors under right-to-left text, which colour slots
it paints with, and what it is called in every language — because a bitmap without those is a
picture that every consumer has to guess about.

---

## 1. What kern ships, and the one thing it does not carry

`ICN1` (see [FARAD-COMPAT.md](README.md) §2) is a good pixel format: a 16-byte header, a
power-of-two `record_stride`, and `record(id) = 16 + ((id - base_id) << shift)` — no search, no
multiply. Two packs ship; both round-trip byte-exactly.

What it does not carry, per symbol:

| missing | consequence today |
|---|---|
| an id → name map | a tool that wants "the battery icon" hard-codes a number |
| which colour slots a symbol uses | a mono renderer assumes "black on white" for all of them |
| an optical centre | a 12×12 glyph inside a 16×16 cell draws off-centre on every panel |
| a mirror flag | an arrow that must flip for Arabic or Hebrew has no field saying so |
| a scale allowance | a 16×16 symbol on a 32-pixel row is either stretched or boxed, per consumer |
| a variant hint | the same concept at 8×8, 16×16 and 32×32 are three unrelated ids |

`ICON_PACK_FLAG_VAR_WIDTH` is declared, set by nothing and read by nothing — a flag that exists to
promise exactly the variable-width case above and delivers no metadata at all.

## 2. `SYM1` — the metadata, 16 bytes per symbol, in its own table

The pixels stay in the `.icn` pack, untouched, because that format is right. The metadata is a
**separate table keyed by the same id**, so a radio that has the pack and not the table still draws
everything; the table only makes it draw *better*.

```
 0   2  icon_id        u16  matches ICN1's (base_id + index)
 2   1  sym_class      u8   0 generic, 1 status, 2 action, 3 band, 4 mode, 5 brand, 6 user
 3   1  slot_fg        u8   palette slot for "1" bits
 4   1  slot_bg        u8   palette slot for "0" bits (255 = transparent, no background)
 5   1  slot_accent    u8   third slot for symbols with two ink levels (bpp > 1)
 6   1  bpp            u8   1, 2 or 4 bits per pixel
 7   1  flags          u8   bit0 mirrorable, bit1 scale_ok, bit2 has_badge_anchor
 8   1  origin_x       u8   optical centre, in cells
 9   1  origin_y       u8
10   1  cell_w         u8   the symbol's own size, which may be smaller than the pack cell
11   1  cell_h         u8
12   2  alias_id       u16  a LANG.md string id; the symbol's name in the operator's language
14   1  variant_of     u8   same concept at another size; 0 = none
15   1  style_ref     u8   into the codeplug's STYLE table; 0 = use these slots as written
```

**`origin_x`/`origin_y` is the field that fixes the most visible defect.** A 7×7 icon in a 16×16
cell has nine pixels of slack, and every renderer in every firmware splits it 1:1 with integer
division and lands half a pixel off. Storing the optical centre means centring is a field, not a
convention, and an icon designer can put a battery's own centre where the battery actually is.

**`cell_w`/`cell_h` smaller than the pack cell** is how a symbol shares a pack without wasting the
cell: a `kern_kit.icn` record is 8×8, and a 5×5 icon declares 5×5 and the renderer uses the origin
to place it. Measured: `kern_kit.icn` uses **64 of 64** bits per cell, so today every icon is
full-cell; declaring a smaller `cell_w` and leaving the margin transparent is how a second pack
gains the ability later without a format change.

**`variant_of`** is a one-byte answer to "which of my three battery icons is this": the 8×8, 16×16
and 32×32 versions set the same `variant_of` to the smallest one's id, and a renderer picks the
largest that fits its cell instead of the consumer matching by name.

**`flags` bit1 (`scale_ok`)** is the honest answer to whether a symbol may be resampled. A
pixel-art battery at 8×8 scales to 16×16 by doubling each pixel and looks correct; a compass rose
does not. One bit per symbol beats a global pack flag that is wrong for half the contents.

## 3. Colour, without a colour in the record

A symbol carries **slots**, never colours — `slot_fg`, `slot_bg`, `slot_accent` index
[COLOR.md](COLOR.md)'s palette. Three consequences, and they are the point:

1. One `.icn` renders on a mono panel (fg = on, bg = off), a 4-bit STN (fg = slot 1, bg = slot 0)
   and a 65k TFT (whatever the palette says) with no conversion step and no second pack.
2. A theme is a `.pal` file, not a re-render of every icon. Changing the accent colour of 400 icons
   is 16 bytes.
3. A symbol with `slot_bg = 255` is transparent and can sit over a coloured row; one with a real
   `slot_bg` paints a box. That is a per-symbol decision because it is a per-symbol *design*.

Measured: with the metadata in a separate keyed table, a 400-symbol pack costs **400 × 16 = 6,400 B**
of metadata against 400 × 8 = 3,200 B of pixels — so the metadata is twice the pixels. That is the
honest cost, and it is why the table is optional: a pack without `SYM1` still draws, and a radio that
cannot afford 6 kB of icon metadata drops the table rather than the icons.

## 4. Packs, prefixes and the id space

An id is a `u16` and the top four bits name the pack's **namespace**, so two vendors never collide
without a registry:

```
0x0000..0x0FFF   system: status bar, battery, signal, keypad, arrows
0x1000..0x1FFF   bands: the frequency ranges a radio knows
0x2000..0x2FFF   modes: modulation families
0x3000..0x3FFF   brands
0x4000..0xEFFF   application, allocated by the app's `.pkg` identity
0xF000..0xFFFE   user
0xFFFF           "no symbol"
```

`ICN1`'s `base_id` maps a pack's first record to its namespace, so the addressing stays one shift and
the ids stay globally meaningful. A pack that ships only bands loads into `0x1000` and its ids are
the same numbers another radio would use for the same bands.

## 5. Why the metadata is 16 bytes and not 15

Fifteen fields of payload fill sixteen bytes because `style_ref` is the sixteenth: a symbol may
name a row of the codeplug's `STYLE` table ([CODEPLUG.md](CODEPLUG.md) §3) instead of writing
three slot bytes itself, and then the palette relationship for a whole family of symbols is one
record. A symbol that uses it sets `style_ref` non-zero and the reader takes the slots from the
style; a symbol that does not leaves it zero and its own three bytes are the truth.

Sixteen is also the stride, and a stride that is a power of two is what makes
`metadata(id) = base + (id << 4)` one shift. A 17th fact later is a `SYM2` with its own version,
which a reader can detect — which is the difference between a format and a byte it ignores.

## 6. Measured, and what is not here

- `kern_kit.icn`: 128 symbols at 8×8 in a stride of 8, **64/64 bits used**, 1,040 B total.
- `kern_apps_16.icn`: 16 symbols at 16×16 in a stride of 32, **256/256 bits used**, 528 B.
- `SYM1` for the 128-symbol pack: 128 × 16 = 2,048 B, i.e. twice the pixel data.

Not here: **animation** (a state that needs motion is a badge or a colour blink, and a frame table
would double every number above); **vector symbols** (flash cost, and a 1bpp bitmap at the panel's
own resolution is already exact); **anti-aliased edges** (that is a `bpp` of 2 or 4, which `SYM1`
carries, and the renderer's problem, not the format's).
