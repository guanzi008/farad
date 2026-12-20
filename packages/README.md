<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Farad Packages" width="72" height="72" />

# Farad Packages

**External, capability-checked `.pkg` applications and `.mod` system modules executed from 2 MB SPI Flash through the single-entry `ABI v5` syscall gate.**

[![Format](https://img.shields.io/badge/Format-KRX%20v1%20PIC%20%7C%20Paged-0091bd)](#package-catalog)
[![ABI](https://img.shields.io/badge/ABI-v5%20%28kern__call%29-dea584)](../sdk/README.md)
[![Build](https://img.shields.io/badge/CLI-.%2Ffarad%20pkg-22c55e)](#building--sideloading)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#screenshots">Screenshots</a> ·
  <a href="#package-catalog">Package Catalog</a> ·
  <a href="#building--sideloading">Building &amp; Sideloading</a> ·
  <a href="#writing-a-package">Writing a Package</a>
</sub>

</div>

---

## Overview

Instead of baking every radio UI, maintenance utility, and diagnostic screen into the 128 KB MCU Flash, Farad ships userland software as relocatable **`.pkg`** applications and **`.mod`** system modules stored directly on KernFS v2.1. Every package is declared by a `krx.toml` manifest, verified by CRC-32 / capability bitmasks before launch, and compiled against [`sdk/`](../sdk/README.md).

---

## Screenshots

<div align="center">
<table>
  <tr>
    <td align="center" width="25%">
      <img src="sys/dfu/screenshots/dfu_standby.png" alt="DFU Standby" width="190" /><br />
      <sub><code>dfu.mod</code> — Standby</sub>
    </td>
    <td align="center" width="25%">
      <img src="sys/dfu/screenshots/dfu_flashing.png" alt="DFU Flashing" width="190" /><br />
      <sub><code>dfu.mod</code> — Flashing</sub>
    </td>
    <td align="center" width="25%">
      <img src="sys/sysinfo/screenshots/sysinfo_device.png" alt="System Info Device" width="190" /><br />
      <sub><code>sysinfo.pkg</code> — Identity</sub>
    </td>
    <td align="center" width="25%">
      <img src="sys/sysinfo/screenshots/sysinfo_status.png" alt="System Info Status" width="190" /><br />
      <sub><code>sysinfo.pkg</code> — Telemetry</sub>
    </td>
  </tr>
</table>
</div>

---

## Package Catalog

### Core OS Applications (`packages/core/`)

| Package | Artifact | Description |
|---|---|---|
| [`core/vfo/`](core/vfo/krx.toml) | `vfo.pkg` | External Dual-VFO transceiver HUD, channel/step tuning, squelch & S-meter |
| [`core/settings/`](core/settings/krx.toml) | `settings.pkg` | Full System Settings (`Device`, `Audio`, `Buttons` shortcuts, `System Modules`, and 16×16 `App Detail` manager) |

### System & Maintenance Modules (`packages/sys/`)

| Package | Artifact | Description |
|---|---|---|
| [`sys/calib/`](sys/calib/krx.toml) | `calib.mod` | Factory RF, XTAL, TX PA, audio & Auto-SQL calibration inspector (`/sys/calib.dat`) |
| [`sys/dfu/`](sys/dfu/README.md) | `dfu.mod` | Visual USB-C / UART DFU updater with hardware quiescing and SRAM flash hook |
| [`sys/recovery/`](sys/recovery/README.md) | `recovery.mod` | On-device recovery shell and failsafe SRAM flasher |
| [`sys/multiboot/`](sys/multiboot/README.md) | `multiboot.mod` | Multi-slot firmware & bootloader manager |
| [`sys/sysinfo/`](sys/sysinfo/README.md) | `sysinfo.pkg` | Hardware revision, OTP identity, clocks, battery/thermal telemetry & regulatory marks |
| `sys/panic/` | `panic.mod` | Post-fault crash forensics, Safe Mode recovery menu, register/stack view & serial dump |
| `sys/passcode/` | `passcode.mod` | Device lock screen & PIN verification module |
| `sys/pkgman/` | `pkgman.mod` | On-device package installer, manager & permission inspector |
| `sys/power/` | `power.mod` | Power management, sleep & battery diagnostics module |
| `sys/storage/` | `storage.mod` | KernFS v2.1 storage usage, GC & integrity module |
| `sys/textinput/` | `textinput.mod` | Shared on-device T9 / multi-tap text input module |

### USB 2.0 & Hardware Link Modules (`packages/usb/`)

| Package | Artifact | Description |
|---|---|---|
| [`usb/msc/`](usb/msc/krx.toml) | `usb_msc.mod` | Composite USB 2.0 (`CDC RigWire + FAT16 Mass Storage`) exposing the entire KernFS hierarchy (`/user`, `/pref`, `/apps`, `/sys`, `STATUS.TXT`) with full R/W |
| [`usb/hid/`](usb/hid/krx.toml) | `usb_hid.mod` | Composite USB 2.0 (`CDC RigWire + Multi-Report HID`): Keyboard, Mouse/Trackpad, Consumer Media, `/user/hid_macros.txt` macro deck & app/script hooks |
| [`usb/midi/`](usb/midi/krx.toml) | `usb_midi.mod` | Composite USB 2.0 (`CDC RigWire + Class-Compliant USB MIDI 1.0`) keypad/encoder synth controller & script hook |
| [`usb/cat/`](usb/cat/krx.toml) | `usb_cat.mod` | Dual-CDC USB 2.0 (`RigWire CDC + Dedicated Hamlib/Kenwood CAT & KISS TNC Serial Port`) for WSJT-X, FLRig, Hamlib, Gpredict & APRS |
| [`usb/webusb/`](usb/webusb/krx.toml) | `usb_webusb.mod` | Composite USB 2.0 (`CDC RigWire + Driverless Vendor 0xFF High-Speed Bulk Pipe`) for WebUSB / `libusb` live 60 Hz RF & battery telemetry |
| [`usb/link/`](usb/link/krx.toml) | `usb_link.mod` | High-speed C-to-C synchronous peer link (`PA11`/`PA12`): live peer telemetry, bidirectional file browser & sync, live remote screen/control & peer chat |

### Optional Apps & Starter Templates (`packages/apps/`, `packages/examples/`)

| Package | Artifact | Description |
|---|---|---|
| `apps/beacon/` | `beacon.pkg` | RF / display beacon utility |
| `apps/bench/` | `bench.pkg` | C-ABI v5 and capability enforcement validation suite |
| `apps/buddy/` | `buddy.pkg` | Interactive radio companion |
| `apps/explorer/` | `explorer.pkg` | Full KernFS v2.1 file browser |
| [`apps/foxhunt/`](apps/foxhunt/krx.toml) | `foxhunt.pkg` | Advanced ARDF Fox Hunt: Matoz S/dBm hero, Peak/Null bar, Geiger audio, Sweep chart, 360° Polar Radar & `/user/foxhunt.csv` bearing log |
| `apps/gallery/` | `gallery.pkg` | Image viewer & multi-select gallery |
| `apps/hexview/` | `hexview.pkg` | Binary hex inspector |
| [`apps/scripts/`](apps/scripts/krx.toml) | `scripts.pkg` | Real Lua compiler & sandboxed bytecode VM (console + graphics + editor + permissions) |
| [`apps/thermo/`](apps/thermo/krx.toml) | `thermo.pkg` | Ambient thermometer, dual-tau self-heating & warm-start model, 112-pt scrubbable graph, alarms & `/user/thermo.csv` logger |
| [`examples/`](examples/README.md) | `hello_rust`, `hello_c` | Minimal contributor starter templates in Rust (`sdk/rust`) and C (`krx.h`) |

---

## Building & Sideloading

```bash
# List all discovered packages across core/, sys/, apps/, and examples/
./farad pkg --list

# Build and verify all packages (intermediate artifacts -> target/packages/)
./farad pkg

# Build a single package by short or grouped name
./farad pkg settings
./farad pkg examples/hello_rust

# Verify generated C SDK opcodes match src/abi
./farad abi --check

# Provision core packages (vfo.pkg + settings.pkg) over RigWire
python3 tools/provision.py --port /dev/ttyACM0 --bundle core

# Or sideload a single package directly over USB-C / UART
./farad wire sideload packages/core/settings/settings.pkg --force
```

---

## Package Format & Runtime Modes

Every `.pkg` / `.mod` binary starts with the 4-byte format identifier `C0 DE 01 FE`, a fixed 24-byte preamble, and 4-byte-aligned TLV sections:

- `0x0001` (`SECTION_IDENTITY`) — Display name, semantic version, author callsign, and default icon ID.
- `0x0004` (`SECTION_ASSETS`) — Embedded 1-bit pixel bitmaps (16×16 launcher icon, 8×8 list icon, 5×5 tray badge) read directly by both the radio Launcher and Farad Dock.
- `0x0009` (`SECTION_LIFECYCLE`) — Executable kind (`App`, `Service`, `Daemon`, `Driver`, `Module`), lifecycle flags (`startup`, `persistent`, `restart_on_fail`, `singleton`), and required hardware capability mask (`Cap`).
- **Runtime modes** (owner-trusted native code on MPU-less Cortex-M0+):
  - **`resident`** (`0x12`, PIC) — Position-independent code loaded directly into the SRAM execution arena.
  - **`paged`** (`0x13`, demand-paged) — Transparent page-faulting window cache streaming blocks from SPI Flash for larger apps and system modules (replaces legacy `P0`, which is retired and rejected).
  - **`fixed`** (`0x10`, optional) — Fixed-VMA resident image for specialized low-level modules.

The normative container and syscall contract is [`specs/ABI.md`](../specs/ABI.md).

## Manifest Reference

<details>
<summary><code>krx.toml</code> package manifest reference</summary>

```toml
name = "Hello Rust"
author = "YOUR-CALLSIGN"
version = "1.0.0"
type = "app"              # app | service | daemon | driver | module
runtime = "resident"      # resident (PIC) | paged (demand-paged) | fixed
root = "main.rs"          # entry source file (C or Rust)
root_max = 4096           # optional maximum size guard in bytes
output = "hello_rust.pkg"
caps = ["DISPLAY", "KEYPAD"]
lifecycle = ["singleton"] # optional: startup | persistent | restart_on_fail | singleton
icon_16 = [               # optional embedded 16x16 1-bit pixel icon (SECTION_ASSETS)
  "................",
  # ... 16 rows of '.' / '#'
]
```

</details>

---

## Writing a Package

Start from [`examples/README.md`](examples/README.md) (`hello_rust` or `hello_c`) and the language SDKs in [`sdk/`](../sdk/README.md):

1. Declare package metadata, requested hardware `Cap` tokens, and optional `ASSET_ICON_16` artwork in `krx.toml`.
2. Build with `./farad pkg <name>` — `tools/pkg.py` compiles with the shared [`sdk/krx.ld`](../sdk/krx.ld), enforces position-independence and size guards, and packs the CRC-32-sealed `.pkg` / `.mod` binary.
3. Sideload over `./farad wire sideload` or drag-and-drop directly into **Farad Dock → Apps**.

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../sdk/README.md">SDK</a> · <a href="../dock/README.md">Farad Dock</a> · <a href="../emu/README.md">farad-emu</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
