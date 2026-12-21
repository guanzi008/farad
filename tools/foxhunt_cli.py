#!/usr/bin/env python3
"""Farad Fox Hunt Host Tool: `.fhl` Binary Log Decoder, Multi-Bearing Triangulation,
GeoJSON Exporter & RigWire `FOXW` App-Layer Control Codec.

Binary formats (little-endian, power-of-two aligned):
  - `/user/foxhunt.fhl`: 16 B `HuntLogHeader` (`FOXL`) + N × 32 B `HuntLogRecord`
  - RigWire app-layer:   16 B `HuntWireFrame` (`FOXW`)
"""
from __future__ import annotations

import argparse
import json
import math
import struct
import sys
import zlib
from dataclasses import dataclass
from typing import List, Optional, Tuple

LOG_HDR_FMT = "<4sBBHI I"
LOG_HDR_SIZE = 16
LOG_REC_FMT = "<HHIhBBBBB BiiII"
LOG_REC_SIZE = 32
WIRE_FMT = "<4sBBhIHBB"
WIRE_SIZE = 16

ANT_NAMES = ("Omni", "Yagi", "Moxon", "Loop", "Body")
MOUNT_DEGS = (0, 90, 180, 270)
COMPASS_8 = ("N", "NE", "E", "SE", "S", "SW", "W", "NW")

WIRE_CMD_TELEMETRY = 0
WIRE_CMD_SET_FREQ = 1
WIRE_CMD_SET_GAIN = 2
WIRE_CMD_SET_HEADING = 3
WIRE_CMD_MARK_BEARING = 4
WIRE_CMD_HOP_NEXT = 5
WIRE_CMD_RESET = 6


@dataclass
class LogRecord:
    seq: int
    deg: int
    freq_hz: int
    dbm: float
    snr: int
    noise: int
    antenna: str
    mount_deg: int
    has_gnss: bool
    agc_lock: int
    carrier: bool
    saturated: bool
    lat: float
    lon: float
    ts_ms: int
    crc_ok: bool


