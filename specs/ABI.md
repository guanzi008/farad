# ABI — the contract, and the executable that binds to it

**Status:** current. Absorbs the former `specs/KRX.md` (rename map in §8). The executable
format and the syscall contract are one document because they are one contract:
a package that names an ABI and an app that calls into it are the same agreement
seen from two sides.

**The system this describes is Farad.** The name is normative here and nowhere else: the
kernel that runs a Farad package is the Farad kernel, a release is a Farad release, and a
board is supported by Farad. The working name **kern** belongs to the tree this set was
measured against and to four frozen wire constants that `NAMING.md` lists by name — a
`KBHP` origin tag reading `KERN` is a byte on shipped hardware, not a naming decision.
Everything else in this folder that still says "kern" is describing that tree on purpose;
everything that says "the kernel" is describing a requirement.

**Numbers.** Every figure in this document is produced by `impl/krx/` and printed
by `python3 impl/krx/probe.py`, which `impl/run_tests.sh` runs as group 31. Where a
figure comes from a device rather than a file from this tree, the provenance is on
the line (`kern` = kern's source, `ds` = vendor documentation, `obs` = a project's
own tree). Two files in `impl/krx/field/` are artifacts rather than
reconstructions: both were built by `tools/pack_krx.py` from kern's tree, and every
claim in §7 about the v1 format is measured against them.

---

## 1. What this has to do

An application written by a stranger, running on a radio that transmits, in 16 KB
of SRAM, next to a resident kernel that must keep working when the application
does not.

1. **It cannot be trusted with registers.** One store to `0x4000_0000` keys the
   transmitter into its own front end. That has to be a fault, not a convention.
2. **It cannot be trusted with time.** A `while(1)` in an app must not stop the
   watchdog being fed or the PTT being released.
3. **It must be executable on more than one ISA.** By 2027 the same app should run
   on armv6-m, armv7e-m, riscv32ec and csky-ck803 radios — and, if anyone wants
   it, on an ESP32 handheld or a Linux SDR.
4. **It must fit in a bootloader's understanding.** A 10 KB bootloader has to
   validate it in one pass, with no allocation, before it runs.
5. **It is a container, not a blob.** Code is one kind of content. Art, fonts,
   tables and streams are others, and a package must be able to *name* bytes that
   are not in the file.

Kern's design gets (1), (2) and (4) substantially right, and its syscall contract
is the best thing in it: 22 operations in 9 domains, each with a packed pointer
signature and a capability bit, dispatched through one entry point. That contract
is **adopted, not redesigned** (§3). What follows is what the *file* has to look
like for that contract to be usable by more than one codebase.

---

## 2. The container

### 2.1 Two shapes, one name

The format in this section is the **container**. Files in the field are the
**pre-container** shape (kern `KRX-ABI 2.5.0`), and §7 specifies exactly how a
loader reads one. The name
does not change: `krx`, `.pkg`, `krx.toml`, `krx_native`, `krx_paged`,
`krx_ops.h`.

### 2.2 Header, 64 bytes

One magic, no suffix: `"KRX\0"`. A version is a *number in the header*, not a
letter in the name — `krx` is the format, and this document is the current shape
of it. That is not a style choice: a magic that encodes the version means the
discriminator lives in the four bytes a reader compares **before** deciding
anything, which is exactly the property v1 lacks (§7.3).

```
 0  char  magic[4]        "KRX\0"
 4  u8    format          2
 5  u8    align_log2      2, and only 2 may be loaded
 6  u16   header_len      bytes from 0 to the first payload byte; 64 + 12n + meta, padded to 4
 8  u16   flags           bit0 SIGNED, bit1 STREAMING, bit2 DEBUG, bit3 RELOCATABLE;
                          bits 4..15 written 0 and refused if set
10  u8    section_count   directory entries (max 80 = (1024-64)/12)
11  u8    nonresident     entries whose bytes are NOT in this file
12  u32   header_crc32    CRC-32 over [0,12) ++ [16,40) ++ [60, header_len)
16  u32   payload_crc32   CRC-32/ISO-HDLC over the resident payload
20  u32   total_len       the whole file, header and payload
24  u32   link_base       the address this build was linked for; 0 = position-independent
28  u32   build_id        names the *build*: CRC-32 of magic ++ payload length
32  u8    seal_alg        0 = Ascon-128 MAC, 1 = Ed25519 signature, 2..255 reserved
33  u8    seal_flags      bit0 keyed, bit1 detached, bit2 expires, bits 3..7 zero
34  u16   seal_key_id     which key, not the key
36  u32   seal_generation monotonic per key: the freshness counter v1 has none of
40  u8[16] seal_mac       the 16-byte MAC (or the first 16 bytes of a signature)
56  u32   seal_crc32      CRC-32 over [0,40) ++ [60, header_len)
60  u16   meta_len        0 = the metadata is the rest of the header
62  u16   entry           the offset the loader jumps to, for a native package
```

Every byte is assigned and read. There is no spare field and no `reserved` byte
anywhere in the header — the nine-check test in group 31 greps the source for
those words and fails on them.

**Three checks, three questions, three prices.** The order is the design:

| check | covers | cost | what it means |
|---|---|---|---|
| `header_crc32` | the magic, the directory, the metadata, every structural field except the two CRCs and the MAC | one CRC-32 over ≤ 1 KB | *is this file self-consistent?* |
| `payload_crc32` | the resident payload | one CRC-32 over the bytes | *are the bytes the ones that were written?* |
| `seal_crc32` | everything the MAC covers, magic included | one CRC-32 over the header | *does the signed region still agree with itself?* |
| `seal_mac` | the same bytes, keyed | Ascon-128 over ≤ 1 KB | *did the holder of the key make this?* |

The MAC cannot cover itself, so all three skip `[40,56)` — the only byte range in
the file no CRC covers, which is exactly why `read()` checks the MAC region with
`seal_crc32` *and* why the MAC cannot be silently absent. `header_crc32` skips
only its own field, and `seal_crc32` only its own. That is a deliberate topology:
**every field is covered by at least one check, no check depends on itself, and
either can be recomputed in place without a byte moving.** v1's seal covers eight header *fields* and not the bytes
(§7.7); here the chain is `seal_mac → seal_crc32 → header_crc32 → directory →
payload_crc32 → payload`, and a break anywhere in it is caught.

**Why a bootloader can stop early.** A 10 KB bootloader computes the two CRCs —
one table, two loops, no Ascon — and refuses a damaged package before doing
anything expensive. Only a loader that will actually verify provenance pays for
the MAC, and if it has no key it answers `Unsupported` rather than pretending.
Measured on a real package (probe 18): every one of the 15 failure modes has its
own error, and a *valid* file using an unassigned role, a newer format or a new
header flag gets `Unsupported` / `FirmwareTooOld` — never `CorruptData`, because
"your firmware is old" and "your file is broken" must never look alike.

**`seal_generation` is the freshness.** It is monotonic per key and it is inside
the MAC's nonce, so a rolled-back package verifies only at its own generation and
a replay is `PermissionDenied` (device) or `Torn` (an interrupted upgrade), not a
silent downgrade. This is the single largest gap in v1's seal, which has no
counter of any kind.

### 2.3 Directory: 12 bytes per entry, one rule, no alignment copy

```
 0  u8    kind<<4 | role
 1  u8    transport<<5 | flags          (three bits of transport, five of flags)
 2  u8    instance                      0..255: makes a handle unique
 3  u24   length                        decoded length in bytes
 6  u24   stored                        bytes as stored in this file; 0 if not
 9  u24   aux                           meaning per transport
```

Twelve bytes, and **every field is byte-aligned**: the three lengths are
little-endian 24-bit, so a Cortex-M0+ reader does three `ldrb` per length and
never needs the unaligned-`u32` workaround that a 10-byte length would force (M0+
has no unaligned load at all — §2.3 of the previous draft paid five instructions
per field to avoid a copy the loader should not need). A `u24` is 16 MB, which is
larger than any radio's flash: the cap is where the field stops mattering, not
where a device happens to be today.

**Eight transport codes, all assigned.** A `where` and an `encoding` are one
decision, and packing them jointly removes the illegal pairs by construction:

| code | transport | `aux` is | `stored` |
|---|---|---|---|
| 0 | `file/raw` | offset from `header_len` | == `length` |
| 1 | `file/lzss` | offset | compressed size |
| 2 | `file/rle` | offset | compressed size |
| 3 | `storage` | KernFS handle | 0 |
| 4 | `sibling` | sibling index | 0 |
| 5 | `link` | link base | 0 |
| 6 | `generated` | fill byte | 0 |
| 7 | `device` | offset in a device window | 0 |

Code 7 is new and it is the DMA case: a framebuffer, a codec ring, a QSPI
window. `F_EXEC` and `F_ZERO` are refused on it (§2.4) because a device window is
memory to *read*, not memory to run or fill.

**Five flags, one byte, every bit meaningful:** `F_ZERO` (allocate and zero),
`F_EXEC` (the CPU fetches instructions), `F_WRITE` (the app may write, so never
XIP), `F_PINNED` (never evict — the DMA engine holds the address), `F_LAZY`
(decode on first access, keeping decompression off the start path). Bits 5–7 are
zero and a reader refuses them.

**`instance` is the handle, and the writer owns it.** `(kind, role)` says *what*
an entry is; `instance` says *which one*. An app addresses content by
`handle = id<<8 | instance`, never by directory position, so a rebuild that
reorders the directory cannot silently change what an app is holding. Duplicate
handles are refused with `AlreadyExists` at write time and at read time.

### 2.4 One rule for every entry

An entry's bytes are `payload[aux : aux+stored]` when the transport is a file
transport, and `aux` means something else for the other five. There is no second
table, no offset list, no string pool and no region between the last entry and
`header_len`. v1 has all four (§7.1).

The invariant is stronger than a sum, and this is new: **the entries tile the
payload.** Sorted by `aux`, the first starts at 0, each begins exactly where the
previous one ended, and the last ends at the payload length. v1's directory is a
length list in which a gap is legal — which is how a `.pkg` can carry 8 B that no
section claims and 428 B in the worst field file (§7.1). Here a gap is a defect
(`BadPtr`), because every byte has an owner.

Per-entry rules, each one testable on its own and each with its own error:

