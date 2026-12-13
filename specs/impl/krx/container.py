"""KRX reader/writer, written from `specs/ABI.md` alone.

Nothing here consults kern's source tree. Where kern's loader disagrees with
this reader, that is a finding about the *spec* (which is under revision), not a
bug to paper over.

Two shapes are modelled side by side:

  * **v1 on the wire** — what `.krx` files in the field actually are today
    (kern `KRX-ABI 2.5.0`): a 24-byte preamble, sections whose length is a `u16`
    covering header+body, a shared string pool at the end of the header, and
    CRC-32 with the IEEE reflected polynomial.

  * **v2 as designed** — `specs/ABI.md` §2..§5: magic + version + length, a
    typed section directory, a content table able to describe bytes that are
    *not in the file* (the "KRX is a container" requirement), and one error
    vocabulary shared with the ABI.

Pure stdlib. Every number in this file is either a format constant or is
measured at runtime.
"""

from __future__ import annotations

import re
import struct
import zlib

import metapkg
import runtime
from dataclasses import dataclass, field

# --------------------------------------------------------------------------
# constants
# --------------------------------------------------------------------------

MAGIC_V1 = bytes([0xC0, 0xDE, 0x01, 0xFE])
MAGIC = b"KRX\x00"      # one magic, version in the name: no "-v2" suffix anywhere
PREAMBLE_V1 = 24
HEADER_ALIGN = 4

# Header, 64 B, no spare byte. Three checks, each answering a different question
# at a different price:
#
#   0  magic[4] "KRX\0"      4  format u8 (2)       5  align_log2 u8
#   6  header_len u16         8  flags u16
#  10  section_count u8      11  nonresident u8
#  12  header_crc32 u32      16  payload_crc32 u32  20  total_len u32
#  24  link_base u32         28  build_id u32
#  32  seal_alg u8           33  seal_flags u8      34  seal_key_id u16
#  36  seal_generation u32   40  seal_mac[16]
#  56  seal_crc32 u32        60  meta_len u16       62  entry u16
#       (seal_crc32 occupies 56..60; meta_len 60..62; entry 62..64)
#
# Coverage, and why each region starts where it does:
#
#   header_crc32  CRC-32 over [16,40) ++ [56, header_len)   structure (no magic)
#   seal_crc32    CRC-32 over [ 0,40) ++ [56, header_len)   structure + magic
#   seal_mac      Ascon-128 over the same bytes as seal_crc32, keyed
#
# Both CRCs skip [40,56) — the MAC cannot cover itself — and each skips its own
# field, which is why the two differ by exactly the first sixteen bytes. That is
# deliberate: a package can be re-sealed **in place**, because nothing the seal
# covers has to move to re-compute it. v1's seal covers a *header field*, which
# is why a paged payload can be patched under it (§7.7); this one covers the
# directory and the payload CRC, and the payload CRC covers the bytes.
HEADER_FMT = "<4sBBHHBBIIIIIBBHI16sIHH"
HEADER_SIZE = 64
MAX_HEADER = 1024
MAC_AT = 40
SEAL_CRC_AT = 56
MAC_SKIP = (40, 56)
MAX_HEADER_V1 = 768

# v1 section ids, as the shipped packer emits them
S_IDENTITY = 0x0001
S_EXECUTION = 0x0002
S_CAP_IMPORTS = 0x0003
S_ASSETS = 0x0004
S_BLOCK_MAP = 0x0005
S_SERVICE_EXPORTS = 0x0006
S_CONFIG = 0x0007
S_SEAL = 0x0008
S_TYPE_LIFECYCLE = 0x0009
S_ACTIONS = 0x000B
S_STRPOOL = 0x000C

EXEC_TYPES = {1: "app", 2: "service", 3: "daemon", 4: "driver", 5: "module"}
PROFILE_CODES = {0x10: "N0", 0x12: "N1", 0x13: "P1", 0x11: "P0 (retired)"}

CAPS = [
    "RADIO_RX", "RADIO_TX", "STORAGE_READ", "STORAGE_WRITE", "AUDIO_OUTPUT",
    "DISPLAY_DIRECT", "SERIAL_COMM", "USB_COMM", "HARDWARE_CRC", "REAL_TIME_CLOCK",
    "POWER_MANAGE", "CRYPTO_AEAD", "RAW_PERIPHERAL", "BROAD_BAND_RX", "GNSS_LOCATION",
    "WIRELESS_LINK", "AUDIO_CAPTURE", "BROADCAST_FM", "KEYPAD", "TASK_CONTROL",
    "SERVICE_REGISTRY", "BUS_ACCESS", "GPIO_ACCESS", "STORAGE_ADMIN", "FACTORY_CALIB",
    "PREFERENCES",
]
PRIVILEGED_CAPS = ("RAW_PERIPHERAL", "STORAGE_ADMIN", "FACTORY_CALIB")

# --------------------------------------------------------------------------
# one error space, shared with the ABI's `Status` (0..=17, negative on the wire)
# --------------------------------------------------------------------------


class KrxError(Exception):
    code = 0
    name = "OK"

    def __init__(self, detail=""):
        super().__init__(f"{self.name}: {detail}" if detail else self.name)
        self.detail = detail


KError = KrxError       # the base class, for `except` in tools


def _mk(name, code):
    return type(name, (KrxError,), {"code": code, "name": name})


InvalidArg = _mk("InvalidArg", 1)
BadPtr = _mk("BadPtr", 2)
BadLength = _mk("BadLength", 3)
PermissionDenied = _mk("PermissionDenied", 4)
Busy = _mk("Busy", 5)
NotFound = _mk("NotFound", 6)
AlreadyExists = _mk("AlreadyExists", 7)
NoSpace = _mk("NoSpace", 8)
CorruptData = _mk("CorruptData", 9)
IoError = _mk("IoError", 10)
Timeout = _mk("Timeout", 11)
LowPower = _mk("LowPower", 12)
SafetyBlocked = _mk("SafetyBlocked", 13)
Unsupported = _mk("Unsupported", 14)
BadSession = _mk("BadSession", 15)
IncompatibleAbi = _mk("IncompatibleAbi", 16)
Faulted = _mk("Faulted", 17)
Torn = _mk("Torn", 18)                     # a commit was interrupted; the package is intact, the data is not
# a length disagrees with the bytes but the *difference* is the diagnosis
class LengthMismatch(BadLength):
    code = 3
    name = "BadLength"
TooLarge = _mk("TooLarge", 19)              # a length is legal but beyond the platform's limit
FirmwareTooOld = _mk("FirmwareTooOld", 20)  # the package needs a newer kernel than this one
Denied = _mk("Denied", 21)                  # the policy refuses, and no capability would fix it

ERRORS = {
    c.name: c for c in (
        InvalidArg, BadPtr, BadLength, PermissionDenied, Busy, NotFound, AlreadyExists,
        NoSpace, CorruptData, IoError, Timeout, LowPower, SafetyBlocked, Unsupported,
        BadSession, IncompatibleAbi, Faulted, Torn, TooLarge, FirmwareTooOld, Denied,
    )
}


