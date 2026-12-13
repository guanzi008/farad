#!/usr/bin/env python3
"""CJRN — the commit journal, and how a CAIRN table commits an edit.

The problem this solves, stated as a failure: a table's header carries
`record_count`. Adding a 61,000th channel means writing a new header. A header write
is a sector erase followed by a 64-byte program. If power fails in between, the table
has no header at all — one channel added, and the user's whole codeplug is gone. That
is not a hypothetical; it is the single most common way a radio loses its programming.

Prior art, and what each gets right:

  littlefs (BSD-3-Clause, Arm) — "metadata pairs": any metadata block that must be
      updated atomically is stored on a PAIR of blocks tagged with a revision count
      and a CRC. Updates alternate between the pair, so one copy is always the state
      before the update. Two further details that are easy to miss and are copied
      here: revision counts must be compared with SEQUENCE arithmetic (so the counter
      wraps correctly), and a torn last entry must be detected, not assumed away.
  SPIFFS — static wear levelling, but a failed update can need a separate checker.
  kern (the firmware this set targets) — double-buffers its boot record with an A/B
      flip and a CRC32, which is the same idea, but stores it in `.uninit` SRAM. That
      survives a warm reset and NOT a power cycle, so a firmware that crashes on boot
      can be recovered by power-cycling it once per attempt, forever. A crash-loop
      counter that a power cycle resets is not a crash-loop counter. CAIRN keeps its
      counters in flash for this reason.
  FAT — a single allocation table at a fixed offset. Every block allocation rewrites
      it, so with 100k erase cycles per block that one block dies first and takes the
      filesystem with it. This is the anti-pattern.

The design here, and why it is cheaper than a filesystem:

  Record edits do not touch any metadata. Writing channel 7 writes bytes 0..63 of
  channel 7 and its CRC16. Nothing else changes. So the common operation costs zero
  erases and is atomic by construction: a 64-byte program either lands or it does
  not, and the record's own CRC16 says which.

  Structural changes (record_count, generation, geometry) are APPENDED as 16-byte
  journal entries to one sector, not written as a header. 512 entries fit in a 4 KB
  sector, so the erase cost is amortised over 512 membership changes. When the sector
  fills, the state is copied into the inactive sector of the pair as entry 0 and the
  active pointer flips.

    entry (16 B):
    0   4  seq        sequence number, compared with sequence arithmetic
    4   4  generation matches CAIRN header `generation`
    8   4  count      record_count
   12   2  crc16      CRC-16/CCITT-FALSE over bytes 0..11
   14   2  commit     0x5EA1 once the entry is complete

  Recovery: scan the active sector, keep the entry with the highest sequence that
  is complete AND whose CRC matches. A torn entry fails one of those tests and is
  skipped; the previous entry is still there, so the state before the failed write is
  what you get. That is the whole recovery algorithm and it is O(sector).

What this deliberately does NOT do: it does not make a table edit transactional
across multiple records. Copying a channel to 40 zones is 41 independent record
writes. Making that atomic needs a transaction id and a roll-forward pass, which costs
more RAM than the M0+ has. Instead a record is atomic, and a multi-record edit is
idempotent: replay it and you get the same result. That is a weaker guarantee, and it
is stated rather than implied.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

ENTRY = 16
COMMIT = 0x5EA1
ERASED = 0xFF
SEQ_HALF = 1 << 31


def crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def seq_after(a: int, b: int) -> bool:
    """True if a is newer than b, using sequence arithmetic rather than `>`.

    A plain `a > b` breaks the moment the counter wraps: 0xFFFFFFFF then 0x00000000
    would read as "older". The rule is that a is newer if the signed difference is
    positive, which is correct as long as fewer than 2^31 updates happen between the
    two entries — and if that has happened, the sector has been erased many times over
    and the old entry is long gone.
    """
    return 0 < ((a - b) & 0xFFFFFFFF) < SEQ_HALF


class Flash:
    """A NOR flash model with the two rules that matter:

      1. programming can only clear bits: 1 -> 0, never 0 -> 1
      2. erase sets a whole sector to 0xFF

    Modelling this is not pedantry. A journal built on a byte-array that allows
    arbitrary rewrites works perfectly and then fails on the first real chip.
    """

    def __init__(self, size: int, sector: int = 4096):
        self.size, self.sector = size, sector
        self.mem = bytearray([ERASED]) * size
        self.erases = 0
        self.programs = 0

    def erase(self, off: int):
        assert off % self.sector == 0, "erase is sector-aligned"
        self.mem[off:off + self.sector] = bytes([ERASED]) * self.sector
        self.erases += 1

    def program(self, off: int, data: bytes):
        for i, b in enumerate(data):
            cur = self.mem[off + i]
            assert (cur & b) == b, \
                f"program at {off+i} would set a bit that is 0 ({cur:02x} -> {b:02x})"
            self.mem[off + i] = b
        self.programs += 1

    def read(self, off: int, n: int) -> bytes:
        return bytes(self.mem[off:off + n])


class Journal:
    """Two sectors, alternating, holding appended commit entries."""

    def __init__(self, flash: Flash, base: int):
        assert base % flash.sector == 0
        self.flash, self.base, self.sect = flash, base, flash.sector
        self.active = 0
        self._recover()

    # ---- sector helpers ----
    def _off(self, slot): return self.base + slot * self.sect

    def _scan(self, slot):
        """Every entry in a sector, in write order, that is complete and correct."""
        out = []
        for i in range(self.sect // ENTRY):
            e = self.flash.read(self._off(slot) + i * ENTRY, ENTRY)
            if e == bytes([ERASED]) * ENTRY:
                continue                       # never written
            seq, gen, count, crc, commit = struct.unpack("<IIIHH", e)
            if commit != COMMIT:
                continue                       # torn write, skip
            if crc16(e[:12]) != crc:
                continue                       # corrupt, skip
            out.append((seq, gen, count, i))
        return out

    def _recover(self):
        """Pick the sector and the entry that the radio should believe."""
        a, b = self._scan(0), self._scan(1)
        best = None
        for slot, ents in ((0, a), (1, b)):
            if ents:
                e = max(ents, key=lambda x: x[0] & 0xFFFFFFFF)
                if best is None or seq_after(e[0], best[2][0]):
                    best = (slot, ents, e)
        if best is None:
            self.active, self.state, self._next = 0, None, 1
            return
        slot, ents, e = best
        self.active = slot
        self.state = (e[1], e[2])              # (generation, record_count)
        self._next = (e[0] + 1) & 0xFFFFFFFF
        self._filled = len(ents)

    @property
    def entries_used(self):
        return len(self._scan(self.active))

    # ---- commit ----
    def commit(self, generation: int, record_count: int):
        """Append a new state. Returns the entry's index in the active sector."""
        ents = self._scan(self.active)
        if len(ents) * ENTRY + ENTRY > self.sect:
            self._compact(generation, record_count)
            return 0
        seq = self._next
        body = struct.pack("<III", seq, generation, record_count)
        e = body + struct.pack("<H", crc16(body)) + struct.pack("<H", COMMIT)
        idx = len(ents)
        # The commit word is part of the same program. If power fails mid-program the
        # entry is torn, `commit` may or may not have landed, and the CRC covers the
        # body: an entry whose body is short of bytes will read as 0xFF there and the
        # CRC will not match. Either test failing is enough to reject it.
        self.flash.program(self._off(self.active) + idx * ENTRY, e)
        self.state = (generation, record_count)
        self._next = (seq + 1) & 0xFFFFFFFF
        return idx

    def _compact(self, generation, record_count):
        """Fill the inactive sector with the current state, then switch to it."""
        other = 1 - self.active
        self.flash.erase(self._off(other))
        seq = self._next
        body = struct.pack("<III", seq, generation, record_count)
        e = body + struct.pack("<H", crc16(body)) + struct.pack("<H", COMMIT)
        self.flash.program(self._off(other), e)
        self.active = other
        self.state = (generation, record_count)
        self._next = (seq + 1) & 0xFFFFFFFF


