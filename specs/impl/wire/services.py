"""What runs on the channels: display, audio, files, terminal.

The transport layer decides how fast bytes move. This decides **what is worth sending**,
and it is where "LCD mirroring at blazing speed" and "audio buffers" are actually won or
lost. The rule that makes both work on the same link is that neither of them is a byte
stream:

* a display is a **region with a version**, and the newest version of a region is the
  only one worth sending;
* audio is a **buffer with a deadline**, and a buffer past its deadline is worth
  *nothing*, not a little.

Both follow from the same design choice: the wire carries state, not events, wherever
state is what the receiver wants. That is also why a 115200-baud link can mirror a
screen at an acceptable rate while a byte-oriented protocol cannot: the mirror sends five
changed rectangles, not 4,800 pixels.

## Display: the arithmetic that decides the whole thing

A recognisable frame is 128x64 (UV-K5) or 168x48 (K5's segment display). A framed
framebuffer is:

| panel | pixels | 1-bit | 16-bit RGB565 |
|---|---|---|---|
| 128x64 | 8,192 | 1,024 B | 16,384 B |
| 168x48 | 8,064 | 1,008 B | 16,128 B |
| 160x128 | 20,480 | 2,560 B | **40,960 B** |
| 320x240 | 76,800 | 9,600 B | 153,600 B |

At 115200 baud that is 11.5 kB/s: a 1-bit 128x64 full frame is 0.09 s, a 160x128
RGB565 full frame is **3.6 s**. So on a UART, **a full frame is never the plan** — the plan is dirty rectangles,
and the protocol's job is to make a rectangle cheap and let the renderer coalesce. The
numbers below are from `probe`, and they are what the spec quotes.

## Audio: why the deadline is in the protocol

A 16 kHz 16-bit mono stream is 32 kB/s. That does not fit a 115200 UART at all, and
that is the point: the negotiation has to say so *before* the user presses TX, and the
answer is either a compressed codec on the same wire (µ-law at 16 kB/s still does not
fit; ADPCM at 8.3 kB/s does, at 31.9 dB mean opinion — `AUDIO.md`), or a different wire.
Telling somebody "audio needs the USB-C GPIO link, which is 8 Mbit/s" is a useful
sentence. Sending them a stuttering stream is not.
"""

from __future__ import annotations

from dataclasses import dataclass

import frame as F

# -- display -----------------------------------------------------------------

PANELS = {
    "uv-k5":      dict(w=128, h=64, bpp=1),
    "uv-k5-seg":  dict(w=168, h=48, bpp=1),
    "md380":      dict(w=160, h=128, bpp=16),
    "tk11":       dict(w=160, h=128, bpp=16),
    "small-64":   dict(w=64, h=32, bpp=1),
}