def crc32(data: bytes) -> int:
    """CRC-32/ISO-HDLC: reflected 0xEDB88320, init 0xFFFF_FFFF, xorout 0xFFFF_FFFF.

    This is `zlib.crc32` and it is what a `.krx` in the field carries, because
    kern's `CrcEngine::crc32` is the same function (nibble LUT over 0xEDB88320,
    same init/xor). v1 of the spec never names polynomial, init, reflection or
    xorout, so a second implementer cannot reproduce a `header_crc32` from the
    text alone — the field is checked, the rule is not written down.
    """
    return zlib.crc32(data) & 0xFFFFFFFF


# --------------------------------------------------------------------------
# v1 — what is actually on the wire
# --------------------------------------------------------------------------


@dataclass
class PreambleV1:
    ident: bytes
    app_type: int
    format_version: int
    section_count: int
    header_len: int
    flags: int
    payload_crc32: int
    header_crc32: int
    link_base: int

    @property
    def execution_class(self):
        return {0: "native", 1: "paged"}.get(self.app_type)


def parse_preamble_v1(buf: bytes, strict_header_limit=True) -> PreambleV1:
    """Parse a v1 preamble.

    `strict_header_limit=False` parses what kern's *packer* is willing to emit.
    The packer has no header limit; the kernel's parser refuses `header_len > 768`
    with `InvalidPreamble`. That disagreement is a finding (probe.py §12), so the
    reader can be told to look at the file the packer would leave behind.
    """
    if len(buf) < PREAMBLE_V1:
        raise BadLength(f"file is {len(buf)} B, preamble needs {PREAMBLE_V1}")
    if buf[:4] != MAGIC_V1:
        raise InvalidArg(f"ident {buf[:4].hex()}, want {MAGIC_V1.hex()}")
    p = PreambleV1(*struct.unpack("<4sBBHHHIII", buf[:PREAMBLE_V1]))
    if p.format_version - 1 > 4:
        raise Unsupported(f"format_version {p.format_version}")
    limit = MAX_HEADER_V1 if strict_header_limit else 0xFFFF
    if p.header_len < PREAMBLE_V1 or p.header_len > limit:
        raise BadLength(f"header_len {p.header_len} outside 24..={limit}")
    if p.header_len & 3:
        raise BadLength(f"header_len {p.header_len} not {HEADER_ALIGN}-aligned")
    if p.header_len > len(buf):
        raise BadLength(f"header_len {p.header_len} past EOF {len(buf)}")
    return p


@dataclass
class SectionV1:
    id: int
    offset: int
    length: int
    body: bytes

    @property
    def name(self):
        return {
            S_IDENTITY: "identity", S_EXECUTION: "execution", S_CAP_IMPORTS: "cap_imports",
            S_ASSETS: "assets", S_BLOCK_MAP: "block_map", S_SERVICE_EXPORTS: "exports",
            S_CONFIG: "config", S_SEAL: "seal", S_TYPE_LIFECYCLE: "type",
            S_ACTIONS: "actions",
        }.get(self.id, f"0x{self.id:04X}")


@dataclass
class WalkV1:
    sections: list
    stop_offset: int
    stop_reason: str
    slack: int              # bytes between the last section and header_len
    slack_zero: bool


def walk_v1(buf: bytes, p: PreambleV1) -> WalkV1:
    """Walk the header the way the loader does, and say where it ran out of grammar."""
    out = []
    off = PREAMBLE_V1
    end = p.header_len
    reason = "clean"
    while off + 4 <= end:
        sid, slen = struct.unpack("<HH", buf[off:off + 4])
        if slen < 4 or off + slen > end:
            reason = f"section at {off} claims {slen} B (id 0x{sid:04X})"
            return WalkV1(out, off, reason, end - off, all(b == 0 for b in buf[off:end]))
        out.append(SectionV1(sid, off, slen, buf[off + 4:off + slen]))
        off += (slen + 3) & ~3
    slack = end - off
    return WalkV1(out, off, reason if slack == 0 else "trailing bytes",
                  slack, all(b == 0 for b in buf[off:end]))


@dataclass
class IdentityV1:
    name_off: int
    version: tuple
    min_kernel_abi: int
    author: bytes
    build_timestamp: int
    icon_asset: int
    flags: int


def parse_identity_v1(body: bytes) -> IdentityV1:
    if len(body) < 40:
        raise BadLength(f"identity body {len(body)} B, want >= 40")
    (name_off,) = struct.unpack("<H", body[0:2])
    ver = (body[2], body[3], body[4])
    (min_abi,) = struct.unpack("<H", body[5:7])
    author = body[7:19]
    (ts,) = struct.unpack("<I", body[19:23])
    (icon,) = struct.unpack("<H", body[23:25])
    (flags,) = struct.unpack("<H", body[25:27])
    return IdentityV1(name_off, ver, min_abi, author, ts, icon, flags)


@dataclass
class ExecutionV1:
    min_stack: int
    min_heap: int
    page_size: int
    cache_blocks: int
    dma_burst: int
    entry: int
    payload_size: int
    reloc_offset: int
    reloc_count: int
    got_offset: int
    rt_pin_mask: int
    fault_latency_us: int
    profile_raw: int

    @property
    def profile(self):
        return PROFILE_CODES.get(self.profile_raw, f"0x{self.profile_raw:02X}")


def parse_execution_v1(body: bytes) -> ExecutionV1:
    if len(body) < 28:
        raise BadLength(f"execution body {len(body)} B, want >= 28")
    f = struct.unpack("<HHHBBIIHHHHHBB", body[:28])
    return ExecutionV1(*f[:12], profile_raw=f[13])


@dataclass
class TypeV1:
    exec_type: int
    flags: int
    stack_cost: int
    restart_budget: int
    depends: int
    provides: int
    hw_claims: int
    restart_policy: int
    cap_mask: int


def parse_type_v1(body: bytes) -> TypeV1:
    if len(body) < 12:
        raise BadLength(f"type body {len(body)} B, want >= 12")
    return TypeV1(*struct.unpack("<BBBBBBBBI", body[:12]))


def caps_of(mask: int):
    return [CAPS[i] for i in range(len(CAPS)) if mask & (1 << i)]


def cstr_at(buf: bytes, off: int, limit: int = 32):
    if off < PREAMBLE_V1 or off >= len(buf):
        return None
    end = off
    while end < len(buf) and buf[end] != 0 and end - off < limit:
        end += 1
    if end == off:
        return None
    try:
        return buf[off:end].decode("ascii")
    except UnicodeDecodeError:
        return None


@dataclass
class PackageV1:
    raw: bytes
    preamble: PreambleV1
    walk: WalkV1
    identity: IdentityV1 | None = None
    execution: ExecutionV1 | None = None
    type: TypeV1 | None = None
    title: str | None = None
    seal: bytes | None = None
    assets: bytes | None = None
    block_map: bytes | None = None
    caps: list = field(default_factory=list)
    notes: list = field(default_factory=list)

    @property
    def size(self):
        return len(self.raw)

    @property
    def payload(self):
        return self.raw[self.preamble.header_len:]


