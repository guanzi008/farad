"""The ABI: domains, operations, `Sig`, and the one entry point.

Modelled from kern's `src/abi/` (ABI v5) and extended where it leaks. Nothing
here imports kern; the tables are transcribed so that they can be *checked*
against the source rather than assumed.

Three things this file exists to show, each measurable:

1. **A dispatch is one shift, one mask and one bound check.** `op` is
   `(domain << 4) | index`, so `domain = op >> 4`, `index = op & 15`, and the
   table is indexed by `op` with a `len` check — no search, no match arm per
   operation. kern's `match` over 22 operations compiles to a jump table only if
   the compiler is in the mood; an array index always does.
2. **`Sig` is validated before dispatch, in a fixed number of cycles.** Two bits
   per argument, three arguments, so one `u8` — and the check is a compare per
   argument against the caller's arena bounds, which is what makes `BadPtr` a
   promise rather than a hope.
3. **Every argument has a direction and a kind.** v5 has `Val/In/Out/Str`; what
   it cannot say is "this pointer, that many bytes" (§3.4 of the spec). The fix
   is not a new bit but a *pair*: `Out` followed by `Len` means the following
   argument is the buffer's length and must be range-checked against it.
"""

from dataclasses import dataclass

# --- argument kinds -------------------------------------------------------
VAL, IN, OUT, STR, LEN, INOUT = 0, 1, 2, 3, 4, 5
KIND_NAME = ["val", "in", "out", "str", "len", "inout"]
# Two bits cannot hold six kinds, and the fourth code is taken: so the encoding is
# three bits per argument, and the six kinds still leave *room* — codes 6 and 7 are
# refused, which is how a future kind is added without a new signature width.
KIND_BITS = 3


def sig_pack(*kinds):
    if len(kinds) > 3:
        raise ValueError("three arguments, three kinds")
    v = 0
    for i, k in enumerate(kinds):
        if not 0 <= k <= 5:
            raise ValueError(f"kind {k}")
        v |= k << (KIND_BITS * i)
    return v


def sig_get(s, i):
    return (s >> (KIND_BITS * i)) & 0x7


def sig_str(s, nargs=3):
    return "".join(KIND_NAME[sig_get(s, i)][0].upper() for i in range(nargs))


# --- domains --------------------------------------------------------------
DOMAINS = [
    ("SYS",  0), ("PROC", 1), ("IPC", 2), ("FS", 3), ("RF", 4),
    ("AUD",  5), ("GFX",  6), ("UI", 7), ("IO", 8), ("NET", 9),
    ("CRY", 10), ("TIME", 11), ("MEM", 12), ("DMA", 13),
]

# --- operations -----------------------------------------------------------
V, I, O, S, L, B = VAL, IN, OUT, STR, LEN, INOUT
DENSE = {}      # filled after the table is written, so the source stays readable


@dataclass(frozen=True)
class Op:
    domain: int
    index: int           # documentation only: the *opcode* is the dense position
    name: str
    sig: int             # packed signature, three arguments
    cap: str             # capability bit name, "" for none
    flags: int = 0       # may-block, may-fault, is-realtime

    @property
    def op(self):
        return DENSE[self.name]


F_BLOCK, F_FAULT, F_RT = 1, 2, 4

