#!/usr/bin/env python3
"""SPEC-0004 codeplug source validator — reference conformance tool (host-side).

Demonstrates the six normative validation layers of SPEC-0004:
  1. Schema shape            (JSON Schema 2020-12)
  2. Cross-reference integrity (zones/scan lists reference real channels)
  3. Duplicate detection     (channel names must be unique)
  4. Frequency sanity        (RX/TX plausibility, split vs simplex)
  5. Band-plan compliance    (ITU Region 1/2/3, pluggable)
  6. Capability projection   (what a target radio would truncate/drop)

Usage:
  python3 validate_codeplug.py codeplug-example.toml [--target ht-1] [--region ITU-R1]

Exit codes: 0 = valid (possibly with warnings), 1 = errors present.

This is deliberately stdlib-only apart from `jsonschema`, so that CHIRP/qdmr
maintainers can vendor it as a pre-commit hook without a dependency tree.
"""
import argparse
import json
import os
import sys
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))

# --- Minimal band plan (ITU R1 amateur allocations, MHz) --------------------
# Not exhaustive; illustrates the pluggable-validator interface of SPEC-0004 §2.3.
BAND_PLANS = {
    "ITU-R1": [(28.0, 29.7), (50.0, 52.0), (144.0, 146.0), (430.0, 440.0),
               (1240.0, 1300.0), (2300.0, 2450.0), (5650.0, 5850.0)],
    "ITU-R2": [(28.0, 29.7), (50.0, 54.0), (144.0, 148.0), (420.0, 450.0),
               (1240.0, 1300.0), (2400.0, 2450.0)],
    "ITU-R3": [(28.0, 29.7), (50.0, 54.0), (144.0, 148.0), (430.0, 440.0),
               (1260.0, 1300.0), (2400.0, 2450.0)],
}

# --- Target capability profiles (what a radio can actually hold) ------------
TARGETS = {
    "ht-1":   {"name_len": 8,  "channels": 128, "modes": ["FM"], "bands": [(136.0, 174.0), (400.0, 480.0)],
               "power_steps": [1.0, 5.0], "zones": True, "ctcss": True, "dcs": True},
    "ht-pro": {"name_len": 16, "channels": 1024, "modes": ["FM", "AM"], "bands": [(136.0, 174.0), (400.0, 480.0)],
               "power_steps": [0.5, 1.0, 2.5, 5.0], "zones": True, "ctcss": True, "dcs": True},
}


class Report:
    def __init__(self):
        self.errors, self.warnings, self.info = [], [], []

    def err(self, m): self.errors.append(m)
    def warn(self, m): self.warnings.append(m)
    def note(self, m): self.info.append(m)

    def ok(self): return not self.errors


def load(path):
    with open(path, "rb") as f:
        return tomllib.load(f)


def check_schema(doc, r: Report):
    try:
        import jsonschema
    except ImportError:
        r.warn("jsonschema not installed — shape checks skipped")
        return
    schema = json.load(open(os.path.join(HERE, "codeplug-v1.schema.json")))
    v = jsonschema.Draft202012Validator(schema)
    found = 0
    # Report every violation, not just the first — a validator that stops at
    # the first error wastes the user's edit cycle.
    for e in sorted(v.iter_errors(doc), key=lambda x: list(x.absolute_path)):
        loc = "/".join(str(p) for p in e.absolute_path) or "<root>"
        r.err(f"schema: {loc}: {e.message}")
        found += 1
    if found == 0:
        r.note("schema: valid")


def check_integrity(doc, r: Report):
    names = [c.get("name", "<unnamed>") for c in doc.get("channels", []) if isinstance(c, dict)]
    if len(names) != len(set(names)):
        dupes = {n for n in names if names.count(n) > 1}
        r.err(f"integrity: duplicate channel names: {sorted(dupes)}")
    nset = set(names)
    for zone, members in doc.get("zones", {}).items():
        for m in members:
            if m not in nset:
                r.err(f"integrity: zone '{zone}' references unknown channel '{m}'")
    for sl, members in doc.get("scan_lists", {}).items():
        for m in members:
            if m not in nset:
                r.err(f"integrity: scan list '{sl}' references unknown channel '{m}'")
    contacts = {c["name"] for c in doc.get("dmr", {}).get("contacts", [])}
    for c in doc.get("channels", []):
        z = c.get("zone")
        if z and z not in doc.get("zones", {}):
            r.err(f"integrity: channel '{c['name']}' has unknown zone '{z}'")
        d = c.get("dmr")
        if c.get("mode") == "DMR" and not d:
            r.err(f"integrity: DMR channel '{c['name']}' has no dmr sub-table")
        if d and d.get("contact") and contacts and d["contact"] not in contacts:
            r.err(f"integrity: channel '{c['name']}' references unknown contact '{d['contact']}'")
    if not r.errors:
        r.note("integrity: all cross-references resolve")


