<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Farad Tools" width="72" height="72" />

# Farad Developer Tools

**Zero-dependency host CLI, build & size ratchet engine, ABI verifier, KRX/XFW packers, WebDAV flash mounter, and high-volume fuzzing & verification suite.**

[![CLI](https://img.shields.io/badge/CLI-.%2Ffarad%20%7C%20farad.cmd-1f6feb)](#core-cli--verification)
[![Python](https://img.shields.io/badge/Python-Stdlib%20Zero--Dep-3776ab?logo=python&logoColor=white)](#build-abi--static-analysis)
[![Fuzz](https://img.shields.io/badge/Verify-.%2Ffarad%20verify%20--suite%20fuzz-22c55e)](#core-cli--verification)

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

Every developer workflow in Farad is unified behind the cross-platform `./farad` (Linux/macOS) and `farad.cmd` (Windows) CLI (`./farad help`). All host tools share [`cli_ui.py`](cli_ui.py) for consistent `NO_COLOR`/`FORCE_COLOR`/TTY handling, aligned tables, and clean POSIX exit codes.

```bash
./farad check                  # Zero-warning Cortex-M0+ release syntax/type check
./farad build                  # Release firmware + .xfw container + bootloader payload
./farad size                   # Flash & SRAM section breakdown + ceiling ratchet
./farad verify                 # Run arch, unit, emu, and budget suites
./farad verify --suite fuzz    # High-volume release adversarial fuzzing (KernFS, RigWire, RF, Calib)
./farad bloat audit            # ELF symbol, stack, rodata & monomorphization audit
```

---

## Command Reference

| Command | Aliases | Description |
|---|---|---|
| `./farad build` | *(default)* | Build release firmware, emit packed bootloader binary, verify Flash/SRAM budgets |
| `./farad check` | | Fast syntax and type check (`--deny-warnings`) |
| `./farad size` | | Detailed Flash and SRAM section breakdown |
| `./farad info` | `dry-run` | Show target MCU, active feature gates, and resolved memory budgets |
| `./farad flash` | | Build and flash firmware over serial bootloader |
| `./farad clean` / `distclean` | | Clean Cargo target (`distclean` also cleans package &amp; Dock build caches) |
| `./farad test` | | Run native host unit tests across all workspace crates |
| `./farad fmt` | `format` | Format all Rust code with `rustfmt` |
| `./farad lint` | | Run heuristic architectural linter (`tools/archlint.py`) |
| `./farad bloat` | | Run ELF symbol, stack, rodata, and monomorphization analyzer (`tools/bloat.py`) |
| `./farad disasm` | | Disassemble compiled Cortex-M0+ release binary |
| `./farad dock` | | Launch Farad Dock desktop companion |
| `./farad wire` | `monitor` | RigWire serial host tool and file transfer CLI |
| `./farad provision` | | Provision `.pkg` / `.mod` package bundles over RigWire |
| `./farad mount` | | Mount radio KernFS natively on Linux, macOS, and Windows via WebDAV |
| `./farad ports` | `devices` | List active USB and serial radio ports (`--all`, `--json`) |
| `./farad emu` | | Launch QEMU hardware emulator and Web UI |
| `./farad pkg` | `packages` | Build or list KRX packages (`--list`, `--json`) |
| `./farad abi` | | Regenerate or verify `sdk/c/krx_ops.h` from `src/abi` (`--check`) |
| `./farad xfw` | | Pack, inspect, verify, sign, or extract `.xfw` v1.0 containers |
| `./farad media` | | Compile and inspect `.icn`, `.fnt`, and `.lng` binary packs |
| `./farad doctor` | | Check Rust, ARM GCC, Python, GTK4, and OS mount prerequisites (`--json`) |

<details>
<summary>Declarative feature gates in <code>farad.toml</code> (disabled features cost 0 bytes of Flash)</summary>

- **hardware**: `radio` (BK4829), `fm_radio` (BK1080), `uart`, `usb`, `usb_cdc`, `wire` (RigWire), `usb_msc`, `usb_msc_fat`
- **storage_security**: `filesystem` (KernFS), `secure_fs` (Ascon-128), `passcode` (boot PIN KDF), `app_hibernation`
- **runtime**: `krx_native` (resident SRAM PIC), `krx_paged` (demand-paged window cache)
- **provisioning**: `provision_apps`, `provision_rogers`, `extra_rogers`, `boot_assets`, `boot_jingle`
- **display**: `animations` (60–90 Hz kinetic transitions), `grayscale` (2-bit 4-level temporal FRC)
- **diagnostics**: `overclock_72mhz`, `settings_info`, `settings_calib`, `settings_debug`
- **bootloader**: `dfu` (compiled-in fallback when `/apps/dfu.mod` is not provisioned)

</details>

---

## Release Container (`.xfw`)

Binary container for firmware images, multi-target bundles, and verified KernFS snapshots:
- 3 core structures: `XfwHeader` (64 B), `XfwPart` (32 B), `XfwTlv` (4 B).
- 100% Ascon cryptography (`Ascon-Hash256`, `Ascon-AEAD128`, `Ascon-128-MAC`, post-quantum `LMS-Ascon`), bit-exact with `src/crypto/src/ascon.rs`.
- Solid `ARMTHUMB+LZMA2` compression plus MCU-streamable `None` and `PackBits RLE` codecs.
- Pre-flash validation: target matching, bootloader &amp; QS-1 calibration page address fences, ARMv6-M vector checks, KRX-ABI bounds, KernFS path-traversal guards, and monotonic `sec_cnt` anti-rollback.

The normative container format is [`specs/BACKPLANE.md`](../specs/BACKPLANE.md).

---

## Core CLI & Verification

| Tool | Command / Path | Purpose |
|---|---|---|
| **Dispatcher** | [`farad_cli.py`](farad_cli.py) | Cross-platform `./farad` & `farad.cmd` command router with grouped help and `--version` |
| **CLI Foundation** | [`cli_ui.py`](cli_ui.py) | Zero-dependency ANSI/VT100 formatting, aligned tables, progress bars, and `cargo_env()` |
| **Verification Runner** | [`verify/`](verify/) (`runner.py`, `suites.py`) | Modular `./farad verify` runner (`arch`, `unit`, `emu`, `budget`, `fuzz`, `sdk`) |
| **Invariant Checker** | [`check_firmware_invariants.py`](check_firmware_invariants.py) | Enforces `R-NO-CHIP-IN-KERNEL`, zero-heap rules, P0 retirement, TX-gate invariants, and Flash ceilings |
| **Board Validator** | [`check_boards.py`](check_boards.py) | Validates `src/board/*/board.toml` for GPIO collisions, DMA1 conflicts, and Flash fences |
| **SDK Verifier** | [`test_rigwire_sdk.py`](test_rigwire_sdk.py) | Cross-language RigWire v2, Ascon-128, and `.pkg` compiler tests (Python, C89/C99/C++98, JS, Zig, Luau) |
| **Package Verifier** | [`test_packages.py`](test_packages.py) | End-to-end build and manifest verification for `packages/*` |

---

## Build, ABI & Static Analysis

| Tool | Script | Purpose |
|---|---|---|
| **Firmware Builder** | [`builder.py`](builder.py) | Backend for `./farad build`, `check`, `size`, `info`, `flash`; resolves `farad.toml` profiles (`UV-K1`, `UV-K5v3`, `UV-K10Pro`) |
| **ABI Header Sync** | `./farad abi [--check]` | Runs `src/abi` `abigen` to generate/verify [`sdk/c/krx_ops.h`](../sdk/c/krx_ops.h) |
| **Flash Bloat Audit** | [`bloat.py`](bloat.py) | ELF symbol, section, rodata, and baseline-diff analyzer (`./farad bloat`) |
| **Stack Analyzer** | [`stackcheck.py`](stackcheck.py) | Static Cortex-M0+ call-graph stack depth verifier (`./farad stack`) against 16 KiB SRAM |
| **Arch Smell Linter** | [`archlint.py`](archlint.py) | Static architectural scanner (`./farad lint`) for layer violations, division traps, and packed alignment |
| **CPU & Size Bench** | [`bench_cpu.py`](bench_cpu.py) | Reproducible Flash/SRAM telemetry and `farad-emu` boot/RigWire RTT benchmark (`--json`) |
| **Release Packager** | [`release.py`](release.py) | Automated `.xfw` release bundling and checksum generation |

---

## Packaging & Assets

| Tool | Script | Purpose |
|---|---|---|
| **`.xfw` Container** | [`xfw.py`](xfw.py) | `.xfw` v1.0 packer, verifier, and signer (`Ascon-Hash256`, `Ascon-AEAD128`, post-quantum `LMS-Ascon`, Solid `ARMTHUMB+LZMA2`) |
| **Package Builder** | [`pkg.py`](pkg.py) + [`pack_krx.py`](pack_krx.py) | Compiles and validates `.pkg` / `.mod` binaries from `krx.toml` manifests against `sdk/krx.ld` and `sdk/c/krx_ops.h` |
| **Luau AOT Compiler** | [`luau_krx.py`](luau_krx.py) | Zero-VM `--!strict` Luau-to-Thumb-1 AOT compiler targeting ABI v5 |
| **Media & Splash** | [`pack_media.py`](pack_media.py), [`png_to_splash.py`](png_to_splash.py) | Builds icon/font/locale packs and converts PNGs to 128×64 1-bit `.img` / PackBits `.rle` |
| **Stock BL Packer** | [`pack.py`](pack.py) | Quansheng Stock Bootloader XOR obfuscator emitting `target/firmware_packed.bin` |

---

## Serial, Mounting & Flashing

| Tool | Script | Purpose |
|---|---|---|
| **RigWire v2 CLI** | [`rigwire.py`](rigwire.py) | COBS-framed binary client (`./farad wire`) for KernFS I/O, sideloading, memory peeks, and telemetry |
| **WebDAV Mounter** | [`kernfs_mount.py`](kernfs_mount.py) | Zero-driver localhost WebDAV Class 2 drive (`./farad mount`) for Linux, macOS, and Windows with `/sys/*` protection and pre-write validation |
| **Serial Flasher** | [`flasher.py`](flasher.py) | Stock Bootloader flashing utility (`./farad flash`) |
| **Provisioner** | [`provision.py`](provision.py) | Batch-provisions core packages and media assets over RigWire |

---

## Emulation & Integration Tests

| Tool | Script | Purpose |
|---|---|---|
| **Silicon Twin CLI** | [`emu.py`](emu.py) | Python controller for [`../emu/`](../emu/README.md) (`./farad emu`): headless boot, keypad injection, PNG capture, PTY RigWire |
| **Boot & UI Suite** | [`test_emulator.py`](test_emulator.py) | Headless `farad-emu` verification of boot, navigation, app lifecycle, and LCD output |
| **Wire-over-Emu Suite** | [`test_wire_emu.py`](test_wire_emu.py) | Headless RigWire v2 protocol tests over virtualized `farad-emu` serial |

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../dock/README.md">Farad Dock</a> · <a href="../emu/README.md">farad-emu</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a></sub>
</div>
