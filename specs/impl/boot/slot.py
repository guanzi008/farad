"""The boot contract as data: a slot table, a 64-byte state record, and the state machine.

`BOOT.md`'s whole claim is that a boot is a state machine over a slot table and that the
part supplies only geometry. This module is that claim with no hardware in it: the machine
takes a `Medium` (anything with erase/program/read over byte ranges) and a `Table`, and
every transition is a function. A power cut is `fail_at(n)`.

The tests that matter are in group 41 and they are the same shape as `stow.py`'s crash
matrix: cut power at every byte of an install and check that the state record describes a
consistent world afterwards. That is the only way to know a bootloader contract is right,
because the failure it exists for is the one nobody can reproduce by hand.
"""

from __future__ import annotations

import struct

MAGIC = b"FBO0"
VERSION = 1
REC_SIZE = 64
REC_HEAD = 32                     # fields 0..32, sealed by crc32 at 32..36
REC_CRC_AT = 32
REC_TAIL = 24                     # fields 36..60, sealed by crc32_tail at 60..64
REC_TAIL_AT = 36
CRC_TAIL_AT = 60

# boot modes, `BOOT.md` §3
NORMAL, RECOVERY, DFU, SELFTEST, ROLLBACK = 0, 1, 2, 3, 4
MODE_NAMES = ("normal", "recovery", "dfu", "selftest", "rollback")

# pending states, §4
S_NONE, S_WRITING, S_VERIFYING, S_READY, S_FAILED = 0, 1, 2, 3, 4
STATE_NAMES = ("none", "writing", "verifying", "ready", "failed")

# the seven errors, §6, shared by number with FILESYSTEM.md's ProtectedRange
E_NONE, E_BAD_TARGET, E_BAD_INTEGRITY, E_LOW_BATTERY, E_NO_SPACE, E_PROTECTED, E_NO_ROLLBACK = range(7)
ERROR_NAMES = ("None", "BadTarget", "BadIntegrity", "LowBattery", "NoSpace",
               "ProtectedRange", "NoRollback")

# flags, §3.2
F_REQUIRES_BACKUP = 1 << 0
F_CALIB_KEEP = 1 << 1
F_SIGNED = 1 << 2
F_DRYRUN = 1 << 3
F_HARD_ROLLBACK = 1 << 4

MAX_STRIKES = 3

# -- kern's first-stage ceiling, which is why `BOOT.md` §1 says 10 KB --------------
#
# Two numbers from kern's own tree, and the smaller of them is the budget a universal
# contract has to fit inside. A spec that named neither would be choosing its own
# constraint, which is how a spec becomes a wish.
KERN_K1_BOOT_END = 0x0800_2700        # first stage ends where the factory page begins
KERN_FLASH_BASE = 0x0800_0000
KERN_K1_FIRST_STAGE = KERN_K1_BOOT_END - KERN_FLASH_BASE          # 9,984 B
KERN_K1_APP_BASE = 0x0800_2800        # `abi/src/platform.rs:157`
KERN_K10_APP_BASE = 0x0800_2000       # `abi/src/platform.rs:182`, read from VTOR
KERN_STAGE_DELTA = KERN_K1_APP_BASE - KERN_K10_APP_BASE           # 2,048 B


def crc32(data, seed=0xFFFFFFFF):
    """CRC-32/ISO-HDLC, table-free and slow, because it runs on a host and in a test."""
    crc = seed
    for b in data:
        crc ^= b
        for _ in range(8):
            crc = (crc >> 1) ^ (0xEDB88320 if crc & 1 else 0)
    return crc ^ 0xFFFFFFFF


# -- the record ----------------------------------------------------------------

