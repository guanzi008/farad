# `src/` — Farad Rust workspace

<sub><a href="../README.md">← Back to Farad</a></sub>

The resident firmware is a layered `#![no_std]`, zero-heap Rust workspace. Each layer depends only on the layers below it; userland packages see nothing but the ABI.

```mermaid
flowchart TB
    subgraph Userland["Userland Packages (2 MB SPI Flash — .pkg / .mod)"]
        U1["core/vfo.pkg, settings.pkg"]
        U2["sys/dfu.mod, calib.mod, recovery.mod, multiboot.mod, panic.mod, sysinfo.pkg"]
        U3["apps/beacon.pkg, bench.pkg &amp; 3rd-party Rust / C apps"]
    end

    subgraph ABI["Single-Entry Syscall Boundary (src/abi)"]
        A1["kern_call + O(1) Capability Bitmasks (Cap)"]
    end

    subgraph Kernel["Resident Microkernel &amp; Firmware (128 KB Flash / 16 KB SRAM)"]
        K1["Orchestrator, Compositor, Modals, Keypad Lock &amp; KRX Loader (resident/paged)"]
        K2["RadioCoordinator, ScanPlan, Vernier, VOX &amp; RF Arbitration"]
        K3["RigWire Host, Power / STOP Sleep, Headless Node &amp; Telemetry"]
        K4["KernFS CoW Engine • 2D Canvas GFX &amp; GUI • Ascon Crypto &amp; Calib"]
    end

    subgraph Drivers["Zero-Cost Peripheral Drivers (src/drivers)"]
        D1["BK4829 • BK1080 • Audio PA • ST7565 • Backlight • Battery • 19-Key Matrix • PY25Q16 • USB CDC • UART • GNSS"]
    end

    subgraph Hardware["Board Support &amp; Silicon (src/board, src/mcu/py32f071)"]
        S1["UV-K1 / UV-K5 v3 / K10 Pro BSP → PY32F071 HAL &amp; PAC"]
    end

    Userland --> ABI --> Kernel --> Drivers --> Hardware
```

## Crates