| rule | error if broken |
|---|---|
| a file entry must have `stored > 0` | `InvalidArg` |
| a non-file entry must have `stored == 0` | `InvalidArg` |
| raw `length == stored`; compressed `length >= stored` | `BadLength` |
| an executable entry is 4-aligned and has bytes | `InvalidArg` |
| executable is never writable or zeroed | `InvalidArg` |
| `F_ZERO` entries carry no bytes | `InvalidArg` |
| a singleton kind has `instance == 0` | `InvalidArg` |
| singleton `(kind, role)` appears once | `AlreadyExists` |
| handles are unique | `AlreadyExists` |
| kind ∈ 1..6, role ∈ 0..13, transport ∈ 0..7, flags ⊆ 0x1F | `Unsupported` |

### 2.5 Metadata: one typed blob, unknown tags preserved

The header carries TLV fields for the things that describe a *package* rather
than its bytes: name, version, author, description, licence, the chip and board
it was built for, what it supersedes and what it conflicts with.

```
  tag   u24                0 terminates; 0x40..0x7F is reserved for the format
  len   u8                 < 255, or 255 followed by u24 for a long value
  value bytes
```

Sorted by tag, no duplicates, no untyped byte anywhere. The blob has no entry in
the directory and no handle: it is sized by `meta_len` and covered by
`header_crc32`, so a package cannot have metadata that is neither checked nor
reachable. `meta_len == 0` means "the blob is the rest of the header", which is
why tag 0 is the terminator and never a field.

Tag **32** holds a *package* (§2.5.1): the typed form of these same facts, plus
the per-role transport declarations a flat value cannot express. A reader that
knows only this section still reads tag 32 as bytes it preserves; a reader that
knows §2.5.1 reads it as fields it can validate and, when both forms are
present, cross-check.

### 2.5.1 Metadata as a package: typed atoms, not opaque bytes

The envelope above is right and the *body* is not: every value is an opaque
string, so a reader that wants "the version" must know that tag 2 is three bytes,
a tool that rewrites a package cannot tell whether bytes it did not author are
still valid, and there is no way to say "this field is optional" — the one rule
that makes forward compatibility honest. So the format defines **one package
form**, and any field may carry it.

A package is a one-byte element count followed by that many typed elements:

```
count  u8            number of atoms, 0..255 (empty is 0)
key    u8            bit7 OPTIONAL · bit6 VENDOR · bits 5..0 the field (1..0x3F)
len    u8            0..253 inline · 254 = u16 follows · 255 = u24 follows
value  len bytes
```

All 256 key bytes are defined: two are flags, six are the field. There is no
reserved range and no `0xC0..` escape — the only value of the 256 that is not a
field is `0x00` (*the zero key, not a vendor*), refused by name.

The atoms ascend by key, no key repeats, and the count is the length — a package
has no terminator, so its size cannot be ambiguous. Reading is a walk: `n`
comparisons in the worst case, no table, no heap, no pointer chasing. A walked
lookup is the design point; binary search is available for a tool on a host and
costs `ceil(log2 n)` compares instead (10 atoms: 10 walked, 4 searched).

**Keys are grouped into planes, one subject each**, so a future subject claims a
plane instead of colliding with an existing field:

| plane | keys | subject | fields |
|---|---|---|---|
| 1 | `0x01`–`0x0D` | identity | name, version, author, description, homepage, built_at, built_by, icon, locale, category, license, chip, board |
| 2 | `0x10`–`0x17` | relationships | depends, conflicts, supersedes, replaces, provides, api, delta_base, provenance |
| 3 | `0x20`–`0x26` | transport | dma, window, latency, pin, lock, burst, priority |
| 4 | `0x30`–`0x38` | trust and policy | caps, sigver, seal_alg, trust, audit, role, requires_abi, prefs, budget |

Every field has exactly one type, and the type is what a reader validates:

| type | bytes on the wire | what it means |
|---|---|---|
| `str` | UTF-8, no NUL | a name, a path, a licence |
| `version` | 3 (`major, minor, patch`) | a package version |
| `u8` / `u16` / `u32` | 1 / 2 / 4 LE | a count, a mask, a generation |
| `abi` | 2 (`major, minor`) | what kernel ABI this needs |
| `sha` | 20 | a delta base, a provenance digest |
| `role` | 1, or 1 + u24 | a content role, optionally with its length |
| `list` | NUL-separated items | depends, provides, conflicts |
| `rolemap` | `(role u8, u16 LE)` triples, ascending | one value per content role |
| `window` | `(role u8, u16 LE)` triples, ascending | length in the low 12 bits, `align_log2` in the top 4 |
| `prefs` | `(scope u8, capacity u16)` triples, ascending | the preference store a package is given, by scope: 0 package, 1 user, 2 device |
| `budget` | `(kind u8, u32 LE)` triples, ascending | what it may spend, by kind: 0 cpu ms, 1 flash bytes, 2 sram bytes, 3 net bytes, 4 rt µs, 5 radio ms |

`rolemap` and `window` are why the package form exists at all: a per-role
declaration is not expressible as one flat value, and the transport tags are
per-role by nature — the code wants a 1 KiB window at alignment 16, the icon does
not. A window of zero length, an alignment above 12, a role named twice: each is
a *legal byte string describing an impossible fetch*, which is worse than a
corrupt one, because it looks fine. So a reader runs **two checks, not one**:
`unpack` proves the bytes delimit (keys ascend, lengths fit) and `validate`
re-reads every atom through its type. Both run inside `read()`.

**Forward compatibility is a bit, not a convention.** Bit 7 of a key says the
atom is optional: a reader that does not understand the field may drop it. Bit 6
says the field number is a vendor's, not the format's, so a vendor extension
cannot collide with a future `0x37`. Without bit 7 the atom is *required*, and a
reader that does not know it must refuse the package rather than silently ignore
a field the packager said mattered. That is the same rule §3 states for opcodes, applied
to data — and it is what lets a package grow for a decade without a format
version bump.

`prefs` and `budget` are the two fields a *daemon* needs and an app does not: a
logger given 1 KiB of preference store and 3,000 radio-ms a minute can be refused
at install time on a part that cannot give it, instead of discovering it by
failing to write. Both are `(key, value)` tables with the same shape as `rolemap`,
so a no-heap reader walks them with the code it already has.

**Cost.** Ten facts — name, version, author, board, chip, licence, and the four
transport declarations — occupy **89 B as a package against 108 B** as flat TLV
fields with u24 tags (82.4 %), because a key costs one byte where a tag costs
three. The package form is not a wrapper around the flat form: when both are
present and disagree, that is `CorruptData` naming the field and the tag, because
two spellings of one fact are a chance to lie and a loader must not have to guess
which one is stale.

**The transport tags are load-bearing.** They are what lets a loader *plan*
rather than discover:

| key | flat tag | name | what the loader does with it |
|---|---|---|---|
| `0x20` | 20 | `dma` | per-role preferred class: `none`, `memcpy`, `channel`, `circular`, `scatter` |
| `0x21` | 21 | `window` | per-role `(length, align_log2)`: the fetch granularity, so adjacent runs coalesce |
| `0x22` | 22 | `latency` | per-role maximum fetch latency in µs — the deadline a paged run must meet |
| `0x23` | 23 | `pin` | per-role bytes to keep resident, 0 = all |
| `0x24` | 24 | `lock` | per-role must-not-move: the engine holds the address |
| `0x25` | — | `burst` | per-role beat width in bytes: what the engine may assume about the run |
| `0x26` | — | `priority` | per-role arbitration weight when two runs are in flight |

Tag **32** in the envelope carries the package itself, so a package written today
is readable by a loader that only knows §2.5, as an opaque value it preserves.
Unknown envelope tags in `0x00`–`0x3F` are preserved and ignored; unknown tags in
the reserved range are `Unsupported`. A tool that rewrites a package it does not
fully understand therefore keeps every byte it did not understand — the rule
CAIRN states for codeplugs, applied here.

### 2.6 What a reader must do, in order

Each step can fail with one error and each error names a different fix. The
order is cheapest-first **and** diagnostically first: a length is a compare
against the buffer size, a CRC is one pass, the MAC is last.

1. `len(file) >= 64`, else `BadLength`
2. `magic == "KRX\0"`, else `Unsupported`; if it is `C0 DE 01 FE` the file is the
   pre-container shape and the answer is `Unsupported` — **not** `CorruptData`,
   because a v1 package is a valid file this loader is too new for
3. `format <= 2`, else `FirmwareTooOld` (the version is a number, so "older
   firmware" and "broken file" are different answers)
4. `align_log2 == 2`, else `Unsupported`; header flags above bit 3, `Unsupported`
5. `header_len` 4-aligned, ≤ 1024 and ≤ `len(file)`, else `BadLength` / `TooLarge`
6. `section_count <= 80` (`(1024 − 64) / 12`), `64 + 12n <= header_len`,
   `nonresident <= n`, `meta_len`
   fits, else `NoSpace` / `BadLength`
7. `total_len == len(file)`, else `BadLength` — *with both numbers in the message*,
   because that pair is the diagnosis
8. `header_crc32`, else `CorruptData`
9. per entry: the ten rules of §2.4, in order, first failure wins
10. duplicate singleton id or duplicate handle, else `AlreadyExists`
11. the directory tiles the payload exactly, else `BadPtr`
12. `payload_crc32`, else `CorruptData`; `seal_crc32` if `SIGNED`, else `CorruptData`
13. if a key was supplied: `seal_mac`, else `CorruptData`; if a signature was
    claimed and no verifier exists, `Unsupported`

Steps 1–12 are what a 10 KB bootloader implements. Step 13 is the only one that
needs a cryptographic primitive, and the only one that can be *skipped* — with
`Unsupported` as its answer, never silence.

The reader in `impl/krx/container.py` performs exactly these steps in this order,
and `impl/krx/probe.py` shows what v1 does with the same questions (§7): nine of
them are unanswerable, and the answers it does give are not distinct — v1 uses
one error, `CrcMismatch`, for a corrupt header, a corrupt payload and a corrupt
seal, which are three different repairs.

**`diagnose()` is the other half.** `read()` stops at the first failure because a
loader must; a tool must not. `diagnose()` runs the same checks carrying the
result rather than raising, and returns *every* defect: on one damaged package it
reports a header CRC failure, a seal CRC failure, entry 0's illegal transport, a
payload length disagreement and a payload CRC mismatch, where `read()` reports
only the first. An error is one sentence; a repair is the list.

### 2.7 Errors

One vocabulary, shared with the ABI's `Status` (negative on the wire). No
format-specific errno space, and the four new codes exist because v1's set cannot
express the difference between four different situations:

| code | name | what a reader means by it | v1's answer |
|---|---|---|---|
| 1 | `InvalidArg` | a field value is impossible | `InvalidPreamble` |
| 2 | `BadPtr` | an entry's bytes are not where it says | *no such error* |
| 3 | `BadLength` | a length disagrees with the file | `TruncatedPackage` |
| 4 | `PermissionDenied` | a capability or a generation was refused | `CapabilityDenied` |
| 6 | `NotFound` | the entry or handle is absent | `NotFound` |
| 7 | `AlreadyExists` | duplicate singleton id or handle | *no such error* |
| 8 | `NoSpace` | directory beyond 80 entries | `InvalidPreamble` |
| 9 | `CorruptData` | a CRC or the MAC disagrees | `CrcMismatch` (all three) |
| 10 | `IoError` | the backing store refused a read | `IoError` |
| 13 | `SafetyBlocked` | a signed-tier capability without a seal | `SignatureRequired` |
| 14 | `Unsupported` | an ISA, class, transport, role, encoding or *this loader* | `UnsupportedFormat` |
| 16 | `IncompatibleAbi` | built for another ABI major | *no such error* |
| 18 | `Torn` | a commit was interrupted; the package is intact, the data is not | *no such error* |
| 19 | `TooLarge` | a legal length beyond this platform's limit | *no such error* |
| 20 | `FirmwareTooOld` | the package needs a newer loader | *no such error* |
| 21 | `Denied` | policy refuses and no capability would help | *no such error* |

Codes 5, 11, 12, 15 and 17 are the ABI's own (`Busy`, `Timeout`, `LowPower`,
`BadSession`, `Faulted`) and a reader does not raise them. The numbering is
contiguous from the ABI because **a second error space is a second thing to
translate**, and v1 has one: `KrxLaunchError` has 17 variants for the same
conditions, and `CrcMismatch` alone covers three repairs. Mapping is impossible
in that direction, which is why the loader's errors and the format's errors are
one set here.

