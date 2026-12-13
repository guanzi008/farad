"""The ISA superset relation, computed rather than asserted.

Three reports said the same sentence in different words: *a `thumbv6m` package is
not emulated on a Cortex-M3, it is executed natively, because ARMv7-M Thumb-2 is a
strict superset of ARMv6-M Thumb.* That sentence decides the whole universality
claim in `specs/ABI.md` §6.4 — one artifact, many radios — so it is not allowed to
be a slogan. It is a table here, and the loader rule is derived from the table.

The relation is **not** equality and **not** a chain. It is a partial order over
the ISA registry, and it has exactly one edge that matters for the field:

    armv6-m  ⊂  armv7-m  ⊂  armv7e-m

with every other target incomparable. `rv32imc` does not run `armv6-m` code and
never will, and a format that said otherwise would be lying in the one place a lie
costs a user their device.
"""
from __future__ import annotations

# ISA registry, `specs/ABI.md` §5.1. Kept as numbers so a loader compares bytes.
ISA_NAMES = {
    0x01: "armv6-m", 0x02: "armv7-m", 0x03: "armv7e-m", 0x04: "armv8-m",
    0x11: "riscv32ec", 0x12: "riscv32imc", 0x21: "xtensa-lx6", 0x31: "csky-ck803",
    0x41: "mcs51", 0x42: "proprietary-8bit", 0x51: "aarch64",
}

# ISA_ANY is 0 in the target section: "no requirement, I am pure Thumb-1". It is
# never a *hardware* value — hardware always has a concrete ISA.
ISA_ANY = 0x00

# what instruction one ISA may execute, because the other is a superset of it.
# Only the ARMv6-M -> v7-M -> v7E-M edges exist, and they exist for a stated reason:
# every 16-bit Thumb encoding legal on M0+ is bit-identical on M3, and the 32-bit
# Thumb-2 encodings the M0+ permits (BL, MSR/MRS, barriers, LDR.W) are legal and
# identical on M3. ARMv7E-M adds the DSP extension (SMLAL, UMAAL, ...) on top of
# ARMv7-M, which is why the order is a chain and not a fan.
RUNS_ON = {
    0x01: (0x01, 0x02, 0x03, 0x04),   # Thumb-1 everywhere ARM
    0x02: (0x02, 0x03, 0x04),         # Thumb-2 on v7-M, v7E-M, v8-M
    0x03: (0x03,),                    # DSP instructions exist only on v7E-M
    0x04: (0x04,),                    # v8-M is not promised to take v7-M binaries
    0x11: (0x11,), 0x12: (0x12,), 0x21: (0x21,), 0x31: (0x31,),
    0x41: (0x41,), 0x42: (0x42,), 0x51: (0x51,),
}


def admits(pkg_isa: int, pkg_kind: int, hw_isa: int) -> tuple:
    """Can a package built for `pkg_isa` run on hardware whose ISA is `hw_isa`?

    Returns `(ok, why)`. The three lines are the whole loader rule, and each one
    is a different claim:

      * bytecode (`kind` 3) is ISA-free *because it is not machine code*;
      * `isa == 0` is "pure Thumb-1, no requirement" — admissible only on ARM,
        never on RISC-V, so it is not the same thing as bytecode and must not be
        treated as if it were;
      * otherwise the package's ISA must be in the hardware's `RUNS_ON` set.
    """
    if pkg_kind == 3:
        return (True, "bytecode: ISA free")
    if pkg_isa == ISA_ANY:
        return (hw_isa in (0x01, 0x02, 0x03, 0x04),
                "isa 0 = pure Thumb-1" if hw_isa in (0x01, 0x02, 0x03, 0x04)
                else f"isa 0 is ARM-only; hardware is {ISA_NAMES.get(hw_isa, '?')}")
    if pkg_isa not in ISA_NAMES:
        return (False, f"0x{pkg_isa:02X} is not in the registry")
    if hw_isa in RUNS_ON.get(pkg_isa, ()):
        return (True, f"{ISA_NAMES[pkg_isa]} runs on {ISA_NAMES.get(hw_isa, '?')}")
    return (False, f"{ISA_NAMES.get(pkg_isa, '?')} cannot run on "
                   f"{ISA_NAMES.get(hw_isa, '?')}")


def strict_superset(bigger: int, smaller: int) -> bool:
    """Is `bigger` a strict superset of `smaller` — i.e. does code for `smaller`
    run on `bigger` while code for `bigger` does not run on `smaller`?"""
    return smaller in RUNS_ON.get(bigger, ()) and bigger not in RUNS_ON.get(smaller, ())


def edges() -> list:
    return [(a, b) for a, run in RUNS_ON.items() for b in run if a != b]
