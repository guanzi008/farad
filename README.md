<div align="center">

<img src="dock/assets/icons/org.farad.Dock.svg" alt="Farad" width="84" height="84" />

# Farad

**An open microkernel firmware and platform for small handheld transceivers.**

[![CI](https://img.shields.io/github/actions/workflow/status/qshosfw/farad/ci.yml?logo=githubactions&logoColor=white&label=CI)](https://github.com/qshosfw/farad/actions/workflows/ci.yml)
[![Specs](https://img.shields.io/badge/Open%20Specs-MIT%20OR%20Apache--2.0-1f6feb)](specs/README.md)
[![Rust](https://img.shields.io/badge/Rust-no__std%20%C2%B7%20zero%20heap-dea584?logo=rust&logoColor=black)](src/README.md)
[![License](https://img.shields.io/badge/License-GPL--3.0--or--later-22c55e)](COPYING)
[![Ko-fi](https://img.shields.io/badge/Ko--fi-Support-ff5e5b?logo=ko-fi&logoColor=white)](https://ko-fi.com/qshosfw)

<sub>
  <a href="#overview">Overview</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#supported-hardware">Hardware</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#repository-layout">Layout</a> ·
  <a href="#open-standards">Open Standards</a> ·
  <a href="#documentation">Documentation</a> ·
  <a href="#contributing">Contributing</a>
</sub>

<br /><br />

<img src="media/screenshots/dock/dock_files_k1.png" alt="Farad Dock connected to a Quansheng UV-K1, browsing the radio filesystem" width="760" />

</div>

---

## Overview

Farad replaces the monolithic ROM of low-cost handheld radios with a layered system:

| Layer | Where | What it does |
|---|---|---|
| **Microkernel** | [`src/`](src/README.md) | A `#![no_std]`, zero-heap Rust kernel that fits in 128 KB of MCU flash: drivers, RF arbitration, compositor, power management, the KernFS filesystem, Ascon cryptography and the RigWire host link. |
| **Packages** | [`packages/`](packages/README.md) | The radio UI, settings, updaters and tools ship as relocatable `.pkg` apps and `.mod` modules on external SPI flash, calling the kernel through one capability-checked syscall gate. |
| **SDKs** | [`sdk/`](sdk/README.md) | Write packages in Rust, C, Zig or Luau; talk to a radio from C, Python, JavaScript or Java. |
| **Farad Dock** | [`dock/`](dock/README.md) | A GTK4 desktop companion: live screen mirror, keyboard bridge, file browser, native drive mount, flasher, backups and CHIRP import. |
| **Emulator** | [`emu/`](emu/README.md) | `farad-emu`, an ARMv6-M + PY32F071 silicon twin for running firmware and tests without hardware. |
| **Open standards** | [`specs/`](specs/README.md) | Firmware-neutral formats and protocols (codeplugs, release containers, boot, host link, packages) that any project may implement. |

Rules that hold across the codebase:

- **No heap.** Every buffer is static, arena-backed, or bounded with `heapless`.
- **Hardware stays behind traits.** Apps never touch registers; radio, display and storage go through kernel services.
- **Divisionless storage.** Records are power-of-two sized and sector-aligned, so a lookup is one shift.
- **Pay only for what you build.** Every subsystem is a Cargo feature, and a disabled feature costs zero bytes. Release flash may only go down (`flash_ceiling` in [`farad.toml`](farad.toml)).

---

## Screenshots

<table>
  <tr>
    <td align="center" width="25%"><img src="media/screenshots/vfo_dual_watch.png" alt="Dual VFO watch" width="200" /><br /><sub>Dual VFO &amp; S-meter</sub></td>
    <td align="center" width="25%"><img src="media/screenshots/app_launcher_grid.png" alt="App launcher" width="200" /><br /><sub>Launcher</sub></td>
    <td align="center" width="25%"><img src="packages/sys/sysinfo/screenshots/sysinfo_device.png" alt="System information" width="200" /><br /><sub>System info</sub></td>
    <td align="center" width="25%"><img src="packages/sys/dfu/screenshots/dfu_flashing.png" alt="DFU update in progress" width="200" /><br /><sub>On-device update</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="media/screenshots/i18n/settings_ja.png" alt="Japanese settings" width="200" /><br /><sub>Japanese</sub></td>
    <td align="center"><img src="media/screenshots/i18n/launcher_grid_ru.png" alt="Russian launcher" width="200" /><br /><sub>Russian</sub></td>
    <td align="center"><img src="media/screenshots/i18n/settings_el.png" alt="Greek settings" width="200" /><br /><sub>Greek</sub></td>
    <td align="center"><img src="media/screenshots/i18n/text_input_pl_guide.png" alt="Polish T9 input" width="200" /><br /><sub>T9 text input</sub></td>
  </tr>
</table>

More in [`media/`](media/README.md).

---

## Supported Hardware

| Device | MCU | Flash / SRAM | External flash | Status |
|---|---|---|---|---|
| Quansheng UV-K1 / UV-K1(8) | PY32F071xB (Cortex-M0+) | 128 KB / 16 KB | 2 MB | Primary |
| Quansheng UV-K5 v3 / UV-K6 | PY32F071xB (Cortex-M0+) | 128 KB / 16 KB | 2 MB | Supported |
| Quansheng UV-K10 Pro | PY32F071xB (Cortex-M0+) | 128 KB / 16 KB | 4 MB | Experimental |
| Quansheng TK11 | AP8048 (Cortex-M3) | 2 MB XIP | — | Board descriptor only |
| `farad-emu` | Emulated ARMv6-M | 128 KB / 16 KB | Virtual | Supported |

Boards are described declaratively in `src/board/*/board.toml` and validated by `tools/check_boards.py`. Adding a board means adding data and a BSP crate, not editing the kernel.

---

## Quick Start

Prerequisites: Rust (the pinned nightly in [`rust-toolchain.toml`](rust-toolchain.toml) is selected automatically), `arm-none-eabi-gcc` for packages, and Python 3.11+. `pyserial` enables hardware access; GTK4 + Libadwaita enable Farad Dock.

```bash
git clone https://github.com/qshosfw/farad.git
cd farad
./farad doctor          # check the toolchain (farad.cmd on Windows)

./farad check           # type check; must be warning-free
./farad test            # host unit tests
./farad build           # firmware .bin, packed bootloader image, .xfw release container
./farad pkg all         # build every package under packages/

./farad flash           # flash over the stock bootloader (hold PTT while powering on)
./farad provision --bundle core --port /dev/ttyACM0
./farad dock            # launch the desktop companion
```

No radio? Run everything against the emulator:

```bash
./farad emu
./farad dock -p tcp://127.0.0.1:4446
```

`./farad --help` lists every command; [`tools/README.md`](tools/README.md) describes the host tools behind them.

---

## Repository Layout

```text
farad/
├── farad, farad.cmd   Developer CLI (Linux/macOS, Windows)
├── farad.toml         Build targets, flash/SRAM budgets, feature gates
├── src/               Rust workspace: ABI, kernel, drivers, filesystem, graphics, BSPs, firmware
├── packages/          Installable apps (.pkg) and system modules (.mod)
├── sdk/               Package SDKs (Rust, C, Zig, Luau), host-link SDKs, open C headers
├── specs/             Open standards and their reference implementations
├── dock/              Farad Dock desktop companion (Python, GTK4)
├── emu/               farad-emu hardware emulator
├── tools/             CLI backends, packers, analyzers, verification suites
├── assets/            Fonts, icons and localization sources
├── media/             Screenshots and project imagery
└── keys/              Release-signing trust store (public keys only)
```

---

## Open Standards

Farad is one implementation of a set of open, firmware-neutral specifications. They are licensed **MIT OR Apache-2.0** so other firmware, bootloaders, programming software and web flashers can adopt them without adopting Farad.

| Area | Specifications |
|---|---|
| Hardware &amp; storage | [BOARD](specs/BOARD.md), [FILESYSTEM](specs/FILESYSTEM.md), [CALIBRATION](specs/CALIBRATION.md), [SECURITY](specs/SECURITY.md) |
| Data &amp; UI | [CAIRN](specs/CAIRN.md), [CODEPLUG](specs/CODEPLUG.md), [MODULATION](specs/MODULATION.md), [LOOKUP](specs/LOOKUP.md), [SETTINGS](specs/SETTINGS.md), [AUDIO](specs/AUDIO.md), [ASSETS](specs/ASSETS.md), [FONT](specs/FONT.md), [SYMBOL](specs/SYMBOL.md), [COLOR](specs/COLOR.md), [LANG](specs/LANG.md) |
| Delivery &amp; boot | [RIGWIRE](specs/RIGWIRE.md), [BACKPLANE](specs/BACKPLANE.md) (`.xfw`), [BOOT](specs/BOOT.md) |
| Runtime | [ABI](specs/ABI.md), [RUNTIME](specs/RUNTIME.md) |

[`specs/README.md`](specs/README.md) covers conformance levels, versioning and how to propose changes.

---

## Documentation

| Topic | Read |
|---|---|
| Crate map and kernel layering | [`src/README.md`](src/README.md) |
| Writing and building packages | [`packages/README.md`](packages/README.md), [`sdk/README.md`](sdk/README.md) |
| CLI and host tools | [`tools/README.md`](tools/README.md) |
| Desktop companion | [`dock/README.md`](dock/README.md) |
| Emulator | [`emu/README.md`](emu/README.md) |
| Fonts, icons, localization | [`assets/README.md`](assets/README.md) |
| Release signing | [`keys/README.md`](keys/README.md) |
| Engineering rules for contributors and agents | [`AGENTS.md`](AGENTS.md) |

---

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request. Every change must pass `./farad check` with zero warnings, `./farad test` and `./farad abi --check`; `./farad verify` runs the full suite.

- **RF safety:** transmitters operate on regulated spectrum. See [SAFETY.md](SAFETY.md).
- **Security:** report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).
- **Support:** development can be supported on [Ko-fi](https://ko-fi.com/qshosfw).

## License

The firmware, tools and bundled packages are **GPL-3.0-or-later**, with a syscall exception for third-party packages that use only the published ABI ([COPYING](COPYING), [LICENSE](LICENSE)). The specifications in [`specs/`](specs/) are **MIT OR Apache-2.0** ([specs/LICENSE](specs/LICENSE)).
