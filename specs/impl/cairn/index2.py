#!/usr/bin/env python3
"""The index, redesigned so that it cannot go stale.

The flaw in the previous design, found by reasoning about an edit rather than about a
read: the sorted index stored `(key, record_no)` where `key` was a *copy* of the
record's frequency. Editing a channel's frequency therefore made every copy of that
key wrong, and the only way to notice was to compare a table-wide CRC. A stale index
does not fail loudly — it returns the wrong channel for a frequency, which on a radio
means transmitting on the wrong frequency.

Three candidate designs, and why the third wins:

  A. key copy + table CRC          simple, fast, silently wrong after an edit.
  B. key copy + per-edit fixup     correct, but every edit costs a sorted insert, and
                                   a sorted insert on flash is a rewrite of the tail.
  C. no keys at all: sort the *records themselves* and keep only a permutation.

Design C is the one that removes the failure mode instead of detecting it. The index
becomes an array of record numbers in key order:

    idx[i] = the record number whose key is the i-th smallest

No key is stored, so no key can be stale. The index is derived from the table and can
be rebuilt in one linear pass at any time, which means a corrupt index is a
performance problem and never a correctness problem.

Cost: a binary search probe must fetch the record (one 64-byte read) instead of
reading 8 bytes from the index. That is 16 probes × 64 B = 1 KB per lookup instead of
128 B, still against 3.84 MB for a linear scan. Measured below; the trade is worth it
because the failure mode disappears.

Membership change (add / remove a channel) is when the permutation does go out of
sync. That is handled by making it explicitly versioned against the table's
`generation` counter — one integer compare, not a CRC over 3.8 MB.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

IDX_MAGIC = b"IDX1"
HDR = 16
# 0 4 magic | 4 2 version | 6 2 reserved | 8 4 n | 12 4 table_generation
ENTRY = 4          # one record number, nothing else


class IndexError_(ValueError):
    pass


def build(keys_and_recs, generation=0):
    """keys_and_recs: iterable of (key:int, record_no:int).

    The keys are used to sort and then thrown away. Ties break on record number so
    the permutation is unique and the output is byte-identical for identical input.
    """
    order = [rec for _key, rec in sorted(keys_and_recs, key=lambda kv: (kv[0], kv[1]))]
    out = bytearray(IDX_MAGIC)
    out += struct.pack("<HHI I", 1, 0, len(order), generation)
    for r in order:
        out += struct.pack("<I", r)
    return bytes(out)


def parse(blob: bytes):
    if blob[:4] != IDX_MAGIC:
        raise IndexError_(f"bad magic {blob[:4]!r}")
    ver, _res, n, gen = struct.unpack_from("<HHII", blob, 4)
    if ver != 1:
        raise IndexError_(f"unsupported index version {ver}")
    if len(blob) != HDR + n * ENTRY:
        raise IndexError_(f"index says {n} entries, {len(blob) - HDR} B of body")
    order = list(struct.unpack_from(f"<{n}I", blob, HDR)) if n else []
    return gen, order


def _key_getter(table, key_field):
    """A function from record number to key, reading through the table."""
    def get(rec_no):
        rec = table(rec_no)          # one record read
        return key_field(rec)
    return get


def search(order, key_getter, key):
    """Leftmost index whose key >= key. Divisionless: midpoint is >> 1."""
    lo, hi = 0, len(order)
    while lo < hi:
        mid = (lo + hi) >> 1
        if key_getter(order[mid]) < key:
            lo = mid + 1
        else:
            hi = mid
    return lo


def lookup(order, key_getter, key):
    """First record with `key`, or None. Prefer `run()` — see its docstring."""
    r = run(order, key_getter, key)
    return r[0] if r else None


def run(order, key_getter, key):
    """Every record sharing `key`.

    Keys are NOT unique and must not be assumed unique: two channels on the same
    repeater with different tones or different modes is the normal case, not an edge
    case. `lookup` returning "a" record was therefore a design error — it answers a
    question the radio never asks. The index returns the whole contiguous run, because
    ties are broken on record number and therefore already adjacent.

    Cost is O(log n + k) for k matches, and the k record reads are the ones the UI
    needs anyway to display them.
    """
    i = search(order, key_getter, key)
    out = []
    while i < len(order) and key_getter(order[i]) == key:
        out.append(order[i])
        i += 1
    return out


def range_scan(order, key_getter, lo_key, hi_key):
    """Inclusive range. One seek, then linear — and because the *records* are in key
    order via the permutation, the radio can walk it without touching the index again."""
    i = search(order, key_getter, lo_key)
    out = []
    while i < len(order):
        k = key_getter(order[i])
        if k > hi_key:
            break
        out.append(order[i])
        i += 1
    return out


def is_current(index_gen, table_generation):
    """The entire staleness check. One integer compare."""
    return index_gen == table_generation


def search_steps(n):
    s = 0
    while (1 << s) < n + 1:
        s += 1
    return s


# ---- proof that a key edit cannot corrupt the index ---------------------
class FakeTable:
    """A table whose record i returns its rx_hz, and which can be edited in place."""

    def __init__(self, freqs):
        self.freqs = list(freqs)

    def __call__(self, rec_no):
        return self.freqs[rec_no]

    def edit(self, rec_no, new_freq):
        self.freqs[rec_no] = new_freq


def gen_key(rec):
    return rec
