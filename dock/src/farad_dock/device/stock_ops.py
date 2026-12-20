"""Universal Stock & Third-Party Firmware Backup, Forensic Calibration & Factory Restore Catalog.

Supports reading untouched original calibration & EEPROM/NOR dumps from:
  - Quansheng UV-K1 / UV-K5 / UV-K5v3 / UV-K6 Stock, Egzumer, IJV, F4HWN (`0x0514`/`0x051B` CPS)
  - Quansheng UV-K10 Pro Stock (`0x02BC`/`0x02C3` K8 CPS CRC-16/X25)
  - Farad OS (`RigWire` `/sys/calib.dat` & full `.xfw` Ascon-Hash256 snapshot)
"""

from __future__ import annotations

import dataclasses
import json
import struct
import time
from pathlib import Path
from typing import Any, Callable

from .firmware import (
    build_xfw_backup_from_backend,
    k8_cps_backup_flash,
)
from .stock_calib import (
    CALIB_SIZE,
    K10PRO_SSB_PATCH_OFFSET,
    K10PRO_SSB_PATCH_SIZE,
    CalibInspection,
    convert_k10pro_to_farad_calib,
    inspect_calib,
    is_k10pro_calib_layout,
)

try:
    import flasher as _flasher
except Exception:
    _flasher = None  # type: ignore[assignment]

# Quansheng UV-K1 / UV-K5 / Egzumer / IJV / F4HWN CPS protocol constants
MSG_QS_HELLO = 0x0514
MSG_QS_HELLO_RESP = 0x0515
MSG_QS_READ_EEPROM = 0x051B
MSG_QS_READ_EEPROM_RESP = 0x051C
QS_CALIB_OFFSET = 0x1E00
QS_EEPROM_STD_SIZE = 0x2000  # 8 KiB standard 24C64 EEPROM

# UV-K10 Pro factory calibration offset in external 25Q32 SPI NOR flash
K10PRO_CALIB_OFFSET = 0x020000

DEFAULT_BACKUP_DIR = Path.home() / "Documents" / "Farad Backups"


@dataclasses.dataclass(frozen=True)
class FactoryFirmwareEntry:
    """Curated official / factory firmware entry for reverting a radio to stock."""

    id: str
    model_id: str
    title: str
    subtitle: str
    version: str
    source_kind: str  # "github_repo" | "direct_url" | "portal"
    url: str
    portal_url: str = "https://www.qsfj.com/support/downloads"


# Curated factory firmware & official Quansheng download entries per model
FACTORY_FIRMWARE_CATALOG: tuple[FactoryFirmwareEntry, ...] = (
    FactoryFirmwareEntry(
        id="qs-k1-stock",
        model_id="k1",
        title="Quansheng UV-K1 Factory Firmware",
        subtitle="Official Quansheng stock firmware (v7.x · XOR-128 auto-unpacked)",
        version="Factory Stock",
        source_kind="portal",
        url="https://www.qsfj.com/support/downloads",
    ),
    FactoryFirmwareEntry(
        id="qs-k5v3-stock",
        model_id="k5v3",
        title="Quansheng UV-K5 / UV-K5(8) / K6 Factory Firmware",
        subtitle="Official Quansheng stock firmware (auto-unpacks packed .bin)",
        version="Factory Stock",
        source_kind="portal",
        url="https://www.qsfj.com/support/downloads",
    ),
    FactoryFirmwareEntry(
        id="qs-k10pro-stock",
        model_id="k10-pro",
        title="Quansheng UV-K10 Pro Factory Firmware (8.0x)",
        subtitle="Official Quansheng K10 Pro stock firmware (XOR-128 CRC-16 verified)",
        version="8.02.x Stock",
        source_kind="portal",
        url="https://www.qsfj.com/support/downloads",
    ),
    FactoryFirmwareEntry(
        id="qs-uv5r-plus-stock",
        model_id="uv5r-plus",
        title="Quansheng UV-5R Plus Factory Firmware",
        subtitle="Official Quansheng stock firmware",
        version="Factory Stock",
        source_kind="portal",
        url="https://www.qsfj.com/support/downloads",
    ),
)

# Official Farad OS GitHub releases slug for 1-click online download
FARAD_GITHUB_REPO = "lattice-radio/farad"


def factory_entries_for_model(model_id: str) -> list[FactoryFirmwareEntry]:
    """Return factory firmware entries ordered with the detected model first."""
    low = (model_id or "k1").lower()
    exact = [e for e in FACTORY_FIRMWARE_CATALOG if e.model_id == low]
    rest = [e for e in FACTORY_FIRMWARE_CATALOG if e.model_id != low]
    return exact + rest


def identify_third_party_firmware(version_banner: str) -> str:
    """Classify a Quansheng CPS `0x0515` version banner into a friendly firmware name."""
    s = (version_banner or "").strip()
    low = s.lower()
    if not s:
        return "Quansheng Factory Firmware"
    if "ijv" in low:
        return f"IJV Firmware ({s})"
    if "egzumer" in low or "egz" in low:
        return f"Egzumer Firmware ({s})"
    if "f4hwn" in low:
        return f"F4HWN Firmware ({s})"
    if "armel" in low:
        return f"Armel Firmware ({s})"
    if "cec" in low:
        return f"CEC Firmware ({s})"
    if "k8" in low or low.startswith(("8.01", "8.02")):
        return f"Quansheng K10 Pro Stock ({s})"
    return f"Quansheng Stock ({s})"


