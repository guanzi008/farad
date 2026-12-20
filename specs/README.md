<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Lattice Initiative Specifications" width="72" height="72" />

# Lattice Initiative — Technical Specifications

**Zero-padding, machine-verified binary formats, hardware contracts, and wire protocols for resource-constrained amateur radio transceivers.**

[![Specs](https://img.shields.io/badge/Specifications-20%20Normative%20Docs-1f6feb)](#specification-index)
[![License](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-22c55e)](LICENSE)
[![Floor](https://img.shields.io/badge/Min%20MCU%20Floor-113%20B%20%285.5%25%20of%202%20KB%29-0091bd)](#design-invariants)
[![Verify](https://img.shields.io/badge/Verify-.%2Ffarad%20verify%20--suite%20specs-dea584)](#conformance--verification)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#design-invariants">Design Invariants</a> ·
  <a href="#specification-index">Specification Index</a> ·
  <a href="#conformance--verification">Conformance</a> ·
  <a href="#proposing-a-change">Proposals</a> ·
  <a href="LICENSE">License</a>
</sub>

</div>

---

## Scope & Audience

These documents describe **formats and contracts, not a product**. They are written for
anyone who reads or writes radio-firmware bytes: alternative firmwares, bootloaders,
codeplug editors (CPS), CHIRP-style drivers, web flashers, emulators, and test rigs.

- **Farad is one implementation, not the definition.** Farad is the reference consumer the
  specs were measured against, and its source is a worked example of every format here, but
  no normative rule depends on Farad code, Farad naming, or Farad hardware choices.
- **No product names in formats.** Format identifiers, extensions, and field names describe
  what the bytes *are* (`STOW`, `.cairn`, `.xfw`), never who shipped them. Historical wire
  constants already present on deployed radios (for example the `KERN` origin tag noted in
  [`ABI.md`](ABI.md)) are frozen as bytes, not as naming precedent.
- **Hardware enters as data.** A new MCU, RF chip, or display is a new board descriptor
  ([`BOARD.md`](BOARD.md)), not a new spec revision.

---

## Versioning

- **Identity lives in the header.** Every container begins with a format identifier (FourCC
  or equivalent), a version, and a length. Readers decide by content, never by file name or
  extension; extensions are a convenience for humans and file pickers.
- **Additive by default.** New fields arrive as new TLV keys, descriptors, or record types
  that old readers skip by length. Readers must preserve unknown keys they do not understand
  when rewriting a file ([`SETTINGS.md`](SETTINGS.md)).
- **Breaking changes bump the header version**, and a reader that sees a version it does not
  support must refuse explicitly rather than guess (`Unsupported != Ok`, [`BOOT.md`](BOOT.md)).
- **Spec documents are not versioned by file name.** History lives in git; a document always
  describes the current normative version and records superseded layouts in its own text.

---

## Conformance Levels

Adoption must be possible on the smallest part. Each specification states its own minimum
conformant subset; the boot chain defines the reference ladder
([`BOOT.md` §13](BOOT.md)), which other specs follow in spirit:

| Level | Name | Meaning |
|---|---|---|
| 0 | `ReadOnly` | Can identify, read, and report the format; refuses everything else cleanly |
| 1 | `InPlace` | Can write and update in place with integrity checks and resume |
| 2 | `AB` | Adds redundancy and rollback (two copies, alternating commits) |
| 3 | `Multi` | Adds N-way selection, golden images, and self-test paths |

Levels are **derived from device geometry, not declared**: a host reads the capability from
the device before transferring data, so "this radio cannot do that" is answered in bytes,
not after a failed transfer.

---

## Adopting a Spec in Another Firmware

1. **Start with reading.** Implement the Level-0 reader and run it against the vectors in
   [`impl/`](impl/) and [`schemas/`](schemas/). Reading is cheap and immediately makes your
   firmware interoperable with existing tooling.
2. **Map, don't rename.** Keep your internal structures; add an import/export layer to the
   canonical record layout. The specs define bytes on the wire and on flash, not your RAM.
3. **Declare your board as data.** Describe pins, buses, RF chains, and calibration fences in
   a board descriptor rather than forking a spec.
4. **Run the conformance suite** (below) and report the level you reach. Partial conformance
   stated honestly is more useful to users than an unqualified claim.

---

## Design Invariants

Every specification in `specs/` is dual-licensed under **`MIT OR Apache-2.0`** ([LICENSE](LICENSE)) so any firmware, bootloader, or host tool can implement it without license friction, and obeys four hard engineering rules:

1. **Zero `reserved` bytes or padding holes** — Formats are identified by header format ID + version + length, never filename suffixes. Extensibility uses explicit descriptors and TLV rules.
2. **Divisionless, small-MCU floor** — Power-of-two record strides (`offset = header + (index << N)`) and compact headers (`17 B` empty asset bundle, `20 B` CRC-sealed boot slot, `113 B` Level-0 device floor).
3. **Hardware-neutral rules** — No normative rule hardcodes a chip, pin, or vendor. Boards supply geometry, clock-spur beat-shift points, bus slew/pull mandates, and calibration write-protect fences as data (`BOARD.md`).
4. **Executable truth** — Reference codecs and conformance harnesses live alongside the specs in [`impl/`](impl/); prose that disagrees with code is a bug.

---

## Specification Index

### Layer 1 · Hardware, Storage & Security

| Spec | Format / Ext | Scope |
|---|---|---|
| [`BOARD.md`](BOARD.md) | `BRD1` (`.brd`, `.pin`) | Declarative board & HAL descriptor: pins, DMA, RF chains, clock-spur beat-shift, bus slew/mux, and calibration write-protect fences |
| [`FILESYSTEM.md`](FILESYSTEM.md) | `STOW` | Crash-consistent NOR/RAM/AppendOnly filesystem with mandatory 4-state NOR lifecycle (`0xFF FREE → 0x7F WRITING → 0x3F COMMITTED → 0x00 OBSOLETE`) |
| [`CALIBRATION.md`](CALIBRATION.md) | `TRIM` (`.trim`) | Measurement-based RF/battery/squelch calibration, multi-revision PCB curves, `VREFINT` fallback, and IQR `Auto-SQL` self-trim |
| [`SECURITY.md`](SECURITY.md) | Envelope keys | Versioned, length-prefixed, aligned cryptographic key containers (`Ascon-128` / `Ascon-Hash256` / `LMS-Ascon`) |

### Layer 2 · Codeplugs, Signals & UI Data

| Spec | Format / Ext | Scope |
|---|---|---|
| [`CAIRN.md`](CAIRN.md) | `.cairn` | Self-describing $O(1)$ power-of-two record table readable in `< 400 B` RAM with lossless CHIRP CSV interop |
| [`CODEPLUG.md`](CODEPLUG.md) | `.cairn` | Canonical channel, zone, contact, bandplan, and scan-list schemas |
| [`MODULATION.md`](MODULATION.md) | 9–28 B ITU | Self-describing ITU emission designator + TX parameters (enables safe store/sort/copy of unknown digital modes) |
| [`LOOKUP.md`](LOOKUP.md) | `.idx` | Budgeted compact index for 300,000+ DMR/callsign records on 128 KB flash devices |
| [`SETTINGS.md`](SETTINGS.md) | `.cfg` | 24-bit keyed TLV configuration files that preserve unknown keys across firmware versions |
| [`AUDIO.md`](AUDIO.md) | `.aud`, `.ton` | Fixed-frame sampled audio clips and frequency/duration tone sequences |
| [`ASSETS.md`](ASSETS.md) | `.ast` | Adaptive asset bundle (`17 B` empty floor) packing fonts, icons, languages, tones, and palettes atomically |
| [`FONT.md`](FONT.md) | `.fnt` | Bitmap and two-plane fill+contour digit glyph packs (for high-contrast VFO skins) |
| [`SYMBOL.md`](SYMBOL.md) | `.icn` | 1-bit & multi-palette symbol bitmaps with optical center, scaling, and RTL mirror metadata |
| [`COLOR.md`](COLOR.md) | `.pal` | Monochrome and RGB444/RGB565 display theme palettes |
| [`LANG.md`](LANG.md) | `.lang` | FNV-1a 32-bit keyed, front-coded UTF-8 localization tables |

### Layer 3 · Delivery, Wire & Boot

| Spec | Format / Ext | Scope |
|---|---|---|
| [`RIGWIRE.md`](RIGWIRE.md) | `RigWire` | Binary host link over USB-CDC, UART, WebSerial, WebBLE & TCP: hardware-bound CSPRNG session auth, resumable delta sync, and ephemeral RAM live state |
| [`BACKPLANE.md`](BACKPLANE.md) | `XFW2` (`.xfw`) | Multi-board signed firmware release container + browser flasher manifest |
| [`BOOT.md`](BOOT.md) | `.xbl` | 7-ISA boot validation (`Unsupported != Ok`), positive-probe format detection (no silent fallback), conformance levels `0..3`, and `20 B` CRC-sealed `ImageSlot` |

### Layer 4 · Syscall ABI & Package Runtime

| Spec | Format / Ext | Scope |
|---|---|---|
| [`ABI.md`](ABI.md) | `.pkg` | Unified syscall contract & executable container: 37 dense opcodes, typed metadata atoms, multi-ISA (`Thumb-1` base + opt-in `Thumb-2`/`RV32`), and `32 B` DMA fetch plans |
| [`RUNTIME.md`](RUNTIME.md) | 10 roles | Package execution profiles (`driver`, `daemon`, `service`, `middleware`, `orchestrator`, `job`, `app`, `tool`, `extension`, `agent`) and pre-boot stack/dependency admission |

---

## Conformance & Verification

```bash
# Run Lattice Initiative conformance & 17-dump hardware calibration checks (Groups 50-54)
./farad verify --suite specs

# Run high-volume adversarial release fuzzing (NOR power-cut, RigWire COBS, RF, Calib)
./farad verify --suite fuzz

# Validate all declarative board descriptors (UV-K1, UV-K10 Pro, TK11)
python3 tools/check_boards.py
```

Reference implementations live in [`impl/`](impl/) (Python codecs and harnesses per format)
and machine-readable schemas plus test vectors in [`schemas/`](schemas/). A conformance claim
names the spec, the level reached, and the vector set it was tested against.

---

## Proposing a Change

Specifications evolve through the same review as code, with a higher bar for evidence:

1. **Open an issue** describing the problem from a user's or implementer's point of view —
   what cannot be expressed, measured cost on a real part, and which firmwares are affected.
2. **Draft PR to `specs/`** containing the normative text, a reference codec or harness change
   in [`impl/`](impl/), and at least one positive and one negative test vector.
3. **Review** checks the invariants above: no padding holes, power-of-two strides, no
   hardware or product names in normative rules, explicit refusal of unknown versions, and a
   measured RAM/flash floor.
4. **Merge** only when prose and reference code agree. Prose that disagrees with code is a
   bug in one of them, and the PR must say which.

Implementers outside Farad are explicitly invited to propose changes; a format that only one
firmware can use has failed its purpose.

---

## Pending Companion Documents

Some specifications reference companion documents that are not yet written. Until they land,
the links resolve to this index and the referencing spec is authoritative for its own rules:

| Referenced as | Referenced from | Intended scope |
|---|---|---|
| `IDENTITY.md` | [`CAIRN.md`](CAIRN.md), [`CODEPLUG.md`](CODEPLUG.md) | Typed, variable-length contact identity (callsign, DMR ID, digital address) and deduplication rules |
| `NAMING.md` | [`ABI.md`](ABI.md), [`FILESYSTEM.md`](FILESYSTEM.md) | Naming rules for formats and the list of frozen historical wire constants |
| `FARAD-COMPAT.md` | [`SYMBOL.md`](SYMBOL.md) | Mapping of formats shipped by the Farad reference firmware onto these specs |

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · See also <a href="../dock/README.md">Farad Dock</a> · <a href="../emu/README.md">farad-emu</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
