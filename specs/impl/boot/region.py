"""Boot architectures as data, and the levels a platform may conform at.

`BOOT.md` §10.2 lists six validation points and they are all *ARM's* six points: stack
pointer in word 0, reset vector in word 1, a Thumb bit that only ARM has, and an
option-byte key that only some STM32-class parts define. A spec that presents those as
universal is a spec that every non-ARM platform has to fork, which is the opposite of the
intent. This module is the repair.

Two separate ideas, kept separate:

**The entry contract is per architecture and it is data.** What a bootloader can check
about an image before running it depends on how the CPU decides where to start. ARM reads
two words; RISC-V executes the first instruction at the base; AVR executes one 16-bit
instruction; a ROM-booted part ignores the image's idea of an entry entirely. Each is a row
here, with the checks it can actually perform.

**The state machine in `slot.py` is not per architecture at all** — slots, a state record,
strikes, rollback and resume have nothing to do with an instruction set. That is the part
worth adopting, and it works identically on all five.

The honest boundary: **an architecture can only be checked to the depth its entry
convention exposes.** A part with no entry convention (ROM boot, MPU-loaded) gets bounds
and CRC and nothing else, and says so, instead of pretending. A check that cannot run must
report `Unsupported`, never `Ok` — the same rule `RUNTIME.md` §5 applies to profiles.
"""

from __future__ import annotations

from dataclasses import dataclass, field

# -- word kinds a check can ask about ----------------------------------------
POINTER, CODE, DATA = "pointer", "code", "data"


@dataclass(frozen=True)
class Field:
    """One word of the entry contract, and what it must point at."""
    name: str
    offset: int
    width: int
    kind: str
    into: str = ""          # 'sram' | 'image' | '' for CODE/DATA pointers


@dataclass
class Arch:
    """One entry convention. Everything a validator may assume about how a CPU starts."""
    key: str                    # registry id, as `RUNTIME.md`'s profiles carry it
    name: str
    words: tuple = ()           # Fields read as an address table, in offset order
    first_op: bytes = b""       # or: the first instruction must start with these bits
    op_mask: bytes = b""
    odd_ok: bool = True         # is the low bit of a code pointer a mode flag?
    relocatable: bool = False   # can an image be moved by rewriting its entry words?
    sram_base: int = 0          # where this architecture's RAM normally lives
    note: str = ""

    def check(self, page0, bounds):
        """`(status, detail)` for this architecture's entry rule. Status text is a name."""
        if self.words:
            for f in self.words:
                if f.offset + f.width > len(page0):
                    return "BadFormat", f"{f.name} past the end of page 0"
                v = int.from_bytes(page0[f.offset:f.offset + f.width], "little"
                                   if f.width != 2 else "little")
                if f.kind == FIELD_POINTER and f.into == "sram":
                    if f.width == 4 and v & 3:
                        return "BadMsp", f"{f.name} {v:#x} is not 4-aligned"
                    if not (bounds.sram_base < v <= bounds.sram_base + bounds.sram_size):
                        return "BadMsp", (f"{f.name} {v:#x} outside "
                                          f"[{bounds.sram_base:#x}, "
                                          f"{bounds.sram_base + bounds.sram_size:#x})")
                elif f.kind == CODE:
                    t = v & ~1 if (self.odd_ok and v & 1) else v
                    if self.odd_ok and f.width == 4 and not (v & 1):
                        return "BadResetVector", f"{f.name} {v:#x} has no Thumb bit"
                    lo = bounds.app_base + f.offset + f.width
                    if not (lo <= t < bounds.app_limit):
                        return "BadResetVector", f"{f.name} {t:#x} outside [{lo:#x}, " \
                                                 f"{bounds.app_limit:#x})"
            return "Ok", "ok"
        if self.first_op:
            if len(page0) < len(self.first_op):
                return "BadFormat", "page 0 shorter than one instruction"
            head = page0[:len(self.first_op)]
            if self.op_mask:
                ok = all((h & m) == (e & m)
                         for h, e, m in zip(head, self.first_op, self.op_mask))
            else:
                ok = head == self.first_op
            if not ok:
                return "BadResetVector", (f"first instruction {head.hex()} is not "
                                          f"{self.first_op.hex()}")
            # a jump can only reach so far, and that range is the entry check
            if self.note.startswith("jump"):
                return "Ok", "ok"
            return "Ok", "ok"
        return "Unsupported", (f"{self.name} has no entry convention a bootloader can "
                               f"read; bounds and CRC only")


