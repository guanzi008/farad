# CAIRN — the codeplug and data format

**Status:** current. **One document per standard, no superseding chain.** Implementation in
[`impl/cairn/`](impl/cairn/); every number below is checked by `./impl/run_tests.sh`.

**One sentence:** a CAIRN file holds exactly one table, whose record layout is described by data
carried in the file, addressable with one shift, readable and verifiable on a Cortex-M0+ with
under 400 bytes of RAM.

**The design rule, stated first because everything else follows from it.** There is no field
named `reserved` anywhere in this format and there is no area "for future use". Both were
tried and both are wrong for the same reason: they are a promise that somebody will think of
something later, in space that has already been spent, with no rule about who may write there
or what happens when two people do. What replaces them is a **mechanism with rules** — a
descriptor that describes the record, and TLV areas that are nameable by anyone and preserved
by everyone. Extensibility is a property of the reader, not a hole in the writer.

---

## 1. Why one table per file

Considered and rejected: one file containing channels, zones, contacts, bandplan, presets and
assets. It is more convenient for the user and worse in every other respect.

- A radio editing one channel rewrites one 64-byte record and one commit record. It does not
  rewrite the zone table to change a frequency.
- A corrupted channels table does not take the bandplan with it.
- A radio that only needs the bandplan (an SDR dongle, a scanner) reads one file, not a
  container parser.
- A radio with 8 KB of SRAM never holds more than the table it is looking at.

The user-facing convenience is handled differently: a **codeplug package** (`.cpg`, §10) is a
small container of tables for distribution. Tables are the storage unit; `.cpg` is the sharing
unit. Both exist because they answer different questions.

## 2. Header — 40 bytes plus a length field: the envelope, then CAIRN, and no reserved byte

Every format in this set begins with the same 14-byte envelope (§2.2). CAIRN's own header
continues past the length field that follows it, and the two together are 40 bytes for a file
under 256 bytes, 42 for one under 64 KiB, 44 for one under 4 GiB:

```
  0   2  kind               0x01 table, 0x02 index, 0x03 package       ┐
  2   1  version            1                                          │
  3   1  min_reader         a reader older than this MUST refuse       │ the shared
  4   1  flags              bit0 big-endian body, bit1 body is CRC-32  │ envelope,
  5   1  body_shift         payload length in 1 << this bytes           │ §2.2
  6   4  ext_off            absolute offset of the TLV area, 0 = none   │
 10   2  ext_count          TLV entries there                          │
 12   2  crc16              CRC-16 over the envelope AND bytes 18..43  ┘
 14  1..4 payload length    the width is `body_shift`
 ..   1  log2_stride        record size = 1 << this, 4..8 (16..256 B)
 +1   1  rec_flags          bit 0 = records carry a trailing CRC-16
 +2   4  record_count       24 bits on disk, stored in 32
 +6   2  max_records        per-bank capacity
 +8   4  index_off          absolute offset of the sorted index, 0 if none
+12   4  record_area_off    >= the header length and a MULTIPLE OF THE STRIDE (enforced)
+16   4  table_crc32        CRC-32 over the record area
+20   4  generation         commit counter, matched by the journal (§9)
+24  16  uuid               format-lineage uuid
```

