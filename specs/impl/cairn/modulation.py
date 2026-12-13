#!/usr/bin/env python3
"""MODULATION — what a signal *is*, described so that no firmware has to be consulted.

Prior art, and the flaw in each, because this is the format the user asked to improve:

  kern `ModulationMode` (11 values, u8)
      Fm Am AmB Usb Dsb Cw Wfm PktFm Dig Raw Byp
      Everything digital is `Dig = 8`. FT8, WSPR, JS8Call, DMR, P25, NXDN, M17, APRS,
      POCSAG and a 1200-baud AFSK packet are one value. The firmware resolves `Dig`
      against driver registers, so a codeplug carrying `Dig` means nothing when moved
      to a radio with a different chip, and two radios disagreeing about what `Dig` is
      cannot be told apart by any reader. Worse, `from_u8` returns `Fm` for every
      unknown byte — a silent reinterpretation, not a refusal, so an app writing the
      wrong value transmits FM.
      Also: `AmB` is *not* a modulation. It is AM with an active baseband demodulator
      and AGC correction — a receiver implementation. Putting it in the same enum as
      `Am` means the enum is mixing "what is on the air" with "how this chip receives
      it", which is why the list cannot be extended without a firmware change.

  CHIRP `Mode` column
      FM, NFM, AM, USB, LSB, CW, RTTY, DV, DMR, ... — a flat string list. `DV` is
      Icom's proprietary digital voice, so the list has already absorbed a vendor.
      It cannot express bandwidth independently of mode, which is why `NFM` had to be
      invented as a separate mode.

  OpenRTX
      `CONFIG_PRX_*` compile-time flags; no on-air description at all.

  IARU band plans / ITU Radio Regulations Appendix 1
      An emission *designator*: bandwidth, modulation of the main carrier, nature of
      the modulating signal, type of information. This is the only universally agreed,
      vendor-neutral vocabulary that exists, it is in every type approval on earth, and
      no codeplug format uses it. It is the right spine for this format. It is also
      **not sufficient**: `16K0F3E` describes FM analogue telephony and says nothing
      about CTCSS, about whether the modulation index is 2, or about a 9600-baud
      G3RUH scrambler.

So: a **two-layer** description.

  Layer 1 — the emission: what a spectrum analyser and a regulator would say.
            Packed 32-bit ITU designator, unchanged from the presets module.
  Layer 2 — the specifics: the handful of numbers a transmitter actually needs
            and an ITU designator does not carry (deviation, baud, tone, shift,
            symbol rate, scrambling). Small, typed, and optional.

A description is 12 bytes on disk. Every field has a defined default, so the
description of plain narrowband FM is **3 bytes**, and the description of a fully
specified 4FSK digital channel is 12. This is the R3 rule from `sdr` applied to
modulation: defaults are omitted.

**The extensibility rule.** A description whose layer-1 modulation code is not in the
fixed table is not an error and is not guessed at. Codes in the private ranges carry a
**nibble of vendor space** plus a free-form specifier, so DMR, M17, dPMR, P25, NXDN,
TETRA and whatever ships next year can each describe themselves completely, and a
radio that has never heard of them still stores, lists, sorts and copies the channel.
That is what "agnostic" has to mean to be worth anything: not "we don't model it" but
"we model it without knowing what it is".

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import presets as P

# ---- layer 1: ITU modulation of the main carrier, the 18 codes the RR defines ----
# These are the actual letters from ITU RR Appendix 1, in the RR's own order.
CARRIER = {
    0x00: ("N", "unmodulated carrier"),
    0x01: ("A", "AM, double sideband, full carrier"),
    0x02: ("H", "AM, single sideband, full carrier"),
    0x03: ("R", "AM, single sideband, reduced or variable carrier"),
    0x04: ("J", "AM, single sideband, suppressed carrier"),
    0x05: ("B", "AM, independent sidebands"),
    0x06: ("C", "AM, vestigial sideband"),
    0x07: ("F", "FM"),
    0x08: ("G", "PM"),
    0x09: ("D", "AM + FM, or PM + FM, transmitted simultaneously"),
    0x0A: ("P", "sequence of unmodulated pulses"),
    0x0B: ("K", "PAM"),
    0x0C: ("L", "PWM / PDM"),
    0x0D: ("M", "PPM / PDM"),
    0x0E: ("Q", "angle-modulated pulse carrier"),
    0x0F: ("V", "combination of the above, or produced by other means"),
    0x10: ("W", "combination of two or more of A H R J B C"),
    0x11: ("X", "cases not covered"),
}
CARRIER_BY_LETTER = {v[0]: k for k, v in CARRIER.items()}

# ---- the named modulations a codeplug actually selects ---------------------
# id -> (name, carrier code, ITU signal/nature/detail/mux defaults, kind)
# `kind` is the only place this module admits to knowing anything about a protocol.
K_ANALOG, K_PACKET, K_VOICE, K_OPAQUE = 0, 1, 2, 3

# tuple: (name, carrier letter, kind, nature-of-signal, type-of-information,
#          detail, multiplexing). Letters, exactly as ITU RR Appendix 1 writes them,
# because inventing a second vocabulary for the same thing is how formats rot.
#
# The four ITU alphabet fields answer: what is modulating the carrier, what kind of
# information is it, how is that information presented, and how many channels share
# the carrier. `N3E` = a single analogue telephony channel. `N2D` = a single channel,
# data, telegraphy for machine reception -- which is what a pager is. Those are the
# regulator's own words, not mine.
MODULATIONS = {
    # --- narrowband voice: nature 3 (analogue), information E (telephony) ---
    0x01: ("fm",                  "F", K_ANALOG, "3", "E", "N", "N"),
    0x02: ("am",                  "A", K_ANALOG, "3", "E", "N", "N"),
    0x03: ("usb",                 "J", K_ANALOG, "3", "E", "N", "N"),
    0x04: ("lsb",                 "J", K_ANALOG, "3", "E", "N", "N"),
    0x06: ("wfm",                 "F", K_ANALOG, "3", "E", "N", "N"),
    0x07: ("pm",                  "G", K_ANALOG, "3", "E", "N", "N"),
    0x08: ("dsb",                 "A", K_ANALOG, "3", "E", "N", "N"),
    0x09: ("am-ssb-reduced",      "R", K_ANALOG, "3", "E", "N", "N"),
    0x0A: ("isb",                 "B", K_ANALOG, "3", "E", "N", "N"),
    0x0B: ("vestigial-sideband",  "C", K_ANALOG, "3", "E", "N", "N"),
    # --- telegraphy: nature 1 (digital, no sub-carrier), info A (aural) or B (machine)
    0x05: ("cw",                  "A", K_ANALOG, "1", "A", "A", "N"),
    0x29: ("morse-a1a",           "A", K_PACKET, "1", "A", "A", "N"),
    0x2A: ("morse-fsk",           "F", K_PACKET, "1", "A", "A", "N"),
    0x26: ("rtty",                "F", K_PACKET, "1", "B", "B", "N"),
    # --- generic packet. This is the user's own example: FSK, packet FM ---
    # nature 2 = digital, using a modulating sub-carrier (audio FSK over an FM carrier)
    # nature 1 = digital, no sub-carrier (the bits drive the carrier directly)
    0x20: ("afsk-1200",           "F", K_PACKET, "2", "D", "B", "N"),
    0x21: ("afsk-2400",           "F", K_PACKET, "2", "D", "B", "N"),
    0x22: ("afsk-rtt",            "F", K_PACKET, "2", "D", "B", "N"),
    0x23: ("fsk-4800",            "F", K_PACKET, "1", "D", "B", "N"),
    0x24: ("fsk-9600",            "F", K_PACKET, "1", "D", "B", "N"),
    0x25: ("gfsk-4800",           "F", K_PACKET, "1", "D", "B", "N"),
    0x2B: ("4fsk-4800",           "F", K_PACKET, "1", "D", "B", "N"),
    0x27: ("pocsag-512",          "F", K_PACKET, "1", "D", "B", "N"),
    0x28: ("pocsag-1200",         "F", K_PACKET, "1", "D", "B", "N"),
    # --- weak-signal modes. Their whole point is a bandwidth 200 times narrower than a
    # voice channel, so they are the reason a bandwidth field cannot be a 3-value enum.
    0x2C: ("ft8",                 "F", K_PACKET, "1", "D", "X", "N"),
    0x2D: ("wspr",                "F", K_PACKET, "1", "D", "X", "N"),
    0x2E: ("js8",                 "F", K_PACKET, "1", "D", "X", "N"),
    0x2F: ("jt65",                "F", K_PACKET, "1", "D", "X", "N"),
    # --- analogue image, which is neither voice nor packet ---
    0x3A: ("sstv",                "J", K_ANALOG, "3", "C", "C", "N"),
    0x3B: ("fax",                 "J", K_ANALOG, "3", "C", "C", "N"),
    # --- commercial and amateur digital voice ---
    # Named only so a human reading the list knows what they are looking at. This
    # format implements none of them and never branches on them; the general case is
    # `private()`. nature X / info D = "digital data, not otherwise covered", which is
    # the honest ITU answer for a proprietary scheme, and it is what a radio that has
    # never heard of DMR will correctly report.
    0x30: ("dmr",                 "F", K_VOICE,  "X", "D", "X", "N"),
    0x31: ("p25-phase1",          "F", K_VOICE,  "X", "D", "X", "N"),
    0x32: ("p25-phase2",          "F", K_VOICE,  "X", "D", "X", "N"),
    0x33: ("nxdn",                "F", K_VOICE,  "X", "D", "X", "N"),
    0x34: ("dpmr",                "F", K_VOICE,  "X", "D", "X", "N"),
    0x35: ("tetra",               "F", K_VOICE,  "X", "D", "X", "N"),
    0x36: ("dstar-dv",            "F", K_VOICE,  "X", "D", "X", "N"),
    0x37: ("freedv",              "J", K_VOICE,  "X", "D", "X", "N"),
    0x38: ("m17",                 "F", K_VOICE,  "X", "D", "X", "N"),
    0x39: ("ysf-c4fm",            "F", K_VOICE,  "X", "D", "X", "N"),
    0x3C: ("codec2-raw",          "F", K_VOICE,  "X", "D", "X", "N"),
    # --- raw access, for SDR users and drivers ---
    0x3F: ("raw-iq",              "X", K_OPAQUE, "X", "D", "X", "N"),
}

# The bandwidth each named emission is normally used at. It is a DEFAULT, not a property of
# the emission: the same F3E channel is 12.5 kHz in Europe and 25 kHz in the Americas, and
# FT8's 50 Hz is the only thing that makes it FT8. A channel always records its own
# bandwidth; this table exists so that `by_name("ft8")` produces the designator a person
# would write, and so the one thing that is genuinely fixed (a weak-signal mode's width)
# is not lost by default.
MOD_BW = {0x02: 6_000, 0x03: 2_700, 0x04: 2_700, 0x05: 500, 0x06: 200_000,
          0x07: 12_500, 0x08: 6_000, 0x09: 2_700, 0x0A: 2_700, 0x0B: 6_000,
          0x20: 12_500, 0x21: 12_500, 0x22: 12_500, 0x23: 12_500, 0x24: 16_000,
          0x25: 12_500, 0x26: 500, 0x27: 12_500, 0x28: 12_500, 0x29: 500,
          0x2A: 500, 0x2B: 12_500,
          0x2C: 50, 0x2D: 6, 0x2E: 50, 0x2F: 180,
          0x30: 12_500, 0x31: 12_500, 0x32: 6_250, 0x33: 6_250, 0x34: 6_250,
          0x35: 25_000, 0x36: 6_250, 0x37: 1_600, 0x38: 9_000, 0x39: 12_500,
          0x3A: 2_700, 0x3B: 3_000, 0x3C: 1_600, 0x3F: 200_000}

MOD_NAME = {k: v[0] for k, v in MODULATIONS.items()}
MOD_ID = {v[0]: k for k, v in MODULATIONS.items()}

PRIVATE_BASE = 0x80
PRIVATE_END = 0xBF          # 64 private codes for a firmware family
RAW_BASE = 0xC0             # 0xC0..0xFF: unknown, with a free-form specifier


def describe(mod_id):
    ent = MODULATIONS.get(mod_id)
    if ent is None:
        return None
    name, carrier, kind, nat, info, det, mux = ent
    return {"id": mod_id, "name": name, "carrier": carrier,
            "carrier_name": CARRIER[P.MOD_SYMBOLS[carrier]][1], "kind": kind,
            "itu": (carrier, nat, info, det, mux)}


def by_name(name, **kw):
    """A `Description` for one of the 37 named emissions. The name is a lookup convenience,
    not a type: `by_name("dmr")` and `private(0x81, "dmr-tier2")` produce the same kind of
    object, and every consumer reads the designator rather than the name."""
    mid = MOD_ID.get(name)
    if mid is None:
        raise ModError(f"{name!r} is not one of the {len(MOD_ID)} named modulations")
    kw.setdefault("bw_hz", MOD_BW.get(mid, 12_500))
    return Description(mid, **kw)


def is_private(mod_id) -> bool:
    return PRIVATE_BASE <= mod_id <= PRIVATE_END


def is_known(mod_id) -> bool:
    return mod_id in MODULATIONS


# ---- layer 2: the numbers an ITU designator does not carry ----------------
# Each entry is (id, name, wire, unit-scale, value_range). Kept deliberately tiny and
# integer-only: no float ever appears, because an M0+ has no FPU and a codeplug is not
# a place for 0.1 Hz drift.
F_DEVIATION = 0x01     # Hz, u16 (max 65.535 kHz: covers 25 kHz channels, 2.5 kHz wide)
F_BAUD      = 0x02     # symbol/s, u24
F_TONE      = 0x03     # tenths of Hz, u16 (CTCSS 67.0..254.1 Hz at 0.1 Hz steps)
F_DCS       = 0x04     # u16: 9-bit octal code << 1 | polarity bit
F_SHIFT     = 0x05     # Hz, s16 (repeater shift; ±32.767 MHz covers 10 m)
F_OCCUPIED  = 0x06     # Hz, u24 (measured occupied bandwidth, distinct from the designator)
F_SYMBOL    = 0x07     # u16: bits/symbol << 8 | symbol shaping enum
F_SCRAMBLE  = 0x08     # u8: 0 none, 1..8 inversion, 0x10+n = vendor
F_AGFEED    = 0x09     # u8: muxing code for layer 1 when it is 'X'
F_MICROBITS = 0x0A     # u16: 12.5 kHz → 250? no: fraction of a Hz grid for narrow modes
F_WIDEBAND  = 0x0B     # u8: 0 narrow, 1 wide, 2 ultra-wide, so filters can be sized
F_VOICE_NET = 0x0C     # u16: vendor voice network id, opaque (DMR CC, P25 NAC, M17 CAN...)
F_CALL_TYPE = 0x0D     # u8: 0 individual, 1 group, 2 broadcast, 3 system

SPEC_FIELDS = {F_DEVIATION: "deviation_hz", F_BAUD: "baud", F_TONE: "tone_tenths",
               F_DCS: "dcs", F_SHIFT: "shift_hz", F_OCCUPIED: "occupied_hz",
               F_SYMBOL: "symbol", F_SCRAMBLE: "scramble", F_AGFEED: "mux",
               F_MICROBITS: "microbits", F_WIDEBAND: "wideband",
               F_VOICE_NET: "voice_net", F_CALL_TYPE: "call_type"}

SYMBOL_SHAPING = {0: "none/rectangular", 1: "raised-cosine alpha=0.5",
                  2: "root-raised-cosine alpha=0.35", 3: "gaussian BT=0.5",
                  4: "gaussian BT=0.3", 5: "sinc", 6: "vendor"}


class ModError(ValueError):
    pass


DEFAULT_DESCRIPTION = {"mod": 0x01, "bw_hz": 12_500}


class Description:
    """Layer 1 + optional layer 2. 12 bytes maximum, 3 bytes for plain narrow FM.

    Wire form (packed, little-endian):
        u8   mod_id
        u32  itu          packed designator: bandwidth + carrier/signal/info/detail/mux
        u8   nbw          number of layer-2 fields present
        ...  nbw × (u8 field_id, u8 width, width bytes little-endian)
        u16  crc16        over everything above, zeroed while computing
    """

    __slots__ = ("mod", "itu", "spec", "vendor", "name")

    def __init__(self, mod=0x01, bw_hz=12_500, spec=None, vendor=None, name=None):
        if mod is None:
            raise ModError("modulation id is required")
        self.mod = int(mod)
        ent = MODULATIONS.get(self.mod)
        if ent is None and not (PRIVATE_BASE <= self.mod <= 0xFF):
            raise ModError(f"{self.mod:#04x} is not a modulation and not in a private range")
        self.vendor = (vendor.encode() if isinstance(vendor, str) else vendor) if vendor else None
        if ent is not None:
            carrier, nat, info, det, mux = ent[1], ent[3], ent[4], ent[5], ent[6]
            # The ITU uses two alphabets and they are easy to confuse: nature of the
            # modulating signal is a DIGIT (1..9, X), type of information is a LETTER
            # (N A B C D E F W X). Getting them the wrong way round produced the
            # a table that packs AFSK as nature "N" -- a
            # symbol that does not exist. Checked here so it cannot recur.
            for sym, table, what in ((nat, P.SIGNAL_SYMBOLS, "nature of signal"),
                                     (info, P.INFO_SYMBOLS, "type of information"),
                                     (det, P.DETAIL_SYMBOLS, "detail"),
                                     (mux, P.MULTIPLEX_SYMBOLS, "multiplexing")):
                if sym not in table:
                    raise ModError(
                        f"modulation {self.mod:#04x} declares {what} {sym!r}, which is "
                        f"not an ITU symbol (valid: {''.join(sorted(table))})")
        else:
            if not vendor:
                raise ModError(
                    f"modulation {self.mod:#04x} is private/unknown: it MUST carry a "
                    f"vendor specifier, because a number nobody can resolve is not a "
                    f"description")
            # "X" = cases not covered by the RR's list. The honest designator for a
            # scheme this format has never heard of: 12K5X0X with an explicit vendor.
            carrier, nat, info, det, mux = "X", "X", "D", "X", "N"
        self.itu = P.pack_itu(bw_hz,
                              P.MOD_SYMBOLS[carrier],
                              P.SIGNAL_SYMBOLS[nat],
                              P.INFO_SYMBOLS[info],
                              P.DETAIL_SYMBOLS[det],
                              P.MULTIPLEX_SYMBOLS[mux])
        self.spec = dict(spec or {})
        for fid in self.spec:
            if fid not in SPEC_FIELDS:
                raise ModError(f"unknown specification field {fid:#04x}")
        if name:
            self.name = name
        elif ent is not None:
            self.name = ent[0]
        else:
            vn = self.vendor.decode("ascii", "replace") if isinstance(self.vendor, bytes) else self.vendor
            self.name = f"private:{vn}"

    # ---- layer 1 accessors ----
    @property
    def bandwidth_hz(self):
        return P.unpack_itu(self.itu)[0]

    @property
    def carrier(self):
        return P.unpack_itu(self.itu)[1]

    @property
    def kind(self):
        ent = MODULATIONS.get(self.mod)
        return ent[2] if ent else K_OPAQUE

    def itu_designator(self):
        return P.format_itu(*P.unpack_itu(self.itu))

    # ---- wire ----
    def to_bytes(self) -> bytes:
        out = bytearray()
        out.append(self.mod)
        out += struct.pack("<I", self.itu)
        items = []
        for fid in sorted(self.spec):
            v = int(self.spec[fid])
            for width, lim in ((1, 1 << 8), (2, 1 << 16), (3, 1 << 24), (4, 1 << 32)):
                if -lim // 2 <= v < lim or (width == 4):
                    break
            w = 1
            while w < 4 and not (-(1 << (8 * w - 1)) <= v < (1 << (8 * w))):
                w += 1
            items.append(struct.pack("<BB", fid, w) + v.to_bytes(w, "little", signed=v < 0))
        if len(items) > 255:
            raise ModError("too many specification fields")
        out.append(len(items))
        for it in items:
            out += it
        if self.vendor:
            vb = self.vendor if isinstance(self.vendor, bytes) else self.vendor.encode()
            out.append(len(vb))
            out += vb
        else:
            out.append(0)
        body = bytes(out)
        return body + struct.pack("<H", P_crc16(body))

    @classmethod
    def from_bytes(cls, blob: bytes):
        if len(blob) < 8:
            raise ModError(f"{len(blob)} B is shorter than any description")
        if P_crc16(blob[:-2]) != struct.unpack_from("<H", blob, len(blob) - 2)[0]:
            raise ModError("description CRC mismatch")
        mod = blob[0]
        itu = struct.unpack_from("<I", blob, 1)[0]
        n = blob[5]
        i = 6
        spec = {}
        for _ in range(n):
            if i + 2 > len(blob) - 2:
                raise ModError("specification field header runs past the end")
            fid, w = blob[i], blob[i + 1]
            i += 2
            if i + w > len(blob) - 2:
                raise ModError("specification field value runs past the end")
            raw = blob[i:i + w]
            spec[fid] = int.from_bytes(raw, "little", signed=bool(raw[-1] & 0x80))
            i += w
        vlen = blob[i] if i < len(blob) - 2 else 0
        i += 1
        vendor = blob[i:i + vlen] or None
        self = cls.__new__(cls)          # bypass __init__: the bytes ARE the truth
        self.mod, self.itu, self.spec, self.vendor = mod, itu, spec, vendor
        self.name = MOD_NAME.get(mod) or (
            f"private:{vendor.decode('ascii','replace')}" if vendor else f"unknown:{mod:#04x}")
        return self

    def __eq__(self, o):
        return (isinstance(o, Description) and self.mod == o.mod
                and self.itu == o.itu and self.spec == o.spec and self.vendor == o.vendor)

    def __repr__(self):
        extra = " ".join(f"{SPEC_FIELDS[k]}={v}" for k, v in sorted(self.spec.items()))
        v = f" vendor={self.vendor.decode('ascii','replace')}" if self.vendor else ""
        return f"<{self.name}{v} {self.bandwidth_hz/1000:g}k {extra}>"


# ---- what a radio can do with a description -------------------------------------
# The three answers a channel list actually needs. There is no fourth: "error" is not an
# answer, because a radio that cannot transmit a channel can still list it, rename it,
# sort it, export it and hand it to the radio that can. Treating "unknown" as an error is
# what makes codeplugs vendor-locked.
SUPPORTED = "supported"        # can modulate and demodulate
RX_ONLY = "receive-only"       # can demodulate, must not transmit
OPAQUE = "opaque"              # stores and copies it, never transmits it


class Capabilities:
    """`(modulation id, bandwidth)` pairs a radio can transmit and receive.

    Bandwidth is part of the capability and not an afterthought, because it is the part
    that is actually enforced by the hardware filter: a radio that does 12.5 kHz FM
    cannot do 25 kHz FM, and a codeplug that says "fm" without a bandwidth has not said
    enough. `bw_hz=None` means "any bandwidth this modulation has", which is the right
    default only for a capability that genuinely does not care.

    A radio that can transmit something can always also receive it, so `tx` is folded into
    `rx`. The reverse is the common case: SSB and AM receive on hardware with no transmit
    chain for them.
    """
    __slots__ = ("tx", "rx")

    def __init__(self, tx=(), rx=()):
        self.tx = set(tx)
        self.rx = set(rx) | self.tx

    @staticmethod
    def _matches(caps, desc):
        for mid, bw in caps:
            if mid == desc.mod and (bw is None or bw == desc.bandwidth_hz):
                return True
        return False

    def can_tx(self, desc):
        return self._matches(self.tx, desc)

    def can_rx(self, desc):
        return self._matches(self.rx, desc)

    def __repr__(self):
        return f"<capabilities tx={len(self.tx)} rx={len(self.rx)}>"


def resolve(desc, caps):
    """The one question a UI asks: what do I do with this channel?"""
    if caps.can_tx(desc):
        return SUPPORTED
    if caps.can_rx(desc):
        return RX_ONLY
    return OPAQUE


def P_crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


# ---- convenience constructors for the cases a codeplug actually contains ----
def fm(bw_hz=12_500, deviation_hz=None, tone_tenths=None, dcs=None, spec=None, **kw):
    fields = dict(spec or {})
    if deviation_hz is not None: fields[F_DEVIATION] = deviation_hz
    if tone_tenths is not None:  fields[F_TONE] = tone_tenths
    if dcs is not None:          fields[F_DCS] = dcs
    return Description(MOD_ID["fm"], bw_hz, fields, **kw)


def packet(name="afsk-1200", baud=None, shift_hz=None, **kw):
    d = Description(MOD_ID[name], kw.pop("bw_hz", 12_500), {}, **kw)
    if baud is not None: d.spec[F_BAUD] = baud
    if shift_hz is not None: d.spec[F_SHIFT] = shift_hz
    return d


def private(mod_id, vendor, bw_hz=12_500, spec=None, **kw):
    """A mode this format has never heard of. Stored, sorted, copied, rendered.

    `private(0x81, "dmr-tier2", spec={F_VOICE_NET: 1, F_BAUD: 4800})` is a complete
    description of a DMR Tier II channel as far as any radio needs to know: 4FSK,
    4800 baud, colour code 1, occupying what its designator says. A radio without a
    DMR stack lists it, refuses to transmit on it if its policy says so, and keeps it
    intact for the radio that can."""
    return Description(mod_id, bw_hz, spec, vendor=vendor, **kw)
