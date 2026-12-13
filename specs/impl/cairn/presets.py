#!/usr/bin/env python3
"""Presets: protocol-agnostic modulation descriptions (spec §6).

The hard constraint: the codeplug must NOT know what DMR, P25, NXDN or M17 are.
It must be able to *name* a modulation in a way that any firmware, of any vintage,
in any country, can resolve -- and it must let a firmware carry its own private
modulations without anyone else needing to understand them.

Three layers, each solving a different problem:

  L1  ITU emission designator. A worldwide, 70-year-old, regulator-recognised
      string like "16K0F3E". It says necessary bandwidth, modulation of the main
      carrier, nature of the modulating signal, and type of information. It is
      *the* vendor-neutral way to describe a transmission, and it is already in
      every commercial radio's type approval paperwork. We pack it into 4 bytes.

  L2  Preset parameters. Deviation, tone, baud, shift, occupied bandwidth -- the
      numbers a driver actually needs, in a fixed generic layout.

  L3  Opaque vendor slot. mode_id >= 0x80 means "ask the firmware". The codeplug
      stores the numeric id and, if needed, a reference into the extension table.
      Nothing else in the format ever branches on it.

The result: a CHIRP-style generic preset list that also accommodates every
commercial digital mode without the format ever learning their names.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

# ---------------------------------------------------------------- L1: ITU
# ITU-R Appendix 1. First symbol: type of modulation of the main carrier.
MOD_SYMBOLS = {
    "N": 0, "A": 1, "H": 2, "R": 3, "J": 4, "B": 5, "C": 6, "F": 7,
    "G": 8, "D": 9, "P": 10, "K": 11, "L": 12, "M": 13, "Q": 14, "V": 15,
    "W": 16, "X": 17,
}
MOD_NAMES = {
    0: "unmodulated carrier", 1: "AM (DSB)", 2: "SSB full carrier",
    3: "SSB reduced carrier", 4: "SSB suppressed carrier", 5: "independent sidebands",
    6: "vestigial sideband", 7: "FM", 8: "PM", 9: "AM+angle",
    10: "pulse", 11: "pulse ASK", 12: "pulse FSK", 13: "pulse PSK",
    14: "pulse combined", 15: "pulse modulation", 16: "cases not covered",
    17: "cases not covered",
}
# Second symbol: nature of the modulating signal.
SIGNAL_SYMBOLS = {"0": 0, "1": 1, "2": 2, "3": 3, "7": 4, "8": 5, "9": 6, "X": 7}
SIGNAL_NAMES = {
    0: "none", 1: "single channel digital, no subcarrier",
    2: "single channel digital, with subcarrier",
    3: "single channel analogue", 4: "multi channel digital",
    5: "multi channel analogue", 6: "composite", 7: "other",
}
# Third symbol: type of information.
INFO_SYMBOLS = {"N": 0, "A": 1, "B": 2, "C": 3, "D": 4, "E": 5, "F": 6, "W": 7}
INFO_NAMES = {
    0: "no information", 1: "telegraphy, aural", 2: "telegraphy, automatic",
    3: "facsimile", 4: "data, telemetry, telecommand",
    5: "telephony (voice)", 6: "video", 7: "combination",
}
# Fourth symbol: details of signal(s). Fifth: multiplexing. Both optional.
DETAIL_SYMBOLS = {"N": 0, "A": 1, "B": 2, "C": 3, "D": 4, "E": 5, "F": 6, "G": 7,
                  "H": 8, "J": 9, "K": 10, "L": 11, "M": 12, "W": 13, "X": 14}
MULTIPLEX_SYMBOLS = {"N": 0, "C": 1, "F": 2, "T": 3, "W": 4, "X": 5}   # 6 values, 3 bits


class ItuError(ValueError):
    pass


_BW_UNITS = ((3, 10**9), (2, 10**6), (1, 10**3), (0, 1))


def _bw_to_field(bw: int):
    """Hz -> (mantissa 0..999, unit 0..3, decimals 0..2, exact).

    The ITU field carries exactly three significant digits, so this performs
    the standard's own quantisation: 16000 Hz is 16.0 kHz is mantissa 160 with
    one decimal, rendered "16K0". `exact` distinguishes a faithful
    representation from a rounding, so callers can keep the precise value in
    the generic parameters and not pretend the designator captured it.
    """
    if bw <= 0:
        raise ItuError("bandwidth must be positive")
    for u, scale in _BW_UNITS:
        if bw < scale:
            continue
        if bw >= 100 * scale:
            m, dec = (bw + scale // 2) // scale, 0
        elif bw >= 10 * scale:
            m, dec = (bw * 10 + scale // 2) // scale, 1
        else:
            m, dec = (bw * 100 + scale // 2) // scale, 2
        if m >= 1000:
            continue
        return m, u, dec, (m * scale == bw * (10 ** dec))
    raise ItuError(f"bandwidth {bw} Hz is below the 3-digit field")


def parse_itu(designator: str):
    """Parse "16K0F3E" -> (bandwidth_hz, mod, signal, info, detail, mux).

    The bandwidth field is exactly 4 characters: three digits and one unit
    letter, where **the letter occupies the position of the decimal point**.
    So "16K0" is 16.0 kHz, "8K50" is 8.50 kHz, "500H" is 500 Hz, "1M50" is
    1.50 MHz, "200K" is 200 kHz. The first character may never be '0'.
    """
    d = designator.strip().upper()
    if len(d) < 7:
        raise ItuError(f"{designator!r} is shorter than a full designator (7 chars)")
    bw_s, rest = d[:4], d[4:]

    letter_at = -1
    for i, ch in enumerate(bw_s):
        if ch in "H K M G".replace(" ", ""):
            letter_at = i
            break
    if letter_at < 0:
        raise ItuError(f"{designator!r}: no unit letter (H/K/M/G) in the bandwidth field")
    if letter_at > 3:
        raise ItuError(f"{designator!r}: only 3 digits fit before the unit letter")

    unit = bw_s[letter_at]
    digits = bw_s[:letter_at] + bw_s[letter_at + 1:]      # 3 digits
    if not digits.isdigit():
        raise ItuError(f"{designator!r}: bandwidth must be digits with one unit letter")
    if digits[0] == "0":
        raise ItuError(f"{designator!r}: first bandwidth digit may not be 0")

    scale = {"H": 1, "K": 1000, "M": 1000000, "G": 1000000000}[unit]
    # the integer has 3 digits; the decimal point sits after `letter_at` of them
    decimals = 3 - letter_at
    hz = int(digits) * scale
    for _ in range(decimals):
        if hz % 10:
            raise ItuError(f"{designator!r}: bandwidth is not a whole number of Hz")
        hz //= 10

    if rest[0] not in MOD_SYMBOLS:
        raise ItuError(f"{designator!r}: unknown modulation symbol {rest[0]!r}")
    if rest[1] not in SIGNAL_SYMBOLS:
        raise ItuError(f"{designator!r}: unknown signal symbol {rest[1]!r}")
    if rest[2] not in INFO_SYMBOLS:
        raise ItuError(f"{designator!r}: unknown information symbol {rest[2]!r}")
    detail = DETAIL_SYMBOLS.get(rest[3], 0) if len(rest) > 3 else 0
    mux = MULTIPLEX_SYMBOLS.get(rest[4], 0) if len(rest) > 4 else 0
    return (hz, MOD_SYMBOLS[rest[0]], SIGNAL_SYMBOLS[rest[1]],
            INFO_SYMBOLS[rest[2]], detail, mux)


def format_itu(bw: int, mod: int, signal: int, info: int,
               detail: int = 0, mux: int = 0) -> str:
    """Inverse of parse_itu over the same 3-significant-digit grid."""
    m, u, dec, _exact = _bw_to_field(bw)
    digits = f"{m:03d}"
    letter_at = 3 - dec
    body = digits[:letter_at] + "HKMG"[u] + digits[letter_at:]
    assert len(body) == 4, body

    rev_mod = {v: k for k, v in MOD_SYMBOLS.items()}
    rev_sig = {v: k for k, v in SIGNAL_SYMBOLS.items()}
    rev_inf = {v: k for k, v in INFO_SYMBOLS.items()}
    out = body + rev_mod[mod] + rev_sig[signal] + rev_inf[info]
    if detail or mux:
        rev_det = {v: k for k, v in DETAIL_SYMBOLS.items()}
        out += rev_det.get(detail, "X")
        if mux:
            rev_mux = {v: k for k, v in MULTIPLEX_SYMBOLS.items()}
            out += rev_mux.get(mux, "X")
    return out


def pack_itu(bw: int, mod: int, signal: int, info: int, detail: int = 0, mux: int = 0) -> int:
    """Pack an emission designator into exactly 4 bytes, losslessly.

      bits  0..9   bandwidth mantissa, 100..999 (three digits, ITU's own field)
      bits 10..11  bandwidth unit: 0 Hz, 1 kHz, 2 MHz, 3 GHz
      bits 12..13  decimal places: 0, 1 or 2 (where the unit letter sits)
      bits 14..18  modulation of the main carrier (5 bits, 0..17)
      bits 19..21  nature of the modulating signal (3 bits)
      bits 22..24  type of information (3 bits)
      bits 25..28  details of signal (4 bits)
      bits 29..31  multiplexing (3 bits, 6 values defined)

    The decimal-place count is stored rather than derived, because it cannot be
    derived: mantissa 160 with 0 decimals is "160K" (160 kHz) and with 1 decimal
    is "16K0" (16.0 kHz). Inferring it from the mantissa's
    magnitude and silently multiplied every bandwidth by ten. Storing 2 bits is
    the difference between a format that round-trips and one that lies.
    """
    m, u, dec, _exact = _bw_to_field(bw)
    if mod > 0x1F or signal > 0x07 or info > 0x07 or detail > 0x0F or mux > 0x07:
        raise ItuError("an emission symbol is out of range")
    return (m | (u << 10) | (dec << 12) | (mod << 14)
            | (signal << 19) | (info << 22) | (detail << 25) | (mux << 29))


def unpack_itu(v: int):
    """-> (bandwidth_hz, mod, signal, info, detail, mux)."""
    m = v & 0x3FF
    u = (v >> 10) & 0x03
    dec = (v >> 12) & 0x03
    scale = (1, 1000, 1000000, 1000000000)[u]
    bw = m * scale // (10 ** dec)
    return (bw, (v >> 14) & 0x1F, (v >> 19) & 0x07, (v >> 22) & 0x07,
            (v >> 25) & 0x0F, (v >> 29) & 0x07)


def itu_exact(bw: int) -> bool:
    """Whether a bandwidth survives the ITU 3-digit field without rounding."""
    return _bw_to_field(bw)[3]


# ---------------------------------------------------------------- L2: presets
KIND_ANALOG = 0
KIND_PACKET = 1
KIND_OPAQUE = 2      # a firmware's own digital mode; the codeplug never looks inside

# Carrier / framing parameters a driver actually needs.
PARAM = {
    "deviation_hz":   0,   # peak deviation, FM/PM
    "tone_hz10":      1,   # CTCSS in tenths of Hz, 0 = none
    "dcs_code":       2,   # 0 = none
    "baud":           3,   # symbol rate, 0 = n/a
    "shift_hz":       4,   # repeater offset, signed
    "occupied_hz":    5,   # measured/regulatory occupied bandwidth
    "agc":            6,   # 0 auto, 1 off, 2 slow, 3 fast
    "fec":            7,   # 0 none, 1 hamming, 2 golay, 3 rs, 4 ldpc, 5 conv
    "interleave":     8,   # 0 none
    "preamble_ms":    9,
}


class Preset:
    """One row of the generic preset table. 32 bytes on disk."""
    __slots__ = ("id", "kind", "emission", "params", "name", "itu", "source")

    def __init__(self, id, kind, emission, params=None, name="", itu=None, source=""):
        self.id, self.kind, self.emission = id, kind, emission
        self.params = params or {}
        self.name, self.itu, self.source = name, itu, source

    def designator(self):
        if self.itu:
            return self.itu
        return format_itu(*unpack_itu(self.emission)[:4])

    def pack(self) -> bytes:
        p = [0] * 10
        for k, i in PARAM.items():
            p[i] = int(self.params.get(k, 0))
        b = struct.pack("<BBIIiihhBBH", self.id, self.kind, self.emission,
                        p[0] | (p[1] << 16), p[2], p[4], p[5], p[9],
                        p[6], (p[7] & 0x0F) | (p[8] << 4), p[3])
        assert len(b) == 32, len(b)
        return b

    def __repr__(self):
        return (f"<preset {self.id:3} {self.name:<22} {self.designator():<8} "
                f"{'analog' if self.kind == 0 else 'packet' if self.kind == 1 else 'opaque'}>")


# The generic preset table. Chosen so that every entry is describable by an ITU
# designator, and so that the set is useful to CHIRP-class radios as well as to
# a 2 MB SDR. No commercial digital mode appears here by name -- by design.
# (params are illustrative defaults; a driver may override at apply time)
def default_presets() -> list[Preset]:
    out = []

    def add(id, kind, bw, mod, sig, inf, name, **params):
        itu = format_itu(bw, mod, sig, inf)
        out.append(Preset(id, kind, pack_itu(bw, mod, sig, inf),
                          params=dict(params, occupied_hz=bw), name=name, itu=itu))

    # --- analogue narrowband voice, the backbone of the hobby -------------
    add(0x01, KIND_ANALOG, 16000, 7, 3, 5, "FM 16K0 wide",  deviation_hz=5000)
    add(0x02, KIND_ANALOG, 11200, 7, 3, 5, "FM 11K2 narrow", deviation_hz=2500)
    add(0x03, KIND_ANALOG,  6000, 7, 3, 5, "FM 6K0 extra-narrow", deviation_hz=1500)
    add(0x04, KIND_ANALOG,  8000, 7, 3, 5, "FM 8K0",         deviation_hz=2000)
    add(0x05, KIND_ANALOG, 16000, 8, 3, 5, "PM 16K0",        deviation_hz=5000)
    # --- amplitude family -------------------------------------------------
    add(0x06, KIND_ANALOG,  6000, 1, 3, 5, "AM 6K0",         deviation_hz=0)
    add(0x07, KIND_ANALOG,  2700, 4, 3, 5, "SSB 2K70 USB",   passband="usb")
    add(0x08, KIND_ANALOG,  2700, 4, 3, 5, "SSB 2K70 LSB",   passband="lsb")
    add(0x09, KIND_ANALOG,  2400, 4, 3, 5, "SSB 2K40 narrow", passband="usb")
    add(0x0A, KIND_ANALOG,   500, 1, 1, 1, "CW 500H",        passband_bw=500)
    # --- packet / data: the generic layer CHIRP-Class radios understand ---
    add(0x10, KIND_PACKET,  12500, 7, 1, 4, "AFSK 1200 packet", baud=1200, deviation_hz=3000, fec=0)
    add(0x11, KIND_PACKET,  12500, 7, 1, 4, "FSK 9600 packet",  baud=9600, deviation_hz=2400, fec=0)
    add(0x12, KIND_PACKET,  12500, 7, 1, 4, "GFSK 4800",        baud=4800, deviation_hz=2400, fec=5)
    add(0x13, KIND_PACKET,  12500, 7, 1, 4, "AFSK 1200 APRS",   baud=1200, deviation_hz=3000)
    add(0x14, KIND_PACKET,  12500, 7, 1, 4, "4FSK 4800",        baud=4800, deviation_hz=1944)
    add(0x15, KIND_PACKET,  6000, 7, 1, 4, "FSK 4800 narrow",   baud=4800, deviation_hz=1200)
    add(0x16, KIND_PACKET,  12500, 7, 2, 4, "AFSK 2400 subcarrier", baud=2400, deviation_hz=2500)
    add(0x17, KIND_PACKET,  12500, 7, 1, 2, "POCSAG 1200",      baud=1200, deviation_hz=4500)
    add(0x18, KIND_PACKET,  12500, 7, 1, 2, "POCSAG 512",       baud=512,  deviation_hz=4500)
    return out


def opaque_preset(id, emission_itu, name, params=None):
    """A firmware's private mode. The codeplug stores the id; the firmware resolves it."""
    bw, mod, sig, inf, det, mux = parse_itu(emission_itu)
    return Preset(id, KIND_OPAQUE, pack_itu(bw, mod, sig, inf, det, mux),
                  params=params or {}, name=name, itu=emission_itu)


def find(presets, pid):
    for p in presets:
        if p.id == pid:
            return p
    return None


def resolve(preset, firmware_known=()):
    """What a firmware should do with a preset.

    Returns ("generic", preset) if the firmware can handle the modulation
    itself, or ("opaque", None) if it must ask its own driver table. This is
    the only place where the 'agnostic' promise is actually enforced.
    """
    if preset.kind == KIND_OPAQUE:
        return ("opaque", None) if preset.id not in firmware_known else ("known", preset)
    return ("generic", preset)
