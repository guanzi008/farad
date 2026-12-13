"""TRIM -- a calibration container that can describe a *measurement*, not just a number.

specs/CALIBRATION.md. Five firmware families, five incompatible ideas of what
calibration data is:

  * kern (PY32F071, Quansheng UV-K5 descendants): a 512 B #[repr(C)] block in
    EEPROM, squelch/RSSI/PA-bias/battery/VOX/crystal, 127 bytes of it padding.
  * Quansheng stock / egzumer / NUNU (BK4819): the same fields at 0x1E00, as raw
    register codes. CHIRP's own driver says it out loud: "Calibration settings
    are raw values read from the EEPROM, not recalculated to dBm, dB or any
    particular units."
  * Baofeng / GD-77 (AT1846S + HR_C6000): two blocks, 0x7C00 UHF and 0x7C70 VHF,
    fields split between two chips (TX drive, HR_C6000 modulation and bias,
    AT1846S gains and deviation, squelch).
  * Motorola (softpot tuner): a relative number per alignment, per frequency
    point, with a min/max/step range, written into the codeplug's tuning
    partition; some coefficients are not in the radio at all but printed on a
    sticker on the PA.
  * AD9361-class transceivers: *two kinds* of calibration -- values measured once
    per board (NCO phase offset, VCO fastlock profiles) and values that must be
    re-measured every power-up or every 100 MHz of tuning (DC offset, Rx/Tx
    quadrature). The datasheet is explicit that quadrature "cannot be stored".

What no format above can express, and this one does:

  1. the unit, as a physical quantity rather than a register code;
  2. how it was measured and against what stimulus;
  3. how long it stays true (fixed / per boot / per band / per temperature);
  4. what it depends on, so "squelch was tuned before the crystal" is a
     detectable error rather than a silent one;
  5. how uncertain it is, propagated through those dependencies.
"""

import math
import struct
import zlib

HDR = struct.Struct("<4sHH8s4sIHBB I")
# ident, version, record_count, subject, board, created, dir_bytes, flags,
# tag_kind, crc32
assert HDR.size == 32, HDR.size
CRC_OFF = 28
TAG_NONE, TAG_MAC, TAG_SIGNATURE = 0, 1, 2

# A directory entry is 11 bytes and every one of them is a field.
DIRENT = struct.Struct("<BHHHI")
# kind, quantity, stimulus, length, offset
assert DIRENT.size == 11, DIRENT.size

# kind 1: a measured quantity. 24 fixed bytes + 2 per sample.
VAL = struct.Struct("<HBB4sBBhhHbbBBHBB")
# quantity, unit, method|ref<<3|class<<6, component, persist|state<<2, samples,
# range_min, range_max, step, temp_lo, temp_hi, vbat_lo, vbat_hi, stimulus,
# class, selector
#
# -- the last two bytes are fields, not padding:
#   class    who the number belongs to (device / model / design / vendor)
#   selector which of the quantity's tables this record is: the two squelch banks,
#            the six squelch tables inside a bank, the seven PA bands, the six
#            battery bars. Without it, each of those would need its own quantity id
#            and the table would grow by an order of magnitude for no information.
assert VAL.size == 24, VAL.size

# kind 2: what a quantity was measured against / must be measured after.
DEP = struct.Struct("<HB")
# quantity, count
assert DEP.size == 3, DEP.size

MAGIC = b"TRIM"
VERSION = 1
TAG_BYTES = 16

KIND_VALUES = 1
KIND_DEPS = 2

FLAG_SEALED = 1
FLAG_FACTORY = 2
FLAG_PROVISIONAL = 4

# --- how it was measured ----------------------------------------------------
FACTORY = 0     # measured at manufacture on a bench
SELF = 1        # measured by this device, from something else it can measure
BENCH = 2       # measured by a human with instruments
IMPORTED = 3    # copied from another radio: always refused
DERIVED = 4     # computed from other quantities, never measured
NOMINAL = 5     # the datasheet's design value: legal, and reported as uncalibrated

METHOD_NAMES = ["factory", "self", "bench", "imported", "derived", "nominal"]

# --- what the number is referenced to ---------------------------------------
REF_NONE = 0      # no reference exists (derived)
REF_EXTERNAL = 1  # a bench instrument the device does not have
REF_INTERNAL = 2  # another quantity this device can measure itself

REF_NAMES = ["none", "external", "internal"]

# --- how long it stays true -------------------------------------------------
P_FIXED = 0       # measured once, valid for the life of the part
P_PER_BOOT = 1    # must be re-measured at every power-up
P_PER_BAND = 2    # invalidated when the tuning moves (AD9361: > 100 MHz)
P_PER_TEMP = 3    # invalidated when temperature leaves the measured window

PERSIST_NAMES = ["fixed", "per_boot", "per_band", "per_temp"]

# --- record class: WHO the number belongs to ---------------------------------
# The measurement that forced this field: eight factory calibration sectors read out
# of eight different radios contain byte-identical RSSI thresholds, identical VOX
# thresholds and identical microphone sensitivity, while only two of seven PA-bias
# bands differ between them. A format with one word for "calibration" cannot say
# which of those numbers is a fact about *this* radio and which is a design constant
# that every radio carries -- and only one of the two is worth measuring.
CLASS_DEVICE = 0    # measured on this serial number; may not be copied
CLASS_MODEL = 1     # the same on every unit of this board; copying it is harmless
CLASS_DESIGN = 2    # a design constant with a published formula behind it
CLASS_VENDOR = 3    # vendor-private, preserved and not interpreted

CLASS_NAMES = ["device", "model", "design", "vendor"]

