# ASSETS — one file that carries a set of the others

**Status:** current. Implementation in [`impl/cairn/assets.py`](impl/cairn/assets.py), checked by
`./impl/run_tests.sh` group 24. The payloads are the formats this set already owns: `FNT1`/`FNT2`,
`ICN1`+`SYM1`, `LNG1`/`.lang`, `.ton`, `.pal`.

**One sentence:** three font files, two icon packs, twelve languages, sixteen tone sequences and four
palettes ship as **seventeen separate files with seventeen names today** — an asset bundle is the
container that makes them one artifact with one version, one checksum and one atomic install, without
re-encoding a single byte of any of them.

---

## 1. The problem this solves, stated in files

kern ships its media as loose files and the firmware names them by path:

```
assets/media/tiny5.fnt    40,071 B      3,678 glyphs
assets/media/cjk_ja.fnt    4,630 B
assets/media/cjk_zh.fnt    2,478 B
assets/media/kern_kit.icn  1,040 B
assets/media/kern_apps_16.icn 528 B
assets/media/lang/*.lng   12 files
```

Six consequences of "loose files, named by path", every one of them observable:

1. **A partial install is a working radio with a broken screen.** Copy five of six files and the
   radio boots; the sixth is a blank panel with no error, because a missing font is a missing lookup,
   not a boot failure.
2. **There is no version.** Each file has its own header and its own version; there is no statement
   anywhere that "these six files are the 2026-12 language pack for this firmware".
3. **There is no set-level checksum.** Verification is per file, so a set that is internally
   inconsistent — a language pack whose `font_hint` names a font that is not installed — verifies
   perfectly and renders nothing.
4. **The install is not atomic.** A power loss between file four and file five leaves a mix of two
   generations, which is precisely the state a filesystem's own atomicity was supposed to prevent.
5. **Deduplication is impossible.** `cjk_ja` and `cjk_zh` share thousands of glyphs and are two
   separate pools; nothing can say "these two files share a bitmap".
6. **There is no place to say what an asset is *for*.** A `.pal` is a palette — of what, for which
   panel, in which language?

`SECTION_ASSETS` in `.pkg` is kern's attempt at this, and it is the shape of the right answer with
the wrong contents: a 4-byte record per asset (`kind u8`, `id u8`, `len u8`, then the payload) whose
`len` is **one byte**, so no asset may exceed 255 bytes, and whose kinds are three hardcoded enums
(`ASSET_ICON_8`, `ASSET_ICON_16`, `ASSET_ICON_TRAY`). A font cannot fit in that format. The bundle
below keeps the shape and fixes the two things: a 32-bit length, and a **type tag** rather than an
enum.

## 2. `AST1` — the bundle

```
 0   4  ident "AST1"
 4   2  version
 6   2  asset_count
 8   4  set_id           the same value for every bundle in one release
12   4  set_version      bumped when any member changes
16   4  total_len        the file's own length, so truncation is detectable
20   2  directory_off    always 32
22   2  flags            bit0 sealed, bit1 signed
24   4  crc32            over bytes 32..end
28   4  payload_off      where the payload area starts
32   .. directory, asset_count × 16 bytes, sorted by (type, id)
     .. payload area: each asset, 4-byte aligned
```

A directory entry is **16 bytes**:

```
 0   4  type            ASCII fourcc: "FNT1" "ICN1" "LANG" "TON1" "PAL1" ...
 4   2  id              which one; a font's own id, a language's index, a palette's index
 6   2  flags           bit0 required, bit1 patchable
 8   4  offset          from payload_off, 4-aligned
12   4  length          exact, unaligned is allowed inside
```

**The type is a fourcc, not an enum, and that is the whole difference from `SECTION_ASSETS`.** An
asset whose type this reader has never seen is **skipped and preserved**, exactly as an unknown TLV
field is preserved ([CAIRN.md](CAIRN.md) §3.2). A firmware that adds a bitmap font in 2027 adds
`"FNT3"` to the directory and an older radio still installs the bundle, uses the four members it
understands, and does not corrupt or drop the fifth. An enum cannot do that: `kind = 9` is either a
parse error or a guess.

**`length` is 32 bits, so a 40 KB font fits.** That single change is why this format exists at all.

## 3. The rules that make it a *set* and not a zip

1. **`set_id` + `set_version` identify the release, not the files.** Two bundles with the same
   `set_id` and different `set_version` are two generations of one thing, and a radio may hold both
   during an upgrade because the install is a directory swap, not seventeen file writes.
2. **`flags` bit0 (`required`) means the bundle is unusable without it.** Three of the six formats
   are required (one font, one icon pack, one palette for the panel) and the rest are not; a reader
   that finds a `required` member it cannot use **refuses the whole bundle**, because a half-set is
   a half-broken screen. This is the one place a bundle is stricter than a table.
3. **Cross-references are checked at install, not at draw.** A `LANG` asset's `font_hint` must name a
   font `id` present in the same bundle or in the base set. That check is the reason the set is one
   artifact: it is the *only* place where the relationship between two formats can be verified
   before something is drawn wrong.