`Torn`, `TooLarge`, `FirmwareTooOld` and `Denied` are the four additions, and
each has a *diagnosis* behind it — which is the test a new error code has to
pass: **it must name a different repair**, or it is a message, not a code.

- **`Torn`** — an interrupted write leaves a file whose length disagrees but
  whose CRC-covered prefix is intact. That is `Torn`, not `CorruptData`: the fix
  is "resume the update", not "re-download".
- **`TooLarge`** — the file is legal and this platform cannot hold it. The fix is
  a smaller build, not a repair.
- **`FirmwareTooOld`** — the file is legal and *newer*. The fix is an update, and
  it is the one error that must never be reported as corruption.
- **`Denied`** — a policy (a floor version, a trusted-key list, a region lock)
  refuses it, and no capability the user could grant would change that.

`Denied` is also what an anti-rollback floor reports: `seal_generation` below the
device's floor is not corruption and not a bad capability, it is a deliberate
refusal, and it must be distinguishable from both at the point of decision.

---

## 3. The ABI: 37 operations, 14 domains

Adopted from kern (`src/abi/`, ABI **v5**) and extended where v5 leaks. The entry
point stays one word wide, because that is the property worth keeping:

```
krx_call(op, a0, a1, a2) -> isize
   op    = a dense index, 0..=36, one per assigned operation
   ret   = 0 for Ok, -code for an error (§2.7)
```

**The opcode is dense, and the domain is an attribute.** kern derives the domain
by `op >> 4` and the index by `op & 15`, which reserves sixteen slots per domain
whether they exist or not: 22 operations across 9 domains is a 224-entry window
that is **187 holes — 83 % of it**. A dense table is 37 slots for 37 operations,
the domain travels in the descriptor where it belongs, and a domain can grow past
sixteen operations without the encoding changing. Measured (probe 20):

```
  37 ops dense in 37 slots; kern's domain<<4 window is 224 (187 holes)
```

That is not a size argument — 224 bytes is nothing. It is a *correctness*
argument: with a dense table the bound check is `op < count`, and an opcode that
was never assigned is `Unsupported` at the same cost as one that was. With
`op >> 4` an unassigned number inside the window indexes a hole, and every hole
has to be tested for — 187 places to forget.

| domain | id | ops | what it covers |
|---|---|---|---|
| `SYS` | 0 | 5 | `SysProp`, `SysQuery`, `SysCtl`, `SysDiv`, `SysSec` |
| `PROC` | 1 | 3 | `ProcCtl`, `ProcExec`, `ProcWait` |
| `IPC` | 2 | 2 | `Ipc`, `IpcTry` |
| `FS` | 3 | 3 | `FsRead`, `FsWrite`, `FsMeta` |
| `RF` | 4 | 3 | `RfTune`, `RfVfo`, `RfBulk` |
| `AUD` | 5 | 2 | `Aud`, `AudCap` |
| `GFX` | 6 | 2 | `GfxDraw`, `GfxText` |
| `UI` | 7 | 2 | `UiModal`, `UiWidget` |
| `IO` | 8 | 3 | `IoKey`, `IoSerial`, `IoBus` |
| `NET` | 9 | 1 | `Net` |
| `CRY` | 10 | 2 | `CryAead`, `CryHash` |
| `TIME` | 11 | 2 | `TimeGet`, `TimeArm` |
| `MEM` | 12 | 2 | `MemArena`, `MemMap` |
| `DMA` | 13 | 5 | `DmaSubmit`, `DmaClaim`, `DmaRelease`, `DmaStatus`, `DmaStream` |

37 operations. An app never sees 37 numbers: it sees fourteen function-shaped
doors and calls them by name from `krx_ops.h`.

### 3.1 `Sig`: three bits per argument, six kinds, checked before dispatch

| value | kind | what the kernel does before dispatch |
|---|---|---|
| 0 | `Val` | nothing; a scalar |
| 1 | `In` | range-check the pointer against the caller's arena, copy in |
| 2 | `Out` | range-check, bounds by the paired `Len`, copy out |
| 3 | `Str` | range-check, bound the NUL |
| 4 | `Len` | **not an argument of its own**: it is the byte count of the `In`/`Out` at `i-1`, and the range check uses it |
| 5 | `InOut` | range-check both ways: the kernel reads it, writes it, same length |

v5 spends two bits per argument and can therefore express four kinds. Two cannot
hold six, but three can hold eight — and **codes 6 and 7 are left unassigned on
purpose**, so a future kind is a new code rather than a new signature width. That
is the difference between a format that grows and one that forks.

`Len` is the answer to §3.4 of the previous draft: v5 cannot say "this pointer,
that many bytes", so `FsRead(path, buf, len)` leaves the kernel trusting that the
caller's `len` is the buffer's length. With `Len`, the paired argument *is* the
buffer's length and the range check is the same check it already does. `InOut` is
the other half: a scratch buffer the kernel reads and writes had no code.

`Sig` is validated **before** the operation runs, so a bad pointer produces
`BadPtr` and never reaches a driver, and the check is uniform — there is no
per-operation "we forgot to validate `a1`".

### 3.2 The table: 65 bytes, because signatures are shared

The common case is that many operations have the same signature: `SysProp`,
`SysQuery`, `SysSec`, `ProcCtl`, `FsMeta`, `UiModal`, `UiWidget` are all
`(Val, In, Out)`. So the table does not store a signature, it stores a *profile
number*, and 37 operations use **7 profiles**:

```
  per op (×37):  domain u8, profile u8, cap u8, flags u8        = 148 B explicit
  or:            profile u8                                        =  37 B
  plus profiles (×7): sig u16                                       =  14 B
  plus caps (×32): 32 B                                             =  32 B
                                                                    =  83 B, and
                                                                       65 B of it
                                                                       is derivable
```

65 bytes against 148, and the 32-byte capability table is shared with every other
user of it. `OpDesc` is 4 B per operation as a flat table if a generator prefers
one — the point is that the *derivable* form exists and is smaller, so nothing
here is a claim that a table must be large.

Three flag bits per operation, and they are the scheduler's input rather than
documentation:

| bit | meaning | what the kernel does |
|---|---|---|
| 0 | `F_BLOCK` | may sleep; the caller's `RT_BUDGET` is not spent |
| 1 | `F_FAULT` | may fault the caller (`ProcExec` into a bad entry) |
| 2 | `F_RT` | real-time: the call is not preempted and charges `RT_BUDGET` |

v5 has no such bits, so a scheduler cannot tell `RfTune` from `FsWrite` without
knowing what every operation does. That knowledge is in the table already; the
flag makes it reachable in one `and`.

### 3.3 `Cap`: 32 bits, six of them signed

kern's 26 capabilities, unchanged and in the same order — contiguous from bit 0
by a `const` assertion that fails the build if a bit is skipped, so a new
capability is a new high bit and never a renumbering.

Bits **26–31 are new**, and every one of them is a capability whose absence would
be a silent hazard:

| bit | name | why it exists |
|---|---|---|
| 26 | `DMA_CHANNEL` | a channel can starve the CPU or scribble on the framebuffer |
| 27 | `POWER_RAIL` | can brown a radio out mid-transmit |
| 28 | `CLOCK_TREE` | can stop the CPU's own clock |
| 29 | `DEBUG_PORT` | can halt the core |
| 30 | `FIRMWARE_UPDATE` | can replace the thing that is checking it |
| 31 | `RT_BUDGET` | asks the scheduler for hard real time |

The **signed tier** — the capabilities a package must carry a seal for — grows
from three to eight: `RAW_PERIPHERAL`, `STORAGE_ADMIN`, `FACTORY_CALIB`,
`DMA_CHANNEL`, `POWER_RAIL`, `CLOCK_TREE`, `DEBUG_PORT`, `FIRMWARE_UPDATE`. The
rule is not "dangerous", it is *"an unsigned holder can break the device in a way
a reboot does not fix"*. `RT_BUDGET` is deliberately not in the tier: asking for
the CPU is a scheduling decision, not a hardware one.

### 3.4 DMA: five operations, and the metadata that makes them cheap

kern has no DMA in its ABI, and every radio in §6 has one. The SPI flash on a
UV-K1 is read by a QSPI engine; the LCD is written by a bus master; the codec
takes a circular buffer; the ADC fills a ring. All five are the same shape — a
source, a destination, a length, a beat width and a completion signal — and none
of them is expressible as `RfBulk(dst, ptr, len)`.

Five operations, because there are five *questions*, not five hardware features:

| op | signature | what it does | cap |
|---|---|---|---|
| `DmaSubmit` | `(Val, In, Len)` | hand the engine a descriptor chain, return a token | — |
| `DmaClaim` | `(Val, Val, Out)` | reserve a channel with a class and a priority | `DMA_CHANNEL` |
| `DmaRelease` | `(Val, Val, Val)` | give it back, and say whether the transfer completed | — |
| `DmaStatus` | `(Val, Out, Val)` | bytes moved, times it stalled, times it faulted | — |
| `DmaStream` | `(Val, In, Out)` | a continuous ring: the producer and consumer indices both move | — |

`DmaSubmit` is `F_BLOCK`; `DmaStream` is `F_RT` because a codec that misses its
deadline is a click. `DmaClaim` is the one that needs a capability, because a
channel is a shared resource that a bad app can take and not return.

**What the format adds is not the API, it is the metadata that turns into a plan.**

*Descriptor cost is setup, not bytes.* A transfer is `ceil(len/unit)` beats plus
one setup per descriptor, so the number to minimise is descriptors. Measured
(probe 21):

```
   256 B   dma 72      cpu 132     ratio 0.55
  1024 B   dma 264     cpu 516     ratio 0.51
  8192 B   dma 2056    cpu 4100    ratio 0.50
307200 B   dma 76808   cpu 153604  ratio 0.50
```

A DMA transfer is consistently **half** the cost of a CPU copy on these parts.
The expensive half is not the bus, it is the copy: a 1 KiB buffer that must be
copied costs **1,032 cycles against 516** moved in place, and an unaligned source
on Cortex-M0+ doubles the copy again (`ldrb` ×4 + `orr` ×3, five instructions per
word). So the plan's job is not to use the engine, it is to avoid the copies.

**The plan is a function of the metadata, and it is computed, not asserted.**
`impl/krx/transport.py` takes the entries and the package and returns
`(descriptors, bytes fetched, bytes kept, cycles, µs)`. Four numbers follow, each
one a computed difference rather than a sentence:

* **`window` is a granularity with a break-even, and the break-even is derived.**
  Coalescing two runs over-fetches the gap — `ceil(gap/unit)` beats. Describing
  them separately costs one more setup. So skipping a gap is a win exactly when
  `ceil(gap/unit) × burst < setup`, i.e. `gap ≤ setup × unit / burst`, which on
  these parts is **32 bytes**. A declared window is honoured up to that gap and
  *refused* above it, and the refusal is right: coalescing 32 runs across 64-byte
  gaps saves 31 setups (248 cycles) and moves 31 × 64 = 1,984 extra bytes (496
  beats) — a net loss of 248 cycles, so the loader keeps 32 descriptors. A window
  is a declaration of intent, not an instruction to over-fetch.
* **`pin` is the saving, not `window`.** 32 touching 1 KiB runs plan to **one**
  descriptor with or without a window; with `lock` (no copy) they cost **8,456
  cycles against 65,672** for the same descriptor count. The metadata that pays is
  the one that says *what may stay put*, which is why `pin` and `lock` are
  separate fields and why `lock` is a constraint rather than a budget.
* **`latency` is a load-time refusal.** A role declared at 50 µs with a 64-byte
  window needs 32 fetches (384 µs) and the planner says so *before* the app runs,
  naming the role. Widening to 1 KiB makes the same package meet a 600 µs
  deadline. A deadline missed at run time is a click; missed at load time it is a
  package that does not install.
* **No package means a guess, and a guess is one of two errors.** With no
  metadata the loader has a default window: too small and every gap pays a setup,
  too large and every gap pays over-fetch. The declared window is the only value
  that is neither, which is precisely why it is metadata.

None of this is an optimisation to be done later: it is four metadata fields, one
`F_PINNED` flag and one `align_log2` header field, and without them a DMA path
exists but a *package* cannot describe what it wants from one.

### 3.5 What an app is, in ABI terms

Nothing about the app is special. It is a process with a capability set, a
scratch arena, a handle table and a stack budget, and `krx_call` is the only way
out of it. That is the property v1 spec §4 tried to express as a table of 19
numbered calls; 14 domains and 37 operations say the same thing with room to
grow.

### 3.6 Where the ABI still leaks

Not everything is as clean as §3.1:

- **A descriptor chain is a pointer to a pointer.** `DmaSubmit(Val, In, Len)`
  range-checks the chain's bytes but not the buffers they name. The fix is a
  `Table` kind that says "an array of `{ptr, len}`, checked element by element" —
  a seventh kind, which is why codes 6 and 7 are held open in §3.1.
- **`Str` has no length limit.** The NUL bound is the arena, so a 4 KB arena can
  make the kernel scan 4 KB. A `Str` with a maximum costs one more kind and one
  more compare.
- **`InOut` cannot say "grow".** A buffer the kernel may need to enlarge is a
  handoff (`Ipc`), not an `InOut`.

All three belong in ABI v6, not in this document — and the point of §3.1's two
unassigned codes is that v6 does not need a new signature *width* to have them.

## 4. Capabilities and transmit

The ABI's 26 bits, unchanged (§3.2). One rule is added, and it is the only
security requirement this document states as a requirement rather than a
mechanism:

**`CAP_RADIO_TX` alone never keys a transmitter.** `RfTune`/`RfVfo`/`RfBulk` plus
`ProcCtl(LEASE)` plus a PTT request succeed only when all of:

1. the app holds `RadioTx`;
2. the board's `[safety.tx]` interlocks report ready — PA released from kill,
   brownout quench armed, no overtemperature;
3. a human confirmed, within the lease's TTL.

kern already has the shape: `SafetyBlocked` exists, the lease is cap-gated, and
the TX path asks the safety layer. The contribution here is that the *order* is
part of the contract, so a second implementation cannot check (2) before (1) and
report the wrong error to the wrong person.

---

## 5. How a package executes, and what it is

In the header as data, not in the loader as a type. Five classes, and every
platform in §6 can name which ones it admits.

| class | what it is | code lives | where it runs |
|---|---|---|---|
| **N0** | native, position-dependent, linked for one address | internal flash | 1 MB-class radios, DSP loops |
| **N1** | native, relocatable (PIC or a delta relocation stream) | internal flash | most radios |
| **P1** | paged: code fetched from a non-executable store through a window | SPI flash / filesystem | 2 MB radios, ESP32, Linux |
| **B0** | bytecode, interpreted by the platform | anywhere | 8-bit radios, mask-ROM parts |
| **P0** | *retired.* Native code demand-read into RAM with no window. | — | — |

`P0` is retired and must be rejected, not ignored: kern's packer refuses to emit
it and its loader has no path for it, and a class that half-exists is a support
ticket.

The class is in the target section (§2.3, role `8`), with:

```
 0  u8   kind            0 portable, 1 board, 2 any-isa, 3 bytecode
 1  u8   isa             registry (§5.1); 0 = any
 2  u16  abi_major
 4  u16  abi_minor
 6  u8   flags          b0-1 addressing (flat/relative/storage), b2-3 atomicity
 7  u8   limits         b0 SRAM<=16K, b1 no float, b2 no divide, b3 no unaligned
 8  u32  entry          offset into the code content
12  u16  stack_bytes
14  u16  heap_bytes
```

16 bytes, no spare field: `flags` and `limits` pack six small enums into two bytes
the way `Sig` packs three argument kinds into one.

**`kind` is the load-bearing byte.** A package that names a board runs on that
board. A package that names an ISA runs on any board with that ISA. A package that
names nothing portable runs anywhere that can decode it — and *only* a bytecode
package may say that, because only bytecode is ISA-free. v1's header has no such
field, which is why "the same app runs on a RISC-V radio" was a design intent
with no representation.

### 5.0 Runtime roles: ten contracts, one byte

Class answers *can this run here*. It does not answer *should it start now*, and
that is the question a boot loader has to answer for everything that is not an
app. kern carries six extensions — `.pkg`, `.app`, `.svc`, `.dmn`, `.drv`, `.mod`
— and inside the format there are exactly two things (`app_type` 0 and 1). The
role of a package therefore lives in its **filename**, which means a loader cannot
know it is about to start a driver, a daemon or a one-shot tool, and each of those
needs a different lifetime, a different failure rule and a different place in the
boot.

So the role is a byte in the startup record, and the ten roles are the ten
contracts a loader actually has to implement:

| role | lifetime | start deadline | restart | may extend boot | what it is |
|---|---|---|---|---|---|
| `driver` | resident | 100 ms | always | **yes** | owns a device window or an interrupt; binds before anything that could touch the device |
| `middleware` | on-demand | 100 ms | on-demand | no | between clients and services: transforms, buffers, multiplexes |
| `service` | on-demand | 50 ms | on-demand | no | publishes interfaces; starts when the first client binds, stops after the last |
| `daemon` | resident | 200 ms | always | no | no UI, starts at boot, outlives every app that uses it |
| `orchestrator` | resident | 500 ms | always | no | starts and supervises other roles; the only role that may hold a supervisor capability |
| `job` | scheduled | — | retry | no | one unit of work with a declared budget |
| `app` | foreground | — | user | no | the UI: owns a canvas while visible, may be suspended at any instruction boundary |
| `tool` | one-shot | — | never | no | runs, answers, exits; nothing holds a handle to it and it publishes nothing |
| `extension` | load-on-bind | — | never | no | adds behaviour to another package's hook points; never runs on its own |
| `agent` | opportunistic | — | never | no | background work with no deadline: a logger flush, a crawler, a deferred migration |

Three of those columns are the design. **Lifetime** is what a loader must honour:
`resident` means the package is not stopped when the UI changes, `on-demand` means
its life is bracketed by its clients. **Deadline** is a budget, and a role that
misses it is a boot regression rather than a slow app. **May extend boot** is one
role, `driver`, because the only legitimate reason to make every boot slower is
that the device does not exist yet.

The boot order is **not** the numeric order, and it is stated as data so two
loaders start the same set the same way:

```
driver → middleware → service → daemon → orchestrator → job → app → tool → extension → agent
```

**What the roles are not.** They are not a scheduler, not a priority, and not a
capability. A capability says *what an app may do* (§3.3), a class says *whether
its code can run here*, and a role says *when it must run and what it may assume
about its own lifetime*. Three questions, three fields, no overlap — an overlap
would be two places to change and one of them would be wrong within a release.

### 5.0.1 The startup record: 8 bytes, and what it obliges

```
 0  u8   role             one of the ten above
 1  u8   flags            b0 MAY_BLOCK_BOOT, b1 YIELDABLE, b2 IDEMPOTENT_START,
                          b3 NO_RESTART_ON_FAULT
 2  u16  stack            bytes, 8-aligned (AAPCS); the loader must give at least this
 4  u16  budget_ms        time to reach "ready"; 0 = no promise
 6  u8   iface_count      0..255
 7  u8   kind             0 = plain (no table follows), 1 = interface graph
```

