#!/usr/bin/env python3
"""Unified, modular verification runner for Farad / Lattice Initiative (`./farad verify`)."""

from __future__ import annotations

import json
import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
from verify import FAIL, PASS, SKIP, WARN, SuiteResult  # noqa: E402
from verify.suites import SUITES, suite_map  # noqa: E402


def _fmt_status(status: str) -> str:
    if status == PASS:
        return cli_ui.green(f"{status:<4}")
    if status == WARN:
        return cli_ui.yellow(f"{status:<4}")
    if status == SKIP:
        return cli_ui.gray(f"{status:<4}")
    return cli_ui.red(f"{status:<4}")


def _print_help() -> int:
    cli_ui.header("Farad Verification Suite", "Lattice Initiative · architecture, unit tests, silicon twin, specs & fuzzing")
    print(f"\n  {cli_ui.bold('Usage:')}  ./farad verify [options]\n")
    cli_ui.section("Options")
    for flag, desc in (
        ("--all", "Run all suites including opt-in cross-language SDK tests"),
        ("--suite A,B", "Run only the specified comma-separated suites"),
        ("--list", "List available verification suites and exit"),
        ("--build", "Force a fresh Cortex-M0+ release build before budget/stack check"),
        ("--fail-fast", "Stop immediately after the first failing suite"),
        ("--json", "Emit machine-readable JSON report to stdout"),
        ("-v, --verbose", "Print captured logs for all suites (failures always show logs)"),
    ):
        print(f"    {cli_ui.cyan(f'{flag:<14}')}  {desc}")
    cli_ui.section("Suites")
    for spec in SUITES:
        tag = "default" if spec.default else "opt-in"
        print(f"    {cli_ui.cyan(f'{spec.name:<10}')}  [{tag:<7}]  {spec.description}")
    print("")
    return cli_ui.EXIT_OK


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if "-h" in args or "--help" in args:
        return _print_help()

    if "--list" in args:
        cli_ui.header("Available Verification Suites")
        cli_ui.table(
            ("Suite", "Mode", "Description"),
            ((s.name, "default" if s.default else "opt-in", s.description) for s in SUITES),
        )
        return cli_ui.EXIT_OK

    as_json = "--json" in args
    verbose = "-v" in args or "--verbose" in args
    fail_fast = "--fail-fast" in args
    run_all = "--all" in args
    force_build = "--build" in args

    selected_names: list[str] | None = None
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--suite" and i + 1 < len(args):
            selected_names = [x.strip() for x in args[i + 1].split(",") if x.strip()]
            i += 2
            continue
        if a.startswith("--suite="):
            selected_names = [x.strip() for x in a.split("=", 1)[1].split(",") if x.strip()]
        i += 1

    smap = suite_map()
    if selected_names is not None:
        unknown = [n for n in selected_names if n not in smap]
        if unknown:
            cli_ui.err(f"Unknown suite(s): {', '.join(unknown)}. Run './farad verify --list'.")
            return cli_ui.EXIT_USAGE
        to_run = [smap[n] for n in selected_names]
    elif run_all:
        to_run = list(SUITES)
    else:
        to_run = [s for s in SUITES if s.default]

    t_start = time.monotonic()
    results: list[SuiteResult] = []
    for spec in to_run:
        res = spec.runner(build=force_build)
        results.append(res)
        if fail_fast and res.status == FAIL:
            break

    # Include skipped opt-in suites in summary table when running default gate
    if selected_names is None and not run_all:
        ran = {r.name for r in results}
        for spec in SUITES:
            if spec.name not in ran:
                results.append(
                    SuiteResult(
                        name=spec.name,
                        status=SKIP,
                        summary=f"opt-in (--all or --suite {spec.name})",
                    )
                )

    total_s = time.monotonic() - t_start
    failed = [r for r in results if r.status == FAIL]
    passed = [r for r in results if r.status == PASS]
    warned = [r for r in results if r.status == WARN]
    active = [r for r in results if r.status != SKIP]

    if as_json:
        payload = {
            "ok": len(failed) == 0,
            "duration_s": round(total_s, 3),
            "passed": len(passed),
            "warned": len(warned),
            "failed": len(failed),
            "suites": [r.to_dict() for r in results],
        }
        print(json.dumps(payload, indent=2))
        return cli_ui.EXIT_OK if not failed else cli_ui.EXIT_ERR

    cli_ui.header("Farad Verification Suite", "UV-K1 / PY32F071xB · Zero-Heap Cortex-M0+ Microkernel")
    cli_ui.table(
        ("Suite", "Status", "Summary", "Time"),
        (
            (
                r.name,
                _fmt_status(r.status),
                r.summary,
                f"{r.duration_s:5.2f}s" if r.status != SKIP else "   —  ",
            )
            for r in results
        ),
    )

    for r in results:
        if r.status == FAIL or (r.status == WARN and r.details) or (verbose and r.output):
            cli_ui.section(f"{r.name} ({r.status})")
            for d in r.details:
                print(f"    {d}")
            if (r.status == FAIL or verbose) and r.output:
                tail = "\n".join(r.output.splitlines()[-40:])
                print(tail)

    print("")
    if failed:
        cli_ui.err(
            f"{len(failed)}/{len(active)} suite(s) failed in {total_s:.2f}s "
            f"({len(passed)} passed, {len(warned)} warn)."
        )
        return cli_ui.EXIT_ERR
    if warned:
        cli_ui.warn(
            f"{len(passed)}/{len(active)} passed with {len(warned)} warning(s) in {total_s:.2f}s."
        )
        return cli_ui.EXIT_OK
    cli_ui.ok(f"{len(passed)}/{len(active)} suites passed in {total_s:.2f}s.")
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
