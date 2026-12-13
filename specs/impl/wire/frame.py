"""RigWire v3: the frame, and the arithmetic that decides it is the right frame.

The v2 document in `specs/RIGWIRE.md` up to this round was an audit — it named a nonce
defect and complained about 9600 baud — and it contained no wire format at all. That is
the same defect KRX had: a document about a thing that never says what the thing is.
This module is the thing.

Three decisions, each with the number that forced it:

1. **A fixed header, not an escaped one.** SLIP/HDLC/COBS spend one byte per 256 to
   escape the framing byte, which is 0.4 % on random data and *unbounded* on
   pathological data (a payload of 0x7E is 2x its size). A length-prefixed frame with
   a 1-byte sync costs 6 bytes flat and resynchronises off the CRC, not off a delimiter.
   At an MTU of 256 that is 2.3 %; at the MTU of a bulk transfer it rounds to nothing.

2. **Two lengths, not one.** A 16-bit length on every 2-byte control message is 4 wasted
   bytes on every keepalive for the whole life of the link. `len8 == 0` escapes to
   `len16`, so a control frame is 6 bytes of overhead and a bulk frame is 8. The escape
   is unambiguous because **there is no empty frame**: every message carries at least
   its opcode byte, so a zero length never has to mean "nothing".

3. **The CRC covers everything but the sync.** The sync byte is the only byte a receiver
   is allowed to search for, so a corrupted sync must be recoverable by scanning; the
   version, channel and length must not be trusted for a single byte before the CRC says
   so. This is what makes one byte of magic safe where most formats use two.

There is no `reserved` byte and no version field of its own: v3 is bits 7-6 of `ctl`,
which is a field that exists anyway. The set's rule is magic + version + length; the
version is not required to be its own byte, and here it is not, because a dedicated byte
of version is a byte per frame forever in exchange for elegance in a diagram.
"""

from __future__ import annotations

SYNC = 0xAB          # one byte of magic; the CRC is what makes one enough
VERSION = 3          # in ctl bits 7-6
CTL_VER_SHIFT = 6
DIR_A = 1            # set by the session initiator; also the half-duplex echo guard
CHANNELS = 32        # 5 bits; 0 is control (§4), 1..31 are scheduled

HDR_SHORT = 6        # sync, ctl, seq, len8, crc16
HDR_LONG = 8         # ... plus len8=0 and a len16
MAX_SHORT = 255      # the largest payload that fits the short form
MAX_PAYLOAD = 65535


# -- CRC ----------------------------------------------------------------------
#
# CCITT-FALSE (poly 0x1021, init 0xFFFF), table-driven. The 256-entry table is 512 B
# of flash and no RAM, which is the only form that fits the smallest part that will
# ever run this: a bitwise loop costs 8 shifts and a branch per byte and is what makes
# a 9600-baud link CPU-bound on an 8-bit core. `crc16_xmodem` is here because the
# vendor protocols in `compat.py` use the same polynomial with init 0, and a gateway
# has to reproduce their CRC bit for bit rather than "close enough".

def _table(init_poly=0x1021):
    out = []
    for i in range(256):
        crc = i << 8
        for _ in range(8):
            crc = ((crc << 1) ^ init_poly) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
        out.append(crc)
    return out


_T = _table()
_T_ZERO = _table()


def crc16(data, seed=0xFFFF):
    """CCITT-FALSE over `data`. One table lookup per byte."""
    crc = seed
    for b in data:
        crc = ((crc << 8) & 0xFFFF) ^ _T[((crc >> 8) ^ b) & 0xFF]
    return crc


def crc16_xmodem(data):
    """The vendor variant: same polynomial, init 0, no final xor. `compat.py` needs it."""
    return crc16(data, 0x0000)


# -- the frame -----------------------------------------------------------------

class Frame:
    """One frame. `seq` is per (channel, direction) and is 8 bits on the wire."""

    __slots__ = ("chan", "dir", "seq", "payload")

    def __init__(self, chan, seq, payload=b"", dir=DIR_A):
        self.chan, self.seq, self.payload, self.dir = chan, seq, payload, dir

    def __repr__(self):
        return f"Frame(chan={self.chan}, seq={self.seq}, len={len(self.payload)})"

    def __eq__(self, other):
        return (self.chan, self.seq, self.payload, self.dir) == \
               (other.chan, other.seq, other.payload, other.dir)


