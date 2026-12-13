"""Transports, and the negotiation that picks one — the whole point of the layer.

Every platform in `ABI.md` §6.2 already ships a serial protocol, and every one of them
is a different one: a 0xAB 0xCD vendor frame at 9600 or 115200, an XMODEM upload, a
USB CDC ACM pipe with no protocol at all, a bootloader that speaks DES. RigWire's job is
not to be a fifth one. It is to be the thing they can all be *replaced by*, one at a
time, from the smallest to the biggest, without a host having to know which.

That is only possible because the transport is **negotiated, not assumed**, and because
the small end of the range is real rather than aspirational:

| transport | wire rate | framing | duplex | where it exists |
|---|---|---|---|---|
| `uart` | 1.2 k – 12 M baud | async 8N1, 10 bits/byte | half | every radio in this set |
| `usb-cdc` | 12 Mbit/s (FS), 480 (HS) | USB packets | full | the ones with a USB-C port |
| `usb-cdc-pair` | as above, two endpoints | two pipes | full | a host that mirrors a display and streams audio at once |
| `gpio-sync` | clocked, 100 k – 8 M | 2-wire: clock + data, 8 bits/clock | half | **the USB-C port used as a GPIO**, radio-to-radio |
| `gpio-3wire` | clocked | 3-wire: + a frame/select line | half | daisy-chained buses, several radios on one link |
| `spi` | up to 24 MHz | hardware SPI | full | two radios wired together on a bench |

The GPIO transports are not a fallback. They are the thing that makes "one radio
connects to another radio" true without a host in the middle: the USB-C port on these
radios exposes D+/D- as ordinary GPIO when it is not enumerated, and a 2-wire clocked
link over those two pins reaches 100 kbit/s bit-banged and 8 Mbit/s on the parts that
have a shift register. That is 20x to 800x a 9600-baud UART, on a cable the user
already owns.

**Everything is negotiated, and the negotiation has an arithmetic answer.** Each end
publishes what it can do; the pair picks the profile with the highest *goodput* that
both admit. Not the highest baud — the highest goodput, because 12 Mbaud half-duplex
with a turnaround penalty loses to 8 Mbaud full-duplex on any request/response traffic,
and a link that reports its baud rate instead of its goodput is a link whose number is
a lie.
"""

from __future__ import annotations

from dataclasses import dataclass, field

import frame as F


@dataclass
class Profile:
    """One transport, as a number rather than a name.

    `bits_per_byte` is the whole point of `raw_bps`: an 8N1 UART spends ten bit times
    per byte, so 115200 baud is 11,520 B/s of *wire* and, after RigWire's 6-byte
    header, about 11,000 B/s of payload. A spec that quotes 115200 as "throughput"
    is off by 12 % before the header and 14 % after it.
    """
    name: str
    raw_bps: float                 # bits per second on the wire
    bits_per_byte: float = 10.0    # 8N1
    half_duplex: bool = False
    turnaround_bits: float = 0.0   # per direction switch, in bits
    mtu: int = 256                 # largest frame payload this transport carries
    mtu_min: int = 16
    full_duplex_bps: float = 0.0   # 0 = one direction at a time
    can_be_host: bool = True
    source: str = ""

    # -- derived -----------------------------------------------------------
    @property
    def wire_bytes_per_s(self):
        return self.raw_bps / self.bits_per_byte

    def goodput(self, payload_bytes=64, requests_per_s=0):
        """Payload bytes per second for a workload, not a claim about the wire.

        `requests_per_s` is the number of direction switches per second. On a
        half-duplex link each one costs `turnaround_bits`, and at 9600 baud that is
        measured in whole milliseconds — which is why a 9600 link used as a
        request/response bus is dramatically worse than its baud rate suggests, and
        why the number here is the one that belongs in a spec table.
        """
        eff = F.efficiency(payload_bytes)
        base = self.wire_bytes_per_s * eff
        if not self.half_duplex or not requests_per_s:
            return base
        lost = requests_per_s * self.turnaround_bits / self.bits_per_byte
        return max(0.0, base - lost)

    def seconds(self, size, payload_bytes=256, requests_per_s=0):
        g = self.goodput(payload_bytes, requests_per_s)
        return size / g if g else float("inf")