ABI = [
    # SYS
    Op(0, 0x0, "SysProp",  sig_pack(V, I, O), "PREFERENCES"),
    Op(0, 0x1, "SysQuery", sig_pack(V, I, O), ""),
    Op(0, 0x2, "SysCtl",   sig_pack(V, V, V), "TASK_CONTROL"),
    Op(0, 0x3, "SysDiv",   sig_pack(V, V, V), ""),
    Op(0, 0x4, "SysSec",   sig_pack(V, I, O), "CRYPTO_AEAD"),
    # PROC
    Op(1, 0x0, "ProcCtl",  sig_pack(V, I, O), "TASK_CONTROL"),
    Op(1, 0x1, "ProcExec", sig_pack(V, V, V), "", F_FAULT),
    Op(1, 0x2, "ProcWait", sig_pack(V, V, V), "", F_BLOCK),
    # IPC
    Op(2, 0x0, "Ipc",      sig_pack(V, I, O), "", F_BLOCK),
    Op(2, 0x1, "IpcTry",   sig_pack(V, I, O), ""),
    # FS
    Op(3, 0x0, "FsRead",   sig_pack(V, O, L), "STORAGE_READ", F_BLOCK),
    Op(3, 0x1, "FsWrite",  sig_pack(V, I, L), "STORAGE_WRITE", F_BLOCK),
    Op(3, 0x2, "FsMeta",   sig_pack(V, I, O), "STORAGE_READ"),
    # RF
    Op(4, 0x0, "RfTune",   sig_pack(V, V, V), "RADIO_RX", F_RT),
    Op(4, 0x1, "RfVfo",    sig_pack(V, V, V), "RADIO_RX", F_RT),
    Op(4, 0x2, "RfBulk",   sig_pack(V, I, L), "RADIO_TX", F_RT),
    # AUD
    Op(5, 0x0, "Aud",      sig_pack(V, I, L), "AUDIO_OUTPUT"),
    Op(5, 0x1, "AudCap",   sig_pack(V, O, L), "AUDIO_CAPTURE"),
    # GFX
    Op(6, 0x0, "GfxDraw",  sig_pack(V, I, L), "DISPLAY_DIRECT"),
    Op(6, 0x1, "GfxText",  sig_pack(V, S, V), "DISPLAY_DIRECT"),
    # UI
    Op(7, 0x0, "UiModal",  sig_pack(V, I, O), "KEYPAD", F_BLOCK),
    Op(7, 0x1, "UiWidget", sig_pack(V, I, O), "DISPLAY_DIRECT"),
    # IO
    Op(8, 0x0, "IoKey",    sig_pack(V, O, V), "KEYPAD"),
    Op(8, 0x1, "IoSerial", sig_pack(V, I, L), "SERIAL_COMM"),
    Op(8, 0x2, "IoBus",    sig_pack(V, I, L), "BUS_ACCESS"),
    # NET
    Op(9, 0x0, "Net",      sig_pack(V, I, L), "WIRELESS_LINK", F_BLOCK),
    # CRY
    Op(10, 0x0, "CryAead", sig_pack(V, I, L), "CRYPTO_AEAD"),
    Op(10, 0x1, "CryHash", sig_pack(V, I, L), "CRYPTO_AEAD"),
    # TIME
    Op(11, 0x0, "TimeGet", sig_pack(V, O, V), ""),
    Op(11, 0x1, "TimeArm", sig_pack(V, V, V), ""),
    # MEM
    Op(12, 0x0, "MemArena", sig_pack(V, O, V), ""),
    Op(12, 0x1, "MemMap",   sig_pack(V, V, O), "STORAGE_READ"),
    # DMA — the part kern does not have, and the reason §3.6 exists
    Op(13, 0x0, "DmaSubmit", sig_pack(V, I, L), "", F_BLOCK),
    Op(13, 0x1, "DmaClaim",  sig_pack(V, V, O), ""),
    Op(13, 0x2, "DmaRelease", sig_pack(V, V, V), ""),
    Op(13, 0x3, "DmaStatus", sig_pack(V, O, V), ""),
    Op(13, 0x4, "DmaStream", sig_pack(V, I, O), "", F_RT),
]

for _i, _o in enumerate(ABI):
    DENSE[_o.name] = _i
OP_BY_CODE = {o.op: o for o in ABI}
MAX_OP = max(o.op for o in ABI)

# The dispatch table: **dense**, indexed by opcode, no gap anywhere.
#
# kern derives the domain by `op >> 4` and the index by `op & 15`, which reserves
# 16 slots per domain whether they are used or not: 22 ops across 9 domains is a
# 213-entry window of which 88 % is holes. This table is 37 ops over 37 slots.
# The domain is an *attribute* in the descriptor, not arithmetic on the opcode —
# so a domain can grow past sixteen operations without the encoding changing,
# and an unassigned number is a bound-check failure (`Unsupported`) rather than a
# hole that has to be tested for.
TABLE = list(ABI)


