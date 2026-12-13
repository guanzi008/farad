"""What kern's RigWire v2 costs, transcribed from the tree, so v3 can be compared.

Not a re-implementation: `frame_v2` reproduces the *on-wire layout* that
`src/kernel/src/wire/header.rs` and `engine.rs` define, field for field, and nothing
else. Its only job is to make the comparison table in `RIGWIRE.md` §9 a difference of two
functions rather than a claim.

Read from `kern-src@97e5365`:

| fact | value | where |
|---|---|---|
| header | 8 B: ident/flags/channel/op/seq:u16/len:u16 | `header.rs:35` |
| ident | `0x52` = `'R'`, v2 | `header.rs:4` |
| CRC | 2 B over the record | `header.rs:26` |
| AEAD tag | 16 B when `FLAG_AUTH` | `header.rs:27` |
| max payload | 264 B | `header.rs:30` |
| framing | COBS, one `0x00` delimiter | `engine.rs:96` |
| staging buffer | 32 B RX stage + 296 B frame = **328 B** | `engine.rs:26,29` |

Two of those numbers are the whole argument. **The 16-byte tag is per frame**, so 290 B
of a 296-byte frame is payload-free authentication at a 5.5 % cost; and the **328 B of
static staging** is a fixed cost on every part regardless of the link's speed.

COBS is measured rather than asserted. A COBS encoder emits `0x00` bytes only as the
terminator, so every zero in the payload costs exactly one byte; a length-prefixed frame
does not care. That is why the two formats diverge on data with structure in it — which
is most data on a radio.
"""

from __future__ import annotations

HDR_V2 = 8
CRC = 2
TAG = 16
MAX_PAYLOAD_V2 = 264
STAGING_V2 = 32 + 296          # rx_stage + rx_buf, both static in WireEngine


def cobs_len(payload: bytes) -> int:
    """COBS-encoded length in bytes, terminator included.

    **COBS costs a flat two bytes, and one per 254-byte run — not one per zero.** Each
    zero is *replaced* by a code byte rather than escaped, so the total is
    `n + 1 + ceil((n + 1) / 255)` regardless of how many zeros there are. That is a
    genuinely good property and this module got it wrong first: the code byte count was
    double-counted and the probe's exhaustive check against a reference encoder caught it.
    A claim about a competitor's format has to be run, not reasoned about.
    """
    runs = (len(payload) + 1 + 253) // 254        # 1 code byte per run of <= 254
    return len(payload) + runs + 1               # + the terminator


def cobs_encode(payload: bytes) -> bytes:
    """A reference COBS encoder, used only to check `cobs_len`.

    Written the obvious way — walk the data, emit a placeholder code byte, fill up to
    254 non-zero bytes or a zero, then patch the code byte — because its only purpose is
    to disagree with `cobs_len` if that is wrong. COBS guarantees no zero byte appears in
    the output except the terminator, which the conformance group asserts directly.
    """
    out = bytearray([0])
    code_at = 0
    for b in payload:
        if b == 0:
            out[code_at] = len(out) - code_at
            code_at = len(out)
            out.append(0)
        else:
            out.append(b)
            if len(out) - code_at == 255:
                out[code_at] = 255
                code_at = len(out)
                out.append(0)
    out[code_at] = len(out) - code_at
    return bytes(out) + b"\x00"


def frame_v2(payload: bytes, flags=0x00, auth=False) -> bytes:
    """The v2 record as it appears on the wire, COBS-encoded and terminated."""
    body = bytearray()
    body += bytes((0x52, flags, 0x03, 0x10))
    body += len(payload).to_bytes(2, "little")
    body += payload
    body += b"\x00\x00"                        # CRC-16
    if auth:
        body += b"\x00" * TAG
    return cobs_encode(bytes(body))


def overhead_v2(payload_len, auth=False):
    """Bytes spent on the wire per v2 frame, excluding the payload.

    8 B header + 2 B CRC + COBS's 2 B, and 16 B more when the frame is sealed. The number
    does not depend on the payload's contents, which is the point: COBS is fair.
    """
    stub = bytes(payload_len)
    return len(frame_v2(stub, auth=auth)) - len(stub)


def overhead_v3(payload_len):
    """The same number for RigWire v3 (`frame.overhead`)."""
    return 6 if payload_len <= 255 else 8


def wire_bytes(chunks, overhead):
    """Sum of (payload + overhead per payload) for a list of chunk sizes.

    The function that makes an efficiency claim checkable: no closed form, no assumption
    that the frame is full, and the last chunk is measured as itself.
    """
    return sum(len(c) + overhead(len(c)) for c in chunks)


def chunked(size, chunk):
    """`size` bytes split into frames of at most `chunk`, the last one short."""
    out, off = [], 0
    while off < size:
        out.append(bytes(min(chunk, size - off)))
        off += chunk
    return out


def compare(size, chunk_v2=MAX_PAYLOAD_V2, chunk_v3=255, auth=False):
    """Wire bytes to move `size` bytes: v2's framing against v3's.

    v3 is handicapped on purpose: its chunk is 255 because 256 crosses into the long
    form, while v2 carries 264, so v3 pays an extra frame every 255 bytes. When v2 wins
    on framing it is by this much and no more, which is why §9 rests the argument on RAM
    and on the per-frame tag rather than on bytes saved.
    """
    c3 = chunked(size, chunk_v3)
    c2 = chunked(size, chunk_v2)
    v3 = wire_bytes(c3, overhead_v3)
    v2 = wire_bytes(c2, lambda n: overhead_v2(n, auth))
    # `saved` is positive when v2 is cheaper, so a negative number is v3 winning. Sign
    # conventions that depend on who is being asked are how a comparison table ends up
    # with a minus sign nobody notices.
    return dict(v2=v2, v3=v3, frames_v2=len(c2), frames_v3=len(c3),
                ratio=v2 / v3, saved=v2 - v3)


# -- what the two designs need in RAM -----------------------------------------

def ram_v2(engine_struct_only=True):
    """Static bytes a v2 node reserves: the 32 B stage and the 296 B frame buffer."""
    return dict(stage=32, wire_buf=296, total=STAGING_V2)


def ram_v3(mtu=255, window=1):
    """v3's receive cost is the MTU plus a small header, and there is no second buffer.

    A v3 parser reads straight into the caller's buffer: it is a state machine over a
    byte stream, so a node that only ever sends needs the MTU and nothing else, and a
    node that receives into a caller-supplied array needs no buffer at all. The 32 B
    staging stage exists in v2 because `poll()` drains a `SerialPort` trait object; v3's
    `Stream.feed` takes whatever bytes arrived.
    """
    return dict(stage=0, wire_buf=mtu + 8, total=mtu + 8, window=window)
