"""Replacing the protocol a platform already has, without a per-board branch.

Every radio in scope already speaks something. The question this module answers is not
"can RigWire be adopted" but **"what happens to the protocol that is already shipped"**,
and the answer has exactly two forms — which is why the mechanism generalises and a
list of boards does not:

* **`native`** — the firmware gains RigWire. The old protocol is deleted, not tunnelled.
  Everything in `link.py` applies, and the link is as fast as the wire allows.
* **`gateway`** — the firmware cannot be changed (closed, mask-ROM, or somebody's
  warranty). RigWire carries the old protocol as *data* on a tunnel channel, framed by
  the same CRC and the same schedule, and a translator — on the host, or in an
  intermediate radio — converts. The old device gets resumability, framing, priorities
  and a peer model **without a byte of new firmware**, because those properties live in
  the wrapper.

The tunnel's description is a **table**, in `compat.py`, one row per known protocol:
sync bytes, length rule, checksum rule, chunk size, and whether the length includes the
header. That is the same discipline as `BOARD.md`'s protected regions — the board
supplies numbers, the code supplies one algorithm.

Measured, from `specs/LOOKUP.md` and the TK11 dossier:
* RadioFoundry wrote a 1.46 MB codeplug in **309 s** over the stock programming cable:
  **4.7 kB/s**. That is a 115200-baud class link running at 41 % of what the baud rate
  allows, because the protocol carries no window and waits for an ack per block.
* TK11's vendor firmware moves data in **256-byte chunks** with a 6-byte header and a
  2-byte CRC over a 0xABCD frame, and its copy command writes **the whole 0x17EF00
  image with no authentication at all**.
"""

from __future__ import annotations

from dataclasses import dataclass

import frame as F


# The vendor's own obfuscation, verbatim from the recovered constants in
# `research/tk11/report/07` — payload XOR'd with XOR_ARRAY[i % 16], `i` counted from
# the length field. It is not encryption and the spec says so (`SECURITY.md`): it is a
# transport wrapper that a gateway has to reproduce **bit for bit** to move a byte.
XOR_TK11 = bytes((0x16, 0x6C, 0x14, 0xE6, 0x2E, 0x91, 0x0D, 0x40,
                  0x21, 0x35, 0xD5, 0x40, 0x13, 0x03, 0xE9, 0x80))


@dataclass
class VendorProtocol:
    """One protocol somebody already ships. Numbers only; no code per row.

    The shape is `sync | length | payload | crc | tail`, because every protocol in scope
    is that shape somewhere. What differs is *only* the numbers: whether the length is
    big or little endian, what it counts, which end the CRC's bytes are on, and whether
    a byte range is XOR'd. Five fields, no per-vendor method.
    """
    name: str
    sync: bytes                  # bytes before the length; empty if the protocol has none
    tail: bytes                  # bytes after the CRC (`DC BA`, or empty)
    len_bytes: int               # 0, 1, 2 or 4
    len_endian: str              # "big" | "little"
    len_counts_crc: bool         # does the length include the CRC that follows it?
    crc: str                     # "xmodem" | "crc16" | "none"
    crc_bytes: int
    crc_endian: str              # "big" | "little"
    chunk: int                   # largest payload the device accepts in one frame
    xor_table: bytes = b""       # obfuscation over length+payload, index from the length
    notes: str = ""

    @property
    def overhead(self):
        return len(self.sync) + self.len_bytes + self.crc_bytes + len(self.tail)

    def _xored(self, data, start):
        """XOR `data` with the table, index counted from the length field's offset."""
        if not self.xor_table:
            return bytes(data)
        t, n = self.xor_table, len(self.xor_table)
        return bytes(b ^ t[(start + i) % n] for i, b in enumerate(data))

    def frame(self, payload: bytes) -> bytes:
        """Build a vendor frame. This is what a gateway puts inside a tunnel item.

        `payload` is the vendor's payload *including its own type field*, because in
        every protocol in this table the type is inside the count — the TK11's read
        request is a payload of `<type:u16><addr:u32><size:u16>` and the frame around it
        has no idea what a type is. Modelling it the other way invents a header the
        device does not have, which is how a gateway ends up one byte off.
        """
        if self.chunk and len(payload) > self.chunk:
            raise ValueError(f"{self.name} carries at most {self.chunk} B")
        if self.crc and self.crc != "none" and payload is None:
            raise ValueError("payload is required")
        head = bytearray(self.sync)
        n = len(payload) + (self.crc_bytes if self.len_counts_crc else 0)
        len_at = len(head)      # the XOR index counts from the length field, not the sync
        head += n.to_bytes(self.len_bytes, "little" if self.len_endian == "little"
                           else "big") if self.len_bytes else b""
        body = bytes(head) + self._xored(payload, len_at)
        if self.crc_bytes == 2:
            # the CRC covers the frame as it appears on the wire, obfuscation included
            crc = F.crc16_xmodem(body) if self.crc == "xmodem" else F.crc16(body)
            body += crc.to_bytes(2, "little" if self.crc_endian == "little" else "big")
        return body + self.tail

    def unframe(self, blob: bytes):
        """Frames -> [(payload, raw)] with the obfuscation removed. The gateway's inverse.

        A protocol with neither a length field nor a fixed block size cannot be split out
        of a concatenation — there is nothing in the bytes that says where one message
        ends. That is a property of the vendor protocol, not of this code: such a device
        must carry **exactly one message per tunnel item**, so the item boundary is the
        frame boundary, and `unframe` says so instead of guessing.
        """
        p, out, off = self, [], 0
        if not p.len_bytes and not p.chunk:
            raise ValueError(f"{p.name} has no length and no block size: one message "
                             f"per tunnel item, and no concatenation")
        while off < len(blob):
            if p.sync and blob[off:off + len(p.sync)] != p.sync:
                raise ValueError(f"{p.name}: no sync at {off}")
            start = off
            off += len(p.sync)
            len_at = off
            if p.len_bytes:
                # the length is the one field that is never obfuscated: it is in the
                # clear so a receiver can find the end of a frame it cannot yet parse,
                # and the index of the XOR table is counted from it rather than over it
                n = int.from_bytes(blob[off:off + p.len_bytes], p.len_endian)
                off += p.len_bytes
                if p.len_counts_crc:
                    n -= p.crc_bytes
            else:
                n = p.chunk
            body = self._xored(blob[off:off + n], len_at)
            off += n
            off += p.crc_bytes + len(p.tail)
            out.append((body, blob[start:off]))
        return out