Eight bytes, plus **5 bytes per interface**:

```
 0  u16  interface_id     0x0001..0x000D kernel primitives, 0x000E..0x00FF reserved,
                          0x0100..0xFFFF dynamic — the numbering kern's registry uses
 2  u8   major
 3  u8   minor
 4  u8   direction<<0 | flags<<2     direction: 1 publish, 2 consume, 3 both
                                     flags: 1 OPTIONAL, 2 FALLBACK, 4 PRIVATE, 8 CRITICAL
```

The record is a **content entry with role `startup` (13)** and it is parsed inside
`read()`, so a record that lies is refused where it is read rather than discovered
by a package that has already been given a stack and a slice of the boot. Four
things it can say that are *unrepresentable* today:

- **"I am a daemon"** — so a loader knows not to stop it when the UI changes, and
  knows it must be up before any app that consumes it.
- **"I publish 0x0200 v1.3"** — so a consumer's requirement can be checked at
  install time, not at `vtable_ptr` dereference time.
- **"I need 1,536 B of stack"** — so a device with 4 KB of SRAM can refuse the
  package instead of faulting inside it.
- **"My minor may move, my major may not"** — so a provider at v1.3 satisfies a
  consumer at v1.0 and a provider at v2.0 refuses it with `IncompatibleAbi`, which
  is the difference between an additive change and a vtable read with the wrong
  layout.

`13` replaced a role byte that v1 called `action` and this container never used:
an assigned byte with no meaning is a hole with a name, and the startup contract is
the one thing a loader cannot infer from the bytes it is holding.

### 5.0.2 Admission: the plan, and the four refusals

With interfaces declared, a set of packages can be **ordered before anything
starts**, and refused before anything is half-started. `runtime.admit()` returns
the order and the refusals; each refusal names a different repair, which is the
same test §2.7 applies to an error code:

| refusal | when | repair |
|---|---|---|
| `NotFound` | a critical interface has no provider at all | install the provider |
| `IncompatibleAbi` | a provider exists at another **major** | rebuild one side against the other's interface version |
| `BadSession` | critical interfaces form a cycle | break the cycle — no start order exists |
| `Denied` | a `resident` package depends on an `on-demand` one | promote the provider or inline it; the dependency would otherwise vanish mid-run |

Measured on a six-package set (driver, audio daemon, a DSP service, an app, a
tool, a second app): declared order `[driver, app, second app, daemon, service,
tool]`, **350 ms if serialised against 200 ms** with the graph, because the deepest
chain is three levels and the loader can start independent roles concurrently. Without
declarations every package looks independent, so the only safe plan is the serial
one — the declarations do not make the boot faster by being clever, they make it
possible to be clever *safely*.

### 5.0.3 Twelve slices of a radio, as packages

The framework is the hard case, not the UI. One twelve-package system — the shape
a real firmware actually has — reads, validates and orders with **no refusals**,
in **4,727 B** total:

| package | role | declares | the point |
|---|---|---|---|
| `driver-rf` | driver | publishes `0x0100`, `0x0101`; MAY_BLOCK_BOOT | the only package that may extend the boot path, because the device must exist |
| `logd` | daemon | publishes `0x0200`; consumes the driver, CRITICAL | outlives every app; its log interface is what an app finds at boot |
| `audio` | daemon | publishes `0x0201`; consumes log + driver, both CRITICAL | deadline 600 µs, `window`/`pin`/`lock` per role, 2 KiB writable ring |
| `dsp` | service | publishes `0x0202`; consumes audio, CRITICAL | started by its first client and stopped after its last |
| `codec-plug` | middleware | publishes `0x0203`; consumes dsp + audio | between a codec and a DAC: buffers, multiplexes, owns nothing |
| `scanner` | agent | consumes the driver, OPTIONAL | opportunistic: no deadline, yields, never extends the boot |
| `settings` | app | consumes `0x0203` CRITICAL, log OPTIONAL | foreground UI with a declared preference store and stack |
| `sup` | orchestrator | publishes+consumes `0x0300` | the only role that may hold a supervisor capability |
| `cron` | job | consumes log | scheduled work with a budget, retried per policy |
| `hook-ptt` | extension | consumes log, FALLBACK | **no code image at all**: a table of hook points, load-on-bind |
| `dfu` | tool | nothing | one-shot, blocks boot by design, exits |
| `ota-agent` | agent | consumes the driver | installs a package, then runs it |

Boot order: `driver-rf, sup, cron, dfu, hook-ptt, scanner, ota-agent, logd,
audio, dsp, codec-plug, settings` — **1,150 ms if serialised, 600 ms** with the
dependency graph, deepest chain five levels. The order is dependency depth first
and role rank second: a role order alone starts `dsp` (a `service`) before
`audio` (a `daemon`) that it critically consumes, which is legal-looking,
self-consistent and wrong — a dependency is a fact about possibility and outranks
a policy about urgency. Four packages are resident and need
**3,840 B of stack** and **4,072 B of pinned code** between them: 48 % of a 16 KB
part, which is the number that decides whether a radio model can ship this system
at all, and it is knowable **before** the first byte of it runs.

Two of the twelve are not apps in any sense: `hook-ptt` is a hook table with no
code image, and `dfu` is a boot-path tool that deliberately blocks. A format that
only knows `app` cannot hold either one without lying about it.

### 5.1 ISA registry

Same numbering as v1 §2 for the ARM entries, extended for what actually exists:

| id | isa | notes |
|---|---|---|
| `0x01` | armv6-m | Thumb-1, no unaligned, no divide — the UV-K5 class |
| `0x02` | armv7-m | Thumb-2, hardware divide |
| `0x03` | armv7e-m | Thumb-2 + DSP (+ FPU on some parts) — MD-380 class |
| `0x04` | armv8-m | |
| `0x11` | riscv32ec | compressed, RV32E |
| `0x12` | riscv32imc | |
| `0x21` | xtensa-lx6 | ESP32 |
| `0x31` | csky-ck803 | RadioFoundry DMR class |
| `0x41` | mcs51 | 8-bit, B0 only |
| `0x42` | proprietary-8bit | EM78P568 class, B0 only |
| `0x51` | aarch64 | hosted platforms (LinHT-class) |

An unknown ISA is `Unsupported`, never a generic "bad app": the difference is a
support forum answer versus a support forum thread.

**The relation between ISAs is a superset relation, not equality**, and this is the
sentence the whole universality claim in §6.4 rests on. A `thumbv6m` package is not
emulated on a Cortex-M3 — every 16-bit Thumb encoding legal on an M0+ is
bit-identical on an M3, and the 32-bit Thumb-2 encodings an M0+ permits (`BL`,
`MSR`/`MRS`, barriers, `LDR.W`) are legal and identical there too. So:

| package ISA | runs on | because |
|---|---|---|
| `0x01` armv6-m | `0x01`, `0x02`, `0x03`, `0x04` | Thumb-1 is a subset of every ARM-M profile |
| `0x02` armv7-m | `0x02`, `0x03`, `0x04` | Thumb-2 is a subset of v7E-M and v8-M |
| `0x03` armv7e-m | `0x03` | the DSP extension (`SMLAL`, `UMAAL`) exists only there |
| `isa = 0` (any) | any ARM ISA | **not** the same as bytecode: 0 means "pure Thumb-1, no requirement", which is a claim about ARM and nothing about RISC-V |
| any other | itself only | no edge exists, and none is invented |

`impl/krx/superset.py` is the table and the three-line loader rule derived from it;
`container.Target.admits` calls it, so the spec and the loader cannot drift. A
package for `0x03` on an `0x02` board is `Unsupported` — not because the board is
old, but because the instructions do not exist.

**What the relation is worth in artifacts.** Run the table over §6.2's matrix
(`probe.probe_superset()`) and the count is the answer to "one build or nine":
**6 of the 10 platforms** admit an `armv6-m` package — every ARM part in the matrix —
so one Thumb-1 `.pkg` covers all of them; 5 admit `armv7-m` and 4 admit `armv7e-m`;
one each admits Xtensa, CK803 and aarch64, because those parts can only run code
built for themselves; every RISC-V profile and `armv8-m` admit nothing, since the
matrix has no board that claims them. A `thumbv7em` package on an M0+ is
still refused, and that refusal is the point: the relation has a direction.

**`isa = 0` is narrowed by this section.** §5 says a package that "names nothing
portable runs anywhere that can decode it"; that sentence was wrong for machine
code and is now stated precisely: `kind = 2` with `isa = 0` means *pure Thumb-1*,
admissible on ARM only. Only `kind = 3` (bytecode) is ISA-free in the strong sense,
because only bytecode is not machine code.

---

### 5.4 Where the code actually goes: four placements, one field

Class (§5) answers *can this run here*. It does not answer *where the bytes are when
it does*, and three of the four answers cost nothing in the format while mattering
enormously on the device:

| placement | what it means | who has it | launch cost | timing |
|---|---|---|---|---|
| `ram` | copied into general SRAM, relocations applied | every part | one copy | deterministic |
| `fast` | copied into a small tightly-coupled SRAM window | AP8048-class (`CACHE.4KBMEM`, 4 KiB) | one copy | deterministic, lowest jitter |
| `xip` | executed in place from a memory-mapped part | STM32-class, ESP32, v7-M handhelds | none | subject to cache and to any concurrent erase on the same part |
| `paged` | fetched through a window by the P1 pager | any platform with a readable store | one miss per page | the pager's |

The field is one byte, `placement`, in the target section, and the rule that makes it
more than a hint is this: **`xip` is only legal for a package whose payload is linked
at the address it will actually occupy and which declares no writable globals.** That
is a build-time property, checkable at seal time, not a runtime gamble. A package that
cannot make that claim gets `ram` or `fast` and says so.

Two consequences worth stating because they invert the obvious intuition:

- **XIP is not faster than RAM.** External NOR has fetch latency and instruction
  fetch is not prefetch-friendly; a cold XIP line costs **14 fetch cycles against
  SRAM's 1** in the model `probe.probe_placement()` costs from, and with a warm
  cache XIP approaches parity and never beats it. XIP's real win is that it costs
  no RAM. On a 16 KB part that decides everything; on a 128 KB part it decides
  nothing.
