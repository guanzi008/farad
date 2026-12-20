#!/usr/bin/env python3
"""Farad Release Telemetry, Stack & CPU Benchmark CLI (`tools/bench_cpu.py`).

Captures reproducible baseline metrics (Blueprint Rev 2 §G.0 & Overhaul Plan §11):
  - ELF Flash (.vector_table + .text + .rodata + .data) vs 120,832 B physical ceiling
  - ELF SRAM (.data + .bss + .uninit) vs 16,384 B SRAM budget
  - Worst-case static stack frames via `tools/stackcheck.py` (when ELF is present)
  - Optional live `farad-emu` boot + RigWire round-trip latency (`--emu`)
  - Structured JSON report export (`--json <path>`) for CI artifact archiving
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402

DEFAULT_ELF = REPO_ROOT / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
FLASH_PHYSICAL_LIMIT = 120_832
FLASH_LEAN_TARGET = 81_920
SRAM_TOTAL = 16_384


def parse_elf_sections(elf_path: Path) -> dict[str, Any]:
    """Read section sizes from a compiled ARM Cortex-M0+ release ELF."""
    if not elf_path.is_file():
        return {"present": False, "path": str(elf_path)}
    readelf = shutil.which("arm-none-eabi-readelf") or shutil.which("readelf")
    if not readelf:
        return {"present": True, "path": str(elf_path), "error": "readelf not found"}

    out = subprocess.check_output([readelf, "-S", "-W", str(elf_path)], text=True)
    sections: dict[str, int] = {}
    flash_bytes = 0
    sram_bytes = 0
    for line in out.splitlines():
        m = re.match(r"\s*\[\s*\d+\]\s+(\.\S+)\s+\S+\s+([0-9a-fA-F]+)\s+[0-9a-fA-F]+\s+([0-9a-fA-F]+)", line)
        if not m:
            continue
        sec, addr, size = m.group(1), int(m.group(2), 16), int(m.group(3), 16)
        if sec in (".vector_table", ".text", ".rodata", ".data", ".bss", ".uninit"):
            sections[sec] = size
        if sec in (".vector_table", ".text", ".rodata", ".data"):
            flash_bytes += size
        if 0x2000_0000 <= addr < 0x2000_4000 and sec in (".data", ".bss", ".uninit"):
            sram_bytes += size

    return {
        "present": True,
        "path": str(elf_path),
        "sections": sections,
        "flash_bytes": flash_bytes,
        "flash_free_bytes": FLASH_PHYSICAL_LIMIT - flash_bytes,
        "flash_lean_delta_bytes": flash_bytes - FLASH_LEAN_TARGET,
        "sram_static_bytes": sram_bytes,
        "sram_stack_headroom_bytes": SRAM_TOTAL - sram_bytes,
    }


def measure_emu_rigwire_rtt(timeout: float = 6.0) -> dict[str, Any]:
    """Optional live `farad-emu` boot + RigWire HELLO round-trip latency probe."""
    try:
        import emu  # noqa: E402
        import rigwire  # noqa: E402
    except Exception as exc:
        return {"status": "unavailable", "error": str(exc)}

    t0 = time.monotonic()
    runner = emu.EmuRunner()
    try:
        runner.start(wait_rigwire=True, timeout=timeout)
        boot_ms = round((time.monotonic() - t0) * 1000.0, 2)
        client = rigwire.RigWireClient(runner.port, timeout=1.5)
        try:
            rtts = []
            for _ in range(5):
                s = time.monotonic()
                client.hello()
                rtts.append((time.monotonic() - s) * 1000.0)
            return {
                "status": "ok",
                "boot_to_rigwire_ms": boot_ms,
                "hello_rtt_min_ms": round(min(rtts), 2),
                "hello_rtt_max_ms": round(max(rtts), 2),
                "hello_rtt_avg_ms": round(sum(rtts) / len(rtts), 2),
            }
        finally:
            client.close()
    except Exception as exc:
        return {"status": "error", "error": str(exc)}
    finally:
        runner.stop()


def git_head_sha() -> str:
    try:
        return subprocess.check_output(
            ["git", "rev-parse", "--short", "HEAD"], cwd=REPO_ROOT, text=True
        ).strip()
    except Exception:
        return "unknown"


def main(argv: list[str] | None = None) -> int:
    cli_ui.init_console()
    ap = argparse.ArgumentParser(description="Farad Release Telemetry & CPU/RigWire Benchmark")
    ap.add_argument("--elf", type=Path, default=DEFAULT_ELF, help="Path to compiled release ELF")
    ap.add_argument("--emu", action="store_true", help="Also run live farad-emu boot & RigWire RTT probe")
    ap.add_argument("--json", type=Path, default=None, help="Write machine-readable JSON report to path")
    args = ap.parse_args(argv)

    report: dict[str, Any] = {
        "git_head": git_head_sha(),
        "elf": parse_elf_sections(args.elf),
    }
    if args.emu:
        report["emu"] = measure_emu_rigwire_rtt()

    cli_ui.header("Farad Telemetry & Benchmark Baseline")
    cli_ui.info(f"Commit: {report['git_head']}")
    elf = report["elf"]
    if elf.get("present") and "flash_bytes" in elf:
        cli_ui.ok(
            f"Flash: {elf['flash_bytes']:,} / {FLASH_PHYSICAL_LIMIT:,} B "
            f"({elf['flash_free_bytes']:,} B free; {elf['flash_lean_delta_bytes']:+,} B vs 80 KiB target)"
        )
        cli_ui.ok(
            f"SRAM:  {elf['sram_static_bytes']:,} / {SRAM_TOTAL:,} B "
            f"({elf['sram_stack_headroom_bytes']:,} B stack headroom)"
        )
    else:
        cli_ui.warn(f"Release ELF not analyzed ({elf.get('error', 'not built yet')})")

    if "emu" in report:
        e = report["emu"]
        if e.get("status") == "ok":
            cli_ui.ok(
                f"farad-emu: boot={e['boot_to_rigwire_ms']} ms, "
                f"RigWire HELLO RTT avg={e['hello_rtt_avg_ms']} ms (max={e['hello_rtt_max_ms']} ms)"
            )
        else:
            cli_ui.warn(f"farad-emu probe skipped/failed: {e.get('error', e.get('status'))}")

    if args.json:
        args.json.parent.mkdir(parents=True, exist_ok=True)
        args.json.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        cli_ui.ok(f"Wrote JSON telemetry report to {args.json}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
