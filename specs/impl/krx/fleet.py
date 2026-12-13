"""Which package class a real radio needs — derived from the outreach tracker.

`research/taiko-targets.csv` is the target list from the user's Open Taiko
outreach tracker sheet (97 rows as of 2026-12-07, plus six Android-class rows
this study added, marked `W20-*`). The point of this module is that the
platform matrix in `specs/ABI.md` §6 is not a guess: every row is a radio
somebody has offered to ship us, and each one is reduced to the two numbers that
decide which package class it can run.

The reduction is deliberately tiny, because that is the claim: **a package class
is decided by `(exec_in_place, flash_mapped)` and by nothing else.** Everything
else about these radios — the display, the band, the protocol — is the app's
problem.
"""

import csv
import os

import platform as _platmod  # local module
from platform import PLATFORMS, Platform

CSV = os.path.join(os.path.dirname(__file__), "..", "..", "research",
                   "taiko-targets.csv")

# Which family in `platform.PLATFORMS` a tracker row belongs to, by company.
# An unknown company gets `None` and is reported as unclassified rather than
# guessed at: the tracker has 84 brands and this table has 15 families, and
# pretending the mapping is total would be the same defect as an unclaimed
# header byte.
FAMILY = {
    # kern's own three, and the BK4819 family they share
    "Quansheng": "UV-K1 / UV-K5v3 / K10 Pro", "Talkpod": "UV-K1 / UV-K5v3 / K10 Pro", "Baofeng": "UV-K1 / UV-K5v3 / K10 Pro",
    "Abbree": "UV-K1 / UV-K5v3 / K10 Pro", "Puxing": "UV-K1 / UV-K5v3 / K10 Pro", "QYT": "UV-K1 / UV-K5v3 / K10 Pro",
    "Lianchang (LANCHONLH)": "UV-K1 / UV-K5v3 / K10 Pro", "SenHaiX (Fujian)": "UV-K1 / UV-K5v3 / K10 Pro",
    "Zastone": "UV-K1 / UV-K5v3 / K10 Pro", "KSUN": "UV-K1 / UV-K5v3 / K10 Pro", "Iradio": "UV-K1 / UV-K5v3 / K10 Pro",
    "Leixen": "UV-K1 / UV-K5v3 / K10 Pro", "Radtel": "UV-K1 / UV-K5v3 / K10 Pro", 
    # STM32-class DMR handhelds
    "TIDRADIO": "MD-380 / MD-UV380 / RT3S", "Retevis": "MD-380 / MD-UV380 / RT3S",
    "Radioddity": "MD-380 / MD-UV380 / RT3S", "BTech": "MD-380 / MD-UV380 / RT3S",
    "AnyTone / Qixiang": "MD-380 / MD-UV380 / RT3S", "TYT Electronics": "MD-380 / MD-UV380 / RT3S",
    "Wouxun": "MD-380 / MD-UV380 / RT3S", "Alinco": "MD-380 / MD-UV380 / RT3S",
    "Kydera": "MD-380 / MD-UV380 / RT3S", "BelFone": "MD-380 / MD-UV380 / RT3S",
    "RCA": "MD-380 / MD-UV380 / RT3S", "Juston (HYDX)": "MD-380 / MD-UV380 / RT3S",
    "Vero": "MD-380 / MD-UV380 / RT3S", "Connect Systems": "MD-380 / MD-UV380 / RT3S",
    "Nanfone (Xinwei Electronic)": "MD-380 / MD-UV380 / RT3S",
    "HamGeek": "MD-380 / MD-UV380 / RT3S", "Socotran": "MD-380 / MD-UV380 / RT3S",
    "Dynascan (Pihernz ES)": "MD-380 / MD-UV380 / RT3S",
    "Winnertech (Korea)": "MD-380 / MD-UV380 / RT3S",
    # GD-77 / MD-UV380 board with the AT1846S
    "GD-77": "GD-77 / DM-1801", "Midland": "GD-77 / DM-1801",
    "Maas": "GD-77 / DM-1801", "Caltta": "GD-77 / DM-1801",
    # M17 hardware
    "Module17": "Module17", "M17_3310": "M17_3310 mainboard",
    "Connect Systems ": "Module17",
    # the ones that are a different problem entirely
    "Anysecu": "LinHT (Linux SDR)", "Inrico (Shenzhen)": "LinHT (Linux SDR)",
    "Icom (Japan)": "closed", "Kenwood / JVCKENWOOD": "closed",
    "Yaesu Musen (Japan)": "closed", "Motorola": "closed",
    "Hytera": "closed", "Sepura": "closed", "Tait": "closed",
    "Simoco": "closed", "Entel": "closed", "Teltronic": "closed",
    "Aselsan": "closed", "CELETRA": "closed", "Victel": "closed",
    "Kirisun": "closed", "Excera": "closed", "Samhoo": "closed",
    "MYT Electronics": "closed", "BK Technologies": "closed",
    "Maxon": "closed", "Ritron Inc": "closed", "Sphere Com Services": "closed",
    "Standard Horizon": "closed", "President": "closed", "Navicom": "closed",
    "Radmor": "closed", "MESIT": "closed", "RFinder": "closed",
    "SFE": "closed", "E-TECH": "closed", "Wange": "closed",
    "AKL": "closed", "ABELL": "closed", "Lisheng": "closed",
    "Covalue": "closed", "Yanton": "closed", "Tenway": "closed",
    "AE Telelink": "closed", "Iconet/Talk PRO": "closed",
    "Sifang": "closed", "Surya Telecom": "closed", "Vertel Digital": "closed",
    "XRadio": "closed",
    "HQT": "closed", "DRC Thailand": "closed",
    "Wuhan New Technology Communications": "closed",
    "BridgeCom": "closed", "Rexon": "closed", "Triaxon (India)": "unknown",
}

