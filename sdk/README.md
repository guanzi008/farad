<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Farad SDK" width="72" height="72" />

# Farad SDK

**Multi-language, zero-heap SDKs for on-device `.pkg` / `.mod` applications (`ABI v5`) and cross-platform `RigWire v2` host integrations.**

[![ABI](https://img.shields.io/badge/KRX%20ABI-v5%20%7C%2022%20Ops-0091bd)](#on-device-krx-sdks)
[![Languages](https://img.shields.io/badge/On--Device-Rust%20%7C%20C89%2FC99%20%7C%20Zig%20%7C%20Luau-dea584)](#on-device-krx-sdks)
[![Host](https://img.shields.io/badge/Host-C89%20%7C%20Python%20%7C%20JS%20%7C%20Java-1f6feb)](#host-rigwire-v2-sdks)
[![Verify](https://img.shields.io/badge/Verify-test__rigwire__sdk.py-22c55e)](#verification--codegen)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#on-device-krx-sdks">On-Device SDKs</a> ·
  <a href="#host-rigwire-v2-sdks">Host SDKs</a> ·
  <a href="#open-standard-headers">Open Headers</a> ·
  <a href="#verification--codegen">Verification</a>
</sub>

</div>

---

## Overview

Farad separates the resident microkernel from external userland applications through a single-entry Cortex-M0+ syscall gate (`kern_call`, `abi::VERSION = 5`) with pre-flight stack guards, `Cap` capability checks, packed pointer-signature validation, and a unified `u8` scalar/telemetry property bus (`abi::prop`).

Every language SDK in `sdk/` targets the **exact same canonical ABI** and is continuously verified against `src/abi` by `./farad abi --check` and `python3 tools/test_rigwire_sdk.py`.

---

## On-Device `.pkg` SDKs

Build position-independent Cortex-M0+ `.pkg` apps and `.mod` system modules against [`krx.ld`](krx.ld) with zero dynamic heap allocation:

| Language | Path | Target / Compiler | Highlights |
|---|---|---|---|
| **Rust (`#![no_std]`)** | [`rust/`](rust/) | `thumbv6m-none-eabi` (crate `kern-sdk`) | Idiomatic safe wrappers over `kern_call`, `Canvas`, `Radio`, `Storage`, and `abi::prop` |
| **C89 / C99 / C++98** | [`c/krx.h`](c/krx.h) + [`c/krx_ops.h`](c/krx_ops.h) | `arm-none-eabi-gcc` / `clang` | Single-header zero-dependency C ABI with auto-generated opcodes from `src/abi` |
| **Zig (Freestanding)** | [`zig/krx.zig`](zig/krx.zig) | `zig build-obj -target thumb-freestanding` | Strongly typed freestanding Cortex-M0+ syscall wrappers |
| **Luau (`--!strict`)** | [`luau/krx.d.luau`](luau/krx.d.luau) | `tools/luau_krx.py` (AOT) | Zero-VM ahead-of-time Thumb-1 compiler with full `luau-lsp` type definitions |

---

## Host `RigWire v2` SDKs

Communicate with any RigWire v2 radio over USB-C CDC, UART, WebSerial, WebBluetooth, or TCP (`farad-emu`):

| Language | File | Platforms | Features |
|---|---|---|---|
| **ANSI C89** | [`c/rigwire.h`](c/rigwire.h) | Embedded, POSIX, Windows, retro targets | Single-header COBS framing, Ascon-128 AEAD/MAC, and FourCC table codecs |
| **Python 2.7 / 3.x** | [`host/rigwire.py`](host/rigwire.py) | Linux, macOS, Windows, Termux, N900 | Zero-dependency RigWire v2 client, KernFS I/O, and live telemetry |
| **ES5 JavaScript (UMD)** | [`host/rigwire.js`](host/rigwire.js) | Browser (WebSerial/WebUSB/WebBLE), Node, QuickJS, KaiOS | Works directly in zero-install browser flashers and web controllers |
| **Java 1.4 / CLDC 1.1** | [`host/RigWire.java`](host/RigWire.java) | Desktop JVM, Android, J2ME / Symbian | Zero-dependency portable binary protocol client |

---

## Open-Standard Headers & Reference Code

| Directory | Contents | Purpose |
|---|---|---|
| [`open/`](open/) | `xfw.h`, `bhop.h`, `bbox.h`, `cpx.h`, `rigwire_min.h` | Freestanding C headers for firmware-neutral formats (`.xfw` containers, boot handoff, black-box records, coprocessor link, minimal RigWire) |
| [`flashcore/`](flashcore/) | Portable C reference implementation & tests | Standalone reference codec for the KernFS FlashCore storage layer |

---

## Verification & Codegen

```bash
# Regenerate or verify sdk/c/krx_ops.h directly from src/abi
./farad abi --check

# Run full cross-language RigWire v2 & .pkg compiler verification
# (Python, C89/C99/C++98, ES5 JS, Zig, and Luau AOT)
python3 tools/test_rigwire_sdk.py

# Or via the unified verification suite
./farad verify --suite sdk
```

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../packages/README.md">Packages</a> · <a href="../dock/README.md">Farad Dock</a> · <a href="../emu/README.md">farad-emu</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