class Record:
    """The 64 bytes a boot reads. Every field is named once, here."""

    __slots__ = ("boot_slot", "boot_mode", "strikes", "confirmed_crc", "confirmed_len",
                 "pending_crc", "pending_len", "pending_slot", "pending_state",
                 "last_error", "generation", "install_id", "txn_bytes", "image_target",
                 "rollback_crc", "boot_count", "last_boot_ms", "flags")

    def __init__(self, **kw):
        self.boot_slot = 0
        self.boot_mode = NORMAL
        self.strikes = 0
        self.confirmed_crc = 0
        self.confirmed_len = 0
        self.pending_crc = 0
        self.pending_len = 0
        self.pending_slot = 0
        self.pending_state = S_NONE
        self.last_error = E_NONE
        self.generation = 0
        self.install_id = 0
        self.txn_bytes = 0
        self.image_target = 0
        self.rollback_crc = 0
        self.boot_count = 0
        self.last_boot_ms = 0
        self.flags = 0
        for k, v in kw.items():
            setattr(self, k, v)

    # the head is 32 B and the tail is 28 B, and both are sealed separately so a reader
    # that predates a tail field still verifies the head it understands
    def pack(self):
        head = struct.pack("<4sBBBBIIIIIBBHI", MAGIC, VERSION, self.boot_slot,
                           self.boot_mode, self.strikes, self.confirmed_crc,
                           self.confirmed_len, self.pending_crc, self.pending_len,
                           self.pending_slot, self.pending_state, self.last_error,
                           self.generation, 0)
        assert len(head) == REC_HEAD + 4, len(head)
        head = head[:REC_HEAD]
        tail = struct.pack("<IIIIIHH", self.install_id, self.txn_bytes, self.image_target,
                           self.rollback_crc, self.boot_count,
                           self.last_boot_ms & 0xFFFF, self.flags & 0xFFFF)
        assert len(tail) == REC_TAIL, len(tail)
        out = bytearray(REC_SIZE)
        out[:REC_HEAD] = head
        out[REC_TAIL_AT:REC_TAIL_AT + REC_TAIL] = tail
        out[REC_CRC_AT:REC_CRC_AT + 4] = struct.pack("<I", crc32(bytes(out[:REC_HEAD])))
        out[CRC_TAIL_AT:CRC_TAIL_AT + 4] = struct.pack(
            "<I", crc32(bytes(out[REC_TAIL_AT:CRC_TAIL_AT])))
        assert REC_TAIL_AT + REC_TAIL == CRC_TAIL_AT, (REC_TAIL_AT, REC_TAIL)
        return bytes(out)

    @classmethod
    def unpack(cls, raw):
        if len(raw) < REC_SIZE or raw[:4] != MAGIC:
            return None
        if crc32(raw[:REC_HEAD]) != struct.unpack("<I", raw[REC_CRC_AT:REC_CRC_AT + 4])[0]:
            return None
        if crc32(raw[REC_TAIL_AT:CRC_TAIL_AT]) != \
                struct.unpack("<I", raw[CRC_TAIL_AT:CRC_TAIL_AT + 4])[0]:
            return None
        # unpack the 36-byte struct over a 36-byte slice, then drop the pad field: the
        # record's head is 32 B of fields and the pad word exists only because struct
        # alignment wants it, so it is read and discarded rather than stored.
        (_m, ver, slot, mode, strikes, c_crc, c_len, p_crc, p_len, p_slot, p_state,
         err, gen, _zero) = struct.unpack("<4sBBBBIIIIIBBHI", raw[:REC_HEAD + 4])
        if ver != VERSION:
            return None
        inst, txn, target, rb, boots, last_ms, flags = struct.unpack(
            "<IIIIIHH", raw[REC_TAIL_AT:CRC_TAIL_AT])
        return cls(boot_slot=slot, boot_mode=mode, strikes=strikes, confirmed_crc=c_crc,
                   confirmed_len=c_len, pending_crc=p_crc, pending_len=p_len,
                   pending_slot=p_slot, pending_state=p_state, last_error=err,
                   generation=gen, install_id=inst, txn_bytes=txn, image_target=target,
                   rollback_crc=rb, boot_count=boots, last_boot_ms=last_ms, flags=flags)


# -- the slot table ------------------------------------------------------------

# -- the slot record, as fields rather than as a claim ------------------------
#
# `BOOT.md` §2 says a slot is `(base, size, state, image_crc, image_len, version, flags)`.
# The first `Table.cost()` said "16 per slot", which matched none of those fields -- it was
# a number somebody (me) typed. A layout in this set has to be a list of widths whose sum
# is the cost, so it is a list of widths here and the sum is computed.
#
# **There is no name field.** kern's `MbSlot` is `char name[20] + u32 size` = 24 B per slot
# times 12 slots = 288 B, and 240 of those bytes are free-form text in a structure the
# bootloader reads before there is a filesystem to resolve a name against. A name belongs
# to the file; the boot needs an address, a length, and whether the contents are trusted.
SLOT_FIELDS = (
    ("base", 4), ("size", 4), ("image_crc", 4), ("image_len", 4),
    ("state", 1), ("version_major", 1), ("version_minor", 1), ("flags", 1),
)
SLOT_SIZE = sum(w for _, w in SLOT_FIELDS)          # 20
TABLE_FIXED = 12                                    # magic 4 + version 1 + slot_count 1
                                                    # + boot_slot 1 + reserved-free 5:
                                                    # {4 magic, 1 version, 1 count, 1 sel,
                                                    #  3 checksum, 2 sector_log2}

