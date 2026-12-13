"""IDX1 -- a callsign lookup database for a radio with 128 KB of flash.

specs/LOOKUP.md. A sorted array of 24-bit DMR ids, a parallel array of text
offsets, and a packed text pool. Binary search over the ids; one text fetch at
the end. Optional 256-bucket prefix index for large databases.

The point of this module is the budget policy as much as the encoding: a
database too large for the radio is cut by a *stated* ranking and the header
records the coverage that survived.
"""

import struct
import zlib

HDR = struct.Struct("<4sHBB I I I I I I")
# ident, version, text_bytes, flags, count, coverage_lo, coverage_hi,
# pool_bytes, crc32, buckets
assert HDR.size == 32, HDR.size

MAX_TEXT = 48

FLAG_DELTA_IDS = 1
FLAG_HUFFMAN = 2

ID_BYTES = 3
BUCKET_BYTES = 8  # (first record:u32, count:u32) -- a u16 count cannot hold the biggest prefix block
# There is no offset array: the text pool is fixed-width, so record i's text
# begins at pool_off + (i * text_bytes). A 16-bit slot offset cannot address a
# 316,000-record pool, and a 24-bit one costs as much as the text it indexes.


def _pack24(v):
    return struct.pack("<I", v & 0xFFFFFF)[:3]


def _unpack24(b):
    return b[0] | (b[1] << 8) | (b[2] << 16)


def _fit(text, width):
    """Encode to UTF-8, truncate, and pad to exactly `width` bytes. Truncation
    falls on a character boundary so a half-rendered codepoint is never shown."""
    t = text.encode("utf-8")[:width]
    while t:
        try:
            t.decode("utf-8")
            break
        except UnicodeDecodeError:
            t = t[:-1]
    return t.ljust(width, b"\0")


class Record:
    __slots__ = ("id", "text", "lat", "lon")

    def __init__(self, id, text, lat=None, lon=None):
        if not 0 <= id <= 0xFFFFFF:
            raise ValueError("id out of 24-bit range: %r" % (id,))
        self.id = id
        self.text = text
        self.lat = lat
        self.lon = lon

    def __repr__(self):
        return "Record(%d, %r)" % (self.id, self.text)


def distance_km(a, b):
    """Haversine, for the distance ranking."""
    import math

    lat1, lon1, lat2, lon2 = map(math.radians, (a[0], a[1], b[0], b[1]))
    dlat, dlon = lat2 - lat1, lon2 - lon1
    h = math.sin(dlat / 2) ** 2 + math.cos(lat1) * math.cos(lat2) * math.sin(dlon / 2) ** 2
    return 2 * 6371.0088 * math.asin(math.sqrt(h))


# ---------------------------------------------------------------- ranking


def rank_by_distance(records, home, limit):
    """Keep the `limit` records nearest `home`. Records with no location are
    dropped first -- they cannot be ranked, so keeping them would silently bias
    the set toward whoever uploaded a location."""
    located = [r for r in records if r.lat is not None and r.lon is not None]
    keyed = sorted(
        ((distance_km(home, (r.lat, r.lon)), r.id, r) for r in located),
        key=lambda t: (t[0], t[1]),
    )
    return [t[2] for t in keyed[:limit]]


def rank_by_prefix(records, prefixes, limit):
    """Keep records whose id matches any `prefixes` entry, where a prefix is
    `(value, bits)` with `value < 2**bits` -- `(0x22, 8)` is every id
    0x220000..0x22FFFF. The value is aligned here rather than by the caller,
    because a caller that shifts it wrongly gets an empty set instead of an
    error, and an empty database is a silent failure."""
    def matches(rid):
        for value, bits in prefixes:
            if not 0 <= bits <= 24:
                raise ValueError("prefix width %d not in 0..24" % bits)
            if value >= (1 << bits):
                raise ValueError("prefix value %#x does not fit in %d bits" % (value, bits))
            if (rid >> (24 - bits)) == value:
                return True
        return False

    keep = [r for r in records if matches(r.id)]
    keep.sort(key=lambda r: r.id)
    return keep[:limit]


def rank_by_id_window(records, centre, limit):
    """qdmr's `--id`: the ids numerically closest to `centre`."""
    records = sorted(records, key=lambda r: (abs(r.id - centre), r.id))
    return records[:limit]


# ---------------------------------------------------------------- file