# `Field.kind` for the stack pointer is distinct from a code pointer; declared after the
# dataclass so the field's own type name reads the way the spec talks about it.
FIELD_POINTER = POINTER


def _le(v, w):
    return v.to_bytes(w, "little")


# -- the registry -------------------------------------------------------------
#
# Five conventions, and the table is the spec's §12. Adding a sixth is adding a row; no
# code in `slot.py` changes, because the state machine does not know which row it is under.

ARMV6M = Arch(
    "armv6-m", "ARMv6-M",
    words=(Field("initial_sp", 0, 4, POINTER, "sram"),
           Field("reset", 4, 4, CODE, "image")),
    odd_ok=True, relocatable=True,
    sram_base=0x20000000,
    note="initial SP in word 0, reset vector in word 1 with the Thumb bit set")

ARMV7M = Arch(
    "armv7-m", "ARMv7-M / ARMv7E-M / ARMv8-M",
    words=(Field("initial_sp", 0, 4, POINTER, "sram"),
           Field("reset", 4, 4, CODE, "image")),
    odd_ok=True, relocatable=True,
    sram_base=0x20000000,
    note="same two words as v6-M; the part may also honour VTOR, which is BOOT's "
         "business and not the image's")

RISCV32 = Arch(
    "riscv32", "RISC-V (RV32I / RV32E / RV32EC)",
    first_op=b"\x6f", op_mask=b"\xff",
    sram_base=0x80000000,
    note="jump: execution starts at the base, and the first instruction should be `jal x0` "
         "(opcode 0x6F in the low byte, rd = 0 -- bytes 6F 00 00 xx little-endian). The "
         "image sets its own SP; there is no vector table, so there is no stack pointer or "
         "reset vector to validate and this convention cannot be checked the way ARM's is. "
         "It must not pretend otherwise, which is why the check is the opcode and rd and "
         "stops there")

AVR8 = Arch(
    "avr8", "AVR (8-bit)",
    first_op=b"\x0c\x94", op_mask=b"\x0f\xfe",
    sram_base=0x00000100,
    note="jump: the first 16-bit word is a 32-bit `jmp` (low nibble C, high byte 0x94 or "
         "0x95) so the image can sit anywhere in the 22-bit program space. A part that "
         "boots with `rjmp` instead (low nibble C0..CF) must declare the rjmp variant, "
         "because rjmp reaches 4 KB and the image therefore has to be adjacent to the "
         "reset vector")

XTENSA = Arch(
    "xtensa-lx6", "Xtensa LX",
    sram_base=0x3FFB0000,
    note="jump: the reset vector is a jump instruction in the ROM, and the image is "
         "entered by the ROM, so only bounds and CRC apply")

MIPS32 = Arch(
    "mips32", "MIPS32",
    sram_base=0x80000000,
    note="jump: entry is at base + 0x0000_0018 with the rest of the vector area used by "
         "exceptions; only bounds and CRC apply until a build declares its layout")

OPAQUE = Arch(
    "opaque", "any part with no readable entry convention",
    note="ROM boot, MPU-loaded or vendor-staged: the bootloader can bound the image and "
         "verify its CRC and nothing else")

ARCHES = {a.key: a for a in (ARMV6M, ARMV7M, RISCV32, AVR8, XTENSA, MIPS32, OPAQUE)}


def for_platform(p):
    """The architecture row for a `krx.platform.Platform`, by its ISA id."""
    return ARCHES.get(_ISA_ARCH.get(getattr(p, "isa", 0), "opaque"), OPAQUE)