# slot states, `BOOT.md` §2. Distinct from the *install* states in the record (§4): a slot
# is empty or holds something trusted; an install is a process. Conflating them is how a
# bootloader ends up deciding what to do from a byte that describes two different things.
SLOT_EMPTY, SLOT_VALID, SLOT_GOLDEN, SLOT_DIRTY = 0, 1, 2, 3
SLOT_STATE_NAMES = ("empty", "valid", "golden", "dirty")


class Slot:
    """One row of the slot table. 20 bytes when packed, and packed is the only form."""
    __slots__ = ("base", "size", "image_crc", "image_len", "state",
                 "version_major", "version_minor", "flags")

    def __init__(self, base, size, image_crc=0, image_len=0, state=SLOT_EMPTY,
                 version_major=0, version_minor=0, flags=0):
        self.base = base
        self.size = size
        self.image_crc = image_crc
        self.image_len = image_len
        self.state = state
        self.version_major = version_major
        self.version_minor = version_minor
        self.flags = flags

    def pack(self):
        out = b""
        for name, width in SLOT_FIELDS:
            v = getattr(self, name)
            out += v.to_bytes(width, "little")
        assert len(out) == SLOT_SIZE, (len(out), SLOT_SIZE)
        return out

    @classmethod
    def unpack(cls, raw):
        vals, off = {}, 0
        for name, width in SLOT_FIELDS:
            vals[name] = int.from_bytes(raw[off:off + width], "little")
            off += width
        return cls(**vals)

    def holds(self, addr):
        return self.base <= addr < self.base + self.size


class Table:
    """A medium's boot geometry. Numbers only; no part is named."""

    def __init__(self, slots, slot_size, state_at, scratch_at, first_stage=0, sector=4096):
        self.slots = list(slots)
        self.slot_size = slot_size
        self.state_at = state_at
        self.scratch_at = scratch_at
        self.first_stage = first_stage
        self.sector = sector

    @property
    def ab(self):
        """Two slots is A/B; one is in-place; zero is read-only. Not a code path."""
        return len(self.slots) >= 2

    def slot_of(self, addr):
        for i, base in enumerate(self.slots):
            if base <= addr < base + self.slot_size:
                return i
        return None

    def cost(self):
        """The table's size, from the field widths and not from a number typed here."""
        return dict(fixed=TABLE_FIXED, per_slot=SLOT_SIZE,
                    total=TABLE_FIXED + SLOT_SIZE * len(self.slots),
                    slots=len(self.slots))

    def slot_records(self):
        """The table as bytes, so a test can round-trip it rather than trust it."""
        return b"FBTL" + bytes([VERSION, len(self.slots), 0]) + b"\x00\x00\x00" + \
            bytes([(self.sector.bit_length() - 1)]) + b"\x00" + \
            b"".join(Slot(b, self.slot_size).pack() for b in self.slots)