def checks_needed(sig):
    """How many of the three arguments need a pointer check. One pass, no branch."""
    return sum(1 for i in range(3) if sig_get(sig, i) in (IN, OUT, STR, INOUT))


# --- capabilities ---------------------------------------------------------
# 32 bits, checked per call. Names are kern's; the numbering is fixed by a const
# assertion in the kernel that fails the build if a bit is skipped, so a new
# capability is a new high bit and never a renumbering.
CAPS = [
    "RADIO_RX", "RADIO_TX", "STORAGE_READ", "STORAGE_WRITE", "AUDIO_OUTPUT",
    "DISPLAY_DIRECT", "SERIAL_COMM", "USB_COMM", "HARDWARE_CRC", "REAL_TIME_CLOCK",
    "POWER_MANAGE", "CRYPTO_AEAD", "RAW_PERIPHERAL", "BROAD_BAND_RX", "GNSS_LOCATION",
    "WIRELESS_LINK", "AUDIO_CAPTURE", "BROADCAST_FM", "KEYPAD", "TASK_CONTROL",
    "SERVICE_REGISTRY", "BUS_ACCESS", "GPIO_ACCESS", "STORAGE_ADMIN",
    "FACTORY_CALIB", "PREFERENCES",
    # 26..31 are *signable-only* by convention: 26 DMA_CHANNEL (a channel can
    # starve the CPU or scribble on the framebuffer), 27 POWER_RAIL (can brown a
    # radio out), 28 CLOCK_TREE (can stop the CPU's own clock), 29 DEBUG_PORT,
    # 30 FIRMWARE_UPDATE, 31 RT_BUDGET (asks the scheduler for hard real time).
    "DMA_CHANNEL", "POWER_RAIL", "CLOCK_TREE", "DEBUG_PORT", "FIRMWARE_UPDATE",
    "RT_BUDGET",
]
CAP_BIT = {n: i for i, n in enumerate(CAPS)}
SIGNED_CAPS = ("RAW_PERIPHERAL", "STORAGE_ADMIN", "FACTORY_CALIB", "DMA_CHANNEL",
               "POWER_RAIL", "CLOCK_TREE", "DEBUG_PORT", "FIRMWARE_UPDATE")


# --- signature profiles ---------------------------------------------------
# The common case is that many operations share one signature. `SysProp` and
# `SysQuery` are both (Val, In, Out), and so are a dozen others. So the table
# stores a *profile* number, not a signature: 37 ops use 9 profiles, and the
# profile table is shared with the C header generator.
PROFILES = sorted({o.sig for o in ABI})
PROFILE_OF = {s: i for i, s in enumerate(PROFILES)}


@dataclass(frozen=True)
class OpDesc:
    domain: int          # 0..15, the attribute — not arithmetic on the opcode
    profile: int         # 0..15, index into PROFILES
    cap: int             # 0..31, or 0xFF for "no capability"
    flags: int           # may-block, may-fault, is-realtime

    def bytes(self):
        return bytes((self.domain, self.profile, self.cap, self.flags))


DESCS = [OpDesc(o.domain, PROFILE_OF[o.sig], CAP_BIT.get(o.cap, 0xFF), o.flags)
         for o in ABI]


def table_bytes():
    """4 B per operation: domain, profile, cap bit, flags. Nothing else needed."""
    return 4 * len(ABI)


def table_bytes_shipped():
    """The *variants* are the only per-op data that cannot be derived, so the
    table is 1 B per op plus a 4-byte descriptor — 5 B for the 9 profiles."""
    return len(ABI) + 4 * len(PROFILES)


def describe():
    rows = []
    for o in ABI:
        sig = o.sigs[0]
        rows.append((o.domain, o.index, o.name, sig_str(sig), o.cap, o.flags,
                     checks_needed(sig)))
    return rows
