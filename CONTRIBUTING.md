# Contributing to Farad (Lattice Initiative)

Welcome to **Farad** (formerly *Kern*), developed under the [Lattice Initiative (`qshosfw`)](https://github.com/qshosfw) building a memory-safe, zero-heap `#![no_std]` Rust microkernel, open specification suite (`specs/`), and package ecosystem for handheld amateur radio transceivers.

Support ongoing hardware and firmware development at [ko-fi.com/qshosfw](https://ko-fi.com/qshosfw).

To maintain code quality, memory safety invariants, and architectural decoupling, all contributions must adhere to the engineering guidelines below.

---

## 1. Core Engineering Invariants

1. **Strict Zero Dynamic Heap Allocation**:
   - `alloc` is completely disabled. Never introduce `Box`, dynamic `Vec`, `String`, or heap allocations.
   - All buffers must be statically allocated, bump-allocated in the static arena, or bounded with `heapless`.
2. **Strict Layer Decoupling**:
   - Application and userland code must never interact directly with peripheral hardware registers.
   - All radio operations must be mediated through high-level microkernel traits (`RfChannel`, `RfTuning`, `RfModulation`, `RfSquelch`).
   - Graphics operations target the `Canvas` abstraction.
3. **Division-Free Power-of-Two Geometries**:
   - The Cortex-M0+ core lacks native `SDIV`/`UDIV` instructions. All database records (headers 16B, contacts/bands 32B, channels 64B) must use power-of-two lengths ($2^N$) so record seeking uses single bit-shifts (`16 + (index << N)`), while general 32-bit integer division routes through the PY32F071xB hardware `DIV` peripheral (`py32_hal::div` / `Op::SysDiv`).
4. **Minimize `unsafe`**:
   - `unsafe` is strictly limited to low-level hardware register access in the PAC/HAL.
   - Every `unsafe` block must include a `// SAFETY:` comment justifying why the invariant holds.
5. **No Blocking Interrupts**:
   - Interrupt Service Routines (ISRs) must be short (under 10 microseconds). ISRs signal event flags; all processing occurs in the main thread event loop.
6. **Zero Warnings**:
   - We enforce a strict zero-tolerance policy for compiler warnings. Every commit must pass `./farad check` with 0 warnings.

---

## 2. Developer Toolchain

Always use the `./farad` CLI (alias `./kern`) for common developer operations:

```bash
# 1. Format code across the entire workspace
./farad fmt

# 2. Fast syntax and type verification (must pass with 0 warnings)
./farad check --deny-warnings

# 3. Verify Rust ABI and C SDK header (sdk/c/krx_ops.h) match
./farad abi --check

# 4. Execute host unit tests
./farad test

# 5. Build and verify KRX Rust & C packages under packages/
./farad pkg all

# 6. Compile release firmware and check Flash/SRAM budgets
./farad build --deny-warnings

# 7. Inspect Flash and SRAM memory section allocation
./farad size

# 8. Provision core + system packages to a radio over RigWire
./farad provision --port /dev/ttyACM0 --bundle sys
```

---

## 3. Commit Message Conventions

We follow Conventional Commits:

- `feat(subsystem)`: New feature or capability
- `fix(subsystem)`: Bug fix
- `refactor(subsystem)`: Code change that neither fixes a bug nor adds a feature
- `perf(subsystem)`: Performance or flash footprint optimization
- `chore`: Toolchain, CI, or dependency maintenance