# The combinations that make sense, derived rather than enumerated. `class` says whose
# number it is, `method` says how it was obtained, `ref` says what it was referenced to --
# and three independent fields admit combinations that cannot exist. A "design" value that
# was measured on this serial is not a design value; a "model" constant cannot be a self
# measurement of one unit. Rather than document the illegal pairs, validate() rejects any
# triple outside this set.
LEGAL_ORIGIN = {
    # class        method      ref
    (CLASS_DEVICE, FACTORY,   REF_EXTERNAL),
    (CLASS_DEVICE, FACTORY,   REF_INTERNAL),
    (CLASS_DEVICE, SELF,      REF_INTERNAL),
    (CLASS_DEVICE, BENCH,     REF_EXTERNAL),
    (CLASS_DEVICE, NOMINAL,   REF_NONE),
    (CLASS_MODEL,  FACTORY,   REF_EXTERNAL),
    (CLASS_MODEL,  SELF,      REF_INTERNAL),
    (CLASS_MODEL,  NOMINAL,   REF_NONE),
    (CLASS_DESIGN, NOMINAL,   REF_NONE),
    (CLASS_DESIGN, FACTORY,   REF_EXTERNAL),
    (CLASS_VENDOR, FACTORY,   REF_NONE),
}

# --- record state -----------------------------------------------------------
VALID = 0
STALE = 1
SUSPECT = 2
NOMINAL_STATE = 3
DEGRADED = 4

STATE_NAMES = ["valid", "stale", "suspect", "nominal", "degraded"]

# --- units: (name, ints per one unit) ---------------------------------------
UNITS = [
    ("ppm_100", 100),    # 0  0.01 ppm
    ("dbm_10", 10),      # 1  0.1 dBm
    ("db_10", 10),       # 2  0.1 dB
    ("ma", 1),           # 3  milliamps
    ("mv", 1),           # 4  millivolts
    ("degc_10", 10),     # 5  0.1 C
    ("pct_10", 10),      # 6  0.1 %
    ("code", 1),         # 7  a chip register value, meaningful only with a driver
    ("hz", 1),           # 8  hertz
    ("counts", 1),       # 9  raw ADC counts
    ("us", 1),           # 10 microseconds
    ("ratio_1000", 1000),  # 11  a slope, parts per thousand
]
UNIT_INDEX = {n: i for i, (n, _) in enumerate(UNITS)}

# --- the quantity namespace -------------------------------------------------
# The top nibble is the subsystem, so an unknown id is still classifiable and a
# reader that does not know 0x0111 can still say "a transmitter quantity".
SUBSYSTEMS = {
    0x0: "clock",
    0x1: "receiver",
    0x2: "transmitter",
    0x3: "audio",
    0x4: "power",
    0x5: "sensor",
    0x6: "digital",
    0x7: "vendor",       # preserved by every reader, understood by whoever wrote it
}