**There is no reserved byte, there is no magic, and there are no stored lengths.** Four fields
the old 64-byte header carried are gone because the envelope now stores each of them once for
every format in the set: the FourCC (`CAIR`), `header_len` (a format knows its own), `total_len`
(the envelope's length field) and the second copy of the integrity primitive. The uuid is 16
bytes of lineage, not padding.

**The one CRC seals two ranges, and that is not a detail.** It covers the envelope's first
twelve bytes *and* CAIRN's geometry after the length field, skipping the length itself because
the length is what says where the second range begins. The first version sealed only the
envelope — and then believed `log2_stride`, a field that lived in no CRC at all, and fed it to
`1u << log2_stride`. A corrupt stride went straight into the pointer arithmetic R4 exists to
prevent. The C reference computes the seal in exactly one function, `tbl_header_crc()`, and both
the writer and the reader call it.

`log2_stride` rather than `record_stride`, because every record access is
`area + (i << log2_stride)` and a stored stride would be a multiply by a value the parser
cannot trust. A stride that is not a power of two is refused (`GEOM`), not divided by.

### 2.1 The five constraints that decide the header

Each of these is a way to hold a table whose bytes are still readable but whose meaning is not.

**Records begin on a multiple of the stride.** Record *i* is at `record_area_off + (i <<
log2_stride)`, so record 0 must be at 0, 64, 128 — not at 16. A file where `record_area_off` is
not a multiple of the stride is **rejected** (`ALIGN`), never repaired: a reader that guesses
the base has invented a layout, and two readers that guess differently disagree about where
every channel is.

```
+0      +32     +64     +96     +128
| rec 0 | rec 0 | rec 1 | rec 1 | rec 2
+-------+-------+-------+-------+-----
 burst 0  burst 1  burst 2  burst 3
```

Stated precisely, because it is easy to overclaim: a 64-byte record **cannot** avoid spanning
two 32-byte bursts; it is twice the width. The guarantee is that it spans a whole number of
them and that no burst is ever shared between records, so a transfer never begins mid-burst.

**Counts were too narrow.** `max_records` was `u16`, capping a table at 65,535 records — and a
2 MB radio at 32 bytes per channel needs exactly 65,536. The format ran out of address space at
the size of its own target hardware. `record_count` is now 24 bits on disk and 32 in RAM;
capacity stays 16 bits because capacity × 256 ≤ 16 MB is beyond any radio's flash.

**The per-record CRC was missing, then misplaced.** It was described in prose and absent from
the layout, so corruption was silently accepted and a garbage frequency reached the display. It
is now the **last two bytes** of every record: no interior offset, no two-span hash, and it
survives any future field inserted above it.

**A `u64` at offset 28 silently grew the header past 64 bytes** on every 8-byte-aligned target,
in the version of this header that existed before the envelope refactor. `generation` is a `u32`.
2³² commits is one per minute for eight thousand years; the width was never the constraint, the
alignment was — and the same instruction is why the C struct that `tbl_header_parse()` fills is
**63 bytes**: it is never cast onto a buffer and never written to flash, so rounding it up "for
alignment" would be cargo-culting a constraint that does not apply to it.

**A 64-bit extent check pulled in `__aeabi_llsl`** — a libgcc call inside the parser that must
run before libgcc is guaranteed to exist. Because `max_records × stride ≤ 65535 × 256 =
16.7 M`, 32-bit arithmetic is provably sufficient:

```c
if (span > (uint32_t)len - out->record_area_off) return CAIRN_E_SHORT;
```

### 2.2 The envelope every format shares

A set of formats with one header per format is not a set. Each had its own way to declare a
version, and no stated rule for choosing between CRC-16, CRC-32 and SHA-256, so a future format
would have picked arbitrarily. All of them now start with the **same 14 bytes**, and one tool can
answer "what is this" for anything it is handed (`kind_of()` in
[`impl/kx/envelope.py`](impl/kx/envelope.py)) from two of them.

```
 0   2  kind        the format. 0x00-0x0F core data | 0x10-0x1F presentation |
                    0x20-0x2F transport | 0x30-0x3F code. **This is the magic.**
 2   1  version     the format's own version
 3   1  min_reader  a reader older than this refuses the file
 4   1  flags       bit0 big-endian body | bit1 body is CRC-32 sealed | bit2 extension |
                    bit3 streaming body
 5   1  body_shift  payload length is written in `1 << body_shift` bytes
 6   4  ext_off     absolute offset of the extension area, 0 = absent
10   2  ext_count   TLV entries there
12   2  crc16       CRC-16/CCITT-FALSE over bytes 0..11
14   .. one to four bytes of payload length
..   .. the payload: the format's own header, then its body, then the extension area
```

**Fourteen bytes, and this replaced two.** The set had a 24-byte header with a 4-byte FourCC, a
1-byte kind and a 2-byte CRC-16, and `LANG` had a 20-byte header with a 4-byte kind and a
4-byte CRC-32. Between them that is two registries (`magic → format` and `kind → format`),
two answers to "what is this", and two places a version can disagree — which is precisely the
defect this document's `LANG.md` §7 finds in `STR1` and its siblings. A replacement that
introduces a second envelope has not replaced anything.

What went, and why each of them was not paying for itself:

| the 24-byte header had | it cost | and it is now |
|---|---|---|
| a 4-byte FourCC | 4 B in every file, and a second identity | gone: the kind is the identity |
| `header_len` as 4 bytes | 4 B to allow a 4 GB header | the format knows its own header length |
| `total_len` as 4 bytes | 4 B to allow a 4 GB file | the length field, sized to the file |
| `ext_off` **and** `ext_count` with a flag saying nothing | — | kept: they are the one thing a reader cannot compute |
| a "reserved" byte | 1 B of nothing | there is no reserved anything (R3) |

**The length is exact, not approximate.** `body_shift` picks the narrowest of 1, 2, 4 or 8 bytes
that holds the payload: an empty file spends one byte, a 12,288-byte page map spends two, a
2 MiB store spends four, and `LANG`'s 23,512-byte table spends two. A fixed two-byte length was
rejected because 65,535 B is a real ceiling — `FILESYSTEM.md`'s medium is 2 MiB — and a fixed
four-byte length was rejected because a codeplug that is ten thousand times the size of the
flash is not a file this set writes.

**The payload offset is computed, never stored.** The header is 14 bytes; the length field
follows it; the payload follows the length field. So the payload starts at 15, 16, 18 or 22
depending on how big it is, and `payload_off` is the field every format reads. A format that
assumed "just after the envelope" read its own length byte as the first byte of its header, and
it worked right up until the file was big enough to need a wider length — which is how `font`
came to declare a glyph at `0x200000` with a width of zero.

**Integrity is two-level, and the split is the point.** `crc16` seals the 12 bytes before it, so
no field in the envelope is believed until it passes — the rule that stops a corrupt `body_shift`
from becoming an out-of-bounds read. The *payload* is sealed by the format that knows what it
means, and `F_CRC32` says how. A format that cannot use CRC-32 does not pay for one.

**A format's own flags are the format's.** The envelope's flag byte says how to read the
*envelope*. The strings' flags live in the string table's header, the font's in the font's. A set
that merged them would have an envelope that knows what a string is.

**The envelope is also where the extension area lives**, so CAIRN does not need a different
answer from BACKPLANE or BOARD about how a vendor adds data the specification has not thought of.

```
TLV entry:  0  2 id      high 4 bits = vendor class, 0x0 core, 0x1..0xF registered
            2  2 len
            4  N value
```

Core ids are assigned for the things every format in practice needs: `0x0001` a record layout,
`0x0002` a string pool, `0x0003` the owner, `0x0004` the source hash a file was generated from,
`0x0005` the generating tool, `0x0006` where per-unit calibration lives, `0x0007` a BCP-47
locale, `0x0008` "this file needs capability X", `0x0009` a detached signature reference,
`0x000A` unauthenticated comment. A vendor takes a class and owns 4096 ids inside it without
asking. **An entry a reader does not recognise is skipped and preserved byte-for-byte** — the
same rule as protobuf, which arrived at it the hard way: early proto3 *dropped* unknown fields
and quietly destroyed data written by newer peers until it was restored in 3.5.

**The kind bands are a permission, not a taxonomy.** Only the code band is executable, and it
holds exactly one kind, `0x30` `XFW`. A loader handed a `0x14` string table must refuse it, and
the band makes that a comparison rather than a list of twenty-four.

Three details inherited from real mistakes:

- **No unknown-sized structures.** EBML (RFC 8794) permits unknown-size elements, and they are
  a streaming convenience that requires the demuxer to know when to stop from context. A 6 KB
  RAM radio cannot afford that ambiguity, so every element here carries its own length (R4).
- **The endianness inconsistency is declared, not hidden.** Envelope and CAIRN integers are
  little-endian because the targets are little-endian and unaligned little-endian loads are a
  single instruction. CBOR integers are big-endian *by specification*, so a BACKPLANE manifest
  is big-endian inside a little-endian container. Replacing CBOR would remove the inconsistency
  and cost a hand-rolled schema language; it is stated once instead.
- **A format header is `sub`, and it is *inside* the sealed length.** The envelope carries it as
  an argument to the reader (how many bytes of the payload this format's header occupies), so a
  body's first byte is never a guess and the envelope cannot be told a lie about where it begins.

### 2.3 Which checksum, and why

Stated once so that no future format in this set has to choose arbitrarily.

| primitive | protects | why at that level |
|---|---|---|
| CRC-16, envelope | the header | 2 bytes, so a corrupt `log2_stride` cannot become an out-of-bounds read. Always checked first; no field is believed before it passes. |
| CRC-32, per region | stored data | the record area of a table, the payload blob of a container. Catches the bit rot that actually happens in flash. |
| SHA-256, across a boundary | anything from a stranger | a firmware payload, a manifest, a codeplug downloaded from a forum. Also what a signature signs. |
| CRC-16, per hot record | one 64-byte record | only where a 2-byte tax on 64 bytes is worth record-granular recovery. **Never on a cold record** — a TLV already carries its length. |

### 2.4 The version rule, stated once for every format in the set

Fourteen artifacts in this set carry magic and a version — `AST1` `AUD1` `BRD1` `FNT1` `ICN1`
`IDX1` `LNG1` `STOW` `STR1` `THM1` `TON1` `TRIM` `XFW2`, plus the keyed settings area — and
"honour the version" is not a rule until it says what a reader does with one it does not know. Every format here obeys the same four-state table:

| state | how it is recognised | read | written |
|---|---|---|---|
| valid | magic, version, lengths and checksum all agree | its records | yes |
| empty | the region is erased (`0xFF`) | nothing | yes: a new file |
| bad | anything else, including a truncated write | nothing | yes: a new file, the old bytes dropped |
| **newer** | our magic, a version **above** the one we implement | nothing | **never** |

The fourth row is the one that protects users, and it is not obvious. A tool that "tries anyway"
on a file from a later firmware destroys data it could not read; a radio that silently rewrites the
area keeps booting and shows the operator defaults with no error. So a newer version is read as
empty and **refused for writing**, and the refusal is reportable: the caller can say "this codeplug
was written by a newer tool, update" instead of quietly resetting somebody's 900 channels.

The cost is asymmetric and that is why the rule is stated rather than left to each format: an older
reader of a *newer* file loses every field at once and falls back to defaults, so a version bump is
the **last resort**. Everything else grows without one:

- a new record in a new quantity or tag: unknown records are preserved (`R2`, `AST1`, `TRIM`);
- a longer file of the same kind: the length fields bound it;
- a new header field: the header's own length field lets an older reader skip it;
- a new *setting*: a new TLV id, or a keyed-settings key (below).

That last one deserves its own statement, because it is the requirement that makes a format
extensible rather than merely versioned: **a format that enumerates its settings cannot grow.** Six
of the fields in a codeplug are stable forever (frequencies, tones, power, mode, name, zone); the
settings around them change with every firmware release. The answer is a **keyed settings area**:
`u16 key, u16 length, value` entries where

- an unknown key is **kept byte for byte**, never dropped;
- an absent key means "the radio's own value", which is **not the same as zero**;
- the first duplicate wins, and a writer drops later ones;
- an area whose version is newer than the reader's is **never written**;
- the key space is split: `0x0001-0x7FFF` assigned, `0x8000-0xFFFE` for a vendor or an experiment,
  and `0x0000`/`0xFFFF` are not keys.

RadioFoundry arrived at exactly this design independently, for exactly this reason (*"A new setting
gets a key, not a place in the layout"*), and it is the strongest available evidence that the rule is
right rather than convenient: two teams, one conclusion, from different codebases. `SETTINGS.md` is
where this set implements it.

## 3. Records are data: the descriptor

A fixed record layout forces every future field into either a wider record — which changes the
stride and invalidates every offset in every file — or a reserved byte hoping to be claimed
later. Neither is acceptable, so the layout is not fixed at all.

**A record's layout is not hard-coded in the reader. It is a descriptor carried in the table.**

```
field descriptor, 8 bytes each:
 0  2  id      stable numeric id, never reused, never renumbered
 2  1  offset  byte offset in the record
 3  1  type    u8 u16 u24 u32 u40 u48 u56 u64 i8 i16 i24 i32 i64 chars bytes nibbles
 4  1  count   1..255 for arrays, 0 for a scalar
 5  1  flags   REQUIRED | SIGNED | ENUM | DERIVED | HIDDEN
 6  1  param   enum id, unit code, or the field a DERIVED value comes from
 7  1  crc     CRC-8 over bytes 0..6
```

The descriptor lives in the TLV area (`0x0001`) and from there its bytes are `tfld.Layout` in
[`impl/cairn/tfld.py`](impl/cairn/tfld.py). Four consequences worth being explicit about:

**1. Every integer width exists, so fields are placed to avoid padding instead of padded to fit
a type.** The old record had six bytes of `reserved` because a `u8` at offset 22 could not be
followed by a `name_len` at 24 without losing one. With `u24`, `u40`, `u56` available, there is
no gap to fill. The channel is **25 fields, 64 bytes used, 64 bytes of record, zero slack**, and
the descriptor proves it: coverage of all 64 bytes is asserted in the test suite, so a future
edit that introduces a hole fails the build rather than becoming a new reserved field.

**2. The descriptor is validated, never trusted.** `Layout` refuses to exist if two fields share
an id, if a field overlaps its predecessor, if a field names an enum that is not in the
descriptor, or if a `DERIVED` field names a source field that is absent. This is not
decoration: writing the channel table for the first time, the validator rejected it with
`field 5 references missing enum 3`. The author had made exactly the mistake the validator
exists to catch.

**3. A writer cannot silently truncate.** Each numeric type carries its range and `_enc` refuses
out-of-range values per field. A truncating encoder is how a 1.3 GHz frequency becomes 145 MHz
on a 24-bit field, and how `800` becomes `32` in a `u8`; both were real bugs here before the
bound check.

**4. Compatibility is a computation, not a convention.** `reader_layout.compatible_with(file_layout)`
returns the list of things the reader cannot serve: a `REQUIRED` field that is absent, or a
field whose offset, type or count changed under the same id. A field the reader does not know
is *not* a problem — it is skipped and preserved. **Direction matters and is easy to get
backwards**: `self` is what the reader expects, `other` is what the file declares, and the
relation is not symmetric.

`REQUIRED` currently sits on exactly three channel fields: `rx_hz`, `tx_hz` and `preset`. Those
three are what makes a record a channel. Without them a table that had lost its frequency field
would load as sixty thousand silent channels — which is the class of silent failure this whole
format exists to prevent. The test suite asserts that a layout missing `rx_hz` is refused and
that a table missing an optional field is not, because a compatibility rule that never fires is
indistinguishable from no rule at all.

### 3.1 The 16-byte sidecar: where rare fields go

Found by auditing the channel rather than by guessing: it had **no transmit timeout and no way
to name an encryption key.** Both belong to a channel. Neither is set on most channels — a TOT
is usually a radio-wide setting and a key is usually inherited from a zone.

Widening the channel to 68 bytes was rejected: it breaks the power-of-two stride, which is the
single shift that makes addressing cheap. Squeezing them in by shrinking `name` was rejected:
it trades the field users actually type for one they almost never change. Instead, a **16-byte
sidecar** table, referenced by the channel's `ext_ref`, present only for the channels that need
it. The cost is a handful of bytes per table for the index of which channels have one, and
nothing at all for the other 59,900. `tot_s`, `key_ref`, `bclo`, `tx_delay_ms`, `rx_delay_ms`,
`flags`, `tx_limit_mw`, `rx_only_mhz_guard`, `crc16` — 9 fields, 16 bytes, no slack.

This is what the descriptor mechanism is *for*. A field that is rare belongs in a companion
table, not in a pad of unallocated space.

### 3.2 Cold records: TLV, not a wider record

Fixed-stride records are right for hot data — a scan loop must reach channel 8,412 with one
shift. They are wrong for cold data, and that is where the reserved-pad instinct comes from:
settings are the place where you "might want more later", so the fixed layout grows a hole.
So settings, VFO state, firmware-invented state and extensions are not fixed-stride records at
all. They are TLV (`impl/cairn/sdr.py`, magic `0xA7`), under five rules:

| | rule |
|---|---|
| **R1** | Field ids are permanent. Never reused, never renumbered. Reusing a number is the one change that corrupts silently — protobuf reserves both the number and the name for exactly this reason. |
| **R2** | An unknown field is skipped and **preserved**, and re-emitted verbatim. This is what makes forward compatibility real rather than aspirational. |
| **R3** | Defaults are omitted. An all-defaults 14-field settings record is **2 bytes**. |
| **R4** | No unknown-sized structures. Every record knows its own length. |
| **R5** | `required` is a compatibility break and is enforced on write. |

Wire types 0..6: varint, zigzag svarint, f32, f64, bytes, nested record, packed. A known id
arriving with a different wire type than the schema declares is **refused**, not reinterpreted:
`int32` and `sint32` share an encoding that is wire-compatible and semantically destructive, and
swapping them is how 120 becomes −60. That refusal is the difference between a format that
tolerates a sloppy writer and one that silently corrupts on it.

Measured: settings with a callsign, timezone and APRS interval = **16 B**; all fourteen fields at
maximum = **46 B**; a call sign and nothing else = 8 B. Hand-packing back into a fixed 64-byte
record was never going to beat that.

### 3.3 Reading a table you do not have the descriptor for

The descriptor removes the compiled-in layout, and it must not remove the fast path. A firmware
that needs the scan loop to be a shift carries the channel descriptor compiled in — it is 344
bytes, once, and it is the same bytes the file carries. The file's copy is used when a table
arrives from a newer host: the reader compares the two and either proceeds or refuses with a
reason. The radio never parses a descriptor in its scan path; it parses one once at mount.

## 4. Reading

```c
uint32_t record_offset(const cairn_header *h, uint32_t i) {
    return h->record_area_off + (i << h->log2_stride);   /* one shift, no division */
}
```

Order of checks, and the order matters: **envelope CRC, then geometry, then data.** A corrupt
`log2_stride` would otherwise become an out-of-bounds read, so the header CRC is verified first
and no field is believed before it passes.

| error | meaning |
|---|---|
| `SHORT` | buffer smaller than the declared table |
| `IDENT` | unknown FourCC |
| `VERSION` | `min_reader` newer than this reader |
| `GEOM` | `log2_stride` outside 4..8 |
| `ALIGN` | `record_area_off` not a multiple of the stride — **refused** |
| `COUNT` | `record_count > max_records` — never clamped |
| `CRC` | header CRC mismatch |
| `RANGE` | index beyond capacity |
| `ABSENT` | index within capacity but past `record_count` |
| `RECCRC` | per-record CRC mismatch |
| `UNSEALED` | record CRC is `0x0000`/`0xFFFF` — blank, **not corrupt** |

`UNSEALED` exists because erased flash reads `0xFF` everywhere. Reporting a freshly formatted
radio as four thousand damaged records is a support catastrophe.

Verification is **on demand**, not automatic. `cairn_read_record` is a `memcpy` and nothing
else. A 62-byte CRC-16 is roughly 500 cycles in software: irrelevant when programming one
channel, fatal inside a thousand-channel scan loop.

## 5. Records

The four hot layouts, each generated from a descriptor at build time and each with zero unused
bytes. The offsets shown are what the shipped descriptor declares; the authority is
`impl/cairn/tfld.py`, and the suite asserts coverage of every byte.

### 5.1 Channel — 64 bytes, 25 fields

```
 0   4  rx_hz            u32   REQUIRED, Hz
 4   4  tx_hz            u32   REQUIRED, Hz
 8   2  tone_tx          u16   CTCSS in tenths of Hz, or DCS
10   2  tone_rx          u16
12   1  preset           u8    REQUIRED, index into the preset table (§7.2)
13   1  power            u8    permille of the chain's maximum
14   1  profile          u8    index into the board's RF profile table
15   1  bw               u8    bandwidth index within the preset
16   2  zone_slot        u16   0xFFFF = unzoned
18   2  contact_slot     u16   0xFFFF = none
20   2  flags            u16   enum: rx_invert tx_inhibit skip_scan talkaround
                               lone_worker encrypted compressed emergency
22   2  ext_ref          u16   into the sidecar table (§3.1), 0xFFFF = none
24   1  name_len          u8   DERIVED from name
25   1  name_enc         u8    enum: ascii utf-8 shift_jis binary
26   1  symbol        u8    index into the symbol set
27  24  name             chars codepoint-safe, NUL-padded
51   1  theme_color      u8    slot index, 0 = theme default
52   2  label_ref        u16   string-table id, 0 = none
54   2  scan_list        u16   scan membership, 0xFFFF = none
56   1  priority          u8   0 = not in any scan path
57   1  squelch           u8   permille
58   1  tx_dev             u8   which RF chain transmits (multi-chain boards)
59   1  rx_dev             u8   which RF chain receives
60   2  route              u16  antenna / combiner selector
62   2  crc16              u16  CRC-16/CCITT over bytes 0..61
```

Note what is **not** here: no modulation constants, no deviation, no registers, no protocol.
`preset` names the modulation (§7), `profile` names the electrical operating point
([BOARD.md](BOARD.md) §6.1). The record is 64 bytes and stays 64 bytes when a new digital mode
appears. `symbol` and `theme_color` are indices, never bitmaps: a mono radio and a colour
radio carry the same channel records and render them differently.

### 5.2 Contact — 32 bytes, 13 fields

```
 0   1  identity_type   enum  callsign numeric alias node gateway service
 1   1  identity_len    significant bytes of the identity, 0 = none stored
 2   3  id24            the low 24 bits — DMR, P25 Phase 1, NXDN, dPMR, Tetra
 5   6  id_hi           the rest, so an M17 or a node id is not truncated
11  12  alias           chars, the name a human reads. Never required.
23   1  kind            enum  individual group all broadcast gateway service
24   1  flags
25   1  symbol          u8
26   1  priority        u8
27   1  theme_color     u8
28   2  group_ref       u16   parent talkgroup, 0xFFFF = none
30   2  crc16           u16
```

**No field is required, and there is no callsign field.** A required callsign or a single 24-bit
address would assert something false about real users: a PMR446 operator has no callsign, a
business DMR radio has none in the amateur sense, and an M17 identity is a **48-bit** hash that a
24-bit field silently truncates — losing the top two bytes and making two different users one
contact. The record stores what kind of identity it holds, how long it is, the identity as bytes,
and separately the alias to draw on the screen.

`id24` and `id_hi` cover the same value without overlapping: the low three bytes are at a fixed
offset so the common reader does one 3-byte load and no shifting, and a wider identity continues
from offset 5. A contact with `identity_len = 0` and an alias is legal — it is the normal case on
FM, where somebody gave you a name over the air and no identity at all.

Deduplication is by `(identity_type, identity_len, id24, id_hi)` and **never by alias**: two
contacts may both be "Mum", and two people may share an alias without being the same person. The
full rules, including what happens when one person has both a callsign and a digital address, are
in [IDENTITY.md](README.md).

### 5.3 Zone — 32 bytes, 12 fields

```
 0  16  name              chars REQUIRED
16   2  members_ref       u16   into the membership table
18   2  member_count      u16
20   1  flags             enum  scan lock hide_from_list auto_scan
21   1  icon              u8
22   1  theme_color       u8
23   1  priority          u8
24   1  scan_dwell        u8    permille of the radio default
25   1  squelch           u8    permille
26   2  parent_zone       u16   0xFFFF = top level
28   2  contact_ref       u16   default TX contact
30   2  crc16             u16
```

Zones are **contiguous ranges plus an explicit membership table**, not an implicit one.
Membership is the one thing a zone actually is, so it is stored as itself rather than inferred.
Zones overlap constantly — one repeater appears in "Liguria", "Rete ARI" and "Emergency" — so a
contiguous slot range cannot express them, and nesting a child zone under a parent forces the
user to restructure their data to fit the format. A membership table is two bytes per
channel-in-a-zone, sorted, and the zone record stays 32 bytes.

### 5.4 The rest

| table | stride | holds |
|---|---|---|
| `BND1` bandplan | 32 | ranges, step, max bandwidth, RX/TX, regulatory name |
| `FMR1` memories | 16 | a scan-optimised projection: `rx_hz`, `zone_slot`, `contact_slot`, `flags`, `symbol`, `crc16` |
| `HIT1` hits | 32 | ring-buffer entries — timestamp, frequency, duration, RSSI |
| `VFO1` vfo | 160 | full VFO state including a channel image and per-VFO settings, plus a `sdr` record for anything a firmware adds |
| `SDR1` sidecar | 16 | per-channel rare settings (§3.1) |
| `MEM1` membership | 2 | sorted `u16` channel slots belonging to a zone |

`FMR1` is the table that makes listing fast *without* the index: 16-byte records are 256 per
4 KB sector, and a scanner sweep reads 16 bytes per channel instead of 64. It is derived, it is
regenerated by the host, and it is worth its flash because scanning is a read-mostly workload.

## 6. Listing, fast — the index, which cannot go stale

An index of `(key: u32, record: u32)` pairs is the obvious design and it is wrong, because it
**stores a copy of each key**. Change a channel's frequency and every copy of that key is now
wrong, and the only way to notice is to re-verify a CRC over 3.8 MB. A stale index does not fail
loudly — it returns the wrong channel for a frequency, which on a radio means transmitting where
you did not intend to.

Three candidate designs, and why the third wins:

| | design | verdict |
|---|---|---|
| A | key copy + table CRC | simple, fast, **silently wrong after an edit** |
| B | key copy + per-edit fixup | correct, but every edit costs a sorted insert, and a sorted insert on flash rewrites the tail |
| C | **no keys at all**: sort the records, store only a permutation | removes the failure mode instead of detecting it |

The index is now an array of record numbers in key order: `idx[i]` is the record whose key is
the i-th smallest. **No key is stored, so no key can be stale.** 4 bytes per entry instead of 8.

| | value |
|---|---|
| 60,000 channels | 240,016 B index (4 B/entry — was 480 KB at 8 B/entry) |
| build cost | once, on the host. **zero** on the radio |
| lookup | **16 probes**, each one record read = 1,088 B touched |
| linear scan, for comparison | 60,000 probes, 3,840,000 B |
| RAM to use it | **16 bytes** — a cursor and a midpoint |

The cost is honest: a probe reads a 64-byte record instead of 8 bytes from the index, so a
lookup touches 1 KB instead of 128 B. It is still 3,500× cheaper than a scan, and it buys the
removal of a silent-wrong-answer failure mode, which is the right trade for a radio.

**Keys are not unique, and the API says so.** Two channels on the same repeater with different
tones is the normal case: in a 60,000-channel test table, 60,000 channels share 19,947 distinct
frequencies and the busiest frequency appears 16 times. A `lookup()` that returns "a" record
answers a question the radio never asks. `run(order, key, key_getter)` returns every record
sharing the key — they are contiguous in the permutation, because ties break on record number —
and the k record reads are the ones the UI needs anyway to display them.

**An edit invalidates ORDER, not keys**, and that is detected in one integer compare. The index
carries the table's `generation`; a membership change bumps the generation; a radio whose index
generation does not match falls back to a linear scan until the next package build. No CRC over
3.8 MB, no silent wrong answer, and degradation is stated rather than discovered.

**Why not a B-tree, a hash table or a database.** This data is written once and read thousands
of times. Against the embedded-storage literature (Antelope, MicroHash, PBFilter, BFTL): a
B-tree on raw NOR costs an erase per insert and needs a node cache; sequential writes plus a
permutation cost one append and give `O(log n)` reads. Insertions are a human typing a
frequency; reads are a scanner sweeping.

## 7. Modulation — agnostic without being useless

The constraint: the format must never learn what DMR, P25, NXDN or M17 mean, yet a human must
be able to name a modulation and a radio must be able to interpret it.

### 7.1 The ITU emission designator

ITU Radio Regulations Appendix 1, in every type approval on earth since the 1950s.
`16K0F3E` = 16.0 kHz, frequency modulation, single analogue channel, telephony. `2K70J3E` =
2.70 kHz SSB voice. **No radio codeplug format uses it**, which makes it free real estate and
the only genuinely vendor-neutral, jurisdiction-neutral vocabulary available.

The field is four characters: three digits with the unit letter **in the decimal-point
position** — `16K0` = 16.0 kHz, `8K50` = 8.50 kHz, `500H` = 500 Hz, `1M50` = 1.50 MHz.

Packed into exactly **4 bytes**, losslessly:

```
 bits  0..9   mantissa 100..999
 bits 10..11  unit: 0 Hz, 1 kHz, 2 MHz, 3 GHz
 bits 12..13  decimal places 0..2
 bits 14..18  modulation of the main carrier (18 codes)
 bits 19..21  nature of the modulating signal
 bits 22..24  type of information
 bits 25..28  details of signal
 bits 29..31  multiplexing (6 codes)
```

Two things went wrong here and both were caught by a round-trip test rather than by review:

- **The decimal place cannot be derived from the mantissa.** `160` with zero decimals is
  160 kHz; with one decimal it is 16.0 kHz. The first version tried to infer it and silently
  multiplied every bandwidth by ten. It needs two bits and it gets them.
- **A fixed-unit bandwidth field caps at 655 kHz** — it cannot express a 1.5 MHz DAB channel.
  Storing the ITU mantissa and unit instead has no ceiling worth naming.

Result: **20/20 real designators round-trip byte-exactly.** A 50,000-value fuzz shows a worst
case of 50 Hz, which is the ITU grid's own resolution, not a packing artefact. Where the grid
rounds, the precise value lives in the preset parameters, so nothing is lost: the designator is
the interoperable label, the parameter is the truth.

### 7.2 The preset table

32 bytes per row, referenced by one byte from a channel.

```
 0  1  id
 1  1  kind        0 analogue, 1 packet, 2 opaque
 2  4  emission    packed ITU designator
 6  4  deviation_hz | tone_hz10 << 16
10  4  dcs_code
14  4  shift_hz    signed
18  4  occupied_hz
22  2  preamble_ms
24  1  agc
25  1  fec << 4 | interleave
26  2  baud
28  2  slot_ms       timeslot / frame duration, 0 = continuous
30  2  crc16
```

Nineteen presets ship: 16K0 / 11K2 / 6K0 / 8K0 FM, PM, AM, SSB in three widths, CW, and the
generic packet set — AFSK 1200, FSK 9600, GFSK 4800, 4FSK 4800, AFSK 2400 with subcarrier,
POCSAG 512 and 1200. **608 bytes total, shared by every channel in the radio.**

### 7.3 The opaque slot

`preset >= 0x80` means "a firmware's private mode". The codeplug stores the number and at most
an `ext_ref`. It never branches on it, never validates it, and never needs updating when a new
digital mode appears.

`resolve(preset, known)` is the only function that decides, returning `generic` for what it
understands and `opaque` for everything else. That single function is where the agnostic
promise is enforced rather than merely claimed.

A firmware therefore describes its own DMR implementation as
`opaque(0x81, "7K60F1D", ...)` — a real designator for its occupied bandwidth plus whatever
private parameters it likes — and no other project has to agree with it.

## 8. Symbols, themes, strings

### 8.1 Symbols — one file, mono and colour

`.icn`, magic `ICN1`. Slot-mapped RLE, not colour-mapped:

```
 0   4  magic "ICN1"
 4   1  version
 5   1  flags      FILLED | OUTLINE_ONLY | MIRRORABLE
 6   2  symbol_id  APRS-compatible 16-bit symbol, 0 = none
 8   1  size_code  0=8, 1=16, 2=24, 3=32, 4=64
 9   1  slots      1..16
10   2  data_len
12   2  row_stride     bytes per row, so a renderer can seek without decoding
14   2  crc16
16   N  runs of (slot:4, count:4); count 0xF = varint follows
```

**Slots are roles, not colours.** Slot 0 is always the foreground, slot 1 the background, 2–15
accents.

A mono renderer that understands **only slot 0** produces a correct picture. It is flat, and
it is right. A colour renderer applies a 32-byte theme and the same bytes become amber-on-blue
on one radio and full colour on another. Neither needs a per-device asset, because there is no
per-device asset.

Measured: 16×16 is 45–68 bytes, a 32×32 detail symbol about 120 bytes, a theme 32 bytes. A
2,000-symbol set — every APRS symbol, marine, weather and UI state — is about 60 KiB mono
and 180 KiB colour. That is the honest size of "infinite", and it fits on any radio with a
flash chip.

`symbol_id` carries the APRS symbol pair (`table << 8 | code`), so an APRS client can map our
symbols to its own table and back, and a radio without APRS ignores it. Where APRS runs out
— its one-character overlay limit, its two tables — the slot mechanism takes over. APRS's
naming without APRS's 94-symbol ceiling.

### 8.2 Themes

`.thm`, id `THM1`, 64 bytes: 16 colours at 4 bits per channel, plus a name. A mono display
ignores it entirely.

### 8.3 Strings

`.str`, id `STR1`, a CAIRN table with stride 32: `id: u16`, `lang: u16` (BCP-47 index),
`flags`, `len`, `utf-8`. Channels reference a `label_ref`, so one codeplug works in six
languages from six string tables, and a radio with one language ships one table.

## 9. Commit — how an edit cannot lose a table

The failure being designed against: a table header carries `record_count`. Adding a 60,001st
channel means writing a new header. A header write is a sector erase plus a 64-byte program, so
a power failure in between leaves the table with **no header at all** — one channel added, and
the user's whole codeplug is gone. This is not hypothetical; it is one of the most common ways
a radio loses its programming.

Prior art, and what each gets right:

- **littlefs** (BSD-3-Clause, Arm): any metadata that must update atomically lives on a **pair**
  of blocks tagged with a revision count and a CRC, and updates alternate between the pair so
  one copy is always the state *before* the update. Two details worth copying and easy to miss:
  revision counts must be compared with **sequence arithmetic** so the counter wraps correctly,
  and a **torn** entry must be detected, not assumed away.
- **kern** (the firmware this set targets) double-buffers its boot record with an A/B flip and
  a CRC-32 — the same idea — but stores it in `.uninit` SRAM. That survives a warm reset and
  **not a power cycle**, so a firmware that crashes on boot can be recovered by power-cycling it
  once per attempt, indefinitely. A crash-loop counter that a power cycle resets is not a
  crash-loop counter. CAIRN keeps its counters in flash for that reason.
- **FAT**: a single allocation table at a fixed offset, rewritten on every block allocation. With
  ~100 k erase cycles per block, that one block dies first and takes the filesystem with it. This
  is the anti-pattern the design exists to avoid.

So:

**Record edits touch no metadata at all.** Writing channel 7 writes bytes of channel 7 and its
CRC16. Nothing else changes. Zero erases, atomic by construction: a 64-byte program either lands
or it does not, and the record's own CRC says which.

**Structural changes are appended, not written.** `record_count` and `generation` go into a
16-byte journal entry appended to one sector of a two-sector pair. 512 entries fit in a 4 KB
sector, so the erase cost is amortised over 512 membership changes.

```
 0  4  seq          sequence number, compared with sequence arithmetic
 4  4  generation   matches the CAIRN header's `generation`
 8  4  count        record_count
12  2  crc16        CRC-16/CCITT over bytes 0..11
14  2  commit       0x5EA1, written last in the same program
```

Recovery scans the active sector and keeps the newest entry that is complete **and** whose CRC
matches. A torn entry fails one of those tests, is skipped, and the previous entry is still
there — so the state before the failed write is what you get. That is the whole algorithm and it
is `O(sector)`. When the sector fills, the state is written as entry 0 of the inactive sector
and the active pointer flips.

**Measured**, by `impl/cairn/journal.py`, against a flash model that enforces the two rules that
matter — programming can only clear bits, erase sets a whole sector to `0xFF`:

| check | result |
|---|---|
| first commit on a blank chip | 0 erases |
| 600 membership changes | **2 sector erases** (a header rewrite would be 600) |
| power loss at each of 17 byte-cuts of a commit | 17/17 recover to exactly the old or exactly the new state |
| power loss part-way through the backup sector's erase | 17/17 recover the previous state |
| sequence wrap, `seq_after(0, 0xFFFFFFFF)` | true — a plain `>` would be wrong |
| 513 commits forcing compaction, then remount | last state recovered exactly |

**What this deliberately does not do.** It does not make a multi-record edit atomic. Copying a
channel into 40 zones is 41 independent record writes; making that atomic needs a transaction id
and a roll-forward pass, and the RAM for that exceeds what an M0+ has to spare. Instead a single
record is atomic and a multi-record edit is **idempotent** — replay it and you get the same
result. That is a weaker guarantee than a database, and it is stated rather than implied.

## 10. The codeplug package — `.cpg`

A directory or a file. The file form:

```
 0   4  magic "CPG1"
 4   2  version
 6   2  table_count
 8   N  directory: (ident:4, offset:u32, length:u32, table_crc32:u32) = 16 B each
        + one GEN1 entry
      tables, 64-byte aligned
      assets (symbols, themes, strings), 64-byte aligned
```

No compression, no container cleverness. The point of `.cpg` is to put a codeplug in an email
attachment, not to invent a format. A radio that receives one can stream it table by table and
needs no more RAM than reading a single table.

## 11. RAM budget, as numbers

| operation | RAM |
|---|---|
| validate a table | 64 B header + 2 B CRC state |
| hold the channel descriptor | 344 B, once at mount, never in the scan path |
| append a journal entry | 16 B, plus a 4-bit cursor |
| read one channel | 64 B |
| binary-search the index | 16 B |
| scan all channels | 64 B, reused |
| resolve a preset | 32 B |
| render a symbol | one row buffer (≤64 B) + 32 B theme |
| **full listing UI** | **< 400 B** |

Listing 60,000 memories on a UV-K5 fits in four hundred bytes of RAM and sixteen flash probes.

## 12. Measured

`arm-none-eabi-gcc 14.2.1 -mcpu=cortex-m0plus -mthumb -Os`, checked by
`./impl/run_tests.sh` on every run.

| claim | measured |
|---|---|
| builds for Cortex-M0+ with `-Wall -Wextra -Werror` | yes |
| division or `__aeabi_*div` in the object | **none** |
| external symbols beyond `memcpy` | **none** |
| code size | **1,000 B** for header parse + record read/verify (was 708 B before the header gained four envelope fields and three new refusals) |
| single-bit flips in the 64-byte header | all 64 checked: any flip is refused, because the envelope CRC covers the whole span a field is read from |
| `TblHeader` C struct | exactly 64 B under `#pragma pack(1)`, asserted by `_Static_assert` |
| C89-clean | yes |
| every record stride- and burst-aligned | verified for all records |
| 60,000-channel lookup | 16 probes, 1,088 B (was 128 B when the index held key copies) |
| 60,000-channel index | 240,016 B, 4 B/entry, no key copies |
| channel descriptor | 25 fields, 344 B, stored once per table |
| every byte of the 64-byte channel covered | asserted; zero holes, zero slack |
| cold settings, all defaults | **2 B**; call sign + timezone + APRS = 16 B; all max = 46 B |
| journal: 600 membership changes | 2 sector erases |
| journal: power loss at 17 byte-cuts + 17 partial erases | 34/34 recover old-or-new |
| ITU designators exact through 4 bytes | 20/20 |

## 13. Not done

No C writer (read and verify only) — the descriptor, the TLV layer and the journal exist in
Python and must be ported to C before a firmware can use them. No on-device index writer. No
sidecar resolution in the C reader yet. Field codecs exist for Channel, Sidecar, Contact, Zone,
Preset, Symbol and Commit; the rest have strides but no codecs. The membership table (§5.3)
has a layout and no codec. Nothing tested on hardware.
