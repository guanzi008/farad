# LANG — text a person reads, and the four things that make it translate

**Status:** current, replacing the previous `STR1` spec entirely (see §9: no v2, no compat
reader). Implementation in [`impl/lang2/`](impl/lang2/), measured against **four real
string corpora out of four shipping firmwares**, kept in
[`research/firmware-corpus/`](impl/lang2/corpus/). Group 46.

**One sentence:** a localization format has four jobs — let a program find a string without
a hand-maintained number, let a translator work on whole sentences, let a language file cost
less than the English it replaces, and let the firmware find its own strings without a hash
collision deciding what a menu says. Every firmware in scope does two of the four.

**What the four corpora actually do**, measured by `impl/lang2/corpus.py` and not summarised
from memory:

| firmware | how a string is found | the index, per string | what it cannot do |
|---|---|---|---|
| **RadioFoundry** | gettext: a `TR(KEY, "English")` mark, one `.po` per language, `msgctxt` = key | 0 B in the binary when the key is compiled out; a linked key costs a pointer | keys are assigned per string by the developer and must be renamed by tooling when the English changes meaning |
| **OpenRTX** | a 92-field `stringsTable_t` of `const char*`, one initialiser per language | 4 B of pointer per string, **92 per platform** | adding a string changes the struct, so every language file breaks and every firmware release must be recompiled with all of them |
| **kern** | `fnv1a_32(english)` into a sorted 8-byte index | 8 B | **two incompatible layouts behind one magic** (§2), and 84.8 % of stored texts are fragments |
| **uv-k5-firmware-custom** | strings compiled into the firmware, one language | 0 B, and no second language | a translation is a firmware build |

**The thing this spec takes from kern, and it is worth saying plainly: kern got the central
idea right and this set had it wrong.** A string's identity is the hash of its **English
text**, not a number somebody maintains. The previous version of this document replaced that
with a hand-assigned 16-bit id table — 21.1 B per string, a table to curate, and a format
that gets *worse* every time the UI grows. §3 is the corrected design and it is kern's idea,
generalised.

---

## 1. The four requirements, and the one that decides the format

Localization gets argued about in terms of encodings and glyph coverage. The requirement that
decides the *format* is none of those, and it is the one every firmware above fails at least
once:

**A translator must receive a whole sentence and a note saying what it is for, and must be
able to return it in any word order.** Not a fragment — kern's packer splits `Nächste` into
`N`+`ächste` and stores the pieces in two records, so a language that puts the adjective
after the noun cannot be represented at all. Not a numbered slot with no context — a
`stringsTable_t` field named `Fred` (OpenRTX has one, and it is a person's name in a list of
voices) tells a translator nothing about grammar or length.

The other three requirements follow from being usable:

1. **Lookup is one hash and one comparison**, with no table in RAM and no parse.
2. **A language file is smaller than the English it carries**, because the reason a firmware
   does not ship 24 languages is size, and a format that makes each one bigger does not
   solve that.
3. **The fallback chain never shows a number**, because a hex id on a screen tells a user
   nothing and tells a translator less.

## 2. What is wrong with the two designs that exist, in bytes

### 2.1 kern ships two layouts behind one magic, and neither is the documented one

`src/gfx/src/assets/media.rs` documents `LNG1` as a 16-byte header, an **8-byte index sorted
by `key_hash`**, and a packed UTF-8 pool. That is a good design and it is not what most of the
shipped packs are:

| pack | size | entries | version | flags | documented layout applies? |
|---|---|---|---|---|---|
| `de.el.es.fr.it.nl.pl.pt.ru.uk` (11 packs) | 1,264–1,877 B | 87–125 | `0x0101` | `0x07` (BPE on) | **no** — the index is not the layout |
| `zh.lng` | 1,051 B | 67 | `0x0100` | `0x03` (BPE off) | **yes** |

Eleven of twelve packs are a byte-pair-encoded stream whose 8-byte windows read as
`65 72 65 6e 63 68 73 74` (`erenchst`), and one is an index that sorts correctly and decodes
to whole words — `按键`, `提示音`, `关`. Two layouts, one magic, discriminated only by a
version and a flag bit that the reader must already know to look at.

