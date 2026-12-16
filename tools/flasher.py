#!/usr/bin/env python3
"""Farad Firmware Flasher CLI — modular multi-target, multi-protocol bootloader utility."""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
from flash import (  # noqa: E402
    BAUDRATE_DEFAULT,
    OBFUS_TBL as _OBFUS_BYTES,
    PROTOCOLS,
    QuanshengFraming,
    crc16_x25,
    crc16_xmodem,
    detect_bootloader,
    discover_default_firmware,
    find_port,
    list_protocols,
    load_firmware_image,
    open_port,
    xor16_inplace,
)
from flash.protocols import quansheng_v7 as _qv7, quansheng_v8 as _qv8  # noqa: E402

cli_ui.init_console()
_C = cli_ui.ansi_map()
RESET = _C["RESET"]
BOLD = _C["BOLD"]
GREEN = _C["GREEN"]
GRAY = _C["GRAY"]

# ── Backward-compatible protocol constants (consumed by Farad Dock) ─────────
BAUDRATE = BAUDRATE_DEFAULT
VID_PID_TARGET = "36b7:0001"

MSG_NOTIFY_DEV_INFO = _qv7.MSG_DEV_INFO
MSG_NOTIFY_BL_VER = _qv7.MSG_BL_VER
MSG_PROG_FW = _qv7.MSG_PROG_FW
MSG_PROG_FW_RESP = _qv7.MSG_PROG_FW_RESP
MSG_REBOOT = _qv7.MSG_REBOOT

MSG_K10_HELLO = _qv8.MSG_HELLO
MSG_K10_HELLO_RESP = _qv8.MSG_HELLO_RESP
MSG_K10_PROV_WRITE = _qv8.MSG_PROV_WRITE
MSG_K10_PROV_RESP = _qv8.MSG_PROV_RESP
MSG_K10_DEV_INFO = _qv8.MSG_DEV_INFO
MSG_K10_BL_VER = _qv8.MSG_BL_VER
MSG_K10_PROG_FW = _qv8.MSG_PROG_FW
MSG_K10_PROG_FW_RESP = _qv8.MSG_PROG_FW_RESP
MSG_K10_FLASH_READ = _qv8.MSG_FLASH_READ
MSG_K10_FLASH_RRESP = _qv8.MSG_FLASH_RRESP
MSG_K10_FLASH_WRITE = _qv8.MSG_FLASH_WRITE
MSG_K10_FLASH_WRESP = _qv8.MSG_FLASH_WRESP

OBFUS_TBL = list(_OBFUS_BYTES)


class Protocol(QuanshengFraming):
    """Compatibility wrapper exposing `Protocol(port)` for Farad Dock & legacy scripts."""

    def __init__(self, port: str, baudrate: int = BAUDRATE) -> None:
        super().__init__(ser=None, port=port, use_x25=False, verbose=False)
        self.baudrate = baudrate

    def connect(self) -> None:
        try:
            self.ser = open_port(self.port, baudrate=self.baudrate, timeout=0.0, write_timeout=1.0)
        except Exception as exc:
            cli_ui.err(f"Could not open port {self.port}: {exc}")
            sys.exit(cli_ui.EXIT_ERR)

    def close(self) -> None:
        if self.ser is not None:
            try:
                self.ser.close()
            except Exception:
                pass
            self.ser = None

    @staticmethod
    def obfuscate(data: bytearray) -> None:
        xor16_inplace(data)

    @staticmethod
    def crc16_xmodem(data: bytes | bytearray) -> int:
        return crc16_xmodem(data)

    @staticmethod
    def crc16_x25(data: bytes | bytearray) -> int:
        return crc16_x25(data)


def draw_progress(
    current: int,
    total: int,
    width: int = 25,
    status_override: str | None = None,
    color_override: str | None = None,
    stats: str | None = None,
) -> str:
    uni = cli_ui.supports_unicode()
    if status_override:
        bar = ("█" if uni else "#") * width
        return f"{color_override or ''}[{bar}]{RESET} {BOLD}{status_override}{RESET}"
    return cli_ui.progress_bar(current, total, width=width, stats=stats)


def load_xfw(
    file_path: str,
    target: str | None = None,
    mac_key: str | None = None,
    lms_pubkey: str | None = None,
    decrypt_key: str | None = None,
) -> bytes:
    img = load_firmware_image(
        file_path,
        target=target,
        mac_key=mac_key,
        lms_pubkey=lms_pubkey,
        decrypt_key=decrypt_key,
    )
    cli_ui.ok(img.summary)
    return img.data


