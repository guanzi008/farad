#!/usr/bin/env python3
"""XFW-2: a firmware container that is a *distribution* format, not a wrapper.

What KFW v1.1 does, measured from sdk/open/kfw.h:
  - 64 B header, board_id u16 (no vendor namespace), version[12] ASCII
  - image_size / load_addr / reset_vector / image_crc32 for ONE image
  - optional multi-board slice entries of 32 B
  - one optional signature footer, one "security_epoch"
  - no payload kinds, no provenance, no dependencies, no rollback record

XFW-2 keeps nothing of that structure but keeps its goal. Where XFW-1 (and KFW)
describe *an image*, XFW-2 describes *a release*: which firmwares, for which
boards, from which commit, installable over which protocol, replaceable only by
something newer, with the vendor's own encryption and signature left intact.

Borrowed from the best available work, explicitly:
  - SUIT (RFC 9019 / draft-ietf-suit-manifest): a manifest is a small command
    program, not a bag of metadata. Severable, authenticated envelope.
  - MCUboot: protected vs unprotected TLVs; the hash covers the protected set
    only, so signatures can be added without invalidating the image.
  - TUF: a monotonic anti-rollback counter that is separate from the version
    string, because version strings lie and counters do not.
  - Reproducible builds: deterministic CBOR, sorted keys, no timestamps in the
    authenticated region.

Deliberate rejections:
  - No XML, no JSON on the wire. CBOR only, because a 24 KB bootloader cannot
    carry a JSON parser.
  - No absolute file offsets inside the authenticated manifest. Offsets are
    relative to the blob, so re-packing a payload moves nothing that is signed.
    (This is the single biggest defect in XFW-1: payload offsets are absolute,
    so the manifest must be rewritten whenever payload order changes.)
  - No "first match wins" target selection. Ambiguity is refusal.

Licence: CC0-1.0
"""
from __future__ import annotations
import hashlib, struct

MAGIC = b"XFW2"
HDR_SIZE = 128                      # bigger, and worth it: see the field table
HDR_CRC_SPAN = 22                   # the envelope's own CRC covers bytes 0..21
HDR_FULL_CRC = 126                  # CRC-16 over bytes 0..125, zeroed at 126..127

# ---- header flags --------------------------------------------------------
F_SIGNED            = 1 << 0
F_MULTI_TARGET      = 1 << 1
F_CONTAINS_NONFREE  = 1 << 2
F_REQUIRES_BACKUP   = 1 << 3
F_REQUIRES_CALIB_KEEP = 1 << 4
F_EXPERIMENTAL      = 1 << 5
F_ANTI_ROLLBACK     = 1 << 6   # counter MUST be compared and enforced
F_RECOVERY_INCLUDED = 1 << 7
F_DELTA             = 1 << 8   # payloads are binary deltas, not full images
F_DRYRUN_ONLY       = 1 << 9   # tool MUST simulate; never write flash
F_CONTAINS_CODEC    = 1 << 10  # proprietary vocoder inside; see licence field

FLAG_NAMES = {
    F_SIGNED: "SIGNED", F_MULTI_TARGET: "MULTI_TARGET",
    F_CONTAINS_NONFREE: "CONTAINS_NONFREE", F_REQUIRES_BACKUP: "REQUIRES_BACKUP",
    F_REQUIRES_CALIB_KEEP: "REQUIRES_CALIB_KEEP", F_EXPERIMENTAL: "EXPERIMENTAL",
    F_ANTI_ROLLBACK: "ANTI_ROLLBACK", F_RECOVERY_INCLUDED: "RECOVERY_INCLUDED",
    F_DELTA: "DELTA", F_DRYRUN_ONLY: "DRYRUN_ONLY", F_CONTAINS_CODEC: "CONTAINS_CODEC",
}

PAYLOAD_KINDS = {
    0x01: "firmware", 0x02: "bootloader", 0x03: "recovery", 0x04: "patch",
    0x05: "calibration", 0x06: "codec", 0x07: "asset", 0x08: "codeplug_default",
    0x09: "hal_profile", 0x0A: "documentation", 0x0B: "license_text",
}
KIND_IDS = {v: k for k, v in PAYLOAD_KINDS.items()}

