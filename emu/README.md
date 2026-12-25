<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="farad-emu" width="72" height="72" />

# `farad-emu` — PY32F071xB Silicon Twin

**Cycle-accurate, zero-dependency Rust ARMv6-M (Cortex-M0+) emulator and full transceiver hardware twin for Quansheng UV-K1, UV-K5 v3 / UV-K6, and UV-K10 Pro.**

[![Rust](https://img.shields.io/badge/Rust-Zero%20Deps-dea584?logo=rust&logoColor=black)](Cargo.toml)
[![Target](https://img.shields.io/badge/ISA-ARMv6--M%20Thumb--2-0091bd)](#architecture)
[![SoC](https://img.shields.io/badge/SoC-PY32F071xB%20128K%2F16K-1f6feb)](#silicon-peripherals)
[![Tests](https://img.shields.io/badge/Verify-.%2Ffarad%20verify%20--suite%20emu-22c55e)](#usage--verification)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#silicon-peripherals">Silicon Peripherals</a> ·
  <a href="#stock-bootloader--dfu-simulation">Stock Bootloader</a> ·
  <a href="#live-control--fault-injection">Fault Injection</a> ·
  <a href="#usage--verification">Usage &amp; Verification</a>
</sub>

</div>

---

## Overview

`farad-emu` executes real compiled Cortex-M0+ firmware binaries (`.elf` / `.bin`) directly on the host — no native-UI mocks, no external QEMU dependency, and deterministic microsecond-level peripheral timing. It powers both headless CI regression testing (`./farad verify --suite emu`) and interactive live-hardware benching inside [**Farad Dock**](../dock/README.md).

### Why a Native Silicon Twin?

- **Tests the exact production ELF** — Verifies real Thumb-16 / Thumb-2 instructions, linker script layout, vector tables, DMA transfers, and 16 KiB SRAM stack watermarks (`stack_peak_used`) before flashing physical hardware.
- **Deterministic hardware fault injection** — Reproduces brownouts (`PVD`), mid-write NOR flash power cuts, thermal runaway, RF carrier fades, and CTCSS/DCS tone bursts on demand.
- **Zero-install desktop benching** — Bridges directly into Farad Dock over localhost TCP (`serial` + `ctl` ports), including full cold-boot power-knob cycling and Stock Bootloader DFU flashing.

---

## Architecture

| Module | File | Responsibility |
|---|---|---|
| **CPU Core** | [`src/cpu.rs`](src/cpu.rs) | ARMv6-M Thumb / Thumb-2 decoder & executor, NVIC/SysTick/EXTI exception entry & return, `MSP`/`PSP` tracking, `stack_peak_used` watermark, and `hardfault_count` forensics |
| **PY32F071xB SoC** | [`src/soc.rs`](src/soc.rs) | Memory map (`128 KB` Flash, `16 KB` SRAM, OTP factory trims), `RCC` clock tree, `DIV` hardware divider, `DMA1`, `SPI1`/`SPI2`, `USART1`, `USB` FS CDC, `ADC1`, `TIM2`/`TIM6`/`TIM7`, `PVD`, and Stock Bootloader ROM |
| **Radio Board** | [`src/board.rs`](src/board.rs) | `BK4829` RF transceiver register model, `ST7565` 128×64 monochrome LCD, `PY25Q16` 2 MB NOR SPI Flash with wear/erase counters, keypad matrix, rotary encoder, and power/volume knob |
| **Bridge & CLI** | [`src/main.rs`](src/main.rs) | Headless runner, PNG framebuffer capture, TCP UART/USB serial bridge, and line-oriented live control protocol (`emu_ctl_port`) for Farad Dock and Python integration tests |

---

## Silicon Peripherals

| Peripheral | Address / Bus | Modeled Behavior |
|---|---|---|
| **Clock Tree (`RCC`)** | `0x4002_1000` | `HSI` / `PLL` (`48 MHz` nominal, `72 MHz` overclock, `44.24 MHz` `RF_BEAT_SHIFT`), factory `HSI48` trim at `0x1FFF_3340`, `VREFINT` & `TS_CAL` OTP words |
| **Hardware Divider (`DIV`)** | `0x4002_3800` | Single-cycle 32÷32 signed/unsigned quotient & remainder offload |
| **DMA Controller (`DMA1`)** | `0x4002_0000` | 7-channel memory/peripheral transfers (`SPI1_TX` LCD blits, `SPI2` flash bursts, `USART1_RX` circular ring, `ADC1`/`DAC1`) |
| **LCD (`ST7565`)** | `SPI1` | Full 128×64 1-bit GDDRAM, page/column addressing, contrast & backlight PWM state |
| **External Flash** | `SPI2` | 2 MiB on K1 and K5, 4 MiB on K10 Pro. Supports NOR `1 → 0` programming, 4 KiB sector erases, `flash_erases` telemetry, and power-cut fault injection |
| **RF Transceiver (`BK4829`)** | Software SPI | 128×16-bit register bank, PLL divider decoding, RSSI / noise / glitch / SNR synthesis, `REG_02` write-0 IRQ latching, CTCSS & CDCSS tone matching |
| **Power & Safety (`PVD` / `ADC1`)** | `0x4000_7000` | Injected battery/temperature/`VREFINT` channels, programmable brownout trigger, and power-knob OFF/ON cold-boot transitions |

---

## Stock Bootloader & DFU Simulation

`farad-emu` models the Quansheng factory Stock Bootloader end-to-end so flashing workflows can be verified without risking physical hardware:

1. **Cold-Boot DFU Entry**: Turn the virtual power knob **OFF**, hold **`PTT`**, and turn the power knob **ON** — the emulator enters Stock Bootloader mode instead of jumping to application Flash.
2. **Beacon & Flashing Protocol**: Emits authentic `0x0518` bootloader beacons over the TCP serial port, accepts encrypted/XOR page writes, and pulses the `PC13` flashlight pin during flash activity.
3. **Live Dock Integration**: [**Farad Dock**](../dock/README.md) automatically detects the Stock Bootloader beacon over `tcp://`, animates the handset flashlight LED at 5 Hz, flashes `.xfw` / `.bin` images, and seamlessly reconnects once the newly flashed firmware boots into RigWire.

---

## Live Control & Fault Injection

When launched with a control port (`--ctl-port`), `farad-emu` accepts live JSON/text control commands from Farad Dock's console (`emu <cmd>`) or automated test harnesses:

| Command | Example | Effect |
|---|---|---|
| `set_rf` | `set_rf 145500000 -75 18 10 885` | Injects an RF carrier with frequency (Hz), RSSI (dBm), noise, glitch, and optional CTCSS/DCS tone |
| `set_temp` | `set_temp 88` | Sets MCU/PA die temperature (°C) to test `TxPowerGovernor` foldback & `85 °C` thermal cutoff |
| `set_brownout` | `set_brownout 1` | Trips the `PVD` brownout detector to verify immediate TX quench and safe flash gating |
| `set_power_cut` | `set_power_cut 3` | Arms a deterministic power cut after `N` SPI flash program operations (KernFS crash-consistency testing) |
| `set_power_knob` | `set_power_knob 0` / `1` | Powers the radio OFF or ON (supports holding `PTT` across power-on for Stock Bootloader DFU) |
| `status` | `status` | Reports live `stack_peak_used`, `hardfault_count`, `flash_erases`, active clock, and pin states |

---

## Usage & Verification

### Browser application emulator

Build the WebAssembly library from the Farad checkout with `cargo +stable build --manifest-path emu/Cargo.toml --target wasm32-unknown-unknown --release --lib --locked` after installing the Rust target. The [K10 Pro workbench](https://github.com/guanzi008/k10pro-nor-companion) runs it in a worker and supplies local application bytes and a 4 MiB NOR image. The worker API controls the virtual keypad and reads the LCD. Full cold boot of stock-based 8.01.53 is still under verification.

```bash
# Run the full farad-emu unit & silicon twin test suite
cargo test --manifest-path emu/Cargo.toml --target x86_64-unknown-linux-gnu

# Run via the unified Farad verification runner
./farad verify --suite emu

# Launch headless emulation via the Python controller
./farad emu --help

# Run end-to-end boot, keypad, and RigWire-over-emulator integration suites
python3 tools/test_farad_emulator.py
python3 tools/test_wire_emu.py
```

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../dock/README.md">Farad Dock</a> · <a href="../sdk/README.md">SDK</a> · <a href="../packages/README.md">Packages</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