@dataclasses.dataclass
class BackupResult:
    source_label: str
    model_id: str
    calib_original: bytes
    calib_farad: bytes
    inspection: CalibInspection
    full_dump: bytes | None = None
    full_ext: str = ".bin"
    ssb_patch: bytes | None = None
    saved_dir: Path | None = None
    files_written: list[str] = dataclasses.field(default_factory=list)


def backup_k1_k5_stock_eeprom(
    port: str,
    *,
    full_eeprom: bool = False,
    progress_cb: Callable[[float, str], None] | None = None,
) -> BackupResult:
    """Read original 512 B calibration (0x1E00..0x2000) or full 8 KiB EEPROM from Stock / Egzumer / IJV / F4HWN."""
    if _flasher is None:
        raise RuntimeError("tools/flasher.py unavailable")
    ser = _flasher.open_port(port, baudrate=_flasher.BAUDRATE, timeout=0.0, write_timeout=2.0)
    proto = _flasher.Protocol(port)
    proto.ser = ser
    try:
        ser.reset_input_buffer()
        if progress_cb:
            progress_cb(0.04, "Connecting to radio CPS (0x0514)…")
        ts = int(time.time()) & 0xFFFFFFFF
        proto.send(MSG_QS_HELLO, struct.pack("<I", ts))

        ver = ""
        t_end = time.monotonic() + 2.0
        while time.monotonic() < t_end:
            msg = proto.fetch_message(wait_s=0.05)
            if msg and msg[0] == MSG_QS_HELLO_RESP and len(msg[1]) >= 4:
                ver = msg[1][:16].split(b"\x00")[0].decode("ascii", errors="ignore").strip()
                break
        if not ver:
            raise TimeoutError("No CPS response (ensure radio is powered ON in normal mode, not bootloader)")

        start_addr = 0x0000 if full_eeprom else QS_CALIB_OFFSET
        end_addr = QS_EEPROM_STD_SIZE
        total = end_addr - start_addr
        out = bytearray()
        addr = start_addr
        while addr < end_addr:
            cnt = min(128, end_addr - addr)
            req = struct.pack("<HHI", addr, cnt, ts)
            chunk: bytes | None = None
            for _attempt in range(3):
                proto.send(MSG_QS_READ_EEPROM, req)
                w_end = time.monotonic() + 1.2
                while time.monotonic() < w_end:
                    resp = proto.fetch_message(wait_s=0.04)
                    if resp and resp[0] == MSG_QS_READ_EEPROM_RESP and len(resp[1]) >= 4 + cnt:
                        r_addr, r_cnt = struct.unpack_from("<HH", resp[1], 0)
                        if r_addr == addr and r_cnt == cnt:
                            chunk = bytes(resp[1][4 : 4 + cnt])
                            break
                if chunk is not None:
                    break
            if chunk is None:
                raise RuntimeError(f"EEPROM read failed at 0x{addr:04X}")
            out.extend(chunk)
            addr += cnt
            if progress_cb:
                frac = 0.08 + 0.88 * ((addr - start_addr) / float(total))
                progress_cb(frac, f"Reading EEPROM 0x{addr:04X} / 0x{end_addr:04X}…")

        calib_orig = bytes(out[QS_CALIB_OFFSET : QS_CALIB_OFFSET + CALIB_SIZE]) if full_eeprom else bytes(out[:CALIB_SIZE])
        insp = inspect_calib(calib_orig)
        if progress_cb:
            progress_cb(1.0, "Calibration backup verified")
        return BackupResult(
            source_label=identify_third_party_firmware(ver),
            model_id="k1",
            calib_original=calib_orig,
            calib_farad=calib_orig,
            inspection=insp,
            full_dump=bytes(out) if full_eeprom else None,
            full_ext=".eeprom.bin",
        )
    finally:
        try:
            ser.close()
        except Exception:
            pass


