<div align="center">

<img src="../dock/assets/icons/org.kernos.Dock.svg" alt="Kern Packages" width="72" height="72" />

# Kern Userland Packages

**External, capability-checked `.krx` applications and `.mod` system modules executed from 2 MB SPI Flash through the single-entry `ABI v5` syscall gate.**

[![Format](https://img.shields.io/badge/Format-KRX%20v1%20PIC%20%7C%20Paged-0091bd)](#package-catalog)
[![ABI](https://img.shields.io/badge/ABI-v5%20%28kern__call%29-dea584)](../sdk/README.md)
[![Build](https://img.shields.io/badge/CLI-.%2Fkern%20pkg-22c55e)](#building--sideloading)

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

Instead of baking every radio UI, maintenance utility, and diagnostic screen into the 128 KB MCU Flash, Kern ships userland software as relocatable **`.krx`** applications and **`.mod`** system modules stored directly on KernFS v2.1. Every package is declared by a `krx.toml` manifest, verified by CRC-32 / capability bitmasks before launch, and compiled against [`sdk/`](../sdk/README.md).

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
      <sub><code>sysinfo.krx</code> — Identity</sub>
    </td>
    <td align="center" width="25%">
      <img src="sys/sysinfo/screenshots/sysinfo_status.png" alt="System Info Status" width="190" /><br />
      <sub><code>sysinfo.krx</code> — Telemetry</sub>
    </td>
  </tr>
</table>
</div>

---

## Package Catalog

### Core OS Applications (`packages/core/`)

| Package | Artifact | Description |
|---|---|---|
| [`core/vfo/`](core/vfo/krx.toml) | `vfo.krx` | External Dual-VFO transceiver HUD, channel/step tuning, squelch & S-meter |
| [`core/settings/`](core/settings/krx.toml) | `settings.krx` | Full System Settings (`Device`, `Audio`, `Buttons` shortcuts, `System Modules`, and 16×16 `App Detail` manager) |

### System & Maintenance Modules (`packages/sys/`)

| Package | Artifact | Description |
|---|---|---|
| [`sys/calib/`](sys/calib/krx.toml) | `calib.mod` | Factory RF, XTAL, TX PA, audio & Auto-SQL calibration inspector (`/sys/calib.dat`) |
| [`sys/dfu/`](sys/dfu/README.md) | `dfu.mod` | Visual USB-C / UART DFU updater with hardware quiescing and SRAM flash hook |
| [`sys/recovery/`](sys/recovery/README.md) | `recovery.mod` | On-device recovery shell and failsafe SRAM flasher |
| [`sys/multiboot/`](sys/multiboot/README.md) | `multiboot.mod` | Multi-slot firmware & bootloader manager |
| [`sys/sysinfo/`](sys/sysinfo/README.md) | `sysinfo.krx` | Hardware revision, OTP identity, clocks, battery/thermal telemetry & regulatory marks |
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
| `apps/beacon/` | `beacon.krx` | RF / display beacon utility |
| `apps/bench/` | `bench.krx` | C-ABI v5 and capability enforcement validation suite |
| `apps/buddy/` | `buddy.krx` | Interactive radio companion |
| `apps/explorer/` | `explorer.krx` | Full KernFS v2.1 file browser |
| `apps/gallery/` | `gallery.krx` | Image viewer & multi-select gallery |
| `apps/hexview/` | `hexview.krx` | Binary hex inspector |
| [`apps/scripts/`](apps/scripts/krx.toml) | `scripts.krx` | Real Lua compiler & sandboxed bytecode VM (console + graphics + editor + permissions) |
| [`examples/`](examples/README.md) | `hello_rust`, `hello_c` | Minimal contributor starter templates in Rust (`kern-sdk`) and C (`krx.h`) |

---

## Building & Sideloading

```bash
# List all discovered packages across core/, sys/, apps/, and examples/
./kern pkg --list

# Build and verify all packages (intermediate artifacts -> target/packages/)
./kern pkg

# Build a single package by short or grouped name
./kern pkg settings
./kern pkg examples/hello_rust

# Verify generated C SDK opcodes match src/abi
./kern abi --check

# Provision core packages (vfo.krx + settings.krx) over RigWire
python3 tools/provision.py --port /dev/ttyACM0 --bundle core

# Or sideload a single package directly over USB-C / UART
./kern wire sideload packages/core/settings/settings.krx --force
```

---

## Writing a Package

Start from [`examples/README.md`](examples/README.md) (`hello_rust` or `hello_c`) and the language SDKs in [`sdk/`](../sdk/README.md):

1. Declare package metadata, requested hardware `Cap` tokens, and optional `ASSET_ICON_16` artwork in `krx.toml`.
2. Build with `./kern pkg <name>` — `tools/pkg.py` compiles with the shared [`sdk/krx.ld`](../sdk/krx.ld), enforces position-independence and size guards, and packs the CRC-32-sealed `.krx` / `.mod` binary.
3. Sideload over `./kern wire sideload` or drag-and-drop directly into **Kern Dock → Apps**.

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../sdk/README.md">SDK</a> · <a href="../dock/README.md">Kern Dock</a> · <a href="../emu/README.md">kern-emu</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