# Install transports. A tool that does not implement one MUST refuse.
TRANSPORTS = {
    0x01: "quansheng-packed", 0x02: "quansheng-raw", 0x03: "stm32-dfu",
    0x04: "cps-native", 0x05: "uf2-msc", 0x06: "swd-openocd",
    0x07: "uart-xmodem", 0x08: "raw-flash-offset", 0x09: "vendor-cps",
    0x0A: "recovery-inband",
}

HASH_SHA256, HASH_SHA512, HASH_BLAKE3, HASH_SHA3_256 = 0x01, 0x02, 0x03, 0x04


def crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def _cbor_head(major, n):
    if n < 24:    return bytes([major + n])
    if n < 256:   return bytes([major + 24, n])
    if n < 65536: return bytes([major + 25]) + struct.pack(">H", n)
    if n < 2**32: return bytes([major + 26]) + struct.pack(">I", n)
    return bytes([major + 27]) + struct.pack(">Q", n)


def cbor(v) -> bytes:
    """Deterministic CBOR: shortest-form ints, sorted map keys, no indefinite
    lengths. Two builds of the same input produce identical bytes, which is
    what makes the manifest hash publishable and the release verifiable."""
    if v is None: return b"\xf6"
    if v is True: return b"\xf5"
    if v is False: return b"\xf4"
    if isinstance(v, int):
        if v >= 0: return _cbor_head(0x00, v)
        return _cbor_head(0x20, -1 - v)
    if isinstance(v, bytes): return _cbor_head(0x40, len(v)) + v
    if isinstance(v, str):
        b = v.encode(); return _cbor_head(0x60, len(b)) + b
    if isinstance(v, (list, tuple)):
        return _cbor_head(0x80, len(v)) + b"".join(cbor(x) for x in v)
    if isinstance(v, dict):
        items = sorted(v.items(), key=lambda kv: (str(type(kv[0])), kv[0]))
        return _cbor_head(0xA0, len(items)) + b"".join(cbor(k) + cbor(x) for k, x in items)
    raise TypeError(f"cannot encode {type(v)}")


# ---------------------------------------------------------------- model
class Target:
    """One (chipset, board, revision, frontend) combination."""

    def __init__(self, name, vendor_id, hwid, mcu_family, arch,
                 flash_min_kb=0, sram_min_kb=0, board_rev_min=0, board_rev_max=0xFF,
                 rf_frontends=(), models=(), tier=0, notes=""):
        self.name = name
        self.vendor_id = vendor_id      # u16, from a registry, never guessed
        self.hwid = hwid                # u32, 0 = "any board of this vendor"
        self.mcu_family = mcu_family    # e.g. "py32f071", "stm32f405", "csky-ck803s"
        self.arch = arch                # armv6-m, armv7e-m, riscv32ec, csky-ck803, xtensa-lx6
        self.flash_min_kb = flash_min_kb
        self.sram_min_kb = sram_min_kb
        self.board_rev_min, self.board_rev_max = board_rev_min, board_rev_max
        self.rf_frontends = list(rf_frontends)
        self.models = list(models)
        self.tier = tier
        self.notes = notes

    def to_map(self):
        return {
            "name": self.name, "vendor_id": self.vendor_id, "hwid": self.hwid,
            "mcu_family": self.mcu_family, "arch": self.arch,
            "flash_min_kb": self.flash_min_kb, "sram_min_kb": self.sram_min_kb,
            "board_rev": [self.board_rev_min, self.board_rev_max],
            "rf_frontends": self.rf_frontends, "models": self.models,
            "tier": self.tier, "notes": self.notes,
        }