4. **Deduplication is a manifest field, not a byte trick.** `flags` bit1 on a font means "this font's
   pool is a subset of another's"; the specification allows a font to carry zero bytes of its own
   and reference another member's pool by `id`. Measured in kern: `cjk_ja` and `cjk_zh` share 0
   glyphs of 252 and 114 — the pairs that actually share bitmaps are two sizes of one face, not two
   languages — so this is a field for the case that will exist, and it is not used by any shipped
   asset.
5. **The payload is byte-for-byte the member format.** A `.fnt` inside a bundle is the same bytes as
   a `.fnt` on its own. There is no inner header, no re-encoding and no nesting: the bundle is a
   directory and a concatenation, which is what makes it trivially extractable by a tool that does
   not understand any of the member formats.

## 4. Why not `.pkg`, and why not a filesystem directory

**Not `.pkg`:** a `.pkg` is executable-or-service content with an identity, capability imports and a
seal; putting fonts in it means every asset change invalidates the payload CRC of an executable, and
an app's assets cannot be installed without installing code. The bundle is a *data* artifact and the
image is a *code* artifact, and a `.pkg` may reference an `AST1` bundle by `set_id` in its
`SECTION_ASSETS`-replacement section — one reference, not embedded bytes.

**Not a filesystem directory:** a directory of loose files has no set version, no set checksum and no
atomic install (§1, defects 2, 3 and 4). The filesystem gives atomically-committed *files*; the
bundle is what makes seventeen of them one thing to install. This is not a workaround for a missing
filesystem feature — it is a missing level in the artifact hierarchy.

## 5. Measured

Built and round-tripped in `group 24` from the real bytes: `tiny5.fnt`, `kern_kit.icn`,
`kern_apps_16.icn` and the tone presets, with their own sizes.

| | loose (sum of files) | bundled | overhead |
|---|---|---|---|
| 4 members, one of each format | 10,000 B | 10,000 + **98** B | 0.98 % |
| directory entry per asset | — | **16 B** | — |
| 12 language packs, 1 KiB each | 12,288 B | 12,288 + **226** B | 1.8 % |
| the same set as 12 loose files | 12 files, 12 names, 12 versions, 0 set checksums | **1** file, 1 version, 1 CRC | — |

**The overhead is 16 bytes per member plus 34 that do not grow**: a 14-byte envelope, two length
bytes, a 4-byte seal and a 14-byte format header. The first draft of that header carried a
`dir_off` that is always zero because the directory follows the seal directly, and a 16-bit
payload length that would have refused a 100 KB voice pack — a field that cannot vary and a field
that is too narrow, which is the pair of mistakes this set keeps finding. — the form is the bundle's flags and the
count, the directory offset and the payload length are three fields the reader has already read
from the directory and cannot be given a chance to disagree with it. There was a 32-byte header
here before the envelope refactor, and four of its fields were a FourCC, a version, a length and
a total that the envelope now carries for every format in the set.

## 6. The minimum a bundle can be, and why it is not 32 bytes

A bundle with nothing in it used to cost a **32-byte header describing nothing**: a set id, a
set version, a count of zero, a CRC over an empty body and a payload offset pointing at the
end. Defensible arithmetic and a hard refusal on a 2 KB part, which is most of the 8-bit
world — and a container format whose floor is above a platform's entire flash does not get
used on that platform at all.

So the encoding follows its content, in three forms, and **no byte says which one it is**:

| form | size | when | what it drops |
|---|---|---|---|
| **empty** | 6 B | no members | the set id, set version, flags, CRC and payload offset — five fields describing data that does not exist |
| **compact** | 12 B + 12 per member | the caller cannot spend 4 B on its own CRC | `crc32` and `payload_off`, both derivable from the directory; `flags`, which the caller can carry |
| **full** | 32 B + 16 per member | the default | nothing |

The reader tells them apart by **length**: 6, or 12 + 12n, or everything else is full. That
is the same rule `RIGWIRE` uses for its short and long frames, and it is why no flag byte is
needed: a length that does not match a form's arithmetic is a refusal, not a guess.

The numbers, from `impl/cairn/assets.py`: an empty set is **6 B** instead of 32, a one-member
set is **30 B** instead of 56, a three-member set **69 B** instead of 112. The per-member cost
of the compact form is 12 B against 16, because a compact entry carries no flags — a
trade a part with 2 KB of flash makes and a part with 2 MB does not have to.

**A small form the reader cannot read is a small form nobody uses**, so `from_bytes` accepts
all three, and group 44 asserts a round trip through each at 0, 1 and 3 members.
## 7. What is not here

- **Compression.** A font's pool is already deduplicated and its index is dense; `LNG1` already
  carries a BPE table. A general-purpose compressor over the bundle would save single-digit percent
  on data whose own format was designed to be compact, and it would make every member unreadable
  without the decompressor. Not worth it.
- **Per-member signatures.** The bundle carries one CRC32 and an optional seal; a firmware release
  container (`BACKPLANE.md`) signs the *release*, which is where trust belongs.
- **A delta format.** Updating one language of twelve should not rewrite 12 KB, and a delta patch is
  a real need — it is also a second, more complex specification (a patch has to be applied to an
  exact previous image or not at all), and it belongs after the release container's signing story is
  settled, not before.

