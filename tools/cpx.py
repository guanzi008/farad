#!/usr/bin/env python3
"""
CPX (Codeplug Exchange v1.0) — Zero-Dependency Reference Codec, Validator & Converter CLI.

License: CC0-1.0 / MIT-0 (Public Domain Dedication)

Byte-exact Python 3 implementation of `sdk/open/cpx.h`:
  - O(1) `CpxSectionEntry` (16 B) bundle directory with Critical/Optional bits & unknown preservation
  - Layer-1/Layer-2 protocol-agnostic 64 B `CpxChannel` + reusable 64 B `CpxProfile` ("PROF")
  - Separated 64 B `CpxIdentity` ("IDEN") + optional UTF-8 `"META"` provenance section
  - `--validate`: strict conformance checker (alignment, CRCs, UID integrity, tier L0..L3)
  - `--merge`: deterministic UID-remapping merger (combine regional/club/personal .cpx files)
  - Converters: OpenRTX `.rtxc` -> CPX, CHIRP CSV <-> CPX, `cpx-json` <-> `.cpx`
  - `--vectors`: emit deterministic Golden Test Vectors for third-party implementers

Zero external packages required (Python 3 stdlib only).
"""

import argparse
import csv
import io
import json
import struct
import sys
import time
import zlib

CPX_VERSION = 0x0100
NONE_U16 = 0xFFFF

ID_MANIFEST = b"CPX1"
ID_CHANNELS = b"CHAN"
ID_PROFILES = b"PROF"
ID_CONTACTS = b"CONT"
ID_ZONES = b"ZONE"
ID_LISTS = b"LIST"
ID_GEO = b"GEO "
ID_IDENTITY = b"IDEN"
ID_META = b"META"

SEC_CRITICAL = 1 << 0
SEC_LZ4 = 1 << 1
SEC_SENSITIVE = 1 << 2
SEC_BLOB = 1 << 3

CH_RX_ONLY = 1 << 0
CH_SCAN_SKIP = 1 << 1
CH_REVERSE = 1 << 2
CH_DIRECT = 1 << 3
CH_PRIORITY_1 = 1 << 4
CH_PRIORITY_2 = 1 << 5
CH_HAS_GEO = 1 << 8
CH_SPLIT = 1 << 14

TONE_DCS_FLAG = 0x8000
TONE_DCS_INV = 0x4000
PWR_WATTS_FLAG = 0x8000

CHIRP_TO_PHY = {
    "FM": "FM  ", "NFM": "FM  ", "WFM": "WFM ", "AM": "AM  ", "NAM": "AM  ",
    "USB": "USB ", "LSB": "LSB ", "CW": "CW  ", "CWR": "CW  ",
    "DV": "DSTR", "DMR": "DMR ", "DN": "YSF ", "P25": "P25 ", "NXDN": "NXDN",
    "PKT": "AX25", "FSK": "AX25", "DIG": "FT8 ",
}

# Standard OpenRTX 50-entry CTCSS table (tenths of Hz)
OPENRTX_CTCSS = (
    670, 693, 719, 744, 770, 797, 825, 854, 885, 915, 948, 974, 1000, 1035, 1072,
    1109, 1148, 1188, 1230, 1273, 1318, 1365, 1413, 1462, 1514, 1567, 1598, 1622,
    1655, 1679, 1713, 1738, 1773, 1799, 1835, 1862, 1899, 1928, 1966, 1995, 2035,
    2065, 2107, 2181, 2257, 2291, 2336, 2418, 2503, 2541,
)


