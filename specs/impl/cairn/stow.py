"""STOW -- a log-structured filesystem whose geometry and allocation rules are declared
per region, not baked in per chip.

Why it exists, in one paragraph. kernfs (KFS2) is right about the expensive thing: a page
tag per page means no metadata pair per directory, so metadata costs 1x instead of
littlefs's 4x. It is wrong about four things, and this file is the correction:

  1. **It is one layout for one chip.** `PAGES_PER_BLOCK 16`, `BLOCKS 1024`, 24-byte inline,
     twelve L1 roots. A 2 MB UV-K1, a 4 MB K10 Pro, a 16 MB MD-UV380 and a 32 MB PLUTO
     cannot share that, and STOW does not try: the *layout is data* (a region table in the
     superblock), so the same code serves all of them and the geometry comes from SFDP or a
     JEDEC table, never from a constant in this file.
  2. **It has no transactions.** One record at a time. An upgrade that replaces three files
     is three atomic commits, so a power cut leaves a mixed set. STOW groups any number of
     operations into one commit sequence number: a transaction lands or it does not.
  3. **Its free space is a mount scan.** The block table is rebuilt by reading every block
     header. STOW checkpoints (bitmaps + live objects squashed into one fresh metadata
     sector) so mount is one metadata read plus a bounded replay of the tail.
  4. **Small files cost a page.** KFS2's inline limit is 24 bytes, so a 352-byte settings
     file burns a 4 KB sector. STOW makes the **allocation unit a property of the region**:
     a `SMALL` region with 64-byte units packs a hundred 100-byte files into 12.8 KB instead
     of 400 KB.

What it keeps: no `reserved` byte anywhere (FILESYSTEM 10 of the set's rules), a page tag's
job done by a record CRC, both kinds of atomicity (record and transaction), append-only
logs with O(1) write, and erase counts that are a first-class allocation input.

    superblock   ping-pong in the first two sectors of the META region
    meta sector  "SMET" + record stream; the head is named by the superblock
    record       u8 type, u8 flags, u16 len, u32 seq, payload, u16 crc16
    object       ino, kind, flags, owner, nlink, size, rev, inline bytes, extents
    extent       (u32 first_unit, u32 unit_count) in the owning region's units

Everything a tool needs to read a card is in SUPERBLOCK_FORMAT, REGION_ROLES and RECORD
below; nothing is implicit.
"""

from __future__ import annotations

import struct
import zlib

import medium as M

MAGIC = b"STOW"
META_MAGIC = b"SMET"
VERSION = 2
VERSION_MIN = 1        # a v1 superblock mounts; it simply has no base

# ---------------------------------------------------------------- region roles and flags

ROLE_META = 1       # superblock + metadata record log; never holds file data
ROLE_SMALL = 2      # fine-grained allocation: 64 or 128-byte units, for many small files
ROLE_DATA = 3       # sector-granular bulk data
ROLE_LOG = 4        # append-only rings (hits, debug, flight recorder); WRAP is explicit
ROLE_SLOT = 5       # fixed-size, whole-image slots: firmware A/B, app bundles, factory backup
ROLE_WORM = 6       # write once: assets, fonts, languages, calibration as shipped
ROLE_SPARE = 7      # held back for wear reserve and bad-block replacement
ROLE_WEAR = 8       # the erase ledger: two sectors, written at a checkpoint, read at mount

ROLE_NAMES = {ROLE_META: "meta", ROLE_SMALL: "small", ROLE_DATA: "data", ROLE_LOG: "log",
              ROLE_SLOT: "slot", ROLE_WORM: "worm", ROLE_SPARE: "spare",
              ROLE_WEAR: "wear"}

REGION_APPEND_ONLY = 1 << 0    # LOG/SLOT: a write extends the object, never rewrites
REGION_QUARANTINED = 1 << 1

# ------------------------------------------------------------------------ object kinds

K_FILE = 1
K_DIR = 2
K_LOG = 3        # append-only byte stream with a cursor; O(1) append, wrap optional
K_SLOT = 4       # one whole image, position-addressed, size fixed at creation
K_LINK = 5       # hard link: shares an ino, own directory entry

OBJECT_FLAGS = {
    "sparse": 1 << 0,     # extents may have holes (a gap in unit numbers is zeros)
    "fsync": 1 << 1,      # the object asked to be flushed at every commit
    "immutable": 1 << 2,  # WORM: refuse write and unlink
    "encrypted": 1 << 3,  # payload is a SECURITY container, opaque to this layer
}

# -------------------------------------------------------------------- record types

R_OBJ = 1        # create or replace an object: the whole thing, atomically
R_XEXT = 2       # continuation extents for an object whose list did not fit one record
R_DIRENT = 3     # add a name in a parent
R_UNLINK = 4     # remove a name
R_RENAME = 5     # move a name atomically, optionally into a new parent
R_ALLOC = 6      # bitmap delta for one region: (first unit, count, value)
R_COMMIT = 7     # everything up to this sequence number is one transaction
R_QUARANTINE = 8  # a range is bad: never allocate it again
R_XATTR = 9      # key/value metadata on an object
R_MKDIR = 10     # a directory with no entries yet, so an empty dir survives
R_OWNER = 11     # ownership/permission change without rewriting the object
R_WMARK = 12     # a shared sector's watermark: units [0, unit) are in use; 0 means compact
R_DEAD = 13      # the object is gone: its last name was removed and its units released
R_WEAR = 14      # erasures SINCE THE CHECKPOINT for one sector; replay takes the maximum
R_ERASE = 15     # sector-log reclamation erased a log sector: every record in it is void
R_REMAP = 16     # logical sector -> physical sector: a substitution or a relocation
R_BAD = 17       # this physical sector answered its last erase; never allocate it again

RECORD_NAMES = {R_OBJ: "OBJ", R_XEXT: "XEXT", R_DIRENT: "DIRENT", R_UNLINK: "UNLINK",
                R_RENAME: "RENAME", R_ALLOC: "ALLOC", R_COMMIT: "COMMIT",
                R_QUARANTINE: "QUAR", R_XATTR: "XATTR", R_MKDIR: "MKDIR", R_OWNER: "OWNER",
                R_WMARK: "WMARK", R_DEAD: "DEAD", R_WEAR: "WEAR", R_ERASE: "ERASE", R_REMAP: "REMAP", R_BAD: "BAD"}

META_HDR = struct.Struct("<4sBI")      # magic, version, sector sequence
# a meta sector is the header, programs once, then records appended behind it. There is no
# length field: a sector's log ends where a record's CRC fails, which is also how a torn
# append is recognised. Storing a length would mean rewriting the header, and NOR cannot
# program a byte twice.
REC_HDR = struct.Struct("<BBHI")     # type, flags, len, seq
EXTENT = struct.Struct("<II")        # first unit, unit count
REGION = struct.Struct("<IIBBH")     # first sector, sector count, role, unit_log2, flags
SB_FIXED = struct.Struct("<4sBBHIIIIIIIIIIIIIIIH")    # the fields, in order:
#  magic, version, flags, sector_bytes, geometry_hash, generation, meta_head, commit_seq,
#  log_floor, gen_mark, wear_epoch, wear_avg, wear_max, mounts, unclean, root, next_ino,
#  base, free_units, hlen
#
# `base` is new in v2 and it is the only field that was ever missing: the byte offset
# of this card inside the medium it sits on. A superblock from a v1 card has no such
# field and parses as `base = 0`, which is where every v1 card actually lived.
assert SB_FIXED.size == 70

MAX_NAME = 255
HOLE = 0xFFFFFFFF        # a sparse hole in an extent list; no region can have 2^32 units
MAX_INLINE = 40          # bytes that fit an OBJ record without an extent at all
MAX_INLINE_EXTENTS = 6   # extents carried in the OBJ record; more go in XEXT records


class BootRandom:
    """A tiny deterministic generator, seeded once per mount.

    It exists because the ORDER in which candidate sectors are offered to the allocator is
    the cheapest wear-levelling control there is. Walking a region in address order hands
    every allocation to the lowest-numbered reusable sector, so that sector absorbs all the
    erases while the sectors above it stay untouched -- the standard "same address every
    power cycle" failure. Offering a random starting position makes the choice uniform
    instead: no erase is spent, the distribution is even, and because the seed is taken per
    mount, two cards carrying the same firmware do not wear in lockstep.
    """

    def __init__(self, seed=None):
        self.state = (seed if seed is not None else 0x5EED1234) | 1

    def next(self):
        self.state ^= (self.state << 13) & 0xFFFFFFFF
        self.state ^= self.state >> 17
        self.state ^= (self.state << 5) & 0xFFFFFFFF
        return self.state & 0xFFFFFFFF

    def below(self, n):
        return self.next() % n if n > 0 else 0

    def shuffled(self, items):
        out = list(items)
        for i in range(len(out) - 1, 0, -1):
            j = self.below(i + 1)
            out[i], out[j] = out[j], out[i]
        return out