**This is not a criticism of the idea; it is the defect the whole set exists to remove.** A
magic that does not identify a layout is a magic that identifies a family. §5 replaces it with
a header that states its own geometry.

### 2.2 The fragmentation is measurable

Of **1,168 stored texts** across the eleven BPE packs, **991 are fragments** by a test that
does not need to know the layout: a whole label starts with a capital letter or a digit, and
a fragment usually does not (`erenchst`, `lon`, `utInz`). That is **84.8 %**. A translator
handed that corpus cannot reorder a single phrase.

### 2.3 A 16-bit id costs more than the text it indexes

The previous version of this document (`STR1`) stored a hand-assigned `u16` per string,
plus flags and a length, in a fixed 255-byte-max stride. Over RadioFoundry's **1,157 real
strings**:

| design | bytes per string | what it needs maintained |
|---|---|---|
| `STR1`: `u16` id + flags + len | **21.1** | a table of 1,157 assigned numbers, appended to forever |
| `fnv1a_32(english)` in a sorted index | **6.0** | nothing — the English *is* the id |
| front-coded sorted English, 1-byte prefix | 12.3 | nothing, but English has to ship |
| kern's prefix+suffix scheme | 13.3 | nothing, but fragments (§2.2) |
| the English itself, no index | 16.1 | nothing |

**6.0 B against 21.1 B, and the cheaper one needs no maintenance.** That comparison is the
reason §3 exists.

## 3. The identity: the hash of the English, and the three rules that make it safe

```
key = fnv1a_32(utf8(english))
```

FNV-1a, 32-bit, the same function kern uses, and chosen for three properties that matter more
than its cryptographic weakness (this is an index, not a MAC): it is six instructions with no
table, it is identical on every architecture because it is defined over bytes, and it is
**stable across releases** — the string `Contrast` hashes the same today and in five years.

Three rules make a 32-bit index honest:

**R1 — the file is sorted by key, and the reader verifies it.** A sorted index is a binary
search (11 probes for 1,157 strings) and, more importantly, a **collision is detectable**:
two entries with the same key are adjacent after sorting, so a reader that checks adjacency
catches the whole class at load time rather than at the one lookup that goes wrong.

**R2 — a collision is a refusal, not a race, and the measurement had to be corrected first.**

| width | **distinct** texts hashing equal (EN / ES, 1,152 / 1,124) | verdict |
|---|---|---|
| 16-bit | **9 / 5** | unusable: a 16-bit index is a lottery at a thousand strings |
| 24-bit | **0 / 0** | arithmetic works today, and is not a guarantee |
| **32-bit** | **0 / 0** | what the format uses |

The first version of this table said 5 and 33 collisions, and both numbers were wrong in the
same way: it hashed every *entry* and counted repeats, so it was counting **duplicate English
texts** (`Searching` under two keys, `Registering` under three) as if they were collisions.
Hashing only distinct texts gives **zero collisions at 24 and 32 bits** and nine at 16. A
comparison that does not separate "the same text twice" from "two texts hashing equal" cannot
decide anything, so `corpus.collision_profile()` now reports them as two numbers.

**And the duplicates are a feature, not a defect.** RadioFoundry's 1,157 entries use **1,152
distinct English texts**, and the four that repeat are `Searching`, `Registering`, `Refused`,
`Incompatible system` — one English string under two or three keys. A format whose identity is
the text **merges** them, which is correct: a translator should not be asked to translate
`Refused` twice, and if the two screens ever need different wording the English will differ and
the keys will separate. Four strings in 1,152 is the entire cost of this decision.

Because the count is zero today and a hash is not a promise, the format does not rely on
probability: **a writer refuses to emit two entries with equal keys**, and a reader that finds
two refuses the lookup rather than returning the first. Same rule `BOOT.md` applies to a slot
table and `RUNTIME.md` to a profile.

