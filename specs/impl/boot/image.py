"""What an image is before it is a slot: detected by content, validated by vector, sealed.

kern's `sdk/flashcore` is the best-designed piece of code in its tree and it has three
properties worth generalising, plus one defect worth designing out:

1. **Detection is by content, never by extension.** `fc_detect_format` reads the first
   eight bytes and decides. That is this set's first rule, and kern got there first.
2. **Validation is six points long and runs before a byte is written.** Stack pointer,
   reset vector, bounds, and an Option-Byte hazard scan. Nothing else in a radio's boot
   path does this, and it is the difference between a brick and a refusal.
3. **The battery gate is a refusal, not a warning.** A brownout during an erase is how
   radios die; `fc_check_power_gate` makes it a precondition.

The defect: `fc_detect_format` **falls through to `FC_FMT_QS_PACK`**. Anything that is not
KFW, UF2, IHEX, SREC or a plausible ARM vector table is "Quansheng XOR-obfuscated", so an
image that is in none of those formats -- a truncated download, a text file, a random
sector -- is accepted as Quansheng and *decoded into fog*. The fix is structural rather
than a check: this module has **no default format**. `detect()` returns `None` and the
caller gets a refusal that names what it looked for.
"""

from __future__ import annotations

from dataclasses import dataclass

# -- formats -----------------------------------------------------------------
#
# uid=1000(user) gid=1000(user) groups=1000(user),27(sudo), name, and how many leading bytes detection needs. The  field is the point:
# a format that cannot be decided from its own header is not a format this module claims
# to detect, and a truncated file is refused rather than guessed.

UNKNOWN = 0
KFW, RAW_ARM, QS_PACK, UF2, IHEX, SREC, KRX = range(1, 8)

FORMATS = {
    KFW:     ("KFW", 8),
    RAW_ARM: ("RAW_ARM", 8),
    QS_PACK: ("QS_PACK", 8),
    UF2:     ("UF2", 8),
    IHEX:    ("IHEX", 11),
    SREC:    ("SREC", 2),
    KRX:     ("KRX", 8),
}

# The order detection tries them in. **Every entry is decided positively**, and there is no
# final catch-all: a content that matches none of them is UNKNOWN. The order matters only
# where two formats could both claim a prefix, and the assertion in group 43 proves no
# format's probe can shadow a later one's.
ORDER = (KFW, KRX, UF2, IHEX, SREC, RAW_ARM, QS_PACK)


def _rd32(b, o=0):
    return int.from_bytes(b[o:o + 4], "little")


def detect(head):
    """The format of `head`, or `UNKNOWN`. Content only; no extension, no filename."""
    for fmt in ORDER:
        _, need = FORMATS[fmt]
        if len(head) < need:
            continue
        if _probe[fmt](head):
            return fmt
    return UNKNOWN


def _probe_kfw(b):
    return b[:4] == b"KFW1"


def _probe_krx(b):
    return b[:4] == b"KRX1" or b[:4] == b"KRX2"


def _probe_uf2(b):
    # two magic words, both required: 0x0A324655 ("UF2\n") and 0x9E5D5157
    return _rd32(b) == 0x0A324655 and _rd32(b, 4) == 0x9E5D5157


def _probe_ihex(b):
    # ':' then a two-hex-digit length, and the record length must be a legal value: kern
    # accepts any ':' line, which is how a log file starting with a colon becomes firmware.
    if b[0:1] != b":":
        return False
    try:
        n = int(b[1:3], 16)
    except ValueError:
        return False
    return 0 < n <= 255


def _probe_srec(b):
    return b[0:1] == b"S" and b"0" <= b[1:2] <= b"3"


def _probe_raw_arm(b):
    """A plausible ARMv6-M/7-M vector table: SP in SRAM, reset vector odd and in flash."""
    sp, rst = _rd32(b), _rd32(b, 4)
    return (sp & 3) == 0 and 0x2000_0400 <= sp <= 0x2004_0000 and            (rst & 1) == 1 and 0x0800_1001 <= rst < 0x0810_0000


def _probe_qs_pack(b):
    """Quansheng's updater: an ARM vector table after a 128-byte XOR stream.

    This is the one detection that has to *transform* to decide, and that is exactly why
    it is last and why it is a positive test: apply the stream, then ask whether the result
    is a vector table. kern's version asks whether the input is *not* one of the other
    formats, which accepts everything.
    """
    return _probe_raw_arm(qs_xor(bytes(b)))