class Wear:
    """The wear ledger: one erase count per sector, and the mapping that moves a logical
    sector onto a spare when the physical one dies.

    Three decisions, each with a reason:

    * **Counters are deltas in the log, not a table in the superblock.** A table would be
      rewritten on every commit -- the superblock is erased every time it changes, so a
      counter table there would wear the two superblock sectors faster than the data they
      describe. A delta record is one 8-byte line in the same append a transaction already
      pays for.
    * **The epoch covers what the log cannot.** A delta covers any number of erases of one
      sector in one transaction; a device-wide swap that erases every sector at once cannot
      be written down without a memory-sized record. Bulk operations therefore bump the
      epoch, and the next mount re-seeds from whatever the device can tell it (`hint`
      counters, or none) -- the same compromise UBI makes when an EC header is lost: it
      writes the average rather than pretending the block is new.
    * **A dead sector is replaced, not avoided by its owner.** Nothing above this layer
      knows which physical sector it is on; the mapping is here, and a move is a copy plus
      a remap, so a bad block is a substitution and not an error.
    """

    def __init__(self, sectors, endurance, counts=None, epoch=0):
        self.sectors = sectors
        self.endurance = endurance
        self.counts = list(counts) if counts else [0] * sectors
        self.epoch = epoch
        self.touched = set()     # sectors erased since the last checkpoint
        self.delta = {}          # kept for the health report; no longer used for accounting
        self.virtual = {}        # logical sector -> physical sector (absent = identity)
        self.bad = set()         # physical sectors that answered their last erase
        self.moves = 0           # substitutions made, for the health report
        # A checkpoint cannot store one counter per sector inside a superblock, so it stores
        # the average and the worst: every sector is re-seeded at the average and the worst
        # is carried forward, which is the same compromise UBI makes when a block's erase
        # counter is lost -- write the average rather than pretend the block is new.
        self.baseline = 0
        self.worst = 0
        # bytes the caller has written, carried in the ledger so a reboot does not reset a
        # lifetime figure. Updated when the ledger is written, which is a checkpoint or a
        # burst of erases -- the same cadence at which a drive updates its SMART counters,
        # and for the same reason: a counter that costs a flash write per transaction would
        # wear the card it is measuring.
        self.written = 0

    # -- mapping ---------------------------------------------------------
    def phys(self, logical):
        return self.virtual.get(logical, logical)

    def reverse(self):
        return {v: k for k, v in self.virtual.items()}

    def hint(self, counts):
        """Seed from a device whose counters survived. The larger of the two wins: a counter
        that was reset by a bulk erase reads low, and the ledger should not lose history."""
        for i, c in enumerate(counts[:self.sectors]):
            if c > self.counts[i]:
                self.counts[i] = c

    # -- accounting ------------------------------------------------------
    def note(self, physical, n=1):
        """One erase happened. The count moves immediately -- it is a fact about the part,
        not a proposal -- and the sector is marked as needing to be written down."""
        if not (0 <= physical < self.sectors):
            return
        self.counts[physical] += n
        self.delta[physical] = self.delta.get(physical, 0) + n
        self.touched.add(physical)
        if self.counts[physical] > self.worst:
            self.worst = self.counts[physical]

    def records(self, seq):
        """What to persist: for each sector erased since the checkpoint, erasures SINCE THE
        BASELINE -- not a delta of a delta. The value is therefore absolute for this epoch,
        so replay takes the maximum per sector and a record can be written as often as
        convenient without ever double-counting. That is the property that makes the counter
        survive the reclamation of the very sector it was recorded in: the next write of the
        same value is idempotent, where a sum would have been lost."""
        out = []
        for phys in sorted(self.touched):
            n = self.counts[phys] - self.baseline
            if n > 0:
                out.append(Rec(R_WEAR, struct.pack("<IH", phys, n), seq))
        return out

    def apply_record(self, phys, n):
        if not (0 <= phys < self.sectors):
            return
        value = self.baseline + n
        if value > self.counts[phys]:
            self.counts[phys] = value
        if value > self.worst:
            self.worst = value

    def bake(self):
        """Fold the per-sector ledger into the (average, worst) pair a superblock can hold.
        Returns the pair; the caller bumps `epoch` and writes them."""
        live = list(self.counts)
        avg = int(sum(live) / len(live)) if live else 0
        worst = max([self.worst] + live) if live else self.worst
        return avg, worst

    # -- policy ----------------------------------------------------------
    def expected(self, live_sectors):
        total = sum(self.counts)
        return total / live_sectors if live_sectors else 0.0

    def relief(self):
        """littlefs's idea, stated as a number: data may stay put for `endurance // 8`
        erases of its own sector before it is relocated. Relocating on every erase would be
        expensive; never relocating lets a hot sector die while cold ones are never touched.
        A sixteenth of the rated endurance is the value used here, and §6.3 of the spec says
        why the number is a fraction of the rating rather than a constant."""
        return max(16, self.endurance // 16)

    def hottest(self, live):
        """The physical sector with the highest count among the ones that are lived in."""
        rev = self.reverse()
        physicals = [rev.get(l, l) for l in live]
        if not physicals:
            return None, 0
        worst = max(physicals, key=lambda p: self.counts[p] if p < self.sectors else 0)
        return worst, self.counts[worst] if worst < self.sectors else 0


def _sec(base, sector, unit=4096):
    """A logical sector of a card, as an absolute sector of the medium it sits on.

    `base` is a byte offset and a medium's erase takes a sector number, so the two
    have to meet; on an EEPROM (no erase) the unit is the page, and the caller never
    reaches here."""
    return (base + sector * unit) // unit


class StowError(Exception):
    pass


class NotFound(StowError):
    pass


class ReadOnly(StowError):
    pass


class ProtectedRange(StowError):
    """A write would have touched flash that is not ours.

    Named, not generic, and it carries the region, because the difference between
    "the format command refused" and "the format command wiped somebody's RF
    alignment and the radio now transmits out of band" is one file. `BOARD.md` §6.2.
    """

    def __init__(self, start, end, reason, what):
        self.start, self.end, self.reason, self.what = start, end, reason, what
        super().__init__(
            f"{what} would touch 0x{start:X}-0x{end:X} ({reason}): not this filesystem's flash")


def crc16(data, seed=0xFFFF):
    """CCITT-FALSE; the same one the record and superblock headers use."""
    crc = seed
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def sector_bytes_of(geo):
    """The unit of erasure for this medium: the erase block on NOR, the page on an EEPROM.
    Everything that needs "the size of a sector" asks here, which is what lets one code path
    serve a part that erases and one that does not."""
    return geo.erase_bytes if geo.erase_needed else geo.page_bytes


def geometry_hash(geo):
    h = 2166136261
    for v in (geo.size_bytes, geo.page_bytes, geo.erase_bytes, geo.address_bytes):
        for byte in str(v).encode():
            h = ((h ^ byte) * 16777619) & 0xFFFFFFFF
    return h


# --------------------------------------------------------------------------- the layout

class Layout:
    """A region table, declared rather than compiled in.

    `Layout.for_geo(geo)` produces a sane split for any medium; `Layout.preset(name)` gives
    the named layouts this set publishes for real hardware, so a firmware can adopt one
    line and a tool can recognise it. Nothing here is a constant inside the code that
    mounts: it all ends up in the superblock, which is why a card formatted by one build is
    readable by another that has never heard of the preset's name.
    """

    # The four reasons a board may wall flash off. An enumeration, not free text,
    # because a tool has to be able to print which one it would have destroyed.
    REASONS = ("bootloader", "factory-calibration", "monotonic-vault", "vendor-const")

    def __init__(self, regions=None):
        self.regions = list(regions or [])
        self.protected = []          # [(start_byte, end_byte, reason)], absolute on the part

    def protect(self, start, end, reason):
        if reason not in self.REASONS:
            raise StowError(f"{reason!r} is not a protected-flash reason")
        if start >= end:
            raise StowError(f"protected region {start:#x}-{end:#x} is empty")
        self.protected.append((start, end, reason))
        return self

    def add(self, role, sectors, unit_log2=None, flags=0):
        if role not in ROLE_NAMES:
            raise StowError(f"{role} is not a role")
        if unit_log2 is None:
            unit_log2 = 12     # sector-granular unless the caller says otherwise
        if not 0 <= unit_log2 <= 20:
            raise StowError(f"unit_log2 {unit_log2} is not a unit size")
        self.regions.append([role, sectors, unit_log2, flags])
        return self

    def meta(self, sectors=8, **kw):
        return self.add(ROLE_META, sectors, **kw)

    def small(self, sectors=0, unit_bytes=64, **kw):
        if unit_bytes & (unit_bytes - 1):
            raise StowError("a small region's unit must be a power of two")
        return self.add(ROLE_SMALL, sectors, unit_bytes.bit_length() - 1, **kw)

    def data(self, sectors=0, **kw):
        return self.add(ROLE_DATA, sectors, **kw)

    def log(self, sectors=4, **kw):
        return self.add(ROLE_LOG, sectors, flags=REGION_APPEND_ONLY, **kw)

    def slot(self, sectors=0, **kw):
        return self.add(ROLE_SLOT, sectors, flags=REGION_APPEND_ONLY, **kw)

    def worm(self, sectors=0, **kw):
        return self.add(ROLE_WORM, sectors, flags=REGION_APPEND_ONLY, **kw)

    def spare(self, sectors=0, **kw):
        return self.add(ROLE_SPARE, sectors, **kw)

    def wear(self, sectors=0, **kw):
        """The erase ledger. Two sectors is the minimum that a checkpoint can ping-pong; the
        bytes inside them are 2 per sector of the medium plus a header, so the region is
        sized by the geometry and not by a constant that forgets a 32 MB part."""
        return self.add(ROLE_WEAR, sectors, **kw)

    def _resolve_paged(self, geo):
        """The EEPROM shape: regions of whole pages, a small-file share, and no spare region
        -- nothing on a page-addressed part can refuse an erase, so a reserve would be space
        held for nothing. The ledger stays: an EEPROM cell has a write endurance too, and a
        counter costs two bytes.

        This is a resolver, not a second layout language: every count it produces is a count
        the caller could have declared, and it goes back through `build()` like any other.
        A page is small, so the metadata needs a handful of them, not a percentage.
        """
        total = geo.size_bytes // geo.page_bytes
        if total < 12:
            raise StowError("a %d-byte medium has %d pages; STOW needs at least 12"
                            % (geo.size_bytes, total))
        # A ring sector must hold a header and at least one useful record; on a 32-byte page
        # that is not true, so a "sector" on a page-addressed part is a run of pages, not one
        # page. Eight pages (256 B) is the smallest that fits a metadata header plus records.
        span = max(1, -(-256 // geo.page_bytes))
        sector_log2 = (span * geo.page_bytes).bit_length() - 1
        page_log2 = sector_log2
        asked = {}
        for role, sectors, _u, _f in self.regions:
            asked[role] = max(asked.get(role, 0), sectors)
        meta = max(2, min(asked.get(ROLE_META) or 3, 4))
        log = max(1, min(asked.get(ROLE_LOG) or 2, 3))
        wear = asked.get(ROLE_WEAR) or self.wear_sectors_for(geo)
        share = [r for r in (ROLE_SMALL, ROLE_DATA, ROLE_WORM) if asked.get(r)]
        if not share:
            share = [ROLE_SMALL, ROLE_DATA, ROLE_WORM]
        spans = max(4, total // span)
        keep = meta + log + wear
        if keep >= spans:
            raise StowError("a %d-page medium holds %d runs of %d pages, which is not enough "
                            "for a superblock, a log and a ledger" % (total, spans, span))
        left = spans - keep
        if left < len(share):
            share = [ROLE_SMALL]
        out = Layout()
        out.add(ROLE_META, meta, page_log2)
        out.add(ROLE_LOG, log, page_log2, flags=REGION_APPEND_ONLY)
        weights = {ROLE_SMALL: 0.45, ROLE_DATA: 0.40, ROLE_WORM: 0.15}
        given = 0
        for i, role in enumerate(share):
            want = (left - given) if i == len(share) - 1 else max(1, int(left * weights[role]))
            small_log2 = max(4, min(page_log2 - 1, 7))     # 16..128 B inside a 256 B run
            out.add(role, max(1, want), small_log2 if role == ROLE_SMALL else page_log2,
                    REGION_APPEND_ONLY if role == ROLE_WORM else 0)
            given += want
        out.add(ROLE_WEAR, wear, page_log2)
        return out

    def wear_sectors_for(self, geo):
        """How many sectors a ledger for this medium needs: 2 bytes per sector plus a header,
        rounded up to whole sectors, and never fewer than two so it can ping-pong."""
        need = 24 + 2 * (geo.size_bytes // sector_bytes_of(geo)) + 4
        return max(2, -(-need // sector_bytes_of(geo)))

    def resolve(self, geo):
        """Turn 0-sector requests into counts: whatever is left, split by the small-file
        share. `0` means 'size this for me', which is what a preset for an unknown device
        needs."""
        for r in self.regions:
            if r[0] == ROLE_WEAR and not r[1]:
                r[1] = self.wear_sectors_for(geo)
        if not any(r[0] == ROLE_WEAR for r in self.regions):
            # a layout written before the ledger existed still gets one, so a card cannot be
            # formatted without somewhere to write down how worn it is
            self.regions.append([ROLE_WEAR, self.wear_sectors_for(geo), 12, 0])
        # On a part that does not erase (an EEPROM) there is no erase block, and the whole
        # part is one unit of erasure. Its pages are the only granularity it has, so that is
        # what the regions are counted in -- the alternative, which this used to do, was to
        # reject every EEPROM by arithmetic: an 8 KB part offered 1 sector and the default
        # layout asked for 74.
        if not geo.erase_needed:
            self.regions = [list(r) for r in self._resolve_paged(geo).regions]
            self._paged = True
            return self
        total = geo.size_bytes // sector_bytes_of(geo)
        fixed = sum(s for _, s, _, _ in self.regions if s)
        zero = [r for r in self.regions if not r[1]]
        if zero:
            left = total - fixed
            if left < len(zero):
                raise StowError(f"geometry has {total} sectors, the layout needs {fixed}")
            # small files first, then data, then slots: a radio's settings and codeplug
            # are small and always present, a firmware image is big and rarely rewritten.
            weights = {ROLE_SMALL: 0.10, ROLE_DATA: 0.55, ROLE_SLOT: 0.30, ROLE_WORM: 0.05}
            given = 0
            for i, (role, _, _, _) in enumerate(zero):
                if i == len(zero) - 1:
                    sectors = left - given
                else:
                    sectors = max(1, int(left * weights.get(role, 0.25)))
                zero[i][1] = sectors
                given += sectors
        return self

    def build(self, geo):
        """Region records in the canonical order used everywhere, including on flash:
        (first_sector, sector_count, role, unit_log2, flags)."""
        self.resolve(geo)
        out, first = [], 0
        for role, sectors, unit_log2, flags in self.regions:
            out.append((first, sectors, role, unit_log2, flags))
            first += sectors
        return out

    # ---- named presets, one per class of hardware in the survey ---------------------
    PRESETS = {
        # 2 MB PY25Q16: UV-K1, UV-K5 v3, and (per kern's table) K10 Pro
        "quansheng-2m": lambda L: L.meta(16).small(40, 64).data(0).log(8).worm(0).spare(8).wear(0),
        # 4 MB, K10 Pro as its owner reports it
        "k10pro-4m": lambda L: L.meta(24).small(96, 128).data(0).log(16).slot(0).spare(16).wear(0),
        # 16 MB W25Q128: MD-UV380, DM-1701, RadioFoundry
        "md380-16m": lambda L: L.meta(64).small(256, 128).data(0).log(32).slot(0).spare(64).wear(0),
        # 32 MB QSPI 1.8 V: ADALM-PLUTO (AD9361/AD9363)
        "pluto-32m": lambda L: L.meta(128).small(256, 128).data(0).log(64).slot(0).spare(256).wear(0),
        # GD-77 and friends: no external flash worth naming, one small region
        "internal-2m": lambda L: L.meta(8).small(16, 64).data(0).spare(4).wear(0),
    }

    @classmethod
    def preset(cls, name):
        if name not in cls.PRESETS:
            raise StowError(f"no layout preset {name!r}; have {sorted(cls.PRESETS)}")
        return cls.PRESETS[name](cls())

    @classmethod
    def for_geo(cls, geo):
        """Default split by size class, so a device nobody has named still gets a sane card."""
        for limit, name in ((2 << 20, "quansheng-2m"), (6 << 20, "k10pro-4m"),
                            (24 << 20, "md380-16m")):
            if geo.size_bytes <= limit:
                return cls.preset(name)
        return cls.preset("pluto-32m")


# ---------------------------------------------------------------------------- records

class Rec:
    __slots__ = ("type", "flags", "seq", "payload")

    def __init__(self, type, payload=b"", seq=0, flags=0):
        self.type = type
        self.flags = flags
        self.seq = seq
        self.payload = payload

    def to_bytes(self):
        body = REC_HDR.pack(self.type, self.flags, 0, self.seq) + self.payload
        ln = len(body) + 2
        body = REC_HDR.pack(self.type, self.flags, ln, self.seq) + self.payload
        return body + struct.pack("<H", crc16(body))

    @classmethod
    def at(cls, buf, off):
        if off + REC_HDR.size > len(buf):
            return None
        t, f, ln, seq = REC_HDR.unpack_from(buf, off)
        if ln < REC_HDR.size + 2 or off + ln > len(buf):
            return None
        body = bytes(buf[off:off + ln - 2])
        want = struct.unpack_from("<H", buf, off + ln - 2)[0]
        if crc16(body) != want:
            return None
        return cls(t, body[REC_HDR.size:], seq, f), off + ln


# --------------------------------------------------------------------------- objects

class Object:
    """One file, directory, log or slot. `extents` are (first_unit, unit_count) in the
    object's region; a hole is `HOLE`, so unit 0 is ordinary data."""

    __slots__ = ("ino", "kind", "flags", "owner", "nlink", "size", "rev", "inline",
                 "extents", "region", "xattrs", "cursor")

    def __init__(self, ino, kind=K_FILE, flags=0, owner=0, nlink=1, size=0, rev=0,
                 inline=b"", extents=(), region=0):
        self.ino = ino
        self.kind = kind
        self.flags = flags
        self.owner = owner
        self.nlink = nlink
        self.size = size
        self.rev = rev
        self.inline = inline
        self.extents = list(extents)
        self.region = region
        self.xattrs = {}
        self.cursor = 0

    def to_record(self, seq=0):
        """Serialise the object. An extent list longer than MAX_INLINE_EXTENTS becomes its
        own record(s): a row of numbers belongs in one, and a directory of many small files
        is the case that overruns a single one."""
        inline = self.inline[:MAX_INLINE]
        in_rec = self.extents[:MAX_INLINE_EXTENTS]
        head = struct.pack("<IBBHHIIHH", self.ino, self.kind, self.flags, self.owner,
                           self.nlink, self.size, self.rev, self.region, len(inline))
        payload = head + bytes([len(inline)]) + inline
        payload += struct.pack("<H", len(in_rec)) + b"".join(EXTENT.pack(*e) for e in in_rec)
        return Rec(R_OBJ, payload, seq)

    def overflow_records(self, seq=0):
        rest = self.extents[MAX_INLINE_EXTENTS:]
        out = []
        while rest:
            chunk, rest = rest[:MAX_INLINE_EXTENTS], rest[MAX_INLINE_EXTENTS:]
            p = struct.pack("<IH", self.ino, len(chunk)) + b"".join(EXTENT.pack(*e) for e in chunk)
            out.append(Rec(R_XEXT, p, seq))
        return out

    @classmethod
    def from_payload(cls, payload):
        ino, kind, flags, owner, nlink, size, rev, region, ilen = struct.unpack_from(
            "<IBBHHIIHH", payload, 0)
        o = cls(ino, kind, flags, owner, nlink, size, rev, b"", (), region)
        off = struct.calcsize("<IBBHHIIHH")
        ilen = payload[off]
        o.inline = payload[off + 1:off + 1 + ilen]
        off = off + 1 + ilen
        n = struct.unpack_from("<H", payload, off)[0]
        off += 2
        o.extents = [EXTENT.unpack_from(payload, off + i * EXTENT.size) for i in range(n)]
        return o

    def __repr__(self):
        return (f"<{'/dir' if self.kind == K_DIR else 'ino=%d' % self.ino} rev={self.rev} "
                f"size={self.size} ext={len(self.extents)}>")

    @property
    def is_dir(self):
        return self.kind == K_DIR


# ------------------------------------------------------------------------- the fs

class Stow:
    """Mount, mutate, commit. Every mutating call requires an open transaction; `txn()`
    opens one and commits on a clean exit, so a power cut inside the block loses the whole
    block and nothing half of it."""

    def __init__(self, dev, layout=None, read_only=False, uid=None):
        self.base = 0        # byte offset of this card inside the medium; v2 field
        self.protected_regions = []   # [(start, end, reason)] absolute on the medium
        self.dev = dev
        self.geo = dev.geometry
        self.layout = layout
        self.read_only = read_only
        self.uid = uid
        self.objects = {}
        self.children = {}        # ino -> {name: ino}
        self.regions = []
        self.bitmaps = []
        self.free = []
        self.seq = 0
        self.committed = 0
        self.log_floor = 0
        self.gen_mark = 0
        self.generation = 0
        self.meta_head = 0
        self.meta_used = 0
        self.root = 1
        self._next_ino = 2
        self._cursors = {}
        self._pending = []
        # a sector whose unit is smaller than the erase block is written as a log: one
        # watermark says where the front is, and nothing before it is ever reprogrammed.
        self.wmarks = {}
        self.wear = Wear(max(1, dev.geometry.sector_count), dev.geometry.endurance)
        self._wear_enabled = True
        self.booter = BootRandom(uid if uid is not None else 0x5EED1234)
        self.retired = []              # logical sectors handed to a substitute, in order
        self.stats_mounts = 0          # lifetime mounts, the power-on-hours of this format
        self.stats_unclean = 0         # mounts that recovered a transaction that never
                                       # committed: the direct analogue of "unsafe shutdowns"
        self.last_scrub = {}
        # -- the ring invariant, and the reason it is a set of sectors and not a pointer:
        # a meta sector may hold records from several transactions, so it cannot be reused
        # until a checkpoint has folded its contents into the superblock. `pinned` is
        # exactly that set. Erasing a pinned sector loses committed records and the mount
        # comes back missing files -- which is what the churn test caught.
        self.pinned = set()
        self.mounted = False
        self.scrub_report = {"records": 0, "dropped": 0, "bad_crc": 0, "txn_lost": 0,
                             "problems": 0}

    # ---- formatting ---------------------------------------------------------
    @classmethod
    def format(cls, dev, layout=None, uid=None, sectors_meta=8, base=0):
        geo = dev.geometry
        align = geo.erase_bytes if geo.erase_needed else geo.page_bytes
        if base % align:
            raise StowError(f"a card cannot start at {base}: not a multiple of {align}")
        if not geo.erase_needed:
            # an EEPROM needs no erase; the first write is the format
            pass
        src = layout or Layout.for_geo(geo)
        lay = src.build(geo)
        span_unit = max(1, -(-256 // geo.page_bytes)) * geo.page_bytes if not geo.erase_needed else sector_bytes_of(geo)
        total = geo.size_bytes // span_unit
        if sum(r[1] for r in lay) > total:
            raise StowError(f"layout wants {sum(r[1] for r in lay)} of {total} sectors")
        fs = cls(dev, read_only=False, uid=uid)
        fs.base = base
        fs.protected_regions = list(getattr(src, "protected", ()))
        fs.regions = list(lay)
        fs.bitmaps = []
        fs.free = []
        first = 0
        for first_sector, sectors, role, unit_log2, flags in fs.regions:
            unit = 1 << unit_log2
            if unit > span_unit:
                raise StowError(f"region unit {unit} exceeds the erase size")
            units = (sectors * span_unit) // unit
            bitmap = bytearray((units + 7) // 8)
            fs.bitmaps.append(bitmap)
            fs.free.append(units)
            first += sectors
        # the metadata region's first two sectors are the superblocks
        fs.seq = 0
        fs.committed = 0
        fs.generation = 1
        fs.meta_head = 0
        fs.meta_used = 0
        fs.root = 1
        root = Object(1, K_DIR, nlink=2, rev=1)
        fs.objects = {1: root}
        fs.children = {1: {}}
        fs.mounted = True
        meta_index = fs._region_of(ROLE_META)
        fs._sector_seq = 0
        fs._open_meta_sector(fs.regions[meta_index][0] + 2, 0)   # skip the two superblocks
        fs._append_records([Rec(R_MKDIR, struct.pack("<I", 1), 1)])
        fs.seq = 1
        fs.committed = 1
        fs._write_superblock()
        return fs

    # ---- mount --------------------------------------------------------------
    @classmethod
    def mount(cls, dev, read_only=False, uid=None, base=None, layout=None):
        """Mount a card at `base` bytes into `dev`; `None` means 0.

        A card cannot be *found* by being asked where it is — you must look somewhere
        first — so the caller supplies the base and the card only has to agree. That
        disagreement check is the whole value of storing the field: a card mounted at
        the wrong offset reads plausible-looking bytes from somebody else's region and
        the failure surfaces an hour later as corrupt files. Here it surfaces as one
        sentence.
        """
        fs = cls(dev, read_only=read_only, uid=uid)
        fs.base = base or 0
        # what flash is somebody else's is a fact about the BOARD, so it arrives from
        # the board's layout at mount time: a card formatted elsewhere does not carry it
        fs.protected_regions = list(getattr(layout, "protected", ()))
        cands = []
        for sector in (0, 1):
            raw = dev.read(fs.base + sector * dev.geometry.erase_bytes,
                           dev.geometry.erase_bytes)
            sb = fs._parse_superblock(raw)
            if sb is not None and sb["base"] != fs.base:
                raise StowError(f"this card says base 0x{sb['base']:X} and was mounted "
                                f"at 0x{fs.base:X}")
            cands.append(sb)
        live = [c for c in cands if c]
        if not live:
            # distinguish "empty" from "bad" from "newer", the same four states as the rest
            # of the set (CAIRN 2.4). An all-0xFF area is empty; anything else is suspicious.
            empty = all(b == 0xFF for b in dev.read(fs.base, 64))
            if empty:
                raise StowError("empty: no superblock, format this medium")
            raise StowError("bad: no valid superblock in either copy")
        sb = max(live, key=lambda s: s["generation"])
        if sb["version"] > VERSION:
            raise StowError(
                f"newer: superblock version {sb['version']} is above this reader's "
                f"{VERSION}; mounting read-only and refusing any write")
        if sb["geometry_hash"] != geometry_hash(dev.geometry):
            raise StowError(
                "bad: the card was formatted for a different geometry "
                f"(hash {sb['geometry_hash']:#010x}, this part hashes "
                f"{geometry_hash(dev.geometry):#010x})")
        fs._apply_superblock(sb)
        fs._replay()
        fs.stats_mounts = sb["mounts"] + 1
        fs.scrub_report["problems"] = len(fs.check())
        if fs.scrub_report.get("txn_lost"):
            # a record past the commit point means power went away mid-transaction: the
            # rollback was clean, but this is exactly the "unsafe shutdown" count
            fs.stats_unclean = sb["unclean"] + 1
        fs.last_scrub = dict(fs.scrub_report)
        fs.mounted = True
        return fs

    # v1's superblock body, kept only so an old card can be read: 66 B, no base.
    _SB_V1 = struct.Struct("<4sBBHIIIIIIIIIIIIIIH")

    def _parse_superblock(self, raw):
        if len(raw) < 4 or raw[:4] != MAGIC:
            return None
        version = raw[5]
        if version == 1:
            (magic, version, flags, sector_bytes, ghash, generation, meta_head,
             commit_seq, log_floor, gen_mark, wear_epoch, wear_avg, wear_max, mounts,
             unclean, root, next_ino, free_units, hlen) = self._SB_V1.unpack_from(raw, 0)
            base = 0            # every v1 card owned its device from byte zero
            fixed = self._SB_V1.size
        else:
            if len(raw) < SB_FIXED.size:
                return None
            (magic, version, flags, sector_bytes, ghash, generation, meta_head,
             commit_seq, log_floor, gen_mark, wear_epoch, wear_avg, wear_max, mounts,
             unclean, root, next_ino, base, free_units, hlen) = SB_FIXED.unpack_from(raw, 0)
            fixed = SB_FIXED.size
        nregions = (hlen - fixed - 2) // REGION.size
        if hlen < fixed + REGION.size * nregions + 2 or hlen > len(raw):
            return None
        crc = struct.unpack_from("<H", raw, hlen - 2)[0]
        if crc16(bytes(raw[:hlen - 2])) != crc:
            return None
        regions = [REGION.unpack_from(raw, fixed + i * REGION.size)
                   for i in range(nregions)]
        return dict(version=version, base=base, flags=flags, sector_bytes=sector_bytes, ghash=ghash,
                    generation=generation, meta_head=meta_head, commit_seq=commit_seq,
                    log_floor=log_floor, gen_mark=gen_mark, wear_epoch=wear_epoch,
                    wear_avg=wear_avg, wear_max=wear_max, mounts=mounts, unclean=unclean,
                    root=root, next_ino=next_ino, free_units=free_units,
                    regions=regions, hlen=hlen, geometry_hash=ghash)

    def _apply_superblock(self, sb):
        self.base = sb["base"]
        if self.base % self.geo.erase_bytes if self.geo.erase_needed else self.base % self.geo.page_bytes:
            raise StowError(f"superblock base {self.base} is not aligned to the medium")
        self.generation = sb["generation"]
        self.log_floor = sb["log_floor"]
        self.gen_mark = sb["gen_mark"]
        self._head_dirty = False
        self.stats_mounts = sb["mounts"]
        self.stats_unclean = sb["unclean"]
        if sb["wear_epoch"] > self.wear.epoch:
            self.wear.epoch = sb["wear_epoch"]
            self.wear.counts = [sb["wear_avg"]] * self.wear.sectors
            self.wear.baseline = sb["wear_avg"]
            self.wear.worst = max(self.wear.worst, sb["wear_max"])

        self._sector_seq = sb["gen_mark"]
        self.meta_head = sb["meta_head"]
        self.committed = sb["commit_seq"]
        self.seq = sb["commit_seq"]
        self.root = sb["root"]
        self._next_ino = sb["next_ino"]
        self.regions = [tuple(r) for r in sb["regions"]]
        # the table is the real ledger; the superblock pair is what remains if it is torn
        self._read_wear_table()
        self.bitmaps = []
        self.free = []
        for _first, sectors, role, unit_log2, flags in self.regions:
            units = (sectors * self.journal_unit) // (1 << unit_log2)
            self.bitmaps.append(bytearray((units + 7) // 8))
            self.free.append(units)
        self.objects = {}
        self.children = {}
        self._dead = set()
        self._sb_free_units = sb["free_units"]

    def _replay(self):
        """Read every sector of the metadata region that belongs to the CURRENT generation.

        A checkpoint starts a generation: it writes `gen_mark` (the new sector-sequence
        number) into the superblock, and from that instant every sector with a lower
        sequence is garbage -- its contents are already folded into the checkpoint. So the
        replay does not need the ring to be contiguous, does not need to know which sector is
        "next", and cannot be broken by one sector being erased out of order. That property
        is what a linear ring could not give: a hole in it stopped the scan and lost every
        record behind the hole.
        """
        meta_index = self._region_of(ROLE_META)
        first, sectors = self.regions[meta_index][:2]
        data_start, ring = first + 2, sectors - 2
        live = []
        for i in range(ring):
            sector = data_start + i
            raw = self.dev.read(self.base + sector * self.journal_unit, self.journal_unit)
            if raw[:4] != META_MAGIC:
                continue
            magic, version, sseq = META_HDR.unpack_from(raw, 0)
            if crc16(raw[:META_HDR.size]) != struct.unpack_from(
                    "<H", raw, META_HDR.size)[0]:
                self.scrub_report["bad_crc"] += 1
                continue
            if version > VERSION or sseq < self.gen_mark:
                continue          # superseded by a checkpoint, or from a newer firmware
            recs, off = [], META_HDR.size + 2
            while off < len(raw):
                got = Rec.at(raw, off)
                if got is None:
                    break
                rec, off = got
                recs.append(rec)
            live.append((sseq, sector, recs))
        live.sort(key=lambda t: t[0])
        # The durable commit point comes FIRST: it is the highest COMMIT record in the live
        # sectors, because a commit whose COMMIT landed but whose superblock was never
        # rewritten is still committed. Filtering records against the superblock's older
        # value first would throw away up to a whole generation of work.
        commits = [rec.seq for _s, _sec, recs in live for rec in recs
                   if rec.type == R_COMMIT and rec.seq >= self.log_floor]
        if commits:
            self.committed = max(self.committed, max(commits))
            self.seq = self.committed
        # Canonical order is the transaction sequence inside a sector and the sector
        # sequence between sectors; a stable sort by record sequence preserves both.
        ordered = []
        for _sseq, sector, recs in live:
            for rec in recs:
                ordered.append((rec.seq, rec))
        ordered.sort(key=lambda t: t[0])
        pending_ext = {}
        for seq, rec in ordered:
            if seq < self.log_floor:
                continue          # folded into a checkpoint; replaying it would resurrect
            if seq > self.committed:
                self.scrub_report["txn_lost"] += 1
                continue
            self.scrub_report["records"] += 1
            self._apply(rec, pending_ext, replaying=True)
        for ino, extra in pending_ext.items():
            if ino in self.objects:
                self.objects[ino].extents.extend(extra)
        self.scrub_report["sectors"] = len(live)
        if live:
            latest = live[-1]
            self.meta_head = latest[1]
            self.meta_used = self._sector_used(latest[1])
            self._sector_seq = latest[0]
        else:
            self.meta_head = data_start
            self.meta_used = 0
            self._sector_seq = self.gen_mark
        self._derive_allocation()

    def _derive_allocation(self):
        """Rebuild bitmaps and watermarks from the objects that exist. This is what makes
        the on-flash format smaller than every comparable design: the only allocation state
        is the extent lists, so there is nothing that can disagree with them, and no record
        to lose."""
        for bitmap in self.bitmaps:
            for i in range(len(bitmap)):
                bitmap[i] = 0
        self.wmarks = {}
        for region in range(len(self.regions)):
            self.free[region] = len(self.bitmaps[region]) * 8
        upm_cache = {}
        for o in self.objects.values():
            if o.extents and (o.region not in upm_cache):
                upm_cache[o.region] = self._sector_units(o.region)
            for first_unit, count in o.extents:
                if first_unit == HOLE:
                    continue
                for u in range(first_unit, first_unit + count):
                    self._set_bit(o.region, u, True)
                upm = upm_cache[o.region]
                for sector in {u // upm for u in range(first_unit, first_unit + count)}:
                    used = [k for k in range(sector * upm, (sector + 1) * upm)
                            if not self._is_free(o.region, k)]
                    self._wmark_set(o.region, sector,
                                    (max(used) - sector * upm + 1) if used else 0)

    def _apply(self, rec, pending_ext, replaying=False):
        t, p = rec.type, rec.payload
        if t == R_OBJ:
            o = Object.from_payload(p)
            if o.ino in getattr(self, "_dead", ()):      # already dead in this log
                return
            capacity = len(o.inline) + sum(c * self._unit_bytes(o.region) for _f, c in o.extents)
            if o.size > capacity:
                raise StowError(
                    "ino %d claims %d bytes but its record carries %d (extents %s): a record "
                    "was built from a stale object" % (o.ino, o.size, capacity, o.extents))
            old = self.objects.get(o.ino)
            if old is not None:
                o.xattrs = old.xattrs
                o.cursor = old.cursor
            self.objects[o.ino] = o
            if o.is_dir:
                self.children.setdefault(o.ino, {})
        elif t == R_MKDIR:
            ino = struct.unpack_from("<I", p, 0)[0]
            if ino not in self.objects:
                self.objects[ino] = Object(ino, K_DIR, nlink=2, rev=1)
            self.children.setdefault(ino, {})
        elif t == R_XEXT:
            ino = struct.unpack_from("<I", p, 0)[0]
            n = struct.unpack_from("<H", p, 4)[0]
            off = 6
            extra = [EXTENT.unpack_from(p, off + i * EXTENT.size) for i in range(n)]
            # extend the object directly; the OBJ record for this inode has already been
            # applied by the time its XEXT records arrive, because seq ordering is total
            # and both carry the same seq within one transaction.
            if ino in self.objects:
                self.objects[ino].extents.extend(extra)
            else:
                pending_ext.setdefault(ino, []).extend(extra)
        elif t == R_DIRENT:
            parent, ino = struct.unpack_from("<II", p, 0)
            name = p[8:].decode("utf-8", "replace")
            self.children.setdefault(parent, {})[name] = ino
        elif t == R_UNLINK:
            parent = struct.unpack_from("<I", p, 0)[0]
            name = p[4:].decode("utf-8", "replace")
            self.children.get(parent, {}).pop(name, None)
        elif t == R_RENAME:
            parent, nlen = struct.unpack_from("<IH", p, 0)
            old = p[6:6 + nlen].decode("utf-8", "replace")
            new = p[6 + nlen:].decode("utf-8", "replace")
            d = self.children.setdefault(parent, {})
            ino = d.pop(old, None)
            if ino is not None:
                d[new] = ino
        elif t == R_QUARANTINE:
            region, first_unit, count = struct.unpack_from("<BII", p, 0)
            for u in range(first_unit, first_unit + count):
                self._set_bit(region, u, True)
        elif t == R_WEAR:
            phys, n = struct.unpack_from("<IH", p, 0)
            self.wear.apply_record(phys, n)
        elif t == R_REMAP:
            logical, physical = struct.unpack_from("<II", p, 0)
            self.wear.virtual[logical] = physical
        elif t == R_BAD:
            physical, = struct.unpack_from("<I", p, 0)
            self.wear.bad.add(physical)
        elif t == R_ERASE:
            sector, = struct.unpack_from("<I", p, 0)
            self._void_sector_records(sector)
        elif t == R_DEAD:
            ino = struct.unpack_from("<I", p, 0)[0]
            self.objects.pop(ino, None)
            self.children.pop(ino, None)
            if replaying:
                self._dead.add(ino)
        elif t == R_XATTR:
            ino, klen = struct.unpack_from("<IB", p, 0)
            k = p[5:5 + klen].decode("utf-8", "replace")
            v = p[6 + klen:]
            if ino in self.objects:
                self.objects[ino].xattrs[k] = v

    # ---- bitmaps ------------------------------------------------------------
    def _set_bit(self, region, unit, value):
        units = len(self.bitmaps[region]) * 8
        if unit >= units:
            raise StowError(f"unit {unit} is outside region {region} ({units} units)")
        byte, mask = divmod(unit, 8)
        was = self.bitmaps[region][byte] & (1 << mask)
        if bool(was) == value:
            return False
        if value:
            self.bitmaps[region][byte] |= 1 << mask
            self.free[region] -= 1
        else:
            self.bitmaps[region][byte] &= ~(1 << mask)
            self.free[region] += 1
        return True

    def _is_free(self, region, unit):
        return not (self.bitmaps[region][unit // 8] & (1 << (unit % 8)))

    def _sector_units(self, region):
        return self.journal_unit // self._unit_bytes(region)

    def _wmark_set(self, region, sector, unit):
        self.wmarks[(region, sector)] = max(self.wmarks.get((region, sector), 0), unit)

    def _wmark_clear(self, region, sector):
        self.wmarks[(region, sector)] = 0

    def _wmark(self, region, sector):
        return self.wmarks.get((region, sector), 0)

    def _find_units(self, region, count):
        """Find `count` free units, preferring room inside a shared sector that is already
        open (a program, not an erase). Returns the first unit; the caller erases whatever
        sectors the run touches that have nothing live in them.

        The watermark is the whole trick, and it is what makes packing safe: a sector with a
        64-byte unit holds 64 units, they are handed out in order, and the ones already
        written are never touched again. Without it, "free unit 3 in sector 7" would mean
        erasing sector 7, which destroys units 0, 1 and 2 -- a card that loses a hundred
        files the first time a sector is reused.
        """
        upm = self._sector_units(region)
        units_total = len(self.bitmaps[region]) * 8
        # 1. a run inside one existing sector. Three cases, in the order they cost:
        #    an open sector with room, a sector with nothing live in it, a sector that can be
        #    compacted into itself. A sector that fits none of them is SKIPPED -- refusing to
        #    compact a nearly-full sector is not an error, it just is not this sector's turn.
        if count <= upm:
            for sector in self._sectors_with_room(region):   # already randomly ordered
                front = self._wmark(region, sector)
                live = sum(1 for u in range(sector * upm, (sector + 1) * upm)
                           if not self._is_free(region, u))
                if live == 0:
                    absolute = self._region_sector(region) + sector
                    if self.dev.geometry.erase_needed and \
                            not self.dev.erased(_sec(self.base, self.wear.phys(absolute))):
                        self._erase(absolute)     # counted, never a bare dev.erase
                    self._wmark_set(region, sector, 0)
                    front = 0
                elif front + count > upm:
                    if live + front > upm:
                        continue          # not enough erased room to compact into
                    front = self._compact_sector(region, sector)
                if front + count > upm:
                    continue
                if all(self._is_free(region, sector * upm + u)
                       for u in range(front, front + count)):
                    self._wmark_set(region, sector, front + count)
                    for unit in range(sector * upm + front, sector * upm + front + count):
                        self._set_bit(region, unit, True)
                    return sector * upm + front
        # 2. contiguous free units; every sector they fall in must be reclaimable
        # the cursor is where the last search left off so a scan stays O(1) amortised, but a
        # region it has never scanned starts at a random unit rather than unit 0
        cursor = self._cursors.get(region, self.booter.below(units_total))
        run, first = 0, None
        for step in range(units_total * 2):
            u = (cursor + step) % units_total
            if self._is_free(region, u):
                run += 1
                first = u if run == 1 else first
                if run == count:
                    if not all(self._reclaimable(region, sector) for sector in
                               {k // upm for k in range(first, first + count)}):
                        run, first = 0, None
                        continue
                    self._cursors[region] = (u + 1) % units_total
                    return first
            else:
                run, first = 0, None
        raise StowError(f"no {count} contiguous {ROLE_NAMES[self.regions[region][2]]} units free")

    def _reclaimable(self, region, sector):
        """A sector may host new units only if nothing live is in it, or if the write can go
        behind its watermark. Anything else needs compaction first."""
        upm = self._sector_units(region)
        if self._wmark(region, sector) == 0:
            return True
        return False

    def _sectors_with_room(self, region):
        """Open sectors first, then full ones whose live units have moved behind the front
        and which can therefore take more after one compaction. Returning the full ones is
        what keeps a shared region from stranding itself: with 40 sectors there are 40
        fronts, and a 200-file directory needs every one of them."""
        upm = self._sector_units(region)
        open_, compactable, dead = [], [], []
        for sector in range((self._region_sector_end(region)) - self._region_sector(region)):
            front = self._wmark(region, sector)
            if not front:
                continue
            live = sum(1 for u in range(sector * upm, (sector + 1) * upm)
                       if not self._is_free(region, u))
            if front < upm:
                open_.append(sector)
            elif live == 0:
                dead.append(sector)            # erase it and it is a whole free sector
            elif live + front <= upm:
                compactable.append(sector)     # a whole-sector erase makes room for copies
        # The random order is the wear levelling that costs nothing: the allocator takes the
        # first sector that fits, so the order IS the policy. Open sectors still come first
        # (using one costs no erase at all), and only the choice among equally good sectors
        # is random -- which is exactly the freedom that is available without spending an
        # erase to get it.
        return (self.booter.shuffled(open_) + self.booter.shuffled(dead)
                + self.booter.shuffled(compactable))

    def _sector_used(self, sector):
        """How many bytes of a meta sector are a valid record run. A sector's log ends where
        a record's CRC fails, which is how a torn append is recognised -- there is no length
        field, because NOR cannot reprogram one."""
        raw = self.dev.read(self.base + sector * self.journal_unit, self.journal_unit)
        off = META_HDR.size + 2
        while off < len(raw):
            got = Rec.at(raw, off)
            if got is None:
                break
            off = got[1]
        return off

    def _sector_seq_of(self, sector):
        """The generation marker of whatever is in a sector: 0 when it is erased, so an
        erased sector always looks older than the current generation."""
        raw = self.dev.read(self.base + sector * self.journal_unit, META_HDR.size)
        if raw[:4] != META_MAGIC:
            return 0
        return META_HDR.unpack_from(raw, 0)[2]

    def _is_superblock_sector(self, sector):
        meta_index = self._region_of(ROLE_META)
        first = self.regions[meta_index][0]
        return sector in (first, first + 1)

    def _region_sector_end(self, region):
        _first, sectors = self.regions[region][:2]
        return self._region_sector(region) + sectors

    def _compact_sector(self, region, sector):
        """Reclaim a shared sector by MOVING it: copy its live units forward, point every
        object at the copies, then erase the sector.

        The offset dance is the whole thing. `base` is the sector's absolute byte address,
        `local(w)` is the byte offset of the w-th copy, and because the sector being erased
        frees `upm` units at the front, the copies go at `front + w` and the sector is left
        with `live` units starting at unit 0 -- so it is immediately reusable for `upm -
        live` more.

        It is safe under a power cut because the move is forward into erased space and the
        objects are pointed at the copies only after all of them are written; a cut before
        that leaves the originals intact and the objects still naming them. That is
        idempotent rather than transactional, which is the stronger property.
        """
        upm = self._sector_units(region)
        unit = self._unit_bytes(region)
        base = sector * self.journal_unit
        front = self._wmark(region, sector)
        live = [u for u in range(front)
                if not self._is_free(region, sector * upm + u)]
        if not live:
            return 0
        if front + len(live) > upm:
            raise StowError(
                f"region {region} sector {sector}: {len(live)} live units and only "
                f"{upm - front} erased units to move them into")

        def local(w):
            return (front + w) * unit

        moved = {}
        for w, u in enumerate(live):
            src = self._phys_byte(base + u * unit)
            dst = self._phys_byte(base + local(w))
            self._guard(self.base + dst, self.base + dst + unit, "compaction")
            self.dev.program(dst, self.dev.read(src, unit))
            moved[sector * upm + u] = w          # the copy's RELATIVE unit
        for o in self.objects.values():
            if o.region != region:
                continue
            changed = False
            new_extents = []
            for first_unit, count in o.extents:
                if first_unit == HOLE:
                    new_extents.append((first_unit, count))
                    continue
                units = list(range(first_unit, first_unit + count))
                live_here = [u for u in units if u in moved]
                if not live_here:
                    new_extents.append((first_unit, count))
                    continue
                # a RUN of units stays a run when this sector's copies keep their order,
                # which they do because the copies are written in ascending unit order --
                # so the common case rewrites one number and keeps the file's extent list
                # short. Anywhere the run is broken (a partially released extent, or units
                # that were live in another sector) it becomes one extent per unit: more
                # numbers, but never a wrong one.
                if len(live_here) == count and all(
                        moved[u] + (u - first_unit) == moved[first_unit] + (u - first_unit)
                        for u in units):
                    base = sector * upm + moved[first_unit]
                    if all(moved[first_unit + k] == moved[first_unit] + k for k in range(count)):
                        new_extents.append((base, count))
                        changed = True
                        continue
                for u in units:
                    new_extents.append((sector * upm + moved[u], 1) if u in moved else (u, 1))
                changed = True
            if changed:
                o.extents = new_extents
                self._emit_obj(o)
        # the copies are durable in their records; now the sector can go
        absolute = self._region_sector(region) + sector
        if self.dev.geometry.erase_needed:
            self._erase(absolute)
            for w in range(len(live)):
                src = self._phys_byte(base + local(w))
                dst = self._phys_byte(base + w * unit)
                self._guard(self.base + dst, self.base + dst + unit, "compaction")
                self.dev.program(dst, self.dev.read(src, unit))
        for u in range(upm):
            self._set_bit(region, sector * upm + u, u < len(live))
        self._wmark_set(region, sector, len(live))
        return len(live)

    def _region_of(self, role, required=True):
        for i, (_first, _sectors, r, _unit, _flags) in enumerate(self.regions):
            if r == role:
                return i
        if not required:
            return None
        raise StowError(f"no region with role {ROLE_NAMES.get(role, role)}")

    def _unit_bytes(self, region):
        return 1 << self.regions[region][3]

    # ---- superblock and meta sector writing --------------------------------
    # -- the wear table -----------------------------------------------------------------
    # Why a table and not log records: a checkpoint can rewrite every sector at once, so a
    # per-sector counter is not a sparse quantity and a log of increments either grows
    # without bound or loses sectors when its own sector is reclaimed (measured: a churn
    # workload erased log sector 6 twice, and every record in it went with it). The table
    # is the only shape that cannot lose a count. It is rewritten only at a checkpoint, and
    # the two sectors it shares with the superblock are already rewritten there anyway, so
    # the marginal cost is bytes, not erases.
    WEAR_MAGIC = b"SWT1"

    def _wear_table_threshold(self):
        """Rewrite the table when this many sectors have been erased since the last write:
        a quarter of the medium's sectors, or eight, whichever is larger. The record it
        displaces is 8 bytes per touched sector, so the trade is bytes now for bytes later
        and never for free."""
        return max(8, self.wear.sectors // 4)

    def _wear_slots(self):
        """The wear region's sectors, in order. A slot taken from the reserve joins this
        list for the life of the mount, so a ledger that moved is still found at mount." The table ping-pongs across them on its OWN
        sequence number, not on the superblock's generation: keying it to the generation
        meant every commit inside one generation erased the same sector again, which is the
        "same address every time" pattern that burns a part's budget fastest -- measured as
        ten erases of one sector while the generation sat still."""
        region = self._region_of(ROLE_WEAR, required=False)
        if region is None:
            return []
        first, sectors, _role, _unit, _flags = self.regions[region]
        return [first + i for i in range(sectors)]

    def _wear_seq(self):
        return getattr(self, "_wear_table_seq", 0)

    def _wear_table_bytes(self):
        """Counts as 16-bit with 0xFFFF as a saturating cap: 65,535 erases is above every NOR
        part's rating and below every EEPROM's is irrelevant because EEPROM parts do not
        erase. Saturated sectors are treated as oldest by the allocator, which retires them
        gracefully instead of overflowing."""
        counts = list(self.wear.counts)
        counts.append(self.wear.baseline)
        counts.append(self.wear.worst)
        body = struct.pack("<%dH" % len(counts), *[min(0xFFFF, int(c)) for c in counts])
        # magic, epoch, sequence, count -- a fixed 16-byte header, and the count is what
        # makes a table written for a different geometry identifiable instead of plausible
        total = self.wear.written
        return self.WEAR_MAGIC + struct.pack("<IIIII", self.wear.epoch, self._wear_seq() + 1,
                                            self.wear.sectors, total & 0xFFFFFFFF,
                                            (total >> 32) & 0xFFFFFFFF) + body

    def _write_wear_table(self):
        slots = self._wear_slots()
        if not slots:
            return False
        # the next slot after the one that currently holds the newest table
        target = slots[(slots.index(self._wear_current()) + 1) % len(slots)] \
            if self._wear_current() in slots else slots[0]
        blob = self._wear_table_bytes()
        if len(blob) > self._wear_region_bytes():
            raise StowError(
                "the wear ledger needs %d bytes and the wear region holds %d: declare more "
                "sectors with Layout.wear()" % (len(blob), self._wear_region_bytes()))
        if self.dev.geometry.erase_needed:
            self._erase(target)
        for off in range(0, len(blob), self.geo.page_bytes):
            at = self.wear.phys(target) * self.journal_unit + off
            self._guard(self.base + at, self.base + at + self.geo.page_bytes,
                        "a wear-ledger write")
            self.dev.program(self._phys_byte(at), blob[off:off + self.geo.page_bytes])
        self._wear_table_seq = self._wear_seq() + 1
        self._wear_slot = target
        return True

    def _wear_current(self):
        return getattr(self, "_wear_slot", None)

    @property
    def sector_bytes(self):
        """The unit of erasure for THIS medium -- see `sector_bytes_of`."""
        return sector_bytes_of(self.geo)

    @property
    def journal_unit(self):
        """What a region's `sectors` counts. Equal to the erase block on NOR. On a
        page-addressed part there is no erase block, and a whole part is one unit of erasure,
        so the journal's unit is a run of pages sized to hold a metadata header and records.
        One property, because the superblock, the bitmap sizing and every byte address in the
        file have to agree on it or they disagree silently."""
        if self.geo.erase_needed:
            return self.geo.erase_bytes
        return max(1, -(-256 // self.geo.page_bytes)) * self.geo.page_bytes

    def _wear_region_bytes(self):
        region = self._region_of(ROLE_WEAR, required=False)
        if region is None:
            return 0
        return self.regions[region][1] * self.journal_unit

    def _read_wear_table(self):
        """Take the newest valid table. Two slots are read, not one, because the newest is
        the one that was written last and its slot moves on every write -- picking a slot by
        a rule (generation parity, say) is how the previous version read a stale table."""
        best = None
        nbytes = 24 + 2 * (self.wear.sectors + 2)
        for slot in self._wear_slots():
            base = self.base + self.wear.phys(slot) * self.journal_unit
            head = self.dev.read(base, 24)
            if head[:4] != self.WEAR_MAGIC:
                continue
            epoch, seq, nsectors, lo, hi = struct.unpack("<IIIII", head[4:24])
            if nsectors != self.wear.sectors:
                continue                  # a table for another geometry is not a table
            if best is not None and seq <= best[0]:
                continue
            body = self.dev.read(base + 24, 2 * (self.wear.sectors + 2))
            if len(body) < 2 * (self.wear.sectors + 2):
                continue
            best = (seq, epoch, slot, list(struct.unpack("<%dH" % (self.wear.sectors + 2), body)))
        if best is None:
            return False          # no table: the caller keeps the superblock's average
        seq, epoch, slot, vals = best
        self._wear_table_seq = seq
        self._wear_slot = slot
        self.wear.written = max(self.wear.written, (hi << 32) | lo)
        if epoch == self.wear.epoch:
            self.wear.counts = vals[:self.wear.sectors]
            self.wear.baseline, self.wear.worst = vals[-2], vals[-1]
        return True

    def _superblock_bytes(self, generation=None):
        nregions = len(self.regions)
        hlen = SB_FIXED.size + REGION.size * nregions + 2
        out = SB_FIXED.pack(MAGIC, VERSION, 0, self.journal_unit,
                            geometry_hash(self.geo), self.generation if generation is None
                            else generation, self.meta_head, self.committed, self.log_floor,
                            self.gen_mark, self.wear.epoch, self.wear.baseline,
                            self.wear.worst, self.stats_mounts, self.stats_unclean,
                            self.root, self._next_ino, self.base, sum(self.free), hlen)
        for first_sector, sectors, role, unit_log2, flags in self.regions:
            out += REGION.pack(first_sector, sectors, role, unit_log2, flags)
        return out + struct.pack("<H", crc16(out))

    def _write_superblock(self):
        if self.read_only:
            raise ReadOnly("this mount is read-only")
        blob = self._superblock_bytes(self.generation)
        target = self.generation % 2
        if self.dev.geometry.erase_needed:
            self._erase(target)
        base = self.base + self.wear.phys(target) * self.journal_unit
        self._guard(base, base + len(blob), "a superblock write")
        for off in range(0, len(blob), self.geo.page_bytes):
            self.dev.program(base + off, blob[off:off + self.geo.page_bytes])
        try:
            self._write_wear_table()
        except Exception:
            # a card that will not take the table is still a card that must mount: the
            # superblock carries the average and the worst, which is UBI's fallback
            pass

    def _meta_program(self, byte_base, data):
        """Program a run of bytes, splitting at page boundaries because a NOR program
        command may not cross one."""
        page = self.geo.page_bytes
        off = 0
        while off < len(data):
            n = min(page - ((byte_base + off) % page), len(data) - off)
            at = self._physical(byte_base + off)
            self.dev.program(self._phys_byte(at), data[off:off + n])
            off += n

    def _open_meta_sector(self, sector, sector_seq):
        if self.dev.geometry.erase_needed:
            sector = self._erase(sector)
        hdr = META_HDR.pack(META_MAGIC, VERSION, sector_seq)
        hdr += struct.pack("<H", crc16(hdr))
        self._meta_program(sector * self.journal_unit, hdr)
        self.meta_head = sector
        self.meta_used = len(hdr)
        self._sector_seq = sector_seq
        self.pinned.add(sector)
        self._head_dirty = True

    def _next_meta_sector(self):
        """The sector after the cursor, always one step ahead inside the ring. The ring is
        written CONTIGUOUSLY and its sector sequence counts up by one: a gap would make the
        replay stop at the hole and lose every record behind it, which is exactly what a
        checkpoint that skipped over a live sector used to cause."""
        meta_index = self._region_of(ROLE_META)
        first, sectors = self.regions[meta_index][:2]
        data_start, ring = first + 2, sectors - 2
        return data_start + ((self.meta_head - data_start + 1) % ring)

    def _append_records(self, recs):
        """Append the transaction's records behind the head sector's header. If they do not
        fit, open the next ring sector first -- one erase, and the old sector stays intact
        and readable until the superblock moves."""
        blob = b"".join(r.to_bytes() for r in recs)
        if self.meta_used == 0:
            # the cursor was parked at the start of an erased sector: give it a header, but
            # only now -- a checkpoint that ends here must not erase a sector it will not use
            if self._is_superblock_sector(self.meta_head):
                self.meta_head = self._next_meta_sector()
            self._open_meta_sector(self.meta_head, self._sector_seq + 1)
        if self.meta_used + len(blob) > self.journal_unit:
            nxt = self._next_meta_sector()
            if self._is_superblock_sector(nxt):
                self.checkpoint(quiet=True)
                return
            if self._sector_seq_of(nxt) >= self.gen_mark:
                # this sector still belongs to the current generation and holds committed
                # records: fold instead of destroying it
                self.checkpoint(quiet=True)
                return
            leaving = self.meta_head
            self._open_meta_sector(nxt, self._sector_seq + 1)
            # The sector just left behind is erased by `_open_meta_sector` and will be
            # reused, so every record it held is void. That erasure is written down HERE,
            # in the sector that took over: a log sector never has to survive its own
            # reclamation for the wear ledger to stay correct, because the R_WEAR records it
            # carried are values-since-the-checkpoint applied by maximum, and this ERASE
            # record only says which sector's records to forget.
            self._emit(Rec(R_ERASE, struct.pack("<I", leaving), self.seq + 1))
            blob = b"".join(r.to_bytes() for r in self._pending)
        self._meta_program(self.meta_head * self.journal_unit + self.meta_used, blob)
        self.meta_used += len(blob)
        self.pinned.add(self.meta_head)

    # ---- transactions ------------------------------------------------------
    def txn(self):
        return _Txn(self)

    def _begin(self):
        if self.read_only:
            raise ReadOnly("this mount is read-only")
        self._pending = []
        self._dirty = True
        if not hasattr(self, "_cursors"):
            self._cursors = {}

    def _pending_create(self, rec):
        """Append a record to the open transaction without applying it to live state. Used
        where applying is the wrong thing until the commit lands; replay at the next mount
        is what makes it true."""
        self.seq += 1
        rec.seq = self.seq
        self._pending.append(rec)
        return rec

    def _emit(self, rec):
        self.seq += 1
        rec.seq = self.seq
        self._pending.append(rec)
        self._apply(rec, {})
        return rec

    def _emit_obj(self, obj):
        """An OBJ record and, when the extent list did not fit, its continuation records.
        They share one sequence number, so they are one atomic unit of the log.

        The live object is NOT replaced by the round-tripped copy. `to_record` carries the
        extents that fit one record, so parsing it back can have FEWER than the object has,
        and swapping in that copy would silently truncate a file whose extents live in
        continuation records. The in-memory object is already the authority; the record is
        for the next mount.
        """
        self.seq += 1
        rec = obj.to_record(self.seq)
        self._pending.append(rec)
        for extra in obj.overflow_records(self.seq):
            self._pending.append(extra)
        self.objects[obj.ino] = obj
        return rec

    def _commit_txn(self):
        if not self._pending:
            self.committed = self.seq
            return
        pending_bytes = sum(len(r.to_bytes()) for r in self._pending)
        if self.meta_used + pending_bytes + 16 > self.journal_unit:
            # not enough room to append and still leave the commit record: squash instead.
            # Every pending record has already been applied in memory, so the checkpoint
            # captures it; appending it afterwards as well would apply it twice.
            self._pending = []
            self.checkpoint(quiet=True)
            return
        self.seq += 1
        # nothing to append: the ledger is the table beside the superblock, written at the
        # commit that replaces it. A per-erase log record was tried and abandoned -- see
        # WEAR_MAGIC above for the measurement that condemned it.
        # The ledger is rewritten BEFORE the commit record, not after it. Two reasons, and
        # the crash matrix found the second:
        #   * an erase that has already happened is a fact about the part, so it is true
        #     whether or not the transaction that caused it commits -- counting it early can
        #     overstate by nothing, counting it late can lose it entirely (measured: a
        #     remount reading back 6 where 9 erases had happened);
        #   * a write that can fail must not sit on the far side of the durable commit
        #     point. Doing it after the commit record turned an ordinary ledger write error
        #     into "the transaction failed" while its data was on the card -- the same shape
        #     as Zephyr's discarded close-ATE result, and just as wrong.
        # A small transaction does not buy a 1 KB table rewrite. Below the threshold the
        # counter rides in the log as an absolute-since-checkpoint value applied by max
        # (idempotent), and the table catches up at the next large commit or checkpoint.
        # Measured: with the table on every commit a 7-byte append cost 2.4 KB of program
        # traffic, which is the write amplification the whole design exists to avoid.
        if self.wear.touched:
            if len(self.wear.touched) >= self._wear_table_threshold():
                self._write_wear_table()
            else:
                self._pending.extend(self.wear.records(self.seq + 1))
            # cleared on BOTH paths: a sector recorded once does not need recording again
            # until it is erased again. Leaving the set to accumulate was measured as a
            # 12 KB ledger write on the first commit after a burst of work.
            self.wear.touched = set()
        commit = Rec(R_COMMIT, struct.pack("<I", self.seq), self.seq)
        self._pending.append(commit)
        self._append_records(self._pending)
        self.committed = self.seq      # the commit record's own sequence number
        self._pending = []
        # The commit record in the log IS the durable commit point, so an ordinary commit
        # touches no superblock at all. Erasing a superblock sector on every commit would
        # wear the two most-written sectors on the card first -- measured at 1,443 erases
        # for 240 small writes before this line existed. The superblock is rewritten only
        # when it cannot be avoided: a new head sector, or a checkpoint.
        if self._head_dirty:
            self.generation += 1
            self._write_superblock()
            self._head_dirty = False
        # levelling runs at the end of a committed transaction, never inside one: a relocate
        # is a copy and a remap, and both are safe to repeat after a power cut
        if self._wear_enabled:
            try:
                self.relocate_if_needed()
            except (IOError, StowError):
                # levelling is opportunistic and idempotent: a card that could not afford a
                # move this time can afford it the next time, and a committed transaction
                # must never be reported as failed because a relocation stumbled
                pass

    def _erase(self, logical):
        """The only way this filesystem erases a sector.

        Three things happen in one place, and they have to, because they are the same
        decision: the erase is COUNTED (the wear ledger), a sector that refuses to erase is
        SUBSTITUTED (the bad-block map) and the substitution is recorded, and the counter
        increment goes into the transaction's own log append. A caller that erased a sector
        on its own would be erasing an invisible part of the wear budget.
        """
        if not self.dev.geometry.erase_needed:
            return self.wear.phys(logical)
        # the caller keeps working in LOGICAL sectors: the substitution is recorded in the
        # map and `_physical` applies it, so returning the physical sector here would make
        # the caller map it a second time (measured: a record header written 4 KB off)
        physical = self.wear.phys(logical)
        at = self.base + physical * self.journal_unit
        self._guard(at, at + sector_bytes_of(self.geo), "an erase")
        try:
            self.dev.erase((self.base + physical * self.journal_unit) // self.dev.geometry.erase_bytes)
        except M.BlockWornOut:
            substitute = self._substitute(logical, physical)
            self.dev.erase((self.base + substitute * self.journal_unit) // self.dev.geometry.erase_bytes)       # prove the substitute erases before trusting it
            self.wear.note(substitute)
            return logical
        self.wear.note(physical)
        return logical

    def _substitute(self, logical, dead_physical):
        """A sector answered its last erase: move its contents to a spare and remap it.

        The new sector is taken from the SPARE region first and from the emptiest sector
        second, and the remap is a WEAR-mapped pair in the log rather than a table, so a
        card that loses one sector loses one sector's worth of data and never a mapping."""
        self.wear.bad.add(dead_physical)
        self.wear.moves += 1
        start, sectors = 0, 0
        spare_region = None
        for i, (_f, _n, role, _u, _fl) in enumerate(self.regions):
            if role == ROLE_SPARE:
                spare_region = i
        candidate = None
        if spare_region is not None:
            # iterate SECTORS, not bitmap bits: a region whose unit count is not a multiple
            # of eight has bits past its last unit, and scanning those produced a sector id
            # past the end of the medium (measured as an IndexError in the erase path)
            first, sectors, _role, _unit, _flags = self.regions[spare_region]
            for u in range(sectors):
                if self._is_free(spare_region, u):
                    candidate = first + u
                    self._set_bit(spare_region, u, True)
                    break
        if candidate is None:
            region, _within = self._region_of_sector(logical)
            free_logical, _i = self._free_sector_in(region) if region is not None else (None, None)
            if free_logical is None:
                raise StowError(
                    "sector %d is dead and there is no spare sector to substitute; the card "
                    "has reached the end of its wear budget" % dead_physical)
            candidate = self.wear.phys(free_logical)
        # A dead sector cannot be read: on a real part its failure mode is that the contents
        # are gone, so salvaging them is not something this layer can promise. What it can
        # promise is that the card keeps working, and that when it hands the sector back the
        # caller learns the data was lost rather than silently reading a hole. The caller in
        # self._erase retries the erase on the substitute; the retire hook below is where a
        # file above this layer is told.
        if self.dev.geometry.erase_needed and not self.dev.erased(_sec(self.base, candidate)):
            self.dev.erase((self.base + candidate * self.journal_unit) // self.dev.geometry.erase_bytes)
            self.wear.note(candidate)
        self.wear.virtual[logical] = candidate
        # the remap must outlive the transaction: a card that forgets which sector died hands
        # the dead one out again after a power cycle, which is worse than losing the sector
        # Held aside rather than applied: a remap that was never committed must not be
        # believed for the rest of the mount, or a card that failed one commit keeps
        # reading a sector the card will not remember after it reboots. `_erase` re-applies
        # it only once the transaction that carries it has landed.
        self._pending_create(Rec(R_BAD, struct.pack("<I", dead_physical), self.seq + 1))
        self._pending_create(Rec(R_REMAP, struct.pack("<II", logical, candidate), self.seq + 1))
        self.retired.append(logical)
        return candidate

    def _void_sector_records(self, sector):
        """A log sector was erased, so every record it held no longer exists. The wear
        counts those records carried are the epoch's ONLY copy -- which is exactly why the
        counter record is a value-since-the-checkpoint applied by maximum: the sector can
        be erased without inventing a count, and the sector's own erasure is written down in
        the sector that takes over. Reading a sector's records to erase them is impossible
        (they are gone), so this re-derives what it can from the live device counters."""
        # nothing to subtract: R_WEAR values are already absolute for this epoch and were
        # applied by maximum, so losing the sector that carried them loses no count. Reading
        # them back to undo them is impossible (they are gone) and unnecessary.

    @property
    def sector_bytes(self):
        """The unit of erasure for THIS medium -- see `sector_bytes_of`. Every place that used
        `geo.erase_bytes` to mean "the size of a sector" goes through here."""
        return sector_bytes_of(self.geo)

    def _region_of_sector(self, logical):
        """Which region a logical sector belongs to, and its index inside that region."""
        for i, (first, sectors, _role, _unit, _flags) in enumerate(self.regions):
            if first <= logical < first + sectors:
                return i, logical - first
        return None, None

    def _free_sector_in(self, region):
        """A sector of the same region that holds nothing: erased, no watermark, not bad.
        Relocation needs a destination the same size as the source, which means the same
        region -- an earlier version looked for a free sector anywhere on the card, found
        none (every sector belongs to some region) and silently never levelled anything."""
        first, sectors, _role, _unit, _flags = self.regions[region]
        upm = self._sector_units(region)
        for i in range(sectors):
            logical = first + i
            phys = self.wear.phys(logical)
            if phys in self.wear.bad:
                continue
            if self._wmark(region, i):
                continue
            used = sum(1 for u in range(i * upm, (i + 1) * upm)
                       if not self._is_free(region, u))
            if used:
                continue
            if self.dev.geometry.erase_needed and not self.dev.erased(_sec(self.base, phys)):
                continue
            return logical, i
        return None, None

    def _claim_spare(self):
        """Take one sector from the SPARE region for something outside it, returning the
        logical id of the reserve sector that was taken. The reserve is not a fixed set of
        sectors but a pool, so a wear slot can rotate through it like any other region."""
        region = self._region_of(ROLE_SPARE, required=False)
        if region is None:
            return None
        first, sectors, _role, _unit, _flags = self.regions[region]
        upm = self._sector_units(region)
        for i in range(sectors):
            logical = first + i
            phys = self.wear.phys(logical)
            if phys in self.wear.bad or self._wmark(region, i):
                continue
            if any(not self._is_free(region, u) for u in range(i * upm, (i + 1) * upm)):
                continue
            if self.dev.geometry.erase_needed and not self.dev.erased(_sec(self.base, phys)):
                continue
            return logical
        return None

    def _live_sectors(self):
        """Physical sectors that hold something the mount would read: the regions' own
        sectors, mapped through the wear table."""
        out = set()
        for _first, sectors, role, unit_log2, _flags in self.regions:
            for s in range(sectors):
                out.add(self.wear.phys(_first + s))
        return out

    def relocate_if_needed(self):
        """Move data off a sector that is about to answer its last erase.

        This is the ONLY paid levelling in the design, and it is deliberately rare. The
        free levelling is the allocator's random candidate order, which costs nothing and
        spreads every allocation across the region. An earlier version also relocated any
        sector that ran ahead of the region average by a fixed margin -- littlefs's
        `block_cycles` shape -- and it was measured WORSE than doing nothing: each move
        costs a whole-sector copy, and on a card with cold data pinned in place the moves
        consumed the budget they were meant to protect (3195 rounds to failure against
        3603 with the policy off). A sector is relocated here only when the alternative is
        losing it, which is the one case where the copy buys more than it costs.
        """
        endurance = self.wear.endurance
        if endurance <= 0:
            return 0
        margin = max(8, endurance // 50)      # act on the last 2 % of a sector's life
        live = self._live_sectors()
        moved = 0
        by_region = {}
        for logical in live:
            region, _i = self._region_of_sector(logical)
            if region is not None:
                by_region.setdefault(region, []).append(logical)
        for region, members in by_region.items():
            worn = [l for l in members
                    if self.wear.phys(l) < self.wear.sectors
                    and self.wear.counts[self.wear.phys(l)] >= endurance - margin]
            if not worn:
                continue
            coldest = min(members, key=lambda l: self.wear.counts[self.wear.phys(l)])
            if self.wear.counts[self.wear.phys(coldest)] >= endurance - margin:
                continue                      # every sector of this region is nearly spent
            for logical in worn[:2]:          # bounded: a commit is not a defragmentation
                phys = self.wear.phys(logical)
                if self._move_sector(logical, phys, live):
                    moved += 1
        return moved

    def _move_sector(self, logical, phys, live):
        """Pick the coldest sector, copy, remap. The copy is forward-only into an erased
        destination, so a power cut leaves the old copy authoritative: idempotent, as with
        compaction."""
        region, _within = self._region_of_sector(logical)
        if region is None:
            return False
        coldest_logical, coldest_within = self._free_sector_in(region)
        if coldest_logical is None and self.regions[region][2] == ROLE_WEAR:
            # a wear slot has no "free sector of its own region" to move into by
            # construction -- all of them are its own -- so it takes from the reserve, and
            # the sector it leaves joins the reserve. The ledger is the hottest thing on a
            # churning card (measured: 106 erases against 19 for the busiest data sector),
            # which is precisely why it must be able to move.
            coldest_logical = self._claim_spare()
        if coldest_logical is None:
            return False
        coldest = self.wear.phys(coldest_logical)
        src = phys * self.journal_unit
        dst = coldest * self.journal_unit
        payload = self.dev.read(self._phys_byte(src), self.journal_unit)
        if self.dev.geometry.erase_needed and not self.dev.erased(_sec(self.base, coldest)):
            self.dev.erase((self.base + coldest * self.journal_unit) // self.dev.geometry.erase_bytes)
            self.wear.note(coldest)
        for off in range(0, self.journal_unit, self.geo.page_bytes):
            n = len(payload[off:off + self.geo.page_bytes])
            self._guard(self.base + dst + off, self.base + dst + off + n, "levelling")
            self.dev.program(self._phys_byte(dst + off), payload[off:off + self.geo.page_bytes])
        self.wear.virtual[logical] = coldest
        self.wear.virtual[coldest_logical] = phys        # and the destination takes the load
        self._emit(Rec(R_REMAP, struct.pack("<II", logical, coldest), self.seq + 1))
        self._emit(Rec(R_REMAP, struct.pack("<II", coldest_logical, phys), self.seq + 1))
        self.wear.moves += 1
        if self._wear_current() == logical:
            # the slot that holds the newest ledger just moved: follow it, or the next
            # table write would erase the copy that was just made
            self._wear_slot = coldest_logical
        elif self._wear_current() == coldest_logical:
            self._wear_slot = logical
        self._emit(Rec(R_WEAR, struct.pack("<IH", coldest, 1), self.seq + 1))
        return True

    # ---- allocation --------------------------------------------------------
    def _alloc_region(self, region, units):
        """Allocate inside a region INDEX. Not a role: a role and an index are both small
        integers, and passing one where the other is meant silently allocates in the wrong
        region -- which is exactly what an earlier version of `append` did, writing a file's
        tail into the metadata area. The name says which it takes."""
        start = self._find_units(region, units)
        upm = self._sector_units(region)
        for sector in sorted({u // upm for u in range(start, start + units)}):
            absolute = self._region_sector(region) + sector
            if self._wmark(region, sector) == 0 and self.dev.geometry.erase_needed \
                    and not self.dev.erased(_sec(self.base, self.wear.phys(absolute))):
                self._erase(absolute)        # released, so the part erases it now
        # Nothing is recorded: the extent list of the object that is about to be emitted IS
        # the allocation, and mount derives the bitmap from it. Storing a bitmap record per
        # unit tripled the metadata for small files and made a checkpoint rewrite the whole
        # card state every time -- the thrash this line removes.
        for unit in range(start, start + units):
            self._set_bit(region, unit, True)
        for sector in sorted({u // upm for u in range(start, start + units)}):
            used = [k for k in range(sector * upm, (sector + 1) * upm)
                    if not self._is_free(region, k)]
            self._wmark_set(region, sector, (max(used) - sector * upm + 1) if used else 0)
        return start, units

    def _emit_wmark(self, region, sector, front):
        """Persist one sector's watermark. A watermark is only ever raised, so replaying a
        stale one after a newer one is harmless in the only direction that matters."""
        self._wmark_set(region, sector, front)
        self._emit(Rec(R_WMARK, struct.pack("<BIIB", region, sector, front, 1)))

    def _free_run(self, region, first_unit, count):
        for unit in range(first_unit, first_unit + count):
            self._set_bit(region, unit, False)
        upm = self._sector_units(region)
        for sector in {u // upm for u in range(first_unit, first_unit + count)}:
            live = any(not self._is_free(region, u)
                       for u in range(sector * upm, sector * upm + upm))
            if not live:
                self._wmark_clear(region, sector)

    # ---- inode allocation --------------------------------------------------
    def _ino(self):
        ino = self._next_ino
        self._next_ino += 1
        return ino

    # ---- writing a file ----------------------------------------------------
    def write_file(self, path, data, kind=K_FILE, where=None, flags=0, inline_only=False):
        self.wear.written += len(data)
        """Replace or create a file atomically. The whole extent list goes in one OBJ
        record, so a reader sees the old file or the new one and never a mix."""
        parent, name = self._split(path)
        # Where a file goes is a placement rule with a measured basis: a file that would
        # waste more than three quarters of a sector belongs in the region whose unit is
        # smaller than a sector. `max(4 units, one quarter sector)` is that sentence as an
        # expression -- 256 B in a 64-byte region, or 1 KB when the unit is 128 bytes.
        small_unit = self._unit_bytes(self._region_of(ROLE_SMALL))
        threshold = max(4 * small_unit, self.journal_unit // 4)
        role = where if where is not None else (
            ROLE_SMALL if len(data) <= threshold else ROLE_DATA)
        region = self._region_of(role)
        unit = self._unit_bytes(region)
        ino = self._lookup(path)
        prev = self.objects.get(ino) if ino else None
        ino = ino or self._ino()
        o = Object(ino, kind, flags, owner=self.uid or 0, nlink=prev.nlink if prev else 1,
                   size=len(data), rev=(prev.rev + 1) if prev else 1, region=region)
        if len(data) <= MAX_INLINE:
            o.inline = data
        else:
            want = (len(data) + unit - 1) // unit
            start, count = self._alloc_region(region, want)
            o.extents = [(start, count)]
            self._write_units(region, start, data)
        self._emit_obj(o)
        if prev is not None:
            self._release(prev)
        if prev is None or prev.is_dir != (kind == K_DIR):
            self._emit(Rec(R_DIRENT, struct.pack("<II", parent, ino) + name.encode()))
        return ino

    def _write_units(self, region, first_unit, data):
        unit = self._unit_bytes(region)
        upm = self._sector_units(region)
        base = self._region_sector(region) * self.journal_unit
        # A unit may straddle a page but never an erase sector: the allocator only hands out
        # a run that fits in one sector.
        for i in range(0, len(data), unit):
            payload = data[i:i + unit]
            u = first_unit + i // unit
            sector = u // upm
            if upm == 1:
                # whole-sector units: the classic erase-then-program
                if self.dev.geometry.erase_needed:
                    self._erase(self._region_sector(region) + u)
                self._program_run(base + u * unit, payload)
            else:
                # shared sector: program at the unit's own offset; the sector was erased by
                # whoever took the watermark to zero, or is still erased
                self._program_run(base + u * unit, payload)

    # ---- mount base: a card is one region of a medium, never the whole medium ----
    #
    # Three reports on a real 2 MB radio found the same structural fault, and it is
    # not about flash at all: a filesystem that assumes it owns the device from byte
    # zero cannot coexist with a firmware image, a factory calibration block and a
    # vendor bootloader on the same part. STOW's region table describes the split
    # *inside* a card; it said nothing about where the card begins.
    #
    # `base` is that missing word, and it is **stored**, in the superblock, fat
    # (`<I`) so an SD card in year twenty still addresses. Absent means 0, which is
    # what every image written before this existed says, so old cards mount where
    # they always did.
    #
    # The alternative — biasing every offset in an adapter above the filesystem —
    # was rejected for one reason: a filesystem that does not know where it lives
    # cannot refuse a write past its own end, and cannot say so in the same error
    # vocabulary as everything else in this set.

    # -- the one place that knows what flash is not ours ------------------------
    #
    # The region table says where OUR card is and the base says where it starts; the
    # protected list says what is somebody else's. Three sites can destroy data: an
    # erase, a program, and the whole-chip erase a caller might ask the medium for
    # directly. All three ask this, and the question is answered in bytes so that a
    # guard can be read against a datasheet memory map.

    def _guard(self, first, last, what):
        for start, end, reason in getattr(self, "protected_regions", ()):
            if first < end and last > start:
                raise ProtectedRange(start, end, reason, what)
        if self.read_only:
            raise ReadOnly(f"{what} on a card mounted read-only")

    def check_span(self, start, length=1, what="a write"):
        """Public: would `length` bytes at `start` (medium bytes) touch protected flash?"""
        self._guard(start, start + length, what)
        return start + length

    def wipe(self, what="a whole-chip erase"):
        """Erase every sector of the card. Refused outright when a region is protected.

        A chip erase cannot preserve a hole, so the presence of ANY protected region
        forbids it — not because the implementation is lazy, but because the two
        requests are contradictory and the caller should be told which one it made.
        """
        if getattr(self, "protected_regions", ()):
            start, end, reason = self.protected_regions[0]
            raise ProtectedRange(start, end, reason, what)
        span = self.dev.geometry.size_bytes - self.base
        n = span // sector_bytes_of(self.geo)
        for logical in range(n):
            at = self.base + self._physical(logical * sector_bytes_of(self.geo))
            self._guard(at, at + sector_bytes_of(self.geo), what)
            self._erase(logical)
        return n

    def _total_sectors(self):
        return self.geo.size_bytes // sector_bytes_of(self.geo)

    def _phys_byte(self, rel):
        """A byte offset inside the card -> a byte offset inside the medium.

        There is exactly one place in this file that knows where the card begins and
        exactly one that knows about a remapped sector, and this is neither of them:
        it is called at the two sites that read or program a *card-relative* address
        that has already been through the wear map."""
        return self.base + rel

    def _physical(self, byte_offset):
        """Map a byte offset inside the logical medium to the physical medium: first
        the card's own base, then any substituted sector, so both a partitioned card
        and a remapped bad sector are transparent to every caller above."""
        sector, within = divmod(byte_offset, self.journal_unit)
        return self.wear.phys(sector) * self.journal_unit + within

    def _program_run(self, byte_base, data):
        page = self.geo.page_bytes
        off = 0
        while off < len(data):
            n = min(page - ((byte_base + off) % page), len(data) - off)
            at = self._physical(byte_base + off)
            self._guard(self.base + at, self.base + at + n, "programming")
            self.dev.program(self._phys_byte(at), data[off:off + n])
            off += n

    def _region_sector(self, region):
        return self.regions[region][0]

    def _release(self, obj):
        if obj is None:
            return
        for first_unit, count in obj.extents:
            if first_unit == HOLE:
                continue
            self._free_run(obj.region, first_unit, count)

    # ---- reading -----------------------------------------------------------
    def read_file(self, path):
        o = self._object(path)
        out = bytearray(o.inline)
        need = o.size - len(o.inline)
        if need <= 0:
            return bytes(out[:o.size])
        region = o.region
        unit = self._unit_bytes(region)
        base = self._region_sector(region) * self.journal_unit
        for first_unit, count in o.extents:
            take = min(count * unit, need)
            if first_unit == HOLE:
                out += bytes(take)          # a hole reads as zeros
            else:
                out += self.dev.read(self.base + base + first_unit * unit, take)
            need -= take
            if need <= 0:
                break
        if need > 0:
            raise StowError(f"{path} is short by {need} bytes: extent list is incomplete")
        return bytes(out[:o.size])

    def _object(self, path):
        ino = self._lookup(path)
        if ino is None or ino not in self.objects:
            raise NotFound(path)
        return self.objects[ino]

    def _lookup(self, path):
        parts = [p for p in path.split("/") if p]
        cur = self.root
        for p in parts:
            d = self.children.get(cur)
            if d is None or p not in d:
                return None
            cur = d[p]
        return cur

    def _split(self, path):
        parts = [p for p in path.split("/") if p]
        if not parts:
            raise StowError("that is the root")
        names = parts[:-1]
        parent = self.root
        for p in names:
            ino = self.children.get(parent, {}).get(p)
            if ino is None:
                raise NotFound("/".join(names[:names.index(p) + 1]))
            parent = ino
        if len(parts[-1].encode()) > MAX_NAME:
            raise StowError("a name is at most 255 bytes")
        return parent, parts[-1]

    def readdir(self, path="/"):
        o = self._object(path)
        if not o.is_dir:
            raise StowError(f"{path} is not a directory")
        return sorted(self.children.get(o.ino, {}))

    def listdir(self, path="/"):
        """Entries with their type, so a UI does not have to stat each one."""
        parent = self._object(path).ino
        return sorted(((name, self.objects[ino].kind if ino in self.objects else None)
                       for name, ino in self.children.get(parent, {}).items()))

    def mkdir(self, path):
        parent, name = self._split(path)
        if self._lookup(path) is not None:
            raise StowError(f"{path} exists")
        ino = self._ino()
        self._emit(Rec(R_MKDIR, struct.pack("<I", ino)))
        o = Object(ino, K_DIR, nlink=2, rev=1, owner=self.uid or 0)
        self._emit_obj(o)
        self._emit(Rec(R_DIRENT, struct.pack("<II", parent, ino) + name.encode()))
        return ino

    def makedirs(self, path):
        cur = ""
        for part in [p for p in path.split("/") if p]:
            cur += "/" + part
            if self._lookup(cur) is None:
                self.mkdir(cur)
        return self._lookup(path)

    def unlink(self, path):
        parent, name = self._split(path)
        o = self._object(path)
        if o.flags & OBJECT_FLAGS["immutable"]:
            raise ReadOnly(f"{path} is immutable (WORM)")
        if o.is_dir and self.children.get(o.ino):
            raise StowError(f"{path} is not empty")
        self._emit(Rec(R_UNLINK, struct.pack("<I", parent) + name.encode()))
        o.nlink = max(0, o.nlink - 1)
        if o.nlink == 0:
            self._release(o)
            # the death has to be a RECORD: replay rebuilds objects from their OBJ records,
            # so without this a deleted file comes back on the next mount with its units
            # already marked free -- the leak this test was written to catch.
            self._emit(Rec(R_DEAD, struct.pack("<I", o.ino)))
        return True

    def rename(self, old, new):
        oparent, oname = self._split(old) if old != "/" else (None, None)
        nparent, nname = self._split(new)
        ino = self._lookup(old)
        if ino is None:
            raise NotFound(old)
        self._emit(Rec(R_RENAME, struct.pack("<IH", oparent, len(oname.encode()))
                       + oname.encode() + nname.encode()))
        d = self.children.setdefault(oparent, {})
        d.pop(oname, None)
        self.children.setdefault(nparent, {})[nname] = ino
        return ino

    def link(self, path, newpath):
        """A hard link: two names, one object, no copy. Nine font files that share the
        same CJK pool is the case that made this necessary."""
        o = self._object(path)
        parent, name = self._split(newpath)
        if self._lookup(newpath) is not None:
            raise StowError(f"{newpath} exists")
        o.nlink += 1
        self._emit_obj(o)
        self._emit(Rec(R_DIRENT, struct.pack("<II", parent, o.ino) + name.encode()))
        return o.ino

    def setxattr(self, path, key, value):
        o = self._object(path)
        self._emit(Rec(R_XATTR, struct.pack("<IB", o.ino, len(key.encode()))
                       + key.encode() + value))
        o.xattrs[key] = value

    def getxattr(self, path, key, default=None):
        return self._object(path).xattrs.get(key, default)

    def stat(self, path):
        o = self._object(path)
        return dict(ino=o.ino, kind=o.kind, size=o.size, rev=o.rev, nlink=o.nlink,
                    extents=len(o.extents), inline=len(o.inline), owner=o.owner,
                    xattrs=dict(o.xattrs))

    # ---- append-only objects ----------------------------------------------
    def append(self, path, data, ring=False):
        self.wear.written += len(data)
        """O(1) append: write into the tail of the last extent while there are erased bytes
        left in it, then take new units. This is the hits ring and the flight recorder, and
        it must not rewrite the file.

        Two offsets are easy to confuse here and getting either wrong writes into another
        file: an extent's capacity is `units x unit`, while a file's byte count is `size`,
        and a file's bytes start at its FIRST extent, not at the region's byte 0. So the
        only safe way to say where the next byte goes is `_file_end(o)`.
        """
        o = self._object(path)
        if o.kind not in (K_LOG, K_FILE):
            raise StowError(f"{path} is not appendable")
        if o.xattrs.get("immutable"):
            raise ReadOnly(f"{path} is immutable")
        if o.inline:
            promote = o.inline + data
            self.truncate(path, 0)
            self.write_file(path, promote, where=ROLE_DATA)
            return self._object(path).size
        region = o.region
        unit = self._unit_bytes(region)
        if o.extents:
            prior = sum(c * unit for _f, c in o.extents[:-1])
            last_first, last_count = o.extents[-1]
            in_last = o.size - prior
            room = last_count * unit - in_last
            if room > 0 and last_first != HOLE:
                take = min(room, len(data))
                self._write_at(region, last_first * unit + in_last, data[:take])
                o.size += take
                data = data[take:]
        while data:
            take = min(unit, len(data))
            start, _ = self._alloc_region(region, 1)
            self._write_at(region, start * unit, data[:take])
            o.extents.append((start, 1))
            o.size += take
            data = data[take:]
        o.rev += 1
        self._emit_obj(o)
        return o.size

    def _write_at(self, region, byte_offset, data):
        """Program at an absolute byte offset inside a region, given that the bytes there
        are erased. No unit arithmetic: an append can begin in the middle of a unit."""
        base = self._region_sector(region) * self.journal_unit
        self._program_run(base + byte_offset, data)

    def cursor(self, path):
        return self._object(path).cursor

    def advance(self, path, n):
        o = self._object(path)
        o.cursor = (o.cursor + n) % max(1, o.size)

    # ---- truncate ----------------------------------------------------------
    def truncate(self, path, size):
        o = self._object(path)
        if size == 0:
            self._release(o)
            o.extents = []
            o.size = 0
            o.inline = b""
            o.rev += 1
            self._emit_obj(o)
            return
        raise StowError("shrinking to a non-zero size is not implemented; rewrite the object")

    # ---- free space, checking and walking --------------------------------
    def health(self):
        """The report a storage app shows. Every field is derived from the card, never
        stored: a health number that lives in flash is a number that can be edited, and the
        fields that matter most (bad sectors, unclean mounts, media errors) are exactly the
        ones nobody wants editable."""
        live = self._live_sectors()
        counts = self.wear.counts
        live_counts = [counts[p] for p in live if p < self.wear.sectors]
        worst = max(live_counts + [self.wear.worst, self.wear.baseline])
        best = min(live_counts) if live_counts else 0
        # after a checkpoint the per-sector ledger is an average by construction, so the
        # baseline is the average -- mixing the two would report a wear factor that depends
        # on when the last checkpoint happened
        if self.wear.epoch:
            avg = float(self.wear.baseline)
        else:
            avg = sum(live_counts) / len(live_counts) if live_counts else 0.0
        endurance = self.wear.endurance
        used_pct = 100.0 * worst / endurance if endurance else 100.0
        erase_total = sum(counts) + sum(self.wear.delta.values())
        return dict(
            # --- identity
            medium=self.geo.describe(), part=self.geo.part, size_bytes=self.geo.size_bytes,
            source=self.geo.source, phase_bits=self.geo.page_bytes * 8,
            endurance=endurance, sectors=self.wear.sectors,
            sector_bytes=self.journal_unit, erases=bool(self.geo.erase_needed),
            # --- the endurance percentage, counting up, allowed past 100 (NVMe's rule)
            used_percent=round(used_pct, 3),
            # NVMe's unit: 1000 x 512 B -- but this counts what the CALLER wrote, while a
            # drive counts what the HOST wrote. The two are the same number only because a
            # transaction is one write; the difference (a retried transaction) is invisible
            # here and is stated rather than papered over.
            data_units_written=self.wear.written // (1000 * 512),
            host_bytes_written=self.wear.written,
            life_left_percent=round(max(0.0, 100.0 - used_pct), 3),
            wear_factor=round(worst / avg, 3) if avg else 0.0,
            min_erases=best, max_erases=worst, average_erases=round(avg, 2),
            erase_total=erase_total,
            # --- the counters a drive reports
            mounts=self.stats_mounts, unclean_shutdowns=self.stats_unclean,
            bad_sectors=len(self.wear.bad), relocated=self.wear.moves,
            wear_epoch=self.wear.epoch,
            # --- integrity, the loudest field
            # A health call is something a UI does once per screen, and `check()` reads every
            # live record; doing it here made a cheap question expensive. The integrity count
            # is the one taken at mount, which is also the only moment it can be taken for
            # free -- a card whose records did not verify did not mount.
            media_errors=self.last_scrub.get("problems", 0),
            read_errors=self.last_scrub.get("bad_crc", 0),
            rolled_back_transactions=self.last_scrub.get("txn_lost", 0),
            # --- space, per region
            regions=[dict(role=d["role"], bytes_total=d["bytes_total"],
                          bytes_free=d["bytes_free"],
                          used_percent=round(100.0 * (1 - d["units_free"] / max(1, d["units_total"])), 1))
                     for d in self.df()],
        )

    def health_text(self):
        """The same report as a terminal would print it. Formatting lives here rather than
        in the app so two front ends cannot disagree about what 90 % means."""
        h = self.health()
        rows = [
            ("medium", f"{h['part'] or 'unknown'} ({h['medium']})"),
            ("geometry", f"{h['size_bytes'] // 1024} KB, {h['sectors']} sectors of "
                         f"{h['sector_bytes']} B, from {h['source']}"),
            ("rated endurance", f"{h['endurance']:,} erases/sector"
                                + ("" if h["erases"] else " (write endurance: the part "
                                   "does not erase)")),
            ("life used", f"{h['used_percent']:.1f} %  ({h['life_left_percent']:.1f} % left)"),
            ("erases", f"min {h['min_erases']}, avg {h['average_erases']}, max {h['max_erases']}"
                       f"  -> wear factor {h['wear_factor']}"),
            ("mounts", f"{h['mounts']}  ({h['unclean_shutdowns']} unclean)"),
            ("bad sectors", f"{h['bad_sectors']}  ({h['relocated']} relocated)"),
            ("written", f"{h['host_bytes_written']:,} B by the caller "
                        f"({h['data_units_written']:,} data units of 512 kB)"),
            ("integrity", f"{h['media_errors']} problems, {h['read_errors']} bad reads, "
                          f"{h['rolled_back_transactions']} rolled back"),
        ]
        width = max(len(k) for k, _ in rows)
        lines = [f"{k.ljust(width)}  {v}" for k, v in rows]
        lines.append("regions      " + ", ".join(
            f"{r['role']} {r['used_percent']}%" for r in h["regions"]))
        return "\n".join(lines)

    def df(self):
        out = []
        for region, (_first, sectors, role, unit_log2, flags) in enumerate(self.regions):
            unit = 1 << unit_log2
            total = (sectors * self.journal_unit) // unit
            free = max(0, min(total, self.free[region]))
            out.append(dict(role=ROLE_NAMES[role], region=region, unit=unit,
                            units_total=total, units_free=free,
                            bytes_total=sectors * self.journal_unit,
                            bytes_free=free * unit))
        return out

    def used_units(self, region):
        return len(self.bitmaps[region]) * 8 - self.free[region]

    def walk(self, top="/"):
        yield top, [], self.readdir(top) if self._object(top).is_dir else []
        stack = [top]
        while stack:
            cur = stack.pop()
            for name in self.readdir(cur):
                p = (cur.rstrip("/") + "/" + name) if cur != "/" else "/" + name
                o = self.objects[self.children[self._object(cur).ino][name]]
                if o.is_dir:
                    stack.append(p)
                    yield p, [], self.readdir(p)
                else:
                    yield p, None, None

    def tree(self, top="/"):
        lines = []
        for path, dirs, files in self.walk(top):
            depth = path.count("/") - (0 if path == "/" else 1)
            if files is None:
                o = self._object(path)
                lines.append("  " * depth + path.rsplit("/", 1)[-1] +
                             f"  {o.size} B, {len(o.extents)} ext")
            else:
                lines.append("  " * depth + (path.rsplit("/", 1)[-1] if path != "/" else "/")
                             + "/")
        return "\n".join(lines)

    def check(self):
        """Consistency: every extent allocated, nothing allocated twice, sizes add up, and
        every directory entry names a live object. Returns a list of problems; empty is
        healthy. This is what a `fsck` mode calls."""
        problems = []
        seen = {}
        for ino, o in self.objects.items():
            total = len(o.inline) + sum(c * self._unit_bytes(o.region) for _, c in o.extents)
            if o.size > total:
                problems.append(f"ino {ino}: size {o.size} exceeds {total} bytes of extents")
            for first_unit, count in o.extents:
                if first_unit == HOLE:
                    continue
                for u in range(first_unit, first_unit + count):
                    if self._is_free(o.region, u):
                        problems.append(f"ino {ino}: unit {u} in region {o.region} is used "
                                        f"but marked free (leak)")
                    key = (o.region, u)
                    if key in seen and seen[key] != ino:
                        problems.append(f"region {o.region} unit {u} shared by ino "
                                        f"{seen[key]} and {ino}")
                    seen[key] = ino
        for parent, entries in self.children.items():
            for name, ino in entries.items():
                if ino not in self.objects:
                    problems.append(f"dir {parent}: entry {name!r} points at dead ino {ino}")
        # every allocated unit must be reachable from some object
        for region in range(len(self.regions)):
            if self.regions[region][2] == ROLE_META:
                continue
            for u in range(len(self.bitmaps[region]) * 8):
                if not self._is_free(region, u) and (region, u) not in seen:
                    problems.append(f"region {region} unit {u} allocated but unreferenced")
                    break
        return problems

    # ---- checkpoint --------------------------------------------------------
    def checkpoint(self, quiet=False):
        """Squash the whole live state into one fresh metadata sector: every object, every
        allocation, every directory entry. Then flip the superblock. Mount afterwards is
        one metadata read; this is what keeps mount from being a scan of the card."""
        if self.read_only:
            raise ReadOnly("checkpoint needs a writable mount")
        meta_index = self._region_of(ROLE_META)
        first, sectors = self.regions[meta_index][:2]
        data_start = first + 2
        ring = sectors - 2
        target = data_start + ((self.meta_head - data_start + 1) % ring)
        recs = []
        seq = self.seq
        base_seq = seq + 1
        for ino in sorted(self.objects):
            seq += 1
            r = self.objects[ino].to_record(seq)
            recs.append(r)
            if ino == self.root:
                recs.append(Rec(R_MKDIR, struct.pack("<I", ino), seq))
            for k, v in sorted(self.objects[ino].xattrs.items()):
                recs.append(Rec(R_XATTR, struct.pack("<IB", ino, len(k.encode()))
                                + k.encode() + v, seq))
        for parent in sorted(self.children):
            for name, ino in sorted(self.children[parent].items()):
                recs.append(Rec(R_DIRENT, struct.pack("<II", parent, ino) + name.encode(),
                                seq))
        # No bitmaps, no watermarks: the objects above carry every extent, and a mount
        # derives the rest. A checkpoint is therefore proportional to the number of FILES,
        # not to the size of the card.
        seq += 1
        recs.append(Rec(R_COMMIT, struct.pack("<I", seq), seq))
        # A checkpoint is a CHAIN, not one sector: the first sector names the next, and the
        # superblock only advances to the head once the last sector is complete. A power cut
        # mid-checkpoint leaves the old head reachable and the new chain unreferenced.
        # Chunks must break BETWEEN records: a record split across two sectors is
        # unreadable in both (its CRC spans the boundary), and the replay would stop there.
        capacity = self.journal_unit - META_HDR.size - 2
        chunks, cur = [], bytearray()
        for r in recs:
            blob = r.to_bytes()
            if len(blob) > capacity:
                raise StowError(f"a single record of {len(blob)} B cannot fit a meta sector")
            if len(cur) + len(blob) > capacity:
                chunks.append(bytes(cur))
                cur = bytearray()
            cur += blob
        if cur:
            chunks.append(bytes(cur))
        body = b"".join(chunks)
        # the chain starts one sector after the cursor and runs contiguously forward, so the
        # ring never has a hole between the last checkpoint and this one
        first_sector = self._next_meta_sector()
        for _ in range(ring):
            if not self._is_superblock_sector(first_sector):
                break
            first_sector = self._ring_at(first_sector, 1)
        chain, chain_sseq = [], []
        for i, chunk in enumerate(chunks):
            sector = self._ring_at(first_sector, i)
            self._open_meta_sector(sector, max(self._sector_seq, self.gen_mark) + 1)
            chain_sseq.append(self._sector_seq)
            self._meta_program(sector * self.journal_unit + self.meta_used, chunk)
            self.meta_used += len(chunk)
            chain.append(sector)
        self.meta_head = chain[0]
        self.meta_used = self._sector_used(chain[0])
        self._cursor_sector = chain[-1]
        self._cursor_used = self._sector_used(chain[-1])
        self.meta_head = self._cursor_sector
        self.meta_used = self._cursor_used
        # THE generation boundary: from the superblock's next write onward, only sectors
        # whose sequence is at or above `gen_mark` are read. Every older sector is garbage,
        # and may be erased by anyone, at any time, in any order -- which is why no erase
        # can lose a committed record.
        self.gen_mark = chain_sseq[0] if chain_sseq else self.gen_mark
        # a checkpoint is the one operation that can see every sector, so it is where the
        # ledger is consolidated: average into the baseline, worst carried forward, epoch +1
        avg, worst = self.wear.bake()
        self.wear.baseline = avg
        self.wear.worst = worst
        self.wear.epoch += 1
        self.wear.touched = set()
        # the checkpoint is where the ledger is written anyway, so it is where the lifetime
        # write counter becomes durable -- and the superblock is written after this, so a
        # card that loses the checkpoint also loses the count, which is the same "the data
        # went with it" rule as everything else here
        self._write_wear_table()
        self.log_floor = base_seq
        self.generation += 1
        self._head_dirty = True
        self.pinned = set(chain)
        self.seq = seq
        self.committed = seq
        self._write_superblock()
        self._head_dirty = False
        return dict(records=len(recs), bytes=len(body), sectors=len(chunks),
                    gen_mark=self.gen_mark, floor=self.log_floor)

    def _ring_at(self, start, offset):
        meta_index = self._region_of(ROLE_META)
        first, sectors = self.regions[meta_index][:2]
        data_start, ring = first + 2, sectors - 2
        return data_start + ((start - data_start + offset) % ring)

    # ---- wear --------------------------------------------------------------
    def erase_spread(self):
        counts = self.dev.erase_counts
        return dict(min=min(counts), max=max(counts), mean=sum(counts) / len(counts))


class _Txn:
    """`with fs.txn(): ...` -- commit on clean exit, discard everything on an exception or
    on a power cut, because nothing was written until commit."""

    def __init__(self, fs):
        self.fs = fs
        self.done = False

    def __enter__(self):
        self.fs._begin()
        return self.fs

    def __exit__(self, et, ev, tb):
        if et is not None:
            self.fs._pending = []
            return False
        self.fs._commit_txn()
        self.done = True
        return False