# -- the table -----------------------------------------------------------------
#
# `kern` marks a protocol read out of kern's own tree or a vendor image; the rest are
# public or measured. Nothing here is guessed: a row that is wrong here is a row that
# corrupts somebody's radio.

PROTOCOLS = {
    # TK11 / AP8048, from the recovered constants (research/tk11/report/07): the frame is
    # `AB CD <len:u16 LE> <payload> <crc16 LE> DC BA`, the payload is XOR'd with a 16-byte
    # table indexed from the length field, and the type is the payload's first two bytes.
    # Ops 0x01F4 CONNECT, 0x01FB MEMORY_READ, 0x01FD MEMORY_WRITE, 0x05DD REBOOT.
    "tk11": VendorProtocol("tk11", b"\xAB\xCD", b"\xDC\xBA", 2, "little", False,
                           "xmodem", 2, "little", 256, XOR_TK11,
                           notes="type is payload[0:2]; reach is 0x080000..0x0820FF only"),
    # The generic bootloader path in BACKPLANE §6 (`uart-xmodem`): 128 B blocks, an ack
    # each, which is the 81-minute firmware image.
    "xmodem": VendorProtocol("xmodem", b"", b"", 0, "big", False, "xmodem", 2, "big", 128,
                             notes="no length in the frame at all; the block size is fixed"),
    # A two-byte-command link with no integrity and no length, which is most of them.
    "bare-2byte": VendorProtocol("bare-2byte", b"", b"", 0, "big", False, "none", 0, "big", 0,
                                 notes="no CRC, no length: a gateway supplies both"),
}


class Tunnel:
    """One vendor protocol, carried over RigWire unchanged.

    The value is not the conversion. It is that a 256-byte chunk from a device with no
    window, no resume and no priorities becomes an item on a BULK channel of a link that
    has all three — and the device never learns that anything changed.
    """

    def __init__(self, proto, cid=5):
        self.proto, self.cid = proto, cid
        self.seq = 0

    def wrap(self, payload):
        """Vendor payload -> the bytes a tunnel item carries."""
        return self.proto.frame(payload)

    def merge(self, blobs):
        """Several vendor frames into one RigWire item, for protocols with tiny chunks.

        Worth it exactly when `vendor overhead / vendor frame` exceeds the RigWire
        overhead the merge pays: XMODEM's 3 B in 131 is 2.3 %, and merging four of them
        into one 524-byte item replaces four 6-byte headers (2.3 %) with one 8-byte
        header (0.4 %). It is *not* worth it for the TK11, whose 10 B in 266 is 3.8 %
        against RigWire's 3.0 % — the merge saves 0.8 % and costs a reassembly buffer.
        """
        return b"".join(blobs)

    def split(self, blob):
        return [raw for _payload, raw in self.proto.unframe(blob)]

    def merge_gain(self, frame_len=None):
        """Percentage points saved by merging four frames instead of tunnelling each."""
        f = frame_len or (self.proto.chunk + self.proto.overhead)
        one = (self.proto.overhead + F.HDR_SHORT) / (f + F.HDR_SHORT)
        four = (4 * self.proto.overhead + F.HDR_SHORT) / (4 * f + F.HDR_SHORT)
        return dict(single=one, merged=four, saved_points=(one - four) * 100)


# -- the replacement, stated as a comparison ------------------------------------

def replacement_gain(vendor_rate_bps, profile, requests_per_s=0, chunk=None):
    """What a device gains by speaking RigWire instead of its own protocol.

    Not a claim about the format's elegance: a ratio of payload bytes per second.
    `vendor_rate_bps` is what the vendor protocol achieves today, which is
    characteristically 40-60 % of its transport's theoretical rate because it acks per
    block and carries no window.
    """
    chunk = chunk or profile.mtu
    now = profile.goodput(chunk, requests_per_s)
    return dict(now_bps=vendor_rate_bps, wire_bps=profile.wire_bytes_per_s,
                rigwire_bps=now, gain_x=now / vendor_rate_bps if vendor_rate_bps else 0.0,
                deadline_s=0, note="")