| Crate | Path | Responsibility |
|---|---|---|
| **`abi`** | [`src/abi/`](abi/) | Single source of truth for the 22 orthogonal ABI v5 syscall opcodes (`ops.rs`), capabilities (`cap.rs`), unified `0x00..=0xFE` durable &amp; live properties (`prop.rs`), typed `Status` (`status.rs`), package headers (`pkg.rs`), C-ABI types (`types.rs`), and `abigen` (`./farad abi`) |
| **`kernel`** | [`src/kernel/`](kernel/) | Pure `#![no_std]` microkernel contracts: `app`, `boot`, `caps`, `dev`, `event` (`Key`, `Char`, `Encoder`, `Bus`, `Usb`, `Tick`), lock-free `EventRing` `ipc`, `mem`, `nav`, `power`, `32 B` `Pcb` `proc`, `runtime` (`resident`/`paged`), `sched`, `security`, `service` (radio coordinator, tone gen, vernier, VOX, power, storage, `SerialRouter`), `store`, `tag`, `ui`, and `wire` (`WireEngine` + RigWire v2) |
| **`kernfs`** | [`src/fs/`](fs/) | Power-loss-safe copy-on-write 256-byte page SPI Flash filesystem v2.1 (`64 B` 12-root `Inode` up to `384 KiB`/file, `device`, `format`, `fs`, `gc`) with host test suite |
| **`drivers`** | [`src/drivers/`](drivers/) | Peripheral drivers implementing `Driver` (`descriptor`, `bus`, `init`): `bk4829` (`af`, `agc`, `fsk`, `registers`, `squelch`, `subaudible`, `tuning`), `bk1080`, `audio` (LN4898 PA + hangover), `backlight`, `battery`, `keyboard` (19-key debounced matrix), `st7565` (dirty-span DMA), `py25q16`, `filesystem`, `usb` (`cdc`, `descriptors`, `msc`, `fat`), `gnss`, and `registry` |
| **`gfx`** | [`src/gfx/`](gfx/) | 4-layer 2D graphics stack: `canvas` (`1,024 B` 1-bit VRAM + `dirty_x0/x1` DMA spans), `assets` (`FNT1` fonts &amp; `8×8`/`16×16` icons), `elements` (`frame`, `badge`, `row`, `tab_bar`, `meter`), and `views` (`dialog`, `list`, `grid`, `sheet`, `input`, `status_bar`, `toast`) |
| **`crypto`** | [`src/crypto/`](crypto/) | `ascon` (Ascon-128 AEAD/MAC/Hash256), `crc` (CRC-16/CRC-32), in-place `cobs` framing, `trng`, and fixed buffers |
| **`calib`** | [`src/calib/`](calib/) | 512-byte factory calibration parsing, TX power bias tables, squelch thresholds, crystal trim, and battery curves |
| **`util`** | [`src/util/`](util/) | Cortex-M0+ integer `math`, unified `codec` (`PackBits`, `LZSS`, `BPE`), `dsp`, fixed-point `units` (`Frequency`), `bytes`, `format`, `gsm7`, `path`, and packed `serde` helpers |
| **`hal-traits`** | [`src/hal-traits/`](hal-traits/) | Hardware-agnostic trait boundaries decoupling drivers from MCU silicon |
| **`py32f071-pac` / `hal`** | [`src/mcu/py32f071/`](mcu/py32f071/) | Register PAC and bare-metal HAL for `PY32F071xB`: `rcc`, `div` (`32÷32` hardware divider), `dma` (7-channel `DMA1`), `gpio`, `spi` (DMA bursts), `i2c`, `uart` (circular `DMA1_Ch6` RX), `usbd`, `adc` (injected `JSQR` telemetry), `tim`, `lptim`, `exti`, `pwr`, `rtc`, `flash`, `crc`, `comp`, `wdt`, `uid`, `delay` |
| **`bsp`** | [`src/board/uv-k1/`](board/uv-k1/) | Board support package (`board`, `hw`, `pins/k1_family`, `pins/k10_pro`, `entropy`, `uid`) with static dispatch |
| **`firmware`** | [`src/firmware/`](firmware/) | Resident OS composition root: `boot` (crash-loop strike recovery, backup domain, security, non-blocking splash), `config` (6 modular `/pref/*.cfg` domains), `data` (`TRANSIENT_ARENA` &amp; `KERNEL_IO_SCRATCH`), `orchestrator` (app stack, compositor, modals, keypad lock), `runtime` (single-stage KRX loader &amp; ABI v5 syscalls), `services` (radio coordinator, `ToneSequencer` melody engine, calibration, power, telemetry, RigWire v2 dispatcher), `system` (main loop, `headless`, `remote` TX failsafe, `power` STOP sleep/APO), and `panic` |
| **`kern-sdk`** | [`sdk/rust/`](../sdk/rust/) | Rust `#![no_std]` PIC package author SDK wrapping ABI v5 `kern_call` (alongside `sdk/c`, `sdk/zig`, `sdk/luau`, and `sdk/host`) |

Board crates and the MCU layer:

| Path | Crate | Role |
|---|---|---|
| [`board/uv-k1/`](board/uv-k1/) | `bsp` | UV-K1 / UV-K5 v3 family board support (static dispatch) |
| [`board/uv-k10pro/`](board/uv-k10pro/) | `bsp-uv-k10pro` | UV-K10 Pro board support |
| [`board/tk11/`](board/tk11/) | — | Declarative board descriptor only (`board.toml`) |
| [`mcu/py32f071/pac`](mcu/py32f071/pac/) | `py32f071-pac` | Register access layer |
| [`mcu/py32f071/hal`](mcu/py32f071/hal/) | `py32-hal` | Bare-metal HAL |

## Memory budget