def flash_process(
    proto: QuanshengFraming,
    fw_data: bytes,
    *,
    protocol_id: str | None = None,
    expected_base: int | None = None,
    block_delay_s: float | None = None,
    dry_run: bool = False,
    force: bool = False,
) -> None:
    cli_ui.info("Waiting for bootloader (Hold PTT + Turn ON)...")
    spinner = "|/-\\"
    spin = [0]

    def _on_wait(elapsed: float) -> None:
        if elapsed > 1.0:
            sys.stdout.write(f"\r {spinner[spin[0] % 4]} ")
            sys.stdout.flush()
            spin[0] += 1

    try:
        driver, bl_info = detect_bootloader(proto, protocol_id=protocol_id, on_wait=_on_wait)
    except TimeoutError as exc:
        sys.stdout.write("\r   \r")
        cli_ui.err(str(exc))
        sys.exit(cli_ui.EXIT_ERR)

    sys.stdout.write("\r   \r")
    cli_ui.ok(
        f"Bootloader Found ({bl_info.protocol_name}): "
        f"{BOLD}{bl_info.version}{RESET} (UID: {bl_info.uid.hex()[:8]}...)"
    )

    if expected_base is not None and expected_base != bl_info.app_flash_base and not force:
        cli_ui.err(
            f"Target mismatch: firmware is linked at 0x{expected_base:08X} "
            f"but connected {bl_info.protocol_name} expects 0x{bl_info.app_flash_base:08X}. "
            f"Rebuild for the matching target (or pass --force to override)."
        )
        sys.exit(cli_ui.EXIT_ERR)

    if dry_run:
        driver.handshake(proto, bl_info)
        cli_ui.ok(f"Dry-run handshake OK ({len(fw_data):,} B ready for {bl_info.protocol_id})")
        return

    cli_ui.info(f"Flashing via {BOLD}{driver.id}{RESET} ({len(fw_data) / 1024:.1f} KB)...")
    last_draw = [0.0]

    def _on_progress(done: int, total: int, elapsed: float, rate: float, retries_used: int) -> None:
        # Throttle terminal redraws to 20 Hz so stdout flush never stalls fast USB-CDC/TCP links
        if done != 1 and done != total and (elapsed - last_draw[0]) < 0.05:
            return
        last_draw[0] = elapsed
        rem_s = ((total - done) * (elapsed / done)) if done > 0 and elapsed > 0 else 0.0
        retry_note = f" · {retries_used}r" if retries_used else ""
        if done == total:
            stats = f"{elapsed:.2f}s @ {rate:.1f} KB/s{retry_note}"
            line = draw_progress(done, total, status_override=f"Complete ({stats})", color_override=GREEN)
        else:
            stats = f"{rate:.1f} KB/s · ETA {rem_s:.1f}s{retry_note}"
            line = draw_progress(done, total, stats=stats)
        sys.stdout.write(f"\r\033[K{line}")
        sys.stdout.flush()

    try:
        res = driver.flash(proto, bl_info, fw_data, block_delay_s=block_delay_s, progress_cb=_on_progress)
    except RuntimeError as exc:
        print()
        cli_ui.err(str(exc))
        sys.exit(cli_ui.EXIT_ERR)
    print()
    if res.retries_used:
        cli_ui.warn(
            f"Recovered {res.retries_used} transient error(s) (adaptive pacing stepped to {res.final_delay_ms} ms)"
        )


def _print_protocols() -> None:
    rows = []
    for p in list_protocols():
        rows.append([p.id, p.name, ", ".join(p.targets), f"0x{p.app_flash_base:08X}", f"{p.page_size} B"])
    cli_ui.table(["ID", "Protocol", "Targets", "App Base", "Page"], rows)


