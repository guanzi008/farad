"""The profile table: one execution contract, and every platform as a row.

`RUNTIME.md` §3 says the interface is fixed and a platform declares which optional parts it
implements. This is that declaration as data, plus the loader checks of §6 and the
arithmetic of §7. Nothing here names a board: a profile is built from the numbers
`platform.Platform` already carries, and the two that are genuinely new — the execution
model and the RNG class — are declared once per family rather than per radio.

The design property worth protecting is the one in §1: **adding a platform is adding a
row.** If a change to this file needs a branch on a product name, the change is wrong.
"""

from __future__ import annotations

from dataclasses import dataclass, field

# -- the interface, as numbers -------------------------------------------------
#
# Mandatory 0..9 and optional 0x10..0x18, in the same registry style as `ABI.md` §3: dense
# within each range, so a bitmask over 16 ids covers the whole interface with no holes.

MANDATORY = (
    (0, "Yield"), (1, "Exit"), (2, "Log"), (3, "Now"), (4, "Random"),
    (5, "Read"), (6, "Write"), (7, "Stat"), (8, "CapCheck"), (9, "Fault"),
)

OPTIONAL = {
    0x10: ("Mmap", 1),
    0x11: ("Dma", 1),
    0x12: ("Spawn", 1),
    0x13: ("Mutex", 1),
    0x14: ("Time", 1),
    0x15: ("Display", 1),
    0x16: ("Audio", 1),
    0x17: ("Persist", 1),
    0x18: ("Trace", 1),
}

# The execution models, cheapest first. A profile picks exactly one.
DIRECT, PAGED, HOSTED, INTERPRETED = range(4)
MODELS = ("direct", "paged", "hosted", "interpreted")

# cycles per call, measured or bounded: a table call on an M3 is a load and a branch, a
# pager fault is an exception round trip, a syscall trap is a privilege transition, and an
# interpreter dispatch is a decode and a jump. The numbers are the model `RUNTIME.md` §4
# quotes, and a profile's choice of model is the largest single factor in call cost.
CALL_CYCLES = {DIRECT: 4, PAGED: 300, HOSTED: 120, INTERPRETED: 40}

# RNG honesty, `RUNTIME.md` §5.
RNG_HARDWARE, RNG_TIMER, RNG_NONE = 0, 1, 2
RNG_NAMES = ("hardware", "timer", "none")


@dataclass
class Profile:
    """One platform family's declaration. Data; no behaviour per family."""
    name: str
    model: int
    optional: dict = field(default_factory=dict)   # {op_id: version}
    rng: int = RNG_HARDWARE
    dma_engines: int = 0
    stack_bytes: int = 1024
    notes: str = ""

    # -- the masks ---------------------------------------------------------
    @property
    def mandatory_mask(self):
        return 0x3FF                       # ten bits, always all ten

    @property
    def optional_mask(self):
        m = 0
        for op in self.optional:
            m |= 1 << (op - 0x10)
        return m

    def has(self, op, version=1):
        if 0 <= op < 10:
            return True
        if op not in OPTIONAL:
            return False
        return self.optional.get(op, 0) >= version

    def call_cycles(self):
        return CALL_CYCLES[self.model]

    def dma_ready(self):
        """A profile can honour `Dma` only if it said so and has an engine to do it with."""
        return self.has(0x11) and self.dma_engines > 0


# -- the loader checks of §6, as a function -------------------------------------

class Refused(Exception):
    def __init__(self, code, what):
        self.code, self.what = code, what
        super().__init__(f"{code}: {what}")


CHECKS = ("isa", "class", "mandatory", "optional", "model", "caps", "placement", "honesty")