ANDROID = {"W20-1", "W20-2", "W20-3", "W20-4", "W20-5", "W20-6"}


def _platform(name):
    for p in PLATFORMS:
        if p.name == name:
            return p
    return None


def load():
    rows = list(csv.DictReader(open(CSV, encoding="utf-8")))
    for r in rows:
        r["family"] = FAMILY.get(r["company"])
        r["android"] = r["id"] in ANDROID
    return rows


def summary():
    """Counts and, for the open families, what a 300 KiB app costs to start."""
    rows = load()
    out = {"targets": len(rows), "classified": 0, "unclassified": [],
           "families": {}, "android": 0, "closed": 0}
    for r in rows:
        if r["android"]:
            out["android"] += 1
            continue
        fam = r["family"]
        if fam is None:
            out["unclassified"].append((r["id"], r["company"]))
            continue
        out["classified"] += 1
        if fam == "closed":
            out["closed"] += 1
        d = out["families"].setdefault(fam, {"n": 0, "brands": set()})
        d["n"] += 1
        d["brands"].add(r["company"].strip())
    return out


def large_app_cost():
    """For every open family, the start cost of a 300 KiB package.

    `reads_for` is the platform's own method: 1 for anything memory-mapped,
    `bytes / read_unit` for a store behind a shift register.
    """
    rows = []
    for p in PLATFORMS:
        n = p.reads_for(300 * 1024)
        rows.append((p.name, p.exec_in_place, p.flash_mapped, n,
                     n == 1))
    return rows


if __name__ == "__main__":
    s = summary()
    print(f"{s['targets']} targets: {s['classified']} classified "
          f"({s['closed']} closed-firmware), {len(s['unclassified'])} "
          f"unclassified, {s['android']} Android")
    for fam, d in sorted(s["families"].items(), key=lambda kv: -kv[1]["n"]):
        if fam == "closed":
            continue
        print(f"  {fam:20s} {d['n']:3d} rows / {len(d['brands']):2d} brands")
    print("unclassified:", s["unclassified"])
