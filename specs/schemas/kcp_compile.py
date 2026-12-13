#!/usr/bin/env python3
"""SPEC-0004 reference compiler: Universal Codeplug source (TOML) -> .kcp binary.

Demonstrates that the two-layer architecture is implementable end-to-end:
  source TOML  --[validate + project]-->  deterministic .kcp  --[parse]-->  model

Determinism guarantee (SPEC-0004 §2.1): the same source compiled for the same
target produces byte-identical output. No timestamps, no hash ordering, no
floats on the wire — frequencies are integer dekahertz.

Usage:
  python3 kcp_compile.py codeplug-example.toml -o out.kcp --target ht-1
  python3 kcp_compile.py out.kcp --parse        # round-trip verification
"""
import argparse
import struct
import sys
import tomllib

MAGIC = b"KCP1"
HDR_SIZE, CHAN_LOG2, ZONE_LOG2, CONTACT_LOG2 = 64, 6, 5, 5
MODE_IDX = {"FM": 0, "AM": 1, "SSB": 2, "CW": 3, "DMR": 4, "M17": 5, "FreeDV": 6}
MODE_NAME = {v: k for k, v in MODE_IDX.items()}

TARGETS = {
    "ht-1":   {"name_len": 8,  "channels": 128,  "modes": ["FM"],
               "bands": [(136.0, 174.0), (400.0, 480.0)],
               "power": [1.0, 5.0]},
    "ht-pro": {"name_len": 16, "channels": 1024, "modes": ["FM", "AM", "DMR"],
               "bands": [(136.0, 174.0), (400.0, 480.0)],
               "power": [0.5, 1.0, 2.5, 5.0]},
}

# --- CRC32C (same polynomial as RigWire SPEC-0002) --------------------------
_T = []
for _i in range(256):
    _c = _i
    for _ in range(8):
        _c = (_c >> 1) ^ 0x82F63B78 if _c & 1 else _c >> 1
    _T.append(_c)


def crc32c(data: bytes) -> int:
    c = 0xFFFFFFFF
    for b in data:
        c = _T[(c ^ b) & 0xFF] ^ (c >> 8)
    return c ^ 0xFFFFFFFF


def dhz(mhz: float) -> int:
    """MHz -> dekahertz (10 Hz units), integer, round-half-even."""
    return int(round(mhz * 100_000))


def nearest_power(watts, steps):
    return min(range(len(steps)), key=lambda i: abs(steps[i] - watts))


def compile_codeplug(doc, target_name):
    t = TARGETS[target_name]
    report = {"kept": 0, "dropped": [], "truncated": [], "remapped": []}

    zones, zone_index = [], {}
    for zname in doc.get("zones", {}):
        zone_index[zname] = len(zones)
        zones.append(zname)

    contacts, contact_index = [], {}
    for c in doc.get("dmr", {}).get("contacts", []):
        contact_index[c["name"]] = len(contacts)
        contacts.append((c["name"], c["id"], {"group": 0, "private": 1, "all": 2}[c["type"]]))

    # Channels MUST be emitted grouped by zone so a zone can be encoded as a
    # contiguous (first_chan, count) range in 32 bytes. Grouping is part of the
    # deterministic layout: zones in declaration order, channels in source order
    # within each zone, unzoned channels last. Without this the range encoding
    # silently includes channels belonging to other zones.
    chan_records, zone_members = [], {z: [] for z in zones}
    ordered = sorted(
        enumerate(doc.get("channels", [])),
        key=lambda ic: (zone_index.get(ic[1].get("zone", ""), 0xFFFF), ic[0]))
    for src_i, c in ordered:
        name = c["name"]
        if c["mode"] not in t["modes"]:
            report["dropped"].append(f"{name} (mode {c['mode']})")
            continue
        if not any(lo <= c["tx_freq"] <= hi for lo, hi in t["bands"]):
            report["dropped"].append(f"{name} (TX out of bands)")
            continue
        if len(chan_records) >= t["channels"]:
            report["dropped"].append(f"{name} (capacity {t['channels']})")
            continue
        out_name = name[:t["name_len"]]
        if out_name != name:
            report["truncated"].append(f"{name} -> {out_name}")
        zone_i = zone_index.get(c.get("zone", ""), 0xFFFF)
        if zone_i != 0xFFFF:
            zone_members[c["zone"]].append(len(chan_records))
        ci = c.get("dmr", {}).get("contact")
        contact_i = contact_index.get(ci, 0xFFFF) if ci else 0xFFFF
        pwr = c.get("power")
        if pwr is None:
            pwr_i = 1
        else:
            pwr_i = nearest_power(pwr, t["power"])
            if t["power"][pwr_i] != pwr:
                report["remapped"].append(f"{name}: {pwr}W -> {t['power'][pwr_i]}W")
        flags = (1 if c.get("scan") else 0) | (2 if c.get("satellite") else 0)
        chan_records.append(struct.pack(
            "<16sIIBBBBHHHHHHBBII14s",
            out_name.encode()[:16], dhz(c["rx_freq"]), dhz(c["tx_freq"]),
            MODE_IDX[c["mode"]], 0 if c.get("bandwidth", "narrow") == "narrow" else 1,
            pwr_i, flags,
            int(round(c.get("tx_ctcss", 0) * 10)), int(round(c.get("rx_ctcss", 0) * 10)),
            0, 0, zone_i, contact_i,
            c.get("dmr", {}).get("timeslot", 1), c.get("dmr", {}).get("colorcode", 0),
            0, 0, b"\x00" * 14))
        report["kept"] += 1

    # Empty zones are dropped: a zone whose channels were all projected away
    # (e.g. a DMR-only zone compiled for an analog radio) has nothing to show.
    emitted_zones = [z for z in zones if zone_members[z]]
    for z in zones:
        if not zone_members[z]:
            report["dropped"].append(f"zone {z} (empty after projection)")
    zone_recs = [struct.pack("<24sHHI", z.encode()[:24], zone_members[z][0],
                             len(zone_members[z]), 0) for z in emitted_zones]
    contact_recs = [struct.pack("<24sIB3s", n.encode()[:24], i, ty, b"\x00" * 3)
                    for (n, i, ty) in contacts]

    chan_off = HDR_SIZE
    zone_off = chan_off + len(chan_records) * (1 << CHAN_LOG2)
    contact_off = zone_off + len(zone_recs) * (1 << ZONE_LOG2)
    body = b"".join(chan_records) + b"".join(zone_recs) + b"".join(contact_recs)
    payload_crc = crc32c(body)
    header = struct.pack("<4sHHIIIIIIIII16s4s", MAGIC, 1, 0, 0x00010000, 1,
                         len(chan_records), chan_off, len(zone_recs), zone_off,
                         len(contact_recs), contact_off, payload_crc,
                         b"\x00" * 16, b"\x00" * 4)
    assert len(header) == HDR_SIZE, len(header)
    return header + body, report