_probe = {KFW: _probe_kfw, KRX: _probe_krx, UF2: _probe_uf2, IHEX: _probe_ihex,
          SREC: _probe_srec, RAW_ARM: _probe_raw_arm, QS_PACK: _probe_qs_pack}

# -- the Quansheng XOR stream ------------------------------------------------
#
# 128 bytes, from `kern`'s `sdk/flashcore/flashcore.c`, and quarantined here on purpose:
# it is one vendor's obfuscation, it is not a format, and a universal spec has no business
# knowing it. `designs/` exists so that knowledge lives beside the code that needs it
# instead of inside the contract. A platform with no Quansheng hardware links none of it.
QS_XOR = bytes([0x47, 0x22, 0xC0, 0x52, 0x5D, 0x57, 0x48, 0x94, 0xB1, 0x60, 0x60, 0xDB, 0x6F, 0xE3, 0x4C, 0x7C, 0xD8, 0x4A, 0xD6, 0x8B, 0x30, 0xEC, 0x25, 0xE0, 0x4C, 0xD9, 0x00, 0x7F, 0xBF, 0xE3, 0x54, 0x05, 0xE9, 0x3A, 0x97, 0x6B, 0xB0, 0x6E, 0x0C, 0xFB, 0xB1, 0x1A, 0xE2, 0xC9, 0xC1, 0x56, 0x47, 0xE9, 0xBA, 0xF1, 0x42, 0xB6, 0x67, 0x5F, 0x0F, 0x96, 0xF7, 0xC9, 0x3C, 0x84, 0x1B, 0x26, 0xE1, 0x4E, 0x3B, 0x6F, 0x66, 0xE6, 0xA0, 0x6A, 0xB0, 0xBF, 0xC6, 0xA5, 0x70, 0x3A, 0xBA, 0x18, 0x9E, 0x27, 0x1A, 0x53, 0x5B, 0x71, 0xB1, 0x94, 0x1E, 0x18, 0xF2, 0xD6, 0x81, 0x02, 0x22, 0xFD, 0x5A, 0x28, 0x91, 0xDB, 0xBA, 0x5D, 0x64, 0xC6, 0xFE, 0x86, 0x83, 0x9C, 0x50, 0x1C, 0x73, 0x03, 0x11, 0xD6, 0xAF, 0x30, 0xF4, 0x2C, 0x77, 0xB2, 0x7D, 0xBB, 0x3F, 0x29, 0x28, 0x57, 0x22, 0xD6, 0x92, 0x8B])


def qs_xor(data, offset=0):
    """Apply the stream at a *file* offset: the stream repeats every 128 bytes from 0."""
    out = bytearray(data)
    for i in range(len(out)):
        out[i] ^= QS_XOR[(offset + i) % len(QS_XOR)]
    return bytes(out)

# -- validation --------------------------------------------------------------

OK = 0
E_BAD_FORMAT, E_SIZE, E_BAD_MSP, E_BAD_RESET, E_WRONG_BOARD, E_OPTBYTE, E_LOW_BATTERY,     E_CRC = range(1, 9)
STATUS_NAMES = ("Ok", "BadFormat", "SizeOverflow", "BadMsp", "BadResetVector",
                "WrongBoard", "OptByteHazard", "LowBattery", "CrcMismatch")

# Point 6 of the validation is a *scan*, and it is the only one that reads the whole page.
# Two 32-bit words trigger it: PY32F071's FLASH_OPTKEY1/2. Any part with an option-byte
# key register has this hazard and the values are per-part, which is why they are
# parameters and not constants here.
OPTBKEY_HAZARDS = (0x0819_2A3B, 0x4C5D_6E7F)


