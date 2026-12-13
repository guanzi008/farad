# COLOR — palettes, slots, and enough colour space to outlive the panel

**Status:** current. Implementation in [`impl/cairn/color.py`](impl/cairn/color.py); the
numbers below are checked by `./impl/run_tests.sh`, group 18.

**One sentence:** a **palette** is sixteen slots, each a colour in a tagged space; a **slot** is a
role (`foreground`, `alert`, `dmr`); and every symbol, channel, zone and contact in a codeplug
references a *slot*, so one asset set and one codeplug render on a mono LCD, a 16-colour STN and a
65k TFT without a per-panel file.

---

## 1. The constraint that decided the design

The user asked for "tons of future space" in colour. The temptation is to put 16-bit RGB in every
pixel and call the space future-proof; that is not future space, that is today's panel paid for in
flash. The real requirement is that **an asset written for a 16-colour panel must be usable,
without conversion, on a panel that does not exist yet** — and that is a property of the
*indirection*, not of the precision.

So there are two things, and they are separate:

- a **colour**, which is a number in a defined space;
- a **slot**, which is a role. A symbol says "this pixel is slot 3". It never says "this pixel is
  orange".

## 2. The colour space: tagged, and small

```
u8  space     0 = slot, 1 = grey, 2 = 4-4-4 RGB, 3 = 5-6-5 RGB, 4 = 8-8-8 RGB,
              5 = 8-8-8 RGBA, 16 = do not draw (transparent)
then the value in that space
```

A colour is **one byte plus its payload**, so:

| space | bytes | what it is for |
|---|---|---|
| slot | 1 | the default: a role, resolved by the theme on the device |
| grey | 1 | one byte, for a mono panel with 4 grey levels — or 8, or 16 |
| 4-4-4 | 3 | 4,096 colours: every 16-bit panel that used 4-4-4, and a theme |
| 5-6-5 | 3 | 65,536 colours: the TFT that ships today |
| 8-8-8 | 4 | 16.7 M: the panel somebody will fit in two years |
| 8-8-8-8 | 5 | with alpha |

`space` is on the wire, per colour. That is the "future space": a new space is a new **tag**, not
a version bump, and a reader that does not know a tag refuses *that colour* rather than the file
— which is the R2 rule ("preserve what you do not understand") applied to a value instead of a
field.

**Measured:** a 32-byte theme of 16 colours costs 16 × 1 byte when they are all slots, and 64 bytes
when they are all 4-4-4. A mono theme of 16 grey levels costs exactly **16 bytes**. The same
`.thm` file is used by all three panels because the tag says which one it is and the radio picks
the space it can draw.

## 3. Slots, and the honest limit on them

16 slots, 4 bits, because the symbol format stores a slot per pixel in 4 bits and that is what
makes an icon 45–68 bytes (CAIRN.md §8.1). The first four are roles that every UI in the world
already has:

| slot | role |
|---|---|
| 0 | foreground |
| 1 | background |
| 2 | accent |
| 3 | alert |

and 4–15 are the theme's to name. A symbol that uses only slot 0 is correct on every panel ever
made, including one with no colour at all — that is the property that makes the mono case free
rather than a fallback.

**What is deliberately not here:** no per-pixel alpha in a symbol (an icon with soft edges is a
2bpp/4bpp symbol or it is a bitmap, and pretending otherwise makes the mono renderer impossible);
no HDR; no colour management. A radio's display is a status readout, and a colour space with a
working name and a numeric tag is enough to outlive every panel it will meet.

## 4. The `.pal` file — a palette is sixteen slots, and it is where a codeplug gets its colour

A codeplug stores slots, and a palette is what turns a slot into a colour. That file is `.pal`:

```
 0   4  ident "PAL1"
 4   2  version
 6   2  slot_count      1..256   (16 is the default; more is a per-device extension)
 8   1  panel_bits      how deep this palette was authored for: 1, 4, 8, 16, 24
 9   1  flags            bit0 = this is a device default; bit1 = it may be substituted
10   4  name_id          a LANG.md string id, so a palette is called something
14   2  header_crc16
16   .. slot_count entries: a tagged colour, 1..5 bytes each ( §2 )
```

`slot_count` is why 16 is not a magic number in the wire format: `foreground`, `background`,
`accent` and `alert` are 0..3 by convention everywhere, and 4..15 are the theme's. A firmware that
wants a `dmr`, a `nxdn`, a `marine` and an `airband` slot in one radio uses 20 slots and no format
change; the *codeplug* still stores a slot byte, so a codeplug made for 16 loads on a radio with 20.

**Panel depth is authored, not queried.** `panel_bits` says what the designer had in mind, so a
4-bit palette on a 24-bit panel renders as its own colours and not as a nearest-match surprise. Slot
0 of every palette is required to be resolvable in **one** bit, which is what makes a mono panel
free: a palette whose foreground or background needs more than light/dark is a palette that has
assumed a panel it does not have.

**Measured** (`run_tests.sh` group 18): a 16-slot palette of all-slot entries is **16 B**; a 16-slot
4-4-4 palette is **64 B**; a mono 16-grey palette is **32 B**; a full 8-8-8 palette with alpha is
**96 B**. One `.pal` therefore costs between one and six channel records, and it is the only file
that has to change when a panel changes.

## 5. Where colour attaches, and what it is forbidden to do

A slot is attached at four levels, and the rule is that **a lower level always wins, and every level
may be absent**:

| level | field | who sets it |
|---|---|---|
| panel | the `.pal` file | the firmware, one per display it ships |
| record type | `STYLE` table defaults | the codeplug author, sixteen rows |
| record | `color_primary` / `color_accent` / `color_fg` | the codeplug author, per channel or zone |
| state | the badge and `flags` (invert, dim, blink, struck) | the UI, at draw time |

A colour is never stored as RGB in a codeplug, a channel, a zone or a symbol. The one place a literal
colour exists is a `.pal` file, and it is tagged with the space it is in. That is the whole contract,
and it is what makes a theme a file rather than a firmware build.

## 6. Why a tag and not a version number

The reflex is to say "colour format v2" when a new space appears. That is how six incompatible
headers happen. A tag costs one byte per colour, is read without knowing anything else, and
degrades per value instead of per file — so a 2019 radio can draw a 2026 theme's slots and refuse
only the one colour it has never heard of.