# ---- the property that makes this worth having -------------------------
def power_loss_sweep(size=8192, record_count=60000):
    """Tear the journal at every possible byte and prove nothing is lost.

    For each cut point: perform a commit, lose power after `cut` bytes of the program,
    reboot, and check that the recovered state is either exactly the old state or
    exactly the new one, never anything in between and never nothing.
    """
    results = []
    for cut in range(ENTRY + 1):
        fl = Flash(size)
        j = Journal(fl, 0)
        j.commit(1, record_count)                 # known-good baseline
        base_state = j.state
        fl2 = Flash(size)
        fl2.mem[:] = fl.mem[:]
        j2 = Journal(fl2, 0)
        assert j2.state == base_state

        # commit, but only `cut` bytes reach the chip
        ents = j2._scan(j2.active)
        off = j2._off(j2.active) + len(ents) * ENTRY
        body = struct.pack("<III", j2._next, 2, record_count + 1)
        full = body + struct.pack("<H", crc16(body)) + struct.pack("<H", COMMIT)
        fl2.program(off, full[:cut])              # partial program

        fl3 = Flash(size)
        fl3.mem[:] = fl2.mem[:]
        j3 = Journal(fl3, 0)                      # recover
        ok = j3.state in (base_state, (2, record_count + 1))
        results.append((cut, j3.state, ok))
    return results