class Payload:
    def __init__(self, kind, data, target_index=0, rel_offset=0, load_addr=None,
                 align=4, native_format="", native_sig="", native_crc=None,
                 compression=0, delta_from=""):
        self.kind, self.data = kind, data
        self.target_index = target_index
        self.rel_offset = rel_offset          # relative to blob start, NEVER absolute
        self.load_addr = load_addr
        self.align = align
        self.native_format = native_format    # e.g. "quansheng-encrypted-v2"
        self.native_sig = native_sig          # e.g. "minisign:5B2C47F45817851B"
        self.native_crc = native_crc
        self.compression = compression        # 0 none, 1 lz4, 2 heatshrink
        self.delta_from = delta_from

    def to_map(self):
        m = {
            "kind": KIND_IDS[self.kind] if isinstance(self.kind, str) else self.kind,
            "rel_offset": self.rel_offset,
            "length": len(self.data),
            "sha256": hashlib.sha256(self.data).hexdigest(),
            "align": self.align,
            "compression": self.compression,
            "target": self.target_index,
        }
        if self.load_addr is not None: m["load_addr"] = self.load_addr
        if self.native_format: m["native_format"] = self.native_format
        if self.native_sig: m["native_sig"] = self.native_sig
        if self.native_crc is not None: m["native_crc"] = self.native_crc
        if self.delta_from: m["delta_from"] = self.delta_from
        return m


class Install:
    def __init__(self, transport, target_index=0, entry=None, erase="sector",
                 chunk=256, verify="sha256", post_action="reboot",
                 backup_required=False, est_seconds=0, protocol_version=1,
                 vid_pid="", baud=0):
        self.transport = transport
        self.target_index = target_index
        self.entry, self.erase, self.chunk = entry, erase, chunk
        self.verify, self.post_action = verify, post_action
        self.backup_required = backup_required
        self.est_seconds = est_seconds
        self.protocol_version = protocol_version
        self.vid_pid, self.baud = vid_pid, baud

    def to_map(self):
        return {
            "transport": TRANSPORTS[self.transport] if self.transport in TRANSPORTS else self.transport,
            "target": self.target_index, "entry": self.entry or 0,
            "erase": self.erase, "chunk": self.chunk, "verify": self.verify,
            "post_action": self.post_action, "backup_required": self.backup_required,
            "est_seconds": self.est_seconds, "protocol_version": self.protocol_version,
            "vid_pid": self.vid_pid, "baud": self.baud,
        }


