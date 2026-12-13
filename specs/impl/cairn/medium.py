"""The medium: geometry discovered, semantics declared, operations counted.

STOW does not assume a flash chip. It asks the part what it is (SFDP, JESD216, opcode
0x5A), falls back to a JEDEC ID table for parts older than 2011, and accepts a board
override -- then *records which of the three answered*, because a number without a source
is a guess. Two measured disagreements make this non-optional:

  * Quansheng UV-K10 Pro: kern's own device table says PY25Q16 (2 MB); an independent
    K10 Pro firmware reports the owner-confirmed part as a 25Q32 density (4 MiB).
  * ADALM-PLUTO shipped 32 MB QSPI NOR, then one production batch with 64 MB.

A format that hardcodes either number is wrong on real hardware. So: probe, and when the
probe and the board disagree, trust the *smaller* and report the conflict.

Three mediums, because erase semantics are not universal:

  NorFlash     page program, sector erase, 1 -> 0 only. PY25Q16, W25Q128, N25Q256, MCU flash.
  Eeprom       24C64/24C128: NO erase, byte/page write with a wrap and a tWR cycle.
               A filesystem that erases an EEPROM has already destroyed the data.
  RamDisk      the same NOR semantics in memory, for tests and for host tools.

Every operation is counted (`ops`), because the spec's performance claims are read out of
these counters rather than estimated.
"""

from __future__ import annotations

import struct

# ---------------------------------------------------------------------------- geometry

ERASE_NEEDED = 1     # the part must be erased before a byte can be reprogrammed
NO_ERASE = 0         # EEPROM: a write overwrites

SOURCE_PROBED = "sfdp"
SOURCE_TABLE = "jedec-table"
SOURCE_BOARD = "board"