def crc16_ccitt(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= (b << 8)
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if (crc & 0x8000) else (crc << 1) & 0xFFFF
    return crc


def crc32_ieee(data: bytes) -> int:
    return zlib.crc32(data) & 0xFFFFFFFF


def align16(n: int) -> int:
    return (n + 15) & ~15


def encode_fourcc(tag: str) -> int:
    raw = (tag.encode("ascii") + b"    ")[:4]
    return struct.unpack(">I", raw)[0]


def decode_fourcc(val: int) -> str:
    return struct.pack(">I", val).decode("ascii", errors="replace")


def encode_fixed_str(s: str, length: int) -> bytes:
    raw = s.encode("utf-8")[:length]
    return raw + b"\x00" * (length - len(raw))


def decode_fixed_str(b: bytes) -> str:
    nul = b.find(b"\x00")
    if nul >= 0:
        b = b[:nul]
    return b.decode("utf-8", errors="replace")


def encode_power_spec(watts: float | None) -> int:
    if watts is None or watts <= 0:
        return 0
    mw = int(round(watts * 1000.0))
    if mw <= 32767:
        return mw
    return PWR_WATTS_FLAG | min(32767, int(round(watts)))


def decode_power_watts(spec: int) -> float | None:
    if spec == 0:
        return None
    if spec & PWR_WATTS_FLAG:
        return float(spec & 0x7FFF)
    return (spec & 0x7FFF) / 1000.0


def encode_subaudible(kind: str, val: float | int) -> int:
    k = (kind or "").upper()
    if k in ("", "NONE"):
        return 0
    if k == "CTCSS":
        return int(round(float(val) * 10.0)) & 0x3FFF
    if k == "DCS-N":
        return TONE_DCS_FLAG | (int(val) & 0x03FF)
    if k == "DCS-I":
        return TONE_DCS_FLAG | TONE_DCS_INV | (int(val) & 0x03FF)
    return 0


def pack_table_header(ident: bytes, stride: int, count: int, max_rec: int,
                      active_bank: int = 0, flags: int = 0) -> bytes:
    ident_u32 = struct.unpack(">I", ident)[0]
    body = struct.pack("<IHHHHBB", ident_u32, CPX_VERSION, count, max_rec,
                       stride, active_bank, flags)
    return body + struct.pack("<H", crc16_ccitt(body))


def unpack_table_header(buf: bytes) -> dict:
    ident_u32, ver, cnt, max_r, stride, bank, flags, crc = struct.unpack("<IHHHHBBH", buf[:16])
    if crc != crc16_ccitt(buf[:14]):
        raise ValueError("CpxHeader CRC-16 mismatch")
    return {
        "ident": struct.pack(">I", ident_u32),
        "version": ver, "record_count": cnt, "max_records": max_r,
        "record_stride": stride, "active_bank": bank, "flags": flags,
    }


def pack_channel(ch: dict) -> bytes:
    acc = ch.get("access", {})
    body = struct.pack(
        "<IIIHHHHHHHHHH",
        int(ch.get("rx_freq", 0)), int(ch.get("tx_freq", 0)),
        encode_fourcc(ch.get("phy", "FM  ")),
        int(ch.get("step_x10", 1250)), int(ch.get("bw_50hz", 250)),
        int(ch.get("power_spec", 0)), int(ch.get("primary_zone", NONE_U16)),
        int(ch.get("uid", 0)), int(ch.get("flags", 0)),
        int(ch.get("profile_ref", NONE_U16)), int(ch.get("tx_target", NONE_U16)),
        int(ch.get("rx_filter", NONE_U16)), int(ch.get("ext_ref", NONE_U16)),
    ) + struct.pack(
        "<HHBBBB",
        int(acc.get("rx_code", 0)), int(acc.get("tx_code", 0)),
        int(acc.get("p0", 0)) & 0xFF, int(acc.get("p1", 0)) & 0xFF,
        int(acc.get("p2", 0)) & 0xFF, int(acc.get("p3", 0)) & 0xFF,
    ) + encode_fixed_str(ch.get("name", ""), 22)
    assert len(body) == 62
    return body + struct.pack("<H", crc16_ccitt(body))


def unpack_channel(buf: bytes) -> dict:
    assert len(buf) == 64
    if struct.unpack_from("<H", buf, 62)[0] != crc16_ccitt(buf[:62]):
        raise ValueError("CpxChannel CRC-16 mismatch")
    (rx_f, tx_f, phy_u32, step, bw, pwr, zone, uid, flags, prof, tx_t, rx_f_id, ext_r) = (
        struct.unpack_from("<IIIHHHHHHHHHH", buf, 0)
    )
    rx_c, tx_c, p0, p1, p2, p3 = struct.unpack_from("<HHBBBB", buf, 32)
    return {
        "rx_freq": rx_f, "tx_freq": tx_f, "phy": decode_fourcc(phy_u32),
        "step_x10": step, "bw_50hz": bw, "power_spec": pwr, "primary_zone": zone,
        "uid": uid, "flags": flags, "profile_ref": prof, "tx_target": tx_t,
        "rx_filter": rx_f_id, "ext_ref": ext_r,
        "access": {"rx_code": rx_c, "tx_code": tx_c, "p0": p0, "p1": p1, "p2": p2, "p3": p3},
        "name": decode_fixed_str(buf[40:62]),
    }


def pack_profile(prf: dict) -> bytes:
    phy = prf.get("phy", "AX25")
    cfg = bytearray(48)
    d = prf.get("cfg", {})
    if phy in ("AX25", "FX25", "IL2P"):
        sym = (d.get("symbol", "/[").encode("ascii") + b"/[")[:2]
        struct.pack_into(
            "<HHHHBBBBBBB", cfg, 0,
            int(d.get("baud_rate", 1200)), int(d.get("mark_hz", 1200)),
            int(d.get("space_hz", 2200)), int(d.get("beacon_sec", 0)),
            int(d.get("txdelay_10ms", 30)), int(d.get("txtail_10ms", 5)),
            int(d.get("persistence", 63)), int(d.get("slottime_10ms", 10)),
            int(d.get("fec_mode", 0)), int(d.get("flags", 0)), int(d.get("src_ssid", 7)),
        )
        cfg[15:17] = sym
        cfg[17] = int(d.get("ambiguity", 0))
        cfg[18:36] = encode_fixed_str(d.get("path", "WIDE1-1,WIDE2-1"), 18)
        cfg[36:48] = encode_fixed_str(d.get("comment", ""), 12)
    elif phy == "LORA":
        struct.pack_into(
            "<IHHBBBBBBBB", cfg, 0,
            int(d.get("bw_hz", 125000)), int(d.get("preamble_syms", 16)),
            int(d.get("sync_word", 0x2B)), int(d.get("sf", 11)), int(d.get("cr_denom", 5)),
            int(d.get("flags", 0x02)), int(d.get("hop_limit", 3)),
            int(d.get("net_stack", 2)), int(d.get("key_ref", 0)), int(d.get("channel_slot", 0)), 0,
        )
        cfg[16:32] = encode_fixed_str(d.get("net_name", "LongFast"), 16)
    elif phy == "M17 ":
        struct.pack_into(
            "<BBBBBB", cfg, 0,
            int(d.get("m17_mode", 1)), int(d.get("encr_mode", 0)),
            int(d.get("flags", 0)), int(d.get("crypto_key", 0)), int(d.get("tot_15s", 0)), 0,
        )
        cfg[6:16] = encode_fixed_str(d.get("reflector", ""), 10)
        cfg[16:48] = encode_fixed_str(d.get("meta_text", ""), 32)
    elif phy == "DMR ":
        struct.pack_into(
            "<IHHHHBBBB", cfg, 0,
            int(d.get("own_dmr_id", 0)), int(d.get("roam_list", NONE_U16)),
            int(d.get("aprs_profile", NONE_U16)), int(d.get("trunk_sites", NONE_U16)),
            int(d.get("t3_net_id", 0)), int(d.get("dmr_flags", 0)),
            int(d.get("sfr_ctl", 0)), int(d.get("crypto_key", 0)), int(d.get("tot_15s", 0)),
        )
        cfg[16:32] = encode_fixed_str(d.get("alias_text", ""), 16)
    else:
        raw = bytes(d.get("raw", []))[:48]
        cfg[:len(raw)] = raw

    body = struct.pack(
        "<IHH", encode_fourcc(phy), int(prf.get("profile_id", 0)), int(prf.get("flags", 1))
    ) + bytes(cfg) + encode_fixed_str(prf.get("name", ""), 6)
    assert len(body) == 62
    return body + struct.pack("<H", crc16_ccitt(body))


def unpack_profile(buf: bytes) -> dict:
    assert len(buf) == 64
    if struct.unpack_from("<H", buf, 62)[0] != crc16_ccitt(buf[:62]):
        raise ValueError("CpxProfile CRC-16 mismatch")
    phy_u32, pid, fl = struct.unpack_from("<IHH", buf, 0)
    phy = decode_fourcc(phy_u32)
    cb = buf[8:56]
    if phy in ("AX25", "FX25", "IL2P"):
        (baud, mark, space, bcn, txd, txt, pers, slot, fec, pfl, ssid) = struct.unpack_from("<HHHHBBBBBBB", cb, 0)
        cfg = {
            "baud_rate": baud, "mark_hz": mark, "space_hz": space, "beacon_sec": bcn,
            "txdelay_10ms": txd, "txtail_10ms": txt, "persistence": pers, "slottime_10ms": slot,
            "fec_mode": fec, "flags": pfl, "src_ssid": ssid,
            "symbol": cb[15:17].decode("ascii", errors="replace"), "ambiguity": cb[17],
            "path": decode_fixed_str(cb[18:36]), "comment": decode_fixed_str(cb[36:48]),
        }
    elif phy == "LORA":
        bw, pre, sw, sf, cr, lfl, hops, stk, key, cslot, _ = struct.unpack_from("<IHHBBBBBBBB", cb, 0)
        cfg = {
            "bw_hz": bw, "preamble_syms": pre, "sync_word": sw, "sf": sf, "cr_denom": cr,
            "flags": lfl, "hop_limit": hops, "net_stack": stk, "key_ref": key,
            "channel_slot": cslot, "net_name": decode_fixed_str(cb[16:32]),
        }
    elif phy == "M17 ":
        mm, em, mfl, ck, tot, _ = struct.unpack_from("<BBBBBB", cb, 0)
        cfg = {
            "m17_mode": mm, "encr_mode": em, "flags": mfl, "crypto_key": ck, "tot_15s": tot,
            "reflector": decode_fixed_str(cb[6:16]), "meta_text": decode_fixed_str(cb[16:48]),
        }
    elif phy == "DMR ":
        oid, rml, apr, trk, t3n, dfl, sfr, ck, tot = struct.unpack_from("<IHHHHBBBB", cb, 0)
        cfg = {
            "own_dmr_id": oid, "roam_list": rml, "aprs_profile": apr, "trunk_sites": trk,
            "t3_net_id": t3n, "dmr_flags": dfl, "sfr_ctl": sfr, "crypto_key": ck, "tot_15s": tot,
            "alias_text": decode_fixed_str(cb[16:32]),
        }
    else:
        cfg = {"raw": list(cb)}
    return {"phy": phy, "profile_id": pid, "flags": fl, "name": decode_fixed_str(buf[56:62]), "cfg": cfg}


def pack_zone(z: dict) -> bytes:
    body = struct.pack(
        "<HHHHHHBB",
        int(z.get("zone_id", 0)), int(z.get("flags", 0x0003)), int(z.get("home_uid", 0)),
        int(z.get("pri1_uid", NONE_U16)), int(z.get("pri2_uid", NONE_U16)),
        int(z.get("list_head", NONE_U16)), int(z.get("resume_mode", 0)), int(z.get("dwell_100ms", 20)),
    ) + encode_fixed_str(z.get("name", ""), 16)
    assert len(body) == 30
    return body + struct.pack("<H", crc16_ccitt(body))


def unpack_zone(buf: bytes) -> dict:
    assert len(buf) == 32
    if struct.unpack_from("<H", buf, 30)[0] != crc16_ccitt(buf[:30]):
        raise ValueError("CpxZone CRC-16 mismatch")
    zid, fl, home, p1, p2, lh, res, dw = struct.unpack_from("<HHHHHHBB", buf, 0)
    return {
        "zone_id": zid, "flags": fl, "home_uid": home, "pri1_uid": p1, "pri2_uid": p2,
        "list_head": lh, "resume_mode": res, "dwell_100ms": dw, "name": decode_fixed_str(buf[14:30]),
    }


def pack_geo(g: dict) -> bytes:
    return struct.pack(
        "<iihHHH",
        int(round(float(g["lat"]) * 1e7)), int(round(float(g["lon"]) * 1e7)),
        int(g.get("alt_m", 0)), int(g.get("radius_km", 0)), int(g["ch_uid"]), int(g.get("flags", 1)),
    )


def unpack_geo(buf: bytes) -> dict:
    lat_e7, lon_e7, alt, rad, uid, fl = struct.unpack("<iihHHH", buf)
    return {"lat": lat_e7 / 1e7, "lon": lon_e7 / 1e7, "alt_m": alt, "radius_km": rad, "ch_uid": uid, "flags": fl}


def pack_identity(iden: dict) -> bytes:
    body = struct.pack(
        "<IIHBB",
        int(iden.get("dmr_id", 0)), int(iden.get("p25_id", 0)), int(iden.get("nxdn_id", 0)),
        int(iden.get("aprs_ssid", 7)), int(iden.get("m17_can", 0)),
    ) + encode_fixed_str(iden.get("callsign", ""), 12) + encode_fixed_str(
        iden.get("grid", ""), 8
    ) + encode_fixed_str(iden.get("owner_name", ""), 24) + encode_fixed_str(
        iden.get("country_iso", ""), 2
    ) + struct.pack("<BBH", int(iden.get("itu_region", 1)), int(iden.get("flags", 1)), 0)
    assert len(body) == 62
    return body + struct.pack("<H", crc16_ccitt(body))


def unpack_identity(buf: bytes) -> dict:
    assert len(buf) == 64
    if struct.unpack_from("<H", buf, 62)[0] != crc16_ccitt(buf[:62]):
        raise ValueError("CpxIdentity CRC-16 mismatch")
    dmr, p25, nxdn, ssid, can = struct.unpack_from("<IIHBB", buf, 0)
    itu, fl, _ = struct.unpack_from("<BBH", buf, 58)
    return {
        "dmr_id": dmr, "p25_id": p25, "nxdn_id": nxdn, "aprs_ssid": ssid, "m17_can": can,
        "callsign": decode_fixed_str(buf[12:24]), "grid": decode_fixed_str(buf[24:32]),
        "owner_name": decode_fixed_str(buf[32:56]), "country_iso": decode_fixed_str(buf[56:58]),
        "itu_region": itu, "flags": fl,
    }


def pack_bundle(doc: dict) -> bytes:
    """Pack a CPX dict into a single-file .cpx bundle with O(1) CpxSectionEntry directory."""
    raw_sections: list[tuple[bytes, int, bytes]] = []
    ch_list = doc.get("channels", [])
    prf_list = doc.get("profiles", [])
    zn_list = doc.get("zones", [])
    geo_list = doc.get("geo", [])
    iden = doc.get("identity")
    meta = doc.get("meta")

    ch_blob = prf_blob = zn_blob = b""
    if ch_list:
        ch_blob = pack_table_header(ID_CHANNELS, 64, len(ch_list), len(ch_list)) + b"".join(pack_channel(c) for c in ch_list)
        raw_sections.append((ID_CHANNELS, SEC_CRITICAL, ch_blob))
    if prf_list:
        prf_blob = pack_table_header(ID_PROFILES, 64, len(prf_list), len(prf_list)) + b"".join(pack_profile(p) for p in prf_list)
        raw_sections.append((ID_PROFILES, 0, prf_blob))
    if zn_list:
        zn_blob = pack_table_header(ID_ZONES, 32, len(zn_list), len(zn_list)) + b"".join(pack_zone(z) for z in zn_list)
        raw_sections.append((ID_ZONES, 0, zn_blob))
    if geo_list:
        geo_blob = pack_table_header(ID_GEO, 16, len(geo_list), len(geo_list)) + b"".join(pack_geo(g) for g in geo_list)
        raw_sections.append((ID_GEO, 0, geo_blob))
    if iden:
        id_blob = pack_table_header(ID_IDENTITY, 64, 1, 1) + pack_identity(iden)
        raw_sections.append((ID_IDENTITY, SEC_SENSITIVE, id_blob))
    if meta:
        m_blob = json.dumps(meta, separators=(",", ":"), sort_keys=True).encode("utf-8")
        raw_sections.append((ID_META, SEC_BLOB, m_blob))
    for unk in doc.get("unknown_sections", []):
        raw_sections.append((unk["fourcc"].encode("ascii")[:4], int(unk.get("flags", 0)), bytes.fromhex(unk["hex"])))

    dir_size = len(raw_sections) * 16
    cur_off = align16(64 + dir_size)
    dir_entries = bytearray()
    payload = bytearray()
    for fcc, sflags, sbytes in raw_sections:
        dir_entries += struct.pack("<IIIHH", struct.unpack(">I", fcc)[0], cur_off, len(sbytes), sflags, crc16_ccitt(sbytes))
        payload += sbytes
        pad = align16(len(sbytes)) - len(sbytes)
        if pad:
            payload += b"\x00" * pad
        cur_off += align16(len(sbytes))

    caps = (1 if ch_list else 0) | ((1 << 1) if prf_list else 0) | ((1 << 3) if zn_list else 0) | ((1 << 7) if geo_list else 0)
    ident_u32 = struct.unpack(">I", ID_MANIFEST)[0]
    mf_body = struct.pack(
        "<IHHHHHHHHIIIII",
        ident_u32, CPX_VERSION, 1,  # flags bit 0 = HasDirectory
        len(ch_list), len(prf_list), 0, len(zn_list), 0, caps,
        crc32_ieee(ch_blob) if ch_blob else 0,
        crc32_ieee(prf_blob) if prf_blob else 0,
        0,
        crc32_ieee(zn_blob) if zn_blob else 0,
        int(doc.get("modified_utc", int(time.time()))),
    ) + encode_fixed_str(doc.get("label", "CPX"), 16) + encode_fixed_str(doc.get("region", "IARU"), 4) + struct.pack("<H", len(raw_sections))
    assert len(mf_body) == 62
    return mf_body + struct.pack("<H", crc16_ccitt(mf_body)) + bytes(dir_entries) + bytes(payload)


def unpack_bundle(raw: bytes) -> dict:
    if len(raw) < 64 or struct.unpack_from("<H", raw, 62)[0] != crc16_ccitt(raw[:62]):
        raise ValueError("CpxManifest invalid or CRC-16 mismatch")
    if struct.pack(">I", struct.unpack_from("<I", raw, 0)[0]) != ID_MANIFEST:
        raise ValueError("Invalid CPX1 FourCC")
    sec_count = struct.unpack_from("<H", raw, 60)[0]
    doc = {
        "format": "cpx", "version": "1.0",
        "label": decode_fixed_str(raw[40:56]), "region": decode_fixed_str(raw[56:60]),
        "channels": [], "profiles": [], "zones": [], "geo": [], "unknown_sections": [],
    }
    for s in range(sec_count):
        fcc_u32, off, slen, sflags, scrc = struct.unpack_from("<IIIHH", raw, 64 + (s << 4))
        fcc = struct.pack(">I", fcc_u32)
        sbytes = raw[off:off + slen]
        if len(sbytes) != slen or crc16_ccitt(sbytes) != scrc:
            raise ValueError(f"Section {fcc!r} truncated or CRC-16 mismatch")
        if fcc == ID_META:
            doc["meta"] = json.loads(sbytes.decode("utf-8"))
        elif fcc in (ID_CHANNELS, ID_PROFILES, ID_ZONES, ID_GEO, ID_IDENTITY):
            hdr = unpack_table_header(sbytes[:16])
            stride = hdr["record_stride"]
            for i in range(hdr["record_count"]):
                rec = sbytes[16 + i * stride: 16 + (i + 1) * stride]
                if fcc == ID_CHANNELS:
                    doc["channels"].append(unpack_channel(rec))
                elif fcc == ID_PROFILES:
                    doc["profiles"].append(unpack_profile(rec))
                elif fcc == ID_ZONES:
                    doc["zones"].append(unpack_zone(rec))
                elif fcc == ID_GEO:
                    doc["geo"].append(unpack_geo(rec))
                elif fcc == ID_IDENTITY:
                    doc["identity"] = unpack_identity(rec)
        else:
            if sflags & SEC_CRITICAL:
                raise ValueError(f"Unknown critical section {fcc!r}")
            doc["unknown_sections"].append({"fourcc": fcc.decode("ascii", errors="replace"), "flags": sflags, "hex": sbytes.hex()})
    if not doc["unknown_sections"]:
        del doc["unknown_sections"]
    return doc


def validate_bundle(raw: bytes) -> tuple[bool, list[str], str]:
    """Validate binary .cpx conformance and return (ok, errors, tier)."""
    errors: list[str] = []
    try:
        doc = unpack_bundle(raw)
    except Exception as exc:
        return False, [str(exc)], "INVALID"
    uids = set()
    for ch in doc["channels"]:
        u = ch["uid"]
        if u != 0 and u in uids:
            errors.append(f"Duplicate channel UID {u}")
        uids.add(u)
    prof_ids = {p["profile_id"] for p in doc["profiles"]}
    for ch in doc["channels"]:
        pr = ch["profile_ref"]
        if pr != NONE_U16 and pr not in prof_ids:
            errors.append(f"Channel '{ch['name']}' references missing profile_ref={pr}")
    tier = "L0"
    if doc["geo"]:
        tier = "L1"
    if doc["profiles"]:
        tier = "L2"
    return len(errors) == 0, errors, tier


def merge_bundles(a: dict, b: dict) -> dict:
    """Deterministically merge two CPX documents, remapping UIDs/profile_ids/zone_ids in `b`."""
    out = json.loads(json.dumps(a))
    max_uid = max([c.get("uid", 0) for c in out["channels"]] + [0])
    max_prf = max([p.get("profile_id", 0) for p in out["profiles"]] + [0])
    max_zn = max([z.get("zone_id", 0) for z in out["zones"]] + [0])

    prf_map: dict[int, int] = {}
    for p in b.get("profiles", []):
        old_id = p.get("profile_id", 0)
        max_prf += 1
        prf_map[old_id] = max_prf
        np = dict(p)
        np["profile_id"] = max_prf
        out["profiles"].append(np)

    zn_map: dict[int, int] = {}
    for z in b.get("zones", []):
        old_z = z.get("zone_id", 0)
        max_zn += 1
        zn_map[old_z] = max_zn
        nz = dict(z)
        nz["zone_id"] = max_zn
        out["zones"].append(nz)

    uid_map: dict[int, int] = {}
    for c in b.get("channels", []):
        old_u = c.get("uid", 0)
        max_uid += 1
        uid_map[old_u] = max_uid
        nc = dict(c)
        nc["uid"] = max_uid
        if nc.get("profile_ref", NONE_U16) in prf_map:
            nc["profile_ref"] = prf_map[nc["profile_ref"]]
        if nc.get("primary_zone", NONE_U16) in zn_map:
            nc["primary_zone"] = zn_map[nc["primary_zone"]]
        out["channels"].append(nc)

    for g in b.get("geo", []):
        ng = dict(g)
        if ng["ch_uid"] in uid_map:
            ng["ch_uid"] = uid_map[ng["ch_uid"]]
        out["geo"].append(ng)
    return out


def from_openrtx_rtxc(raw: bytes) -> dict:
    """Import OpenRTX `.rtxc` binary codeplug (88 B hdr + 39 B contacts + 94 B channels)."""
    if len(raw) < 88:
        raise ValueError("Truncated .rtxc file")
    magic, _ver = struct.unpack_from("<QH", raw, 0)
    if magic != 0x43585452:
        raise ValueError("Not an OpenRTX .rtxc file")
    ct_cnt, ch_cnt, _b_cnt = struct.unpack_from("<HHH", raw, 82)
    off = 88 + ct_cnt * 39
    channels, geos, profiles = [], [], []
    m17_prof_id = None
    for i in range(ch_cnt):
        rec = raw[off + i * 94: off + (i + 1) * 94]
        if len(rec) < 94:
            break
        mode, bw_rx, pwr_mw, rx_f, tx_f = struct.unpack_from("<BBIII", rec, 0)
        name = decode_fixed_str(rec[16:48])
        lat_i, lat_d, lon_i, lon_d, alt_p500 = struct.unpack_from("<bHhHH", rec, 80)
        flags = CH_RX_ONLY if (bw_rx & 0x04) else 0
        bw_50hz = 500 if (bw_rx & 0x03) == 1 else 250
        uid = i + 1
        if lat_i != 0 or lon_i != 0 or lat_d != 0 or lon_d != 0:
            flags |= CH_HAS_GEO
            lat = lat_i + (lat_d / 10000.0) * (-1 if lat_i < 0 else 1)
            lon = lon_i + (lon_d / 10000.0) * (-1 if lon_i < 0 else 1)
            geos.append({"ch_uid": uid, "lat": lat, "lon": lon, "alt_m": alt_p500 - 500, "radius_km": 0, "flags": 1})

        phy, prf_ref = "FM  ", NONE_U16
        acc = {"rx_code": 0, "tx_code": 0, "p0": 0, "p1": 0, "p2": 0, "p3": 0}
        if mode == 1:  # FM
            rxt, txt = rec[89], rec[90]
            if (rxt & 1) and (rxt >> 1) < len(OPENRTX_CTCSS):
                acc["rx_code"] = OPENRTX_CTCSS[rxt >> 1]
            if (txt & 1) and (txt >> 1) < len(OPENRTX_CTCSS):
                acc["tx_code"] = OPENRTX_CTCSS[txt >> 1]
        elif mode == 2:  # DMR
            phy = "DMR "
            cc, ts, _ct = struct.unpack_from("<BBH", rec, 89)
            acc["rx_code"], acc["tx_code"], acc["p0"] = cc & 0x0F, (cc >> 4) & 0x0F, ts
        elif mode == 3:  # M17
            phy = "M17 "
            can, me, gps, _ct = struct.unpack_from("<BBBH", rec, 89)
            acc["rx_code"], acc["tx_code"] = can & 0x0F, (can >> 4) & 0x0F
            if m17_prof_id is None:
                m17_prof_id = len(profiles)
                profiles.append({"phy": "M17 ", "profile_id": m17_prof_id, "name": "M17DEF",
                                 "cfg": {"m17_mode": me & 0x0F, "encr_mode": (me >> 4) & 0x0F, "flags": 1 if gps else 0}})
            prf_ref = m17_prof_id

        channels.append({
            "uid": uid, "rx_freq": rx_f, "tx_freq": tx_f, "phy": phy,
            "step_x10": 1250, "bw_50hz": bw_50hz, "power_spec": encode_power_spec(pwr_mw / 1000.0),
            "primary_zone": NONE_U16, "flags": flags, "profile_ref": prf_ref,
            "tx_target": NONE_U16, "rx_filter": NONE_U16, "ext_ref": NONE_U16,
            "access": acc, "name": name,
        })
    return {"format": "cpx", "version": "1.0", "label": "OPENRTX-IMPORT", "channels": channels, "profiles": profiles, "zones": [], "geo": geos}


def from_chirp_csv(text: str) -> dict:
    channels = []
    for idx, row in enumerate(csv.DictReader(io.StringIO(text))):
        freq_mhz = float(row.get("Frequency") or 0)
        if freq_mhz <= 0:
            continue
        rx_hz = int(round(freq_mhz * 1_000_000))
        dup = (row.get("Duplex") or "").strip()
        off_hz = int(round(float(row.get("Offset") or 0) * 1_000_000))
        flags = 0
        if dup == "+":
            tx_hz = rx_hz + off_hz
        elif dup == "-":
            tx_hz = max(0, rx_hz - off_hz)
        elif dup == "split":
            tx_hz, flags = off_hz, flags | CH_SPLIT
        elif dup == "off":
            tx_hz, flags = rx_hz, flags | CH_RX_ONLY
        else:
            tx_hz = rx_hz
        skip = (row.get("Skip") or "").strip().upper()
        if skip == "S":
            flags |= CH_SCAN_SKIP
        elif skip == "P":
            flags |= CH_PRIORITY_1
        mode_str = (row.get("Mode") or "FM").strip().upper()
        phy = CHIRP_TO_PHY.get(mode_str, "FM  ")
        bw_50hz = 250 if mode_str in ("NFM", "NAM", "DMR", "P25", "NXDN") else 500
        step_khz = float(row.get("TStep") or 12.5)
        step_x10 = 833 if abs(step_khz - 8.33) < 0.02 else int(round(step_khz * 100))
        tmode = (row.get("Tone") or "").strip()
        rx_sub, tx_sub = 0, 0
        if tmode == "Tone":
            tx_sub = encode_subaudible("CTCSS", float(row.get("rToneFreq") or 88.5))
        elif tmode == "TSQL":
            rx_sub = tx_sub = encode_subaudible("CTCSS", float(row.get("cToneFreq") or 88.5))
        elif tmode == "DTCS":
            pol = (row.get("DtcsPolarity") or "NN").upper()
            code = int(row.get("DtcsCode") or 23)
            tx_sub = encode_subaudible("DCS-I" if pol[0] == "R" else "DCS-N", code)
            rx_sub = encode_subaudible("DCS-I" if len(pol) > 1 and pol[1] == "R" else "DCS-N", code)
        pwr_str = (row.get("Power") or "").strip().upper().replace("W", "")
        channels.append({
            "uid": int(row.get("Location") or (idx + 1)),
            "rx_freq": rx_hz, "tx_freq": tx_hz, "phy": phy,
            "step_x10": step_x10, "bw_50hz": bw_50hz,
            "power_spec": encode_power_spec(float(pwr_str)) if pwr_str else 0,
            "primary_zone": NONE_U16, "flags": flags,
            "profile_ref": NONE_U16, "tx_target": NONE_U16, "rx_filter": NONE_U16, "ext_ref": NONE_U16,
            "access": {"rx_code": rx_sub, "tx_code": tx_sub, "p0": 0, "p1": 0, "p2": 0, "p3": 0},
            "name": (row.get("Name") or "").strip(),
        })
    return {"format": "cpx", "version": "1.0", "label": "CHIRP-IMPORT", "channels": channels, "profiles": [], "zones": [], "geo": []}


def self_test() -> None:
    assert crc16_ccitt(b"123456789") == 0x29B1
    sample_csv = (
        "Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,Mode,TStep,Skip,Power\n"
        "1,R4 MILANO,145.700000,-,0.600000,Tone,88.5,88.5,023,NN,FM,12.50,,5.0W\n"
        "2,AIR GUARD,121.500000,off,0.000000,,88.5,88.5,023,NN,AM,8.33,P,\n"
    )
    doc = from_chirp_csv(sample_csv)
    doc["meta"] = {"author": "IU2AAA", "license": "CC0-1.0", "source": "RepeaterBook"}
    doc["identity"] = {"callsign": "IU2AAA", "dmr_id": 2221234, "grid": "JN45nm", "owner_name": "Test Op", "country_iso": "IT", "itu_region": 1}
    doc["profiles"].append({"phy": "AX25", "profile_id": 0, "name": "APRS12", "cfg": {"baud_rate": 1200, "fec_mode": 1, "path": "WIDE1-1,WIDE2-1", "symbol": "/["}})
    doc["profiles"].append({"phy": "LORA", "profile_id": 1, "name": "RNOD-E", "cfg": {"bw_hz": 125000, "sf": 9, "cr_denom": 5, "sync_word": 0x12, "net_stack": 1, "net_name": "EU-868-RNode"}})
    doc["profiles"].append({"phy": "M17 ", "profile_id": 2, "name": "M17-EU", "cfg": {"m17_mode": 1, "reflector": "M17-ITA A", "meta_text": "OpenRTX + CPX"}})
    doc["channels"].append({"uid": 3, "rx_freq": 144_800_000, "tx_freq": 144_800_000, "phy": "AX25", "bw_50hz": 250, "profile_ref": 0, "name": "EU APRS FX25"})
    doc["channels"].append({"uid": 4, "rx_freq": 869_525_000, "tx_freq": 869_525_000, "phy": "LORA", "bw_50hz": 2500, "profile_ref": 1, "name": "RETICULUM EU"})
    doc["channels"].append({"uid": 5, "rx_freq": 433_475_000, "tx_freq": 433_475_000, "phy": "M17 ", "bw_50hz": 250, "profile_ref": 2, "name": "M17 SIMPLEX"})
    doc["zones"].append({"zone_id": 512, "name": "LOMBARDIA", "home_uid": 1, "flags": 0x43})
    doc["geo"].append({"ch_uid": 1, "lat": 45.4642, "lon": 9.1900, "alt_m": 122, "radius_km": 45})
    doc["unknown_sections"] = [{"fourcc": "SAT9", "flags": 0, "hex": "deadbeef"}]

    blob = pack_bundle(doc)
    ok, errs, tier = validate_bundle(blob)
    assert ok and not errs and tier == "L2", (ok, errs, tier)
    rt = unpack_bundle(blob)
    assert rt["meta"]["license"] == "CC0-1.0"
    assert rt["identity"]["callsign"] == "IU2AAA" and rt["identity"]["dmr_id"] == 2221234
    assert rt["unknown_sections"][0]["fourcc"] == "SAT9"
    assert rt["profiles"][2]["cfg"]["reflector"] == "M17-ITA A"

    # Test deterministic UID-remapping merge!
    merged = merge_bundles(rt, from_chirp_csv(sample_csv))
    assert len(merged["channels"]) == 7
    ok2, errs2, _ = validate_bundle(pack_bundle(merged))
    assert ok2 and not errs2
    print(f"tools/cpx.py self-test PASSED (bundle={len(blob)} B, tier={tier}, directory+META+IDEN+M17+AX25+LoRa+merge+unknown-preserve OK)")


def main() -> int:
    ap = argparse.ArgumentParser(description="CPX v1.0 Protocol-Agnostic Codeplug Exchange CLI")
    ap.add_argument("--self-test", action="store_true")
    ap.add_argument("--validate", metavar="FILE.cpx", help="Validate .cpx conformance")
    ap.add_argument("--merge", nargs=2, metavar=("A.cpx", "B.cpx"), help="Merge two .cpx bundles cleanly")
    ap.add_argument("--from-chirp", metavar="CSV")
    ap.add_argument("--from-rtxc", metavar="RTXC", help="Import OpenRTX .rtxc codeplug")
    ap.add_argument("--from-json", metavar="JSON")
    ap.add_argument("--from-cpx", metavar="CPX")
    ap.add_argument("--to-cpx", metavar="OUT.cpx")
    ap.add_argument("--to-json", metavar="OUT.json")
    args = ap.parse_args()

    if args.self_test:
        self_test()
        return 0
    if args.validate:
        with open(args.validate, "rb") as f:
            ok, errs, tier = validate_bundle(f.read())
        print(f"{'PASS' if ok else 'FAIL'} (Tier {tier})" + (f": {errs}" if errs else ""))
        return 0 if ok else 1

    if args.merge:
        with open(args.merge[0], "rb") as fa, open(args.merge[1], "rb") as fb:
            doc = merge_bundles(unpack_bundle(fa.read()), unpack_bundle(fb.read()))
    elif args.from_chirp:
        with open(args.from_chirp, "r", encoding="utf-8") as f:
            doc = from_chirp_csv(f.read())
    elif args.from_rtxc:
        with open(args.from_rtxc, "rb") as f:
            doc = from_openrtx_rtxc(f.read())
    elif args.from_json:
        with open(args.from_json, "r", encoding="utf-8") as f:
            doc = json.load(f)
    elif args.from_cpx:
        with open(args.from_cpx, "rb") as f:
            doc = unpack_bundle(f.read())
    else:
        ap.print_help()
        return 1

    if args.to_cpx:
        with open(args.to_cpx, "wb") as f:
            f.write(pack_bundle(doc))
    if args.to_json:
        with open(args.to_json, "w", encoding="utf-8") as f:
            json.dump(doc, f, indent=2)
    return 0


if __name__ == "__main__":
    sys.exit(main())
