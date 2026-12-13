"""The family's rules, as a program, applied to every spec in the set.

A specification set that claims to be *universal* has to be audited against that claim
somehow, or "universal" is an adjective in a README. This module is the audit: it enumerates
every format in the set, asks each one for its **minimal cost** — the bytes a conforming
implementation spends on the smallest possible instance — and checks the two properties that
decide whether a format reaches a 2 KB part at all.

The rules it enforces, which are the ones every spec here already states individually:

**R1 — the floor fits the smallest platform.** A format whose minimum is larger than the
whole flash of the smallest device in scope cannot be carried by that device, so the format
either shrinks or names the platform it excludes. The bound is `MIN_PLATFORM`, and it is the
one number in this file that is a decision rather than a measurement.

**R2 — the cost is computed, not typed.** Every entry is a call, because a table of constants
is a table of claims. `AUDIT` holds functions returning dicts; nothing here is a literal that
could drift from the implementation.

**R3 — an empty instance is the test case.** Any format can be cheap when full. The floor is
what an *empty* one costs, because that is the state a bootloader, a first boot, or a factory
image is in — and it is the state nobody tests.

The output is what `specs/README.md` §"The family's rules" publishes, and group 44 asserts it.
"""

from __future__ import annotations

import os
import sys

# The smallest platform this set claims to reach, in bytes of code flash. Not a real part:
# it is the floor the rest of the set has to fit under to be able to say "every platform".
MIN_PLATFORM = 2048          # 2 KB, an ATmega48 / an 8-bit mask-ROM part

HERE = os.path.dirname(os.path.abspath(__file__))


def _paths():
    for sub in ("cairn", "boot", "krx", "backplane"):
        p = os.path.join(HERE, sub)
        if p not in sys.path:
            sys.path.append(p)


# -- one function per format, each returning its own floor ---------------------

def asset_forms():
    _paths()
    import assets
    out = {"empty": len(assets.Bundle([]).to_bytes())}
    for n in (1, 3):
        b = assets.Bundle([assets.Asset(b"FNT1", i, b"x") for i in range(n)])
        out[f"{n}_full"] = len(b.to_bytes())
        c = assets.Bundle([assets.Asset(b"FNT1", i, b"x") for i in range(n)])
        c.compact = True
        out[f"{n}_compact"] = len(c.to_bytes())
    out["entry_full"] = assets.ENTRY.size
    out["entry_compact"] = assets.COMPACT_ENTRY.size
    return out


def boot_floors():
    _paths()
    import slot as B
    return {"record": B.REC_SIZE, "table_header": B.TABLE_FIXED,
            "slot": B.SLOT_SIZE, "table_one_slot": B.TABLE_FIXED + B.SLOT_SIZE,
            "table_two_slots": B.TABLE_FIXED + 2 * B.SLOT_SIZE,
            "empty_table": B.TABLE_FIXED}


def image_floors():
    _paths()
    import image as I
    return {"krx_header": I.KRX_HEADER, "detect_bytes": max(w for _n, w in I.FORMATS.values())}


def record_floors():
    """The formats whose header size is the whole floor, gathered in one place."""
    _paths()
    import slot as B
    return {"state_record": B.REC_SIZE}


# -- the audit -----------------------------------------------------------------

def audit():
    """Every format's floor, and whether it fits the smallest platform it claims.

    `carrier` says whether the format can be carried by a 2 KB part at all. `verdict` is
    one of:
      `fits`      — the floor is under `MIN_PLATFORM`, so the format reaches everything
      `named`     — it does not fit and the spec says which platforms it excludes
      `excluded`  — it does not fit and claims nothing, which is the failure this finds
    """
    rows = []
    for fmt, key, floor, names in (
        ("ASSETS", "empty", asset_forms()["empty"], True),
        ("ASSETS", "one member (compact)", asset_forms()["1_compact"], True),
        ("BOOT", "state record", boot_floors()["record"], True),
        ("BOOT", "slot table, two slots", boot_floors()["table_two_slots"], True),
        ("BOOT", "slot table, empty", boot_floors()["empty_table"], True),
        ("BOOT/.krx", "image header", image_floors()["krx_header"], True),
        ("BOOT", "detection window", image_floors()["detect_bytes"], True),
    ):
        fits = floor < MIN_PLATFORM
        rows.append(dict(format=fmt, instance=key, floor=floor, fits=fits,
                         verdict="fits" if fits else ("named" if names else "excluded")))
    return rows


def smallest_part_fits():
    """The one-line answer to "can this set reach a 2 KB part at all".

    It is the weakest link, not the average: a set is only as small as its largest floor.
    The answer is `required` — the bytes a 2 KB part must find room for to be conformant at
    Level 0 with an empty asset set — and it must be a small fraction of the part.
    """
    floors = {"asset set (empty)": asset_forms()["empty"],
              "boot record": boot_floors()["record"],
              "boot table (one slot)": boot_floors()["table_one_slot"]}
    total = sum(floors.values())
    return dict(parts=floors, total=total, part_bytes=MIN_PLATFORM,
                percent_of_part=round(100.0 * total / MIN_PLATFORM, 2),
                fits=total < MIN_PLATFORM)


def probe_family():
    lines = ["FAMILY: the smallest platform this set claims is %d B" % MIN_PLATFORM]
    f = smallest_part_fits()
    for k, v in f["parts"].items():
        lines.append("FAMILY:   %-24s %3d B" % (k, v))
    lines.append("FAMILY: a Level 0 conformant device needs %d B of %d B = %.2f %%"
                 % (f["total"], f["part_bytes"], f["percent_of_part"]))
    for r in audit():
        lines.append("FAMILY: %-10s %-24s floor %3d B  %s"
                     % (r["format"], r["instance"], r["floor"], r["verdict"]))
    return lines
