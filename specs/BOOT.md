# BOOT — one boot contract, a bootloader per part, and state that survives the failure it exists for

**Status:** current, v2. Implementation in [`impl/boot/`](impl/boot/), checked by
`./impl/run_tests.sh` groups 40, 42 and 44. Generalises kern's `KBHP` handoff envelope, its
`packages/sys/multiboot` slot manager, its `flashcore` image validator and its `boot.rs`
crash ledger into one contract — and v2 is the version that stops being about kern's
platform.

**One sentence:** a boot is a **state machine over a slot table**, the slot table is data
on the medium, the state that must survive a failed flash lives in a region no update
touches, and **the platform supplies geometry and an architecture row from this spec's own
table** — which is why the same contract runs on an 8 KB vendor bootloader that has never
heard of it, a two-slot M4, a RISC-V part with no vector table, and a board whose firmware
arrives over the network.

**What is portable and what is not, stated once so it is not hunted for:**

| layer | portable? | why |
|---|---|---|
| §2–§9 the slot table, the state record, §4's nine-state machine | **yes, exactly** | nothing in it names an instruction set, a vendor or a flash geometry |
| §12 the entry contract | **by row** | how a CPU decides where to start is architecture, and there are seven rows |
| §10.2 the validation points | **by row + three universal** | bounds, CRC and the option-byte scan are universal; stack pointer and reset vector are ARM's, and §12 says which architectures have an equivalent |
| §11 the image carriers | **yes** | a file format does not care what executes it |
| §13 conformance levels | **yes, and this is the adoption mechanism** | a platform claims a level, and the level is derived from its geometry |

**The first version of this document failed its own objective**, and the failure is worth
recording because it is the failure mode of every spec in this field: its "six validation
points" were **ARM's** six points — a stack pointer in word 0, a reset vector in word 1, a
Thumb bit that only ARM has, an option-byte key only some STM32-class parts define — offered
as universal. Any RISC-V, AVR or Xtensa port would have had to fork §10 to conform, and a
spec people fork is a spec nobody adopts. §12 is the repair, and group 44 asserts that each
of the seven architecture rows is checked to the depth its entry convention allows and not
one step further.

---

## 0. What this is and is not

It is **not** a bootloader. A bootloader is code for one part, written by whoever has the
part. This is the contract between that code and everything above it: what a slot is, what
a handoff says, what happens after a power cut at byte 400,000 of an install, and how a
host asks for anything.

Three properties make it portable, and all three are decisions rather than abstractions:

1. **The part supplies geometry; the spec supplies the state machine.** `BOOT` never
   mentions a flash address. A platform declares `(base, sector, page, slots)` and the
   state machine follows.
2. **Every state that matters is in one 64-byte record that is written last.** A
   half-written update is not a state — it is the *absence* of the new record.
3. **The contract is implementable by code that has never heard of it.** `KBHP`'s best
   property is that a vendor bootloader with no concept of a handoff still boots, because
   the envelope is ignored when its checksum does not match.

## 1. The four layers, and what each one may assume

| layer | size | who writes it | what it may assume |
|---|---|---|---|
| **L0 boot ROM** | in silicon | the vendor | nothing; it is not ours |
| **L1 first stage** | ≤ 10 KB | the vendor, or a replacement | a vector table and a flash controller |
| **L2 handoff** | 64 B | everybody | L1 will ignore it if the checksum is wrong |
| **L3 the image** | one slot | `BACKPLANE.md` | nothing about L1 at all |

**The budget is a floor the contract must fit under on the worst platform it claims, and
the number below comes from a platform, not from the contract.** Two first stages that
exist in the tree this set was measured against, both read from `abi/src/platform.rs` and
subtracted rather than quoted:

| part | first stage ends at | app base | first stage |
|---|---|---|---|
| UV-K1 / K5v3 | `0x0800_2700` | `0x0800_2800` | **9,984 B** |
| UV-K10 Pro | — | `0x0800_2000` | **8 KiB** |