def bytes_for(panel, x, y, w, h):
    """Bytes to send rectangle (x, y, w, h), rounded up to whole bytes per row."""
    P = PANELS[panel]
    depth = P["bpp"] // 8 if P["bpp"] >= 8 else 0      # 1bpp is packed, 16bpp is 2 B/px
    if depth:
        return w * depth * h
    return ((w * P["bpp"] + 7) // 8) * h


def full_frame(panel):
    P = PANELS[panel]
    return bytes_for(panel, 0, 0, P["w"], P["h"])


@dataclass
class Dirty:
    """A changed rectangle, and the only thing the display channel ever carries."""
    x: int
    y: int
    w: int
    h: int
    data: bytes

    @property
    def header(self):
        # x, y, w, h as single bytes: a panel cannot exceed 255 in either axis, and one
        # that could is a panel this format does not support (it would be 4 bytes each)
        return bytes((self.x, self.y, self.w, self.h))


def coalesce(rects, panel, max_rects=8):
    """Merge overlapping rectangles until at most `max_rects`, cheapest merge first.

    A renderer that emits one rectangle per glyph emits forty rects for a line of text.
    Merging them into one costs pixels and saves the 4-byte header plus the frame header
    per rect — at 115200 that is 0.6 ms saved per merge, against the pixels the merge
    adds. `cheapest` means the merge that adds the fewest bytes, which is the right
    greedy move and is why this is not simply "bounding box everything".
    """
    rs = [Dirty(r.x, r.y, r.w, r.h, r.data) for r in rects]
    while len(rs) > max_rects:
        best, cost = None, None
        for i in range(len(rs)):
            for j in range(i + 1, len(rs)):
                a, b = rs[i], rs[j]
                x0, y0 = min(a.x, b.x), min(a.y, b.y)
                x1 = max(a.x + a.w, b.x + b.w)
                y1 = max(a.y + a.h, b.y + b.h)
                added = bytes_for(panel, x0, y0, x1 - x0, y1 - y0) - \
                    bytes_for(panel, a.x, a.y, a.w, a.h) - bytes_for(panel, b.x, b.y, b.w, b.h)
                if cost is None or added < cost:
                    best, cost = (i, j, (x0, y0, x1 - x0, y1 - y0)), added
        i, j, box = best
        a, b = rs[i], rs[j]
        merged = Dirty(box[0], box[1], box[2], box[3], a.data + b.data)
        rs = [r for k, r in enumerate(rs) if k not in (i, j)] + [merged]
    return rs


def display_cost(panel, rect, mtu=256):
    """Frames and bytes to send one rectangle over a link of this MTU."""
    n = len(rect.header) + len(rect.data)
    frames = max(1, -(-n // mtu))
    return dict(bytes=n + 4 * frames, frames=frames,
                payload_ratio=len(rect.data) / (n + 4 * frames))


# -- audio -------------------------------------------------------------------

CODECS = {
    # bytes/s, bits per sample, mean opinion score from AUDIO.md's measurements
    "pcm16-16k":  dict(bps=32000, bps_bits=16, mos=120.0, note="lossless, 32 kB/s"),
    "pcm16-8k":   dict(bps=16000, bps_bits=16, mos=120.0, note="8 kHz telephone band"),
    "ulaw-8k":    dict(bps=8000, bps_bits=8, mos=39.8, note="G.711, 8 kB/s"),
    "adpcm-8k":   dict(bps=4163, bps_bits=4, mos=31.9, note="4,163 B/s, the one that fits a UART"),
    "ambe-2k4":   dict(bps=300, bps_bits=0, mos=0.0, note="parametric; not in this set"),
}


def audio_fits(codec, profile, requests_per_s=0, cpu_bps=None):
    """Does a codec fit a link, with the 20 ms framing the schedule needs?

    The schedule sends an AUDIO item every 20 ms, so the payload per item is
    `bps * 0.02` and the per-item framing is 6 bytes. A codec that "fits" the wire but
    leaves no room for the 6-byte header does not fit, and the honest answer is the
    number of milliseconds of a 20 ms budget that the header consumes.
    """
    c = CODECS[codec]
    item = c["bps"] * 0.02
    wire = profile.goodput(max(1, int(item + F.HDR_SHORT)), requests_per_s=0)
    if cpu_bps is not None:
        # the slower of the two ends may be the CPU, not the wire: a 921600-baud link
        # between a 1 MHz 8-bit part and an M3 is a 10.8 kB/s link, and a codec that fits
        # the wire and not the core is a stutter with a good excuse
        wire = min(wire, cpu_bps)
    need = item / 0.02
    return dict(codec=codec, item_bytes=item, need_bps=need, have_bps=wire,
                fits=need <= wire, header_share=F.HDR_SHORT / (item + F.HDR_SHORT))


def best_audio_codec(profile, floor_mos=30.0, cpu_bps=None):
    """The cheapest codec that fits, in the order a user would accept it."""
    for name in ("pcm16-16k", "pcm16-8k", "ulaw-8k", "adpcm-8k"):
        if audio_fits(name, profile, cpu_bps=cpu_bps)["fits"]:
            return name
    return None


# -- the peer-to-peer case ---------------------------------------------------
#
# Two radios, a cable, and no host. This is the case that has no equivalent in any
# protocol in scope: M17 is radio-to-radio for *voice over RF*, and every programming
# protocol assumes a PC. A RigWire link between two radios is symmetric — either can be
# the initiator — and the thing they most want to exchange is exactly what the codeplug
# formats in this set already describe.

PEER_ROLES = ("host", "device", "symmetric")


def peer_plan(a, b, want="all"):
    """What two radios can do over the best link they share, before either moves a byte.

    `a` and `b` are dicts with `clock_hz`, `ram`, `flash_kb` and `transports`. The
    answer is a plan: the transport, the channels that fit, and the ones that do not,
    each with the sentence a UI should show.
    """
    import link as T
    from channels import Schedule
    prof, why = T.negotiate(a["transports"], b["transports"],
                            payload_bytes=256, requests_per_s=50, want_mtu=256)
    if prof is None:
        return dict(ok=False, why=why)
    slow = min(a["clock_hz"], b["clock_hz"])
    sust = T.sustained(slow, prof)
    serv = {}
    for panel in PANELS:
        full = full_frame(panel)
        serv[f"display:{panel}"] = dict(
            bytes=full, fps=round(sust["bps"] / (full + 12), 2),
            verdict="full frames" if sust["bps"] / (full + 12) >= 5 else "dirty rects only")
    best = best_audio_codec(prof, cpu_bps=sust["bps"])
    serv["audio"] = dict(codec=best, verdict=("fits" if best else
                         "no codec fits: needs the GPIO or USB link"))
    serv["codeplug"] = dict(
        seconds=round(prof.seconds(1_460_000, 256, 50), 1),
        note="RadioFoundry's 1.46 MB over the stock cable took 309 s")
    serv["firmware"] = dict(seconds=round(prof.seconds(2 << 20, 256, 0), 1))
    return dict(ok=True, profile=prof.name, why=why, limit=sust,
                mtu=prof.mtu, services=serv)
