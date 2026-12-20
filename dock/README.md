<div align="center">

<img src="assets/icons/org.farad.Dock.svg" alt="Farad Dock" width="76" height="76" />

# Farad Dock

**Native GTK4 + Libadwaita 1.8 desktop companion, photorealistic handset bench, OS filesystem mounter, CHIRP/calibration migration studio, and plugin host for Farad & RigWire radios.**

[![GTK4](https://img.shields.io/badge/UI-GTK4%20%2B%20Libadwaita%201.8-4a86cf?logo=gnome&logoColor=white)](#workspace-views)
[![Models](https://img.shields.io/badge/Handsets-17%20Models%20%2B%20Bare%20PCB-1f6feb)](#handset--bench-models)
[![Protocol](https://img.shields.io/badge/Protocol-RigWire%20v2%20%7C%20Stock%20BL-22c55e)](#architecture)
[![Interop](https://img.shields.io/badge/Interop-CHIRP%20CSV%20%7C%20KISS%20%7C%20rigctld-f59e0b)](#migration-bridges--automation)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#workspace-views">Workspace Views</a> ·
  <a href="#handset--bench-models">Handset Models</a> ·
  <a href="#migration-bridges--automation">Migration &amp; Bridges</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#cli--ipc-usage">CLI &amp; IPC</a>
</sub>

<br />

<img src="../media/screenshots/dock/dock_files_k1.png" alt="Farad Dock with Quansheng UV-K1 Matte Black and KernFS browser" width="760" />

</div>

---

## Overview

**Farad Dock** (`./farad dock`, alias `./farad dock`) is a standalone PEP 621 Python package (`dock/src/farad_dock/`) designed to make flashing, configuring, migrating, and developing on handheld transceivers effortless. It is **firmware-agnostic**: it speaks **RigWire v2**, the **Quansheng 7.0x Stock Bootloader**, and the **UV-K10 Pro 8.0x / K8 CPS** protocol, resolving device identity dynamically at connection time.

<div align="center">
<table>
  <tr>
    <td align="center" width="33%">
      <img src="../media/screenshots/dock/dock_mini_k1_metal.png" alt="Mini-Dock UV-K1(8) Metallic" width="230" /><br />
      <sub><b>UV-K1(8) Metallic</b> — Floating Mini-Dock (`Ctrl+M`)</sub>
    </td>
    <td align="center" width="33%">
      <img src="../media/screenshots/dock/dock_mini_k5_black.png" alt="Mini-Dock UV-K5 Diagonal Grille" width="230" /><br />
      <sub><b>UV-K5 Diagonal Grille</b> — Headless audio &amp; PC input</sub>
    </td>
    <td align="center" width="33%">
      <img src="../media/screenshots/dock/dock_mini_k1_naked.png" alt="Mini-Dock UV-K1 Open Shell" width="230" /><br />
      <sub><b>UV-K1 Open Shell</b> — Exposed snap domes &amp; ABI guard</sub>
    </td>
  </tr>
</table>
</div>

---

## Workspace Views

| Tab | Module | Capabilities |
|---|---|---|
| **Home** | [`ui/views/overview.py`](src/farad_dock/ui/views/overview.py) | USB auto-detect and `farad-emu` TCP benching; live battery/link/VFO/uptime tiles; Device Identity (serial, MAC, calibration, clock); USB TX safety toggle; Reboot / Recovery / Bootloader controls |
| **Hardware / Radio** | [`ui/views/hardware.py`](src/farad_dock/ui/views/hardware.py) | Dual-VFO A/B frequency control, step tuning & scroll-wheel rotary encoder, S-meter (dBm), direct MHz entry, modulation & squelch controls, PC keyboard & direct UTF-8 typing bridge |
| **Files** | [`ui/views/files.py`](src/farad_dock/ui/views/files.py) | Lazy-loaded KernFS v2.1 explorer with breadcrumbs, quick places (`/user`, `/pref`, `/apps`, `/sys`), drag-and-drop upload, Colored Hex Inspector, and 1-click native OS WebDAV mount |
| **Flasher** | [`ui/views/firmware.py`](src/farad_dock/ui/views/firmware.py) | Live bootloader monitor, one-click DFU entry, `.xfw` / `.bin` / Quansheng XOR-128 pre-flight verifier, UV-K1 7.0x & UV-K10 Pro 8.0x (CRC-16/X25) page flasher, K8 CPS external flash backup, and automatic post-flash RigWire reconnect |
| **Apps** | [`ui/views/apps.py`](src/farad_dock/ui/views/apps.py) | Two-phase `.pkg` / `.mod` manager rendering authentic 1-bit pixel icons from bounded `read_head` probes, drag-and-drop install, hex inspection, and recovery-module protection |
| **Backups** | [`ui/views/backups.py`](src/farad_dock/ui/views/backups.py) | Managed local backup vault (`.xfw` Ascon-Hash256, `.zip`, raw `.dat`), live diff & selective `/sys`-shielded restore, **CHIRP CSV Import/Export**, and **Stock Calibration Forensic Inspector** |
| **Terminal** | [`ui/views/terminal.py`](src/farad_dock/ui/views/terminal.py) | Lazy-spawned `Vte-3.91` shell preloaded with `KERN_PORT` / `KERN_MOUNT_PATH`, plus interactive RigWire & `farad-emu` fault-injection command console |
| **Capture** | [`ui/views/capture.py`](src/farad_dock/ui/views/capture.py) | Instant PNG snapshots (LCD-only or full handset body) and non-destructive GIF timeline recorder with trim, cut, and splice |

---

## Handset & Bench Models

Farad Dock's declarative Cairo renderer (`render/handset/`) and vectorized NumPy ST7565 optics engine (`render/lcd.py`) include **17 authentic handset and developer bench models**:

- **UV-K1 Series**: `UV-K1(8)` Metallic, Matte Black Polymer, Translucent Clear Polycarbonate, and Open Shell (`k1-naked`).
- **UV-K5 / UV-K6 Series**: `UV-K5 v3 / UV-K6`, Safety Orange, Diagonal Grille Black, `UV-K5(99)` Charcoal & Red, and `UV-5R Plus`.
- **UV-K10 Pro Series**: 4 colorways including Translucent Clear, dedicated top HF SMA port, and unified left-side APRS/PTT shroud.
- **Developer Bench**: `R51-V2.1` Bare PCB bench model.

Every handset model features a physically modeled **9 mm RV09/RK097 power/volume detent potentiometer** (`device/knobs.py`, `0°` OFF → `45°` breakaway mechanical click ON → `315°` travel with 11 ms synthesized SPST cam-switch click PCM), equal 4-side ST7565 backlit padding, model-matched LCD dot aspect ratio, and forgiving nearest-button hit-testing.

---

## Migration, Bridges & Automation

- **CHIRP / RepeaterBook CSV Interop (`device/chirp.py`)**: Bit-exact bidirectional converter between standard CHIRP `.csv` files and sealed KernFS `/user/channels.ch` binary tables (16 B `CHAN` CRC-32 header + 64 B `ChannelRecord` CRC-16 records). Preserves simplex, `+/-`/`split`/`off` duplex, `Tone`/`TSQL`/`DTCS`/`Cross` with `NN/NR/RN/RR` polarities, `FM`/`NFM`/`AM`/`NAM`/`USB`/`CW`, `TStep`, `Skip`, and `Power`.
- **Stock Calibration Forensics (`device/stock_calib.py`)**: Inspects `512 B` `/sys/calib.dat` or full `2 MiB` Quansheng SPI flash dumps (`0x010000` / `0x1E0000`), auto-detects **2025 (Rev A) vs 2026 (Rev B, High-Gain LNA/PA)** PCBs, repairs factory squelch/PA/XTAL corruption, and exports CRC-32-verified `.kcal.json` backup bundles.
- **Ham Radio TCP Bridges (`bridges/`)**: Built-in **KISS TNC** (`127.0.0.1:8001`, `kiss.py`) for APRS/packet software and **Hamlib `rigctld`** (`127.0.0.1:4532`, `rigctld.py`) for SDR and logging suites.
- **Headless & Kenwood Audio (`audio/`)**: `synth.py` synthesizes exact 26 MHz BK4829 DDS tone pitches with anti-click ramps; `kenwood.py` routes Kenwood 2-pin sound-card RX/TX audio.
- **Security, Tray & Plugins**: Hardened Mode (`--hardened`), timed TX interlock with audit log, pure GLib/Gio D-Bus System Tray (`StatusNotifierItem` + `dbusmenu`), `0600` Unix socket JSON-RPC IPC (`./farad dock ctl`), and capability-scoped plugins (`plugins/builtin/` + `~/.config/farad-dock/plugins/`).

---

## Architecture

| Layer | Directory | Purpose |
|---|---|---|
| **Core** | `src/farad_dock/core/` | Typed thread-safe `EventBus`, atomic TOML `ConfigManager`, `SecurityController`, `AuditLog`, and declarative registries |
| **Device** | `src/farad_dock/device/` | `PortMonitor`, pipelined `DockLink` (RigWire + Stock BL + `farad-emu` bridge), `firmware.py`, `chirp.py`, `stock_calib.py`, `knobs.py`, `keys.py`, `t9.py` |
| **Render** | `src/farad_dock/render/` | Vectorized ST7565 LCD renderer (`lcd.py`), 17-model handset engine (`handset/`), PNG/GIF capture (`capture.py`) |
| **Audio & Bridges** | `src/farad_dock/{audio,bridges}/` | BK4829 DDS + cam-click PCM synth, Kenwood 2-pin audio, KISS TNC, Hamlib `rigctld`, HTTP/WS API |
| **System & Plugins** | `src/farad_dock/{system,plugins}/` | D-Bus System Tray, `.desktop`/icon installer, local JSON-RPC IPC, built-in & user plugin host |
| **UI** | `src/farad_dock/ui/` | UI-agnostic `DockRuntime` + adaptive GTK4 / Libadwaita 1.8 views, Colored Hex Inspector, Mini-Dock, and Command Palette (`Ctrl+P`) |

---

## CLI & IPC Usage

```bash
./farad dock                     # Launch full GTK4 Hardware Dock
./farad dock --mini              # Launch in compact floating Mini-Dock mode
./farad dock --hardened          # Start in Hardened Mode (read-only, TX disarmed)
./farad dock ctl status          # Query running Dock instance over local IPC socket
./farad dock ctl freq 145.500    # Tune running radio from terminal / scripts
./farad dock install-desktop     # Install .desktop launcher & GTK4 SVG radio icon
./farad dock models [--json]     # List all 17 handset & bench models
./farad dock plugins [--json]    # List discovered plugins & capabilities
./farad dock build               # Bytecode compile check & automated test suite
```

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../emu/README.md">farad-emu</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