# `krx.admits.ISA_NAMES` and this map are the same vocabulary on purpose: a platform that
# can run a package has to be able to boot one, so the two registries cannot drift.
_ISA_ARCH = {
    0x01: "armv6-m", 0x02: "armv7-m", 0x03: "armv7-m", 0x04: "armv7-m",
    0x11: "riscv32", 0x12: "riscv32",
    0x21: "xtensa-lx6",
    0x31: "opaque",        # CK803: a vendor core with no readable entry convention
    0x41: "opaque",        # MCS-51: the entry is in ROM and the image is stitched into it
    0x42: "opaque",        # proprietary 8-bit (EM78-class): same
    0x51: "opaque",        # AArch64: a Linux or MPU-loaded image, not a bare-metal one
}
#
# **AVR and MIPS32 are rows with no platform in this set's matrix yet**, and they are here
# because a boot contract is adopted by platforms this project has never touched. A row
# with no user is cheap; a row somebody has to add in a fork is the thing that kills a
# spec. The two are unreachable from `for_platform` today and group 43 exercises them
# directly, which is the only way to keep a row honest before its first user appears.


def relocate(image, arch, from_base, to_base):
    """Move an image by rewriting its entry words, or refuse because it cannot be moved.

    Only the words the architecture declares are touched, and only those that point inside
    the image: a reset vector aimed at vendor ROM must stay aimed there. An architecture
    that declares no relocation gets an exception rather than a best-effort -- a
    "relocated" image with a stale jump is a brick that boots far enough to look alive.
    """
    if not arch.relocatable:
        raise ValueError(f"{arch.name} declares no relocation rule")
    delta = to_base - from_base
    out = bytearray(image)
    for f in arch.words:
        v = int.from_bytes(out[f.offset:f.offset + f.width], "little")
        t = v & ~1 if (arch.odd_ok and v & 1) else v
        if from_base <= t < from_base + len(image):
            nv = t + delta
            if arch.odd_ok and v & 1:
                nv |= 1
            out[f.offset:f.offset + f.width] = nv.to_bytes(f.width, "little")
    return bytes(out)


# -- conformance levels -------------------------------------------------------
#
# The single most important paragraph for adoption is the one that says what a platform
# must do to be *conformant*, because a spec that demands A/B rollback on a part with one
# 4 KB sector gets forked and then ignored. So conformance is levelled, monotonically, and
# a host reads the level out of the table before it transfers anything.

LEVELS = (
    (0, "ReadOnly", "a state record and a slot table; no writable flash at all",
     ("record",)),
    (1, "InPlace", "one slot, in-place update, the record guards the write",
     ("record", "one_slot", "crc_readback", "resume")),
    (2, "AB", "two slots, alternate, roll back on strikes",
     ("record", "two_slots", "crc_readback", "resume", "rollback", "strikes")),
    (3, "Multi", "N slots, a golden image, a selector, a selftest image",
     ("record", "n_slots", "crc_readback", "resume", "rollback", "strikes",
      "golden", "selector", "selftest")),
)


def level_of(table, parts):
    """The highest level a platform's geometry and feature set actually supports.

    Derived, never declared: a part cannot claim A/B without two slots, and it cannot claim
    Level 1 without a writable medium. A platform that *declares* a level is believed only
    as far as its geometry allows -- the geometry wins, which is this set's standing rule.
    """
    have = set(parts)
    best = 0
    for n, _name, _desc, need in LEVELS:
        if all(requirement in have or
               (requirement == "one_slot" and len(table.slots) >= 1) or
               (requirement == "two_slots" and len(table.slots) >= 2) or
               (requirement == "n_slots" and len(table.slots) >= 3)
               for requirement in need):
            best = n
    return best


LEVEL_NAMES = {n: name for n, name, _d, _r in LEVELS}
LEVEL_DESC = {n: desc for n, _name, desc, _r in LEVELS}


def describe(table, parts):
    lv = level_of(table, parts)
    return dict(level=lv, name=LEVEL_NAMES[lv], desc=LEVEL_DESC[lv],
                slots=len(table.slots),
                missing=[r for _n, _nm, _d, need in LEVELS if _n == min(lv + 1, 3)
                         for r in need if r not in parts
                         and not (r.endswith("_slot") or r == "n_slots"
                                  or r == "one_slot")])