**R3 — the key is over the English, and the English ships.** A language file for a *translated*
language contains the key's preimage nowhere, so an entry is `(key, translation)`. But the
**default** language file ships the English text, and it is the one that must also answer
"what is this string for". That is §4's note field, and it lives only there: a German file
does not pay for a comment that was written in English.

## 4. The file: a hash index for lookup and a text stream for the pool

**Two orders, because there are two jobs, and the first draft of this spec confused them.**
The index must be sorted **by key** for binary search and for duplicate detection. The pool
must be sorted **by text** for front-coding to be worth anything, because front-coding works on
strings that *look* alike and hash order is pseudorandom by construction. A file with one order
cannot serve both, so it has two — and the pool is addressed by offset, so its order is free.

Written the other way, front-coding saved **0.3 %** (75 B of 29,654) and the spec claimed
24 %. The claim was computed against *text*-sorted strings and the implementation sorted by
key. This document's own rule caught it — a number in a spec has to be produced by the program
that does the work — and group 46 now asserts the saving the implementation achieves.

### 4.1 The file

```
 0  --  the shared envelope, 14 + 1..4 bytes of length, exactly as CAIRN.md §2.2 defines it
         kind 0x14, version 3, F_CRC32 set, the locale as a T_LOCALE extension
 ?  4   u32  body crc32   over the format header, the index, the pool and the notes
 ?+4 7   --   the format's own header
```

and the format's own header is seven bytes:

```
 0  u16  entries       how many strings
 2  u16  note_count    records in the note table, 0 when there is none
 4  u16  pool_len      bytes of text pool
 6  u8   flags         bit0 notes | bit1 front-coded pool | bit2 utf8
```

**Seven bytes, every field used, no reserved byte, no stride — and no `kind`, no `version`, no
`crc32` and no `pool_off`.**

The first draft of this table had a 20-byte header that carried all four of those, and it was
wrong four times over:

- **`kind` and `version` belong to the envelope.** A format that states its identity twice is
  the defect §7 finds in `STR1`, `FNT1`, `AST1` and the rest, and the replacement committed it
  on the first line.
- **`crc32` belongs to the body**, not to a header that describes it: `F_CRC32` says the format
  seals its body, and the seal is the first four bytes *of that body*. What the envelope seals
  is the header, which is the 12 bytes that decide how to read everything else.
- **`pool_off` is not a fact, it is arithmetic.** The pool starts at `4 + 7 + entries × 8`, so a
  stored copy is a second answer that a reader cannot check and a writer can get wrong — which
  is exactly how kern's own twelve packs came to have two layouts (§9).
- **`lang` belongs to the envelope too**: `T_LOCALE` is a registered extension, so a language
  tag costs 6 bytes in one file and 0 in the other twenty-three.

**The format flags are the format's.** The envelope's flag byte says how to read the *envelope*
— endianness of the body, which seal, whether an extension follows, whether the body streams.
These say what is in the *strings*. One byte cannot hold both, and a set that tried would have
an envelope that knows what a string is.

**The index, sorted by key**, 8 B per entry:

| bytes | field | why |
|---|---|---|
| 0..4 | `key` | `fnv1a_32(english)`, the identity |
| 4..6 | `off` | offset into the pool |
| 6..7 | `len` | length in bytes, to 255 (§6) |
| 7..8 | `shared` | bytes shared with the **previous entry's text**, or 0 |

**The pool, sorted by text.** The writer sorts the strings, front-codes each against its
predecessor, lays the suffixes out in that order, and points the index at them. The reader
reconstructs by remembering the last text it emitted *in pool order* — one variable, no more
state than a streaming decompressor.

What that buys, on RadioFoundry's 1,152 real Spanish strings, **as the implementation
measures it end to end** — header, index and pool:

| table encoding | bytes per string | total |
|---|---|---|
| no front-coding | **25.7** | 29,654 B |
| front-coded, pool in text order | **20.4** | 23,512 B |
| **saving** | **20.7 %** | 6,142 B |

