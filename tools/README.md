<div align="center">

<img src="../dock/assets/icons/org.kernos.Dock.svg" alt="Kern Tools" width="72" height="72" />

# Kern Developer Tools

**Zero-dependency host CLI, build & size ratchet engine, ABI verifier, KRX/KFW packers, WebDAV flash mounter, and high-volume fuzzing & verification suite.**

[![CLI](https://img.shields.io/badge/CLI-.%2Fkern%20%7C%20kern.cmd-1f6feb)](#core-cli--verification)
[![Python](https://img.shields.io/badge/Python-Stdlib%20Zero--Dep-3776ab?logo=python&logoColor=white)](#build-abi--static-analysis)
[![Fuzz](https://img.shields.io/badge/Verify-.%2Fkern%20verify%20--suite%20fuzz-22c55e)](#core-cli--verification)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#core-cli--verification">CLI &amp; Verify</a> ·
  <a href="#build-abi--static-analysis">Build &amp; Analysis</a> ·
  <a href="#packaging--assets">Packaging</a> ·
  <a href="#serial-mounting--flashing">Serial &amp; Mount</a> ·
  <a href="#emulation--integration-tests">Emulation Tests</a>
</sub>

</div>

---

## Overview

Every developer workflow in Kern is unified behind the cross-platform `./kern` (Linux/macOS) and `kern.cmd` (Windows) CLI (`./kern help`). All host tools share [`cli_ui.py`](cli_ui.py) for consistent `NO_COLOR`/`FORCE_COLOR`/TTY handling, aligned tables, and clean POSIX exit codes.

```bash
./kern check                  # Zero-warning Cortex-M0+ release syntax/type check
./kern build                  # Release firmware + .kfw container + bootloader payload
./kern size                   # Flash & SRAM section breakdown + ceiling ratchet
./kern verify                 # Run arch, unit, emu, and budget suites
./kern verify --suite fuzz    # High-volume release adversarial fuzzing (KernFS, RigWire, RF, Calib)
./kern bloat audit            # ELF symbol, stack, rodata & monomorphization audit
```

---

## Core CLI & Verification

| Tool | Command / Path | Purpose |
|---|---|---|
| **Dispatcher** | [`kern_cli.py`](kern_cli.py) | Cross-platform `./kern` & `kern.cmd` command router with grouped help and `--version` |
| **CLI Foundation** | [`cli_ui.py`](cli_ui.py) | Zero-dependency ANSI/VT100 formatting, aligned tables, progress bars, and `cargo_env()` |
| **Verification Runner** | [`verify/`](verify/) (`runner.py`, `suites.py`) | Modular `./kern verify` runner (`arch`, `unit`, `emu`, `budget`, `fuzz`, `sdk`) |
| **Invariant Checker** | [`check_firmware_invariants.py`](check_firmware_invariants.py) | Enforces `R-NO-CHIP-IN-KERNEL`, zero-heap rules, P0 retirement, TX-gate invariants, and Flash ceilings |
| **Board Validator** | [`check_boards.py`](check_boards.py) | Validates `src/board/*/board.toml` for GPIO collisions, DMA1 conflicts, and Flash fences |
| **SDK Verifier** | [`test_rigwire_sdk.py`](test_rigwire_sdk.py) | Cross-language RigWire v2, Ascon-128, and `.krx` compiler tests (Python, C89/C99/C++98, JS, Zig, Luau) |
| **Package Verifier** | [`test_packages.py`](test_packages.py) | End-to-end build and manifest verification for `packages/*` |

---

## Build, ABI & Static Analysis

| Tool | Script | Purpose |
|---|---|---|
| **Firmware Builder** | [`builder.py`](builder.py) | Backend for `./kern build`, `check`, `size`, `info`, `flash`; resolves `kern.toml` profiles (`UV-K1`, `UV-K5v3`, `UV-K10Pro`) |
| **ABI Header Sync** | `./kern abi [--check]` | Runs `src/abi` `abigen` to generate/verify [`sdk/c/krx_ops.h`](../sdk/c/krx_ops.h) |
| **Flash Bloat Audit** | [`bloat.py`](bloat.py) | ELF symbol, section, rodata, and baseline-diff analyzer (`./kern bloat`) |
| **Stack Analyzer** | [`stackcheck.py`](stackcheck.py) | Static Cortex-M0+ call-graph stack depth verifier (`./kern stack`) against 16 KiB SRAM |
| **Arch Smell Linter** | [`archlint.py`](archlint.py) | Static architectural scanner (`./kern lint`) for layer violations, division traps, and packed alignment |
| **CPU & Size Bench** | [`bench_cpu.py`](bench_cpu.py) | Reproducible Flash/SRAM telemetry and `kern-emu` boot/RigWire RTT benchmark (`--json`) |
| **Release Packager** | [`release.py`](release.py) | Automated `.kfw` release bundling and checksum generation |

---

## Packaging & Assets

| Tool | Script | Purpose |
|---|---|---|
| **`.kfw` Container** | [`kfw.py`](kfw.py) | `.kfw` v1.0 packer, verifier, and signer (`Ascon-Hash256`, `Ascon-AEAD128`, post-quantum `LMS-Ascon`, Solid `ARMTHUMB+LZMA2`) |
| **Package Builder** | [`pkg.py`](pkg.py) + [`pack_krx.py`](pack_krx.py) | Compiles and validates `.krx` / `.mod` binaries from `krx.toml` manifests against `sdk/krx.ld` and `sdk/c/krx_ops.h` |
| **Luau AOT Compiler** | [`luau_krx.py`](luau_krx.py) | Zero-VM `--!strict` Luau-to-Thumb-1 AOT compiler targeting ABI v5 |
| **Media & Splash** | [`pack_media.py`](pack_media.py), [`png_to_splash.py`](png_to_splash.py) | Builds icon/font/locale packs and converts PNGs to 128×64 1-bit `.img` / PackBits `.rle` |
| **Stock BL Packer** | [`pack.py`](pack.py) | Quansheng Stock Bootloader XOR obfuscator emitting `target/firmware_packed.bin` |

---

## Serial, Mounting & Flashing

| Tool | Script | Purpose |
|---|---|---|
| **RigWire v2 CLI** | [`rigwire.py`](rigwire.py) | COBS-framed binary client (`./kern wire`) for KernFS I/O, sideloading, memory peeks, and telemetry |
| **WebDAV Mounter** | [`kernfs_mount.py`](kernfs_mount.py) | Zero-driver localhost WebDAV Class 2 drive (`./kern mount`) for Linux, macOS, and Windows with `/sys/*` protection and pre-write validation |
| **Serial Flasher** | [`flasher.py`](flasher.py) | Stock Bootloader flashing utility (`./kern flash`) |
| **Provisioner** | [`provision.py`](provision.py) | Batch-provisions core packages and media assets over RigWire |

---

## Emulation & Integration Tests

| Tool | Script | Purpose |
|---|---|---|
| **Silicon Twin CLI** | [`emu.py`](emu.py) | Python controller for [`../emu/`](../emu/README.md) (`./kern emu`): headless boot, keypad injection, PNG capture, PTY RigWire |
| **Boot & UI Suite** | [`test_kern_emulator.py`](test_kern_emulator.py) | Headless `kern-emu` verification of boot, navigation, app lifecycle, and LCD output |
| **Wire-over-Emu Suite** | [`test_wire_emu.py`](test_wire_emu.py) | Headless RigWire v2 protocol tests over virtualized `kern-emu` serial |

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../dock/README.md">Kern Dock</a> · <a href="../emu/README.md">kern-emu</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a></sub>
</div>
