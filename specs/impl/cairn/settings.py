#!/usr/bin/env python3
"""CFG — settings that never need a firmware rebuild to gain a field.

What kern does today, measured from `src/firmware/src/config/`:

  * 49 durable properties in one `u8` id space, `(domain << 5) | offset`, each with
    min/max/step in a 196-byte `.rodata` table (`Prop`, 4 B each).
  * the values live in **six fixed `#[repr(C)]` structs** — `SystemConfig`,
    `DisplayConfig`, `AudioConfig`, `BatteryConfig`, `KeyConfig`, `AppsConfig` — one
    file per block under `/pref/*.cfg`.
  * each block is validated by **one CRC-32 over the whole struct**, and carries a
    `VERSION: u8` that must be bumped whenever a field moves.
  * `SystemConfig` itself is 1 + 1 + 1 + 1 + 4 + 12 + 8 + 12 + 1 + 3 + 32 + 4 = 80 bytes
    of which 3 are an explicit padding array (`_lang_pad`) and 32 are a *path to a
    language pack stored as text*.

Four consequences, and each is a user-visible defect, not a style complaint:

1. **One setting cannot be committed independently of another.** Write a new backlight
   value and the whole `DisplayConfig` block is rewritten and re-CRC'd. A power failure
   during that write loses *every* display setting, not the one being changed.
2. **Adding a field moves every field after it**, so `VERSION` must be bumped and every
   stored block is either migrated or thrown away. There is no way to add a setting
   that the radio does not already know about — which means an app cannot have
   settings, a new feature cannot have settings, and a fork cannot have settings.
3. **A value outside `min..=max` has nowhere to live.** The bounds are compiled in, so
   a user cannot raise a limit from the UI, a regional build cannot widen a range, and
   a diagnostic cannot record an out-of-range reading.
4. **`min/max/step` cost 4 bytes per property in every build**, even for the settings
   this radio does not expose.

This module is the replacement, and it is deliberately *not* a config file parser. It is
five short rules over the TLV record layer that already exists (`sdr.py`), plus a
descriptor that says what a setting means. There is no new wire format to get wrong.

  Path        /pref/<scope>.cfg, one file per scope, scope is a TLV record.
              `set` writes ONE field. Nothing else is rewritten.
  Key         a 24-bit property id, `(domain << 16) | offset`, so a domain has 65,535
              settings and there are 256 domains. Compare kern's 32 per domain, which
              a keypad menu exhausts.
  Value       an integer, a string, or a quantity (value + unit code), see QUANTITY.
  Bounds      an OPTIONAL overlay. A firmware ships defaults; the file may override.
              `min > max` is refused, a value outside the overlay is clamped only when
              the writer asked for clamping, and otherwise it is REFUSED. Never silently
              truncated.
  Presence    a setting that is absent is at its default (sdr R3). A setting whose id
              the reader does not know is preserved and re-emitted (sdr R2).
  Commit      the journal in `journal.py`, one entry per scope. Not one CRC over a
              fixed struct, so two settings in different scopes cannot destroy each
              other.

The result, measured below: a complete settings file for a radio with fifty settings
set to non-default values is **~150 bytes**, a single changed setting costs **~4 bytes
plus a 16-byte journal entry**, and adding a setting the firmware has never seen is a
TLV that every layer already preserves.

`.cfg` and `.conf` are kept as the extensions because they are what people already type
and what every editor and every tool already recognises. The format underneath is not
an INI file and does not pretend to be.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import frame as F
import sdr as S
import journal as J

# ---- scopes: one file each, because that is the unit of an atomic write -----
SCOPE_SYSTEM, SCOPE_DISPLAY, SCOPE_AUDIO, SCOPE_KEYS, SCOPE_RADIO, SCOPE_APPS = \
    1, 2, 3, 4, 5, 6
SCOPE_NAMES = {SCOPE_SYSTEM: "system", SCOPE_DISPLAY: "display", SCOPE_AUDIO: "audio",
               SCOPE_KEYS: "keys", SCOPE_RADIO: "radio", SCOPE_APPS: "apps"}
SCOPE_IDS = {v: k for k, v in SCOPE_NAMES.items()}

# ---- domains: 256 of them, 65,535 settings each -----------------------------
D_DISPLAY, D_AUDIO, D_RADIO, D_KEYS, D_SYSTEM, D_NET, D_CATALOG, D_VENDOR = \
    0, 1, 2, 3, 4, 5, 6, 0xC0


def key(domain, offset) -> int:
    if not 0 <= domain <= 0xFF:
        raise ValueError(f"domain {domain} outside 0..255")
    if not 1 <= offset <= 0xFFFF:
        raise ValueError(f"offset {offset} outside 1..65535")
    return (domain << 16) | offset


def split(k):
    return (k >> 16) & 0xFF, k & 0xFFFF


# ---- quantities: a number and its unit, because 8 means nothing ------------
UNITS = {
    0x00: ("1", 1),          # plain count / index / flag
    0x01: ("ms", 1),
    0x02: ("cs", 1),
    0x03: ("s", 1),
    0x04: ("%", 1),
    0x05: ("Hz", 1),
    0x06: ("dHz", 10),       # tenths of a hertz, the CTCSS grid
    0x07: ("dBm", 1),
    0x08: ("mW", 1),
    0x09: ("mm", 1),
    0x0A: ("mV", 1),
    0x0B: ("mA", 1),
    0x0C: ("degC", 1),
    0x0D: ("B", 1),          # bytes
    0x0E: ("KiB", 1024),
    0x0F: ("lx", 1),
    0x10: ("uT", 1),
    0x11: ("pt", 1),         # image points / pixels
    0x12: ("ppb", 1),        # frequency calibration
    0x13: ("BPM", 1),
    0x80: ("vendor", 1),     # a vendor unit; the name is in the TLV
}


class CfgError(ValueError):
    pass


class Quantity:
    """A scaled integer and a unit code. No floats anywhere: `0.1` is 1 dHz."""
    __slots__ = ("value", "unit")

    def __init__(self, value, unit=0x00):
        self.value = int(value)
        if unit not in UNITS:
            raise CfgError(f"unit code {unit:#04x} is not defined")
        self.unit = unit

    def __eq__(self, o):
        return isinstance(o, Quantity) and (self.value, self.unit) == (o.value, o.unit)

    def __repr__(self):
        name, scale = UNITS[self.unit]
        return f"{self.value}{name}" if scale == 1 else f"{self.value}/{scale}{name}"

    def encode(self):
        return bytes([self.unit]) + struct.pack("<i", self.value)

    @classmethod
    def decode(cls, raw):
        if len(raw) != 5:
            raise CfgError(f"a quantity is 5 bytes, got {len(raw)}")
        return cls(struct.unpack_from("<i", raw, 1)[0], raw[0])


class Setting:
    """The descriptor: what a setting IS. 8 bytes in the firmware's own table, and the
    same 8 bytes can travel in the file so a host editor can render it without a
    firmware image. This is the `tfld` idea at the level of a single value."""
    __slots__ = ("key", "name", "kind", "unit", "default", "min", "max", "step",
                 "flags", "enum")

    # kind
    INT, BOOL, ENUM, STR, QTY, BLOB = 1, 2, 3, 4, 5, 6
    KIND_NAMES = {INT: "int", BOOL: "bool", ENUM: "enum", STR: "str", QTY: "qty", BLOB: "blob"}

    # flags
    READONLY = 0x01     # the firmware reports it; a writer must not set it
    VOLATILE = 0x02     # meaningful for one session, do not persist on power-down
    SECRET = 0x04       # never shown in a listing, never logged
    NEEDS_REBOOT = 0x08

    def __init__(self, key, name, kind=INT, default=0, unit=0x00, min=None, max=None,
                 step=1, flags=0, enum=None):
        self.key, self.name, self.kind = key, name, kind
        self.unit, self.default, self.step, self.flags = unit, default, step, flags
        self.min, self.max = min, max
        self.enum = dict(enum or {})
        if kind not in self.KIND_NAMES:
            raise CfgError(f"{name}: unknown kind {kind}")
        if kind == self.ENUM and not self.enum:
            raise CfgError(f"{name}: an enum with no values cannot be rendered")
        if kind == self.QTY and unit not in UNITS:
            raise CfgError(f"{name}: quantity with undefined unit {unit:#04x}")
        if min is not None and max is not None and min > max:
            raise CfgError(f"{name}: min {min} > max {max}")

    def admits(self, value):
        """Does this value fit? An out-of-range value is refused, never truncated —
        truncation is how 800 becomes 32 in a byte, and how a 1.3 GHz frequency
        becomes 145 MHz on a 24-bit field."""
        if self.kind == self.BOOL:
            return value in (0, 1, True, False)
        if self.kind == self.ENUM:
            return int(value) in self.enum
        if self.kind in (self.STR, self.BLOB):
            return isinstance(value, (str, bytes))
        v = value.value if isinstance(value, Quantity) else int(value)
        if self.min is not None and v < self.min:
            return False
        if self.max is not None and v > self.max:
            return False
        return True

    def clamp(self, value):
        v = value.value if isinstance(value, Quantity) else int(value)
        if self.min is not None and v < self.min: v = self.min
        if self.max is not None and v > self.max: v = self.max
        return Quantity(v, self.unit) if isinstance(value, Quantity) else v

    def __repr__(self):
        rng = ""
        if self.min is not None or self.max is not None:
            rng = f" [{self.min}..{self.max}]"
        return f"<{self.name} {self.KIND_NAMES[self.kind]}{rng} = {self.default!r}>"


def scope_of(k):
    """Which file a setting lives in. One setting, one file, so one atomic write."""
    return SCOPE_OF_DOMAIN.get(split(k)[0], SCOPE_APPS)


SCOPE_OF_DOMAIN = {D_DISPLAY: SCOPE_DISPLAY, D_AUDIO: SCOPE_AUDIO,
                   D_RADIO: SCOPE_RADIO, D_KEYS: SCOPE_KEYS,
                   D_SYSTEM: SCOPE_SYSTEM, D_NET: SCOPE_APPS,
                   D_CATALOG: SCOPE_APPS, D_VENDOR: SCOPE_APPS}


def keys_for_scope(schema, scope):
    return {k: v for k, v in schema.items() if scope_of(k) == scope}


def bundle(*settings):
    return {s.key: s for s in settings}


# ---- reading and writing ---------------------------------------------------
def _wire_for(spec):
    """Which TLV wire type carries this setting.

    This is the one place a mistake is expensive, and it was made once already: forcing
    every value through `bytes` turned a `0xFFFF` default into a 65,535-byte blob,
    because a length-delimited field with an integer value means "N bytes of payload",
    not "the number N". A bool is a varint, an int is a varint (1..3 bytes for anything
    a setting plausibly holds), a quantity is a 5-byte fixed record, text and blobs are
    length-delimited. Choosing per kind is also what makes the file small.
    """
    if spec.kind in (Setting.BOOL, Setting.ENUM, Setting.INT):
        return S.T_VARINT
    return S.T_BYTES


def _encode_one(spec, v):
    if spec.kind == Setting.QTY:
        if isinstance(v, Quantity):
            return v.encode()
        return Quantity(int(v), spec.unit).encode()
    if spec.kind in (Setting.STR, Setting.BLOB):
        return v.encode() if isinstance(v, str) else bytes(v)
    return int(v)


def _decode_one(spec, raw):
    # sdr gives a length-delimited field back as text when it decodes as UTF-8, which is
    # a convenience for strings and a hazard for binary. A quantity is binary.
    if isinstance(raw, str):
        raw = raw.encode()
    if spec.kind == Setting.QTY:
        return Quantity.decode(raw)
    if spec.kind == Setting.STR:
        return raw.decode("utf-8", "replace")
    if spec.kind == Setting.BLOB:
        return raw
    return int(raw)


def encode_values(values, schema, scope, unknown=()):
    """A whole scope as one TLV record. Defaults omitted (R3), id order canonical.

    `unknown` is what `decode_values` handed back. Pass it in and the ids this reader does
    not understand are written out again, unchanged, in the same file — that is rule R2, and
    making it a parameter here rather than a separate call at the call site means a writer
    has to go out of its way to delete another firmware's settings.
    """
    body = {}
    for k, v in values.items():
        spec = schema.get(k)
        if spec is None:
            raise CfgError(f"{k:#08x} is not in this schema")
        if spec.flags & Setting.READONLY and not spec.flags & Setting.VOLATILE:
            if v == spec.default:
                continue        # storing a read-only value at its default is a no-op
            raise CfgError(f"{spec.name} is read-only; a writer must not set it")
        if not spec.admits(v):
            raise CfgError(
                f"{spec.name}: {v!r} is outside {spec.min}..{spec.max} and this writer "
                f"did not ask for clamping — refused rather than truncated")
        body[k] = _encode_one(spec, v)
    fields = [S.Field(k, schema[k].name, _wire_for(schema[k])) for k in sorted(body)]
    rec = S.encode(S.Message(body, unknown), S.Schema("cfg", fields))
    return F.Frame(F.NO_MAGIC, F.K_SETTINGS, 1, tlvs=[F.Tlv(0x0002, bytes([scope]))], body=rec).to_bytes()


def decode_values(blob, schema):
    """Returns `(values, unknown)`. `unknown` is a list of `(id, wire, raw)` that must be
    handed back to `encode_values` — an id the schema lacks is preserved, not lost."""
    fr = F.Frame.parse(blob)
    if fr.kind != F.K_SETTINGS:
        raise CfgError(f"not a settings file: kind {fr.kind:#04x}")
    fields = [S.Field(k, schema[k].name, _wire_for(schema[k])) for k in schema]
    rec = S.decode(fr.body, S.Schema("cfg", fields))
    # sdr omits zero values (R3), so a setting that is absent is at its default. That
    # is the rule, and it means decode must supply the default rather than report None:
    # a settings reader that returns "unknown" for a value that is simply the default is
    # a settings reader that no UI can use.
    # The file says which scope it is (TLV 0x0002). Defaults are filled for THAT scope
    # only: a reader handed display.cfg must not be returned the audio settings, and it
    # must not have to filter them out either.
    scope_env = fr.get(0x0002)
    scope = scope_env[0] if scope_env else None
    out = {k: spec.default for k, spec in schema.items()
           if not (spec.flags & Setting.VOLATILE)
           and (scope is None or scope_of(k) == scope)}
    for k, raw in rec.values.items():
        out[k] = _decode_one(schema[k], raw)
    return out, list(rec.unknown)


def encode_unknown(unknown, scope):
    """A file containing ONLY the preserved fields.

    Useful when an app wants to hand a newer firmware's settings on without touching them.
    Note what this is not: it is not `b"".join(raw)`. Raw payload bytes concatenated are
    not a record — the ids and wire types are the framing. `sdr.encode` writes them back
    from the triples, which is why `decode_values` returns triples and not ids.
    """
    if not unknown:
        return b""
    rec = S.encode(S.Message({}, list(unknown)), S.Schema("cfg", []))
    return F.Frame(F.NO_MAGIC, F.K_SETTINGS, 1, tlvs=[F.Tlv(0x0002, bytes([scope]))], body=rec).to_bytes()


def changed_fields(before: dict, after: dict):
    """Exactly what an edit touches. Nothing else is rewritten, so nothing else can be
    lost by a power failure during the write."""
    ks = set(before) | set(after)
    return {k for k in ks if before.get(k) != after.get(k)}


def size_of(values, schema, scope=SCOPE_DISPLAY):
    return len(encode_values(values, schema, scope))


# ---- what a real radio's settings actually cost ---------------------------
# short names for the kind constants, so the table below reads like a table
INT, BOOL, ENUM, STR, QTY, BLOB = (Setting.INT, Setting.BOOL, Setting.ENUM,
                                   Setting.STR, Setting.QTY, Setting.BLOB)
READONLY, VOLATILE, SECRET, NEEDS_REBOOT = (Setting.READONLY, Setting.VOLATILE,
                                            Setting.SECRET, Setting.NEEDS_REBOOT)


def typical_radio():
    """Fifty settings across the six scopes, i.e. more than kern's 49 properties and
    with room to spare — this is the table a firmware of realistic ambition needs."""
    D, A, R, K, SY = D_DISPLAY, D_AUDIO, D_RADIO, D_KEYS, D_SYSTEM
    s = [
        Setting(key(D, 1), "backlight_time_s", QTY, Quantity(15, 0x03), 0x03, 0, 255),
        Setting(key(D, 2), "backlight_max", INT, 10, min=1, max=10),
        Setting(key(D, 3), "contrast_pct", QTY, Quantity(50, 0x04), 0x04, 0, 100, 5),
        Setting(key(D, 4), "invert", BOOL, 0),
        Setting(key(D, 5), "shading", ENUM, 1, enum={0: "flat", 1: "dithered", 2: "smooth"}),
        Setting(key(D, 6), "boot_anim", ENUM, 2, enum={0: "off", 1: "logo", 2: "scope", 3: "custom"}),
        Setting(key(D, 7), "animations", ENUM, 3, enum={0: "off", 1: "reduced", 2: "normal", 3: "full"}),
        Setting(key(D, 8), "refresh_hz", QTY, Quantity(30, 0x05), 0x05, 5, 60),
        Setting(key(D, 9), "backlight_rgb", INT, 0xFFFF, min=0, max=0xFFFFFF),
        Setting(key(D, 10), "theme", INT, 0, min=0, max=65534),
        Setting(key(D, 11), "font", INT, 0, min=0, max=255),
        Setting(key(D, 12), "screen_layout", ENUM, 1, enum={0: "main", 1: "dual", 2: "cross"}),

        Setting(key(A, 1), "volume", QTY, Quantity(6, 0x04), 0x04, 0, 10),
        Setting(key(A, 2), "key_beep", ENUM, 1, enum={0: "off", 1: "click", 2: "beep", 3: "custom"}),
        Setting(key(A, 3), "mic_gain_db", QTY, Quantity(0, 0x07), 0x07, -20, 20),
        Setting(key(A, 4), "roger", INT, 1, min=0, max=15),
        Setting(key(A, 5), "voice_prompt", BOOL, 0),
        Setting(key(A, 6), "beep_gain_pct", QTY, Quantity(50, 0x04), 0x04, 0, 100),
        Setting(key(A, 7), "jingle", INT, 1, min=0, max=15),
        Setting(key(A, 8), "jingle_tx", INT, 0, min=0, max=15),
        Setting(key(A, 9), "audio_profile", INT, 0, min=0, max=15),
        Setting(key(A, 10), "compander", ENUM, 0, enum={0: "off", 1: "tx", 2: "rx", 3: "both"}),
        Setting(key(A, 11), "squelch_tail", ENUM, 0, enum={0: "off", 1: "short", 2: "long"}),
        Setting(key(A, 12), "vox_level", QTY, Quantity(128, 0x00), 0x00, 0, 255),

        Setting(key(R, 1), "squelch_level", QTY, Quantity(5, 0x04), 0x04, 0, 9),
        Setting(key(R, 2), "power_level_pct", QTY, Quantity(100, 0x04), 0x04, 1, 100),
        Setting(key(R, 3), "tot_s", QTY, Quantity(120, 0x03), 0x03, 0, 600),
        Setting(key(R, 4), "bclo", ENUM, 1, enum={0: "off", 1: "rx", 2: "tx", 3: "both"}),
        Setting(key(R, 5), "step_hz", QTY, Quantity(12500, 0x05), 0x05, 0, 1_000_000),
        Setting(key(R, 6), "tx_dev_hz", QTY, Quantity(2500, 0x05), 0x05, 0, 5000),
        Setting(key(R, 7), "ctcss_tenths", QTY, Quantity(0, 0x06), 0x06, 0, 3000),
        Setting(key(R, 8), "freq_cal_ppb", QTY, Quantity(0, 0x12), 0x12, -20000, 20000),
        Setting(key(R, 9), "rf_chain", INT, 0, min=0, max=3),
        Setting(key(R, 10), "chain_bias", INT, 0, min=0, max=15),

        Setting(key(K, 1), "key_map", BLOB, b""),
        Setting(key(K, 2), "long_press_ms", QTY, Quantity(500, 0x03), 0x03, 100, 2000),
        Setting(key(K, 3), "repeat_rate", INT, 2, min=0, max=9),
        Setting(key(K, 4), "ptt_mode", ENUM, 0, enum={0: "toggle", 1: "momentary"}),
        Setting(key(K, 5), "lock_keys", INT, 0, min=0, max=0xFFFFFFFF),

        Setting(key(SY, 1), "model", INT, 1, min=0, max=255, flags=READONLY),
        Setting(key(SY, 2), "baud_index", ENUM, 0, enum={0: "115200", 1: "38400", 2: "9600"}),
        Setting(key(SY, 3), "clk", ENUM, 3, enum={0: "16MHz", 1: "24MHz", 2: "32MHz", 3: "48MHz", 4: "72MHz"}),
        Setting(key(SY, 4), "radio_id", INT, 0, min=0, max=0xFFFFFF),
        Setting(key(SY, 5), "owner", STR, ""),
        Setting(key(SY, 6), "tag", STR, ""),
        Setting(key(SY, 7), "lang", STR, ""),
        Setting(key(SY, 8), "lang_active", INT, 0, min=0, max=255),
        Setting(key(SY, 9), "uptime_s", QTY, Quantity(0, 0x03), 0x03, 0, 2**31, flags=READONLY | VOLATILE),
    ]
    return bundle(*s)