| Region | Budget | Allocation |
|---|---|---|
| **MCU Internal Flash** | 128 KB (`118 KB` budget / ratcheted ceiling in `farad.toml`) | Resident microkernel, drivers, KernFS, 4-layer GFX, Ascon crypto, RigWire host, KRX loader |
| **MCU Internal SRAM** | 16 KB | Static kernel state, 6 KB relocatable/paged KRX execution arena (Zone A + Zone B), disjoint 512 B `KERNEL_IO_SCRATCH`, call &amp; IRQ stacks |
| **External SPI Flash (`PY25Q16`)** | 2 MB (512 × 4 KB sectors) | KernFS v2.1: `/apps/*.pkg`, `/apps/*.mod`, `/user/*`, `/pref/*.cfg`, `/sys/*`, `FNT1` fonts, icons &amp; `LNG1` locales |

## On-board hardware (UV-K1 family)

- **MCU**: Puya `PY32F071xB` ARM Cortex-M0+ running at 48 MHz (HSI 16 MHz × PLL 3× with USB CTC SOF clock trimming) or optional dynamic 72 MHz overclock, with independent watchdog (`IWDG`), `LPTIM1` STOP-mode wake timer, backup domain registers, and factory hardware UID.
- **RF Transceiver (`BK4829`)**: Wideband VHF/UHF transceiver with dynamic modulation profiles (FM, AM, USB/LSB, FSK, CW), programmable squelch/RSSI/glitch/noise detection, CTCSS/CDCSS subaudible signaling, hardware FSK modem, continuous-phase AFSK, and dual 26 MHz DDS tone generators (`Reg 0x70–0x72`).
- **Broadcast Receiver (`BK1080`)**: Feature-gated 64–108 MHz FM broadcast receiver (`fm_radio`).
- **Audio Path**: External `LN4898` audio power amplifier gated via `PA8` (`<0.1 µA` shutdown) with a 2-second post-tone hangover timer to prevent key-repeat pops, paired with an 11-step BK4829 digital AF preamp/DAC gain curve (`Reg 0x48`) feeding the physical analog volume potentiometer.
- **Display (`ST7565`)**: 128×64 monochrome LCD over SPI with contrast control, PWM backlight controller, sleep/hold-dark latching, 1-bit spatial dithering, and optional 2-bit 4-level temporal FRC grayscale (`grayscale`).
- **Storage (`PY25Q16`)**: 2 MB SPI NOR Flash (4 KB erase sectors, 256 B pages) hosting `KernFS` with deep power-down support during STOP sleep.
- **Input**: 19-key parallel matrix scanner (3-sample contact debounce, hold/repeat timing, CW key duration tracking) plus dedicated `PTT` pin (`PB10`) and `Event::Encoder(i8)` rotary input.
- **Connectivity**: Native USB 2.0 Full-Speed (`36b7:ffff`) presenting CDC ACM virtual serial for RigWire, plus 2-pin Kenwood UART (`USART1`).

## Storage: KernFS and record geometry

Flat, copy-on-write 256-byte page filesystem directly on SPI Flash with automatic garbage collection, zero archive containers, and 4 KB erase-sector alignment. Record offsets compute without division (`offset = 16 + (index << N)`):

| Path | Header ID | Record Size | Contents |
|---|---|---|---|
| `/user/channels.ch` | `CHAN` (16 B) | `64 B` ($2^6$) | Memory channels + 16 B opaque `user_tag` (`[u8; 4]` tag + `[u8; 12]` payload) |
| `/user/contacts.ct` | `CONT` (16 B) | `32 B` ($2^5$) | Callsigns and directory contacts |
| `/user/bandplans.bnd` | `BNDP` (16 B) | `32 B` ($2^5$) | Regional band plans and TX/RX frequency limits |
| `/user/zones.zn` | `ZONE` (16 B) | `32 B` ($2^5$) | Channel zone groupings |
| `/user/scanner.hit` | `HITS` (16 B) | `32 B` ($2^5$) | Logged frequency scanner hits |
| `/user/fm_radio.fm` | `FMBC` (16 B) | `16 B` ($2^4$) | Broadcast FM station presets |
| `/user/vfo_a.vfo`, `vfo_b.vfo` | Composite | `160 B` | Two-tier VFO state (32 B header + 2× 64 B records; volatile SRAM updates, idle/power-down persistence) |
| `/pref/*.cfg` | Domain CRC32 | Modular | `display.cfg`, `audio.cfg`, `keys.cfg`, `battery.cfg`, `system.cfg` |
| `/sys/calib.dat`, `calib.sig` | Raw + MAC | `512 B` + `32 B` | Factory calibration authenticated via hardware-UID-bound Ascon-128 MAC |
| `/apps/*.pkg`, `*.mod` | `C0 DE 01 FE` | Relocatable | Installed userland applications and system modules |