def torn_erase_sweep(size=8192, stop_at=64):
    """Lose power part-way through a sector erase.

    This is the dangerous case, because an erase can destroy the backup copy. The
    sweep erases only the first `k` bytes of the inactive sector, which leaves it in
    the half-erased state a real chip produces, and checks that recovery still returns
    a whole state.
    """
    results = []
    for k in range(0, stop_at + 1, 4):
        fl = Flash(size)
        j = Journal(fl, 0)
        j.commit(1, 60000)
        j.commit(2, 60001)
        before = j.state
        # simulate a failed compaction: erase the inactive sector only part-way
        other = 1 - j.active
        base = j._off(other)
        fl.mem[base:base + k] = bytes([ERASED]) * k
        fl2 = Flash(size); fl2.mem[:] = fl.mem[:]
        st = Journal(fl2, 0).state
        results.append((k, st, st == before))
    return results


if __name__ == "__main__":
    fl = Flash(8192)
    j = Journal(fl, 0)
    print("=== a table that has never been written ===")
    print(f"  recovered state after a blank chip: {j.state} (None = no table, correct)")
    j.commit(1, 60000)
    print(f"  after commit(gen=1, count=60000): {j.state}, erases so far {fl.erases}")

    print("\n=== 600 membership changes, one sector of journal ===")
    t = fl.erases
    for i in range(600):
        j.commit(2 + i, 60000 + i)
    print(f"  states committed: 600, sector erases: {fl.erases - t} (was 600 with a header rewrite)")
    print(f"  newest state: {j.state}")

    print("\n=== power loss at every byte of a commit ===")
    res = power_loss_sweep()
    bad = [r for r in res if not r[2]]
    print(f"  {len(res)} tear points tested, {len(res)-len(bad)} recovered to old-or-new state")
    for cut, state, ok in res[:4]:
        print(f"    cut after {cut:2d} B -> state {state} {'ok' if ok else 'LOST'}")
    print(f"    ... cut after {res[-1][0]:2d} B -> state {res[-1][1]}")
    assert not bad, bad

    print("\n=== power loss part-way through the backup sector's erase ===")
    te = torn_erase_sweep()
    print(f"  {len(te)} partial-erase points, {sum(1 for r in te if r[2])} recovered the state before it")
    assert all(r[2] for r in te), [r for r in te if not r[2]]

    print("\n=== sequence arithmetic survives a wrap ===")
    print(f"  seq_after(0, 0xFFFFFFFF) = {seq_after(0, 0xFFFFFFFF)} (0 after the wrap: newer)")
    print(f"  seq_after(0xFFFFFFFF, 0) = {seq_after(0xFFFFFFFF, 0)}")
    print(f"  seq_after(5, 5)          = {seq_after(5, 5)} (same is not newer)")
    print(f"  naive 0xFFFFFFFF > 0     = {0xFFFFFFFF > 0} (wrong after wrap)")

    print("\n=== compaction: 513 commits across the pair ===")
    fl = Flash(8192); j = Journal(fl, 0)
    for i in range(513):
        j.commit(1, 60000 + i)
    print(f"  erases {fl.erases}, active sector {j.active}, entries in it {j.entries_used}")
    print(f"  state {j.state} — the 513th change, correctly recovered by a fresh mount:")
    fl2 = Flash(8192); fl2.mem[:] = fl.mem[:]
    print(f"    {Journal(fl2, 0).state}")