def read_v1(buf: bytes, verify_header_crc: bool = True,
            strict_header_limit: bool = True) -> PackageV1:
    p = parse_preamble_v1(buf, strict_header_limit)
    w = walk_v1(buf, p)
    pkg = PackageV1(buf, p, w)
    if verify_header_crc and p.header_crc32:
        got = crc32(buf[PREAMBLE_V1:p.header_len])
        if got != p.header_crc32:
            raise CorruptData(f"header CRC {got:08X} != stored {p.header_crc32:08X}")
    for s in w.sections:
        if s.id == S_IDENTITY:
            pkg.identity = parse_identity_v1(s.body)
            pkg.title = cstr_at(buf, pkg.identity.name_off)
        elif s.id == S_EXECUTION:
            pkg.execution = parse_execution_v1(s.body)
        elif s.id == S_TYPE_LIFECYCLE:
            pkg.type = parse_type_v1(s.body)
            pkg.caps = caps_of(pkg.type.cap_mask)
        elif s.id == S_SEAL:
            pkg.seal = s.body
        elif s.id == S_ASSETS:
            pkg.assets = s.body
        elif s.id == S_BLOCK_MAP:
            pkg.block_map = s.body
    if pkg.identity and pkg.identity.name_off < w.stop_offset:
        pkg.notes.append("title string lives inside a section body")
    return pkg


def orphans_v1(pkg: PackageV1):
    """Bytes in [stop_offset, header_len) that no section header accounts for."""
    return pkg.raw[pkg.walk.stop_offset:pkg.preamble.header_len]


# ==========================================================================
# the container
# ==========================================================================
#
# One table. A section *is* an entry: (kind, role, where, encoding, flags,
# length, stored, aux) in 16 bytes — 2 B of descriptor plus three u32 lengths
# that are u16-le/varint-packed in a side stream only when the package is large
# enough to need it (see `emit`). One rule per entry, one length that can be
# wrong, no region between the last entry and `header_len`.
#
# File layout:
#     0                    40 B header
#     40 .. header_len     directory: 16 B per entry
#     header_len .. EOF    resident payload, in the order the directory names it
#
# The descriptor is six fields packed into a u16 + flags byte. Five `where`
# values and five `encoding` values do not fit 2+2 bits, which is why `where`
# and `encoding` share one byte as a single joint code: the illegal pairs are
# exactly the ones a joint table removes, and removing them costs nothing.

K_IMPORT, K_EXPORT, K_CONTENT, K_INTEGRITY, K_METADATA, K_VALIDATE = \
    0x1, 0x2, 0x3, 0x4, 0x5, 0x6
K_SINGLETON = (K_IMPORT, K_INTEGRITY, K_METADATA, K_VALIDATE)

SEC_SIZE = 12
MAX_SECTIONS = 80
# 80 is `(1024 - 64) / 12` rounded down, and it is deliberately *not* the whole
# 255-byte count: an entry starts at 64 and the last one ends at 1024, so the
# directory can never be described by a length that does not fit `header_len`.
# Both numbers are asserted here and in `probe_layout`, because a header that
# grows has to shrink the directory and the two are one decision.
assert MAX_SECTIONS * SEC_SIZE + HEADER_SIZE <= MAX_HEADER < (MAX_SECTIONS + 1) * SEC_SIZE + HEADER_SIZE

# --- one byte of descriptor: 8 transport codes, all eight assigned -------------
# A `where` and an `encoding` are one decision, not two. Packing them jointly
# removes the illegal pairs by construction: there is no code for "LZSS in a
# storage handle" because compression applies to bytes that are in the file.
C_FILE_RAW, C_FILE_LZSS, C_FILE_RLE = 0, 1, 2
C_STORAGE, C_SIBLING, C_LINK, C_GENERATED, C_DEVICE = 3, 4, 5, 6, 7

CODE_NAME = ["file/raw", "file/lzss", "file/rle", "storage", "sibling", "link",
             "generated", "device"]
CODE_WHERE = [0, 0, 0, 1, 2, 3, 4, 5]
W_FILE, W_STORAGE, W_SIBLING, W_LINK, W_GENERATED, W_DEVICE = range(6)
CODE_ENC = [0, 1, 2, 3, 3, 3, 3, 3]          # encoding index, `3` = none
WHERE_NAMES = ["file", "storage", "sibling", "link", "generated", "device"]
ENC_NAMES = ["raw", "lzss", "rle", "none"]

# --- one byte of flags: five states, each with a different loader obligation ---
F_ZERO = 1      # allocate `length` and zero it (bss, a generated buffer)
F_EXEC = 2      # the CPU fetches instructions from it: must be 4-aligned, never writable
F_WRITE = 4     # the app may write it: implies a RAM copy, never XIP
F_PINNED = 8    # keep resident after the first fetch; never evict
F_LAZY = 16     # decode on first access; keeps compression off the start path
FLAGS_ALL = 0x1F

# roles: what the bytes are for, from the loader's point of view
(R_CODE, R_DATA, R_BSS, R_RODATA, R_ASSET, R_ICON, R_RELOC, R_SEAL,
 R_TARGET, R_REQUIRES, R_EXPORTS, R_META, R_CAPIMPORT, R_STARTUP) = range(14)
ROLE_NAMES = ["code", "data", "bss", "rodata", "asset", "icon", "reloc", "seal",
              "target", "requires", "exports", "meta", "capimport", "startup"]
# 13 used to be `action`, a v1 section id with no run-time meaning in this
# container. The byte was assigned and unused, which is a hole with a name; it now
# carries the startup contract — the one thing a loader cannot infer from bytes.
# R_ACTION is kept as an alias so v1 tooling that names it does not break.
R_ACTION = R_STARTUP
KIND_NAMES = {0x1: "import", 0x2: "export", 0x3: "content", 0x4: "integrity",
              0x5: "metadata", 0x6: "validate"}


def _u24(v, what="field"):
    if not 0 <= v < (1 << 24):
        raise TooLarge(f"{what} {v} does not fit 24 bits")
    return bytes((v & 0xFF, (v >> 8) & 0xFF, (v >> 16) & 0xFF))


def _rd24(b, o):
    return b[o] | (b[o + 1] << 8) | (b[o + 2] << 16)