def parse_kcp(blob):
    magic, hv, flags, sv, abi, nc, co, nz, zo, nk, ko, crc, signer, _r = \
        struct.unpack("<4sHHIIIIIIIII16s4s", blob[:HDR_SIZE])
    assert magic == MAGIC, magic
    body = blob[HDR_SIZE:]
    assert crc32c(body) == crc, "payload CRC mismatch"
    out = {"header": {"version": hv, "flags": flags, "source_version": sv,
                      "abi_min": abi, "payload_crc32c": f"{crc:08x}"},
           "channels": [], "zones": [], "contacts": []}
    for i in range(nc):
        off = co + (i << CHAN_LOG2)
        f = struct.unpack("<16sIIBBBBHHHHHHBBII14s", blob[off:off + (1 << CHAN_LOG2)])
        out["channels"].append({
            "name": f[0].rstrip(b"\x00").decode(), "rx_mhz": f[1] / 100_000,
            "tx_mhz": f[2] / 100_000, "mode": MODE_NAME[f[3]],
            "bandwidth": "narrow" if f[4] == 0 else "wide", "power_idx": f[5],
            "scan": bool(f[6] & 1), "satellite": bool(f[6] & 2),
            "tx_ctcss": f[7] / 10, "rx_ctcss": f[8] / 10,
            "zone_idx": f[11] & 0xFFFF, "contact_idx": f[12] & 0xFFFF,
            "timeslot": f[13], "colorcode": f[14]})
    for i in range(nz):
        off = zo + (i << ZONE_LOG2)
        f = struct.unpack("<24sHHI", blob[off:off + (1 << ZONE_LOG2)])
        out["zones"].append({"name": f[0].rstrip(b"\x00").decode(),
                             "first_chan": f[1], "count": f[2]})
    for i in range(nk):
        off = ko + (i << CONTACT_LOG2)
        f = struct.unpack("<24sIB3s", blob[off:off + (1 << CONTACT_LOG2)])
        out["contacts"].append({"name": f[0].rstrip(b"\x00").decode(),
                                "id": f[1], "type": f[2]})
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("path")
    ap.add_argument("-o", "--out", default="out.kcp")
    ap.add_argument("--target", default="ht-1")
    ap.add_argument("--parse", action="store_true")
    a = ap.parse_args()

    if a.parse:
        import json
        print(json.dumps(parse_kcp(open(a.path, "rb").read()), indent=2))
        return 0

    doc = tomllib.load(open(a.path, "rb"))
    blob, rep = compile_codeplug(doc, a.target)
    open(a.out, "wb").write(blob)

    print(f"compiled -> {a.out}  ({len(blob)} bytes, target {a.target})")
    print(f"  kept {rep['kept']}, dropped {len(rep['dropped'])}")
    for m in rep["dropped"]:   print(f"  DROP      {m}")
    for m in rep["truncated"]: print(f"  TRUNCATE  {m}")
    for m in rep["remapped"]:  print(f"  POWER     {m}")

    # Determinism + round-trip self-check
    blob2, _ = compile_codeplug(doc, a.target)
    assert blob == blob2, "non-deterministic output"
    back = parse_kcp(blob)
    non_sat = [c for c in back["channels"] if not c["satellite"]]
    src = {c["name"] for c in doc["channels"]}
    for c in non_sat:
        assert any(s.startswith(c["name"]) for s in src), c["name"]
    print(f"  determinism: identical on re-compile")
    print(f"  round-trip:  parsed back {len(back['channels'])} channels, "
          f"{len(back['zones'])} zones, {len(back['contacts'])} contacts")
    return 0


if __name__ == "__main__":
    sys.exit(main())
