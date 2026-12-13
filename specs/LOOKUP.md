# LOOKUP — 300,000 callsigns on a radio with 128 KB of flash, and what to do instead

**Status:** current. Implementation in [`impl/cairn/lookup.py`](impl/cairn/lookup.py), checked by
`./impl/run_tests.sh` group 25.

**One sentence:** a DMR radio receives a numeric id and must show a callsign, the world's id database
is **316,195 records**, and no codeplug — not a zone, not a scan list, not a contact table — can hold
that; so this is a separate artifact with its own file, its own builder and a **budget policy** that
decides which records fit.

---

## 1. The numbers, because they decide the design

| source | what it says |
|---|---|
| RadioID.net full `user.csv`, 2026-11-05 | **316,195 users**, 8.54 MB as plain text records |
| RadioFoundry, measured on a DM-32UV | 1.46 MB for US-only 133,234 records; **309 s to write** 1.46 MB over the programming cable |
| AnyTone AT-D878UV v1 / v2 | 200,000 / 500,000 record limits, by memory size, not by format |
| Baofeng DM-1701 | 120,000 records, "may take up to 5 minutes" |
| GD-77, 1 MB flash, 64 KB EEPROM | **~15,000 callsigns** fits before the codeplug has to give up room |
| `qdmr encode-db --id` | keeps "the call-signs closest to the specified ID" when the list does not fit |

**Every one of those is a budget problem, and every vendor solves it by dropping records.** That is
the honest starting point: this format's job is not to make 316,195 records fit. It is to make the
**choice of which ones to keep** deterministic, stated, and reversible, and to make each record as
small as it can honestly be.

## 2. What a record has to answer

A received DMR id is ≤ 24 bits (`0x000000..0xFFFFFF`; the worldwide allocation is under 4 million
and growing). A radio on a 128×64 screen has room for **one line**. So a record is:

```
id      24 bits, required — the thing being looked up
text    up to 48 characters — the thing being shown
```

and nothing else. Not a first name, not a last name, not a city, not a country: those are *parts of*
`text`, composed by the builder, because a radio that shows one line cannot use the parts separately
and a format that stores them separately pays for structure nobody reads.

## 3. `.idx` — a sorted id array and a packed text pool

```
 0   4  ident "IDX1"
 4   2  version
 6   1  text_bytes     width of one pool record, 1..48 (§3.1)
 7   1  flags          bit0 = ids are delta-coded, bit1 = text is Huffman-coded
 8   4  count          records present
12   4  coverage_lo    the lowest id in the set
16   4  coverage_hi    the highest id in the set
20   4  pool_bytes     count * text_bytes
24   4  crc32          over everything after the header
28   4  buckets        0, or 256 for a two-level search
32   .. id array: count × 3 bytes (a 24-bit id, little-endian), strictly ascending
     .. text pool: count × text_bytes, record i at pool_off + i * text_bytes
     .. bucket table, if any, sits *before* the id array: 256 × 8 bytes
```

**There is no offset array, and that is the clever part.** Because the pool is fixed-width, record
*i*'s text is at a computed address, so the file is three bytes of id plus `text_bytes` of text and
nothing else. An offset array was in the first version of this format and it **cannot work**: a
16-bit slot index overflows somewhere around 50,000 records, and a 24-bit one costs as much as the
six-character text it indexes. The measurement that killed it is in the implementation's comments so
nobody reinvents it.

### 3.1 Measured against 316,195 records

From `impl/cairn/lookup.py`, all round-trip byte-exact and 300 random lookups per row returning the
stored text with zero mismatches:

| text width | bytes/record | 316,195 records | records in 48 KB (the flash that is not firmware) | in 1 MB |
|---|---|---|---|---|
| 48 (full name + city) | 51.0 | 16.1 MB | 983 | 20,548 |
| 16 (name + suffix) | 19.0 | 6.01 MB | 2,584 | 53,979 |
| 12 (typical callsign + name) | 15.0 | 4.74 MB | **3,276** | 69,905 |
| **8 (callsign only)** | **11.0** | **3.48 MB** | **4,468** | **95,325** |
| 6 (a 6-character callsign) | 9.0 | 2.85 MB | 5,461 | 116,508 |

