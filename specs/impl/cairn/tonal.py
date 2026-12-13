#!/usr/bin/env python3
"""TONAL -- sequences of simultaneous tones: jingles, Roger beeps, paging, DTMF, key clicks.

**A sequence is a set of voices; a voice is a set of events; an event is up to N tones that
sound at the same time.** That is the whole model, and it is the model because of what the
hardware already does: a BK4819 or BK4829 has **two independent tone generators** with their own
frequency words and their own gains (`REG_71` TONE1, `REG_72` TONE2, `REG_70` the two enables and
two gains), and DTMF is defined as exactly a pair — one row frequency and one column frequency at
the same instant. A format with one frequency per event cannot express the thing every one of
those chips exists to send.

    event, 6 bytes, exactly 48 bits, no spare bit:
      f1         12  u12 Hz, 1..4095 (1 Hz units), 0 = rest
      f2         12  u12 Hz, second simultaneous tone, 0 = none
      tones       2  u2  0 rest, 1 single, 2 two at once
      duration   11  u11 ms
      unit        1  u1  0 = the duration counts 1 ms, 1 = it counts 8 ms
      attack      4  u4  sixteenths of the event, 0 = instant
      release     3  u3  eighths of the event, 0 = hard cut
      shift       3  u3  phase the event starts at: 0 180 120 240 90 60 45 30 degrees

A 12-bit frequency is not an accident: DTMF's highest column is 1633 Hz, Quik-Call II's highest
group reaches 2600 Hz, a 1750 Hz repeater burst is 1750, and a CTCSS tone is 67.0 to 254.1 -- so
the field has to hold four kilohertz with a hertz of resolution, and 10 bits cannot. `unit` is
what lets the same 11 bits express a 6 ms key click and an 8 s all-call tone: 11 bits of 1 ms
reach 2,047 ms and 11 bits of 8 ms reach 16,376 ms, which covers Quik-Call II's three-second
B tone, an eight-second all-call and a NOAA SAME header, at a granularity 8 ms fine for any
of them. A tone needing both one-millisecond precision *and* more than two seconds is two
events, and an extra event costs six bytes.

**Shape and gain live on the voice, not the event.** A voice is an instrument: one waveform and one
level, playing a sequence of chords. That is how a two-generator chip is wired (`REG_70` carries one
gain per tone generator, and the transmitted waveform is a sine because the DDS is a sine), and it is
what frees the four bits the envelope needs. A jingle that wants a bell over a square bass is two
voices, which is what it is.

and BEFORE the first event of a voice:

    voice preamble, 5 bytes, same 40 bits:
      role        8
      channels    2  bit i set = channel i sounds in this voice
      unison      1  0 = harmonic ratios from the base, 1 = literal Hz per channel
      gain        4
      hz2         10  literal second-channel frequency for `unison = 1`
      hz3          8  third-channel frequency for `unison = 1`
      count        7  events in this voice, 1..127

    file header, 16 bytes:
      ident, version, voice_count, total_events, flags, crc16,
      [role_lo, role_hi]  -- two lead bytes that mean DCS normal / DCS inverted

With one tone the event is exactly what a single-frequency format would store. With two it is DTMF.
The two-tone case is what the chip has a second generator for.

**Why a phase shift is in a tone format.** A 180-degree shift at the end of a transmission is how a
repeater is told to close its audio without the operator hearing the click of the tone stopping;
120, 240, 90, 60, 45 and 30 degrees are the same trick at other phase angles, and they are how CTCSS
and DCS tails are actually implemented in silicon. `CssTailMode` in kern has exactly these values
and nowhere to put the number; here it is three bits on an event.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import frame as F

TONE = struct.Struct("<BBBHBB")   # voices, gain, loop, tempo_ms, loop_from, name_len
NAME_SPACE = 16                  # a fixed name field, so a name never moves the voices
assert NAME_SPACE >= TONE.size
HDR = 24          # 20 header + 4 sequence fields

SH_SINE, SH_SQUARE, SH_TRI, SH_SAW, SH_CHIME2, SH_NOISE, SH_SAMPLED, SH_VENDOR = range(8)
SHAPES = {SH_SINE: "sine", SH_SQUARE: "square", SH_TRI: "triangle", SH_SAW: "saw",
          SH_CHIME2: "chime", SH_NOISE: "noise", SH_SAMPLED: "sampled", SH_VENDOR: "vendor"}

# Phase angles a tone generator can start at. Index 0 is "no shift" and 1 is a 180-degree
# reverse burst, which is how a repeater is told to drop its audio without a click.
SHIFT_DEGREES = {0: 0, 1: 180, 2: 120, 3: 240, 4: 90, 5: 60, 6: 45, 7: 30}

# The DTMF matrix, from the standard. `A`..`D` are the fourth column, which most radios
# never send and every decoder understands.
DTMF = {
    "1": (697, 1209), "2": (697, 1336), "3": (697, 1477), "A": (697, 1633),
    "4": (770, 1209), "5": (770, 1336), "6": (770, 1477), "B": (770, 1633),
    "7": (852, 1209), "8": (852, 1336), "9": (852, 1477), "C": (852, 1633),
    "*": (941, 1209), "0": (941, 1336), "#": (941, 1477), "D": (941, 1633),
}

# Named roles a sequence can be bound to. This is a registry, not an enum in code: a
# firmware adds a role by using an id above 0xFF, exactly like a private modulation.
ROLE_ROGER, ROLE_BOOT, ROLE_KEYPRESS, ROLE_ALERT, ROLE_LOW_BATT, ROLE_PTT_ON, \
    ROLE_PTT_OFF, ROLE_CONNECT, ROLE_ERROR, ROLE_MORSE = range(1, 11)
ROLE_NAMES = {ROLE_ROGER: "roger", ROLE_BOOT: "boot", ROLE_KEYPRESS: "keypress",
              ROLE_ALERT: "alert", ROLE_LOW_BATT: "low_battery", ROLE_PTT_ON: "ptt_on",
              ROLE_PTT_OFF: "ptt_off", ROLE_CONNECT: "connect", ROLE_ERROR: "error",
              ROLE_MORSE: "morse"}

# The real formats, as the numbers, so a jingle can be written down and compared.
# Each preset is `(freq_hz, ms, gain, shape, attack, release)`; the trailing four are the
# whole point of the event being 5 bytes rather than 4. `attack`/`release` are fractions of
# the note (0 = instant / hard cut). The values below are not taste: a key click is 6 ms of
# 2 kHz and MUST have a short ramp or it is a pop in the speaker; a chime gets a swinging
# 3/16 attack because that is what makes a chime sound like a chime; quindar tones keep a
# long release because the pair is meant to sound like a carrier dropping.
# Presets, as (f1, ms, f2, attack, release) tuples -- the argument order of `Event`, which is
# (f1, ms, f2, attack, release, shift). Shape and gain are voice properties, so a preset that
# wants a bell says so by choosing SH_CHIME2 for its voice.
PRESETS = {
    # name: (events, shape, unison_ratio)
    "roger_classic": ([(1200, 80, 0, 2, 2), (0, 20, 0, 0, 0), (900, 120, 0, 2, 3)], SH_SINE, 96),
    "roger_tiny":    ([(1500, 40, 0, 2, 2)], SH_SINE, 96),
    "quindar_on":    ([(2525, 250, 0, 2, 3)], SH_SINE, 96),
    "quindar_off":   ([(2475, 250, 0, 2, 3)], SH_SINE, 96),
    "chirp":         ([(900, 45, 0, 2, 2), (0, 25, 0, 0, 0), (1500, 70, 0, 2, 3)], SH_SINE, 96),
    "key_click":     ([(2000, 6, 0, 1, 1)], SH_SINE, 96),
    "key_beep":      ([(1800, 25, 0, 1, 1)], SH_SINE, 96),
    "low_battery":   ([(800, 100, 0, 2, 2), (0, 80, 0, 0, 0), (800, 100, 0, 2, 2),
                       (0, 80, 0, 0, 0), (800, 200, 0, 2, 3)], SH_TRI, 96),
    "alert_pse":     ([(1500, 100, 0, 1, 1), (0, 50, 0, 0, 0), (900, 100, 0, 1, 1),
                       (0, 50, 0, 0, 0), (1500, 100, 0, 1, 1), (0, 50, 0, 0, 0),
                       (900, 100, 0, 1, 1), (0, 50, 0, 0, 0)], SH_SINE, 96),
    "ctcss_scrape":  ([(1750, 250, 0, 2, 2)], SH_SINE, 96),   # European access burst

    # -- a chime is a chord that decays, which is one voice with a ratio, not two notes --
    "chime":         ([(1047, 120, 1047, 3, 4), (784, 200, 784, 3, 4)], SH_CHIME2, 160),

    # -- the Nokia jingle: square lead, and the bass is the same events an octave down --
    "nokia":         ([(1319, 125, 0, 1, 2), (1175, 125, 0, 1, 2), (740, 125, 0, 1, 2),
                       (831, 125, 0, 1, 2), (988, 125, 0, 1, 2), (1109, 125, 0, 1, 2),
                       (1175, 125, 0, 1, 2), (0, 125, 0, 0, 0), (740, 125, 0, 1, 2),
                       (831, 125, 0, 1, 2), (988, 125, 0, 1, 2), (1109, 125, 0, 1, 2),
                       (1175, 188, 0, 1, 2), (1319, 188, 0, 1, 2), (0, 375, 0, 0, 0)],
                      SH_SQUARE, 96),

    # -- signalling that only exists as simultaneous tones --
    "dtmf_1":        ([(697, 60, 1209, 0, 1)], SH_SINE, 96),
    "quikcall1_2plus2": ([(385, 1200, 1084, 1, 2), (0, 200, 0, 0, 0),
                          (717, 1000, 582, 1, 2)], SH_SINE, 96),
    # A bit of MDC-1200 as it actually sounds: 1200/1800 Hz sent **together** at 1200 baud, so
    # one bit is 1/1200 s = 0.83 ms and that is why `unit` has a 1/8 ms... it does not: the
    # duration counts *milliseconds*, so a bit is rounded to 1 ms and the tail is a chirp
    # rather than a bit stream. MDC belongs in a modulator, not in a chime; this preset exists
    # to be recognisable, not to be decodable.
    "mdc_chirp":     ([(1200, 1, 1800, 0, 1), (1800, 1, 1200, 0, 1),
                       (1200, 1, 1800, 0, 1), (0, 1, 0, 0, 0)], SH_SINE, 96),
}

# The CTCSS table, because every codeplug needs it and every codeplug gets it wrong by a
# tenth of a hertz somewhere. Stored as tenths of a hertz, which is the standard's own
# resolution and the reason `settings.UNITS` has a dHz unit.
CTCSS_TENTHS = [
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072, 1109,
    1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622, 1655, 1679,
    1713, 1738, 1773, 1799, 1835, 1862, 1928, 2035, 2065, 2107, 2181, 2257, 2291, 2336,
    2418, 2503, 2541,
]


class TonError(ValueError):
    pass


class Event:
    """6 bytes, exactly 48 bits. Up to **two** tones sound at once inside one event.

    Two, not three, because two is what the silicon has: a BK4819/BK4829 has exactly two
    independent tone generators, and DTMF is defined as exactly one row tone plus one column
    tone at the same instant. A third simultaneous tone exists only as a ration of the two
    generators (a musical interval set by the voice's `unison` flag), and that is where it
    belongs -- in the instrument, not in every event.
    """
    __slots__ = ("f1", "f2", "ms", "unit", "attack", "release", "shift")
    SIZE = 6

    MAX_MS = 2047          # 1 ms units
    MAX_MS_LONG = 2047 * 8  # 8 ms units

    def __init__(self, f1=0, ms=100, f2=0, attack=0, release=0, shift=0, unit=None):
        for name, v in (("f1", f1), ("f2", f2)):
            if not 0 <= int(v) <= 4095:
                raise TonError(f"{name} = {v} outside 0..4095 Hz")
        if unit is not None and not 0 <= int(unit) <= 1:
            raise TonError("unit is one bit")
        if int(ms) < 1:
            raise TonError(f"duration {ms} must be positive")
        if unit is None:                      # choose the unit that fits, and say so
            unit = 0 if int(ms) <= self.MAX_MS else 1
        if int(unit) == 0:
            if int(ms) > self.MAX_MS:
                raise TonError(f"{ms} ms does not fit 11 bits of milliseconds; "
                               f"use unit=1 (8 ms) or split the event")
        else:
            if int(ms) > self.MAX_MS_LONG:
                raise TonError(f"{ms} ms exceeds the format's {self.MAX_MS_LONG} ms ceiling")
            ms = -(-int(ms) // 8)             # round UP onto the 8 ms grid
        if not 1 <= int(ms) <= 2047:
            raise TonError(f"duration {ms} units outside 1..2047")
        if f2 and not f1:
            raise TonError("a second tone needs a first: set f1 as well")
        if not 0 <= int(attack) <= 15 or not 0 <= int(release) <= 7:
            raise TonError(f"attack {attack} must be 0..15 and release {release} 0..7")
        if int(shift) not in SHIFT_DEGREES:
            raise TonError(f"shift {shift} is not a phase angle")
        self.f1, self.f2, self.ms, self.unit = int(f1), int(f2), int(ms), int(unit)
        self.attack, self.release, self.shift = int(attack), int(release), int(shift)

    @classmethod
    def chord(cls, freqs, ms, **kw):
        """`Event.chord((697, 1209), 60)` is DTMF '1'. A third tone is refused, not rounded."""
        f = list(freqs)
        if not 1 <= len(f) <= 2:
            raise TonError(f"{len(f)} tones at once; a chip has two generators, and a third "
                           f"tone belongs in the voice's unison setting")
        return cls(f[0], ms, f[1] if len(f) > 1 else 0, **kw)

    @property
    def is_rest(self):
        return self.f1 == 0

    @property
    def duration_ms(self):
        """Milliseconds actually encoded -- 8 ms granularity when `unit` is set.

        This reports the *encoded* duration, not the requested one, so a 3,001 ms event says
        3,008 and a caller that cares can see the rounding rather than discover it on air.
        """
        return self.ms * 8 if self.unit else self.ms

    @property
    def tones(self):
        return [f for f in (self.f1, self.f2) if f]

    def pack(self):
        n = 0 if not self.f1 else (2 if self.f2 else 1)
        w = (self.f1 & 0xFFF)
        w |= (self.f2 & 0xFFF) << 12
        w |= (n & 0x3) << 24
        w |= (self.ms & 0x7FF) << 26
        w |= (self.unit & 0x1) << 37
        w |= (self.attack & 0xF) << 38
        w |= (self.release & 0x7) << 42
        w |= (self.shift & 0x7) << 45
        return w.to_bytes(self.SIZE, "little")

    @classmethod
    def unpack(cls, raw):
        if len(raw) != cls.SIZE:
            raise TonError(f"an event is {cls.SIZE} bytes, got {len(raw)}")
        w = int.from_bytes(raw, "little")
        n = (w >> 24) & 0x3
        f1 = w & 0xFFF
        f2 = (w >> 12) & 0xFFF
        if n == 0:
            f1 = f2 = 0
        elif n == 1:
            f2 = 0
        return cls(f1, (w >> 26) & 0x7FF, f2, (w >> 38) & 0xF, (w >> 42) & 0x7,
                   (w >> 45) & 0x7, (w >> 37) & 0x1)

    def __eq__(self, o):
        return (isinstance(o, Event) and
                (self.f1, self.f2, self.ms, self.unit, self.attack, self.release, self.shift)
                == (o.f1, o.f2, o.ms, o.unit, o.attack, o.release, o.shift))

    def __repr__(self):
        if self.is_rest:
            return f"rest({self.duration_ms}ms)"
        e = f" a{self.attack} r{self.release}" if (self.attack or self.release) else ""
        p = f" @{SHIFT_DEGREES[self.shift]}deg" if self.shift else ""
        return f"{'+'.join(str(f) for f in self.tones)}Hz/{self.duration_ms}ms{e}{p}"


class Voice:
    """One instrument: a role, a waveform, a level, and a sequence of chords.

    Two things a voice decides that an event cannot:

      * `unison` -- 0 means each event's `f2` is a frequency in its own right (a chord written
        out). 1 means `f2` is a **ratio** of `f1` in 1/64ths, so the whole voice transposes: set
        ratio 1.5 and every note is a fifth above, and a triad bass line is one voice instead of
        three that have to be kept in step by hand.
      * `hold` -- the last event repeats until the sequencer is told to stop. An all-call tone
        that lasts until the operator releases PTT is one event with a bit, not an eight-second
        duration written three times.
    """
    __slots__ = ("role", "shape", "gain", "unison", "ratio", "hold", "events")
    PRE = 5

    def __init__(self, role, events, shape=SH_SINE, gain=10, unison=0, ratio=96, hold=0):
        if not 0 <= int(shape) <= 7:
            raise TonError(f"shape {shape} is not a waveform")
        if not 0 <= int(gain) <= 15:
            raise TonError(f"gain {gain} outside 0..15")
        if not 0 <= int(unison) <= 1:
            raise TonError("unison is one bit")
        if not 32 <= int(ratio) <= 255:
            raise TonError(f"ratio {ratio}/64 is under a semitone or over a factor of four")
        self.role = int(role)
        self.shape, self.gain, self.unison = int(shape), int(gain), int(unison)
        self.ratio, self.hold = int(ratio), int(hold)
        self.events = [e if isinstance(e, Event) else Event(*e) for e in events]
        if not self.events:
            raise TonError("a voice with no events is not a tone")
        if len(self.events) > 127:
            raise TonError(f"{len(self.events)} events exceeds 127 in one voice")

    def pack_pre(self):
        w = (self.role & 0xFF)
        w |= (self.shape & 0x7) << 8
        w |= (self.gain & 0xF) << 11
        w |= (self.unison & 0x1) << 15
        w |= (self.ratio & 0xFF) << 16
        w |= (self.hold & 0x1) << 24
        w |= (len(self.events) & 0x7F) << 25
        return w.to_bytes(self.PRE, "little")

    @classmethod
    def unpack_pre(cls, raw, events):
        w = int.from_bytes(raw, "little")
        return cls(w & 0xFF, events, (w >> 8) & 0x7, (w >> 11) & 0xF, (w >> 15) & 0x1,
                   (w >> 16) & 0xFF, (w >> 24) & 0x1)

    def freqs(self, e):
        """The actual pair for one event, after the voice's unison ratio is applied."""
        if not e.f1:
            return []
        if not e.f2:
            return [e.f1]
        if not self.unison:
            return [e.f1, e.f2]
        return [e.f1, min(4095, (e.f1 * self.ratio) // 64)]

    @property
    def duration_ms(self):
        return sum(e.duration_ms for e in self.events)

    def __repr__(self):
        extra = f" x{self.ratio}/64" if self.unison else ""
        hold = " hold" if self.hold else ""
        return (f"<voice {ROLE_NAMES.get(self.role, self.role)} {SHAPES[self.shape]}"
                f" -{self.gain}dB{extra}{hold} {len(self.events)} events>")


class Sequence:
    """A named tone: one or more voices that start together. 16-byte header, then voices."""

    def __init__(self, role, events=None, name="", gain=10, loop=0, loop_from=0, tempo_ms=0,
                 flags=0, voices=None):
        # `role` is kept as a single-voice convenience: a Roger beep is a role and a list of
        # events, and forcing the caller to wrap that in a Voice would be noise for 90 % of
        # the sequences in the world.
        if voices is None:
            if events is None:
                raise TonError("a sequence needs events or voices")
            voices = [Voice(role, events, gain=gain)]
        if not voices:
            raise TonError("a sequence with no voices is not a tone")
        if role is None or int(role) <= 0:
            raise TonError("a sequence must have a role, so the radio can find it")
        if not 1 <= len(voices) <= 4:
            raise TonError(f"{len(voices)} voices exceeds 4; four simultaneous voices is "
                           f"already more than one operator can distinguish")
        self.role, self.name, self.gain = int(role), name, gain
        self.loop, self.loop_from, self.tempo_ms, self.flags = loop, loop_from, tempo_ms, flags
        self.voices = voices

    # -- the single-voice view, so existing callers keep working ------------------
    @property
    def events(self):
        return self.voices[0].events

    @property
    def duration_ms(self):
        return max(v.duration_ms for v in self.voices) * (self.loop or 1)

    @property
    def total_events(self):
        return sum(len(v.events) for v in self.voices)

    def to_bytes(self):
        body = b""
        for v in self.voices:
            body += v.pack_pre() + b"".join(e.pack() for e in v.events)
        nm = self.name.encode()[:16]
        meta = TONE.pack(len(self.voices), self.gain, self.loop, self.tempo_ms,
                         self.loop_from, len(nm))
        meta += nm + bytes(16 - len(nm))
        fr = F.Frame(F.NO_MAGIC, F.K_TONAL, 1, body=body, sub=meta)
        return fr.to_bytes()

    @classmethod
    def from_bytes(cls, blob):
        fr = F.Frame.parse(blob, sub=TONE.size + NAME_SPACE)
        if fr.kind != F.K_TONAL:
            raise TonError(f"not a tone: kind {fr.kind:#04x}")
        nvoices, gain, loop, tempo, loop_from, nlen = TONE.unpack_from(fr.sub)
        if not 1 <= nvoices <= 4:
            raise TonError(f"voice count {nvoices} outside 1..4")
        if nlen > 16:
            raise TonError(f"name length {nlen} exceeds 16")
        name = fr.sub[TONE.size:TONE.size + nlen].decode("utf-8", "replace")
        off = 0
        voices = []
        body = fr.body
        for _ in range(nvoices):
            if off + Voice.PRE > len(body):
                raise TonError("voice preamble runs past the body")
            w = int.from_bytes(body[off:off + Voice.PRE], "little")
            count = (w >> 25) & 0x7F   # matches Voice.pack_pre: count lives at bit 25
            off += Voice.PRE
            need = count * Event.SIZE
            if off + need > len(body):
                raise TonError(f"voice declares {count} events, body has "
                               f"{(len(body) - off) // Event.SIZE} left")
            ev = [Event.unpack(body[off + i * Event.SIZE:off + (i + 1) * Event.SIZE])
                  for i in range(count)]
            off += need
            voices.append(Voice.unpack_pre(body[off - need - Voice.PRE:off - need], ev))
        if off != len(body):
            raise TonError(f"{len(body) - off} bytes after the last voice are not accounted for")
        role = voices[0].role
        self = cls.__new__(cls)
        self.role, self.gain, self.loop, self.tempo_ms = role, gain, loop, tempo
        self.loop_from, self.flags, self.name, self.voices = loop_from, 0, name, voices
        return self

    def schedule(self):
        """(start_ms, end_ms, freqs, gain_db, shape) per event, voices merged on one timeline.

        This is the whole API a firmware needs: a deadline queue with *chord edges*, so two
        voices that start together are one entry with a list of tones and not two entries a
        scheduler has to align. A BK4819 writes TONE1 and TONE2 and is done.
        """
        out = []
        passes = (self.loop or 0) + 1
        for p in range(passes):
            base = 0
            for v in self.voices:
                start = 0 if p == 0 else self.loop_from
                t = base if p else 0
                for e in v.events[start:]:
                    out.append((t, t + e.duration_ms, v.freqs(e), -v.gain, v.shape))
                    t += e.duration_ms
            # events from different voices that share a start time are one chord edge
        out.sort(key=lambda r: r[0])
        merged = []
        for row in out:
            if merged and merged[-1][0] == row[0]:
                merged[-1] = (row[0], max(merged[-1][1], row[1]),
                              sorted(set(merged[-1][2]) | set(row[2])), row[3], row[4])
            else:
                merged.append(row)
        return merged

    def render(self, rate=8000):
        """PCM16 little-endian -- exactly what `audio.encode_clip` takes.

        Simultaneous tones are summed, not sequenced, and the sum is normalised by the number
        of tones so a three-tone chord is no louder than one tone. That is what a hardware
        dual-tone generator does with its per-tone gains, and it is what makes DTMF work: a
        decoder needs the row and column tones at comparable levels.

        **The envelope is a fraction of the event, not a fixed time.** `attack` 0 is instant
        and 1..15 is 1/16..15/16 of the event's duration; `release` 0 is a hard cut and 1..7 is
        1/8..7/8. A 6 ms key click with attack 1 ramps over 0.4 ms and a 2 s chime with attack 4
        swells over 500 ms from the same four bits.
        """
        import array, math
        total = self.duration_ms
        n_total = total * rate // 1000
        acc = [0.0] * n_total
        for v in self.voices:
            t = 0
            passes = (self.loop or 0) + 1
            for p in range(passes):
                start = 0 if p == 0 else self.loop_from
                for e in v.events[start:]:
                    n = e.duration_ms * rate // 1000
                    s0 = t * rate // 1000
                    fr = v.freqs(e)
                    if fr:
                        db = max(0, v.gain)
                        amp = 32767.0 * (10.0 ** (-db / 20.0)) / len(fr)
                        na = min(max(1, e.attack * n // 16), n // 2) if e.attack else 0
                        nr = min(max(1, e.release * n // 8), n - na) if e.release else 0
                        shift = SHIFT_DEGREES[e.shift] * math.pi / 180.0
                        phases = [math.pi] * len(fr)
                        steps = [2.0 * math.pi * f / rate for f in fr]
                        for i in range(n):
                            env = (i / na if (na and i < na) else
                                   (n - 1 - i) / nr if (nr and i >= n - nr) else 1.0)
                            if env:
                                val = 0.0
                                for k in range(len(fr)):
                                    # A reverse burst is the tone continuing from a *different*
                                    # phase, not stopping and starting: the shift is held for
                                    # every sample of the event, which is what makes the
                                    # decoder see a discontinuity in its reference and close
                                    # the audio. Applying it to sample 0 only is invisible,
                                    # because sin(pi) and sin(0) are both zero -- the slope is
                                    # the thing that differs, and the slope needs all the samples.
                                    val += math.sin(phases[k] + shift + steps[k] * i)
                                acc[s0 + i] += amp * env * val
                    t += e.duration_ms
        out = array.array("h")
        for x in acc:
            v = int(x)
            out.append(32767 if v > 32767 else -32768 if v < -32768 else v)
        return out.tobytes()

    def __repr__(self):
        return (f"<{ROLE_NAMES.get(self.role, self.role)} {self.name!r} "
                f"{len(self.voices)}v/{self.total_events}e {self.duration_ms}ms>")


def dtmf_digit(ch, ms=60, **kw):
    """The event for one DTMF digit: two tones at once, from the standard matrix.

    60 ms on and 60 ms of silence is the ITU minimum a decoder is required to accept, and it is
    what a radio should send unless a system says otherwise (some consoles require 40/40).
    """
    ch = ch.upper() if isinstance(ch, str) else chr(ch)
    if ch not in DTMF:
        raise TonError(f"{ch!r} is not a DTMF digit")
    row, col = DTMF[ch]
    return Event(row, ms, col, **kw)


def dtmf_string(digits, on_ms=60, off_ms=60, **kw):
    """A whole DTMF burst, including the inter-digit gap, as one voice's event list."""
    ev = []
    for i, d in enumerate(digits):
        if i:
            ev.append(Event(0, off_ms))
        ev.append(dtmf_digit(d, on_ms, **kw))
    return ev


def two_tone(a_hz, a_ms, b_hz, b_ms, gap_ms=0):
    """Quik-Call II (1 + 1): one tone, then another. One voice, two events -- no chord.

    The standard timing is 1 s and 3 s with no gap; the gap is 50..1000 ms on the systems that
    use one, and a decoder allows up to 2 s for the second tone to arrive before it resets.
    """
    ev = [Event(a_hz, a_ms)]
    if gap_ms:
        ev.append(Event(0, gap_ms))
    ev.append(Event(b_hz, b_ms))
    return ev


def quik_call_1(pa, pb, a_ms=1200, b_ms=1000, gap_ms=200):
    """Quik-Call I (2 + 2): **two** tones at once, then silence, then another pair."""
    return [Event.chord(pa, a_ms), Event(0, gap_ms), Event.chord(pb, b_ms)]


def preset(name, role):
    if name not in PRESETS:
        raise TonError(f"no preset named {name!r}")
    events, shape, ratio = PRESETS[name]
    v = Voice(role, [Event(*e) for e in events], shape=shape, unison=1 if
              any(e[2] for e in events) else 0, ratio=ratio)
    return Sequence(role, voices=[v], name=name)


def nearest_ctcss(tenths):
    """The nearest legal CTCSS tone. A codeplug that stores 88.6 gets 88.5, and the
    caller is told, rather than transmitting a tone no repeater will decode."""
    best = min(CTCSS_TENTHS, key=lambda c: abs(c - tenths))
    return best, best != tenths
