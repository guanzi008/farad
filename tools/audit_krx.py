#!/usr/bin/env python3
"""Zero-Trust Static KRX Package Security & Quality Auditor.

Audits any `.pkg` or `.mod` binary (or `--all` across `packages/`):
  1. Verifies KRX2 preamble ident, header & payload CRC-32, and retired-P0 rejection.
  2. Extracts identity, runtime profile, signature seal status, block count, hooks, and icons.
  3. Classifies declared hardware capabilities (`SEC_CAP_IMPORTS`) into security risk tiers:
       - CRITICAL: RADIO_TX, POWER_MANAGE, TASK_CONTROL, CALIB_WRITE, RAW_FLASH, SYS_RAW
       - HIGH:     RADIO_RX, AUDIO, STORAGE_WRITE, SERIAL, SERVICE_REGISTRY
       - MEDIUM:   STORAGE_READ, PREFERENCES
       - LOW:      DISPLAY_DIRECT, KEYPAD (UI-only sandboxed)
  4. Emits a concise terminal table, `--json` payload, or `--markdown` report suitable for
     GitHub Actions `$GITHUB_STEP_SUMMARY` and community package PR bots.
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import struct
import sys
import tomllib
from dataclasses import asdict, dataclass

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(REPO_ROOT, "tools"))
import pack_krx  # noqa: E402

CRITICAL_CAPS = {
    "RADIO_TX",
    "POWER_MANAGE",
    "TASK_CONTROL",
    "CALIB_WRITE",
    "RAW_FLASH",
    "SYS_RAW",
    "FLASH_RAW",
    "HW_DIRECT",
}
HIGH_CAPS = {
    "RADIO_RX",
    "AUDIO",
    "STORAGE_WRITE",
    "SERIAL",
    "SERVICE_REGISTRY",
    "USB",
    "NETWORK",
}
MEDIUM_CAPS = {
    "STORAGE_READ",
    "PREFERENCES",
    "CRYPTO",
    "TELEMETRY",
}


@dataclass
class AuditReport:
    path: str
    valid: bool
    error: str
    name: str
    author: str
    version: str
    exec_type: str
    runtime: str
    size_bytes: int
    signed: bool
    block_count: int
    hook_count: int
    has_icon_8: bool
    has_icon_16: bool
    caps: list[str]
    risk_tier: str
    advisories: list[str]


def decode_caps(mask: int) -> list[str]:
    table = pack_krx.sdk_names("KRX_CAP")
    names: list[str] = []
    remaining = mask
    for name, bit in sorted(table.items(), key=lambda kv: kv[1]):
        if bit != 0 and (bit & (bit - 1)) == 0 and (mask & bit) == bit:
            names.append(name)
            remaining &= ~bit
    if remaining:
        names.append(f"UNKNOWN(0x{remaining:X})")
    return names


def classify_risk(caps: list[str]) -> str:
    cap_set = set(caps)
    if cap_set & CRITICAL_CAPS or any(c.startswith("UNKNOWN(") for c in caps):
        return "CRITICAL"
    if cap_set & HIGH_CAPS:
        return "HIGH"
    if cap_set & MEDIUM_CAPS:
        return "MEDIUM"
    return "LOW"


def audit_file(path: str) -> AuditReport:
    rel = os.path.relpath(path, REPO_ROOT) if os.path.isabs(path) else path
    try:
        raw = open(path, "rb").read()
    except OSError as exc:
        return AuditReport(
            path=rel, valid=False, error=str(exc), name="", author="", version="",
            exec_type="", runtime="", size_bytes=0, signed=False, block_count=0,
            hook_count=0, has_icon_8=False, has_icon_16=False, caps=[],
            risk_tier="INVALID", advisories=[str(exc)],
        )

    try:
        info = pack_krx.verify_package(raw)
    except ValueError as exc:
        return AuditReport(
            path=rel, valid=False, error=str(exc), name="", author="", version="",
            exec_type="", runtime="", size_bytes=len(raw), signed=False, block_count=0,
            hook_count=0, has_icon_8=False, has_icon_16=False, caps=[],
            risk_tier="INVALID", advisories=[str(exc)],
        )

    hdr_len = struct.unpack_from("<H", raw, 8)[0]
    name = ""
    author = ""
    version = "0.0.0"
    exec_type = "App"
    cap_mask = 0
    signed = False
    block_count = 0
    hook_count = 0
    has_icon_8 = False
    has_icon_16 = False

    off = 24
    while off + 4 <= hdr_len:
        sid, slen = struct.unpack_from("<HH", raw, off)
        if slen < 4 or off + slen > hdr_len:
            break
        body = raw[off + 4 : off + slen]
        if sid == pack_krx.SEC_IDENTITY and len(body) >= 40:
            name_off = struct.unpack_from("<H", body, 0)[0]
            if 0 < name_off < hdr_len:
                name = raw[name_off:hdr_len].split(b"\x00", 1)[0].decode("utf-8", "replace")
            maj, minor, patch = body[2], body[3], body[4]
            version = f"{maj}.{minor}.{patch}"
            author = body[7:19].split(b"\x00", 1)[0].decode("utf-8", "replace")
        elif sid == pack_krx.SEC_CAP_IMPORTS and len(body) >= 4:
            cap_mask |= struct.unpack_from("<I", body, 0)[0]
        elif sid == pack_krx.SEC_SEAL:
            signed = True
        elif sid == pack_krx.SEC_BLOCK_MAP:
            block_count = len(body) // 8
        elif sid == pack_krx.SEC_TYPE_LIFECYCLE and len(body) >= 12:
            exec_type = pack_krx.EXEC_TYPE_NAMES.get(body[0], f"Type({body[0]})")
            cap_mask |= struct.unpack_from("<I", body, 8)[0]
        elif sid == pack_krx.SEC_ACTIONS:
            pos = 0
            while pos + 16 <= len(body):
                _aid, smask, _flags = struct.unpack_from("<HBB", body, pos)
                if (smask & 16) != 0:
                    hook_count += 1
                pos += 16
        elif sid == pack_krx.SEC_ASSETS:
            pos = 0
            while pos + 8 <= len(body):
                aid, _fmt, _w, _h, alen = struct.unpack_from("<HBBHH", body, pos)
                if aid == 1:
                    has_icon_8 = True
                elif aid == 2:
                    has_icon_16 = True
                pos += 8 + alen
        off += (slen + 3) & ~3

    caps = decode_caps(cap_mask)
    risk = classify_risk(caps)
    runtime = pack_krx.PROFILE_NAMES.get(info["profile"], f"0x{info['profile']:02X}")

    advisories: list[str] = []
    if risk == "CRITICAL" and not signed:
        advisories.append("Unsigned package requests CRITICAL hardware capabilities")
    if not has_icon_8 and not has_icon_16 and exec_type == "App":
        advisories.append("Missing 8x8/16x16 launcher icon assets")
    if len(raw) > 32_768:
        advisories.append(f"Large package ({len(raw):,} B > 32 KiB)")

    return AuditReport(
        path=rel,
        valid=True,
        error="",
        name=name,
        author=author,
        version=version,
        exec_type=exec_type,
        runtime=runtime,
        size_bytes=len(raw),
        signed=signed,
        block_count=block_count,
        hook_count=hook_count,
        has_icon_8=has_icon_8,
        has_icon_16=has_icon_16,
        caps=caps,
        risk_tier=risk,
        advisories=advisories,
    )


def discover_built_packages() -> list[str]:
    paths: list[str] = []
    for manifest in sorted(glob.glob(os.path.join(REPO_ROOT, "packages", "*", "*", "krx.toml"))):
        with open(manifest, "rb") as f:
            m = tomllib.load(f)
        out = os.path.join(os.path.dirname(manifest), m["output"])
        if os.path.isfile(out):
            paths.append(out)
    return paths


def format_markdown(reports: list[AuditReport]) -> str:
    lines = [
        "### KRX Zero-Trust Package Security Audit",
        "",
        "| Package | Type | Runtime | Size | Seal | Risk | Blocks | Hooks |",
        "|:---|:---|:---|---:|:---|:---|---:|---:|",
    ]
    for r in reports:
        seal = "Signed" if r.signed else "Unsigned"
        status = r.risk_tier if r.valid else f"INVALID ({r.error})"
        label = r.name or r.path
        lines.append(
            f"| `{label}` | {r.exec_type} | {r.runtime} | {r.size_bytes:,} B | {seal} | **{status}** | {r.block_count} | {r.hook_count} |"
        )
    flagged = [r for r in reports if r.advisories]
    if flagged:
        lines.append("")
        lines.append("**Advisories:**")
        for r in flagged:
            for adv in r.advisories:
                lines.append(f"- `{r.name or r.path}`: {adv}")
    return "\n".join(lines) + "\n"


def format_table(reports: list[AuditReport]) -> str:
    lines = [
        f"{'Package':24} {'Type':7} {'Runtime':15} {'Size':8} {'Seal':8} {'Risk':8} {'Caps'}",
        "-" * 96,
    ]
    for r in reports:
        seal = "Signed" if r.signed else "Unsigned"
        caps_str = ", ".join(r.caps) if r.caps else "(none)"
        if len(caps_str) > 36:
            caps_str = caps_str[:33] + "..."
        lines.append(
            f"{(r.name or r.path)[:24]:24} {r.exec_type[:7]:7} {r.runtime[:15]:15} {r.size_bytes:6} B {seal:8} {r.risk_tier:8} {caps_str}"
        )
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Static zero-trust security & quality auditor for Farad KRX packages.")
    ap.add_argument("files", nargs="*", help="Path(s) to .pkg/.mod package files")
    ap.add_argument("--all", action="store_true", help="Audit all built packages under packages/")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    ap.add_argument("--markdown", action="store_true", help="Emit GitHub-flavored Markdown report")
    ap.add_argument("--strict-unsigned-critical", action="store_true", help="Exit non-zero if an unsigned package requests CRITICAL caps")
    args = ap.parse_args(argv)

    targets = list(args.files)
    if args.all or not targets:
        targets = discover_built_packages()
    if not targets:
        print("No built KRX packages found.", file=sys.stderr)
        return 1

    reports = [audit_file(p) for p in targets]
    if args.json:
        print(json.dumps([asdict(r) for r in reports], indent=2))
    elif args.markdown:
        print(format_markdown(reports), end="")
    else:
        print(format_table(reports))

    bad = [r for r in reports if not r.valid]
    if bad:
        return 1
    if args.strict_unsigned_critical and any(r.risk_tier == "CRITICAL" and not r.signed for r in reports):
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
