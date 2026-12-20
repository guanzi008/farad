#!/usr/bin/env python3
"""Standard KRX Package Verification & Invariant Suite.

Verifies every package under `packages/`:
  1. Builds every package via `tools/pkg.py` (enforcing PIC 0-reloc, 0-undef, 0-GOT,
     page-window size limits, KRX2 header/payload CRC-32, and per-function stack ceiling).
  2. Verifies zero heap allocations (`alloc`, `Box`, `Vec`) in all Rust package sources.
  3. Verifies `packages/core/settings` has zero hardcoded `/apps/*.mod` paths (all system
     modules must hook declaratively via `scope::HOOK`).
  4. Verifies every package declaring `[[action]] hook = "..."` emits a valid `SECTION_ACTIONS`
     (`0x000B`) entry with `scope & 16 != 0` and exact `fnv1a_16(hook)` action_id.
"""

from __future__ import annotations

import os
import re
import struct
import sys
import tomllib

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(REPO_ROOT, "tools"))
import pack_krx  # noqa: E402
import pkg as pkg_tool  # noqa: E402


def fnv1a_16(point: str) -> int:
    h = 2166136261
    for b in point.encode("utf-8"):
        h = ((h ^ b) * 16777619) & 0xFFFFFFFF
    folded = (h ^ (h >> 16)) & 0xFFFF
    return 1 if folded == 0 else folded


KRX_IDENT = b"\xC0\xDE\x01\xFE"


def check_hooks_binary(krx_path: str, expected_hooks: list[tuple[str, str]]) -> list[str]:
    errs: list[str] = []
    data = open(krx_path, "rb").read()
    if len(data) < 24 or data[:4] != KRX_IDENT:
        return [f"{krx_path}: invalid KRX preamble ident"]
    hdr_len = struct.unpack_from("<H", data, 8)[0]
    off = 24
    found: list[tuple[int, int, str]] = []
    while off + 4 <= hdr_len:
        sid, slen = struct.unpack_from("<HH", data, off)
        if slen < 4 or off + slen > hdr_len:
            break
        if sid == 0x000B:
            pos = off + 4
            while pos + 16 <= off + slen:
                aid, smask, _flags = struct.unpack_from("<HBB", data, pos)
                lbl = data[pos + 4 : pos + 16].split(b"\x00", 1)[0].decode("utf-8", "replace")
                found.append((aid, smask, lbl))
                pos += 16
        off += slen
    for point, label in expected_hooks:
        want_id = fnv1a_16(point)
        if not any(aid == want_id and (sm & 16) != 0 and lbl == label[:12] for aid, sm, lbl in found):
            errs.append(f"{krx_path}: missing HOOK action point='{point}' (0x{want_id:04X}) label='{label}'")
    return errs


def check_source_invariants() -> list[str]:
    errs: list[str] = []
    pkg_root = os.path.join(REPO_ROOT, "packages")
    heap_re = re.compile(r"\b(extern\s+crate\s+alloc|alloc::|Box::new|Vec::new)\b")
    for dirpath, _, filenames in os.walk(pkg_root):
        for fn in filenames:
            if not fn.endswith(".rs"):
                continue
            full = os.path.join(dirpath, fn)
            rel = os.path.relpath(full, REPO_ROOT)
            txt = open(full, "r", encoding="utf-8", errors="replace").read()
            code = "\n".join(ln.split("//", 1)[0] for ln in txt.splitlines())
            if heap_re.search(code):
                errs.append(f"{rel}: forbidden heap allocation reference")
            if rel.startswith("packages/core/settings/src/") and re.search(r'"/apps/[^"]*\.mod', code):
                errs.append(f"{rel}: hardcoded /apps/*.mod path in settings.pkg (use scope::HOOK)")
            if fn.startswith("page_") and re.search(r"\bcall_paged\s*\(", code):
                errs.append(
                    f"{rel}: paged block calls call_paged() directly (overwrites active 2048 B page window when cache_blocks = 0; trampoline through main.rs)"
                )
    return errs