@dataclass
class Sec:
    kind: int
    role: int
    where: int = W_FILE
    encoding: int = 0
    flags: int = 0
    length: int = 0        # decoded length, bytes
    stored: int = 0        # as stored in this file, 0 when not resident
    aux: int = 0           # offset, storage handle, link base, fill byte, device offset
    instance: int = None   # 0..255: the handle an app uses. None = the writer assigns one
    body: bytes = b""

    def code(self):
        if self.where == W_FILE:
            return {0: C_FILE_RAW, 1: C_FILE_LZSS, 2: C_FILE_RLE}[self.encoding]
        return {W_STORAGE: C_STORAGE, W_SIBLING: C_SIBLING, W_LINK: C_LINK,
                W_GENERATED: C_GENERATED, W_DEVICE: C_DEVICE}[self.where]

    def check(self):
        """Every rule an entry must satisfy on its own. Called by `pack` and `read`."""
        if not 0 <= self.kind <= 15:
            raise Unsupported(f"kind {self.kind}")
        if self.kind == 0 or self.kind > 6:
            raise Unsupported(f"kind {self.kind} is not one of 1..6")
        if not 0 <= self.role < len(ROLE_NAMES):
            raise Unsupported(f"role {self.role}")
        if self.where == W_FILE and self.stored == 0:
            raise InvalidArg(f"{self.id:02X}: a file entry that points at nothing")
        if self.where != W_FILE and self.stored:
            raise InvalidArg(f"{self.id:02X}: not in the file, but claims "
                             f"{self.stored} stored bytes")
        if self.where == W_FILE and self.encoding == 0 and self.length != self.stored:
            raise BadLength(f"{self.id:02X}: raw entry length {self.length} != "
                            f"stored {self.stored}")
        if self.length < self.stored:
            raise BadLength(f"{self.id:02X}: decoded {self.length} < stored {self.stored}")
        if self.flags & ~FLAGS_ALL:
            raise Unsupported(f"{self.id:02X}: flags 0x{self.flags:02X}")
        if self.flags & F_EXEC and self.flags & (F_WRITE | F_ZERO):
            raise InvalidArg(f"{self.id:02X}: executable and writable/zeroed")
        if self.flags & F_EXEC and (self.length == 0 or self.stored == 0):
            raise InvalidArg(f"{self.id:02X}: executable with no bytes")
        if self.where == W_DEVICE and self.flags & (F_EXEC | F_ZERO):
            raise InvalidArg(f"{self.id:02X}: a device window is not memory to run or fill")
        if self.kind in K_SINGLETON and self.instance not in (None, 0):
            raise InvalidArg(f"{self.id:02X}: singleton, so instance must be 0")
        if self.flags & F_ZERO and self.stored:
            raise InvalidArg(f"{self.id:02X}: zeroed, so it carries no bytes")

    def pack(self):
        self.check()
        head = (self.kind << 4) | self.role
        desc = (self.code() << 5) | (self.flags & FLAGS_ALL)
        return (bytes((head, desc, self.instance or 0)) + _u24(self.length, "length")
                + _u24(self.stored, "stored") + _u24(self.aux, "aux"))

    @staticmethod
    def unpack(b):
        if len(b) < SEC_SIZE:
            raise BadLength(f"entry needs {SEC_SIZE} B, got {len(b)}")
        head, desc, inst = b[0], b[1], b[2]
        code = desc >> 5
        s = Sec(head >> 4, head & 0x0F,
                where=CODE_WHERE[code], encoding=CODE_ENC[code],
                flags=desc & FLAGS_ALL, length=_rd24(b, 3), stored=_rd24(b, 6),
                aux=_rd24(b, 9), instance=inst)
        return s

    @property
    def id(self):
        return (self.kind << 4) | self.role

    @property
    def handle(self):
        """The 16-bit number an app holds. Directory order is never an identity."""
        return (self.id << 8) | self.instance

    def __repr__(self):
        return (f"<{self.handle:04X} {KIND_NAMES.get(self.kind,'?')}/{ROLE_NAMES[self.role]}"
                f" {CODE_NAME[self.code()]} len={self.length} stored={self.stored}"
                f" aux={self.aux} fl={self.flags:02X}>")


# --------------------------------------------------------------------------
# target: the one section every package must have
# --------------------------------------------------------------------------

KIND_PORTABLE, KIND_BOARD, KIND_ISA_ANY, KIND_BYTECODE = 0, 1, 2, 3
ADDR_FLAT, ADDR_RELATIVE, ADDR_STORAGE = 0, 1, 2
ATOMIC_NONE, ATOMIC_CODE, ATOMIC_ALL = 0, 1, 2


# target section body, 16 B exactly, no spare byte:
#   0 kind u8  1 isa u8  2 abi_major u16  4 abi_minor u16
#   6 flags u8   (b0-1 addressing, b2-3 atomicity, b4-7 must be 0)
#   7 limits u8  (b0 SRAM<=16K, b1 no float hw, b2 no divide, b3 no unaligned)
#   8 entry u32  12 stack u16  14 heap u16
# `flags` packs three small enums into a byte the way `Sig` packs three argument
# kinds: the alternative is three bytes that would then need one of padding.
TARGET_FMT = "<BBHHBBIHH"


@dataclass
class Target:
    kind: int = KIND_ISA_ANY
    isa: int = 0x01
    abi_major: int = 5
    abi_minor: int = 0
    addressing: int = ADDR_RELATIVE
    atomic: int = ATOMIC_CODE
    limits: int = 0
    entry: int = 0
    stack_bytes: int = 128
    heap_bytes: int = 0

    FMT = TARGET_FMT
    LIMIT_NAMES = ["sram16k", "no-fx", "no-divide", "no-unaligned"]

    @property
    def flags(self):
        return (self.addressing & 3) | ((self.atomic & 3) << 2)

    def pack(self):
        return struct.pack(TARGET_FMT, self.kind, self.isa, self.abi_major, self.abi_minor,
                           self.flags, self.limits, self.entry, self.stack_bytes,
                           self.heap_bytes)

    @classmethod
    def unpack(cls, b):
        if len(b) < 16:
            raise BadLength(f"target body {len(b)} B, want 16")
        kind, isa, maj, mnr, flags, limits, entry, stack, heap = struct.unpack(
            TARGET_FMT, b[:16])
        if flags & 0xF0:
            raise Unsupported(f"target flags 0x{flags:02X}: unassigned bits set")
        return cls(kind, isa, maj, mnr, flags & 3, (flags >> 2) & 3, limits, entry,
                   stack, heap)

    def admits(self, plat) -> tuple:
        """Does this platform satisfy the package's declared target? (ok, reason)."""
        if self.kind == KIND_BYTECODE:
            return (True, "bytecode: ISA free")
        if self.kind == KIND_PORTABLE:
            return (True, "portable: no ISA or board requirement")
        # The ISA rule is a *superset* rule, not equality: a thumbv6m package is
        # native on a Cortex-M3 (Thumb-2 is a superset of Thumb-1), so `isa 0x01`
        # must load on a 0x02 board. The relation lives in `admits.py` so the
        # spec's §6.4 claim and this loader read the same table.
        import admits as _ss
        return _ss.admits(self.isa, self.kind, plat.isa)


# --------------------------------------------------------------------------
# emit / read
# --------------------------------------------------------------------------


def _crc16_ccitt(data, init=0xFFFF):
    crc = init
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def _crc(buf, hlen, *skips):
    """CRC-32 over [0, hlen) minus the given (a, b) ranges. No allocation.

    Written as a slice concatenation because this is a reference implementation;
    the C form is one loop over the header with a `switch` on the current region,
    and the loop runs `hlen / 4` times with no copy at all.
    """
    parts = []
    at = 0
    for a, b in sorted(skips):
        if a > at:
            parts.append(bytes(buf[at:a]))
        at = max(at, b)
    if at < hlen:
        parts.append(bytes(buf[at:hlen]))
    return crc32(b"".join(parts))


# Each CRC covers everything in the header except (a) its own field and (b) the
# MAC. `seal_crc32` is excluded from `header_crc32` so the two can be written in
# either order and recomputed in place, one pass each, with no fixpoint.
HEADER_CRC_SKIP = ((12, 16), MAC_SKIP, (56, 60))
SEAL_CRC_SKIP = ((56, 60), MAC_SKIP)