Front-coding alone is worth 24.0 % of the *pool* (16.2 → 12.3 B per string); what the file
sees is 20.7 %, because an 8-byte index entry per string does not compress. The gap between
those two numbers is the honest one and it is the reason the table above is measured on the
whole file rather than on its interesting half.

So the pool is **12.3 B per string against kern's 14.6** without a BPE dictionary, because
front-coding gets the same kind of win from ordering rather than from a 96-byte table the
reader has to ship. A `flags` bit is not even needed to say "sorted": a pool that is not
text-sorted front-codes badly and still decodes correctly, so the format says the pool is
front-coded and leaves the ordering to the writer's incentive.

## 5. What replaces the two layouts: geometry is stated, never inferred

`LNG1` needs a reader that knows its version *and* its flags before it can parse a byte. The
rule here is the family's rule and it applies to a language file like any other: **the header
states its own geometry, and the reader believes the header or refuses the file.**

- `pool_len` is in the header and `pool_off` is *computed* (`4 + 7 + entries × 8`), so the pool
  can be **mmapped** on a part with a memory map and **streamed** on one without — the reader
  never needs the file in RAM. The computed offset is the improvement: a stored one is a second
  answer a reader cannot check, and it is precisely how `kern`'s own packs acquired two layouts.
- `note_count` is present even when zero, so an absent note table is a length and not a flag,
  and the reader never has to infer how many records it will find. It replaced a `note_off` in
  the first draft, which was derivable — notes always sit at the end — while the *count* was
  not: the reader knew where the table started and had no way to learn how many records it
  held, so it guessed `entries` and ran off the end.
- `utf8_pool` is a flag because a part with a 1-byte glyph set (RadioFoundry's radio draws one
  byte a character, from `core/ui/font.h`) must be able to say so and have the writer supply
  a byte pool. That is a *pool* property and not a *string* property, which is why it is one
  bit and not a per-string flag.
- No `reserved`, no `_pad`, no stride: an entry is 8 B and a file with an entry that is not
  8 B is not this format.

## 6. Note, context and length: how a translator gets a sentence

Three fields exist for the person translating, and all three live in the **file a translator
edits**, not in the binary:

| the translator needs | where it is in the file | what it costs on the radio |
|---|---|---|
| the English text, whole | the default language file's own entries | nothing extra: it is a pool entry |
| what the string is for | the note table, present only when `has_notes` | **0 B** in every translated file |
| how much room there is | the default file's `len` for the same key | 0 B |

**The note table is the one that replaces a comment in a header.** It is a parallel sorted
table of `(entry_index, note)`, whose record count is `note_count`, and it exists
**only in the default file**,
because the note is for a translator and a translator reads the default file. That is why it
is a flag and an offset rather than a field per entry: 1,157 notes cost nothing in each of
the other 23 languages.

**A string longer than 255 bytes is a string that needs a different form.** A sentence over
255 B is a paragraph, and a paragraph on a 128×64 display is a scrolling view, not a label.
The format refuses it at write time and names the length, rather than truncating, because a
truncated translation is a bug that reaches a user as a missing sentence.

## 7. The family defect this spec found — and the one it committed while fixing it

Every format in this set — `STR1`, `FNT1`, `AST1`, `BRD1`, `KRX1`, `STOW` — carried **two
identifiers for one thing**: a 4-byte magic of its own (`STR1`) *and* a kind byte in the shared
envelope. Five bytes, and the two can disagree: nothing in the format said which one wins when a
file had magic `STR1` and kind `0x12`.

`LANG` removed its magic and used the kind. **And then the rewrite did the same thing one level
up**: it gave the table a 20-byte header of its own — kind, version, flags, CRC-32 — beside the
set's 24-byte envelope, which already had all four. Two envelopes, two registries, two answers
to "what is this". That is the identical defect, committed by the fix, and it survived until a
later pass went looking for it with a test.

What replaced both is one header, `kx.envelope`, 14 bytes, described in `CAIRN.md` §2.2. Its
`kind` is the identity; its length field is sized to the file; its payload offset is computed
rather than stored; its CRC-16 seals the envelope *and* the format's own header across the
length between them. This format's contribution to a file is then seven bytes (§4.1) and nothing
else, and group 47 fails the build if any implemented format grows a FourCC constant back.