def encode(chan, seq, payload=b"", dir=DIR_A):
    """Frame -> bytes. The only encoder; there is no second way to spell a frame."""
    if not 0 <= chan < CHANNELS:
        raise ValueError(f"channel {chan} is outside 0..{CHANNELS - 1}")
    if len(payload) > MAX_PAYLOAD:
        raise ValueError(f"{len(payload)} B does not fit a frame; split it into a chunk")
    if not payload:
        # There is no empty frame. `len8 == 0` is the long-form escape, and an encoding
        # that can mean two things is the class of bug this set exists to not ship. Every
        # message in this protocol carries at least its opcode byte, so nothing is lost.
        raise ValueError("a frame carries at least one byte: len8 = 0 is the long form")
    ctl = (VERSION << CTL_VER_SHIFT) | ((1 if dir else 0) << 5) | chan
    head = bytes((SYNC, ctl, seq & 0xFF))
    if len(payload) <= MAX_SHORT:
        body = head + bytes((len(payload),)) + bytes(payload)
    else:
        body = head + b"\x00" + len(payload).to_bytes(2, "little") + bytes(payload)
    return body + crc16(body[1:]).to_bytes(2, "little")


def overhead(payload_len):
    """Bytes of framing for a payload of this size. Used by every efficiency table."""
    return HDR_SHORT if payload_len <= MAX_SHORT else HDR_LONG


def efficiency(payload_len):
    return payload_len / (payload_len + overhead(payload_len))


class Bad(Exception):
    """A frame that cannot be trusted. The stream layer resynchronises, never repairs."""

    def __init__(self, why, at=0):
        self.why, self.at = why, at
        super().__init__(f"{why} at byte {at}")


class Stream:
    """A byte stream in, frames out.

    Two properties a receiver must have and most implementations get wrong:

    * **It never trusts the length before the CRC.** A corrupted length of 60,000 on a
      256-byte MTU would make the parser wait 60,000 bytes for a frame that does not
      exist; the parser therefore rejects a length above the negotiated MTU *before*
      buffering it, and resyncs on the next SYNC.
    * **Resync is a scan, not a reset.** After a bad CRC the parser advances one byte,
      not to the end of the claimed frame, because the claimed frame is exactly the
      thing that may be lying.
    """

    def __init__(self, mtu=1024):
        self.mtu = mtu
        self.buf = bytearray()
        self.stats = dict(frames=0, bad_crc=0, bad_len=0, resyncs=0, bytes=0)

    def feed(self, data):
        self.buf += data
        self.stats["bytes"] += len(data)
        out = []
        while True:
            got = self._one()
            if got is None:
                return out
            out.append(got)

    def _one(self):
        buf = self.buf
        while True:
            i = buf.find(SYNC)
            if i < 0:
                buf.clear()
                return None
            if i:
                buf[:i] = b""
                self.stats["resyncs"] += 1
            if len(buf) < 4:
                return None
            ctl = buf[1]
            if (ctl >> CTL_VER_SHIFT) != VERSION:
                buf[:1] = b""            # not our version: keep scanning
                self.stats["resyncs"] += 1
                continue
            if buf[3] == 0:
                if len(buf) < 6:
                    return None
                n = int.from_bytes(buf[4:6], "little")
                hl = HDR_LONG
            else:
                n = buf[3]
                hl = HDR_SHORT
            if n > self.mtu:
                buf[:1] = b""             # a length we never agreed to: do not wait for it
                self.stats["bad_len"] += 1
                self.stats["resyncs"] += 1
                continue
            total = hl + n
            if len(buf) < total:
                return None
            body = bytes(buf[:hl - 2 + n])
            want = int.from_bytes(buf[hl - 2 + n:total], "little")
            if crc16(body[1:]) != want:
                self.stats["bad_crc"] += 1
                buf[:1] = b""             # scan, do not skip: the length may be the lie
                self.stats["resyncs"] += 1
                continue
            del buf[:total]
            self.stats["frames"] += 1
            return Frame(ctl & 0x1F, buf_seq := body[2],
                         body[hl - 2:], 1 if ctl & 0x20 else 0)