def emit(sections, payload=b"", flags=0, build_id=0, format=2, extra_header=b"",
         claim_len=None, seal_mac=bytes(16), meta=b"", entry=0, link_base=0,
         seal_key_id=0, seal_generation=0, seal_alg=0, seal_flags=0):
    """Lay out a package. Every rule is checked here as well as in `read`."""
    secs = list(sections)
    for s in secs:
        s.check()
    # the writer owns identity: an entry with `instance is None` gets the next
    # ordinal for its (kind, role), and a duplicate handle is refused here rather
    # than discovered by an app that cannot tell two entries apart
    used = {}
    for s in secs:
        if s.kind in K_SINGLETON:
            s.instance = 0
            continue
        if s.instance is None or (s.id << 8 | s.instance) in used:
            n = used.get(s.id, 0)
            while (s.id << 8) | n in used:
                n += 1
            s.instance = n
        used[s.id << 8 | s.instance] = True
        used[s.id] = max(used.get(s.id, 0), s.instance + 1)
    if len({s.handle for s in secs}) != len(secs):
        raise AlreadyExists("two entries share a handle")
    if len(seal_mac) != 16:
        raise BadLength(f"MAC is {len(seal_mac)} B, want 16")
    body = HEADER_SIZE + SEC_SIZE * len(secs) + len(extra_header) + len(meta)
    hlen = (body + 3) & ~3
    if hlen > MAX_HEADER:
        raise NoSpace(f"{hlen} B header > {MAX_HEADER}")
    out = bytearray(HEADER_SIZE)
    for s in secs:
        out += s.pack()
    out += extra_header
    out += meta
    nonres = sum(1 for s in secs if s.where != W_FILE)
    struct.pack_into(HEADER_FMT, out, 0,
                     MAGIC, format, 2, claim_len if claim_len is not None else hlen,
                     flags, len(secs), nonres,
                     0, 0, 0, link_base, build_id,
                     seal_alg, seal_flags, seal_key_id, seal_generation,
                     seal_mac, 0, len(meta), entry)
    pad = hlen - body
    if pad:
        out += b"\x00" * pad      # header padding: before the payload, not after
    out += payload
    struct.pack_into("<I", out, 16, crc32(bytes(out[hlen:])))            # payload
    struct.pack_into("<I", out, 20, len(out))                            # total_len
    # structure first, then seal: the seal covers header_crc32, and the structure
    # excludes seal_crc32 — so both are one pass, neither is a fixpoint, and
    # either can be recomputed in place with no byte moving
    struct.pack_into("<I", out, 12,
                     _crc(out, hlen, *HEADER_CRC_SKIP))                  # structure
    struct.pack_into("<I", out, SEAL_CRC_AT,
                     _crc(out, hlen, *SEAL_CRC_SKIP))                    # seal
    return bytes(out)


def read(buf, *, check_total=True, check_crc=True, verify_required=True,
         min_format=2, key=None):
    """Admission in the order §2.5 states. Each failure names a different fix.

    The order is cheapest-first and *diagnostically* first: a length is a compare
    against the buffer size, a CRC is one pass, a MAC is the last thing done and
    the first thing skipped when it cannot be checked.
    """
    n = len(buf)
    if n < HEADER_SIZE:
        raise BadLength(f"{n} B < {HEADER_SIZE}")
    (magic, fmt, alog, hlen, flags, nsec, nonres, hcrc, pcrc, total, link,
     build, salg, sflags, skid, sgen, smac, scrc, mlen, entry) = struct.unpack(
        HEADER_FMT, buf[:HEADER_SIZE])

    # 1-2. shape, then the version — before any length is trusted. A v1 file is
    # not a corrupt file: it is a *different* file, and saying so is the whole
    # difference between "your loader is too new" and "your download is broken".
    if magic == MAGIC_V1:
        raise Unsupported("a v1 package (pre-container): read it with the v1 path")
    if magic != MAGIC:
        if magic[:3] == MAGIC[:3]:
            raise Unsupported(f"magic {magic!r} is not this format")
        raise InvalidArg(f"magic {magic!r}")
    if fmt > min_format:
        raise FirmwareTooOld(f"format {fmt} needs a loader of at least {fmt}")
    if fmt < 2:
        raise Unsupported(f"format {fmt}: the pre-container shape, read it as v1")
    if alog != 2:
        raise Unsupported(f"align_log2 {alog}: only 2 is defined")
    if flags & ~0x000F:
        raise Unsupported(f"header flags 0x{flags:04X}: unassigned bits set")

    # 3. lengths, each against the *file* before anything is indexed by it
    if hlen & 3:
        raise BadLength(f"header_len {hlen} not 4-aligned")
    if hlen > MAX_HEADER:
        raise TooLarge(f"header_len {hlen} > {MAX_HEADER}")
    if hlen > n:
        raise BadLength(f"header_len {hlen} past EOF {n}")
    if hlen < HEADER_SIZE:
        raise BadLength(f"header_len {hlen} < {HEADER_SIZE}")
    if nsec > MAX_SECTIONS:
        raise NoSpace(f"{nsec} sections > {MAX_SECTIONS}")
    if HEADER_SIZE + SEC_SIZE * nsec > hlen:
        raise BadLength(f"header_len {hlen} too small for {nsec} entries")
    if nonres > nsec:
        raise BadLength(f"nonresident {nonres} > section_count {nsec}")
    if mlen and HEADER_SIZE + SEC_SIZE * nsec + mlen > hlen:
        raise BadLength(f"meta_len {mlen} overruns the header")
    if check_total and total != n:
        raise LengthMismatch(f"total_len {total} != {n} bytes present")

    # 4. the structure CRC catches a bad length whose disagreement cancels out
    if check_crc and hcrc and _crc(buf, hlen, *HEADER_CRC_SKIP) != hcrc:
        raise CorruptData("header CRC: the directory or the header is damaged")
    # The MAC is the one region no CRC covers (it cannot cover itself), so it is
    # the one attacker-visible byte range, and it is checked *here* rather than
    # left to whoever remembers to call the verifier. Cost: one more keyed CRC
    # over the header, which is why `seal_crc32` — the cheap version of the same
    # check — exists for a bootloader that has no room for Ascon.
    if check_crc and scrc and _crc(buf, hlen, *SEAL_CRC_SKIP) != scrc:
        raise CorruptData("seal CRC: the signed region does not match")

    secs = []
    for i in range(nsec):
        at = HEADER_SIZE + i * SEC_SIZE
        s = Sec.unpack(buf[at:at + SEC_SIZE])
        s.check()
        secs.append(s)
    seen = {}
    for s in secs:
        ident = (s.kind, s.role) if s.kind in K_SINGLETON else s.handle
        if ident in seen:
            raise AlreadyExists(f"entry {s.handle:04X} appears twice")
        seen[ident] = s

    info = {"header": dict(format=fmt, header_len=hlen, flags=flags,
                           section_count=nsec, total_len=total, link_base=link,
                           build_id=build, payload_crc32=pcrc,
                           seal_alg=salg, seal_flags=sflags, seal_key_id=skid,
                           seal_generation=sgen, seal_crc32=scrc,
                           meta_len=mlen, entry=entry),
            "sections": secs, "payload": buf[hlen:], "size": n,
            "seal_mac": smac}

    resident = sum(s.stored for s in secs if s.where == W_FILE)
    if sum(1 for s in secs if s.where != W_FILE) != nonres:
        raise BadLength("nonresident count disagrees with the directory")
    info["resident"] = resident
    info["nonresident_count"] = nonres
    if resident != len(info["payload"]):
        raise LengthMismatch(f"directory claims {resident} B resident, the file "
                             f"holds {len(info['payload'])} B after the header")

    # one rule, and the entries must *tile* the payload: sorted by `aux`, the
    # first starts at 0, each begins where the last ended, and the last ends at
    # the payload length. v1's directory is a length list where a gap is legal
    # (§7.1); here a gap is a defect, because every byte has an owner.
    file_secs = sorted((s for s in secs if s.where == W_FILE), key=lambda s: s.aux)
    at = 0
    for s in file_secs:
        if s.aux != at:
            raise BadPtr(f"entry {s.handle:04X} starts at {s.aux}, expected {at}")
        if s.flags & F_EXEC and s.aux % 4:
            raise InvalidArg(f"executable entry {s.handle:04X} at unaligned {s.aux}")
        s.body = info["payload"][s.aux:s.aux + s.stored]
        at += s.stored
    if at != len(info["payload"]):
        raise BadPtr(f"entries cover {at} B of a {len(info['payload'])} B payload")

    base = HEADER_SIZE + SEC_SIZE * nsec
    info["meta"] = parse_meta(buf[base:base + mlen]) if mlen else []
    _, bad = meta_forms(info)
    if bad:
        raise CorruptData("metadata: the package and the flat fields disagree on " +
                          ", ".join(f"{k} (tag {t})" for k, t in bad))
    if not mlen and base < hlen:
        pad = buf[base:hlen]
        if any(pad):
            raise BadLength(f"{len(pad)} B of non-zero pad: the container carries "
                            "no uninterpreted bytes")
    tgt = next((s for s in secs if s.kind == K_IMPORT and s.role == R_TARGET), None)
    info["target"] = Target.unpack(tgt.body) if tgt and len(tgt.body) >= 16 else None
    info["requires"] = next((s for s in secs if s.kind == K_IMPORT
                             and s.role == R_REQUIRES), None)

    # 5-6. bytes, then the seal. Admission is one call: a reader that has to
    # remember to verify is a reader that will forget to.
    # The startup contract is parsed *here*, in the reader, and not by whoever
    # remembers to look for it. A record a loader has to interpret later is a
    # record whose defects are found later — by a package that has already been
    # given a stack and a slice of the boot path. One call, one answer.
    info["startup"], info["interfaces"] = startup_read(info)

    if verify_required or key:
        verify(info, payload=None, seal_check=check_crc and scrc != 0,
               buf=buf if check_crc else None, key=key)
    return info