The two app bases differ by **2,048 B**, and that difference is the argument for a
geometry-driven contract: the same firmware ships to both radios and lands 2 KB apart. A
contract that needs more than the smaller first stage cannot exist on that part, so L2 and
L3 together get 10 KB and the *state machine* gets none of it — a bootloader that must
implement a state machine in its first stage is a bootloader that has to be replaced, which
is the thing §9 refuses to require.

## 2. Slots: a table, not a convention

A slot is `(base, size, image_crc, image_len, state, version_major, version_minor, flags)`
— **eight fields, 20 bytes**, and the widths are a list in `impl/boot/slot.py` rather than
a total somebody typed. The table lives where the medium says, not at a fixed address:

```
[[boot]]
first_stage   = 0x000000
slots         = [0x021000, 0x081000]     # two app slots
slot_size     = 0x060000                 # 384 KiB each
state_record  = 0x020000                 # 64 B, one sector, never erased by an update
scratch       = 0x080000                 # one sector for staging a page
```

**There is no `name` field, and that is a deliberate refusal.** kern's `MbSlot` is
`char name[20] + u32 size` — 24 B × 12 slots = **288 B**, of which 240 are free-form text
sitting in a structure a bootloader reads before there is a filesystem to resolve a name
against. A name belongs to the file that carries the image; the boot needs an address, a
length, and whether the contents are trusted.

**One slot or two is data, not a code path.** A part with room for two slots gets A/B; a
part with room for one gets an in-place update guarded by the state record; a part with
**no writable flash at all** gets `slots = []` and the contract degenerates to "there is
nothing to update", which is a legal and common answer. That single fact — that `slots = []`
is representable — is what makes this universal rather than a handheld-radio spec.

**And `slots = []` is not the same as "this part is uninteresting".** Three geometries the
first version of this document handled badly, and the fix for each is data rather than a
section:

| geometry | who it is | what the contract does |
|---|---|---|
| `slots = []`, writable ✗ | mask-ROM 8-bit, locked part, final product | the record still exists and still holds the **version and health** of the running image, so a host can ask what is in there and be told the truth. The answer to "can I update" is a refusal that names the reason (§6 `NoSpace`), not a silence |
| one big slot, no second bank | M0+ with 64 KB and a 1 KB page | in-place update, `REQUIRES_BACKUP` set by the table, resume from the sector boundary. Level 1 |
| a slot **larger than RAM** | any part where the image streams and is not buffered | the install is a stream with a rolling CRC (§4), so "the image does not fit" is never a condition — only "the image does not fit the *slot*" is |
| the vendor's own layout, unchangeable | 99 % of shipped hardware | the slot table describes *the vendor's* partitions, including the ones the boot must never write, and `protected` makes them refusals |

## 3. The state record: 64 bytes, written last, and the only thing a boot reads

```
 0  u32  magic          "FBO0"
 4  u8   version        this spec's version
 5  u8   boot_slot      which slot the next boot enters
 6  u8   boot_mode      normal | recovery | dfu | selftest | rollback
 7  u8   strikes        consecutive failed boots, capped at 3
 8  u32  confirmed_crc  the CRC of the image that last booted and confirmed
12  u32  confirmed_len
16  u32  pending_crc   the image being installed, or 0
20  u32  pending_len
24  u8   pending_slot
25  u8   pending_state  none | writing | verifying | ready | failed
26  u16  last_error    a BOOT error code (§6)
28  u32  generation     increases on every successful boot
32  u32  crc32          over bytes 0..32   ← the head seal
36                              ── tail begins ──
```

**Why two seals in one line.** 36 B + 24 B + 4 B = 64 = one cache line on every part in
scope, and the 64 is not negotiable because the record must be a whole number of the
smallest erase unit anybody has. The 24 trailing bytes are **not reserved** — this spec
assigns every one of them (§3.1), because this set bans an unassigned byte and a record
that grows by "reserved" every revision is a record that breaks its own CRC as soon as a
reader two revisions behind tries to verify it. Head fields are frozen at v1; tail fields
are additive, and the second seal means a reader that predates a tail field still verifies
the head it understands instead of rejecting the whole record.