class Release:
    """The whole thing. Build it, serialize it, verify it, match it."""

    def __init__(self, identity, targets, payloads, install=(), flags=0,
                 rollback_counter=0, min_bootloader=0, license_map=None,
                 comments="", dependencies=(), min_baseband=0, build_id=0,
                 install_hint=0, release_uuid=b""):
        self.min_baseband = min_baseband
        self.build_id = build_id
        self.install_hint = install_hint
        self.release_uuid = release_uuid
        self.identity = identity
        self.targets = list(targets)
        self.payloads = list(payloads)
        self.install = list(install)
        self.flags = flags
        self.rollback_counter = rollback_counter
        self.min_bootloader = min_bootloader
        self.license_map = license_map or {}
        self.comments = comments
        self.dependencies = list(dependencies)

    # ---- manifest ----
    def manifest(self) -> bytes:
        man = {
            "format": "xfw/2",
            "identity": self.identity,
            "targets": [t.to_map() for t in self.targets],
            "payloads": [p.to_map() for p in self.payloads],
            "install": [i.to_map() for i in self.install],
            "rollback_counter": self.rollback_counter,
            "min_bootloader": self.min_bootloader,
            "min_baseband": self.min_baseband,
            "license_map": self.license_map,
            "comments": self.comments,
            "dependencies": self.dependencies,
        }
        return cbor(man)

    def blob(self) -> bytes:
        out = bytearray()
        for p in self.payloads:
            while len(out) % max(1, p.align):
                out += b"\x00"
            p.rel_offset = len(out)
            out += p.data
        return bytes(out)

    def header(self, man_bytes: bytes, blob_bytes: bytes) -> bytes:
        flags = self.flags
        if len(self.targets) > 1: flags |= F_MULTI_TARGET
        if any(p.native_sig for p in self.payloads): flags |= F_SIGNED
        if any(p.kind == "recovery" for p in self.payloads): flags |= F_RECOVERY_INCLUDED
        if any(p.kind == "codec" for p in self.payloads): flags |= F_CONTAINS_CODEC
        if self.rollback_counter: flags |= F_ANTI_ROLLBACK

        man_sha = hashlib.sha256(man_bytes).digest()
        man_off = HDR_SIZE
        blob_off = HDR_SIZE + len(man_bytes)
        total = blob_off + len(blob_bytes)

        h = bytearray(HDR_SIZE)
        h[0:4] = MAGIC
        # --- the shared 24-byte envelope. No field here is scratched space: every
        # byte below is assigned, and the extension area is the TLV area.
        h[4] = 16                                    # kind = backplane
        h[5] = 2                                     # major
        h[6] = 1                                     # min_reader
        h[7] = flags & 0xFF                          # flags 0..7
        struct.pack_into("<IIIHH", h, 8, HDR_SIZE, total, 0, 0, 0)
        struct.pack_into("<H", h, 22, crc16(bytes(h[:22])))
        # --- BACKPLANE continues ---
        struct.pack_into("<H", h, 24, 0)             # minor
        struct.pack_into("<H", h, 26, flags >> 8)    # flags 8..15
        struct.pack_into("<IIII", h, 28, man_off, len(man_bytes),
                         blob_off, len(blob_bytes))
        h[44] = 1                                    # format_rev
        h[45:48] = bytes(3)                          # target_flags, per-release hints
        struct.pack_into("<Q", h, 48, self.rollback_counter)
        struct.pack_into("<II", h, 56, self.min_bootloader, self.min_baseband)
        struct.pack_into("<HH", h, 64, len(self.targets), len(self.payloads))
        h[68:100] = man_sha
        uuid = self.release_uuid if hasattr(self, "release_uuid") else b""
        h[100:120] = (uuid + bytes(20))[:20]
        struct.pack_into("<I", h, 120, self.build_id)
        struct.pack_into("<H", h, 124, self.install_hint)
        # The envelope CRC covers only 22 bytes, which is right for the envelope but
        # leaves bytes 24..125 -- the rollback counter, the target count, the manifest
        # digest -- unprotected. A single flipped bit in `target_count` or
        # `rollback_counter` would then be believed. So BACKPLANE also carries a CRC
        # over its whole header. Two CRCs because they answer different questions: the
        # envelope one says "this is a well-formed envelope", this one says "the rest
        # of the header survived the trip".
        struct.pack_into("<H", h, HDR_FULL_CRC, crc16(bytes(h[:HDR_FULL_CRC])))
        return bytes(h)

    def to_bytes(self) -> bytes:
        blob = self.blob()                 # assigns rel_offset before manifest()
        man = self.manifest()
        return self.header(man, blob) + man + blob

    def save(self, path):
        d = self.to_bytes()
        with open(path, "wb") as f:
            f.write(d)
        return len(d)