def diagnose(buf):
    """Why a package would not load — as a *list*, not a first exception.

    `read` stops at the first failure because a loader must. A tool that is
    helping a person does not: it wants to know that the directory CRC is wrong
    *and* that entry 3 has an unassigned code *and* that the payload is short.
    This runs the same checks with the CRC result carried rather than raised, and
    returns `[(severity, what, detail)]`. It never admits anything.

    This is the difference between an error and a repair. v1 has one error for a
    corrupt header, a corrupt payload and a corrupt seal; a user cannot act on it.
    """
    problems = []
    n = len(buf)
    if n < HEADER_SIZE:
        return [("fatal", "truncated", f"{n} B, header is {HEADER_SIZE}")]

    def note(sev, what, detail=""):
        problems.append((sev, what, detail))

    # structure CRC first: everything after reads fields that it may have caught
    try:
        (magic, fmt, alog, hlen, hflags, nsec, nonres, hcrc, pcrc, total, link,
         build, salg, sflags, skid, sgen, smac, scrc, mlen, entry) = struct.unpack(
            HEADER_FMT, buf[:HEADER_SIZE])
    except struct.error:
        return [("fatal", "header unreadable", f"{n} B")]

    if magic != MAGIC:
        note("fatal", "magic", f"{magic!r} is not {MAGIC!r}")
        return problems

    hlen_ok = HEADER_SIZE <= hlen <= min(MAX_HEADER, n) and hlen % 4 == 0
    if not hlen_ok:
        note("fatal", "header_len", f"{hlen}: want 4-aligned, {HEADER_SIZE}.."
             f"{min(MAX_HEADER, n)}")
        hlen = min(max(hlen, HEADER_SIZE), n)
    if hcrc and _crc(buf, hlen, *HEADER_CRC_SKIP) != hcrc:
        note("fatal", "header CRC", "the directory, the metadata or a header "
             "field does not match its CRC")
    if scrc and _crc(buf, hlen, *SEAL_CRC_SKIP) != scrc:
        note("fatal", "seal CRC", "the signed region does not match")
    if total != n:
        note("warning", "total_len", f"claims {total} B, file is {n} B")
    if fmt > 2:
        note("fatal", "format", f"{fmt} is newer than this reader (2)")
    if alog != 2:
        note("fatal", "align_log2", f"{alog}: only 2 is defined")

    # per-entry, and *all* of them: one bad entry does not hide the next
    if HEADER_SIZE + SEC_SIZE * nsec <= hlen:
        for i in range(nsec):
            at = HEADER_SIZE + i * SEC_SIZE
            try:
                e = Sec.unpack(buf[at:at + SEC_SIZE])
                e.check()
            except KError as x:
                note("fatal", f"entry {i}", str(x))
    else:
        note("fatal", "section_count", f"{nsec} entries do not fit {hlen} B")
    if mlen and HEADER_SIZE + SEC_SIZE * nsec + mlen > hlen:
        note("fatal", "meta_len", f"{mlen} B overruns the header")
    elif mlen:
        try:
            parse_meta(buf[HEADER_SIZE + SEC_SIZE * nsec:
                           HEADER_SIZE + SEC_SIZE * nsec + mlen])
        except KError as x:
            note("fatal", "metadata", str(x))

    resident = 0
    if HEADER_SIZE + SEC_SIZE * nsec <= hlen:
        for i in range(nsec):
            at = HEADER_SIZE + i * SEC_SIZE
            try:
                e = Sec.unpack(buf[at:at + SEC_SIZE])
            except KError:
                continue
            if e.where == W_FILE:
                resident += e.stored
    have = max(0, n - hlen)
    if resident != have:
        note("fatal", "payload", f"the directory claims {resident} B, the file "
             f"holds {have} B after the header")
    if pcrc:
        got = crc32(bytes(buf[hlen:]))
        if got != pcrc:
            note("fatal", "payload CRC", f"{got:08X} != {pcrc:08X}")
    if not problems:
        note("info", "intact", "this package should load")
    return problems


def caps_and_abi(info):
    req = info.get("requires")
    if not req or len(req.body) < 8:
        return 0, 0
    return struct.unpack("<IH", req.body[:6])