def main() -> None:
    parser = argparse.ArgumentParser(
        prog="farad flash",
        description="Farad multi-target, multi-protocol serial bootloader flasher",
    )
    parser.add_argument("file", nargs="?", help="Firmware image (.xfw, raw .bin, .qs.bin, or Quansheng XOR-128)")
    parser.add_argument("--port", "-p", help="Serial device or emulator tcp://host:port")
    parser.add_argument("--baud", "-b", type=int, default=BAUDRATE, help=f"Serial baudrate (default: {BAUDRATE})")
    parser.add_argument("--target", "-t", help="Target slug for multi-target .xfw (e.g. uv-k1, uv-k10pro)")
    parser.add_argument(
        "--protocol",
        choices=["auto", *PROTOCOLS.keys()],
        default="auto",
        help="Force bootloader protocol",
    )
    parser.add_argument("--probe", action="store_true", help="Probe connected bootloader and exit without flashing")
    parser.add_argument("--list-protocols", action="store_true", help="List supported bootloader protocols and exit")
    parser.add_argument("--dry-run", action="store_true", help="Validate image and bootloader handshake without erasing flash")
    parser.add_argument("--safe", action="store_true", help="Use conservative 80 ms inter-page settle gap for marginal USB-UART cables")
    parser.add_argument("--block-delay", type=float, default=None, help="Override inter-page settle delay in seconds")
    parser.add_argument("--force", action="store_true", help="Bypass target flash-base mismatch safety check")
    parser.add_argument("--mac-key", help="16-byte hex key (or file) to verify Ascon-128-MAC auth")
    parser.add_argument("--lms-pubkey", help="32-byte hex public key (or file) to verify PQ LMS-Ascon signature")
    parser.add_argument("--decrypt-key", help="16-byte hex key (or file) for encrypted .xfw payloads")
    parser.add_argument("--verbose", "-v", action="store_true")
    args = parser.parse_args()

    cli_ui.header("Farad Firmware Flasher", "Multi-target serial & TCP bootloader suite")

    if args.list_protocols:
        _print_protocols()
        return

    protocol_id = None if args.protocol == "auto" else args.protocol

    if args.probe:
        port, _desc = find_port(args.port)
        if not port:
            cli_ui.err("No suitable port found.")
            sys.exit(cli_ui.EXIT_ERR)
        cli_ui.info(f"Port: {BOLD}{port}{RESET}")
        proto = Protocol(port, baudrate=args.baud)
        proto.verbose = args.verbose
        proto.connect()
        try:
            cli_ui.info("Waiting for bootloader beacon (Hold PTT + Turn ON)...")
            _drv, info = detect_bootloader(proto, protocol_id=protocol_id)
            cli_ui.ok(
                f"Detected {BOLD}{info.protocol_name}{RESET} [{info.protocol_id}] · "
                f"v{info.version} · UID {info.uid.hex()} · App Base 0x{info.app_flash_base:08X}"
            )
        except TimeoutError as exc:
            cli_ui.err(str(exc))
            sys.exit(cli_ui.EXIT_ERR)
        finally:
            proto.close()
        return

    fw_path = Path(args.file) if args.file else discover_default_firmware()
    if fw_path is None or not fw_path.is_file():
        cli_ui.err("No firmware file found.")
        sys.exit(cli_ui.EXIT_ERR)

    try:
        img = load_firmware_image(
            fw_path,
            target=args.target,
            mac_key=args.mac_key,
            lms_pubkey=args.lms_pubkey,
            decrypt_key=args.decrypt_key,
        )
    except Exception as exc:
        cli_ui.err(f"Firmware load failed: {exc}")
        sys.exit(cli_ui.EXIT_ERR)

    cli_ui.ok(img.summary)
    if img.expected_base is not None:
        cli_ui.ok(
            f"Validated {len(img.data) / 1024:.1f} KB image "
            f"(SP=0x{img.initial_sp:08X}, Reset=0x{img.reset_vector:08X}, Base=0x{img.expected_base:08X})"
        )

    port, _desc = find_port(args.port)
    if not port:
        cli_ui.err("No suitable port found.")
        sys.exit(cli_ui.EXIT_ERR)
    cli_ui.info(f"Port: {BOLD}{port}{RESET}")

    proto = Protocol(port, baudrate=args.baud)
    proto.verbose = args.verbose
    proto.connect()
    try:
        delay = 0.08 if (args.safe and args.block_delay is None) else args.block_delay
        flash_process(
            proto,
            img.data,
            protocol_id=protocol_id,
            expected_base=img.expected_base,
            block_delay_s=delay,
            dry_run=args.dry_run,
            force=args.force,
        )
    except KeyboardInterrupt:
        print()
        cli_ui.warn("Cancelled.")
    finally:
        proto.close()


if __name__ == "__main__":
    main()