**11 bytes per record is the number to compare with.** RadioFoundry measured their compact format at
**11.4 B/record** for call+name, and a plain-text database at 27 B/record. This format at 11.0 is a
2.5× saving over text with no dictionary and no arithmetic coder — it is only doing one thing, and
that thing is "do not store the same field structure 316,195 times".

The same 1 MB of flash that the GD-77 spends on **15,000** callsigns (≈ 70 bytes each) holds
**95,325** here. That gap is not a clever algorithm; it is the fixed-width struct.

`buckets = 256` costs 2,048 bytes and takes a 19-probe search down to 8 — worth it above ~50,000
records, not worth it for a regional subset.

## 4. Two levels, because a linear binary search over flash is not free

On a PY32F071 at 48 MHz a flash read is a few bus cycles plus SPI latency, and every SPI read pays a
command byte before the data. A flat array costs `log2(316195) ≈ 19` round trips for one lookup, on a
radio that has to draw a screen while it waits.

`buckets = 256` is the fix: one 8-byte `(first record: u32, count: u32)` entry per top-8-bit prefix,
read once, then `log2(count/256) ≈ 8` probes inside the block. The count is 32 bits because a single
prefix block is six figures — the 16-bit version overflowed during measurement, which is exactly the
kind of limit that only appears at real size.

`buckets = 0` keeps a flat array, which is what a 4,000-record subset wants: 12 probes and no table.
The field is a property of the *file*, not a version, so a builder sets it when it pays.

## 5. The budget policy — the part that is actually the specification

**Records are ranked, then cut, then the cut is recorded in the file.** Three rankings, all of them
stated and all of them implemented:

1. **By distance from a home location**: every record carries a position; sort by great-circle
   distance; keep the nearest N. This is the only ranking that gives an operator their neighbours
   first, and the one qDMR's `encode-db` uses. Measured: ranking 316,195 records takes **1.0 s** in
   Python, so it is an offline builder cost, not a device cost. Records with no position are dropped
   from this ranking rather than sorted last — silently biasing the set toward whoever uploaded a
   location is worse than dropping them, and the header's coverage fields say what survived.
2. **By id prefix** (`qdmr`'s `--id` and RadioFoundry's `--id-prefix`): keep ids whose top bits match
   a list, which is "my country, plus the countries I work". Deterministic and cheap.
3. **By recency or count**, which the database cannot supply — no public dump says who is active —
   so **this format will not pretend to rank by activity.** A vendor that ranks by last-heard is
   ranking by data the radio collects, not by data this file carries.

`coverage_lo`/`coverage_hi` and `count` are in the header so the radio can **say what it does not
know**: a received id outside the coverage is not a missing callsign, it is an id the operator chose
not to store, and the screen can show `ID 2345678` plus a marker rather than an unexplained number.

## 6. What this is not, and the one rule

- **Not a contact table.** `CODEPLUG.md`'s contact table holds the destinations a channel *calls*, and
  it is capped at 1,024 by every real radio. The lookup database names ids the radio *hears*. They
  are different sizes, different lifetimes (a codeplug is edited, a database is refreshed monthly) and
  different owners (the operator, RadioID.net).
- **Not embedded in the codeplug.** qDMR keeps the callsign database separate (`dmrconf write-db`),
  RadioFoundry keeps it separate, and the reason is the write time: 1.46 MB took **309 seconds** on a
  DM-32UV, and a codeplug edit must not rewrite a database.

**The one rule: an id that is not in the database renders as its number, and the radio says so.**
Never blank, never a nearest match, never a stale name from a different id — a wrong callsign on
screen is a false identification of a station, which is the one error a radio must not make.

## 7. Not done

Two things deliberately absent:

- **Huffman text coding** is specified (`flags` bit0 and bit1) and not implemented in `lookup.py`,
  because the measured saving is ~20 % on text and the builder that produces the variable-width
  strings does not exist yet. Until then `flags` is written as 0 and the reader handles only the
  fixed-width case — which is a *version-visible* limitation, not a silent one.
- **No delta between database versions.** A monthly refresh rewrites the file. Records are sorted and
  fixed-width, so a diff is trivially computable and a delta format is the next thing worth having.