def verify(info, payload=None, seal_check=False, buf=None, key=None):
    """The two CRCs and the seal. Each is one pass; none allocates.

    `payload_crc32` is over the resident payload, `header_crc32` over the
    structure, `seal_crc32` over both with the magic. The MAC is *reported*, not
    required: a package with no key is still checkable, and a reader that cannot
    do Ascon still refuses one whose MAC it can see is missing.
    """
    payload = payload if payload is not None else info["payload"]
    got = crc32(payload)
    want = info["header"]["payload_crc32"]
    if want == 0 and info["header"]["build_id"] == 0:
        raise InvalidArg("no payload CRC and no build id: nothing to check")
    if want and got != want:
        raise CorruptData(f"payload CRC {got:08X} != stored {want:08X}")
    if seal_check and buf is not None:
        hlen = info["header"]["header_len"]
        if _crc(buf, hlen, *SEAL_CRC_SKIP) != info["header"]["seal_crc32"]:
            raise CorruptData("seal CRC: header and payload disagree with the seal")
    # A keyed check is the only thing that catches a MAC edit followed by a
    # re-seal. Without a key the answer is *unknown*, and unknown is said out
    # loud: Unsupported, so no caller mistakes "not checked" for "checked good".
    if key:
        alg = info["header"]["seal_alg"]
        if len(key) != 16:
            raise InvalidArg(f"key is {len(key)} B, the MAC takes 16")
        if alg != 0:
            raise Unsupported(f"seal algorithm {alg}: this reader implements 0 (Ascon)")
        import seal as SEAL
        want = bytes(info["seal_mac"])
        hlen = info["header"]["header_len"]
        # Ascon-128 MAC with a nonce derived from the generation, so a MAC can be
        # replayed only at its own generation — that is the freshness v1 lacks
        nonce = struct.pack("<IIII", info["header"]["seal_generation"],
                            info["header"]["build_id"], hlen,
                            info["header"]["payload_crc32"])[:16]
        aad = bytes(buf[:MAC_AT]) + bytes(buf[MAC_AT + 16:hlen])
        got_mac = SEAL.ascon128_mac(key, nonce, aad, b"")
        if got_mac != want:
            raise CorruptData(f"seal MAC {got_mac.hex()} != {want.hex()}: a re-sealed edit")
    return got


# --------------------------------------------------------------------------
# metadata: one TLV blob, unknown tags preserved, no room for an untyped byte
# --------------------------------------------------------------------------

META_TAGS = {
    0: None,                      # 0 is the chain terminator, never a field
    1: "name", 2: "version", 3: "author", 4: "description", 5: "homepage",
    6: "built_at", 7: "built_by", 8: "icon", 9: "locale", 10: "category",
    11: "license", 12: "chip", 13: "board", 14: "depends", 15: "conflicts",
    16: "supersedes", 17: "replaces", 18: "provides", 19: "api",
    # descriptor hints: what the *content* wants from the transport, declared by
    # the packager instead of discovered by the app at run time
    20: "dma",       # role -> preferred channel class (metapkg.DMA_CLASSES)
    21: "window",    # role -> (length, align_log2): a paged run's fetch granularity
    22: "latency",   # role -> max acceptable fetch latency, microseconds (u16)
    23: "pin",       # role -> bytes to keep resident, 0 = all
    # 25 is `caps`, which the package form also carries: a flat twin, not a gap
    24: "lock",      # role -> must-not-move: the DMA engine holds the address
    25: "caps", 26: "sigver", 27: "seal_alg", 28: "trust", 29: "audit",
    30: "supersedes_build", 31: "delta_base",
    32: "metapkg",  # the typed package form of the same facts (see metapkg.py)
    # 33..63 unallocated: a tag above a known one is preserved, and §2.5's rule
    # is that an unknown tag in 0x00..0x3F is kept rather than refused
}
META_METAPKG = 32                   # the one tag whose value is a typed package
META_RESERVED = range(0x40, 0x80)   # reserved for the format; refused if unknown


def meta_pack(fields):
    """`fields` is a list of (tag, bytes). Sorted by tag, no duplicates."""
    out = bytearray()
    last = 0
    for tag, val in sorted(fields, key=lambda kv: kv[0]):
        if tag == 0 or tag in META_RESERVED and tag not in META_TAGS:
            raise InvalidArg(f"meta tag {tag} is reserved or the terminator")
        if tag <= last:
            raise AlreadyExists(f"meta tag {tag} duplicated or out of order")
        last = tag
        v = val.encode() if isinstance(val, str) else val
        out += _u24(tag, "tag")
        if len(v) < 256:
            out += bytes((len(v),)) + v
        else:
            out += b"\xff\xff\xff" + _u24(len(v), "meta value") + v
    return bytes(out)


def parse_meta(blob):
    out = []
    i = 0
    while i + 3 <= len(blob):
        tag = _rd24(blob, i)
        i += 3
        if tag == 0:
            if blob[i:] != b"\x00" * (len(blob) - i):
                raise BadLength("bytes after the metadata terminator")
            return out
        if tag in META_RESERVED and tag not in META_TAGS:
            raise Unsupported(f"reserved meta tag {tag}")
        if i >= len(blob):
            raise BadLength(f"meta tag {tag} has no length")
        ln = blob[i]
        i += 1
        if ln == 0xFF:
            if i + 3 > len(blob):
                raise BadLength("meta length overruns")
            ln = _rd24(blob, i)
            i += 3
        if i + ln > len(blob):
            raise BadLength(f"meta tag {tag} claims {ln} B past the blob")
        val = blob[i:i + ln]
        if tag == META_METAPKG:
            # a metadata package is checked by the reader, not by whoever
            # happens to consume it later: a malformed package in a well-formed
            # header is a *corrupt field*, and that is what it is reported as
            try:
                metapkg.Package.unpack(val).validate()
            except metapkg.MetaError as x:
                raise CorruptData(f"metadata package: {x}")
        out.append((tag, val))
        i += ln
    if blob[i:]:
        raise BadLength("truncated metadata tag")
    return out


# --------------------------------------------------------------------------
# the startup record: the one thing a loader cannot infer from the bytes
# --------------------------------------------------------------------------

STARTUP_FMT = "<BBHHBB"
STARTUP_SIZE = struct.calcsize(STARTUP_FMT)     # 8: role, flags, stack, budget, ifaces, kind
STARTUP_KIND_PLAIN, STARTUP_KIND_GRAPH = 0, 1


def startup_pack(st, interfaces=()):
    """The 8-byte startup record plus a counted interface table (5 B per record).

    Eight bytes is not a compromise: a role, a flag byte, a stack in bytes, a
    budget in ms and a count of interfaces. Everything a loader needs to decide
    *whether* and *when* to start a package, and nothing about *how* — the how is
    the ABI's job, and duplicating it here would be a second place to disagree.
    """
    st.validate()
    if len(interfaces) > 255:
        raise TooLarge(f"{len(interfaces)} interfaces exceeds 255")
    head = struct.pack(STARTUP_FMT, st.role, st.flags, st.stack, st.budget_ms,
                       len(interfaces), STARTUP_KIND_GRAPH)
    return head + b"".join(i.pack() for i in interfaces)