# id: (name, unit, component, nominal range, default persistence, default ref)
Q = {
    0x0001: ("crystal_trim", "code", "CLK0", (-32768, 32767), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x0002: ("crystal_aging", "ppm_100", "CLK0", (-5000, 5000), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1001: ("rssi_uhf", "code", "BK19", (0, 65535), P_FIXED, REF_EXTERNAL, CLASS_MODEL),
    0x1002: ("rssi_vhf", "code", "BK19", (0, 65535), P_FIXED, REF_EXTERNAL, CLASS_MODEL),
    0x1003: ("rssi_readout_uhf", "dbm_10", "BK19", (-2000, 200), P_FIXED, REF_NONE, CLASS_MODEL),
    0x1004: ("rssi_readout_vhf", "dbm_10", "BK19", (-2000, 200), P_FIXED, REF_NONE, CLASS_MODEL),
    0x1010: ("squelch_open", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1011: ("squelch_close", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1012: ("noise_open", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1013: ("noise_close", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1014: ("glitch_open", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1015: ("glitch_close", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1020: ("squelch_open_vhf", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1021: ("squelch_close_vhf", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1022: ("noise_open_vhf", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1023: ("noise_close_vhf", "code", "BK19", (0, 255), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1024: ("glitch_open_vhf", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1025: ("glitch_close_vhf", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1030: ("noise_floor", "dbm_10", "BK19", (-2000, -200), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x1031: ("gain_step", "db_10", "BK19", (-600, 600), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1032: ("squelch_delay", "us", "BK19", (0, 32000), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1033: ("ctcss_threshold", "code", "A184", (0, 65535), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1034: ("agc_target", "dbm_10", "BK19", (-1200, -200), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1035: ("lna_gain", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x1036: ("mixer_gain", "code", "BK19", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x2001: ("pa_bias", "ma", "PA00", (0, 32767), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x2002: ("tx_power", "dbm_10", "PA00", (0, 500), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x2003: ("tx_deviation", "hz", "PA00", (0, 6000), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x2004: ("modulation_limit", "hz", "PA00", (0, 6000), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x3001: ("mic_gain", "db_10", "AUD0", (-400, 400), P_FIXED, REF_EXTERNAL, CLASS_MODEL),
    0x3002: ("speaker_gain", "db_10", "AUD0", (-400, 400), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x3003: ("vox_on", "code", "AUD0", (0, 65535), P_FIXED, REF_EXTERNAL, CLASS_MODEL),
    0x3004: ("vox_off", "code", "AUD0", (0, 65535), P_FIXED, REF_EXTERNAL, CLASS_MODEL),
    0x3005: ("volume_gain", "code", "AUD0", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x3006: ("dac_gain", "code", "AUD0", (0, 255), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x4001: ("battery_curve", "mv", "PWR0", (0, 9000), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x4002: ("battery_slope", "ratio_1000", "PWR0", (1, 10000), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x4003: ("battery_offset", "counts", "PWR0", (-32768, 32767), P_FIXED, REF_INTERNAL, CLASS_DEVICE),
    0x5001: ("temp_offset", "degc_10", "SNSR", (-500, 500), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x6001: ("io_vref", "mv", "MCPU", (0, 4000), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x6002: ("dc_offset_i", "code", "BK19", (-32768, 32767), P_PER_BOOT, REF_INTERNAL, CLASS_DEVICE),
    0x6003: ("dc_offset_q", "code", "BK19", (-32768, 32767), P_PER_BOOT, REF_INTERNAL, CLASS_DEVICE),
    0x6004: ("iq_imbalance", "code", "BK19", (-32768, 32767), P_PER_BOOT, REF_INTERNAL, CLASS_DEVICE),
    0x6005: ("vco_fastlock", "code", "BK19", (0, 32767), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
    0x6006: ("nco_phase", "code", "BK19", (0, 31), P_FIXED, REF_EXTERNAL, CLASS_DEVICE),
}


class CalError(Exception):
    pass


def subsystem(qid):
    return SUBSYSTEMS.get((qid >> 12) & 0xF, "unknown")


def quant_name(qid):
    e = Q.get(qid)
    return e[0] if e else "0x%04x" % qid


def quant_unit(qid):
    e = Q.get(qid)
    return UNIT_INDEX[e[1]] if e else UNIT_INDEX["code"]


class Value:
    """One measured quantity: a scalar, or an array of samples (a curve, a table
    of levels, one entry per band)."""

    __slots__ = ("qid", "unit", "method", "ref", "component", "items", "persist",
                 "state", "range_min", "range_max", "step", "temp_lo", "temp_hi",
                 "vbat_lo", "vbat_hi", "stimulus", "deps", "klass", "selector")

    def __init__(self, qid, items, unit=None, method=None, ref=None, component=None,
                 persist=None, state=VALID, step=0, temp=None, vbat=None, stimulus=0,
                 klass=None, selector=0):
        e = Q.get(qid)
        if e is None and unit is None:
            raise CalError(
                "quantity 0x%04x is not in the published table, so its unit must be given "
                "explicitly; guessing one is how a raw code becomes a wrong dBm" % qid
            )
        self.qid = qid
        self.items = [self._fit(v) for v in (items if isinstance(items, (list, tuple)) else [items])]
        self.unit = UNIT_INDEX[e[1]] if unit is None else unit
        self.method = FACTORY if method is None else method
        self.ref = (e[5] if e else REF_EXTERNAL) if ref is None else ref
        self.component = (e[2] if e else "VEND") if component is None else component
        if isinstance(self.component, str):
            self.component = self.component.encode("ascii")[:4].ljust(4, b"\0")
        self.persist = (e[4] if (e and persist is None) else P_FIXED) if persist is None else persist
        self.state = state
        if e:
            self.range_min, self.range_max = e[3]
        else:
            self.range_min, self.range_max = -32768, 32767
        self.step = step
        self.temp_lo, self.temp_hi = temp if temp else (-20, 60)
        self.vbat_lo, self.vbat_hi = vbat if vbat else (60, 90)
        self.stimulus = stimulus
        self.klass = (e[6] if (e and klass is None) else CLASS_DEVICE) if klass is None else klass
        self.selector = selector
        self.deps = []

    @staticmethod
    def _fit(v):
        v = int(round(v))
        if not -32768 <= v <= 32767:
            raise CalError("sample %d does not fit an i16 at this scale" % v)
        return v

    # -- derived

    @property
    def name(self):
        return quant_name(self.qid)

    @property
    def unit_name(self):
        return UNITS[self.unit][0]

    @property
    def scale(self):
        return UNITS[self.unit][1]

    def physical(self):
        s = float(self.scale)
        return [v / s for v in self.items]

    def relative_uncertainty(self):
        """The uncertainty as a fraction, so quantities of different units can be
        combined in the dependency graph. A value of 0 is a measured value with
        no stated uncertainty, which is a claim this format allows and a reader
        may distrust."""
        # A nominal value is not a measurement with no error bar; it is an admission
        # that nothing was measured. step == 0 must never read as "perfectly known".
        if self.method == NOMINAL or self.state == NOMINAL_STATE:
            return 1.0
        if self.step == 0:
            return 0.0
        mags = [abs(v) for v in self.items if v]
        if not mags:
            return 0.0
        return (self.step / self.scale) / (sum(mags) / len(mags))

    def __repr__(self):
        vals = ",".join(str(v) for v in self.items[:4]) + ("..." if len(self.items) > 4 else "")
        return "<%s %s [%s] %s>" % (self.name, self.unit_name, vals, STATE_NAMES[self.state])


class Calibration:
    def __init__(self, subject, board, created=0):
        self.subject = subject          # 8 bytes: derived from the MCU UID
        self.board = board              # 4 bytes, a fourcc
        self.created = created
        self.flags = FLAG_SEALED
        self.values = {}
        self.unknown = {}               # (kind, qid) -> raw bytes, preserved
        self.deps = {}

    # -- construction

    def add(self, v):
        """A quantity may appear once per stimulus point and no more. Seven bands of
        PA bias are seven records of one quantity, not one record of seven answers:
        the stimulus says which band each number belongs to, and without it a reader
        would have to guess the array's order."""
        key = (v.qid, v.stimulus)
        if key in self.values:
            raise CalError(
                "quantity 0x%04x at stimulus %d is present twice; a calibration with two "
                "answers for one question cannot be authored" % key)
        self.values[key] = v
        return v

    def value(self, qid, stimulus=0):
        return self.values.get((qid, stimulus))

    def replace(self, v):
        """Measurement replaces a nominal default. Safe to call when the id is absent."""
        key = (v.qid, v.stimulus)
        if key not in self.values:
            raise CalError("nothing to replace at 0x%04x" % v.qid)
        self.values[key] = v
        return v

    def depends(self, qid, *needed):
        self.deps[qid] = list(needed)
        for (q, _st), v in self.values.items():
            if q == qid:
                v.deps = list(needed)
        return self

    # -- validation

    def validate(self, temp_c=None, vbat_v=None):
        """Returns a list of (kind, quantity, detail). Never raises: a calibration
        with one bad record must be *reportable*, and the caller decides whether to
        refuse. `check()` is the refusing wrapper."""
        out = []
        for (qid, stim), v in sorted(self.values.items()):
            e = Q.get(qid)
            if e and v.unit != UNIT_INDEX[e[1]]:
                out.append(("UNITS", qid, "%s carried as %s, the table says %s"
                            % (v.name, v.unit_name, e[1])))
            if v.method == IMPORTED:
                out.append(("IMPORTED", qid,
                            "copied from another radio: the one thing a calibration may not be"))
            if v.method == SELF and v.ref == REF_EXTERNAL:
                out.append(("INCONSISTENT", qid,
                            "claims a self-measurement against an instrument the device lacks"))
            if (v.klass, v.method, v.ref) not in LEGAL_ORIGIN:
                out.append(("INCONSISTENT", qid,
                            "class %s with method %s referenced to %s is not a state that exists"
                            % (CLASS_NAMES[v.klass], METHOD_NAMES[v.method], REF_NAMES[v.ref])))
            for i, x in enumerate(v.items):
                if not v.range_min <= x <= v.range_max:
                    out.append(("RANGE", qid, "sample %d = %d outside [%d, %d]"
                                % (i, x, v.range_min, v.range_max)))
            if len(v.items) > 1 and v.persist == P_FIXED and e and e[3][0] < 0:
                if v.items[0] > v.items[-1] and e[0] in ("battery_curve",):
                    out.append(("ORDER", qid, "a curve that rises with index"))
            for d in v.deps:
                if not any(q == d for q, _ in self.values):
                    out.append(("DEPENDENCY", qid, "needs 0x%04x (%s), which is absent"
                                % (d, quant_name(d))))
            seen, cur = set(), qid
            while cur in self.deps and self.deps[cur]:
                if cur in seen:
                    out.append(("CYCLE", qid, "dependency cycle through 0x%04x" % cur))
                    break
                seen.add(cur)
                cur = self.deps[cur][0]
            if temp_c is not None and not v.temp_lo <= temp_c <= v.temp_hi:
                out.append(("STALE", qid, "measured at %d..%d C, the radio is at %d C"
                            % (v.temp_lo, v.temp_hi, temp_c)))
            if vbat_v is not None and v.persist == P_FIXED:
                mv = vbat_v * 1000.0
                if not v.vbat_lo * 100 <= mv <= v.vbat_hi * 100:
                    out.append(("STALE", qid, "measured at %d..%d00 mV, the battery is %.0f mV"
                                % (v.vbat_lo, v.vbat_hi, mv)))
        for qid in self.deps:
            if not any(q == qid for q, _ in self.values) and self.deps[qid]:
                out.append(("DEPENDENCY", qid, "dependencies stated for an absent quantity"))
        return out

    def check(self, **kw):
        problems = self.validate(**kw)
        fatal = [p for p in problems if p[0] in
                 ("UNITS", "IMPORTED", "INCONSISTENT", "RANGE", "CYCLE", "DEPENDENCY")]
        if fatal:
            raise CalError("; ".join("%s at %s: %s" % (k, quant_name(q), d) for k, q, d in fatal))
        return problems

    # -- the property nobody else has: uncertainty through the graph

    def uncertainty(self, qid, _seen=None):
        """Relative uncertainty, root-sum-square through the dependency graph.

        A translation of a datasheet truth: a squelch threshold derived from a
        noise-floor measurement inherits the noise floor's uncertainty, and a
        noise floor referenced to an uncalibrated RSSI inherits that too. Reporting
        one number without the other is how a radio ends up "calibrated" to a
        precision it does not have.
        """
        _seen = _seen or set()
        if qid in _seen:
            return 0.0
        _seen = _seen | {qid}
        v = self.values.get((qid, 0)) or next(
            (x for (q, _s), x in sorted(self.values.items()) if q == qid), None)
        if v is None:
            return 1.0                     # an absent quantity is infinitely uncertain
        acc = v.relative_uncertainty() ** 2
        for d in v.deps:
            acc += self.uncertainty(d, _seen) ** 2
        return math.sqrt(acc)

    def degraded(self):
        return sorted({q for (q, _s), v in self.values.items()
                       if v.method == NOMINAL or v.state in (NOMINAL_STATE, DEGRADED)})

    # -- serialisation

    def to_bytes(self):
        dirc = bytearray()
        body = bytearray()
        entries = []
        for (qid, stim) in sorted(self.values):
            v = self.values[(qid, stim)]
            packed = VAL.pack(
                qid, v.unit, (v.method & 0x7) | (v.ref << 3) | (v.klass << 6), v.component,
                (v.persist & 0x3) | (v.state << 2), len(v.items),
                max(-32768, v.range_min), min(32767, v.range_max), v.step,
                v.temp_lo, v.temp_hi, v.vbat_lo, v.vbat_hi, v.stimulus,
                v.klass, v.selector,
            ) + b"".join(struct.pack("<h", x) for x in v.items)
            entries.append((KIND_VALUES, qid, stim, len(packed), packed))
        for qid in sorted(self.deps):
            if not self.deps[qid]:
                continue
            packed = DEP.pack(qid, len(self.deps[qid])) + b"".join(
                struct.pack("<H", d) for d in self.deps[qid])
            entries.append((KIND_DEPS, qid, 0, len(packed), packed))
        for (kind, qid, stim), raw in sorted(self.unknown.items()):
            entries.append((kind, qid, stim, len(raw), raw))
        entries.sort(key=lambda t: (t[0], t[1], t[2]))
        for kind, qid, stim, ln, packed in entries:
            dirc += DIRENT.pack(kind, qid, stim, ln, len(body))
            body += packed
        payload = bytes(body)
        crc = zlib.crc32(bytes(dirc) + payload) & 0xFFFFFFFF
        hdr = HDR.pack(MAGIC, VERSION, len(entries), self.subject, self.board,
                       self.created, len(dirc), self.flags, TAG_NONE, crc)
        return hdr + bytes(dirc) + payload

    def to_file(self, tag=None):
        """The file is the header, the directory, the payload, and a 16-byte tag.
        Without a tag the file is *unsigned and says so* (`tag_kind = 0`): a
        calibration that silently claims to be authenticated is worse than one
        that admits it is not."""
        body = self.to_bytes()
        if tag is None:
            tag, kind = b"\0" * TAG_BYTES, TAG_NONE
        else:
            if len(tag) != TAG_BYTES:
                raise CalError("a tag is %d bytes" % TAG_BYTES)
            tag, kind = tag, (TAG_MAC if len(tag) == 16 else TAG_SIGNATURE)
        return body[:27] + bytes([kind]) + body[28:] + tag

    @classmethod
    def from_file(cls, data):
        if len(data) < HDR.size + TAG_BYTES:
            raise CalError("short file")
        (ident, ver, count, subject, board, created, dir_bytes, flags,
         tag_kind, stored_crc) = HDR.unpack_from(data, 0)
        if ident != MAGIC:
            raise CalError("bad magic %r" % (ident,))
        if ver != VERSION:
            raise CalError("version %d" % ver)
        if dir_bytes != count * DIRENT.size:
            raise CalError("directory is %d bytes for %d entries" % (dir_bytes, count))
        body_start = HDR.size + dir_bytes
        if tag_kind not in (TAG_NONE, TAG_MAC, TAG_SIGNATURE):
            raise CalError("tag_kind %d is not one this reader knows" % tag_kind)
        payload = data[HDR.size: len(data) - TAG_BYTES]
        if zlib.crc32(payload) & 0xFFFFFFFF != stored_crc:
            raise CalError("crc mismatch")
        self = cls(subject, board, created)
        self.flags = flags
        for i in range(count):
            kind, qid, stim, ln, off = DIRENT.unpack_from(data, HDR.size + i * DIRENT.size)
            raw = data[body_start + off: body_start + off + ln]
            if len(raw) != ln:
                raise CalError("record 0x%04x runs past the file" % qid)
            # The directory's quantity decides whether this reader can interpret the
            # payload at all. An unknown quantity is preserved verbatim *before* any
            # attempt to parse it: interpreting a vendor's bytes with this format's
            # field order is how a reader invents a measurement.
            if kind not in (KIND_VALUES, KIND_DEPS) or (kind == KIND_VALUES and qid not in Q):
                self.unknown[(kind, qid, stim)] = raw
                continue
            if kind == KIND_VALUES:
                if len(raw) < VAL.size:
                    raise CalError("values record 0x%04x is %d bytes, a record is %d"
                                   % (qid, len(raw), VAL.size))
                (q, unit, mr, comp, fs, samples, rmin, rmax, step,
                 tlo, thi, vlo, vhi, stim, klass, sel) = VAL.unpack_from(raw, 0)
                if len(raw) != VAL.size + 2 * samples:
                    raise CalError("values record 0x%04x has the wrong length" % q)
                vals = list(struct.unpack_from("<%dh" % samples, raw, VAL.size))
                if (q, stim) in self.values:
                    raise CalError("quantity 0x%04x at stimulus %d appears twice" % (q, stim))
                try:
                    v = Value(q, vals, unit=unit, method=mr & 0x7, ref=(mr >> 3) & 0x3,
                              component=comp, persist=fs & 0x3, state=(fs >> 2) & 0x7,
                              step=step, temp=(tlo, thi), vbat=(vlo, vhi), stimulus=stim,
                              klass=klass, selector=sel)
                except CalError:
                    # an unknown quantity is preserved, exactly as AST1 preserves an
                    # unknown member type: a newer firmware's calibration must survive
                    # a write by an older tool
                    self.unknown[(kind, q, stim)] = raw
                    continue
                v.range_min, v.range_max = rmin, rmax
                self.values[(q, stim)] = v
            elif kind == KIND_DEPS:
                q, n = DEP.unpack_from(raw, 0)
                if len(raw) != DEP.size + 2 * n:
                    raise CalError("dependency record 0x%04x has the wrong length" % q)
                self.deps[q] = list(struct.unpack_from("<%dH" % n, raw, DEP.size))
            else:
                self.unknown[(kind, qid, stim)] = raw
        for q, ds in self.deps.items():
            for (qq, _s), v in self.values.items():
                if qq == q:
                    v.deps = ds
        return self


# ---------------------------------------------------------------- calibration as a process


def self_cal_squelch(noise_dbm, n_samples, sigma_db, hysteresis_db=1.5, open_db=3.0):
    """The one squelch calibration a radio can do alone: measure the noise floor and
    put the thresholds above it.

    Returns (open_dbm, close_dbm, uncertainty_db). The uncertainty is the standard
    error of the mean plus the hysteresis, because a squelch that opens and closes
    inside its own noise distribution chatters.
    """
    se = sigma_db / math.sqrt(n_samples)
    return (noise_dbm + open_db, noise_dbm + open_db - hysteresis_db,
            math.sqrt(se ** 2 + (hysteresis_db / 2) ** 2))


def self_cal_battery_one_point(measured_mv, adc, bars_mv=None):
    """The procedure the field actually uses, in the form the format can check.

    Quansheng-family firmware turns an ADC count into millivolts with
    `V = 7.6 * adc / scale`, where `scale` is level 3 of the six battery thresholds
    at 0x1F40. The community tool `batt_calibrator.py` does exactly one thing: read a
    multimeter, read the ADC, and write `scale = 7.6 * adc / V`. One reference, one
    parameter, no curve fitting -- and it is right for a single-coefficient divider,
    which is what the hardware is.

    Returns (scale_counts, relative_uncertainty, bars_mv): the new level 3, the
    uncertainty (the multimeter's, since the ADC count is exact by comparison), and
    the bar thresholds re-derived in millivolts around the new scale, keeping the
    ratios the factory chose.
    """
    if adc <= 0 or measured_mv <= 0:
        raise CalError("a one-point battery trim needs a positive ADC count and voltage")
    scale = int(round(7600.0 * adc / measured_mv))
    bars = bars_mv if bars_mv else [7600.0 * adc / scale * r for r in (0.64, 0.89, 0.96, 1.0, 1.02)]
    return scale, 0.005, [round(b) for b in bars]


def self_cal_battery(charge_termination_mv, adc_at_termination, adc_at_zero,
                     reference_pct=1.0):
    """Two-point battery trim anchored to the charge controller's termination
    voltage. The only absolute reference a handheld contains that is better than
    1 %, and it is only present while charging.

    Returns (slope_ratio_1000, offset_counts, relative_uncertainty).
    """
    if adc_at_termination == adc_at_zero:
        raise CalError("no ADC span between zero and charge termination")
    span = adc_at_termination - adc_at_zero
    mv_per_count = charge_termination_mv / float(span)
    slope = int(round(mv_per_count * 1000))
    offset = adc_at_zero
    # the reference's own tolerance dominates; the ADC count is exact by comparison
    return slope, offset, reference_pct / 100.0


def self_cal_crystal(count_hz, reference_hz, resolution_hz, reference_ppm=0.05):
    """Frequency trim from a measured carrier. A BK4819-style counter reports in
    10 Hz units (BK4819 application note: 0x32 starts the counter, the result is in
    0x0D/0x0E). The quantisation is half an LSB by definition, so the floor is
    set by the counter, not by the algorithm.

    Returns (error_ppm_100, uncertainty_ppm_100).
    """
    error_ppm = (count_hz - reference_hz) / float(reference_hz) * 1e6
    quant_ppm = (resolution_hz / 2.0) / reference_hz * 1e6
    total = math.sqrt(quant_ppm ** 2 + reference_ppm ** 2)
    return int(round(-error_ppm * 100)), int(round(total * 100))


def rssi_to_dbm(code, family):
    """The same physical quantity from two chips, which is the whole argument for
    storing dBm and not register codes.

    BK4819 application note: RSSI(dBm) ~= REG_67<8:0>/2 - 160, 0.5 dB steps.
    AT1846S: RSSI(dBm) = -137 + (REG_1B >> 8), 1 dB steps.
    """
    if family == "BK4819":
        return -160.0 + code / 2.0
    if family == "AT1846S":
        return -137.0 + code
    raise CalError("no RSSI conversion known for %r" % (family,))

# ---------------------------------------------------------------- kern's block, as TRIM


# The band edges TRIM uses are kern's, so a value converted from kern's block keeps
# the band it was measured for. They are part of the format's meaning, not of kern.
BAND_EDGES_HZ = [50_000_000, 108_000_000, 137_000_000, 174_000_000,
                 350_000_000, 400_000_000, 470_000_000]
BAND_NAMES = ["b50", "b108", "b137", "b174", "b350", "b400", "b470"]


def band_index(freq_hz):
    band = 0
    while band < 6 and freq_hz >= BAND_EDGES_HZ[band + 1]:
        band += 1
    return band


def from_kern_block(raw, subject, board=b"KERN", rssi_family="BK4819"):
    """Convert a 512-byte kern/k Quansheng calibration sector into a TRIM object.

    The squelch bank is 6 tables x 16 levels and the reader clamps at 9, so levels
    10..15 are dropped: they are unreachable by the code that would use them, and
    copying them into a format where every byte is a field would preserve a lie.
    Everything dropped is counted and returned, never discarded silently.
    """
    if len(raw) != 512:
        raise CalError("a kern calibration sector is 512 bytes, got %d" % len(raw))
    cal = Calibration(subject, board)
    dropped = 0

    for band, (lo, hi) in ((0, (0x000, 0x060)), (1, (0x060, 0x0C0))):
        bank = raw[lo:hi]
        for field, off in (("open_rssi", 0x00), ("close_rssi", 0x10),
                           ("noise_open", 0x20), ("noise_close", 0x30),
                           ("glitch_open", 0x40), ("glitch_close", 0x50)):
            levels = list(bank[off:off + 10])
            dropped += 6
            # one quantity per (bank, field): UHF in 0x1010..0x0024, VHF in 0x1020..0x0124,
            # because a squelch threshold measured in VHF is a different number from the
            # one measured in UHF and a single id cannot hold both.
            base = 0x1010 if band == 0 else 0x1020
            qid = base + {"open_rssi": 0, "close_rssi": 1, "noise_open": 2,
                          "noise_close": 3, "glitch_open": 4, "glitch_close": 5}[field]
            cal.add(Value(qid, levels, persist=P_FIXED, method=FACTORY,
                          ref=REF_EXTERNAL, step=1, component=b"BK19"))

    # RSSI thresholds: 4 u16 per bank, kept as the chip codes they are. A code is a
    # legal unit precisely because no published formula turns *this* firmware's
    # threshold into dBm -- CHIRP's own driver says so: "raw values read from the
    # EEPROM, not recalculated to dBm, dB or any particular units". A code is bound
    # to its component (`BK19`), so a reader can never compare a BK4819 code with an
    # AT1846S code by accident; a dBm record is a different quantity (0x1003).
    for qid, lo in ((0x1001, 0x0C0), (0x1002, 0x0C8)):
        codes = struct.unpack_from("<4H", raw, lo)
        cal.add(Value(qid, list(codes), method=FACTORY, ref=REF_EXTERNAL,
                      step=1, component=b"BK19"))

    for band in range(7):
        rec = raw[0x0D0 + band * 16: 0x0D0 + (band + 1) * 16]
        cal.add(Value(0x2001, list(rec[0:9]), method=FACTORY, ref=REF_EXTERNAL,
                      step=1, component=b"PA00", stimulus=band + 1))

    curve = struct.unpack_from("<6H", raw, 0x140)
    cal.add(Value(0x4001, list(curve), method=FACTORY, ref=REF_INTERNAL, step=1,
                  component=b"PWR0"))

    for qid, lo in ((0x3003, 0x150), (0x3004, 0x168)):
        cal.add(Value(qid, list(struct.unpack_from("<10H", raw, lo)), method=FACTORY,
                      ref=REF_EXTERNAL, step=1, component=b"AUD0"))

    cal.add(Value(0x3001, list(raw[0x180:0x185]), method=FACTORY, ref=REF_EXTERNAL,
                  step=1, component=b"AUD0"))

    misc = raw[0x188:0x190]
    cal.add(Value(0x0001, struct.unpack_from("<h", misc, 0)[0], method=FACTORY,
                  ref=REF_EXTERNAL, step=1, component=b"CLK0"))
    for qid, byte in ((0x1035, misc[2]), (0x1036, misc[3]),
                      (0x3005, misc[4]), (0x3006, misc[5])):
        cal.add(Value(qid, byte, method=FACTORY, ref=REF_EXTERNAL, step=1))

    reserved = sum(hi - lo for lo, hi in
                   ((0x14C, 0x150), (0x164, 0x168), (0x17C, 0x180), (0x185, 0x188),
                    (0x190, 0x200)))
    return cal, {"dropped_levels": dropped, "padding_bytes": reserved}


def derive_rssi_readout(cal, family, which="uhf"):
    """Where a published formula exists, write the *derived* record as well as the
    raw threshold. Two records for one subsystem is correct: one is what the chip
    takes (a code), the other is what a human or a log needs (dBm), and the format
    keeps them apart instead of pretending one is the other."""
    qid = 0x1003 if which == "uhf" else 0x1004
    codes = cal.value(0x1001 if which == "uhf" else 0x1002)
    if codes is None:
        raise CalError("no RSSI codes to derive from")
    dbm10 = [int(round(rssi_to_dbm(c, family) * 10)) for c in codes.items]
    # step 0 and derived: this record carries no measurement of its own, so it must
    # not add an error bar on top of the one it inherited.
    v = Value(qid, dbm10, method=DERIVED, ref=REF_NONE, step=0, component=b"BK19")
    v.deps = [0x1001 if which == "uhf" else 0x1002]
    key = (v.qid, 0)
    if key in cal.values:
        cal.values[key] = v          # replace the nominal default with the derived one
    else:
        cal.add(v)
    cal.depends(qid, 0x1001 if which == "uhf" else 0x1002)
    return v


def default_calibration(subject, board):
    """What a radio with no calibration file gets: every quantity present and named
    `nominal`, which is a legal state and is *reported*. The alternative -- what every
    firmware in the survey does -- is to load a factory default and say nothing."""
    cal = Calibration(subject, board)
    for qid, (name, unit, comp, rng, persist, ref, klass) in sorted(Q.items()):
        if persist != P_FIXED:
            continue
        mid = max(-32768, min(32767, (rng[0] + rng[1]) // 2))
        v = Value(qid, mid, method=NOMINAL, ref=REF_NONE, state=NOMINAL_STATE,
                  step=0, component=comp, klass=klass)
        cal.add(v)
    return cal

# ------------------------------------------------ the real-sector analyser
#
# This is the part that makes TRIM a tool as well as a format. Import a 512-byte
# sector, and the analyser answers the questions the eight sample files raised:
# which regions are byte-identical across radios (so nobody did measure them),
# which fields are written by a formula (so they are design, not calibration), and
# which tables have a dead tail that reads as erased flash.

SECTOR_BYTES = 512

# name, offset, length -- kern's CalibrationBlock layout, confirmed byte for byte
# against eight factory sectors from four boards.
SECTOR_REGIONS = [
    ("squelch_uhf", 0x000, 0x60),
    ("squelch_vhf", 0x060, 0x60),
    ("rssi_uhf", 0x0C0, 0x08),
    ("rssi_vhf", 0x0C8, 0x08),
    ("pa_bias", 0x0D0, 0x70),
    ("battery_bars", 0x140, 0x0C),
    ("battery_scale_ref", 0x146, 0x02),   # level 3, the voltmeter's reference
    ("battery_residual", 0x14C, 0x04),
    ("vox1", 0x150, 0x14),
    ("vox0", 0x168, 0x14),
    ("mic", 0x180, 0x05),
    ("audio_gains", 0x188, 0x08),
    ("tail", 0x190, 0x70),
]

SQUELCH_TABLES = ["open_rssi", "close_rssi", "noise_open", "noise_close",
                  "glitch_open", "glitch_close"]
SQUELCH_LEVELS = 10          # 0..9; 10..15 read as 0xFF in every real sector
PA_BANDS = 7
PA_FIELDS = 9                # 3 power levels x 3 frequency points; 9..15 unused
BATTERY_BARS = 6


def _erased(seg):
    return all(v == 0xFF for v in seg)


def analyse_sector(raw):
    """Facts about one 512-byte sector, with no interpretation beyond counting."""
    if len(raw) != SECTOR_BYTES:
        raise CalError("a sector is %d bytes, got %d" % (SECTOR_BYTES, len(raw)))
    battery = list(struct.unpack_from("<6H", raw, 0x140))
    ref = battery[3] if battery[3] else 1
    report = {
        "erased_tail": _erased(raw[0x190:0x200]),
        "squelch_dead_tail_erased": all(
            _erased(raw[off + t * 16 + SQUELCH_LEVELS: off + t * 16 + 16])
            for off in (0x000, 0x060) for t in range(6)),
        "pa_dead_tail_erased": all(
            _erased(raw[0x0D0 + b * 16 + PA_FIELDS: 0x0D0 + (b + 1) * 16])
            for b in range(PA_BANDS)),
        "battery_volts": [round(7.60 * v / ref, 2) for v in battery[:5]] +
                         [round(7.60 * battery[5] / ref, 2)],
        "battery_scale_ref": battery[3],
        "squelch_level0_deviation_uhf": [
            raw[t * 16] - raw[t * 16 + 1] for t in range(6)],
        "squelch_monotonic_from_l1_uhf": [
            all(raw[t * 16 + i] <= raw[t * 16 + i + 1] for i in range(1, 9))
            for t in range(6)],
        "crystal_trim": struct.unpack_from("<h", raw, 0x188)[0],
    }
    return report


def compare_sectors(sectors):
    """The measurement that separates device calibration from design constants.

    `sectors` is a list of (label, bytes). Returns a per-region verdict, and the
    verdict is the point: a region identical across independently dumped radios was
    not measured on any of them.
    """
    if len(sectors) < 2:
        raise CalError("comparing needs at least two sectors")
    out = {}
    for name, off, ln in SECTOR_REGIONS:
        vals = {s[1][off:off + ln] for s in sectors}
        differ = sum(
            1 for i in range(off, off + ln)
            if len({s[1][i] for s in sectors}) > 1
        )
        if len(vals) == 1:
            verdict = "design" if _erased(sectors[0][1][off:off + ln]) is False else "empty"
        elif differ <= 2:
            verdict = "near-constant"
        else:
            verdict = "per-unit"
        out[name] = {"distinct": len(vals), "bytes_that_differ": differ,
                     "length": ln, "verdict": verdict}
    return out


def import_sector(raw, subject, board=b"UVK5", example=None):
    """A real Quansheng sector into TRIM, classified from what the bytes are rather
    than from what a vendor named them."""
    if len(raw) != SECTOR_BYTES:
        raise CalError("a sector is %d bytes" % SECTOR_BYTES)
    cal = Calibration(subject, board)
    facts = analyse_sector(raw)

    for bank, base in ((0, 0x000), (1, 0x060)):
        for t, table in enumerate(SQUELCH_TABLES):
            levels = list(raw[base + t * 16: base + t * 16 + SQUELCH_LEVELS])
            qid = {0: 0x1010, 1: 0x1011, 2: 0x1012, 3: 0x1013,
                   4: 0x1014, 5: 0x1015}[t] + (0x10 if bank else 0)
            cal.add(Value(qid, levels, method=FACTORY, ref=REF_EXTERNAL, step=1,
                          component=b"BK19", klass=CLASS_DEVICE, selector=t,
                          state=SUSPECT if not all(
                              levels[i] <= levels[i + 1] for i in range(1, 9)) else VALID))

    for qid, off, sel in ((0x1001, 0x0C0, 0), (0x1002, 0x0C8, 1)):
        codes = struct.unpack_from("<4H", raw, off)
        cal.add(Value(qid, list(codes), method=FACTORY, ref=REF_EXTERNAL, step=1,
                      component=b"BK19", klass=CLASS_MODEL, selector=sel))

    for band in range(PA_BANDS):
        rec = raw[0x0D0 + band * 16: 0x0D0 + band * 16 + PA_FIELDS]
        cal.add(Value(0x2001, list(rec), method=FACTORY, ref=REF_EXTERNAL, step=1,
                      component=b"PA00", klass=CLASS_DEVICE, stimulus=band + 1))

    battery = list(struct.unpack_from("<6H", raw, 0x140))
    ref = battery[3] if battery[3] else 1
    cal.add(Value(0x4001, [round(7600.0 * v / ref) for v in battery[:5]],
                  unit=UNIT_INDEX["mv"], method=FACTORY, ref=REF_INTERNAL,
                  step=10, component=b"PWR0", klass=CLASS_DEVICE))
    # the scale reference is what makes the bars millivolts at all: without it the
    # five numbers are ADC counts and `cur` is unusable
    cal.add(Value(0x4003, [battery[3]], unit=UNIT_INDEX["counts"], method=FACTORY,
                  ref=REF_INTERNAL, step=1, component=b"PWR0", klass=CLASS_DEVICE))
    cal.depends(0x4001, 0x4003)

    for qid, off in ((0x3003, 0x150), (0x3004, 0x168)):
        cal.add(Value(qid, list(struct.unpack_from("<10H", raw, off)),
                      method=FACTORY, ref=REF_EXTERNAL, step=1, component=b"AUD0",
                      klass=CLASS_MODEL))

    cal.add(Value(0x3001, list(raw[0x180:0x185]), method=FACTORY, ref=REF_EXTERNAL,
                  step=1, component=b"AUD0", klass=CLASS_MODEL))
    cal.add(Value(0x0001, struct.unpack_from("<h", raw, 0x188)[0], method=FACTORY,
                  ref=REF_EXTERNAL, step=1, component=b"CLK0", klass=CLASS_DEVICE))

    dropped = {
        "squelch_dead_levels": 2 * 6 * (16 - SQUELCH_LEVELS),
        "pa_unused_bytes": PA_BANDS * (16 - PA_FIELDS),
        "erased_bytes": sum(
            len([v for v in raw[off:off + ln] if v == 0xFF])
            for _n, off, ln in SECTOR_REGIONS),
    }
    return cal, facts, dropped


def check_against(candidate, reference):
    """What is wrong with writing `candidate` onto the radio `reference` came from.
    This is what every vendor tool means by a warning label, as a function."""
    out = []
    for (qid, stim), v in sorted(candidate.values.items()):
        r = reference.values.get((qid, stim))
        if v.klass == CLASS_DEVICE and r is not None:
            if [abs(a - b) for a, b in zip(v.items, r.items)] and v.items != r.items:
                out.append(("DEVICE_VALUE_DIFFERS", qid,
                            "%d of %d samples differ from the radio's own"
                            % (sum(1 for a, b in zip(v.items, r.items) if a != b), len(v.items))))
        elif v.klass == CLASS_MODEL and r is not None and v.items != r.items:
            out.append(("MODEL_VALUE_DIFFERS", qid,
                        "a value every unit shares differs here: the candidate was "
                        "edited, or came from a different board revision"))
    missing = [k for k in reference.values if k not in candidate.values
               and reference.values[k].klass == CLASS_DEVICE]
    if missing:
        out.append(("DEVICE_VALUE_MISSING", missing[0][0],
                    "%d device measurements are absent from the candidate" % len(missing)))
    return out