**The rule that comes out of it, and it is the one to carry into the other twenty-three specs:**
a container that states its identity twice has no identity. The envelope is the magic.

## 8. The chain, and what a missing string shows

`lookup(key)` in order, and the order is the specification:

1. **this language's table**, binary search, one hash, one comparison;
2. **the default language's table** — the English, which every build ships;
3. **the built-in fallback set** — the strings a radio must have to boot at all (power,
   error, battery), compiled in, because a radio with no language file must still say
   something true;
4. **the key in decimal, in brackets**, e.g. `[3821167]`.

Step 4 looks like step 3 of the design it replaced — and the difference is that the old one
printed a *dense id* which a maintainer could look up in an ordered table, so absence was
invisible. A hash has no order, so a bracketed hash on a screen is an unambiguous report that
a string is missing, and it is identical on every radio in the field, which is what makes it
reportable.

## 9. What happens to `STR1`, `LNG1` and this document's own v2

**`LNG1` is the format this spec is derived from and it is not a format this set defines.**
`kern` keeps its packs; this spec neither reads them nor ships a compatibility reader. Farad
will be refactored to emit this format, and until it is, there is no bridge, because a bridge
is a second implementation of the thing being replaced. `kern`'s twelve packs are still read by
`impl/cairn/faradcompat.py`, and that file exists to *audit* them, not to accept them: what it
produces is a report, never a language table.

The previous `STR1` (a `u16` id per string, fixed stride) is **deleted**, not deprecated — the module is
gone from `impl/` and group 17 asserts that it stays gone, because a deleted format that a
reader can still find is not deleted. It
was defined in this set, it was measured as 21.1 B per string against 6.0 for the design in
§3, and a spec that keeps a worse predecessor alive for compatibility has decided that its own
history is more important than the format.

**What `kern`'s `LNG1` taught this document, recorded because it is the honest ledger:**

- the identity is the hash of the English — kern's idea, and this set's previous version was
  a regression against it;
- `fnv1a_32` and no table, for the same reason;
- a compact short-name hash (`fnv1a_32_short`) is *not* worth keeping. It is a second identity
  for the same string, computed as `(fnv1a_32(text) ^ 0x1F) * prime`, which is a *bijection* of
  the first: it cannot resolve a collision the first one has, because it is derived from it
  deterministically. kern calls it a "natural compact/short variant" of a key and what it
  actually is, is a second lookup for a different string (`Start` vs `Start…`). A sorted index
  over one hash does that job without a second function.

## 10. The measurements, and where each one lives

| claim | figure | produced by |
|---|---|---|
| RadioFoundry corpus | 1,157 strings, 16.1 B mean, 286 with a non-ASCII character | `corpus.radiofoundry()` |
| OpenRTX corpus | 91 fields in `stringsTable_t`, 8.7 B mean | `corpus.openrtx()` |
| kern corpus | 12 packs, 18,981 B, 1,168 stored texts | `corpus.kern_packs()` |
| kern fragmentation | 991 of 1,168 texts fragmentary (84.8 %) | `corpus.fragments()` |
| kern layouts | 11 packs at `0x0101`/flags `0x07`, 1 at `0x0100`/`0x03` | `corpus.kern_layouts()` |
| front-coded table | 20.4 B/string vs 25.7 raw, **20.7 %** saved on the whole file | `table.py`, group 45 |
| front-coded pool alone | 12.3 B/string vs 16.2 raw, 24.0 % saved | `corpus.design_cost()` |
| kern's pool, BPE | 14.6 B/string over 1,300 entries | `corpus.kern_layouts()` |
| hash collisions | **0** at 24 and 32 bits, **9** at 16 (English); 0 / 0 / 5 (Spanish) | `corpus.collision_profile()` |
| duplicate English texts | 4 texts under 13 of RadioFoundry's 1,157 keys | `corpus.duplicate_texts()` |
| this format, over the corpus | printed by group 45 | `lang2/table.py` |