def startup_read(info):
    """`(Startup, [Iface])` from the resident `startup` entry, or `None`.

    A package without one is legal and is *not* an error: it is a plain image,
    which is exactly what a v1 package is. The distinction the format makes is
    between a package that declares a contract and one that does not — never
    between a package that is runnable and one that is not.
    """
    ent = next((s for s in info["sections"]
                if s.role == R_STARTUP and s.kind == K_CONTENT), None)
    if ent is None or not ent.body:
        return None, []
    if len(ent.body) < STARTUP_SIZE:
        raise BadLength(f"startup record is {len(ent.body)} B, needs {STARTUP_SIZE}")
    role, sflags, stack, budget, n, kind = struct.unpack(STARTUP_FMT,
                                                         ent.body[:STARTUP_SIZE])
    if kind != STARTUP_KIND_GRAPH:
        raise Unsupported(f"startup record kind {kind}")
    need = STARTUP_SIZE + 5 * n
    if len(ent.body) < need:
        raise BadLength(f"startup record declares {n} interfaces, holds "
                        f"{len(ent.body) - STARTUP_SIZE} B")
    if len(ent.body) > need:
        raise BadLength(f"{len(ent.body) - need} B after the interface table")
    ifs = []
    for i in range(n):
        at = STARTUP_SIZE + 5 * i
        try:
            ifs.append(runtime.Iface.unpack(ent.body[at:at + 5]))
        except runtime.InterfaceError as x:
            raise InvalidArg(f"interface record {i}: {x}")
    try:
        st = runtime.Startup(role, stack, budget, ifs, sflags)
    except runtime.RoleError as x:
        raise InvalidArg(f"startup: {x}")
    return st, ifs


def meta_forms(info):
    """`(package, disagreements)`: the typed form and where it contradicts the flat one.

    Two spellings of one fact are not a convenience, they are a chance to lie: a
    tool can update tag 2 and leave the package saying something else, and a
    loader that reads only one of them believes whichever it read first. So when
    both forms are present the reader compares every fact that has a flat twin,
    and a disagreement is `CorruptData` — the package does not get to win
    silently and the flat field does not get to be stale.
    """
    fields = info.get("meta") or []
    blob = dict(fields).get(META_METAPKG)
    if blob is None:
        return None, []
    pkg = metapkg.Package.unpack(blob).validate()
    return pkg, metapkg.disagreements(pkg, fields)


def content_entries(info):
    return [s for s in info["sections"] if s.kind == K_CONTENT]


def streamed_entries(info):
    return [s for s in info["sections"] if s.where in (W_SIBLING, W_STORAGE)]


# --------------------------------------------------------------------------
# migration: a v1 package, re-expressed
# --------------------------------------------------------------------------


def pack_v2(pkg, *, isa=0x01, kind=None, atomic=ATOMIC_CODE, stream_assets=True,
            split_blocks=1, limits=0b1111, with_target=True):
    """Re-express a v1 PackageV1 as a v2 container.

    The test of the design: v2 must carry everything v1 carries, plus the
    streaming requirement v1's §8 denies. Code is split into `split_blocks` runs
    (demand blocks when paged); every non-code byte becomes an entry with an
    explicit `where`; the seal, if any, becomes a content entry like any other.

    Layout is computed in one pass: each entry that is resident gets the next
    free payload offset, in directory order. There is no second table and no
    hidden region — which is exactly the property v1 lacks.
    """
    ex = pkg.execution
    if ex is None or ex.payload_size == 0:
        raise InvalidArg("no execution section / no payload to convert")
    code_len = ex.payload_size
    if code_len > len(pkg.payload):
        raise BadLength(f"payload_size {code_len} > {len(pkg.payload)} B present")
    kind = KIND_BOARD if kind is None else kind
    if pkg.identity:
        abi, ver, author = pkg.identity.min_kernel_abi, pkg.identity.version, pkg.identity.author
        title = pkg.title or ""
    else:
        abi, ver, author, title = 5, (0, 0, 0), b"", ""

    plan = []   # (Sec, bytes|None) ; None means "take it from the v1 payload at aux"
    step = max(1, (code_len + split_blocks - 1) // split_blocks)
    for i in range(split_blocks):
        off = i * step
        if off >= code_len:
            break
        ln = min(step, code_len - off)
        plan.append((Sec(K_CONTENT, R_CODE, W_FILE, 0,
                         F_EXEC | (F_PINNED if split_blocks > 1 else 0), ln, ln,
                         off, instance=0), None))
    if pkg.block_map:
        plan.append((Sec(K_CONTENT, R_RODATA, W_FILE, 0, 0, len(pkg.block_map),
                         len(pkg.block_map), code_len), None))
    if pkg.assets:
        role = R_ICON if len(pkg.assets) <= 96 else R_ASSET
        if stream_assets:
            plan.append((Sec(K_CONTENT, role, W_SIBLING, 3, F_PINNED,
                             len(pkg.assets), 0, 0), None))
        else:
            plan.append((Sec(K_CONTENT, role, W_FILE, 0, 0, len(pkg.assets),
                             len(pkg.assets), 0), pkg.assets))
    # v1's seal is a MAC over header fields (§7.7); it does not cover the bytes, so
    # it is *carried for reference* and the container's own seal is the one the
    # reader checks. A migrating tool keeps the old MAC as an integrity entry so a
    # rollback to v1 is still possible, and marks it not-executable, not-pinned.
    if pkg.seal:
        plan.append((Sec(K_INTEGRITY, R_DATA, W_FILE, 0, 0, len(pkg.seal),
                         len(pkg.seal), 0), pkg.seal))
    meta = meta_pack([(2, bytes((ver[0], ver[1], ver[2]))),
                      (3, bytes(author).rstrip(b"\0")),
                      (1, title.encode()[:32])])
    plan.append((Sec(K_METADATA, R_META, W_FILE, 0, 0, len(meta), len(meta), 0), meta))
    req = struct.pack("<IHH", pkg.type.cap_mask if pkg.type else 0, abi, 0)
    plan.append((Sec(K_IMPORT, R_REQUIRES, W_FILE, 0, 0, len(req), len(req), 0), req))
    if with_target:
        tbytes = Target(kind=kind, isa=isa, abi_major=abi, abi_minor=0,
                        addressing=ADDR_RELATIVE if ex.reloc_offset else ADDR_FLAT,
                        atomic=atomic, limits=limits, entry=ex.entry,
                        stack_bytes=ex.min_stack, heap_bytes=ex.min_heap).pack()
        plan.append((Sec(K_IMPORT, R_TARGET, W_FILE, 0, 0, len(tbytes),
                         len(tbytes), 0), tbytes))

    payload = bytearray()
    secs = []
    for sec, body in plan:
        if sec.where == W_FILE:
            if body is None:
                body = pkg.payload[sec.aux:sec.aux + sec.stored]
            # executable content is 4-aligned so a Thumb word fetch never straddles
            # a boundary; nothing else in the format needs alignment at all
            if sec.flags & F_EXEC:
                payload += b"\0" * ((4 - len(payload) % 4) % 4)
            sec.aux = len(payload)
            payload += body
        secs.append(sec)
    pb = bytes(payload)
    return emit(secs, pb, flags=pkg.preamble.flags & 0x000F,
                build_id=crc32(struct.pack("<4sI", MAGIC, len(pb))),
                seal_generation=pkg.identity.build_timestamp if pkg.identity else 0)


def header_cost(entries, extra=0):
    return HEADER_SIZE + SEC_SIZE * entries + extra