def compass_name(deg: float) -> str:
    return COMPASS_8[int(((deg + 22.5) % 360.0) // 45.0)]


def parse_fhl(data: bytes) -> Tuple[dict, List[LogRecord]]:
    if len(data) < LOG_HDR_SIZE:
        raise ValueError(f"file too short: {len(data)} B")
    fourcc, ver, flags, count, freq_hz, hcrc = struct.unpack_from(LOG_HDR_FMT, data, 0)
    if fourcc != b"FOXL":
        raise ValueError(f"bad FourCC: {fourcc!r}")
    calc = zlib.crc32(data[:12]) & 0xFFFFFFFF
    header = {
        "ver": ver,
        "has_gnss": bool(flags & 1),
        "count": count,
        "freq_hz": freq_hz,
        "crc_ok": calc == hcrc,
    }
    records: List[LogRecord] = []
    off = LOG_HDR_SIZE
    while off + LOG_REC_SIZE <= len(data):
        chunk = data[off : off + LOG_REC_SIZE]
        (
            seq, deg, rfreq, dbm_x2, snr, noise, ant_cfg, agc_lock,
            rflags, _res, lat_e6, lon_e6, ts_ms, rcrc,
        ) = struct.unpack(LOG_REC_FMT, chunk)
        ok = (zlib.crc32(chunk[:28]) & 0xFFFFFFFF) == rcrc
        ant_idx = ant_cfg & 0x0F
        mnt_idx = (ant_cfg >> 4) & 0x03
        records.append(
            LogRecord(
                seq=seq,
                deg=deg,
                freq_hz=rfreq,
                dbm=dbm_x2 / 2.0,
                snr=snr,
                noise=noise,
                antenna=ANT_NAMES[ant_idx] if ant_idx < len(ANT_NAMES) else "?",
                mount_deg=MOUNT_DEGS[mnt_idx],
                has_gnss=bool(ant_cfg & 0x80),
                agc_lock=agc_lock,
                carrier=bool(rflags & 1),
                saturated=bool(rflags & 2),
                lat=lat_e6 / 1e6,
                lon=lon_e6 / 1e6,
                ts_ms=ts_ms,
                crc_ok=ok,
            )
        )
        off += LOG_REC_SIZE
    return header, records


def encode_wire(cmd: int, freq_hz: int = 0, heading_deg: int = 0, flags: int = 0) -> bytes:
    return struct.pack(WIRE_FMT, b"FOXW", 1, cmd, 0, freq_hz, heading_deg % 360, 0, flags)


def decode_wire(buf: bytes) -> dict:
    if len(buf) != WIRE_SIZE:
        raise ValueError(f"expected {WIRE_SIZE} B, got {len(buf)} B")
    fourcc, ver, cmd, dbm_x2, freq_hz, heading_deg, snr, flags = struct.unpack(WIRE_FMT, buf)
    if fourcc != b"FOXW":
        raise ValueError(f"bad FourCC: {fourcc!r}")
    return {
        "ver": ver,
        "cmd": cmd,
        "dbm": dbm_x2 / 2.0,
        "freq_hz": freq_hz,
        "heading_deg": heading_deg,
        "snr": snr,
        "carrier": bool(flags & 1),
        "beacon_on": bool(flags & 2),
        "saturated": bool(flags & 4),
    }


def triangulate_rays(points: List[Tuple[float, float, float]]) -> Optional[Tuple[float, float, float]]:
    """Least-squares intersection of bearing rays `(lat, lon, true_bearing_deg)`.

    Returns `(est_lat, est_lon, rms_err_meters)` or `None` if ill-conditioned.
    """
    if len(points) < 2:
        return None
    lat0 = sum(p[0] for p in points) / len(points)
    lon0 = sum(p[1] for p in points) / len(points)
    m_per_lat = 111_320.0
    m_per_lon = 111_320.0 * math.cos(math.radians(lat0))

    # Solve normal equations A x = b where line normal for bearing theta is (cos(t), -sin(t))
    a00 = a01 = a11 = b0 = b1 = 0.0
    lines = []
    for lat, lon, brg in points:
        x = (lon - lon0) * m_per_lon
        y = (lat - lat0) * m_per_lat
        th = math.radians(brg)
        nx, ny = math.cos(th), -math.sin(th)
        d = nx * x + ny * y
        a00 += nx * nx
        a01 += nx * ny
        a11 += ny * ny
        b0 += nx * d
        b1 += ny * d
        lines.append((nx, ny, d))

    det = a00 * a11 - a01 * a01
    if abs(det) < 1e-6:
        return None
    ex = (a11 * b0 - a01 * b1) / det
    ey = (a00 * b1 - a01 * b0) / det
    rms = math.sqrt(sum((nx * ex + ny * ey - d) ** 2 for nx, ny, d in lines) / len(lines))
    return lat0 + ey / m_per_lat, lon0 + ex / m_per_lon, rms


def to_geojson(records: List[LogRecord], ray_len_km: float = 1.5) -> dict:
    features = []
    gnss_pts = []
    for r in records:
        if r.lat == 0.0 and r.lon == 0.0:
            continue
        true_brg = (r.deg + r.mount_deg) % 360
        gnss_pts.append((r.lat, r.lon, true_brg))
        th = math.radians(true_brg)
        dlat = (ray_len_km * 1000.0 * math.cos(th)) / 111_320.0
        dlon = (ray_len_km * 1000.0 * math.sin(th)) / (111_320.0 * math.cos(math.radians(r.lat)))
        features.append({
            "type": "Feature",
            "geometry": {"type": "LineString", "coordinates": [[r.lon, r.lat], [r.lon + dlon, r.lat + dlat]]},
            "properties": {
                "seq": r.seq, "heading_deg": true_brg, "compass": compass_name(true_brg),
                "dbm": r.dbm, "snr": r.snr, "freq_hz": r.freq_hz, "antenna": r.antenna,
            },
        })
    fix = triangulate_rays(gnss_pts)
    if fix is not None:
        flat, flon, rms = fix
        features.append({
            "type": "Feature",
            "geometry": {"type": "Point", "coordinates": [flon, flat]},
            "properties": {"kind": "estimated_fox", "rms_error_m": round(rms, 1), "samples": len(gnss_pts)},
        })
    return {"type": "FeatureCollection", "features": features}


def self_test() -> int:
    # 1. Verify FOXW wire frame roundtrip
    pkt = encode_wire(WIRE_CMD_SET_FREQ, freq_hz=145_500_000, heading_deg=90, flags=3)
    assert len(pkt) == WIRE_SIZE
    dec = decode_wire(pkt)
    assert dec["freq_hz"] == 145_500_000 and dec["heading_deg"] == 90 and dec["beacon_on"]

    # 2. Verify FOXL binary log parsing + CRC-32
    hdr_body = struct.pack("<4sBBHI", b"FOXL", 1, 1, 2, 145_500_000)
    hdr = hdr_body + struct.pack("<I", zlib.crc32(hdr_body) & 0xFFFFFFFF)
    r1_body = struct.pack("<HHIhBBBBBBiiI", 1, 90, 145_500_000, -150, 40, 12, 0x81, 0, 1, 0, 48_850_000, 2_350_000, 1000)
    r1 = r1_body + struct.pack("<I", zlib.crc32(r1_body) & 0xFFFFFFFF)
    h_out, recs = parse_fhl(hdr + r1)
    assert h_out["crc_ok"] and len(recs) == 1 and recs[0].crc_ok
    assert recs[0].antenna == "Yagi" and recs[0].dbm == -75.0 and recs[0].has_gnss

    # 3. Verify 2-point triangulation accuracy
    tx_lat, tx_lon = 48.8600, 2.3600
    pts = []
    for plat, plon in ((48.8500, 2.3500), (48.8500, 2.3700)):
        dy = (tx_lat - plat) * 111_320.0
        dx = (tx_lon - plon) * 111_320.0 * math.cos(math.radians(plat))
        brg = math.degrees(math.atan2(dx, dy)) % 360.0
        pts.append((plat, plon, brg))
    fix = triangulate_rays(pts)
    assert fix is not None
    assert abs(fix[0] - tx_lat) < 0.0005 and abs(fix[1] - tx_lon) < 0.0005 and fix[2] < 10.0

    print("[PASS] foxhunt_cli.py self-test: FOXW codec, FOXL CRC-32 log, and triangulation OK")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description="Farad Fox Hunt `.fhl` & RigWire `FOXW` CLI")
    ap.add_argument("--self-test", action="store_true", help="run built-in protocol & math tests")
    ap.add_argument("--geojson", action="store_true", help="output GeoJSON with bearing rays & fix")
    ap.add_argument("file", nargs="?", help="path to `.fhl` binary log file")
    args = ap.parse_args()
    if args.self_test:
        return self_test()
    if not args.file:
        ap.error("provide a .fhl file or --self-test")
    with open(args.file, "rb") as fh:
        header, records = parse_fhl(fh.read())
    if args.geojson:
        print(json.dumps(to_geojson(records), indent=2))
        return 0
    print(f"FOXL v{header['ver']} gnss={header['has_gnss']} crc={'OK' if header['crc_ok'] else 'BAD'} records={len(records)}")
    for r in records:
        print(f"#{r.seq:03d} {r.deg:03d} {compass_name(r.deg):2s} {r.dbm:6.1f} dBm  SNR={r.snr:3d}  {r.freq_hz/1e6:7.3f} MHz  {r.antenna}({r.mount_deg}°)  {'OK' if r.crc_ok else 'CRC!'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