## Host link: RigWire

COBS-framed binary protocol running over USB-C CDC (`36b7:ffff`) or UART using `(domain, instance, facet)` resource handles and four standard control operations (`OP_HANDLE_GET`, `OP_HANDLE_SET`, `OP_HANDLE_INVOKE`, `OP_HANDLE_STREAM`) plus a dedicated Data service (`SERVICE_DATA`) for chunked transfers:

| Domain | ID | Key Facets &amp; Operations |
|---|---|---|
| `SYSTEM` | `0x00` | Identity, live metrics (uptime, sysclk, battery mV/%, active app, lock, torch, LED, BK4829 GPIO, headless flag), calibration, headless audio tone ring (`FACET_SYS_AUDIO`), reboot, flashlight, headless toggle |
| `RADIO` | `0x01` | Tuning (Hz, step), modulation/bandwidth, squelch/RSSI/carrier, transmit (PTT/power with link-loss failsafe), digital sub-Hz vernier &amp; CP-AFSK, VFO toggle |
| `UI` | `0x02` | Strip-delta 128×64 framebuffer stream (`FACET_UI_SURFACE`), active modal inspection/dismissal (`FACET_UI_MODAL`), active view navigation (`FACET_UI_VIEW`) |
| `INPUT` | `0x03` | Keypad events (`FACET_INPUT_KEY`), keypad lock (`FACET_INPUT_LOCK`), UTF-8 text injection (`FACET_INPUT_TEXT`), rotary encoder detents (`FACET_INPUT_ENCODER`) |
| `CONFIG` | `0x04` | Version-checked, locally re-clamped &amp; CRC-sealed whole-block config reads/writes across `display`, `audio`, `keys`, `system`, `battery`, and `apps` |
| `APP` | `0x05` | Registry enumeration and lifecycle launch/kill |
| `DATA` | `0x03` (svc) | `TRANSFER_OPEN` / `CHUNK` / `CLOSE` / `ABORT` / `STAT` / `LIST` / `REMOVE`, supporting bounded header-only reads (`read_head`) and CRC-32 write verification |

The normative, firmware-neutral protocol is [`specs/RIGWIRE.md`](../specs/RIGWIRE.md).

## Headless node mode

Built for unattended remote sites, mast/junction-box nodes, digital packet/APRS stations, and desktop RigWire setups:
- Puts the ST7565 panel to sleep, latches backlight dark (`hold_dark`), forces the flashlight off, and disables the local LN4898 speaker PA while routing tones to the 16-slot RigWire audio ring.
- Inhibits Deep Sleep / APO and suppresses local sleep hold prompts and low-battery modal dialogs.
- Enforces a **5-second TX link-loss failsafe** (`enforce_tx_failsafe`) if a wire-keyed transmission loses its controlling host.
- Survives warm resets via `BackupCrashTag::FLAG_HEADLESS` and total power loss via `/pref/keys.cfg`.
- **Physical escape chord**: Hold **`MENU + EXIT` for 3 seconds** on the physical radio to exit headless mode, wake the LCD &amp; backlight, persist the state, and ignore residual key events until both keys are released.

## On-device shortcuts

| Gesture / Key Combo | Context | Action |
|---|---|---|
| Hold `PTT` on power-on | Boot | Enter stock serial bootloader (`38400` baud) for flashing |
| Hold `MENU + EXIT` (3 s) | Headless Mode | Exit headless mode, wake LCD &amp; backlight, restore local keypad |
| Hold `F` / `#` | Anywhere | Lock or unlock the keypad |
| Hold `EXIT` | Launcher | Enter Deep Sleep (STOP mode); inhibited while USB, RigWire, or headless is active |
| Hold `EXIT` | Inside an App | Force-close active application and return to Launcher |