def check_p0_retired() -> list[str]:
    """Verify legacy P0 (0x11 / LeafMap) is explicitly rejected by packer and verifier."""
    errs: list[str] = []
    try:
        pack_krx.resolve_runtime_mode("p0")
        errs.append("pack_krx.resolve_runtime_mode('p0') did not reject retired P0 mode")
    except ValueError:
        pass
    try:
        pack_krx.KrxPackageBuilder("BadP0", pack_krx.CLASS_PAGED, pack_krx.RETIRED_PROFILE_P0)
        errs.append("KrxPackageBuilder allowed retired P0 profile (0x11)")
    except ValueError:
        pass

    # Build a valid paged image, then mutate its Execution profile byte to 0x11 and assert rejection.
    good = pack_krx.KrxPackageBuilder("Probe", pack_krx.CLASS_PAGED, pack_krx.PROFILE_P1_PAGED)
    good.set_payload(b"\x70\x47")
    raw = bytearray(good.build())
    # Locate SEC_EXECUTION (0x0002) and patch profile_code at +4+26, then recompute header CRC.
    hdr_len = struct.unpack_from("<H", raw, 8)[0]
    off = 24
    patched = False
    while off + 4 <= hdr_len:
        sid, slen = struct.unpack_from("<HH", raw, off)
        if sid == pack_krx.SEC_EXECUTION and slen >= 32:
            raw[off + 4 + 26] = pack_krx.RETIRED_PROFILE_P0
            patched = True
            break
        off += (slen + 3) & ~3
    if not patched:
        errs.append("Failed to locate SEC_EXECUTION in synthetic probe package")
    else:
        import zlib
        struct.pack_into("<I", raw, 16, zlib.crc32(raw[24:hdr_len]) & 0xFFFFFFFF)
        try:
            pack_krx.verify_package(bytes(raw))
            errs.append("verify_package() accepted a retired P0 (0x11) image")
        except ValueError:
            pass

    # Verify single-crate auto_page partitioning emits valid BlockMap for multi-page payloads.
    auto = pack_krx.KrxPackageBuilder("AutoPaged", pack_krx.CLASS_PAGED, pack_krx.PROFILE_P1_PAGED)
    auto.page_size = 1024
    auto.auto_page = True
    auto.set_payload(b"\x70\x47" * 1300)  # 2,600 B -> 3 x 1024 B pages
    auto_bytes = auto.build()
    info = pack_krx.verify_package(auto_bytes)
    if info["profile"] != pack_krx.PROFILE_P1_PAGED:
        errs.append("auto_page package did not emit PROFILE_P1_PAGED")
    if not any(sid == pack_krx.SEC_BLOCK_MAP and slen == 4 + 3 * 8 for sid, _, slen in info["sections"]):
        errs.append(f"auto_page package missing 3-entry BlockMap: {info['sections']}")
    return errs


def main() -> int:
    pkg_map = pkg_tool.discover_packages()
    unique_dirs = sorted(set(pkg_map.values()))
    errors: list[str] = []

    print(f"=== Farad Standard KRX Package Suite ({len(unique_dirs)} packages) ===")
    errors.extend(check_p0_retired())
    for pdir in unique_dirs:
        rel = os.path.relpath(pdir, os.path.join(REPO_ROOT, "packages"))
        pkg_tool.build_package(rel, pkg_map)
        with open(os.path.join(pdir, "krx.toml"), "rb") as f:
            m = tomllib.load(f)
        out_path = os.path.join(pdir, m["output"])
        info = pack_krx.verify_package(open(out_path, "rb").read())
        if info["profile"] not in (
            pack_krx.PROFILE_N0_FIXED,
            pack_krx.PROFILE_N1_PIC,
            pack_krx.PROFILE_P1_PAGED,
        ):
            errors.append(f"{rel}: unexpected runtime profile 0x{info['profile']:02X}")
        hooks = [(a["hook"], a["label"]) for a in m.get("action", []) if "hook" in a]
        if hooks:
            errors.extend(check_hooks_binary(out_path, hooks))

    errors.extend(check_source_invariants())

    if errors:
        print("\nFAILURES:")
        for e in errors:
            print(f"  - {e}")
        return 1
    print(f"\nOK: All {len(unique_dirs)} packages passed build, PIC, CRC-32, stack-ceiling, hook, and source invariants.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