class Lookup:
    def __init__(self, text_bytes=12, buckets=0):
        if not 1 <= text_bytes <= MAX_TEXT:
            raise ValueError("text_bytes must be 1..%d" % MAX_TEXT)
        self.records = []
        self.text_bytes = text_bytes
        self.buckets = buckets

    # -- construction

    @classmethod
    def build(cls, records, text_bytes=12, buckets=0, limit=None, ranking=None):
        """`ranking` is one of the rank_* functions with its arguments bound:
        `lambda rs: rank_by_prefix(rs, [(0x22, 8)], limit)`."""
        self = cls(text_bytes=text_bytes, buckets=buckets)
        seen = {}
        for r in records:
            if r.id in seen:
                continue  # first record wins, so input order is the policy
            seen[r.id] = r
        rs = list(seen.values())
        if ranking is not None and limit is not None:
            rs = ranking(rs)
        elif limit is not None:
            rs = rank_by_id_window(rs, 0x200000, limit)
        rs.sort(key=lambda r: r.id)
        self.records = rs
        return self

    # -- encoding

    def to_bytes(self):
        n = len(self.records)
        if n == 0:
            raise ValueError("an empty lookup database is a pointless file")
        tw = self.text_bytes
        ids = bytearray()
        pool = bytearray()
        for r in self.records:
            ids += _pack24(r.id)
            pool += _fit(r.text, tw)
        body = bytes(ids) + bytes(pool)
        prefix = b""
        nb = self.buckets
        if nb:
            prefix = self._bucket_table(nb, ids, n)
        payload = prefix + body
        crc = zlib.crc32(payload) & 0xFFFFFFFF
        hdr = HDR.pack(
            b"IDX1",
            1,
            self.text_bytes,
            0,
            n,
            self.records[0].id,
            self.records[-1].id,
            len(pool),
            crc,
            nb,
        )
        return hdr + payload

    def _bucket_table(self, nb, ids, n):
        """nb entries of (first record:u32, count:u32), indexed by the top bits of
        the id. 256 buckets cost 2 kB and cut a 19-probe search to 8. The count
        is 32 bits because one prefix block (0x22, Italy) is six figures."""
        counts = [0] * nb
        shift = 24 - (nb.bit_length() - 1)
        for i in range(n):
            counts[_unpack24(ids[i * ID_BYTES: i * ID_BYTES + 3]) >> shift] += 1
        out = bytearray()
        run = 0
        for c in counts:
            out += struct.pack("<II", run, c)
            run += c
        return bytes(out)

    # -- decoding

    @classmethod
    def from_bytes(cls, data):
        if len(data) < HDR.size:
            raise ValueError("short header")
        ident, ver, tb, flags, n, lo, hi, pool_bytes, crc, nb = HDR.unpack_from(data, 0)
        if ident != b"IDX1":
            raise ValueError("bad magic %r" % (ident,))
        if ver != 1:
            raise ValueError("unsupported version %d" % ver)
        if not 1 <= tb <= MAX_TEXT:
            raise ValueError("text_bytes %d not in 1..%d" % (tb, MAX_TEXT))
        if flags & FLAG_DELTA_IDS or flags & FLAG_HUFFMAN:
            raise NotImplementedError(
                "flags %#x needs a decoder this version does not carry; refusing rather than "
                "rendering a wrong callsign" % flags
            )
        payload = data[HDR.size:]
        if zlib.crc32(payload) & 0xFFFFFFFF != crc:
            raise ValueError("crc mismatch")
        if len(payload) - nb * BUCKET_BYTES != n * ID_BYTES + pool_bytes:
            raise ValueError("length does not match count")
        if pool_bytes != n * tb:
            raise ValueError("pool is %d bytes, count*text_bytes is %d" % (pool_bytes, n * tb))
        self = cls(text_bytes=tb, buckets=nb)
        self._ids_off = nb * BUCKET_BYTES
        self._pool_off = self._ids_off + n * ID_BYTES
        self._n = n
        self._lo, self._hi = lo, hi
        self._data = payload
        # coverage_lo/hi sit in the header, which the CRC does not cover, and a
        # corrupt pair does not fail -- it turns every lookup into a miss, which
        # renders every caller as a bare number and looks like an empty database.
        # Two reads settle it.
        if n:
            if self._id_at(0) != lo or self._id_at(n - 1) != hi:
                raise ValueError(
                    "coverage %06X..%06X does not bracket the ids %06X..%06X"
                    % (lo, hi, self._id_at(0), self._id_at(n - 1))
                )
        return self

    def _id_at(self, i):
        o = self._ids_off + i * ID_BYTES
        return _unpack24(self._data[o: o + 3])

    def _text_at(self, i):
        tw = self.text_bytes
        start = self._pool_off + i * tw
        raw = self._data[start: start + tw]
        return raw.split(b"\0", 1)[0].decode("utf-8", "replace")

    def __len__(self):
        return self._n if hasattr(self, "_n") else len(self.records)

    @property
    def coverage(self):
        return (self._lo, self._hi)

    def lookup(self, id):
        """Returns (id, text) where text is None when the id is not stored.
        Never returns a different id's text."""
        if self._n == 0 or id < self._lo or id > self._hi:
            return (id, None)
        lo, hi = 0, self._n - 1
        if self.buckets:
            shift = 24 - (self.buckets.bit_length() - 1)
            b = id >> shift
            bo = b * BUCKET_BYTES
            start, cnt = struct.unpack_from("<II", self._data, bo)
            if cnt == 0:
                return (id, None)
            lo, hi = start, start + cnt - 1
        while lo <= hi:
            mid = (lo + hi) >> 1
            v = self._id_at(mid)
            if v == id:
                return (id, self._text_at(mid))
            if v < id:
                lo = mid + 1
            else:
                hi = mid - 1
        return (id, None)


def overhead(bundle_bytes, record_count):
    return (len(bundle_bytes) / float(record_count)) if record_count else 0.0