- **On the parts with a fast window, `fast` beats both** — 93 % less fetch time than
  cold XIP on the same part — because the one thing XIP cannot give a DSP loop is a
  deterministic fetch, and the vendor's own example code exists precisely because
  programming the flash a program is executing from stalls the fetch. A biquad in
  `fast` SRAM does not care what the filesystem is doing.

`placement` does not replace `page_size`, `cache_blocks` or `rt_pin_mask` in the
section-execution entry (§2.3): those describe the *mechanism*, and this describes the
*choice* among mechanisms. A platform that does not have a placement answers
`Unsupported` for a package that requires it and offers the list of what it has, the
same way §6.1 handles an unknown class.

## 6. Platforms

### 6.1 What a platform declares

Not a board name. Eight numbers and three answers:

- `isa` (§5.1), `flash_kb`, `erase` bytes, `read_unit` bytes, `ram_kb`
- can the CPU execute from flash (`flash_mapped`), execute in place
  (`exec_in_place`), and can the device program that flash (`writable`)
- is there a second store, and is it mapped
- which classes it admits (§5 combined with the above)

`impl/krx/platform.py` holds ten platforms with provenance per line — the ninth
being the same **target class** as CY8C6347 (`armv7-m`, 2 MB, 4 KB) but with a 4 KB
fast window, a non-zero `card_base` and 128 KB of RAM, which is why it is a row and
not a footnote. The class
derivation is a table lookup, not a judgement:

```
hosted (Linux)                      -> N1, P1, B0
native ISA + flash mapped           -> N0, N1
any readable store + >= 2 KB RAM    -> P1
>= 1 KB RAM                         -> B0
```

The last line is the one v1 got wrong in prose: an 8-bit part with 96 B of RAM
cannot run an interpreter, and a part with 1 KB can. Class membership is a
consequence of two numbers, and now it is computed from them.

### 6.2 The platforms in scope

| platform | isa | flash | erase | RAM | classes | links |
|---|---|---|---|---|---|---|
| UV-K1 / UV-K5v3 / K10 Pro | armv6-m | 128 KB + 2 MB SPI | 4 KB / 256 B page | 16 KB | N0 N1 P1 B0 | 11 (uart×9, usb-cdc, gpio-sync) |
| MD-380 / MD-UV380 / RT3S | armv7e-m | 1 MB | 2 KB | 192 KB | N0 N1 P1 B0 | 11 (uart×9, usb-cdc, gpio-sync) |
| GD-77 / DM-1801 | armv7e-m | 1 MB | 2 KB | 192 KB | N0 N1 P1 B0 | 11 |
| Module17 | armv7e-m | 1 MB | 2 KB | 192 KB | N0 N1 P1 B0 | 11 |
| M17_3310 mainboard | armv7e-m | 1 MB | 2 KB | 192 KB | N0 N1 P1 B0 | 11 |
| LinHT (Linux SDR) | aarch64 | filesystem | 4 KB | 2 GB | N1 P1 B0 | 11 |
| ESP32 handheld | xtensa-lx6 | 4 MB (mapped) | 4 KB | 520 KB | N0 N1 P1 B0 | 11 |
| 8-bit DMR (CK803) | csky-ck803 | 256 KB | 512 B | 96 KB | N0 N1 P1 B0 | 10 (uart×9, spi; no USB) |
| **AP8048 (M3, 96 MHz)** | armv7-m | 2 MB SPI NOR, XIP | 4 KB / 256 B page | 128 KB + 4 KB fast | N0 N1 P1 B0 | **13 (uart×9, usb-cdc, gpio-sync, gpio-fast, spi)** |
| EM78P568-class | proprietary-8bit | 16 KB mask ROM | — | 1 KB | B0 (factory-installed only) | 9 (uart×9) |

The `links` column is `RIGWIRE.md` §3 applied to each part, and it is **derived, not
declared**: `Platform.links()` reads three booleans (has USB, has USB-C pins as GPIO, is
high speed) and two numbers (clock, RAM), and produces the profile list. No board is named
in the derivation. The 13 for the AP8048 and the 9 for the mask-ROM part are the two ends
of the range the link has to span, and both are computed by the same function. The four
`armv7e-m` rows have **no** `spi` while `spi` is a hardware walk to a pin, because their
`source` line records no clock and `links()` refuses to offer a transport whose
throughput it cannot state — a list that guesses is worse than a short list.

The AP8048 row is the one that says whether the matrix is a design or a list. It was
added last and it needed **no rule that the other nine did not already exercise**: it
is `armv7-m` (§5.1's registry had the id; no board had claimed it), it is 2 MB of
external NOR behind a fetch cache — the same shape as the UV-K5 row's second store —
and its only genuinely new number is 4 KB of executable tight-coupled SRAM, which is
what `placement = fast` (§5.4) and `Platform.placements` were derived for. What it
does *not* get is a row in any driver table, a name in any `if`, or an exemption
anywhere: `card_base = 0x021000` is board data (`BOARD.md` §6.2) and the filesystem
reads it, it does not know which radio it is on.

### 6.3 The same package on every platform

Two packages, one small enough for every part in the table and one that is not.
"Start cost" is the number of transactions the platform needs to get that code to
the CPU: one for anything memory-mapped, one per `read_unit` for anything behind a
shift register (the UV-K1's SPI part answers 256 bytes at a time, so 307,200 bytes
of code is 1,201 transactions).

| platform | 8 KiB package lives in | start cost | 300 KiB package lives in | start cost | erases to install (8 KiB / 300 KiB) |
|---|---|---|---|---|---|
| UV-K1 | internal | 1 (XIP) | external SPI | **1,201 transactions** | 3 / 76 |
| MD-380 class (4 boards) | internal | 1 (XIP) | internal | 1 (XIP) | 5 / 151 |
| LinHT | filesystem | 1 (mmap) | filesystem | 1 (mmap) | 3 / 76 |
| ESP32 | internal | 1 (cached XIP) | internal | 1 (cached XIP) | 3 / 76 |
| 8-bit DMR | internal | 1 (XIP) | cannot (256 KB part, 300 KB app) | — | 17 / — |
| EM78P568 | internal | 1 | cannot | — | factory |

Install cost is `ceil(bytes / erase)` against the platform's own erase size: 3 on a
UV-K1's 4 KB sectors, 5 on a 2 KB-sector STM32, 17 on a 512 B-sector 8-bit part,
and 76 / 151 for a 300 KiB app. Installing an app is a flash-wear question on
exactly the devices whose flash is smallest — and a paged package touches the SPI
part once, where a monolithic one touches every sector it occupies.

The table is the argument for P1 being in the format at all: on exactly one of
these platforms does a large app cost more than one transaction to start, and on
that one it costs 1,201 — three orders of magnitude. A format that cannot say
"fetch this from the SPI part through a window" is a format for the other eight.

### 6.4 What "universal" can and cannot mean

The honest version of the goal, in one table:

| a package may be built as | runs on | how much of it is one file |
|---|---|---|
| an ISA binary (N0/N1) | every platform with that ISA | all of it |
| paged native (P1) | every platform that can read a store at run time | all of it, fetched |
| bytecode (B0) | every platform with an interpreter | all of it |
| **a package with per-platform content** | any platform, from one `.pkg` | one copy of the code per ISA, if it carries several |

The last row is the only construction that makes *one artifact* universal, and it
is a directory with two content entries of role `code` and different encodings or
`where` values — not a new format. What the container refuses to pretend is that a Thumb-1
binary runs on RISC-V: `kind` says which claim a package is making, and a loader
with the wrong ISA answers `Unsupported` instead of faulting.

### 6.5 The installed base these numbers have to serve

§6.3 is ten platforms chosen for their *properties*. The list of radios
somebody would actually port this to is in `research/taiko-targets.csv` — the
outreach tracker, 103 targets of which 97 are radios with a model number, six are
Android handsets, and one is unknown. Reducing all of them to the two numbers
that decide a package class (`impl/krx/fleet.py`, printed as probe 17):

```
  103 targets: 97 classified (46 closed-firmware), 0 unclassified, 6 Android
    MD-380 / MD-UV380 / RT3S   27 rows / 19 brands  -> N0,N1,P1,B0
    UV-K1 / UV-K5v3 / K10 Pro  18 rows / 13 brands  -> N0,N1,P1,B0
    GD-77 / DM-1801             3 rows /  3 brands  -> N0,N1,P1,B0
    LinHT (Linux SDR)           2 rows /  2 brands  -> N1,P1,B0
```

Three of those four families are the **same two MCUs** — PY32F071 (Cortex-M0+)
and STM32F405 (Cortex-M4F) — and both admit every class the format defines. That
is the whole universality claim in one line: *the firmware-hacking radios in this
list are two chips, and the format already covers both*.

What the exercise also shows is where "universal" stops being a format question:

- **46 of 97 have closed firmware.** A format cannot be adopted by a vendor that
  will not let an app run. The tracker's own notes say so (XRadio declined on IP
  grounds; Connect Systems declined on budget). Those rows are not a specification
  problem; they are why §6.4 says *one artifact per platform, not one binary*.
- **6 are Android.** A package there is an app in a package manager; the useful
  artifact is the container, not the loader (`.pkg` read by a userspace runtime).
- **1 is unknown** (Triaxon) and stays `unknown` rather than being guessed —
  a class is a claim, and a wrong class is worse than a missing one.

And the cost that matters at this scale is not the one that looks worst:

| a 300 KiB package | transactions to load a page | erases to install |
|---|---|---|
| UV-K1 (2 MiB SPI part, 256 B read unit, 4 KB sectors) | 1 — **1,200** if every byte is fetched | **75** |
| MD-380 class (XIP, 2 KB sectors) | 1 | **150** |
| LinHT (mmap, 4 KB sectors) | 1 | 75 |

The transaction count is alarming only in the case a paged loader avoids by
existing: fetching every byte is what a *monolithic* load does, and paging is the
alternative to it. What is not avoidable is **install wear** — a NOR sector is
erased for every install, not per page. At the 10,000-cycle endurance datasheets
state, a 300 KiB app is **66 installs against one sector** on the STM32 part and
133 on the UV-K1's 4 KB sectors. An 8 KiB app is 20 erases and 2 respectively:
**500 installs against 66**, and 5,000 against 133 on the SPI part. A daily
300 KiB update spends a sector in two months; the same app at 8 KiB lasts
sixteen months at worst.

That is the whole argument for two things the format already has: `P1` (so an
install can be a *reference* to a payload that is already on the card, not a copy
of it) and §5.4's `atomic` bit (so a package whose code is one erase-aligned run
can be replaced by writing the other copy of the sector — same wear, no
half-installed state). Wear and atomicity turn out to be the same accounting,
which is why they are specified together.