### 3.1 What the trailing 24 bytes hold

| bytes | field | why it is here and not elsewhere |
|---|---|---|
| 36..40 | `install_id` | lets a host resume a transfer it started (`RIGWIRE.md` §7) |
| 40..44 | `txn_bytes` | how far the last install got, so a resume is a number |
| 44..48 | `image_target` | the target the pending image is for; refuses a wrong-board install |
| 48..52 | `rollback_crc` | the image to fall back to, verified before it is trusted |
| 52..56 | `boot_count` | monotonic, so wear and reliability are both measurable |
| 56..58 | `last_boot_ms` | how long the last boot took, in ms, saturating at 65,535 |
| 58..60 | `flags` | see §3.2 |
| 60..64 | `crc32_tail` | over bytes 36..60 |

### 3.2 Flags, and the one that matters

| bit | flag | meaning |
|---|---|---|
| 0 | `REQUIRES_BACKUP` | a host must have taken a backup before this install; the boot refuses otherwise |
| 1 | `CALIB_KEEP` | the install must not touch `BOARD.md` §6.2's protected regions |
| 2 | `SIGNED` | the image carries a seal that was verified before `pending_state = ready` |
| 3 | `DRYRUN_ONLY` | the slot is a rehearsal; never booted |
| 4 | `HARD_ROLLBACK` | on failure, do not retry: go straight to `rollback_crc` |

`REQUIRES_BACKUP` and `CALIB_KEEP` are the two safety properties Ferrite and kern both
implemented independently and neither could enforce on a third-party tool. Here they are
bits in a record that the *boot* checks, so a tool cannot skip them by not implementing them.

## 4. The state machine: nine states, five transitions that can fail

```
        ┌──────── write ────────┐
        │                       ▼
   none ──► writing ──► verifying ──► ready ──► booting ──► confirmed
              │             │           │          │
              └── failed ◄──┘           └──────────┴──► rollback
```

| transition | when it is written | what a power cut there means |
|---|---|---|
| `none → writing` | before the first erase | nothing happened; the slot is unchanged |
| `writing → writing` | every **sector boundary**, not every page | resume from the last whole sector |
| `writing → verifying` | after the last byte and its CRC | the image is complete and unverified: verify on next boot |
| `verifying → ready` | after a full read-back CRC | the image is good; it is still not booted |
| `ready → booting` | on the boot that tries it | a cut here is a **failed boot**, which is the case the strikes counter exists for |
| `booting → confirmed` | after the package confirms itself | the slot is now the confirmed image |
| `booting → rollback` | after 3 strikes | fall back to `rollback_crc` |

**Three strikes, not one.** A single failed boot is usually a bad image *or* a flat
battery, and rolling back on both means a user with a low battery loses their working
firmware. Three, with each strike written to the record before the boot is attempted,
distinguishes "this image does not work" from "this boot did not work". kern learned this
the hard way — its `boot_strikes` field exists because a one-strike policy bricked a radio.

## 5. Handoff: what a running system tells the bootloader, in 64 bytes

kern's `KBHP` envelope is the best-designed 64 bytes in the tree and this spec keeps its
shape, because the shape solves a real problem: **telemetry must update while the header
stays sealed.**

```
 0  48 B  request  — sealed by a checksum at 0x2C, includes: command, target id,
                     origin tag, battery, app base, bootloader version
48  16 B  live     — status, error, pages done, pages total, elapsed, boot strikes
```

The split is the point: a bootloader writes a progress counter into the live block 30
times a second and never invalidates the signed request. Any other layout means either
re-checksumming a request a thousand times or not having telemetry.

Seven commands, and they are the complete set because each one is a *reason a system
stops being a system*:

| # | command | what the bootloader does |
|---|---|---|
| 1 | `EnterDfu` | stop running the image; wait for a host on any transport |
| 2 | `RestoreGolden` | write the immutable recovery image back over the app slot |
| 3 | `UartRescue` | a text console on the UART, no display, no storage |
| 4 | `VerifyOnly` | read the app slot and compare CRCs; reboot without writing |
| 5 | `MscDfu` | appear as a USB mass-storage drive containing a file to drop |
| 6 | `RamExec` | run an image from RAM without touching flash (zero wear) |
| 7 | `Selftest` | exercise RAM, flash and each transport, and report |

## 6. Errors: seven, and each is a different action for a user

A boot failure is the one moment a user cannot debug anything, so the error code has to
say what to *do*, not what went wrong:

| code | name | the sentence a host shows |
|---|---|---|
| 0 | `None` | — |
| 1 | `BadTarget` | "this image is for a different radio" |
| 2 | `BadIntegrity` | "the image is corrupt; try the download again" |
| 3 | `LowBattery` | "charge the radio and retry; nothing was written" |
| 4 | `NoSpace` | "the image does not fit this slot" |
| 5 | `ProtectedRange` | "the image would overwrite factory calibration; refused" |
| 6 | `NoRollback` | "this image failed and there is no previous image to return to" |

`ProtectedRange` is shared with `FILESYSTEM.md` §4.2 by name and by number, because it is
the same refusal at a different layer: the storage layer will not write somebody else's
flash and neither will the boot.

## 7. Multi-boot: more than two images, without a convention

`slots` is a list, so "multiboot" is not a special case. Three uses fall out of the same
table:

- **A/B** — two slots, alternate, roll back on strikes.
- **Golden + working** — slot 1 is immutable; `RestoreGolden` copies it into slot 0.
- **N images with a selector** — the bootloader chooses by `boot_slot` in the record, and
  a package can request a one-shot boot into a diagnostic image by writing `boot_slot`
  with `boot_mode = selftest` and `flags.HARD_ROLLBACK`.

The selector is **one byte in the record**, not a menu in the bootloader, because a
bootloader with a menu is a bootloader with a UI framework, and that is how an 8 KB first
stage becomes 40 KB.

## 8. What this costs, and what it refuses to cost

| item | bytes | on the smallest part |
|---|---|---|
| state record | 64 | 64, in one sector it already has |
| handoff envelope | 64 in RAM | 64, scratch, reused |
| slot table | 12 + **20** per slot | 52 B for two slots, 32 B for one |
| first-stage code that implements it | **0 required** | a vendor bootloader ignores it and still boots |

The last row is the design. **A part whose first stage cannot be changed is not excluded
from this contract**; it gets one slot, no rollback, and `RestoreGolden` degrades to
`NoRollback` — and the host learns that from the state record before it starts a transfer,
rather than from a brick.

## 9. The one thing this spec will not do

It will not describe how to *replace* a vendor first stage. That is per-part, per-vendor,
occasionally per-batch silicon, and a spec that claimed otherwise would be a spec that
bricks radios. `BOOT` describes what the replacement must implement so that everything
above it — `BACKPLANE.md`'s releases, `RIGWIRE.md`'s transfers, `RUNTIME.md`'s profiles —
does not care whether it was replaced.

## 10. The image: detected by content, validated before a byte is written

Two questions come before the state machine can start, and a spec that skips them is a
state machine that confidently installs garbage.

### 10.1 Detection, and the format that must never be a default

kern's `sdk/flashcore` is the best-designed code in its tree and this section generalises
three of its properties. It also has one defect that is worth more than the three:

```c
    /* 6. Quansheng XOR-obfuscated updater image (non-ARM first words, >= 16 KB) */
    return FC_FMT_QS_PACK;
```

**That is a fall-through, not a detection.** Anything that is not KFW, UF2, Intel HEX,
S-record or a plausible ARM vector table is classified as "Quansheng XOR-obfuscated" and
then *decoded* — so a truncated download, a text file, or an unrelated sector becomes
firmware, silently, because the last branch is the one that matched nothing.

The fix is structural rather than a guard clause: **there is no default format.**