# ---------------------------------------------------------------- parse
class Parsed:
    def __init__(self, data: bytes):
        if len(data) < HDR_SIZE: raise ValueError("shorter than a header")
        if data[0:4] != MAGIC: raise ValueError(f"bad magic {data[0:4]!r}")
        # --- envelope first: nothing is believed before its CRC passes ---
        kind = data[4]
        if kind != 16: raise ValueError(f"not a backplane file (kind {kind})")
        ver_major, ver_minor, minr = data[5], struct.unpack_from("<H", data, 24)[0], data[6]
        if minr > 1:
            raise ValueError(f"file requires bootloader reader {minr}, this is 1")
        stored_crc = struct.unpack_from("<H", data, 22)[0]
        if crc16(data[:22]) != stored_crc:
            raise ValueError("envelope CRC mismatch")
        if crc16(data[:HDR_FULL_CRC]) != struct.unpack_from("<H", data, HDR_FULL_CRC)[0]:
            raise ValueError("header CRC mismatch: the header did not survive intact")
        if ver_major != 2: raise ValueError(f"unsupported major version {ver_major}")
        hdr_len, total, ext_off, ext_n = struct.unpack_from("<IIIH", data, 8)
        if hdr_len != HDR_SIZE:
            raise ValueError(f"header_len {hdr_len}, expected {HDR_SIZE}")
        if ext_n:
            raise ValueError("this reader does not implement the extension area")
        flags = data[7] | (struct.unpack_from("<H", data, 26)[0] << 8)
        man_off, man_len, blob_off, blob_len = struct.unpack_from("<IIII", data, 28)
        man_sha = data[68:100]
        # 48..55 rollback_counter u64, 56..59 min_bootloader u32, 60..63 min_baseband u32,
        # 64..65 target count u16, 66..67 payload count u16.
        # Reading the counter as two u16 was a real bug: it silently made the
        # bootloader minimum the high half of the counter and moved every
        # subsequent field one slot left. It is now genuinely 64 bits, as §7 says.
        counter = struct.unpack_from("<Q", data, 48)[0]
        min_bl = struct.unpack_from("<I", data, 56)[0]
        min_bb = struct.unpack_from("<I", data, 60)[0]
        n_tgt, n_pay = struct.unpack_from("<HH", data, 64)
        self.build_id = struct.unpack_from("<I", data, 120)[0]
        self.install_hint = struct.unpack_from("<H", data, 124)[0]
        self.release_uuid = data[100:120]
        if total != len(data):
            raise ValueError(f"header says {total} B, file has {len(data)} B")
        if man_off != HDR_SIZE: raise ValueError("manifest must start at the header end")
        man = data[man_off:man_off + man_len]
        if hashlib.sha256(man).digest() != man_sha:
            raise ValueError("manifest SHA-256 mismatch")
        self.data, self.flags = data, flags
        self.version = (ver_major, ver_minor)
        self.counter, self.min_bootloader, self.min_baseband = counter, min_bl, min_bb
        self.blob_off = blob_off
        self.manifest = _cbor_decode(man, 0)[0]
        self.n_targets_header, self.n_payloads_header = n_tgt, n_pay

    def blob(self) -> bytes: return self.data[self.blob_off:]

    def payload_bytes(self, entry) -> bytes:
        b = self.blob()
        off, ln = entry["rel_offset"], entry["length"]
        if off + ln > len(b): raise ValueError("payload runs past the blob")
        return b[off:off + ln]

    def verify(self) -> list[str]:
        p = []
        if not self.manifest.get("payloads"): p.append("no payloads")
        kinds = {e["kind"] for e in self.manifest.get("payloads", [])}
        if KIND_IDS["firmware"] not in kinds:
            p.append("no payload of kind firmware")
        for e in self.manifest.get("payloads", []):
            d = self.payload_bytes(e)
            if hashlib.sha256(d).hexdigest() != e["sha256"]:
                p.append(f"payload {e['kind']} SHA-256 mismatch")
            if e.get("native_crc") is not None and crc16(d) != e["native_crc"]:
                p.append(f"payload {e['kind']} native_crc mismatch")
        if len(self.manifest.get("targets", [])) != self.n_targets_header:
            p.append("target count disagrees between header and manifest")
        if len(self.manifest.get("payloads", [])) != self.n_payloads_header:
            p.append("payload count disagrees between header and manifest")
        # every payload's target index must exist
        n = len(self.manifest.get("targets", []))
        for e in self.manifest.get("payloads", []):
            if e.get("target", 0) >= n:
                p.append(f"payload {e['kind']} references missing target {e['target']}")
        # a release that requires a backup should say so in install too
        if self.flags & F_REQUIRES_BACKUP:
            if not any(i.get("backup_required") for i in self.manifest.get("install", [])):
                p.append("REQUIRES_BACKUP is set but no install step requires a backup")
        return p


