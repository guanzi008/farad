# RUNTIME — one execution contract, many platforms

**Status:** current, v1. Implementation in [`impl/krx/runtime.py`](impl/krx/runtime.py)
and `profile.py`, checked by `./impl/run_tests.sh` group 40. **Interface spec:** it names
no board, no chip and no product.

**One sentence:** a package's *contract* — what it may call, what it may touch, when it
may run — is the same on an M0+ with 16 KB, an M3 with 128 KB and a Linux handheld, and
everything that genuinely differs between them is a **declared profile** that a loader
validates against a table rather than a fork of the loader itself.

That is the whole design. The rest of this document is what the table may say, what it may
not, and the arithmetic that keeps every profile 0 B on the smallest part.

---

## 1. Why a profile table and not a port

Three approaches exist and two of them fail for the same reason.

**A port per platform** (what every firmware in scope does) means the contract is
re-implemented per chip, so two platforms disagree about what `FsRead` returns and nobody
notices until a package is deployed on both. **A lowest common denominator** means the
contract is the intersection of all platforms, which is the empty set: an 8-bit mask-ROM
part has no `mmap`, so no platform may have it.

**A profile table** says the contract is one interface, and each platform declares which
optional parts of it it implements. A package that needs an optional part declares it,
and the loader refuses on a platform that does not implement it — *before* the first
instruction runs, with a code that names the part.

```
Interface (fixed, this spec)
   ├── mandatory: 10 ops every profile must implement
   └── optional:  9 ops a profile may implement, each with a name and a version
Profile (data, one row per platform family)
   ├── which optionals, at which version
   ├── the numbers the contract's cost model needs
   └── the execution model: how a call becomes instructions on THIS part
```

The table is data. A new platform is a row. A new optional is a version bump and a row in
every profile that chooses to implement it. **No code changes in the middle layer, ever** —
which is the property that lets this set grow to platforms nobody has seen.

## 2. The mandatory interface: ten ops, and why ten

The mandatory set is the intersection that is provably non-empty across every platform in
`ABI.md` §6.2, including the 1 KB mask-ROM 8-bit part, which can do almost nothing:

| # | op | why it cannot be optional |
|---|---|---|
| 0 | `Yield` | every execution model has a way to give up the CPU; a `ret` is one |
| 1 | `Exit` | returning from a program is universal |
| 2 | `Log(level, str)` | the only diagnostic that works with no storage and no display |
| 3 | `Now` | a monotonic counter exists on every part (a loop counter if nothing else) |
| 4 | `Random(buf)` | a nonce source; a part with no RNG implements it and says so (§5) |
| 5 | `Read(fd, buf, len)` | a byte source |
| 6 | `Write(fd, buf, len)` | a byte sink |
| 7 | `Stat(fd)` | length and kind, so a reader can size a buffer |
| 8 | `CapCheck(cap)` | so a package can ask whether it may do a thing before trying |
| 9 | `Fault(code)` | a way to report an unrecoverable condition into the platform's own diagnostic |

Ten is not a design target; it is what survives the test "can the 1 KB part do this with
under 32 bytes of code". A candidate that fails is not mandatory, and if it is *needed* by
real packages then it is optional and the tiny part answers `Unsupported`.

## 3. The optional set: nine, each a name and a version

| # | op | what a profile that implements it gains | smallest part that can |
|---|---|---|---|
| 0x10 | `Mmap(region)` | packages read a memory-mapped part directly instead of copying | any part with a mapped flash |
| 0x11 | `Dma(op, buf, len)` | a transfer the CPU does not touch, with a completion token | any part with a DMA controller |
| 0x12 | `Spawn(entry, stack)` | a second thread of control | 2 KB RAM, a saved context |
| 0x13 | `Mutex(id)` | mutual exclusion between two threads | a scheduler |
| 0x14 | `Time` | wall-clock time with an epoch, not just a monotonic count | an RTC |
| 0x15 | `Display(rect, pixels)` | the platform owns the panel; the package sends regions | a framebuffer |
| 0x16 | `Audio(codec, buf)` | a codec the platform implements and the package names | 8 KB RAM |
| 0x17 | `Persist(key, val)` | a tiny durable key-value store, keyed by name | any flash |
| 0x18 | `Trace(mask)` | structured diagnostic output at a selectable verbosity | a UART |

