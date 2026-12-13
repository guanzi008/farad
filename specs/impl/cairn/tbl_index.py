#!/usr/bin/env python3
"""Sorted on-flash index for TBL-1 (spec §7).

The problem: "list memories quickly" on a radio with 8 KB of SRAM and a 2 MB
codeplug. You cannot sort 60,000 channels in RAM, and you must not rewrite the
record area on every insert (that is one flash erase per keystroke).

The solution is deliberately boring: keep the record area byte-identical to the
order it was written in, and build a *separate* index that is nothing but a
sorted array of (key, record_number) pairs. Keys are chosen so that the sort
order IS the on-air order (frequency for channels), which is how every channel
knob, every scan list and every "next" button already needs them.

Storage per entry: 4 B key + 4 B record no = 8 B. For 60,000 channels that is
480 KB of index for 3.8 MB of records -- 12.5 %, spent once at build time on a
host, never touched at runtime except to binary-search.

Lookup uses no division and no multiply: the stride is 8, so it is `i << 3`.
Binary search over 60,000 entries is 16 probes; each probe is one 8-byte read.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

IDX_MAGIC = b"IDX1"
IDX_ENTRY = 8                  # key(4) + rec(4)
IDX_KEY_KINDS = {
    0: "frequency_hz",         # channels: sort by RX frequency, then TX
    1: "name_utf8",            # contacts: sort by label
    2: "record_number",        # natural order, no sort (degenerate)
    3: "zone_then_name",       # channels grouped by zone
    4: "contact_then_name",    # channels grouped by contact
}


def build_index(entries, key_kind=0):
    """entries: iterable of (key:int, record_no:int). Returns sorted index bytes.

    Ties are broken by record number so the sort is total and the output is
    byte-identical for identical input -- reproducible builds matter when the
    index hash goes into a commit record.
    """
    pairs = sorted(entries, key=lambda kv: (kv[0], kv[1]))
    out = bytearray()
    out += IDX_MAGIC
    out += struct.pack("<HHI", 1, key_kind, len(pairs))
    for key, rec in pairs:
        out += struct.pack("<II", key & 0xFFFFFFFF, rec)
    return bytes(out)


def parse_index(data: bytes):
    if data[:4] != IDX_MAGIC:
        raise ValueError(f"bad index magic {data[:4]!r}")
    ver, key_kind, n = struct.unpack_from("<HHI", data, 4)
    if ver != 1:
        raise ValueError(f"unsupported index version {ver}")
    if len(data) < 12 + n * IDX_ENTRY:
        raise ValueError("truncated index")
    entries = [struct.unpack_from("<II", data, 12 + i * IDX_ENTRY) for i in range(n)]
    return key_kind, entries


def encode_key(kind: str, **kw) -> int:
    """Pack a sortable 32-bit key. Ordering must be meaningful as an integer."""
    if kind == "frequency_hz":
        # Frequencies sort naturally as Hz. Values above 4.29 GHz do not exist
        # on these radios, so the full u32 range is available.
        return int(kw["hz"]) & 0xFFFFFFFF
    if kind == "name_utf8":
        # Fold the first 4 bytes, case-insensitively, big-endian so byte order
        # equals numeric order. Good enough to bucket; the caller re-checks.
        s = kw["name"].encode()[:4].upper().ljust(4, b"\x00")
        return int.from_bytes(s, "big")
    if kind == "record_number":
        return int(kw["record"])
    raise ValueError(f"unknown key kind {kind}")


def search(entries, key: int):
    """Leftmost entry with entry_key >= key. Divisionless: stride is 8 -> <<3."""
    lo, hi = 0, len(entries)
    while lo < hi:
        mid = (lo + hi) >> 1
        if entries[mid][0] < key:
            lo = mid + 1
        else:
            hi = mid
    return lo


def search_steps(n: int) -> int:
    """Probes needed for n entries: ceil(log2(n+1)), computed without division."""
    steps = 0
    while (1 << steps) < n + 1:
        steps += 1
    return steps


def range_scan(entries, lo_key: int, hi_key: int):
    """Inclusive key range -> record numbers, in key order. One seek, then linear."""
    i = search(entries, lo_key)
    out = []
    while i < len(entries) and entries[i][0] <= hi_key:
        out.append(entries[i][1])
        i += 1
    return out