def _cbor_decode(b, i):
    ib = b[i]; major, info = ib >> 5, ib & 0x1F; i += 1
    if major in (0, 1):
        n = info if info < 24 else (b[i] if info == 24 else
            (struct.unpack_from(">H", b, i)[0] if info == 25 else
             (struct.unpack_from(">I", b, i)[0] if info == 26 else
              struct.unpack_from(">Q", b, i)[0])))
        i += 0 if info < 24 else (1 if info == 24 else (2 if info == 25 else (4 if info == 26 else 8)))
        return (n if major == 0 else -1 - n), i
    if major in (2, 3):
        n = info if info < 24 else (b[i] if info == 24 else
            (struct.unpack_from(">H", b, i)[0] if info == 25 else
             (struct.unpack_from(">I", b, i)[0] if info == 26 else
              struct.unpack_from(">Q", b, i)[0])))
        i += 0 if info < 24 else (1 if info == 24 else (2 if info == 25 else (4 if info == 26 else 8)))
        raw = b[i:i + n]; i += n
        return (raw if major == 2 else raw.decode()), i
    if major == 4:
        n = info if info < 24 else (b[i] if info == 24 else struct.unpack_from(">H", b, i)[0])
        i += 0 if info < 24 else (1 if info == 24 else 2)
        out = []
        for _ in range(n):
            v, i = _cbor_decode(b, i); out.append(v)
        return out, i
    if major == 5:
        n = info if info < 24 else (b[i] if info == 24 else struct.unpack_from(">H", b, i)[0])
        i += 0 if info < 24 else (1 if info == 24 else 2)
        out = {}
        for _ in range(n):
            k, i = _cbor_decode(b, i)
            v, i = _cbor_decode(b, i)
            out[k] = v
        return out, i
    if major == 7:
        return {0xF4: False, 0xF5: True, 0xF6: None}.get(ib), i
    raise ValueError(f"unsupported CBOR major {major}")


# ---------------------------------------------------------------- matching
def match_targets(targets, vendor_id=None, hwid=None, mcu_family=None,
                  arch=None, flash_kb=None, sram_kb=None, rf_frontend=None,
                  board_rev=None, tier=None, model=None):
    """Return (target, None) or (None, reason). Ambiguity is refusal."""
    hits = []
    missing_hwid = False
    for t in targets:
        if vendor_id is not None and t.get("vendor_id") != vendor_id: continue
        hw = t.get("hwid", 0)
        if hw and hwid is not None and hw != hwid: continue
        if hw and hwid is None:
            missing_hwid = True
            continue
        if t.get("mcu_family") and mcu_family and t["mcu_family"] != mcu_family: continue
        if t.get("arch") and arch and t["arch"] != arch: continue
        if flash_kb is not None and t.get("flash_min_kb", 0) > flash_kb: continue
        if sram_kb is not None and t.get("sram_min_kb", 0) > sram_kb: continue
        if rf_frontend and t.get("rf_frontends") and rf_frontend not in t["rf_frontends"]: continue
        if board_rev is not None:
            lo, hi = t.get("board_rev", [0, 255])
            if not (lo <= board_rev <= hi): continue
        if tier is not None and t.get("tier") not in (None, tier): continue
        if model and t.get("models") and model not in t["models"]: continue
        hits.append(t)
    if not hits:
        if missing_hwid:
            return None, ("no target matches: this package requires a hardware ID and "
                          "the device did not report one")
        return None, "no target matches this device"
    if len(hits) > 1:
        return None, (f"{len(hits)} targets match ({', '.join(repr(h.get('name')) for h in hits)})"
                      " - refusing to guess")
    return hits[0], None


def anti_rollback_ok(device_counter: int, release_counter: int, stored_min: int = 0) -> bool:
    """TUF-style monotonic check. A release whose counter is not strictly newer
    than the device's is refused, regardless of what its version string says.
    This is the only defence against a well-formed, correctly-signed downgrade
    to a version with a known bug."""
    floor = max(device_counter, stored_min)
    return release_counter > floor