@dataclass
class Bounds:
    """What a platform tells an image validator. Numbers only; no part is named.

    `sram_base` is a **parameter and not a constant**, and the first draft of this file had
    it hard-coded to `0x2000_0000` inside `from_platform` -- which is ARM's SRAM base. On a
    RISC-V part, an AVR, or a platform whose RAM is aliased, that single line would have
    rejected every valid image as `BadMsp`, and the failure would have looked like the
    image's fault. A universal validator cannot contain one architecture's address map.
    """
    app_base: int
    app_limit: int
    sram_base: int
    sram_size: int
    kboot_base: int = 0
    board_id: int = 0
    min_vbat_mv: int = 6800
    arch: object = None            # a `region.Arch`; None means "bounds and CRC only"

    @classmethod
    def from_platform(cls, p, app_base=None, arch=None):
        """Derive bounds from a `krx.platform.Platform`, and its entry convention too.

        `app_base` is the slot the image will occupy, which a platform does not know on its
        own: it is `BOOT.md`'s slot table that decides, because two slots is the normal case
        and an image validator that assumed the first one would validate the wrong hole.

        `p.sram_base` is read when the platform carries one, because a part that put its RAM
        somewhere else is the normal case outside ARM. A platform that does not say gets a
        base that makes every `BadMsp` check vacuous rather than wrong: **an unverifiable
        check must not pass, and must not fail either.**
        """
        import region as G
        base = app_base if app_base is not None else 0
        a = arch if arch is not None else G.for_platform(p)
        # The RAM base comes from the architecture row, because "where does RAM live" is a
        # property of the CPU family and not of the board -- ARM at `0x2000_0000`, RISC-V at
        # `0x8000_0000`, AVR at `0x100` in data space. A part that remaps it overrides here,
        # and a part whose architecture declares none (mask ROM, `opaque`) gets a base that
        # makes the range check vacuous instead of wrong.
        sram = getattr(p, "sram_base", None) or a.sram_base
        return cls(app_base=base, app_limit=base + (p.flash or (1 << 32)) // 64,
                   sram_base=sram, sram_size=p.ram, arch=a)


def optbyte_hazard(data, keys=OPTBKEY_HAZARDS):
    """Does this image contain a write of an option-byte key? Word-aligned, like kern's."""
    for i in range(0, len(data) - 3, 4):
        if _rd32(data, i) in keys:
            return True
    return False


def validate(page0, total_bytes, bounds, is_guest=False, arch=None):
    """The four universal checks, then **the architecture's** entry contract (BOOT.md §10.2).

    Returns `(status, detail)`. `detail` names the failing *thing* and its value, because
    "BadResetVector" alone has never helped anybody debug a build.

    **The architecture's checks are delegated and never assumed.** The first version of this
    function read a stack pointer out of word 0 and a reset vector out of word 1 for every
    image on every platform: correct for ARM, and wrong for everything else. It would have
    refused every valid RISC-V image as `BadMsp`, and the refusal would have looked like the
    image's fault. `region.Arch.check()` is now the only code that knows how an image is
    entered, and `Unsupported` means exactly that: the check did not run, and this function
    must not substitute its own.

    That substitution is not hypothetical -- the replacement below was written with the ARM
    block still in it after the delegation, and group 43 caught it by validating a 256-byte
    image with an `opaque` architecture and getting `BadMsp` back.
    """
    import region as G
    if len(page0) < 16 or total_bytes < 256:
        return E_BAD_FORMAT, f"page0 {len(page0)} B, image {total_bytes} B"
    a = arch if arch is not None else getattr(bounds, "arch", None)
    max_end = bounds.kboot_base if (is_guest and bounds.kboot_base > bounds.app_base) \
        else bounds.app_limit
    if not max_end:
        return E_SIZE, "the platform declared no limit for this slot"
    if bounds.app_base + total_bytes > max_end:
        return E_SIZE, f"{total_bytes} B at {bounds.app_base:#x} overruns {max_end:#x}"
    if a is not None:
        status, detail = a.check(page0, bounds)
        if status in ("BadMsp", "BadResetVector", "BadFormat"):
            return {"BadMsp": E_BAD_MSP, "BadResetVector": E_BAD_RESET,
                    "BadFormat": E_BAD_FORMAT}[status], detail
        # "Ok" and "Unsupported" both fall through: the architecture either checked its
        # entry rule or declared it cannot, and either way the universal checks still run.
    if optbyte_hazard(page0):
        return E_OPTBYTE, "the image writes an option-byte key"
    return OK, "ok"


def power_gate(vbat_mv, usb_vbus, bounds):
    """A brownout during an erase is how a radio dies, so this is a precondition."""
    if usb_vbus or vbat_mv >= bounds.min_vbat_mv:
        return OK, "ok"
    return E_LOW_BATTERY, f"{vbat_mv} mV < {bounds.min_vbat_mv} mV with no VBUS"


# -- the formats the host writes, and the one it reads ----------------------
#
# Three ways to carry the same image, and each exists because a different host already
# speaks it. The spec's claim is that all three reconstruct the *same bytes*, which is the
# only thing worth asserting: a format that round-trips to something else is a format that
# has silently added a step.

KRX_HEADER = 18          # 4 magic + 1 version + 3 length + 4 base + 2 board + 4 crc32
#
# **18, and not 20 or 24.** The first draft had two zero bytes after `board_id` to make the
# CRC land on a four-byte boundary, which is exactly the "reserved" padding this whole set
# bans -- and the ban is not cosmetic: a pad byte is a byte some other implementation will
# eventually put something in. Two bytes of alignment are worth less than one rule.


