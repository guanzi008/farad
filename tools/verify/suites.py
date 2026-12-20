"""Single-responsibility verification suites for Farad."""

from __future__ import annotations

import os
import re
import subprocess
import sys
import time
from pathlib import Path

from . import FAIL, PASS, SKIP, WARN, SuiteResult, SuiteSpec

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
TOOLS_DIR = REPO_ROOT / "tools"
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import stackcheck  # noqa: E402

_TEST_RESULT_RE = re.compile(
    r"test result: (\w+)\.\s+(\d+) passed;\s+(\d+) failed;\s+(\d+) ignored;"
)
_FAILED_TEST_RE = re.compile(r"^test (\S+) \.\.\. FAILED$", re.MULTILINE)


def _host_target() -> str:
    res = subprocess.run(
        ["rustc", "-vV"],
        capture_output=True,
        text=True,
        env=cli_ui.cargo_env(),
        check=True,
    )
    for line in res.stdout.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise RuntimeError("unable to determine host target from rustc -vV")


def _run(cmd: list[str], timeout: int = 300) -> tuple[int, str]:
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=cli_ui.cargo_env(),
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    combined = (proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")
    return proc.returncode, combined.strip()


def _parse_cargo_tests(output: str) -> tuple[int, int, int, int, list[str]]:
    passed = failed = ignored = suites = 0
    for m in _TEST_RESULT_RE.finditer(output):
        suites += 1
        passed += int(m.group(2))
        failed += int(m.group(3))
        ignored += int(m.group(4))
    failed_names = _FAILED_TEST_RE.findall(output)
    return passed, failed, ignored, suites, failed_names


def suite_arch(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    checks: list[tuple[str, list[str]]] = [
        ("invariants", [sys.executable, str(TOOLS_DIR / "check_firmware_invariants.py")]),
        ("abi", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "abi", "--check"]),
        ("fmt", ["cargo", "fmt", "--all", "--", "--check"]),
    ]
    failed_checks: list[str] = []
    logs: list[str] = []
    for label, cmd in checks:
        rc, out = _run(cmd)
        if rc != 0:
            failed_checks.append(label)
            logs.append(f"[{label}]\n{out}")
    dt = time.monotonic() - t0
    if failed_checks:
        return SuiteResult(
            name="arch",
            status=FAIL,
            summary=f"failed: {', '.join(failed_checks)}",
            duration_s=dt,
            metrics={"failed_checks": failed_checks},
            details=failed_checks,
            output="\n\n".join(logs),
        )
    return SuiteResult(
        name="arch",
        status=PASS,
        summary="invariants · ABI v5 synced · rustfmt clean",
        duration_s=dt,
        metrics={"checks": [c[0] for c in checks]},
    )


def suite_unit(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    target = _host_target()
    extra = list(opts.get("extra_args") or [])
    rc, out = _run(["cargo", "test", "--target", target, "--workspace", *extra])
    dt = time.monotonic() - t0
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "ignored": ignored, "binaries": suites}
    if rc != 0 or failed > 0:
        return SuiteResult(
            name="unit",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed ({suites} crates)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    ign_txt = f" · {ignored} ignored" if ignored else ""
    return SuiteResult(
        name="unit",
        status=PASS,
        summary=f"{passed} passed{ign_txt} ({suites} test bins)",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_emu(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    manifest = REPO_ROOT / "emu" / "Cargo.toml"
    if not manifest.exists():
        return SuiteResult(name="emu", status=SKIP, summary="emu/Cargo.toml not found")
    target = _host_target()
    rc, out = _run(["cargo", "test", "--manifest-path", str(manifest), "--target", target])
    dt = time.monotonic() - t0
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "ignored": ignored}
    if rc != 0 or failed > 0:
        return SuiteResult(
            name="emu",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed (farad emu)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    return SuiteResult(
        name="emu",
        status=PASS,
        summary=f"{passed} silicon twin tests passed",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_budget(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    force_build = bool(opts.get("build", False))
    elf_path = REPO_ROOT / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
    logs: list[str] = []

    if force_build or not elf_path.exists():
        rc, out = _run([sys.executable, str(TOOLS_DIR / "builder.py")])
        if rc != 0:
            return SuiteResult(
                name="budget",
                status=FAIL,
                summary="release firmware build failed",
                duration_s=time.monotonic() - t0,
                output=out,
            )
    else:
        rc, out = _run([sys.executable, str(TOOLS_DIR / "builder.py"), "--check"])
        if rc != 0:
            return SuiteResult(
                name="budget",
                status=FAIL,
                summary="firmware release check failed",
                duration_s=time.monotonic() - t0,
                output=out,
            )

    try:
        st = stackcheck.analyze_elf(str(elf_path))
    except Exception as exc:
        return SuiteResult(
            name="budget",
            status=FAIL,
            summary=f"stackcheck error: {exc}",
            duration_s=time.monotonic() - t0,
            output="\n".join(logs),
        )

    dt = time.monotonic() - t0
    free = int(st["free"])
    worst = int(st["worst"])
    room = int(st["stack_room"])
    sram_used = int(st["sram_used"])
    summary = f"SRAM {sram_used} B · Stack {worst}/{room} B ({free:+d} B)"
    status = PASS if free >= 128 else (WARN if free >= 0 else FAIL)
    details = []
    if free < 128:
        details.append(f"main={st['main_depth']} B, deepest_irq={st['irq_max']} B ({st['deepest_irq']})")
        for sz, nm in st["top_main"][:4]:
            details.append(f"  {sz:4d} B  {nm}")
    return SuiteResult(
        name="budget",
        status=status,
        summary=summary,
        duration_s=dt,
        metrics=st,
        details=details,
        output="\n".join(logs),
    )


def suite_fuzz(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    target = _host_target()
    scale = str(opts.get("fuzz_scale") or os.environ.get("KERN_FUZZ_SCALE") or "25")
    env = cli_ui.cargo_env()
    env["KERN_FUZZ_SCALE"] = scale
    cmd = [
        "cargo",
        "test",
        "--release",
        "--target",
        target,
        "-p",
        "calib",
        "-p",
        "kernel",
        "-p",
        "kernfs",
        "fuzz_",
    ]
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=env,
        capture_output=True,
        text=True,
        timeout=300,
    )
    out = ((proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")).strip()
    dt = time.monotonic() - t0
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "scale": int(scale), "binaries": suites}
    if proc.returncode != 0 or failed > 0 or passed == 0:
        return SuiteResult(
            name="fuzz",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed (scale={scale}x)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    return SuiteResult(
        name="fuzz",
        status=PASS,
        summary=f"{passed} adversarial fuzz harnesses passed ({scale}x release)",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_specs(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    script = REPO_ROOT / "specs" / "impl" / "run_lattice_checks.py"
    if not script.exists():
        return SuiteResult(name="specs", status=SKIP, summary="specs/impl/run_lattice_checks.py not found")
    rc, out = _run([sys.executable, str(script)])
    dt = time.monotonic() - t0
    if rc != 0:
        return SuiteResult(
            name="specs",
            status=FAIL,
            summary="Lattice Initiative spec & conformance checks failed",
            duration_s=dt,
            output=out,
        )
    return SuiteResult(
        name="specs",
        status=PASS,
        summary="Lattice Groups 50-54 passed (NOR, BOOT, RigWire, BRD1, 17-dump TRIM)",
        duration_s=dt,
        output=out,
    )


def suite_sdk(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    script = TOOLS_DIR / "test_rigwire_sdk.py"
    if not script.exists():
        return SuiteResult(name="sdk", status=SKIP, summary="test_rigwire_sdk.py not found")
    rc, out = _run([sys.executable, str(script)])
    dt = time.monotonic() - t0
    if rc != 0:
        return SuiteResult(
            name="sdk",
            status=FAIL,
            summary="cross-language SDK verification failed",
            duration_s=dt,
            output=out,
        )
    return SuiteResult(
        name="sdk",
        status=PASS,
        summary="RigWire v2 & KRX SDKs verified",
        duration_s=dt,
        output=out,
    )


SUITES: tuple[SuiteSpec, ...] = (
    SuiteSpec("arch", "Chip isolation, zero-heap, ABI v5 sync & rustfmt", True, suite_arch),
    SuiteSpec("unit", "Workspace host unit tests (all crates)", True, suite_unit),
    SuiteSpec("emu", "Emulator ARMv6-M + PY32F071 silicon twin tests", True, suite_emu),
    SuiteSpec("budget", "Release build check, SRAM & nested-IRQ static stack margin", True, suite_budget),
    SuiteSpec("fuzz", "High-volume adversarial fuzzing (calib, scan/watch/birdie, RigWire, KernFS)", False, suite_fuzz),
    SuiteSpec("specs", "Lattice Initiative open-spec conformance (NOR, BOOT, RigWire, BRD1, 17-dump TRIM)", True, suite_specs),
    SuiteSpec("sdk", "Cross-language RigWire v2 & KRX SDK verification", False, suite_sdk),
)


def suite_map() -> dict[str, SuiteSpec]:
    return {s.name: s for s in SUITES}
