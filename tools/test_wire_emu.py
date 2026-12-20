#!/usr/bin/env python3
"""RigWire + KernFS + Sideload integration test on the in-house `farad-emu` hardware emulator."""

from __future__ import annotations

import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import rigwire  # noqa: E402
from emu import Emulator, render_fb_ascii  # noqa: E402


def main() -> int:
    print("=== Farad RigWire In-House Emulator Test ===")
    emu = Emulator(
        ephemeral_flash=True,
        flash_mode="blank",
        turbo=True,
        serial_port=4458,
        ctl_port=4453,
        state_file=Path("/tmp/farad-emu-wire.json"),
    )
    emu.start(wait_rigwire=True, timeout=6.0)
    try:
        w = emu.wire()
        hello = w.hello()
        assert hello["accepted_max_payload"] >= 208, hello
        print("  • HELLO:", hello)
        ping = w.ping()
        print("  • PING:", ping)
        caps = w.caps()
        tables = w.tables()
        assert len(caps) > 0 and len(tables) > 0, (caps, tables)
        print(f"  • CAPS: {len(caps)} records, TABLES: {[t['tag'] for t in tables]}")
        ts = w.time_sync()
        print(f"  • TIME_SYNC: uptime={ts[3]}ms rtt={ts[4]}us")

        for directory in ("/", "/apps"):
            entries = emu.ls(directory)
            names = [
                f"{e['name']}/" if e["is_dir"] else f"{e['name']} ({e['size']}B)"
                for e in entries
            ]
            print(f"  • ls {directory}: {names}")

        # Full CH_DATA push/stat/pull/sector_hashes/overwrite/rm roundtrip across geometries
        for sz in (0, 17, 256, 512, 2500):
            payload = bytes(((i * 37 + sz) & 0xFF) for i in range(sz))
            w.push_bytes(payload, "/user/rw_test.bin")
            st = w.stat("/user/rw_test.bin")
            assert st["exists"] and not st["is_dir"] and st["size"] == sz, st
            if sz > 0:
                assert st["crc32"] == rigwire.crc32_ieee(payload), st
                hashes = w.sector_hashes("/user/rw_test.bin")
                expected_pages = (sz + 255) // 256
                assert len(hashes) == expected_pages, (len(hashes), expected_pages)
                for p in range(expected_pages):
                    blk = payload[p * 256 : (p + 1) * 256]
                    assert hashes[p] == rigwire.crc32_ieee(blk)
            got = w.pull_bytes("/user/rw_test.bin", quiet=True)
            assert got == payload, f"pull mismatch for {sz}B"
        w.rm("/user/rw_test.bin")
        assert not w.stat("/user/rw_test.bin")["exists"]
        print("  • CH_DATA roundtrip (0B/17B/256B/512B/2500B + sector_hashes + rm): OK")

        # Negative tests must return clean typed RigWireError without wedging session
        for bad_fn, expected_status in (
            (lambda: w.pull_bytes("/user/does_not_exist.bin", quiet=True), "NOT_FOUND"),
            (lambda: w.rm("/user/does_not_exist.bin"), "NOT_FOUND"),
            (lambda: w.push_bytes(b"nope", "/sys/forbidden.bin"), "SAFETY_BLOCKED"),
        ):
            try:
                bad_fn()
                raise AssertionError(f"Expected RigWireError({expected_status})")
            except rigwire.RigWireError as e:
                assert e.status_name == expected_status, (e.status_name, expected_status)
        assert w.ping()["uptime_ms"] >= 0
        print("  • Negative RigWireError isolation (NOT_FOUND/SAFETY_BLOCKED): OK")

        # Telemetry + Delta Screencap (via /apps/dock.mod) + Universal Authenticated Debug Facet
        sys_t = w.get_system_telemetry()
        rad_t = w.get_radio_telemetry()
        assert sys_t["sysclk_hz"] > 0 and rad_t["rx_freq_hz"] > 0
        try:
            w.screencap()
            raise AssertionError("Expected UNSUPPORTED before dock.mod is installed")
        except rigwire.RigWireError as e:
            assert e.status_name == "UNSUPPORTED", e.status_name
        dock_mod = ROOT_DIR / "packages" / "sys" / "dock" / "dock.mod"
        assert dock_mod.is_file(), f"Missing {dock_mod}"
        emu.sideload(dock_mod, force=True)
        fb_wire = w.screencap()
        assert len(fb_wire) == 1024
        jedec_raw = w.debug_read(rigwire.DEBUG_SPACE_FLASH, 0xFFFFFFFF, 4)
        spi2_raw = w.debug_read(rigwire.DEBUG_SPACE_MCU, 0x40003800, 4)
        bk_raw = w.debug_read(rigwire.DEBUG_SPACE_RADIO, 0x00, 4)
        assert len(jedec_raw) == 4 and len(spi2_raw) == 4 and len(bk_raw) == 4
        for bad_dbg in (
            lambda: w.debug_read(rigwire.DEBUG_SPACE_MCU, 0x00000000, 4),
            lambda: w.debug_write(rigwire.DEBUG_SPACE_MCU, 0x08000000, b"\x00\x00\x00\x00"),
            lambda: w.debug_write(rigwire.DEBUG_SPACE_FLASH, 0x00000000, b"\x00\x00\x00\x00"),
        ):
            try:
                bad_dbg()
                raise AssertionError("Forbidden debug access must be SafetyBlocked")
            except rigwire.RigWireError as e:
                assert e.status_name == "SAFETY_BLOCKED", e.status_name

        # Full RigWire v2 Ascon-128 OP_CORE_AUTH + FLAG_AUTH frame MAC roundtrip
        uid_12 = w.debug_read(rigwire.DEBUG_SPACE_MCU, 0x1FFF3000, 12)
        assert w.authenticate(uid_hex=uid_12.hex()) is True and w.authenticated
        auth_sys = w.get_system_telemetry()
        assert auth_sys.get("mcu_uid") == uid_12.hex(), (auth_sys.get("mcu_uid"), uid_12.hex())
        # Verify FLAG_AUTH-signed debug peek & BK4829 register read/write (REG_3F = IRQ enable)
        reg3f = w.debug_read(rigwire.DEBUG_SPACE_RADIO, 0x3F, 2)
        w.debug_write(rigwire.DEBUG_SPACE_RADIO, 0x3F, reg3f)
        assert w.debug_read(rigwire.DEBUG_SPACE_RADIO, 0x3F, 2) == reg3f
        print(
            f"  • Telemetry + Delta Screencap + FACET_SYS_DEBUG + Ascon-128 OP_CORE_AUTH OK "
            f"(sysclk={sys_t['sysclk_hz']}Hz, rx={rad_t['rx_freq_hz']}Hz, jedec={jedec_raw.hex()})"
        )

        sysinfo_mod = ROOT_DIR / "packages" / "sys" / "sysinfo" / "sysinfo.mod"
        if sysinfo_mod.is_file():
            res = emu.sideload(sysinfo_mod, force=True)
            print("  • Sideloaded sysinfo.mod:", res)

        fb0 = emu.framebuffer(direct=True)
        print(render_fb_ascii(fb0))
    finally:
        emu.stop()
    print("RigWire emulator test complete.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
