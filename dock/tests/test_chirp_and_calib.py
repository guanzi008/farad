"""Tests for bidirectional CHIRP CSV <-> /user/channels.ch and Stock Calibration forensics."""

from __future__ import annotations

import json
import struct
import sys
import unittest
from pathlib import Path

_DOCK_SRC = str(Path(__file__).resolve().parents[1] / "src")
if _DOCK_SRC not in sys.path:
    sys.path.insert(0, _DOCK_SRC)

from farad_dock.device.chirp import (
    CHANNEL_RECORD_SIZE,
    FLAG_SCAN_SKIP,
    FLAG_TX_INHIBIT,
    FLAG_WIDE_FILTER,
    MOD_AM,
    MOD_FM,
    MOD_USB,
    TABLE_HEADER_SIZE,
    decode_channels_table,
    export_chirp_csv,
    import_chirp_csv,
)
from farad_dock.device.stock_calib import (
    CALIB_SIZE,
    inspect_calib,
    pack_calib_backup_json,
    sanitize_calib_bytes,
    unpack_calib_backup_json,
)

SAMPLE_CHIRP_CSV = """\
Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment
1,2M CALL,146.520000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,5.0W,Simplex
2,LOCAL RPT,145.700000,-,0.600000,Tone,88.5,88.5,023,NN,023,Tone->Tone,NFM,12.50,,5.0W,Repeater
3,UHF TSQL,444.500000,+,5.000000,TSQL,100.0,100.0,023,NN,023,Tone->Tone,NFM,25.00,S,2.5W,Tone squelch
4,DCS INV,462.562500,,0.000000,DTCS,88.5,88.5,023,NR,023,Tone->Tone,NFM,12.50,,1.0W,FRS
5,AIR TWR,118.700000,off,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,AM,8.33,,1.0W,Airband RX only
6,HF USB,28.400000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,USB,5.00,,5.0W,10m SSB
7,OUT OF BAND,3.500000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,LSB,5.00,,5.0W,Skipped
"""