def krx_wrap(payload, base, board_id=0, version=1):
    """magic + version + length + base + board + crc32 + payload: six fields, no others."""
    return (b"KRX1" + bytes([version]) + len(payload).to_bytes(3, "little") +
            base.to_bytes(4, "little") + board_id.to_bytes(2, "little") +
            _crc32(payload).to_bytes(4, "little") + payload)


def krx_unwrap(blob):
    """(payload, base, board_id) or None. Length and CRC are both checked."""
    if len(blob) < KRX_HEADER or blob[:4] != b"KRX1":
        return None
    n = int.from_bytes(blob[5:8], "little")
    if KRX_HEADER + n != len(blob):
        return None
    body = blob[KRX_HEADER:]
    if _crc32(body) != _rd32(blob, 14):
        return None
    return (body, _rd32(blob, 8), int.from_bytes(blob[12:14], "little"))


def _crc32(data):
    crc = 0xFFFFFFFF
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ (0xEDB88320 if crc & 1 else 0)
    return crc ^ 0xFFFFFFFF


def ihex_build(payload, base, width=32):
    """Intel HEX at `base`. 16 bytes a record, an extended-address record when needed."""
    lines = []

    def rec(n, addr, typ, data):
        body = bytes([n]) + addr.to_bytes(2, "big") + bytes([typ]) + data
        ck = (-sum(body)) & 0xFF
        return b":" + body.hex().upper().encode() + ("%02X" % ck).encode()

    up = None
    for off in range(0, len(payload), 16):
        a = base + off
        if width == 32 and (a >> 16) != up:
            up = a >> 16
            lines.append(rec(2, 0, 4, up.to_bytes(2, "big")))
        lines.append(rec(len(payload[off:off + 16]), a & 0xFFFF, 0, payload[off:off + 16]))
    lines.append(rec(0, 0, 1, b""))
    return b"\n".join(lines) + b"\n"


def srec_build(payload, base):
    """Motorola S-Record at `base`: S3 records, then an S7 terminator."""
    out = []
    for off in range(0, len(payload), 16):
        chunk = payload[off:off + 16]
        addr = base + off
        body = addr.to_bytes(4, "big") + chunk
        ck = (~sum(bytes([len(body) + 1]) + body)) & 0xFF
        out.append(b"S3" + ("%02X" % (len(body) + 1)).encode() + body.hex().upper().encode()
                   + ("%02X" % ck).encode())
    body = base.to_bytes(4, "big")
    ck = (~sum(bytes([len(body) + 1]) + body)) & 0xFF
    out.append(b"S7" + ("%02X" % (len(body) + 1)).encode() + body.hex().upper().encode()
               + ("%02X" % ck).encode())
    return b"\n".join(out) + b"\n"


def ihex_parse(text):
    """`(payload, base)` or `None`. Verifies every record's checksum, like kern does not."""
    data, base, up = bytearray(), None, 0
    for line in text.replace(b"\r", b"").split(b"\n"):
        if not line:
            continue
        if line[:1] != b":" or len(line) < 11:
            return None
        raw = bytes.fromhex(line[1:].decode())
        if (-sum(raw)) & 0xFF:
            return None
        n, addr, typ = raw[0], int.from_bytes(raw[1:3], "big"), raw[3]
        body = raw[4:4 + n]
        if typ == 0:
            if base is None:
                base = (up << 16) + addr
            if (up << 16) + addr != base + len(data):
                return None
            data += body
        elif typ == 4:
            up = int.from_bytes(body, "big")
        elif typ == 1:
            break
    return (bytes(data), base) if base is not None else None


def srec_parse(text):
    """`(payload, base)` or `None`."""
    data, base = bytearray(), None
    for line in text.replace(b"\r", b"").split(b"\n"):
        if not line.startswith(b"S") or len(line) < 10:
            continue
        kind = line[1:2]
        if kind not in (b"0", b"1", b"2", b"3", b"7", b"8", b"9"):
            return None
        raw = bytes.fromhex(line[2:].decode())
        if (~sum(raw)) & 0xFF:
            return None
        n = raw[0]
        alen = {b"0": 2, b"1": 2, b"2": 3, b"3": 4, b"7": 4, b"8": 3, b"9": 2}[kind]
        addr = int.from_bytes(raw[1:1 + alen], "big")
        body = raw[1 + alen:-1]
        if kind in (b"7", b"8", b"9"):
            break
        if base is None:
            base, entry = addr, addr
            data += body
            continue
        if addr != base + len(data):
            return None
        data += body
    return (bytes(data), base) if base is not None else None