Each is **versioned independently**, in the same registry as the ABI's ops (`ABI.md` §3):
a profile declares `0x11 @ 2` and a package that needs `@ 3` is refused by name. That is
how an interface grows without a breaking change — the second time this set has needed the
mechanism, which is why it is a mechanism and not a convention.

**`Dma` is the one that earns its place.** On the AP8048 the per-byte cost of a link is 23
cycles, 12 of them interrupt (see `RIGWIRE.md` §6). A `Dma` op says "move these bytes and
tell me when you are done", and a profile that implements it converts that 23 cycles into
**one descriptor setup per transfer** — the difference between a 1 MB/s link and a 12 MB/s
one on the same wire. It is optional because an 8-bit part with no DMA must still run a
package that never asks for it.

## 4. The execution models: four, and a profile picks one

The contract is one interface; the way a call becomes instructions is not. Four models,
in the order a platform is likely to choose them:

| model | how a call happens | cost per call | who uses it |
|---|---|---|---|
| `direct` | a function pointer in a table the loader fills | 2–4 cycles | any native part in the same address space (N0) |
| `paged` | a fault resolves the target and patches the slot | a page fault the first time, then direct | a part whose package does not fit in RAM (P1) |
| `hosted` | a syscall the OS mediates | a trap, ~100 cycles | a Linux handheld, an Android phone |
| `interpreted` | the interpreter dispatches | ~20–60 cycles | an 8-bit part with no RAM for a native image (B0) |

The profile declares the model, and **the package does not know which one it got**. That
is the point: a `direct` table entry and a `paged` resolved slot are the same call site, so
a package built for one runs on the other without a rebuild, and a bytecode package runs on
all four.

This is where `ABI.md` §6.4's universality claim stops being about instruction sets and
starts being about *dispatch*: the same package reaches four execution models because the
interface is one table of ten mandatory and nine optional entries, and every model is a
way of filling that table.

## 5. What a profile may declare about its honesty

A part with no hardware RNG implements `Random` — because it is mandatory — and it says
what it does instead:

| declaration | meaning | what the loader does |
|---|---|---|
| `rng: hardware` | a true RNG, or a CSPRNG seeded at manufacture | nothing |
| `rng: timer` | a free-running counter sampled at request time | allows `Random`, **denies any session that requires a nonce** (`RIGWIRE.md` §8) |
| `rng: none` | deterministic | allows `Random`, refuses `SECURITY.md`'s key operations by name |

The rule that makes this worth writing down: **a profile may be weak, and may not be
silent.** A mandatory op implemented badly is a fact a package can discover at load time;
a mandatory op implemented badly and not declared is the class of defect this whole set
exists to catch.

## 6. What the loader checks, in order

1. **ISA and class** — `ABI.md` §5.1's superset relation, then the four classes.
2. **Mandatory ops** — all ten, by number, against the profile.
3. **Optional ops** — each name at the version the package needs, or `Unsupported` naming it.
4. **Execution model** — the profile's model admits the package's class (`P1` needs `paged`).
5. **Capabilities** — `ABI.md` §4's dense cap space, checked against the profile's grants.
6. **Placement** — `ABI.md` §5.4's four placements, against what the part actually has.
7. **Honesty** — a package that needs a hardware nonce is refused on a `timer` profile.

Seven checks, all before a byte of payload executes, all returning a code that names the
thing that failed. None of them reference a board name, because none of them need to: the
board is a `BOARD.md` file and the profile is a row.

## 7. What this costs on the smallest part

Nothing, and that is checkable rather than asserted: a profile that implements only the
mandatory ten and chooses `interpreted` is **a 10-entry table of pointers and a byte
string**, which on the 1 KB part is 60 bytes of flash and 0 of RAM beyond the table the
interpreter already holds. Every optional op is a row the profile does not have, and an
absent row costs a `0` in a bitmask — 9 bits of a `u16` — not a missing feature.

The cost model is in `impl/krx/profile.py` and every figure above is printed by a probe.