def check_frequencies(doc, r: Report):
    for c in doc.get("channels", []):
        if not isinstance(c, dict) or "rx_freq" not in c or "tx_freq" not in c:
            r.err(f"freq: channel '{c.get('name', '<unnamed>')}' missing rx_freq/tx_freq")
            continue
        rx, tx = c["rx_freq"], c["tx_freq"]
        if rx <= 0 or tx <= 0:
            r.err(f"freq: '{c['name']}' has non-positive frequency")
            continue
        shift = round(tx - rx, 4)
        is_sat = bool(c.get("satellite"))
        if not is_sat and c.get("mode") in ("FM", "DMR") and shift != 0 and abs(shift) not in (0.6, 1.6, 5.0, 7.6, 9.4):
            r.warn(f"freq: '{c['name']}' non-standard split {shift:+.4f} MHz")
        if c.get("satellite"):
            sat = c["satellite"]
            try:
                dl, ul = float(sat["downlink"]), float(sat["uplink"])
                if abs(dl - rx) > 0.0005 or abs(ul - tx) > 0.0005:
                    r.err(f"freq: '{c['name']}' satellite fields disagree with rx/tx")
            except (KeyError, ValueError):
                r.err(f"freq: '{c['name']}' malformed satellite block")


def check_bandplan(doc, r: Report, region: str):
    plan = BAND_PLANS.get(region)
    if not plan:
        r.warn(f"bandplan: unknown region '{region}', skipped")
        return
    for c in doc.get("channels", []):
        tx = c.get("tx_freq")
        if not isinstance(tx, (int, float)):
            continue
        if not any(lo <= tx <= hi for lo, hi in plan):
            r.err(f"bandplan[{region}]: '{c['name']}' TX {tx} MHz outside amateur allocations")
    if not any(m.startswith("bandplan") for m in r.errors):
        r.note(f"bandplan[{region}]: all TX frequencies within allocation")


def project(doc, r: Report, target_name: str):
    t = TARGETS.get(target_name)
    if not t:
        r.warn(f"target: unknown '{target_name}', skipped projection")
        return
    kept, dropped = 0, []
    for c in doc.get("channels", []):
        name = c.get("name", "<unnamed>")
        if c.get("mode") not in t["modes"]:
            dropped.append(f"{name} (mode {c['mode']} unsupported)")
            r.warn(f"project[{target_name}]: DROP '{name}' — mode {c['mode']} unsupported")
            continue
        tx = c.get("tx_freq")
        if not isinstance(tx, (int, float)):
            continue
        if not any(lo <= tx <= hi for lo, hi in t["bands"]):
            dropped.append(f"{name} (TX out of radio bands)")
            r.warn(f"project[{target_name}]: DROP '{name}' — TX {tx} MHz outside radio bands")
            continue
        if len(name) > t["name_len"]:
            r.warn(f"project[{target_name}]: TRUNCATE '{name}' -> '{name[:t['name_len']]}'")
        if c.get("power") is not None and c["power"] not in t["power_steps"]:
            nearest = min(t["power_steps"], key=lambda p: abs(p - c["power"]))
            r.info(f"project[{target_name}]: MAP power {c['power']}W -> {nearest}W for '{name}'")
        kept += 1
    if kept > t["channels"]:
        r.err(f"project[{target_name}]: {kept} channels exceeds capacity {t['channels']}")
    r.note(f"project[{target_name}]: {kept} kept, {len(dropped)} dropped (source file unmodified)")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("path")
    ap.add_argument("--target", default=None)
    ap.add_argument("--region", default=None)
    a = ap.parse_args()

    doc = load(a.path)
    r = Report()
    region = a.region or doc.get("meta", {}).get("region", "ITU-R1")

    # Every layer runs even when an earlier one fails: a report that lists all
    # problems at once is worth far more than fail-fast on the first error.
    check_schema(doc, r)
    check_integrity(doc, r)
    check_frequencies(doc, r)
    check_bandplan(doc, r, region)
    if a.target:
        project(doc, r, a.target)

    for m in r.errors: print(f"ERROR   {m}")
    for m in r.warnings: print(f"WARNING {m}")
    for m in r.info: print(f"ok      {m}")
    print(f"\n{'FAIL' if not r.ok() else 'PASS'}: {len(r.errors)} errors, "
          f"{len(r.warnings)} warnings, {len(r.info)} checks passed")
    return 0 if r.ok() else 1


if __name__ == "__main__":
    sys.exit(main())