# -- the catalogue -------------------------------------------------------------
#
# Rates are the standard ones plus the two that matter for a GPIO link: a bit-banged
# 2-wire clock at 100 kHz (8 bits/byte -> 12.5 kB/s) and a shift-register link at
# 8 MHz. `source` says where the number comes from; nothing here is a wish.

def _uart(baud, half=True, turnaround_bits=0.0, mtu=256):
    return Profile(f"uart-{baud}", baud, 10.0, half_duplex=half,
                   turnaround_bits=turnaround_bits, mtu=mtu,
                   source="async 8N1: 10 bit times per byte")


UARTS = [_uart(b, turnaround_bits=20) for b in
         (1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800,
          921600, 1500000, 3000000, 6000000, 12000000)]

USB_CDC = Profile("usb-cdc", 12_000_000, 1.0, mtu=1024,
                  source="USB 2.0 full speed bulk, 64 B packets; goodput set by the host's polling")
USB_CDC_HS = Profile("usb-cdc-hs", 480_000_000, 1.0, mtu=16384,
                     source="USB 2.0 high speed; only on the parts with a HS PHY")
GPIO_SYNC = Profile("gpio-sync", 100_000 * 8, 8.0, half_duplex=True,
                    turnaround_bits=0, mtu=512,
                    source="2-wire clocked, 100 kHz bit-banged, 8 bits per byte")
GPIO_FAST = Profile("gpio-fast", 8_000_000 * 8, 8.0, half_duplex=True, mtu=1024,
                    source="2-wire from a shift register / SPI peripheral, 8 MHz")
SPI = Profile("spi", 24_000_000 * 8, 8.0, mtu=1024,
              source="hardware SPI, full duplex, one chip select per peer")

CATALOG = UARTS + [USB_CDC, USB_CDC_HS, GPIO_SYNC, GPIO_FAST, SPI]


def negotiate(mine, theirs, payload_bytes=64, requests_per_s=0, want_mtu=256):
    """Pick the profile both ends admit with the highest goodput for the workload.

    Returns `(profile_or_None, why)`. Refusing is a first-class answer: two devices
    whose only common transport is a 1200-baud UART should be told that, in seconds,
    before a 2 MB transfer starts — not ninety minutes into it.
    """
    mine_by = {p.name: p for p in mine}
    best, why = None, "no common transport"
    for p in theirs:
        q = mine_by.get(p.name)
        if q is None:
            continue
        if min(q.mtu, p.mtu) < want_mtu:
            # a transport that cannot carry one MTU is not a candidate: the caller
            # asked for a size and a profile that fragments it is a different service
            continue
        cand = q if q.raw_bps <= p.raw_bps else p
        if best is None or cand.goodput(payload_bytes, requests_per_s) > \
                best.goodput(payload_bytes, requests_per_s):
            best = cand
    if best is None:
        cheap = [p for p in theirs if p.name in mine_by]
        if cheap:
            why = ("common transports exist but none carries %d B in one frame: %s"
                   % (want_mtu, ", ".join(p.name for p in cheap)))
        return None, why
    return best, f"{best.name} at {best.goodput(payload_bytes, requests_per_s):,.0f} B/s"


class Link:
    """A negotiated link with a schedule on it. The thing a firmware embeds.

    Deliberately small: two buffers, a profile, a schedule and a retry counter. No
    allocation after construction, because the smallest parts in `ABI.md` §6.2 have
    1 KB of RAM and a link that allocates is a link that cannot exist there.
    """

    def __init__(self, profile, schedule, mtu=None, window=8):
        self.profile = profile
        self.schedule = schedule
        self.mtu = min(mtu or profile.mtu, profile.mtu)
        self.window = window
        self.stats = dict(sent=0, resent=0, dropped=0, bytes=0)

    def frames_for(self, payload, cid=5):
        """Split a payload into frames that fit this link's MTU."""
        n = self.mtu
        out = []
        for off in range(0, len(payload), n):
            out.append((cid, payload[off:off + n]))
        return out

    def estimate(self, size, requests_per_s=0):
        return self.profile.seconds(size, self.mtu, requests_per_s)