def backup_k10pro_stock_calib(
    port: str,
    *,
    full_flash: bool = False,
    include_ssb_patch: bool = True,
    progress_cb: Callable[[float, str], None] | None = None,
) -> BackupResult:
    """Read original 512 B calibration (0x020000), optional Si4732 SSB patch, or full 2 MiB NOR flash via K8 CPS."""
    if full_flash:
        res = k8_cps_backup_flash(port, start_addr=0x000000, length=0x1FF000, progress_cb=progress_cb)
        full_data = res["data"]
        calib_orig = full_data[K10PRO_CALIB_OFFSET : K10PRO_CALIB_OFFSET + CALIB_SIZE]
        ssb = full_data[K10PRO_SSB_PATCH_OFFSET : K10PRO_SSB_PATCH_OFFSET + K10PRO_SSB_PATCH_SIZE] if include_ssb_patch else None
        ver = str(res.get("version") or "8.0x")
    else:
        res_c = k8_cps_backup_flash(
            port,
            start_addr=K10PRO_CALIB_OFFSET,
            length=CALIB_SIZE,
            progress_cb=lambda f, m: progress_cb(f * (0.45 if include_ssb_patch else 0.95), m) if progress_cb else None,
        )
        calib_orig = res_c["data"][:CALIB_SIZE]
        ver = str(res_c.get("version") or "8.0x")
        ssb = None
        if include_ssb_patch:
            res_s = k8_cps_backup_flash(
                port,
                start_addr=K10PRO_SSB_PATCH_OFFSET,
                length=K10PRO_SSB_PATCH_SIZE,
                progress_cb=lambda f, m: progress_cb(0.45 + 0.50 * f, "Backing up Si4732 SSB patch…") if progress_cb else None,
            )
            ssb = res_s["data"]
        full_data = None

    insp = inspect_calib(calib_orig)
    calib_farad = convert_k10pro_to_farad_calib(calib_orig) if is_k10pro_calib_layout(calib_orig) else calib_orig
    if progress_cb:
        progress_cb(1.0, "K10 Pro calibration backup verified")
    return BackupResult(
        source_label=identify_third_party_firmware(ver),
        model_id="k10-pro",
        calib_original=calib_orig,
        calib_farad=calib_farad,
        inspection=insp,
        full_dump=full_data,
        full_ext=".nor.bin",
        ssb_patch=ssb,
    )


def backup_farad_calib_and_snapshot(
    link: Any,
    *,
    full_snapshot: bool = False,
    progress_cb: Callable[[float, str], None] | None = None,
) -> BackupResult:
    """Read `/sys/calib.dat` and optional full Ascon-Hash256 `.xfw` snapshot from a running Farad OS radio."""
    if not link.is_rigwire or link.fs_backend is None:
        raise RuntimeError("Connect a Farad OS radio first")
    if progress_cb:
        progress_cb(0.15, "Reading /sys/calib.dat…")
    calib_raw = bytes(link.read_file("/sys/calib.dat"))
    if len(calib_raw) < CALIB_SIZE:
        raise ValueError(f"Unexpected /sys/calib.dat size ({len(calib_raw)} B)")
    calib_raw = calib_raw[:CALIB_SIZE]
    insp = inspect_calib(calib_raw)

    snap: bytes | None = None
    if full_snapshot:
        if progress_cb:
            progress_cb(0.30, "Creating full .xfw radio snapshot…")
        snap = build_xfw_backup_from_backend(
            link.fs_backend,
            volume_name=link.volume_name or "Farad Radio",
            calib_only=False,
            progress_cb=lambda f, m: progress_cb(0.30 + 0.68 * f, m) if progress_cb else None,
        )
    if progress_cb:
        progress_cb(1.0, "Farad backup verified")
    return BackupResult(
        source_label=link.firmware_name or "Farad OS",
        model_id=link.detected_model or "k1",
        calib_original=calib_raw,
        calib_farad=calib_raw,
        inspection=insp,
        full_dump=snap,
        full_ext=".xfw",
    )


def save_backup_bundle(result: BackupResult, base_dir: Path | None = None) -> BackupResult:
    """Persist a `BackupResult` into a clean, timestamped directory with untouched original formats."""
    root = base_dir or DEFAULT_BACKUP_DIR
    stamp = time.strftime("%Y%m%d-%H%M%S")
    folder = root / f"{result.model_id}-{stamp}"
    folder.mkdir(parents=True, exist_ok=True)
    written: list[str] = []

    orig_p = folder / "calib_original.bin"
    orig_p.write_bytes(result.calib_original)
    written.append(orig_p.name)

    if result.calib_farad != result.calib_original:
        farad_p = folder / "calib_farad.dat"
        farad_p.write_bytes(result.calib_farad)
        written.append(farad_p.name)

    if result.full_dump is not None:
        full_p = folder / f"radio_backup{result.full_ext}"
        full_p.write_bytes(result.full_dump)
        written.append(full_p.name)

    if result.ssb_patch is not None:
        ssb_p = folder / "si4732_ssb_patch.bin"
        ssb_p.write_bytes(result.ssb_patch)
        written.append(ssb_p.name)

    meta = {
        "created_at": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "source": result.source_label,
        "model_id": result.model_id,
        "pcb_revision": result.inspection.pcb_revision,
        "layout": result.inspection.layout,
        "xtal_trim": result.inspection.xtal_trim,
        "vhf_high_pa_avg": result.inspection.vhf_high_pa_avg,
        "uhf_high_pa_avg": result.inspection.uhf_high_pa_avg,
        "battery_curve": result.inspection.battery_curve,
        "is_clean": result.inspection.is_clean,
        "issues": result.inspection.issues,
        "files": written,
    }
    meta_p = folder / "backup_info.json"
    meta_p.write_text(json.dumps(meta, indent=2), encoding="utf-8")
    written.append(meta_p.name)

    result.saved_dir = folder
    result.files_written = written
    return result
