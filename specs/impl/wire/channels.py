"""The schedule: 32 channels, five classes, and the rule that decides who waits.

A radio link is not a pipe. It carries a stream of audio that must arrive in 20 ms, a
screen update that is worthless if the next one overtakes it, a 2 MB firmware image
that would happily eat the whole link, and a menu click that must not wait behind any
of them. Priority is therefore a property of *traffic*, not of a socket — and it is
declared, with a class per channel, so a host can reason about a link it did not write.

The classes are the smallest set that covers the four cases:

| class | latency budget | what it protects | example |
|---|---|---|---|
| `CONTROL` | one frame | liveness, discovery, key exchange | keepalive, capability |
| `AUDIO` | 20 ms, and **dropped rather than delayed** | the deadline | a 16 kHz PCM stream |
| `DISPLAY` | 1 frame period, latest wins | the newest state | a dirty-rect rectangle |
| `BULK` | none, but must not starve | the link's utilisation | a firmware image |
| `TN` | none | integrity | a terminal page, a shell |

The scheduler is a strict priority queue over classes with two exceptions, and both are
there because a strict priority queue is a starvation machine:

1. **BULK is reserved a share.** If BULK has anything to send it gets one slot in
   every `bulk_share` slots (default 8) even when AUDIO is saturating the link. Without
   this a 20 ms audio stream at 50 % utilisation means the firmware image never
   finishes, and the user watches a progress bar that is honest about nothing.
2. **DISPLAY coalesces.** A display channel keeps exactly one pending item: the newest.
   Rendering a 240x320 framebuffer into 60 frames a second of rectangles is a losing
   game on a 115200 link, and the correct answer is not a bigger buffer, it is throwing
   away frame 1 because frame 2 makes it wrong. This is where "LCD mirroring" is
   actually won, and it costs one pointer.
"""

from __future__ import annotations

CONTROL, AUDIO, DISPLAY, BULK, TN = range(5)
CLASS_NAMES = ("control", "audio", "display", "bulk", "tn")

# ordering for the scheduler: lower is sooner
PRIORITY = {CONTROL: 0, AUDIO: 1, DISPLAY: 2, TN: 3, BULK: 4}

# the largest item that may be dropped rather than delayed, per class
DROPPABLE = {CONTROL: False, AUDIO: True, DISPLAY: True, BULK: False, TN: False}


class Channel:
    __slots__ = ("id", "cls", "name", "seq", "queue", "latest", "sent", "dropped")

    def __init__(self, cid, cls, name=""):
        self.id, self.cls, self.name = cid, cls, name
        self.seq = 0
        self.queue = []          # FIFO for every class but DISPLAY
        self.latest = None       # DISPLAY: the one pending item, or None
        self.sent = 0
        self.dropped = 0


class Schedule:
    """A set of channels and the order in which they get the wire.

    `plan(n)` returns up to `n` items in send order. The bulk counter is a state
    machine, not a statistic: it is what makes the reserved share real.
    """

    def __init__(self, channels=None, bulk_share=8):
        self.channels = channels or {}
        self.bulk_share = bulk_share
        self._slot = 0

    @classmethod
    def default(cls, bulk_share=8):
        """The channel map every RigWire device has, so a host can hard-code nothing."""
        return cls({
            0: Channel(0, CONTROL, "link"),
            1: Channel(1, AUDIO, "audio-tx"),
            2: Channel(2, AUDIO, "audio-rx"),
            3: Channel(3, DISPLAY, "display"),
            4: Channel(4, TN, "terminal"),
            5: Channel(5, BULK, "bulk"),
            6: Channel(6, CONTROL, "capability"),
            7: Channel(7, BULK, "firmware"),
        }, bulk_share=bulk_share)

    # -- submission --------------------------------------------------------
    def submit(self, cid, payload):
        """Queue one item on a channel, applying the class's admission rule."""
        ch = self.channels[cid]
        if ch.cls == DISPLAY:
            if ch.latest is not None:
                ch.dropped += 1           # the old frame is now wrong, not merely late
            ch.latest = payload
            return "coalesced"
        ch.queue.append(payload)
        return "queued"

    def pending(self):
        return sum(len(c.queue) for c in self.channels.values()) + \
               sum(1 for c in self.channels.values() if c.latest is not None)

    # -- the scheduler -----------------------------------------------------
    def plan(self, n, now_ms=None, audio_deadlines=None):
        """Up to `n` (channel_id, payload) pairs, in the order the wire should see them.

        `audio_deadlines` maps a channel id to the latest `now_ms` at which an item is
        still worth sending. An AUDIO item past its deadline is DROPPED, not sent late:
        a late audio frame is a click in the user's ear, and a dropped one is a 20 ms
        gap they do not notice. This is the single most important line in the file.
        """
        out = []
        while len(out) < n:
            pick = self._next(now_ms, audio_deadlines)
            if pick is None:
                return out
            cid, payload = pick
            out.append((cid, payload))
        return out

    def _next(self, now_ms, audio_deadlines):
        order = sorted(self.channels.values(), key=lambda c: PRIORITY[c.cls])
        # the reserved slot: BULK gets one in every `bulk_share`, ahead of AUDIO
        self._slot += 1
        if self._slot % self.bulk_share == 0:
            for ch in order:
                if ch.cls == BULK:
                    got = self._take(ch, now_ms, audio_deadlines, use_queue=True)
                    if got is not None:
                        return ch.id, got
        for ch in order:
            got = self._take(ch, now_ms, audio_deadlines, use_queue=(ch.cls != DISPLAY))
            if got is not None:
                return ch.id, got
        return None

    def _take(self, ch, now_ms, audio_deadlines, use_queue):
        if ch.cls == DISPLAY:
            if ch.latest is None:
                return None
            item, ch.latest = ch.latest, None
            ch.sent += 1
            return item
        if not ch.queue:
            return None
        if ch.cls == AUDIO and now_ms is not None and audio_deadlines:
            dl = audio_deadlines.get(ch.id)
            if dl is not None:
                # purge EVERY expired item, not one per call: a backlog of stale audio
                # is a backlog of things that are all equally worthless, and dropping one
                # per scheduling round means a link that fell 200 ms behind stays 200 ms
                # behind forever, one drop at a time. The loop is the whole fix.
                while ch.queue and now_ms > dl:
                    ch.queue.pop(0)
                    ch.dropped += 1
                if not ch.queue:
                    return None
        item = ch.queue.pop(0)
        ch.sent += 1
        return item