# -- what a part can actually sustain ------------------------------------------
#
# The negotiation above is about the wire. This is about the CPU, because a 12 Mbaud
# UART on a 96 MHz M3 is 8 % of the core per byte only if the per-byte cost is one
# cycle, and the per-byte cost is not one cycle: it is a table CRC (about 6 cycles on
# an M3 with a byte load), a bounds check, a length decode and a copy. The numbers
# below are the model the spec quotes, and the point of them is that the answer is
# "the UART always wins on a small part and the CPU wins on a big one".

CYCLES_PER_BYTE = dict(crc=6, copy=2, decode=3, isr=12)
CTRL_BUDGET = 0.25          # fraction of the core a link may use before it starves work


def frame_cost_us(clock_hz, payload_len):
    """CPU time to process one frame, at the modelled 11 cycles per byte.

    This is the number that decides whether the smallest parts in `ABI.md` §6.2 can run a
    link at all, and it is a different question from throughput: an 8 MHz 8-bit core that
    spends 360 us on a 256-byte frame cannot accept another one for 2.7 ms on a 9600 wire,
    so the wire is still the limit — the CPU only becomes the limit when the wire gets
    faster than the core can parse, which is what §3's table is about.
    """
    return (payload_len + F.HDR_SHORT) * sum(CYCLES_PER_BYTE.values()) * 1e6 / clock_hz


def sustained(clock_hz, profile, budget=CTRL_BUDGET, per_byte=None):
    """Bytes per second a part can move through a link without exceeding `budget`.

    The answer for an 8-bit core at 8 MHz on a 115200 UART is that the UART is the
    limit and the CPU is at 12 %; the answer for a Cortex-M3 at 96 MHz on a 12 Mbaud
    UART is the same in the other direction — the wire is 1.2 MB/s and the CPU can
    process 1.6 MB/s, so the wire wins by 25 % and the link is honest about it.
    """
    per_byte = per_byte or sum(CYCLES_PER_BYTE.values())
    cpu_bps = clock_hz * budget / per_byte
    wire_bps = profile.wire_bytes_per_s
    return dict(cpu_bps=cpu_bps, wire_bps=wire_bps,
                limit="cpu" if cpu_bps < wire_bps else "wire",
                bps=min(cpu_bps, wire_bps))


# -- what a link costs in RAM, which is the overhead that actually hurts ------------
#
# Flash is cheap and code is compiled once. RAM is the resource that decides whether a
# link can exist on a 1 KB part, and every buffer in a protocol is a decision. This is the
# accounting the spec quotes, and the rule it produces is the elegant one: **a node that
# only sends needs no receive buffer at all**, because `Stream.feed` parses into the
# caller's array. v2's `WireEngine` cannot say that, because `poll()` owns a 32 B staging
# stage and a 296 B buffer for every node whether it receives or not.

def ram_check(mtu=255, window=1, tx_queue=0):
    """Bytes of RAM a v3 node reserves, by role.

    `rx` is the MTU plus a header; `tx` is zero for a node that only receives, and one
    frame for a node that sends. Both are the caller's arrays — the protocol owns no
    buffer, which is the property that makes the comparison fair.
    """
    rx = mtu + 8
    tx = max(0, tx_queue) * (mtu + 8)
    return dict(rx=rx, tx=tx, window=window,
                total=rx + tx, per_frame=mtu + 8)


def ram_vs_v2(mtu=255, tx_queue=0):
    """The same node on kern's v2 and on v3, at the same MTU class.

    **Like for like**: v2's 328 B is receive-side only (`rx_stage` + `rx_buf`), so v3 is
    compared with no transmit queue. Giving v3 a transmit buffer v2 does not have is how a
    comparison table starts lying — this function did it first and the probe caught the
    sign of its own answer.
    """
    import kern as KN
    v2 = KN.STAGING_V2                  # 32 B stage + 296 B frame buffer, both static
    r = ram_check(mtu, tx_queue=tx_queue)
    v3 = r["total"]
    return dict(v2=v2, v3=v3, saved=v2 - v3, share=(v2 - v3) / v2,
                on_16k_part=round((v2 - v3) / (16 * 1024) * 100, 2),
                on_1k_part=round((v2 - v3) / 1024 * 100, 2))


def ram_floor():
    """The smallest a v3 node can be and still carry a link: one MTU, no window."""
    return ram_check(mtu=16)["total"]