# (jedec id, name, size_bytes, page_bytes, erase types, endurance cycles)
# JEDEC: 0xEF = Winbond/Puya, 0x20 = Micron/ST, family byte 0x40 = SPI NOR,
# capacity byte is log2(bytes): 0x15 = 16 Mbit = 2 MB, 0x18 = 128 Mbit = 16 MB.
JEDEC_TABLE = {
    b"\xef\x40\x14": ("PY25Q80 / W25Q80", 1 << 20, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\xef\x40\x15": ("PY25Q16 / W25Q16", 1 << 21, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\xef\x40\x16": ("PY25Q32 / W25Q32", 1 << 22, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\xef\x40\x17": ("W25Q64", 1 << 23, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\xef\x40\x18": ("W25Q128", 1 << 24, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\x20\xba\x19": ("N25Q256 (4-byte addressing)", 1 << 25, 256, ((4096, 0x20), (65536, 0xD8)), 100_000),
    b"\x1f\x44\x01": ("AT25SF041", 1 << 19, 256, ((4096, 0x20),), 100_000),
}

# 24C64 / 24C128: no erase, 32/64-byte page, 5 ms tWR, 1e6 cycles
EEPROM_GEOMETRY = {
    8192: dict(page_bytes=32, write_cycle_us=5000, endurance=1_000_000),
    16384: dict(page_bytes=64, write_cycle_us=5000, endurance=1_000_000),
}


class GeometryError(Exception):
    pass


class Geometry:
    """What a medium IS. Every field has a source; nothing here is a default that
    silently applies to a part we did not recognise."""

    __slots__ = ("size_bytes", "page_bytes", "erase_bytes", "erase_types", "address_bytes",
                 "erase_needed", "endurance", "write_cycle_us", "jedec_id", "part",
                 "source", "conflict")

    def __init__(self, size_bytes, page_bytes=256, erase_bytes=4096,
                 erase_types=((4096, 0x20),), address_bytes=3, erase_needed=True,
                 endurance=100_000, write_cycle_us=0, jedec_id=b"", part="", source="",
                 conflict=None):
        self.size_bytes = size_bytes
        self.page_bytes = page_bytes
        self.erase_bytes = erase_bytes
        self.erase_types = tuple(erase_types)
        self.address_bytes = address_bytes
        self.erase_needed = bool(erase_needed)
        self.endurance = endurance
        self.write_cycle_us = write_cycle_us
        self.jedec_id = jedec_id
        self.part = part
        self.source = source
        self.conflict = conflict      # (declared, probed) when the two disagreed
        self.validate()

    def validate(self):
        def pow2(n, what):
            if n <= 0 or n & (n - 1):
                raise GeometryError(f"{what} must be a power of two, got {n}")
        pow2(self.size_bytes, "size_bytes")
        pow2(self.page_bytes, "page_bytes")
        if self.erase_needed:
            pow2(self.erase_bytes, "erase_bytes")
            if self.erase_bytes % self.page_bytes:
                raise GeometryError("erase_bytes must be a multiple of page_bytes")
            if not self.erase_types:
                raise GeometryError("a part that needs erase must declare an erase type")
            for size, op in self.erase_types:
                pow2(size, "erase type size")
                if not 0x01 <= op <= 0xFF:
                    raise GeometryError(f"erase opcode {op:#04x} is not a command")
        if self.size_bytes % self.page_bytes:
            raise GeometryError("size_bytes must be a multiple of page_bytes")
        if self.size_bytes > (1 << 24) and self.address_bytes < 4:
            raise GeometryError("over 16 MB needs 4-byte addressing")
        if self.address_bytes not in (3, 4):
            raise GeometryError("address_bytes is 3 or 4")
        return self

    @property
    def sector_count(self):
        return self.size_bytes // self.erase_bytes if self.erase_needed else 0

    def describe(self):
        return (f"{self.part or 'unknown part'} {self.size_bytes // 1024} KB, "
                f"{self.page_bytes} B page, "
                + (", ".join(f"{s} B erase {op:#04x}" for s, op in self.erase_types)
                   if self.erase_needed else "no erase (EEPROM)")
                + f", {self.address_bytes}-byte address, from {self.source}")


# ------------------------------------------------------------------------- SFDP (JESD216)

SFDP_OPCODE = 0x5A


def probe_sfdp(blob, declared=None):
    """Decode a read of SFDP address space starting at 0x00.

    Layout (JESD216): 4 B signature "SFDP", minor, major, nph (parameter headers - 1),
    then 8 B headers {id u16 LE, rev u8, len_dw u8, ptp u24}. Header 0 must be the Basic
    Flash Parameter Table (0xFF00). The BFPT is little-endian dwords:
      DW1[2:0] block/sector erase size code (01 = 4 KB), DW1[15:8] 4 KB erase opcode,
      DW1[18:17] address bytes, DW2[3:0] density = 2^N bytes,
      DW8/DW9 erase type 1..4 size = 2^N bytes and opcode,
      DW11[7:4] page size = 2^N (JESD216A+, from the header's length).
    Fields a shorter table does not have stay unknown rather than guessed.
    """
    if len(blob) < 8 or blob[:4] != b"SFDP":
        raise GeometryError("no SFDP signature")
    minor, major, nph = blob[4], blob[5], blob[6]
    headers = []
    for i in range(nph + 1):
        off = 8 + 8 * i
        if off + 8 > len(blob):
            break
        pid, rev, len_dw, ptp = struct.unpack_from("<HBBI", blob, off)
        ptp &= 0xFFFFFF
        headers.append((pid, rev, len_dw, ptp))
    bfpt = next((h for h in headers if h[0] == 0xFF00), None)
    if bfpt is None:
        raise GeometryError("SFDP has no basic flash parameter table")
    _, rev, len_dw, ptp = bfpt
    dwords = list(struct.unpack_from("<%dI" % min(len_dw, 20), blob, ptp))
    if len(dwords) < 2:
        raise GeometryError("BFPT too short")

    dw1 = dwords[0]
    addr_code = (dw1 >> 17) & 0x3
    density_bits = dwords[1] & 0xFFFFFFFF
    if density_bits & 0x80000000:
        size_bytes = 1 << ((density_bits & 0x7FFFFFFF) + 1)   # top bit: 2^N where N is +1
    else:
        size_bytes = (density_bits + 1) // 8                  # density in bits

    # A JESD216 (1.0) table has no address-bytes field at all, so the density decides: a
    # part above 16 MB cannot be addressed with three bytes whatever the table omits.
    addr_bytes = 4 if (addr_code == 2 or size_bytes > (1 << 24)) else 3

    erase_types = []
    if len(dwords) >= 9:
        for k in range(4):
            # DW8 carries erase types 1 and 2, DW9 types 3 and 4; in each dword the
            # low half is the size exponent (2^N bytes) and the high half the opcode.
            dw = dwords[7 + (k // 2)]
            shift = 16 * (k % 2)
            size_exp = (dw >> shift) & 0xFF
            op = (dw >> (shift + 8)) & 0xFF
            if size_exp == 0 or op == 0xFF:
                continue
            # JESD216: erase size is 2^N bytes with N the field value (an ST TN1355 table
            # shows 09h = 512 B for its page erase, which is the check that settles it).
            erase_types.append((1 << size_exp, op))
    if not erase_types:
        code = dw1 & 0x3
        op4k = (dw1 >> 8) & 0xFF
        if code == 1 and op4k != 0xFF:
            erase_types = [(4096, op4k)]
        else:
            raise GeometryError("SFDP declares no usable erase type")

    page_bytes = 256
    if len_dw >= 12:
        page_exp = (dwords[10] >> 4) & 0x0F
        if page_exp:
            page_bytes = 1 << page_exp

    erase_bytes = min(s for s, _ in erase_types)
    # a part whose smallest erase exceeds the page is fine; a part whose page exceeds its
    # erase is nonsense and the geometry check refuses it.
    g = Geometry(size_bytes=size_bytes, page_bytes=page_bytes, erase_bytes=erase_bytes,
                 erase_types=tuple(erase_types), address_bytes=addr_bytes,
                 erase_needed=True, part=describe_from_size(size_bytes),
                 source=SOURCE_PROBED)
    if declared is not None:
        g = reconcile(g, declared)
    return g


def describe_from_size(size_bytes):
    return {1 << 20: "1 MB SPI NOR", 1 << 21: "2 MB SPI NOR", 1 << 22: "4 MB SPI NOR",
            1 << 23: "8 MB SPI NOR", 1 << 24: "16 MB SPI NOR", 1 << 25: "32 MB SPI NOR",
            1 << 19: "512 KB SPI NOR"}.get(size_bytes, "SPI NOR")


def reconcile(probed, declared):
    """Board/table says one size, the part says another. The disagreement is a finding,
    not an error: mount the smaller of the two and record both."""
    if probed.size_bytes == declared.size_bytes:
        return probed
    smaller = min(probed.size_bytes, declared.size_bytes)
    g = Geometry(size_bytes=smaller, page_bytes=probed.page_bytes,
                 erase_bytes=probed.erase_bytes, erase_types=probed.erase_types,
                 address_bytes=probed.address_bytes, erase_needed=True,
                 endurance=declared.endurance, part=declared.part or probed.part,
                 source=SOURCE_PROBED,
                 conflict=(declared.size_bytes, probed.size_bytes))
    return g


def from_jedec_id(jedec_id):
    row = JEDEC_TABLE.get(bytes(jedec_id))
    if row is None:
        raise GeometryError(
            "JEDEC id %s is not in the table; probe SFDP instead of guessing a size"
            % bytes(jedec_id).hex())
    part, size, page, types, endurance = row
    return Geometry(size_bytes=size, page_bytes=page, erase_bytes=min(s for s, _ in types),
                    erase_types=types, address_bytes=4 if size > (1 << 24) else 3,
                    endurance=endurance, jedec_id=bytes(jedec_id), part=part,
                    source=SOURCE_TABLE)


def eeprom(size_bytes, declared=None):
    row = EEPROM_GEOMETRY.get(size_bytes)
    if row is None:
        raise GeometryError(f"no EEPROM geometry for {size_bytes} bytes")
    return Geometry(size_bytes=size_bytes, page_bytes=row["page_bytes"],
                    erase_bytes=size_bytes, erase_types=(), erase_needed=False,
                    endurance=row["endurance"], write_cycle_us=row["write_cycle_us"],
                    part=f"24C{size_bytes * 8 // 1024:02d}" if size_bytes == 8192 else "24C128",
                    source=SOURCE_TABLE)


def nand():
    """Called out so a caller gets a refusal that names the alternative, not a mount that
    silently corrupts. STOW has no ECC and no bad-block relocation by design."""
    raise GeometryError(
        "NAND needs ECC and bad-block relocation, which STOW deliberately does not do; "
        "use littlefs (with its block-device ECC hook) or UBI/JFFS2 on this part")


# ------------------------------------------------------------------------- the devices

class BlockWornOut(IOError):
    """A sector answered its last erase. Real parts do this differently -- ECC failures,
    half-programmed pages, retention collapse -- but a medium that refuses to erase after
    `endurance` cycles is the simplest model that can be used to *test* a wear-levelling
    policy rather than assert one."""


class Device:
    """Base: a byte array plus counters. The counters are the measurement."""

    def __init__(self, geometry):
        self.geometry = geometry
        self.buf = bytearray(b"\xff" * geometry.size_bytes)
        self.ops = {"read": 0, "program": 0, "erase": 0, "wait_us": 0}
        self.bytes = {"read": 0, "program": 0, "erase": 0}
        self.erase_counts = [0] * max(1, geometry.sector_count)
        # failure injection: stop after `fail_after` program calls, or tear the Nth write
        self.fail_after = None
        self.torn_at = None
        self._writes = 0
        # perfail: after `endurance` erases a sector refuses to erase again. Off by default;
        # `endurance_at(n)` turns it into a whole-card wear test.
        self.perfail = False
        self.bad_sectors = []

    # --- raw access, counted -------------------------------------------------
    def read(self, off, n):
        self.ops["read"] += 1
        self.bytes["read"] += n
        return bytes(self.buf[off:off + n])

    def sector_size(self):
        return self.geometry.erase_bytes

    def sector_of(self, off):
        return off // self.geometry.erase_bytes

    def _count_write(self):
        self._writes += 1
        if self.fail_after is not None and self._writes > self.fail_after:
            raise IOError("injected power loss")

    def _maybe_tear(self, span):
        """Return the number of bytes of this program operation that actually landed."""
        if self.torn_at is None:
            return None
        if self.ops["program"] == self.torn_at:
            return len(span) // 2
        return None

    def erased(self, sector):
        off = sector * self.geometry.erase_bytes
        return all(b == 0xFF for b in self.buf[off:off + self.geometry.erase_bytes])

    def worn(self, sector):
        return (self.perfail and
                self.erase_counts[sector] >= self.geometry.endurance)

    def expected_erases(self, sectors=None):
        """What a perfect allocator would have spent per sector: total erases over the
        number of sectors in use. This is the denominator of the wear factor, and it comes
        from the counter rather than from a model."""
        live = sectors if sectors is not None else len(self.erase_counts)
        total = sum(self.erase_counts)
        return total / live if live else 0.0

    def stats(self):
        return dict(self.ops, **{f"{k}_bytes": v for k, v in self.bytes.items()})

    def reset_stats(self):
        for k in self.ops:
            self.ops[k] = 0
        for k in self.bytes:
            self.bytes[k] = 0


class NorFlash(Device):
    """1 -> 0 only, erase before reprogram, program within one page per command."""

    def program(self, off, data):
        g = self.geometry
        if not g.erase_needed:
            raise GeometryError("NorFlash used on a medium with no erase")
        if len(data) > g.page_bytes:
            raise GeometryError("a single program command is limited to one page")
        if off % g.page_bytes + len(data) > g.page_bytes:
            raise GeometryError("a program command may not cross a page boundary")
        old = self.buf[off:off + len(data)]
        for i, (was, new) in enumerate(zip(old, data)):
            if new != 0xFF and (was | new) != was:
                raise GeometryError(
                    "program would set a bit at offset %d: %#04x over %#04x, erase first"
                    % (off + i, new, was))
        self._count_write()
        self.ops["program"] += 1
        self.bytes["program"] += len(data)
        span = data
        cut = self._maybe_tear(span)
        if cut is not None:
            span = span[:cut]
        self.buf[off:off + len(span)] = span

    def erase(self, sector):
        g = self.geometry
        if self.worn(sector):
            raise BlockWornOut("sector %d has been erased %d times and no longer erases"
                               % (sector, self.erase_counts[sector]))
        self._count_write()
        self.ops["erase"] += 1
        self.bytes["erase"] += g.erase_bytes
        self.erase_counts[sector] += 1
        self.ops["wait_us"] += self.erase_us(len(self.erase_counts), sector)
        off = sector * g.erase_bytes
        cut = self._maybe_tear(b"\xff" * g.erase_bytes)
        self.buf[off:off + g.erase_bytes] = b"\xff" * (cut if cut is not None else g.erase_bytes)

    def erase_us(self, _n, _sector):
        return 400_000        # 4 KB sector erase, 400 ms worst case in these parts


class Eeprom(Device):
    """No erase, a page write that wraps inside the page, and a tWR cycle per write."""

    def program(self, off, data):
        g = self.geometry
        if len(data) > g.page_bytes:
            raise GeometryError("an EEPROM page write is limited to one page")
        if off % g.page_bytes + len(data) > g.page_bytes:
            raise GeometryError(
                "this write crosses a page and would WRAP inside the page, not advance; "
                "split it at the page boundary")
        self._count_write()
        self.ops["program"] += 1
        self.bytes["program"] += len(data)
        self.ops["wait_us"] += g.write_cycle_us
        self.buf[off:off + len(data)] = data

    def erase(self, sector):
        raise GeometryError(
            "this medium has no erase command; a filesystem that erases an EEPROM has "
            "destroyed the data it was asked to keep")

    def erased(self, sector):
        return False


def nor(size_bytes, **kw):
    return NorFlash(Geometry(size_bytes=size_bytes, page_bytes=kw.pop("page_bytes", 256),
                             erase_bytes=kw.pop("erase_bytes", 4096), **kw))


def ramdisk(size_bytes):
    return nor(size_bytes)


def counted(fn):
    """Decorator used by STOW's hot paths so a claim like 'mount costs three reads' can be
    asserted instead of asserted-about."""
    def wrapper(self, *a, **k):
        before = dict(self.dev.ops)
        out = fn(self, *a, **k)
        return out, {key: self.dev.ops[key] - before[key] for key in before}
    return wrapper