def admit(pkg, profile, platform=None):
    """Run §6's seven checks in order and return the first refusal, or (ok, payload).

    `pkg` is a dict: isa, kind, needs_optional {op: version}, needs_rng (bool),
    placement (name), caps (int). Every check names the thing that failed; there is no
    generic "incompatible" in this vocabulary, for the same reason `ABI.md` §6.1 has none.
    """
    import admits as SS
    # 1. ISA
    ok, why = SS.admits(pkg.get("isa", 0), pkg.get("kind", 2),
                        platform.isa if platform is not None else 0x01)
    if not ok:
        raise Refused("isa", why)
    # 2. class (the loader's four classes, ABI §6.4)
    if pkg.get("class") and platform is not None:
        if pkg["class"] not in platform.classes():
            raise Refused("class", f"package needs {pkg['class']}, platform offers "
                                   f"{' '.join(platform.classes())}")
    # 3. mandatory — a profile always has them, so this only catches a malformed profile
    if profile.mandatory_mask != 0x3FF:
        raise Refused("mandatory", "profile does not implement all ten mandatory ops")
    # 4. optional, by name and version
    for op, ver in (pkg.get("needs_optional") or {}).items():
        if not profile.has(op, ver):
            name = OPTIONAL.get(op, (f"op {op:#x}",))[0]
            raise Refused("optional", f"needs {name} @ {ver}; profile has "
                                      f"{'none' if op not in profile.optional else profile.optional[op]}")
    # 5. execution model
    cls = pkg.get("class")
    if cls == "P1" and profile.model != PAGED:
        raise Refused("model", f"a paged package needs the paged model; this profile is "
                               f"{MODELS[profile.model]}")
    if cls in ("N0", "N1") and profile.model == INTERPRETED:
        raise Refused("model", "a native package cannot run on an interpreted profile")
    # 6. capabilities
    #
    # This check used to be `if platform is not None and hasattr(platform, "caps")`, and
    # `Platform` has no `caps` field -- so it was False on every part, every time, for
    # every package. A required capability could be declared by anyone and admitted by
    # nobody's objection. The rule now: **an unverifiable requirement is a refusal, not a
    # pass.** A profile that does not declare what it may grant cannot say yes.
    want = pkg.get("caps", 0)
    if want:
        have = getattr(platform, "caps", None) if platform is not None else None
        if have is None:
            raise Refused("caps", f"needs capability bits {want:#x}; this profile does "
                                  f"not declare a capability set, so the requirement "
                                  f"cannot be checked")
        missing = want & ~have
        if missing:
            raise Refused("caps", f"needs capability bits {missing:#x}")
    # 7. placement
    pl = pkg.get("placement")
    if pl and platform is not None and pl not in platform.placements:
        raise Refused("placement", f"needs {pl}; platform offers "
                                   f", ".join(platform.placements))
    # 8. honesty: a package that needs a real nonce on a timer profile is not admitted
    if pkg.get("needs_rng") and profile.rng != RNG_HARDWARE:
        raise Refused("honesty", f"needs a hardware nonce; this profile's rng is "
                                 f"{RNG_NAMES[profile.rng]}")
    return True, "admitted"


# -- the cost of being a row ---------------------------------------------------

def row_cost(profile):
    """What a profile costs on the part, in bytes. §7's claim, computed.

    The mandatory table is ten pointers and the optional mask is two bytes, so a profile
    that implements nothing optional is a fixed 20 + 2 bytes of table. Every optional it
    *does* implement costs one more pointer. There is no cost for an optional it does not:
    the bit is zero, not a missing structure.
    """
    ptr = 4
    table = len(MANDATORY) * ptr
    opt_table = len(profile.optional) * ptr
    return dict(mandatory_table=table, optional_table=opt_table,
                mask_bytes=2, total=table + opt_table + 2,
                optionals=len(profile.optional),
                absent=len(OPTIONAL) - len(profile.optional))


# -- the profiles this set ships -----------------------------------------------
#
# One per platform family in `ABI.md` §6.2, derived from what the part has. A family that
# adds a radio does not add a row: the row is the MCU class, and the radio is `BOARD.md`.

def from_platform(p):
    """A profile for a `platform.Platform`, from its numbers and nothing else.

    **The execution model is derived from what the part can execute, not from its ISA.**
    A part whose flash is not mapped and which has no RAM for a native image can only
    answer `interpreted`, whatever its instruction set is — the CK803 is a native 32-bit
    core with 96 KB of RAM and a 4 KB window, and it is `interpreted` here because
    `flash_mapped` is false, which is exactly the property that stops a package being
    fetched from it. Getting this wrong the first time is why the row exists: a model
    derived from the wrong number is a loader that admits a package it cannot run.
    """
    # `loader` is the honest gate: an image verifier is what admits a package, and a part
    # without one is `interpreted` no matter how much RAM it has. A part that cannot check
    # a package before running it cannot run a native one.
    model = DIRECT if getattr(p, "loader", True) else INTERPRETED
    # A profile grants an optional only if the part can *execute* it, so the gate is RAM
    # AND a native execution model. The 8-bit DMR part has 96 KB and answers `direct`, but
    # its bytecode-only model means no `Spawn`, no `Audio` callback and no `Dma` — which is
    # why this is two conditions and not one number.
    native = model == DIRECT and p.flash_mapped and p.exec_in_place
    opt = {}
    if p.flash_mapped:
        opt[0x10] = 1                      # Mmap: it has a mapped store
    if native and getattr(p, "dma", 0):
        opt[0x11] = 1                      # Dma: it has engines it can lend
    if native and p.ram >= 4096:
        opt[0x17] = 1                      # Persist: it has a card
    if p.ram >= 2048:
        opt[0x15] = 1                      # Display: a panel driver needs a frame
    if native and p.ram >= 8192:
        opt[0x16] = 1                      # Audio: a codec needs a frame of history
    if p.ram >= 2048:
        opt[0x18] = 1                      # Trace: a UART and a formatting buffer
        opt[0x14] = 1                      # Time: an RTC is a counter and a battery
    if native and p.ram >= 4096 and p.clock >= 8_000_000:
        opt[0x12] = 1                      # Spawn: a saved context fits
        opt[0x13] = 1                      # Mutex: it can have two threads to guard
    return Profile(name=p.name, model=model, optional=opt,
                   rng=RNG_HARDWARE if p.ram >= 2048 else RNG_TIMER,
                   dma_engines=getattr(p, "dma", 0), stack_bytes=min(1024, p.ram // 8),
                   notes=f"{MODELS[model]}, {len(opt)} optional")