### 6.6 What a platform must implement

| class | obligations |
|---|---|
| N0 | refuse if `link_base` differs from where it would load; apply relocations before the first instruction; verify the payload before control transfer |
| N1 | apply the relocation stream at any 4-byte-aligned base; bind the GOT base register before entry; verify every content entry |
| P1 | demand-fetch from a non-executable store through a window; enter every page position-independently (a page's window slot is not known until it is loaded); make a page fault that cannot become an infinite loop |
| B0 | have an interpreter; handshake the bytecode version; never dereference a native pointer on the platform's behalf |

---

## 7. v1 in the field: what it does, and what it costs

Measured by `impl/krx/probe.py` against bytes built the way kern's packer builds
them, and against one real `.pkg` produced by `tools/pack_krx.py` from kern's
tree.

### 7.0 A package is a thing at rest, and the format said nothing about it

Every version of this document up to now described a container and an ABI and was
silent on the one property an operator cares about most: **what happens to a package
that is sitting in flash on a radio somebody else is holding.** That silence is not
neutral. It made the format usable at exactly one temperature — in transit — and the
report on the first 96 MHz target turned it up by asking a question this document had
no answer to: if the hardware descrambles every instruction fetch from a fused key,
then anything we write to flash has to be pre-encrypted or it will not run.

The answer is a choice, stated per package, and it has to be stated before a package
feed exists because it cannot be retrofitted into one.

| mode | what the bytes in flash look like | who can read them | cost |
|---|---|---|---|
| `cleartext` | the package | anyone with a cable | none — and it is the default, deliberately |
| `at_rest` | a stream cipher over the payload, key from the platform's own store | the platform | one key id, one nonce, no size change |
| `hardware` | whatever the part does when it is fetched | the part | **not this format's business** |

Three things follow, and each one is a decision rather than an omission:

1. **`cleartext` is the default and stays the default.** A community firmware whose
   packages are opaque to its own community has bought nothing. `at_rest` exists so
   that a vendor *can* ask for it, and so that a package which does use it is a
   package that says so, in a byte, where a tool can print it.
2. **The format records the mode and the key id; it never holds the key.** A `u8`
   mode and a `u8` key id in the target section. Where the key comes from is
   `SECURITY.md`'s business, and §7.7's seal is a separate property: a seal proves who
   made a package, and at-rest encryption hides it from somebody who did not.
3. **The mode costs two bytes and no length.** A stream cipher does not change a
   payload's size, so `at_rest` and `cleartext` are byte-identical in extent
   (`probe.probe_at_rest()`: 8,368 B both ways, 2 B of mode and key id); the format
   carries the id and **zero bytes of key material**.
4. **`hardware` is named so that a platform can say it and mean nothing by it.**
   part with a fetch-path descrambler, the format's job is to not double-encrypt, and
   a platform that declares `hardware` is asserting that plaintext must never touch
   the medium. A reader that meets an unknown mode answers `Unsupported` and names the
   mode, in the vocabulary of §2.7.

This is a §7 item and not a §2 item because it is a statement *about a file that
exists*, not about a stream being parsed. The header is unchanged: one byte, in the
target section, that was `flags` bit 4-7's unused space.

### 7.1 The header is not self-describing

Walking a v1 header the way the loader walks it, over packages with growing
titles:

```
  title  3 B -> hdr 120 B, 3 sections, walk stops at 116, 4 B unclaimed ('TTT.')
  title 23 B -> hdr 140 B, 3 sections, walk stops at 116, 24 B unclaimed
```

The unclaimed run is the **string pool**: every display string the package has,
concatenated, NUL-terminated, addressed by raw `u16` offset from section bodies,
and described by no section. It is not an accident of one build — it is the
layout, and a real package shows it:

```
  2208 B file, 160 B header, sections ['identity', 'type', 'execution', 'seal'],
  8 B unclaimed 'Demo....'
```

Consequences, all measured:

- **A header can end in arbitrary bytes.** `header_len` is the only bound, so a
  package can carry any bytes there. The header CRC covers them, so they are
  integrity-checked and completely uninterpreted — the worst of both.
- **The pool grows with the number of settings, not with the number of sections.**
  Every `CONFIG` setting contributes a label and possibly a packed choice list.
  Two packages, both built by kern's own packer:

  ```
  demo.pkg       2208 B file,  160 B header (4 sections, 128 B of section,  8 B pool =  5.0%)
  settings.pkg   3052 B file, 1004 B header (5 sections, 551 B of section, 428 B pool = 42.6%)
  ```

  21 declared settings turn a header from 5 % pool into 43 % pool. **The packer
  writes it; the kernel refuses it.** `KrxPreamble::MAX_HEADER_SIZE` is 768 and
  `summarize_into` returns `InvalidPreamble` above it, so `settings.pkg` is a file
  the packager builds successfully and the radio will not launch. No test in the
  tree catches this, because the packer has no limit and the loader's limit is
  only exercised by headers the packer happens not to produce.

  In the container the same package is **2211 B with a 112 B header** — the settings move
  into a metadata section and get a length. That is the argument for this whole
  section in one line: 1,004 → 112 B, because prose stopped being structure — and
  the 112 B now includes three checks, a freshness counter and typed metadata
  that the 1,004 B did not carry at all.
- **The pool is also undocumented slack inside the CRC's coverage.** Two files
  that differ only in unreferenced pool bytes are different files with identical
  meaning.
- **Any tool that rewrites a header must reverse-engineer the packer.** It has to
  know that `SECTION_IDENTITY[0:2]` and each `CONFIG` record's two `u16`s are
  pool offsets, that the pool is built in the order the packer happens to call
  `add_string`, and that `header_len` is the only record of the pool's length.

**The title reader disagrees with the title writer, twice.** kern reads the title
with

```rust
let mut end = offset;
while end < header_buf.len() && header_buf[end] != 0 && (end - offset) < 32 { end += 1 }
```

and `header_buf` is `buf[..header_len]` — the header, not the file. The reader is
byte-wise, so it never actually crosses `header_len` even when the bound above it
is the whole file. But the packer places the pool at `24 + sections + bodies` and
`header_len` is *that number plus the pool*, so the boundary lands differently
depending on whether the packer's string reaches past it. Two readers with two
bounds and one writer with neither: a title of 31 bytes is truncated to 31 by the
reader and written in full by the packer, and a title that lands exactly on the
boundary is truncated by the other path. Nothing here is wrong enough to break a
radio. All of it is wrong enough that a second implementation cannot get it right
from the text.

### 7.2 A quantity is carried and never checked

Against a v1 file with four sections, mutating `section_count` and re-reading:

```
  claimed  0: ok   1: ok   3: ok   9: ok   255: ok
```

Nothing reads it. The walk is driven by lengths, so a header may claim nine
sections and hold three. A quantity that is only ever written is a quantity that
can only help an attacker — it is one more byte inside the CRC's blind spots that
a second implementer must guess the meaning of.

The same mutation here (`64 + 12 * section_count <= header_len`, and the count is
compared against the length):

```
  claimed  0: BadLength   1: BadLength   2: BadLength   3: BadLength   9: BadLength   255: NoSpace
```

### 7.3 The header CRC has a blind spot with the CRC inside it

`header_crc32` covers `[24, header_len)`. The preamble — `ident`, `app_type`,
`format_version`, `section_count`, `header_len`, `flags`, `link_base` — is
outside it, and the CRC value itself sits at offset 16, inside the preamble.
Rewriting any preamble field leaves the CRC valid:

```
  section_count  accepted     flags  accepted     link_base  accepted
  app_type       accepted     format_version  accepted
```

`link_base` is the one that matters: it is the address an N0 package was linked
for, and the loader refuses an N0 package whose `link_base` differs from the load
address — using a value nothing protects.

v2 puts `link_base` at offset 20, inside `[16, header_len)`. Single-byte flips,
measured: **v1 catches 93.9 % of its header bytes (214/228); the container
catches 89.2 % (132/148) — and the two numbers mean opposite things.** What v1
misses is fourteen bytes in **six separate fields** (`app_type`,
`format_version`, `section_count`, `flags`, `payload_crc32`, `link_base`) that no
check covers at all. What the container misses is one **contiguous sixteen-byte
region** — the MAC, which cannot cover itself — and that region is checked by
`seal_crc32` and, when a key is present, by the MAC. Measured attack: an edit
*inside* the MAC with the seal CRC recomputed over it is `ADMITTED` by a reader
with no key and `CorruptData` by a reader with one, which is the honest way to
state it. A percentage is not the metric; the shape of what escapes is.

### 7.4 The payload CRC is optional, and skipped where it matters most

v1 has `payload_crc32` at offset 12 and the loader checks it:

```rust
if !is_paged && payload_crc32 != 0 && crc32(payload) != payload_crc32 { /* CrcMismatch */ }
```

Both conditions are escape hatches. `payload_crc32 == 0` disables the check — and
the shipped packer writes `0` for any package with an empty payload. `is_paged`
disables it for every demand-paged package, which is precisely the class whose
code is read from storage a window at a time and never held whole in RAM.

Measured, as a table of which packages a conforming v1 loader verifies:

| package | `payload_crc32` | class | payload verified? |
|---|---|---|---|
| native, payload present | set | native | yes |
| paged, payload present | set | paged | **no** |
| native, empty payload | `0` | native | **no** |

Two legal files and one common one go unverified. The container's `payload_crc32` is not optional
and has no class exception: a patched payload is `CorruptData` (measured).

Measured on truncation:

| cut | v1 | here |
|---|---|---|
| 0 % | `BadLength` | `BadLength` |
| 50 % | **accepted** (payload 0 B, claims 1024) | `BadLength` |
| 90 % | **accepted** | `BadLength` |
| 100 % | accepted | accepted |

v1 has no field that says how long the file should be. `total_len` costs 4 bytes
and settles it in one compare — and the message carries **both numbers**, because
`total_len 188 != 178 bytes present` is a diagnosis and `BadLength` is not.

A paged package cut in half is a package whose second half is whatever the flash
returned past the end of the file. Payload flip rate, sampled: **v1 0/56, here
58/58** — because the container states the payload CRC as a rule of the format rather than a
check some loaders perform.

### 7.5 The directory is a linked list of lengths with no index

`find_section` is a linear scan from offset 24, and section bodies are
self-describing only through their `u16` length. Two sections may share an id;
the first wins silently. There is no way to seek to "the metadata" without
walking. For a 4-section header this is free. For a package with 30 content
entries and a page fault that needs to find entry 27 during an interrupt, it is
27 multiplied compares, in a fault handler.

### 7.6 What v1 gets right

Not everything is a defect:

- the 4-byte section alignment and `(len + 3) & !3` walk is the right idea, and v2
  keeps it;
- the class in the header (native/paged) is right, and v2 keeps it, widened;
- the `SECTION_TYPE` capability mask being a `u32` matches the ABI's 26 bits and
  v2 keeps it;
- the seal, the block map and the exports section are each the right *shape*;
  §7.7 is about what the seal actually proves.

### 7.7 The seal is a MAC over a header field

The field format seals a package with Ascon-128-MAC over a 16-byte prefix, with a
nonce derived from the display name:

```
  key   'KERN-KRX-SEAL-V2'   (16 B, in the binary, in the tree)
  nonce title[0:16] padded
  aad   'KRX-SEAL-V1'
  msg   version|alg|flags|cap_mask|payload_crc32|min_abi|exec_type|profile
```

Two things follow, and both were measured rather than argued:

1. **It is a MAC with a shared key, not a signature.** Anyone with the tree has
   the key. It buys accident protection (a truncated or hand-edited file is
   refused) and buys nothing against an adversary. Calling it a seal in a spec
   with a "security" section is the kind of claim this project exists to avoid.
2. **It covers a number, not the bytes.** `payload_crc32` is in the MAC'd prefix,
   and the loader's payload check is the only thing tying that number to the
   payload — and it is compiled out for paged packages (§7.4). Measured: a patched
   paged payload **verifies against its original seal**. The prefix is also 16
   bytes and contains no length, so a seal over a 512-byte payload and a seal over
   a 512 KiB payload are the same 32 bytes plus a CRC.

And there is no freshness. The covered fields are `version`, `alg`, `flags`,
`cap_mask`, `payload_crc32`, `min_abi`, `exec_type`, `profile`. Absent: a
generation counter, an issue date, an expiry, a key id, an image digest, a
content digest. A device cannot tell last month's signed release from this
month's, and a downgrade to a package with a known-bad version is a supported
operation of the format.

**The seal and the field it is signed over drift apart.** `profile` is one of the
eight MAC'd fields, and it is written from the *packer's* option
(`--runtime`, default `resident` → `0x10`). The execution section's
"reserved[0]" slot carries the same profile for the *loader's* `detect()`. On a
real package built with `--runtime paged`, measured:

```
  seal covers profile 0x13;  the execution section stores 0x00
  seal verifies with the stored profile:  False
  seal verifies with the profile recomputed from the preamble:  True
```

`detect()` is `if let Some(p) = exec.profile() { return p }` — a stored `0x00`
is `None`, so the preamble wins and the loader gets `0x13`. The model the loader
acts on and the model the seal signed are not the same model, and the field that
would have said so is named `reserved`.

**What v2 does about it.** The seal stays where it is (it is a real signature
slot); what changes is the covered set and the claim:

- cover `build_id` and every content entry's `length` and `encoding`, so the MAC
  is over the image and not over a header a forger can rewrite;
- carry a `generation` in the metadata section and refuse a package whose
  generation is below the last one admitted;
- have exactly one place where execution profile is decided — the target
  section — so there is no second copy for a seal to disagree with;
- name the key id, so rotating the key is a field and not a fork;
- state, in one line, that the seal protects against accident and that
  authenticity of third-party packages needs a key the vendor does not hold.

---

## 8. Migration, naming, and what is not done

### 8.1 v1 → v2 for an existing file

`impl/krx/container.py::pack_v2` takes a parsed v1 package and emits v2, and
`probe.py` checks the round trip. Sizes, measured:

| code | blocks | v1 file | v1 header | new file | new header |
|---|---|---|---|---|---|
| 512 B | 1 | 704 B | 192 B | 688 B | 124 B |
| 512 B | 4 | 704 B | 192 B | 724 B | 160 B |
| 512 B | 8 | 704 B | 192 B | 772 B | 208 B |
| 2048 B | 1 | 2240 B | 192 B | 2224 B | 124 B |
| 2048 B | 8 | 2240 B | 192 B | 2308 B | 208 B |
| 8192 B | 1 | 8384 B | 192 B | 8368 B | 124 B |
| 8192 B | 8 | 8384 B | 192 B | 8452 B | 208 B |

The smaller file is **16 B smaller** at one block and **68 B larger** at eight,
and the honest reason is that the header got bigger on purpose: +36 bytes of
header (seal, generation, key id, payload CRC as its own field, metadata length,
entry, a second CRC) against −48 bytes of directory (80 × 12 instead of 71 × 14).
What those 36 bytes buy is the whole of §2.2 and §2.7 — three independent checks,
a freshness counter, a typed metadata blob and eleven distinct errors instead of
one.

If the size is what matters for a given package, `meta_len = 0` and a zeroed
MAC shrink the header by nothing (they are fixed fields) — the recovery is
`F_LAZY` and compression, not a smaller header. This is a deliberate trade,
stated so that nobody has to infer it: **the integrity data is not optional, and
it is not where bytes are saved.**

For a package with settings the difference is not small:

```
  settings.pkg   3052 B file, 1004 B header  ->  2211 B file, 112 B header
```

A loader may read both formats, and the first four bytes say which: v1 begins
`C0 DE 01 FE`, v2 begins `KRX2`. A four-byte compare decides it — which is the
argument for changing the magic at all rather than bumping a version byte inside
v1's preamble. v1's `format_version` sits at offset 4, *after* the magic, and §7.3
shows a loader accepting a rewritten one; a discriminator that is read after the
decision is not a discriminator. v2 puts the version in the bytes that are
compared.

### 8.2 Naming

The rename is one word: `KRX` → `ABI` where the document means the contract, and
`KRX` where it means the file. `specs/KRX.md` becomes this file; `SPECS-STATUS.md`
and `research/12-KERN-AUDIT.md` are updated with it in the same commit.

`.pkg` stays `.pkg`. `krx.toml`, `krx_native`, `krx_paged`, `krx_ops.h`,
`KrxHeader` in prose, `xbl` for the bootloader image: unchanged. Renaming a
working artifact for consistency is a net loss, and the `x` is honest.

### 8.3 Not done

- **No C header shipped from this document.** kern's `sdk/c/krx_ops.h` is generated
  from `src/abi/` and remains authoritative. `impl/krx/` is a reader, not a
  generator.
- **No bytecode instruction set.** B0 is named, its admission rule is computed
  (§6.1), and the interpreter is out of scope. v1 said the same and meant it.
- **No relocation table format for N1.** v1 has a delta stream in kern
  (`reloc.rs`, escape codes at 1 and 3 bytes); this document specifies the
  obligation (§6.4) and not the encoding.
- **No cross-ISA corpus.** The platform table (§6.2) is a *contract* about what a
  platform must declare, verified only in the arithmetic sense: the class
  derivations and costs are computed, and no second implementation has run a
  package from this document on a second ISA yet.
- **No streaming asset store.** The directory can *name* a sibling stream and a
  `storage` handle; the format that a sibling stream itself uses is not specified
  here.
- **The transport metadata has a planner and not a loader.** `transport.py` turns
  `dma`/`window`/`latency`/`pin`/`lock` into a plan with a computed cost, and
  `impl/run_tests.sh` group 33 pins that plan — but no kernel in the field reads
  the fields, so on a real device `F_PINNED` is still the only hint with an
  effect. The plan is the specification of what a loader *should* do, not
  evidence that one does it.
- **`window` is honoured only up to the break-even gap.** A package may declare
  4 KiB; the loader clamps to 32 B and says so. Declaring more costs it nothing
  and buys it nothing, which is a smaller failure than a silent over-fetch but is
  still a declaration whose value is advisory.
- **`seal_alg = 1` (Ed25519) is named and not implemented.** The field exists so
  that a signature is a value rather than a second format; the verification path
  does not. A reader that meets one answers `Unsupported`, which is the correct
  answer and not a defect — but it is not verification.
- **The keyed MAC path is exercised, not shipped.** `read(..., key=...)` verifies
  an Ascon MAC and catches a re-sealed edit (measured, probe 20); no key
  distribution, no trusted-key store and no floor-generation policy is specified
  here. `SECURITY.md` owns that and does not yet cover packages.
- **A descriptor *chain* cannot be validated.** `DmaSubmit` range-checks the
  chain's own bytes and not the buffers it names; §3.6 states the fix and it is a
  seventh `Sig` kind, not a patch.
- **No answer for a closed-firmware radio.** 46 of the tracker's 97 targets will
  not load an app, and the format cannot change that. What it can do is not
  pretend those radios are a specification problem: §6.5 separates "the format
  does not fit" from "the vendor does not permit it", and only the first is ours.
- **A role is declared, not enforced.** §5.0 has ten roles, a computed boot plan
  and four admission refusals — and no kernel in the field implements any of it.
  The one thing a device does today is the extension it was installed under. Until
  a loader reads `role`, a daemon is still a `.dmn` filename.
- **Interfaces are declared, not bound.** A package can say it publishes
  `0x0200 v1.3` and admission will check it, but nothing connects a declared
  interface to the vtable the package actually registers at run time: the two can
  disagree, and only a runtime check would catch it. The declaration makes the
  disagreement *findable* — not impossible.
- **The four refusals are not the whole admission story.** There is no quota
  (how many daemons a device admits), no priority inversion check between a
  `driver` and an `orchestrator`, and no thermal or memory budget across the set.
  §5.0.2 refuses what is *unsatisfiable*, not what is *unwise*.
- **A metadata package cannot be signed on its own.** It is covered by
  `header_crc32` (structure) and by the seal (authenticity), so the two properties
  a field needs are both present — but there is no way to say "this field came
  from the vendor, that one from a local tool", because one MAC covers the header
  as a unit. Per-field provenance is what `F_PROVENANCE` names and nothing
  produces: the field exists for a signature over a sub-package, and §3.1 has no
  way to express a signature narrower than the file.
- **No install-wear budget in the loader.** §6.5 computes 66 installs of a
  300 KiB app to one sector's rated life; nothing in the format records how many
  times a package has been installed, so nothing can warn. The wear ledger exists
  in `FILESYSTEM.md`; wiring a package install into it is not done.
- **`fleet.py`'s family map is 15 families for 84 brands.** The mapping is a
  claim about whose board a radio is, and it has one `unknown` in it (Triaxon)
  that is left unknown rather than guessed. A wrong family is a wrong package
  class.
