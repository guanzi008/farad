<div align="center">

<img src="../dock/assets/icons/org.kernos.Dock.svg" alt="Lattice Initiative Specifications" width="72" height="72" />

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
  <a href="LICENSE">License</a>
</sub>

</div>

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

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · See also <a href="../dock/README.md">Farad Dock</a> · <a href="../emu/README.md">farad-emu</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