| id | format | decided from | positive test |
|---|---|---|---|
| 1 | `KFW` | 8 B | first four bytes `KFW1` |
| 2 | `KRX` | 8 B | first four bytes `KRX1` |
| 3 | `UF2` | 8 B | **both** magic words `0x0A324655` and `0x9E5D5157` |
| 4 | `IHEX` | 11 B | `:` then a two-digit length that parses **and is in 1..255** |
| 5 | `SREC` | 2 B | `S` then `0`..`3` |
| 6 | `RAW_ARM` | 8 B | SP 4-aligned in SRAM, reset vector odd and in flash |
| 7 | `QS_PACK` | 8 B | apply the 128-byte stream, **then** ask test 6 |

kern's Intel HEX test accepts `':'` and nothing else, so a log line beginning with a colon
is firmware. Ours parses the length and bounds it. kern's Quansheng test is last in a
fall-through; ours is last in an order and *positive* — it transforms and then validates.
An unrecognised head returns `Unknown` and the caller gets `BadFormat` naming what was
tried, which is a sentence a user can act on.

**Every format is decided from at most 11 bytes**, so a host that sends a header is
answered before the body is transferred — which is what lets `RIGWIRE` refuse a 2 MB
download after 11 bytes instead of after 2 MB.

### 10.2 The six points, and the two this set adds

kern's `fc_validate_arm_image` checks, in this order, before a single page is erased:

| # | point | refusal |
|---|---|---|
| 1 | the image fits the slot, and a guest image stops at `kboot_base` | `SizeOverflow` |
| 2 | stack pointer is 4-aligned and inside SRAM | `BadMsp` |
| 3 | reset vector has the Thumb bit set | `BadResetVector` |
| 4 | reset vector's target is inside the slot | `BadResetVector` |
| 5 | no word in page 0 is an option-byte key | `OptByteHazard` |
| 6 | battery is above the floor, or USB is present | `LowBattery` |

Points 5 and 6 are the ones nobody else does and both are the difference between a refusal
and a brick. Point 5 is a **scan**: PY32F071's `FLASH_OPTKEY1`/`2` are `0x0819_2A3B` and
`0x4C5D_6E7F`, and an image containing either will, if executed, unlock the option bytes
and let a later erase take the readout protection with it. The keys are per-part, so they
are *parameters* of `Bounds` and not constants in this spec. Point 6 exists because a
brownout during an erase is the actual mechanism by which radios die.

The two this set adds:

| # | point | refusal |
|---|---|---|
| 7 | the slot's `REQUIRES_BACKUP` flag is satisfied | `ProtectedRange` |
| 8 | the target id in the record matches the image's | `BadTarget` |

Both are `BOOT.md` §3's flags doing work at validation time instead of at documentation
time, and both are refusals a *tool* cannot skip by not implementing them.

Everything here is checked in group 43 against a real vector table derived from
`platform.Platform`, not against a hand-written blob.

## 11. Three ways to carry the same bytes, and one assertion

A host that writes firmware writes one of three things, and each exists because a different
host already speaks it: a **binary** (`BOOT`'s own `.img`, and every vendor's), **Intel
HEX** (every STM32 tool), and **S-record** (older and automotive toolchains). A universal
boot spec does not get to pick.

So the spec's claim is not that any of them is better. It is that **all three reconstruct
the same bytes**, which is the only property that matters and the only one worth a test:

| carrier | header or overhead | how a hole is caught |
|---|---|---|
| binary | 0 B | the length in `RIGWIRE`'s transfer, and the CRC in the record |
| Intel HEX | 11 B per record + 1 end record | per-record checksum, and the address must be **contiguous** |
| S-record | 10 B per record + 1 terminator | per-record checksum, and the address must be **contiguous** |