class Boot:
    """The machine. Reads and writes a medium; owns no policy beyond `BOOT.md`."""

    def __init__(self, medium, table, protected=()):
        self.dev = medium
        self.table = table
        self.protected = list(protected)      # (start, end, reason), BOARD.md §6.2
        self.rec = Record.unpack(self.dev.read(table.state_at, REC_SIZE)) or Record()
        self.stats = dict(erases=0, programs=0, resumes=0)

    # -- persistence -------------------------------------------------------
    def save(self):
        """Write the record. It is 64 B in one sector, rewritten in place, and that is the
        only write in this protocol that is not preceded by an erase of its own data —
        because the sector it lives in is never erased while a boot is possible."""
        self.dev.program(self.table.state_at, self.rec.pack())

    # -- the guard, the same refusal as FILESYSTEM.md §4.2 ------------------
    def _guard(self, at, n, what):
        for start, end, reason in self.protected:
            if at < end and at + n > start:
                raise PermissionError(f"{what} would touch {start:#x}-{end:#x} ({reason})")

    # -- installation ------------------------------------------------------
    def begin(self, image, crc, target, flags=0, install_id=0):
        """Start an install. Refuses before writing a byte when a precondition fails."""
        r = self.rec
        if not self.table.slots:
            r.last_error = E_NO_SPACE
            raise ValueError("this medium has no writable slot")
        slot = 1 if self.table.ab and r.boot_slot == 0 else 0
        if len(image) > self.table.slot_size:
            r.last_error = E_NO_SPACE
            raise ValueError(f"{len(image)} B does not fit a {self.table.slot_size} B slot")
        if target and target != r.image_target and r.image_target:
            r.last_error = E_BAD_TARGET
            raise ValueError("the image is for a different target")
        base = self.table.slots[slot]
        self._guard(base, len(image), "an install")
        # The rollback target is the last image that *confirmed itself*, decided at the
        # moment of install and not at the moment of failure. Nothing set this field before
        # group 40 was written, so `rollback()` could never fire and the three-strike policy
        # was decorative: a boot that failed three times went to Recovery on every part,
        # including the ones that had a perfectly good previous image sitting in slot 0.
        # A rollback is only meaningful if there is something to return to, so this is
        # where that judgement is made.
        r.rollback_crc = r.confirmed_crc
        r.pending_slot = slot
        r.pending_crc = crc
        r.pending_len = len(image)
        r.image_target = target or r.image_target
        r.flags = flags
        r.install_id = install_id or r.install_id
        r.txn_bytes = 0
        r.pending_state = S_WRITING
        self.save()                     # the transition is durable BEFORE the first erase
        return slot

    def write(self, image, fail_at=None):
        """Program a pending image, checkpointing the record at every sector boundary.

        `fail_at` cuts the power after that many bytes, which is how a crash matrix is
        built: the record always describes a world where the slot is `writing` up to a
        sector boundary and `txn_bytes` says how far it really got.
        """
        r = self.rec
        base = self.table.slots[r.pending_slot]
        done = r.txn_bytes
        for off in range(done, len(image), self.table.sector):
            if fail_at is not None and off >= fail_at:
                return off
            chunk = image[off:off + self.table.sector]
            self._guard(base + off, len(chunk), "a write")
            # A cut *inside* the sector is the case the state machine exists for: the sector
            # is erased and partly programmed, and the record still points at the previous
            # boundary. Modelling the cut only at boundaries would test the wrong thing --
            # a boot that survives a whole-sector cut needs no state record at all.
            if fail_at is not None and off < fail_at < off + len(chunk):
                self.dev.erase((base + off) // self.table.sector)
                self.stats["erases"] += 1
                self.dev.program(base + off, chunk[:fail_at - off])
                self.stats["programs"] += 1
                return fail_at
            self.dev.erase((base + off) // self.table.sector)
            self.stats["erases"] += 1
            self.dev.program(base + off, chunk)
            self.stats["programs"] += 1
            r.txn_bytes = off + len(chunk)
            self.save()                 # sector boundary: the only checkpoint that matters
        return len(image)

    def finish(self):
        r = self.rec
        base = self.table.slots[r.pending_slot]
        got = crc32(self.dev.read(base, r.pending_len))
        if got != r.pending_crc:
            r.pending_state = S_FAILED
            r.last_error = E_BAD_INTEGRITY
            self.save()
            return False
        r.pending_state = S_READY
        self.save()
        return True

    # -- booting -----------------------------------------------------------
    def boot(self):
        """Decide what to run, recording a strike BEFORE the attempt.

        The strike is written first on purpose: a boot that hangs before it can write
        anything is exactly the boot this counter has to survive. kern learned this with
        a one-strike policy that bricked a radio on a flat battery.
        """
        r = self.rec
        # The strike check comes FIRST. Written the other way round -- READY branch first --
        # an image that never confirms is retried forever: `pending_state` stays READY, so
        # every boot takes the try-branch again and the counter marches past MAX_STRIKES
        # without ever rolling back. That is a brick with extra steps, and it is what this
        # ordering and group 40 exist to prevent.
        if r.strikes >= MAX_STRIKES:
            return self.rollback()
        if r.pending_state == S_READY:
            r.strikes += 1
            r.boot_slot = r.pending_slot
            r.boot_mode = SELFTEST if r.flags & F_DRYRUN else NORMAL
            self.save()
            return dict(slot=r.pending_slot, try_=True, strikes=r.strikes)
        r.boot_count += 1
        r.generation += 1
        r.boot_mode = NORMAL
        self.save()
        return dict(slot=r.boot_slot, try_=False, strikes=r.strikes)

    def confirm(self):
        r = self.rec
        r.confirmed_crc = r.pending_crc
        r.confirmed_len = r.pending_len
        r.pending_state = S_NONE
        r.strikes = 0
        self.save()

    def rollback(self):
        r = self.rec
        if not r.rollback_crc:
            r.last_error = E_NO_ROLLBACK
            r.boot_mode = RECOVERY
            self.save()
            return dict(slot=r.boot_slot, rolled_back=False, error=E_NO_ROLLBACK)
        r.boot_slot = 1 - r.boot_slot if self.table.ab else r.boot_slot
        r.pending_state = S_NONE
        r.strikes = 0
        r.boot_mode = ROLLBACK
        self.save()
        return dict(slot=r.boot_slot, rolled_back=True, error=E_NONE)

    def describe(self):
        r = self.rec
        return dict(slot=r.boot_slot, mode=MODE_NAMES[r.boot_mode],
                    pending=STATE_NAMES[r.pending_state], strikes=r.strikes,
                    error=ERROR_NAMES[r.last_error], txn=r.txn_bytes,
                    generation=r.generation, slots=len(self.table.slots),
                    ab=self.table.ab)