class TestChirpAndStockCalib(unittest.TestCase):
    def test_chirp_csv_import_and_exact_roundtrip(self):
        res = import_chirp_csv(SAMPLE_CHIRP_CSV)
        assert len(res.channels) == 6
        assert res.skipped == 1
        assert len(res.warnings) == 1
        assert len(res.table_bytes) == TABLE_HEADER_SIZE + 6 * CHANNEL_RECORD_SIZE

        decoded = decode_channels_table(res.table_bytes)
        assert len(decoded) == 6

        # 1: Simplex FM wide
        assert decoded[0].name == "2M CALL"
        assert decoded[0].rx_hz == 146_520_000
        assert decoded[0].tx_hz == 146_520_000
        assert decoded[0].modulation == MOD_FM
        assert decoded[0].flags & FLAG_WIDE_FILTER

        # 2: Negative repeater offset with TX CTCSS 88.5 Hz
        assert decoded[1].rx_hz == 145_700_000
        assert decoded[1].tx_hz == 145_100_000
        assert decoded[1].tx_subaudible == 885
        assert decoded[1].rx_subaudible == 0

        # 3: Positive offset + TSQL + Skip + Med power
        assert decoded[2].rx_hz == 444_500_000
        assert decoded[2].tx_hz == 449_500_000
        assert decoded[2].rx_subaudible == 1000
        assert decoded[2].tx_subaudible == 1000
        assert decoded[2].flags & FLAG_SCAN_SKIP
        assert decoded[2].power_mw == 2500

        # 4: DTCS 023 with NR polarity (TX Normal, RX Inverted)
        assert decoded[3].tx_subaudible == (0x8000 | 0o023)
        assert decoded[3].rx_subaudible == (0x8000 | 0x4000 | 0o023)

        # 5: Airband AM + TX Inhibit
        assert decoded[4].modulation == MOD_AM
        assert decoded[4].flags & FLAG_TX_INHIBIT

        # 6: USB
        assert decoded[5].modulation == MOD_USB

        # Export -> re-import must be byte-for-byte identical!
        exported = export_chirp_csv(res.table_bytes)
        reimported = import_chirp_csv(exported)
        assert reimported.table_bytes == res.table_bytes

    def test_stock_calib_inspector_sanitizer_and_backup_bundle(self):
        # Simulate a corrupted 2026 PCB calibration dump (battery ADC clobber on 0x000..0x00B + erased XTAL)
        raw = bytearray([0xFF] * CALIB_SIZE)
        raw[0:12] = bytes([0xFA, 0x08, 0xFC, 0x08, 0x4C, 0x08, 0xA0, 0x08, 0xFA, 0x08, 0x28, 0x0A])
        # Valid 2026 high-gain UHF PA bias (0x8C)
        for b in range(7):
            off = 0x080 + b * 16
            raw[off : off + 9] = bytes([45, 48, 50, 90, 95, 100, 0x8C, 0x8C, 0x8C])
        struct.pack_into("<6H", raw, 0x140, 1438, 2037, 2124, 2210, 2298, 2600)

        info = inspect_calib(bytes(raw))
        assert "2026" in info.pcb_revision
        assert not info.is_clean
        assert any("UHF" in s for s in info.issues)
        assert any("XTAL" in s for s in info.issues)

        clean, repairs = sanitize_calib_bytes(bytes(raw))
        assert len(repairs) >= 2
        rechecked = inspect_calib(clean)
        assert rechecked.is_clean

        # Backup JSON roundtrip + CRC verification
        bundle = pack_calib_backup_json(clean, model="UV-K1")
        restored = unpack_calib_backup_json(bundle)
        assert restored == clean

        # Tampered JSON CRC must be rejected
        tampered = json.loads(bundle)
        tampered["crc32"] = "deadbeef"
        with self.assertRaisesRegex(ValueError, "CRC-32"):
            unpack_calib_backup_json(json.dumps(tampered))

    def test_stock_calib_inspector_handles_real_k1_teardown_dumps_if_present(self):
        repo_root = Path(__file__).resolve().parents[2]
        dumps_dir = repo_root / "inspo" / "k1-teardown" / "openocd"
        if not dumps_dir.exists():
            self.skipTest("inspo/k1-teardown/openocd not present")
        dumps = sorted(dumps_dir.glob("calibration_*.dat"))
        assert len(dumps) >= 1
        for p in dumps:
            raw = p.read_bytes()
            if len(raw) != CALIB_SIZE:
                continue
            _ = inspect_calib(raw)
            clean, _ = sanitize_calib_bytes(raw)
            assert inspect_calib(clean).is_clean

    def test_k10pro_stock_calib_inspector_and_farad_conversion(self):
        from farad_dock.device.stock_calib import convert_k10pro_to_farad_calib, is_k10pro_calib_layout

        raw = bytearray([0xFF] * CALIB_SIZE)
        struct.pack_into("<6H", raw, 0x118, 1500, 2129, 2293, 2458, 2628, 2800)
        for band in (2, 5):
            o = band * 24
            raw[o : o + 12] = bytes([100, 8, 90, 8, 60, 253, 70, 253, 20, 0, 10, 0])
            struct.pack_into("<4H", raw, o + 16, 140, 170, 210, 250)
        for band in range(7):
            o = 0x0A8 + band * 16
            raw[o : o + 9] = bytes([30, 32, 34, 60, 62, 64, 110, 114, 118])
            raw[o + 9] = 58
        raw[0x158:0x15D] = bytes([4, 8, 12, 16, 20])
        struct.pack_into("<hH", raw, 0x160, -42, 32772)

        assert is_k10pro_calib_layout(bytes(raw))
        info = inspect_calib(bytes(raw))
        assert info.layout == "uv-k10pro"
        assert info.is_clean
        assert info.xtal_trim == -42
        assert info.si4732_refclk_hz == 32772
        assert info.battery_curve == [1500, 2129, 2293, 2458, 2628, 2800]

        kern_blk = convert_k10pro_to_farad_calib(bytes(raw))
        assert len(kern_blk) == CALIB_SIZE
        assert struct.unpack_from("<6H", kern_blk, 0x140) == (1500, 2129, 2293, 2458, 2628, 2800)
        assert struct.unpack_from("<h", kern_blk, 0x188)[0] == -42
        assert struct.unpack_from("<H", kern_blk, 0x190)[0] == 32772
        assert kern_blk[0x060 + 3] == 116  # VHF open_rssi lvl 3 = 100 + 2*8


if __name__ == "__main__":
    unittest.main()