**Contiguity is a requirement, not an observation.** Neither format guarantees it — both
can describe sparse images — and a boot that reassembles a sparse image into a dense slot
writes every hole as whatever was in the buffer. So a parser here accepts a gap only if the
slot table says the gap is intentional (`state = SLOT_DIRTY`), and otherwise refuses.
kern's `fc_ihex_parse_line` checks the 8-bit checksum and nothing else, which is correct
for a line parser and insufficient for a boot.

`.pkg` wraps a payload in **18 bytes**: `KRX1` + version 1 B + length 3 B + base 4 B +
board 2 B + CRC-32 4 B. Eighteen and not twenty, because rounding the CRC onto a four-byte
boundary would cost two pad bytes and this set does not have pad bytes.

## 12. The entry contract is per architecture, and it is a table

There are seven rows. **Adding an eighth is adding a row**, and no line of the state
machine changes, because the state machine does not know which row it is running under.

| key | entry convention | what a validator can check | relocatable |
|---|---|---|---|
| `armv6-m` | SP in word 0, reset in word 1, Thumb bit | SP alignment and range; reset target and its low bit | **yes**, by rewriting two words |
| `armv7-m` | identical to v6-M | same | yes |
| `riscv32` | execution starts at the base | the first instruction is `jal x0` (opcode `0x6F`, `rd` 0); **no** SP and **no** reset vector exist | no |
| `avr8` | first word is a `jmp` | the opcode (low nibble `C`); `rjmp` is a separate variant because it reaches 4 KB | no |
| `xtensa-lx6` | the ROM vector jumps into the image | bounds and CRC only | no |
| `mips32` | entry at base + `0x18` | bounds and CRC only until a build declares its layout | no |
| `opaque` | none readable (ROM boot, MPU-loaded, vendor-staged) | bounds and CRC only, and it **says so** | no |

Three consequences, and they are the reason this is a section rather than a footnote:

**"Only bounds and CRC" is a legitimate answer.** Five of the seven rows cannot validate an
entry point, and the spec says so instead of inventing a check. A part with an unreadable
entry convention is not a second-class platform here — it gets Level 1 or 2 with a truthful
`Unsupported` on the one check it cannot run, which is a better deal than any vendor
bootloader offers it.

**Relocation is declared, not attempted.** Only ARM's row can move an image by rewriting
its entry words. Everything else refuses `relocate()` with an exception, because a
"relocated" image whose first instruction still jumps at the old base is a brick that boots
far enough to look alive — the worst failure mode there is.

**The vocabulary is shared with `RUNTIME.md`.** These seven keys are the same registry ids a
profile carries, so a platform that can run a package can boot one and the two registries
cannot drift. Group 44 asserts the overlap rather than trusting it.

## 13. Conformance levels, which is how a spec gets adopted

A spec that demands A/B rollback from a part with one 4 KB sector gets forked, then
ignored. So conformance is levelled, monotonic, and **derived from geometry rather than
declared by the platform** — a platform that claims Level 2 without two slots is believed
only as far as its geometry allows, which is the standing rule of this whole set.

| level | name | what it must do | typical hardware |
|---|---|---|---|
| 0 | `ReadOnly` | a state record and a slot table, holding the version and health of what runs | mask ROM, locked parts, final product |
| 1 | `InPlace` | one slot, in-place update, the record guards the write, CRC read-back, resume | 16–64 KB parts, one bank |
| 2 | `AB` | two slots, alternating install, rollback after strikes | 128 KB and up |
| 3 | `Multi` | N slots, a golden image, a selector, a selftest image | 256 KB and up, or external flash |

A host reads the level out of the slot table **before it transfers a byte**, so "this radio
cannot do that" arrives after 20 bytes instead of after 2 MB — the same argument as §10.1's
11-byte detection, applied to capability instead of format.

**The minimum for the word *conformant* is Level 0 plus §3's record and §6's error codes:**
a 64-byte record, a 12-byte table header, and a seven-word refusal vocabulary. A bootloader
author on a part with nothing can implement that in a weekend, and once they have, the level
above it is a slot-table edit rather than a rewrite. That is the whole adoption strategy:
**the cheapest useful thing is small enough that there is no reason not to.**
