"""Unit tests for Farad Dock Unicode RigWire typing, i18n, Code Editor, Radio Control & Settings partners."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

import rigwire

from farad_dock.core import i18n
from farad_dock.ui.views.languages import (
    compile_toml_to_lng,
    discover_local_fonts,
    discover_local_lang_catalogs,
    required_fonts_for_hint,
)
from farad_dock.ui.views.radio import fmt_freq_mhz, parse_freq_mhz_to_hz
from farad_dock.ui.views.radio_settings import CONFIG_DOMAINS, read_field_from_bytes, write_field_to_bytes
from farad_dock.ui.views.scripts import SCRIPT_TEMPLATES
from farad_dock.ui.widgets.code_editor import detect_source_language, is_text_editable, lint_lua_source


class _DummyWireClient(rigwire.RigWireClient):
    """Lightweight subclass capturing handle_set frames without opening a serial port."""

    def __init__(self) -> None:
        self.frames: list[tuple[int, int, int, bytes]] = []

    def handle_set(self, domain: int, instance: int, facet: int, value: bytes) -> bytes:
        self.frames.append((domain, instance, facet, value))
        return b""


class TestDockPartners(unittest.TestCase):
    def test_rigwire_inject_text_utf8_char_boundary_chunking(self) -> None:
        cli = _DummyWireClient()
        # Mix ASCII, 2-byte (é, ñ, Ω, Ж), 3-byte (日本語, 中文, →, ★), and control chars
        sample = "CQ DE EA1ABC · Café 日本語 中文 Привет Ω±°★\x08\r"
        cli.inject_text(sample)
        self.assertGreaterEqual(len(cli.frames), 2)
        reconstructed = []
        for dom, inst, facet, payload in cli.frames:
            self.assertEqual(dom, rigwire.DOMAIN_INPUT)
            self.assertEqual(inst, rigwire.INPUT_INSTANCE_KEYPAD)
            self.assertEqual(facet, rigwire.FACET_INPUT_TEXT)
            self.assertLessEqual(len(payload), 32)
            # Every single chunk MUST be valid standalone UTF-8 (never split mid-codepoint)
            reconstructed.append(payload.decode("utf-8"))
        self.assertEqual("".join(reconstructed), sample)

    def test_dock_i18n_languages_and_fallback(self) -> None:
        prev = i18n.current_language()
        try:
            self.assertEqual(i18n.set_language("es"), "es")
            self.assertEqual(i18n.tr("Home"), "Inicio")
            self.assertEqual(i18n.tr("Settings"), "Ajustes")
            self.assertEqual(i18n.tr("Untranslated Key"), "Untranslated Key")

            self.assertEqual(i18n.set_language("ja"), "ja")
            self.assertEqual(i18n.tr("Radio"), "無線機")
            self.assertEqual(i18n.tr("Scripts"), "スクリプト")

            self.assertEqual(i18n.set_language("zhCN"), "zh")
            self.assertEqual(i18n.tr("Home"), "主页")

            self.assertEqual(i18n.set_language("en"), "en")
            self.assertEqual(i18n.tr("Home"), "Home")
        finally:
            i18n.set_language(prev)

    def test_local_lang_catalogs_compile_and_fonts_discovery(self) -> None:
        langs = discover_local_lang_catalogs()
        by_code = {item["code"]: item for item in langs}
        self.assertTrue({"es", "fr", "de", "ja", "zhCN"}.issubset(by_code.keys()))
        self.assertEqual(required_fonts_for_hint(by_code["ja"]["font_hint"]), ("tiny5.fnt", "cjk_ja.fnt"))
        self.assertEqual(required_fonts_for_hint(by_code["zhCN"]["font_hint"]), ("tiny5.fnt", "cjk_zh.fnt"))
        with tempfile.TemporaryDirectory() as td:
            for code in ("es", "ja", "zhCN"):
                out = Path(td) / f"{code}.lng"
                out_flat = Path(td) / f"{code}.flat.lng"
                compile_toml_to_lng(by_code[code]["path"], out, no_bpe=False)
                compile_toml_to_lng(by_code[code]["path"], out_flat, no_bpe=True)
                raw = out.read_bytes()
                flat = out_flat.read_bytes()
                self.assertGreater(len(raw), 16)
                self.assertEqual(raw[:4], b"LNG1")
                self.assertEqual(flat[:4], b"LNG1")
                self.assertEqual(flat[13] & 4, 0)  # flat uncompressed LNG1 for /sys/lang.active
        fonts = discover_local_fonts()
        fnames = {f["name"] for f in fonts}
        self.assertIn("tiny5.fnt", fnames)

    def test_code_editor_language_detection_and_lua_linter(self) -> None:
        self.assertEqual(detect_source_language("smeter.lua"), "lua")
        self.assertEqual(detect_source_language("es.toml"), "toml")
        self.assertEqual(detect_source_language("main.rs"), "rust")
        self.assertEqual(detect_source_language("krx.h"), "chdr")
        self.assertIsNone(detect_source_language("channels.ch"))
        self.assertTrue(is_text_editable("/user/scripts/test.lua"))
        self.assertFalse(is_text_editable("/user/channels.ch"))

        for _fname, _title, code in SCRIPT_TEMPLATES:
            self.assertEqual(lint_lua_source(code), [])
        self.assertTrue(any("missing matching 'end'" in e for e in lint_lua_source("if x == 1 then\n  print(1)\n")))
        self.assertTrue(any("unclosed string" in e for e in lint_lua_source('print("hello)\n')))
        self.assertTrue(any("unclosed '('" in e for e in lint_lua_source("rf.tune(145500000\n")))

    def test_radio_freq_parser_and_config_codec(self) -> None:
        self.assertEqual(parse_freq_mhz_to_hz("146.520"), 146_520_000)
        self.assertEqual(parse_freq_mhz_to_hz("446,00625"), 446_006_250)
        self.assertIsNone(parse_freq_mhz_to_hz("5.0"))
        self.assertEqual(fmt_freq_mhz(145_800_000), "145.80000 MHz")

        # Round-trip all field types in SystemConfig (domain 3) and BatteryConfig (domain 4)
        sys_dom = CONFIG_DOMAINS[3]
        buf = bytearray(80)
        for f in sys_dom.fields:
            if f.key == "owner":
                write_field_to_bytes(buf, f, "EA1TEST")
                self.assertEqual(read_field_from_bytes(buf, f), "EA1TEST")
            elif f.key == "radio_id":
                write_field_to_bytes(buf, f, 2140123)
                self.assertEqual(read_field_from_bytes(buf, f), 2140123)
            elif f.key == "tx_lock":
                write_field_to_bytes(buf, f, 1)
                self.assertEqual(read_field_from_bytes(buf, f), 1)

        bat_dom = CONFIG_DOMAINS[4]
        bbuf = bytearray(20)
        for f in bat_dom.fields:
            if f.key == "calib_tweak_mv":
                write_field_to_bytes(bbuf, f, -120)
                self.assertEqual(read_field_from_bytes(bbuf, f), -120)
            elif f.key == "low_bat_warn_mv":
                write_field_to_bytes(bbuf, f, 6850)
                self.assertEqual(read_field_from_bytes(bbuf, f), 6850)

    def test_rigwire_notify_progress_packet_layout(self) -> None:
        cli = _DummyWireClient()
        cli.post_notify("Update App", "scripts.pkg 64% 11.4K/s", tag_id=0x504B, progress=64, sticky=True)
        cli.dismiss_notify(0x504B)
        self.assertEqual(len(cli.frames), 2)
        dom, inst, facet, pkt = cli.frames[0]
        self.assertEqual((dom, inst, facet), (rigwire.DOMAIN_SYSTEM, 0, rigwire.FACET_SYS_NOTIFY))
        self.assertEqual(len(pkt), 64)
        self.assertTrue(pkt[2] & rigwire.NOTIFY_FLAG_PROGRESS)
        self.assertTrue(pkt[2] & rigwire.NOTIFY_FLAG_STICKY)
        self.assertEqual(pkt[56], 64)  # action_arg[0] = progress %
        self.assertEqual(pkt[6:18].rstrip(b"\x00"), b"Update App")
        self.assertEqual(pkt[18:44].rstrip(b"\x00"), b"scripts.pkg 64% 11.4K/s")
        self.assertEqual(cli.frames[1][3], b"\x4b\x50")


if __name__ == "__main__":
    unittest.main()
