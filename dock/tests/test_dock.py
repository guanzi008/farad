"""Comprehensive headless automated test suite for Farad Dock."""

from __future__ import annotations

import http.client
import sys
import tempfile
import time
import unittest
from pathlib import Path

# Ensure dock/src and tools/ are importable even when run directly via unittest
_DOCK_ROOT = Path(__file__).resolve().parent.parent
_REPO_ROOT = _DOCK_ROOT.parent
for _p in (str(_DOCK_ROOT / "src"), str(_REPO_ROOT / "tools")):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import kernfs_mount
import xfw
import rigwire

from farad_dock.core.config import ConfigManager
from farad_dock.core.events import EventBus
from farad_dock.core.options import DockOptions
from farad_dock.core.registry import ActionSpec, CommandRegistry, PageRegistry, PageSpec
from farad_dock.core.security import SecurityController, SecurityError, sanitize_kernfs_path
from farad_dock.device.firmware import build_xfw_backup_from_backend, restore_xfw_backup_to_backend
from farad_dock.device.keys import APP_SHORTCUTS, DOCK_ACTIONS, KEY_BINDINGS, binding_index, resolve_binding
from farad_dock.device.link import DockLink, REBOOT_BOOTLOADER, REBOOT_FIRMWARE
from farad_dock.device.t9 import T9Planner, T9_MAX_LEN, simulate_text_input, text_to_keypad_sequence
from farad_dock.device.usb import classify_usb_mode, detect_hardware_model
from farad_dock.plugins.builtin.table_inspector import parse_binary_table
from farad_dock.render.capture import RecordedFrame, RecordingSession, encode_png_rgba, render_handset_to_rgba, render_lcd_to_rgba
from farad_dock.render.handset.catalog import K1_MATRIX, K5_BOTTOM_MATRIX, MODELS, compute_handset_geometry
from farad_dock.render.handset.renderer import HandsetRenderer
from farad_dock.render.lcd import FastLcdState, LCD_PALETTES, LcdSettings
from farad_dock.system.icons import ICON_COLOR_PATH, ICON_SYMBOLIC_PATH, make_tray_argb_pixmap
from farad_dock.system.ipc import IpcClient
from farad_dock.system.tray import SystemTrayService
from farad_dock.ui.runtime import DockRuntime


def _make_test_fb(seed: int = 0xA5) -> bytes:
    return bytes(((i * 37 + seed) & 0xFF) for i in range(1024))


def _make_test_channels_table() -> bytes:
    import struct
    hdr = struct.pack("<4sHHII", b"CHAN", 1, 64, 3, 0)
    recs = []
    for rx, name in ((145_500_000, b"CALL-2M"), (433_500_000, b"CALL-70"), (446_006_250, b"PMR-1")):
        rec = bytearray(64)
        struct.pack_into("<II", rec, 0, rx, rx)
        rec[20 : 20 + len(name)] = name
        recs.append(bytes(rec))
    return hdr + b"".join(recs)


def _attach_mem_link(link: DockLink, *, port: str = "/dev/ttyACM0", volume: str = "Quansheng UV-K1") -> None:
    mem = kernfs_mount.MemoryFsBackend()
    mem.files["/sys/calib.dat"] = b"\xAA" * 512
    mem.files["/sys/calib.sig"] = b"\xBB" * 32
    mem.files["/apps/dfu.mod"] = (_REPO_ROOT / "packages/sys/dfu/dfu.mod").read_bytes()
    mem.files["/user/channels.ch"] = _make_test_channels_table()
    mem.files["/user/vfo_a.vfo"] = b"VFO " + b"\x00" * 156
    mem.files["/pref/display.cfg"] = b"DISP" + b"\x00" * 28
    link.fs_backend = mem
    link.connected = True
    link.link_mode = "rigwire"
    link.port = port
    link.volume_name = volume
    link.last_fb = _make_test_fb(0x55)
    link.radio_state = {
        "rx_freq_hz": 433_500_000,
        "mod_name": "FM",
        "squelch": 3,
        "step_hz": 25000,
        "rssi_dbm": -96,
        "active_vfo": 0,
    }


class TestCoreAndSecurity(unittest.TestCase):
    def test_event_bus_exact_and_wildcard(self) -> None:
        bus = EventBus()
        seen: list[str] = []
        sid1 = bus.subscribe("link.connected", lambda e: seen.append(f"exact:{e.topic}"))
        sid2 = bus.subscribe("link.*", lambda e: seen.append(f"wild:{e.topic}"))
        bus.emit("link.connected", {"ok": True})
        self.assertEqual(seen, ["exact:link.connected", "wild:link.connected"])
        bus.unsubscribe(sid1)
        bus.unsubscribe(sid2)
        bus.emit("link.connected", {})
        self.assertEqual(len(seen), 2)

    def test_config_schema_validation_and_persistence(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "config.toml"
            cfg = ConfigManager(path=p, persist=True)
            cfg.set("lcd.backlight", 99)  # Clamped to 10
            self.assertEqual(cfg.get("lcd.backlight"), 10)
            cfg.set("ui.color_scheme", "bogus")  # Falls back to default
            self.assertEqual(cfg.get("ui.color_scheme"), "dark")
            cfg.set("security.hardened", True)
            cfg.set_plugin_config("sample-plugin", {"enabled_extra": True})

            cfg2 = ConfigManager(path=p, persist=True)
            self.assertEqual(cfg2.get("lcd.backlight"), 10)
            self.assertTrue(cfg2.get("security.hardened"))
            self.assertEqual(cfg2.get_plugin_config("sample-plugin"), {"enabled_extra": True})

    def test_security_hardening_and_path_sanitization(self) -> None:
        self.assertEqual(sanitize_kernfs_path("/user//channels.ch"), "/user/channels.ch")
        for bad in ("", "/user/../sys/calib.dat", "/user/a\x00b", "/user/\nfoo"):
            with self.assertRaises(SecurityError):
                sanitize_kernfs_path(bad)

        sec = SecurityController(EventBus())
        with self.assertRaises(SecurityError):
            sec.check_tx()
        sec.set_tx_armed(True)
        sec.check_tx()

        sec.set_hardened(True)
        self.assertTrue(sec.hardened)
        self.assertFalse(sec.allow_usb_tx)
        self.assertFalse(sec.ipc_allow_control)
        with self.assertRaises(SecurityError):
            sec.check_bootloader_entry()
        with self.assertRaises(SecurityError):
            sec.check_ipc_command("freq", mutates=True)
        sec.check_ipc_command("status", mutates=False)
        self.assertGreaterEqual(len(sec.audit_entries()), 4)

    def test_registries(self) -> None:
        cr = CommandRegistry()
        ran: list[str] = []
        cr.register(ActionSpec("a1", "Tune 2m Calling", lambda: ran.append("ok"), category="Radio"))
        self.assertEqual([a.id for a in cr.search("2m")], ["a1"])
        cr.invoke("a1")
        self.assertEqual(ran, ["ok"])

        pr = PageRegistry()
        pr.register(PageSpec("z", "Z", "icon", "Tools", lambda: None, order=20))
        pr.register(PageSpec("a", "A", "icon", "Workspace", lambda: None, order=10))
        self.assertEqual([p.id for p in pr.ordered()], ["a", "z"])


class TestDeviceAndKeys(unittest.TestCase):
    def test_key_matrices_and_bindings(self) -> None:
        k1_keys = [k[0] for row in K1_MATRIX for k in row]
        k5_keys = ["menu", "up", "down", "exit"] + [k[0] for row in K5_BOTTOM_MATRIX for k in row]
        self.assertEqual(len(k1_keys), 16)
        self.assertEqual(len(k5_keys), 16)
        for kn in set(k1_keys + k5_keys):
            self.assertIn(kn, rigwire.KEY_CODES)

        idx = binding_index()
        for action, _desc, names in KEY_BINDINGS:
            self.assertTrue(names)
            self.assertTrue(action in DOCK_ACTIONS or action in rigwire.KEY_CODES)
        self.assertEqual(resolve_binding(idx, "Return", "Return", False), ("menu", False))
        self.assertEqual(resolve_binding(idx, "Return", "Return", True), ("menu", True))
        self.assertEqual(resolve_binding(idx, "BackSpace", "BackSpace", False), ("exit", False))
        self.assertEqual(resolve_binding(idx, "Escape", "Escape", False), ("exit", False))
        self.assertEqual(resolve_binding(idx, "asterisk", "8", True), ("star", False))
        self.assertEqual(resolve_binding(idx, "exclam", "1", True), ("1", True))
        self.assertEqual(resolve_binding(idx, "KP_7", "KP_7", False), ("7", False))
        # Letters must NOT be hijacked so direct typing works seamlessly
        self.assertEqual(resolve_binding(idx, "m", "m", False), (None, False))
        self.assertEqual(len({a[0] for a in APP_SHORTCUTS}), len(APP_SHORTCUTS))

    def test_usb_detection(self) -> None:
        self.assertEqual(detect_hardware_model("Quansheng UV-K1 1D9E"), "k1")
        self.assertEqual(detect_hardware_model("Quansheng UV-K5 v3 ABCD"), "k5v3")
        self.assertEqual(detect_hardware_model("Quansheng UV-K6 ABCD"), "k5v3")
        self.assertEqual(classify_usb_mode("36b7", "0001", "QUANSHENG K1 CPS"), ("stock_bl", True))
        self.assertEqual(classify_usb_mode("36b7", "ffff", "Quansheng UV-K1 1D9E"), ("rigwire", True))

    def test_t9_round_trips(self) -> None:
        for txt in ("HELLO", "HI", "Farad 1.0", "aaa", "CQ DX de IZ1ABC", "x@y.it", "73!"):
            self.assertEqual(simulate_text_input(text_to_keypad_sequence(txt)), txt)
        pl = T9Planner()
        seq = pl.plan_text("ABD") + pl.plan_backspace() + pl.plan_char("C")
        self.assertEqual(simulate_text_input(seq), "ABC")
        self.assertEqual(T9Planner().plan_backspace(), [])
        self.assertFalse(T9Planner().supports("€"))
        pl2 = T9Planner()
        self.assertGreater(len(pl2.plan_text("A" * 40)), 0)
        self.assertEqual(pl2.length, T9_MAX_LEN)

    def test_link_backups_webdav_and_security(self) -> None:
        bus = EventBus()
        sec = SecurityController(bus)
        link = DockLink(bus, sec)
        _attach_mem_link(link, volume="Quansheng UV-K1 TEST")
        self.assertTrue(link.connected and link.fs_backend is not None)

        # Binary storage table decode test
        parsed_ch = parse_binary_table(_make_test_channels_table(), b"CHAN", 64)
        self.assertEqual(parsed_ch["fourcc"], "CHAN")
        self.assertEqual(len(parsed_ch["records"]), 3)

        # .xfw backup + /sys shielded restore
        with tempfile.TemporaryDirectory() as td:
            bk_cal = Path(td) / "calib.xfw"
            bk_full = Path(td) / "full.xfw"
            bk_cal.write_bytes(build_xfw_backup_from_backend(link.fs_backend, volume_name=link.volume_name, calib_only=True))
            bk_full.write_bytes(build_xfw_backup_from_backend(link.fs_backend, volume_name=link.volume_name, calib_only=False))
            self.assertEqual(xfw.parse_xfw(bk_cal.read_bytes(), verify_root=True).kind, xfw.KIND_BACKUP)
            rest, skip = restore_xfw_backup_to_backend(bk_full, link.fs_backend, link.policy)
            self.assertGreaterEqual(rest, 3)
            self.assertGreaterEqual(skip, 2)

        # WebDAV mount test
        link.start_dav(http_port=0, read_only=True)
        conn = http.client.HTTPConnection("127.0.0.1", link.dav_port, timeout=5)
        try:
            conn.request("PROPFIND", "/", headers={"Depth": "1"})
            resp = conn.getresponse()
            self.assertEqual(resp.status, 207)
            self.assertIn(b"TEST</D:displayname>", resp.read())
        finally:
            conn.close()
        link.stop_dav()

        # Hardened mode blocks bootloader reboot
        sec.set_hardened(True)
        with self.assertRaises(PermissionError):
            link.reboot(REBOOT_BOOTLOADER)
        sec.set_hardened(False)
        link.disconnect()


class TestRenderingAndCapture(unittest.TestCase):
    def test_all_distinct_handsets_and_lcd_benchmark(self) -> None:
        self.assertEqual(
            set(MODELS.keys()),
            {
                "k1", "k1-polymer", "k1-orange", "k1-clear",
                "k5v3", "k5-orange", "k5-black", "k5-99", "k5-99-red", "uv5r-plus",
                "k10-pro", "k10-pro-green", "k10-pro-orange", "k10-pro-clear",
                "k1-naked", "pcb-r51", "pcb-k1",
            },
        )
        fb1 = _make_test_fb(0x33)
        fb2 = _make_test_fb(0x77)
        st = LcdSettings(palette="UV-K1")
        fs = FastLcdState()
        self.assertTrue(fs.step(fb1, st))

        import cairo

        rend = HandsetRenderer()
        for key, spec in MODELS.items():
            self.assertIn(spec.palette, LCD_PALETTES)
            self.assertEqual(compute_handset_geometry(key), spec.size)
            w, h, rgba = render_handset_to_rgba(key, fb2, LcdSettings(palette=spec.palette), pressed_keys=frozenset({"up", "ptt"}), led_state="rx", renderer=rend)
            self.assertGreater(w, 200)
            self.assertGreater(h, 400)
            self.assertEqual(len(rgba), w * h * 4)
            if spec.chassis == "k10-pro":
                self.assertTrue({"ab", "vm", "band", "side3"}.issubset(rend.hitboxes.keys()))

        w, h, rgba = render_lcd_to_rgba(fb1, st)
        png = encode_png_rgba(w, h, rgba)
        self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n") and png.endswith(b"IEND\xaeB`\x82"))

        # STN optical physics: backlight=0 reflective legibility, high-contrast V0 bleed, and RGB PWM override
        from farad_dock.render.lcd import _lcd_colors_norm
        bg0, fg0, _g0, _d0 = _lcd_colors_norm(LcdSettings(palette="K10 Warm", backlight=0, contrast=11))
        self.assertGreater(bg0[1], 0.40)  # Transflective ambient reflector stays legible when LED is off
        self.assertGreater(bg0[1] - fg0[1], 0.25)
        bg_rgb, _fg_rgb, _g_rgb, _d_rgb = _lcd_colors_norm(LcdSettings(palette="K10 Warm", backlight=10, contrast=11, backlight_rgb=(40, 230, 80)))
        self.assertGreater(bg_rgb[1], bg_rgb[0] + 0.4)  # Green RGB PWM dominates over red channel

        # Icon assets + tray ARGB pixmap
        self.assertTrue(ICON_COLOR_PATH.is_file())
        self.assertTrue(ICON_SYMBOLIC_PATH.is_file())
        tw, th, argb = make_tray_argb_pixmap(32, state="online")
        self.assertEqual((tw, th, len(argb)), (32, 32, 32 * 32 * 4))

        # GIF export + splice
        rec = RecordingSession()
        rec.frames = [
            RecordedFrame(0, fb1, frozenset(), "rx", False),
            RecordedFrame(150, fb2, frozenset({"up"}), "rx", False),
            RecordedFrame(450, fb2, frozenset(), "rx", False),
        ]
        rec.trim_in, rec.trim_out = 0, 2
        rec.add_cut(1, 1)
        self.assertEqual(rec.active_indices(), [0, 2])
        try:
            from PIL import Image as _pil  # noqa: F401

            with tempfile.TemporaryDirectory() as td:
                dest = Path(td) / "clip.gif"
                sz = rec.export_gif(dest, model="k1", lcd_st=st, mode="lcd")
                self.assertGreater(sz, 100)
                self.assertEqual(dest.read_bytes()[:6], b"GIF89a")
        except ImportError:
            pass

    def test_nearest_button_hit_test_and_alsa_silence(self) -> None:
        from farad_dock.audio.synth import silence_alsa_errors
        from farad_dock.ui.widgets.handset_stage import hit_test_handset

        silence_alsa_errors()
        boxes = {
            "small_a": (100.0, 100.0, 24.0, 24.0),  # min_dim=24 -> forgiving 13px reach
            "small_b": (140.0, 100.0, 24.0, 24.0),
            "big_key": (100.0, 200.0, 64.0, 40.0),  # min_dim=40 -> tighter 7px reach
        }
        # Exact hit always wins
        self.assertEqual(hit_test_handset(boxes, 110.0, 110.0), "small_a")
        # Near miss beside small button snaps to closest button
        self.assertEqual(hit_test_handset(boxes, 129.0, 112.0), "small_a")
        self.assertEqual(hit_test_handset(boxes, 134.0, 112.0), "small_b")
        # Far empty area returns None (never grabs from too far away)
        self.assertIsNone(hit_test_handset(boxes, 50.0, 50.0))
        self.assertIsNone(hit_test_handset(boxes, 130.0, 160.0))
        # Big key uses tighter reach (10px outside returns None, 5px outside hits)
        self.assertEqual(hit_test_handset(boxes, 130.0, 195.0), "big_key")
        self.assertIsNone(hit_test_handset(boxes, 130.0, 190.0))

    def test_zip_and_xfw_backups_and_hex_format_detection(self) -> None:
        from farad_dock.device.firmware import (
            build_xfw_backup_from_backend,
            build_zip_backup_from_backend,
            inspect_backup_file,
            restore_backup_to_backend,
        )
        from farad_dock.ui.widgets.hex_view import decode_inspector_values, detect_binary_format

        self.assertEqual(detect_binary_format(b"CHAN" + b"\x00" * 60, "channels.ch"), "Farad Table (CHAN) · 0 rec × 64 B")
        self.assertEqual(detect_binary_format(b"\x00" * 512, "calib.dat"), "Factory Calibration (512 B)")
        self.assertEqual(detect_binary_format(b"KRX1" + b"\x00" * 16, "app.pkg"), "KRX / ELF Executable")
        dec = decode_inspector_values(b"\x41\x00\x01\x00", 0)
        self.assertEqual(dec["char"], "'A'")
        self.assertEqual(dec["bin"], "01000001")

        # Authentic Farad 16×16 pixel icon pack + KRX SECTION_ASSETS bitmap decoding
        from farad_dock.ui.widgets.app_icon import load_farad_pixel_icons, resolve_pixel_bitmap

        by_id, by_name = load_farad_pixel_icons()
        self.assertGreaterEqual(len(by_id), 10)
        self.assertIn("spectrum", by_name)
        bw, bh, bits = resolve_pixel_bitmap("dfu.mod")
        self.assertEqual((bw, bh, len(bits)), (16, 16, 32))

        # Bounded read_head avoids full-file CRC stat() and full-binary downloads
        import struct as _st
        import kernfs_mount as _kfm
        import rigwire as _rw

        payload = b"\xC0\xDE\x01\xFE" + _st.pack("<BBHHH", 0, 0, 1, 96, 0) + b"\x00" * 16 + b"\x55" * 4096
        mem = _kfm.MemoryFsBackend()
        mem.files["/apps/big.pkg"] = payload
        self.assertEqual(len(mem.read_head("/apps/big.pkg", 256)), 256)

        calls: list[int] = []

        class _StubClient:
            def stat(self, _path: str) -> dict:
                raise AssertionError("read_head must not call stat() full-file CRC scan")

            def send_record(self, _svc: int, op: int, req: bytes) -> bytes:
                calls.append(op)
                if op == _rw.OP_TRANSFER_OPEN:
                    return _st.pack("<HHI", 7, 120, len(payload))
                if op == _rw.OP_TRANSFER_CHUNK:
                    tid, off, req_len = _st.unpack("<HIH", req[:8])
                    chunk = payload[off : off + req_len]
                    return _st.pack("<HIH", tid, off, len(chunk)) + chunk
                if op == _rw.OP_TRANSFER_CLOSE:
                    return _st.pack("<HI", 7, 0)
                raise AssertionError(f"unexpected op {op}")

            def _abort_transfer(self, _tid: int) -> None:
                pass

        rw_be = _kfm.RigWireFsBackend(_StubClient())  # type: ignore[arg-type]
        head = rw_be.read_head("/apps/big.pkg", 512)
        # Smart early-stop stops after first 120 B chunk because KRX hdr_len == 96 <= 120
        self.assertEqual(len(head), 120)
        self.assertEqual(calls.count(_rw.OP_TRANSFER_CHUNK), 1)
        # Second call hits _head_cache (0 chunk reads)
        head2 = rw_be.read_head("/apps/big.pkg", 96)
        self.assertEqual(head2, payload[:96])
        self.assertEqual(calls.count(_rw.OP_TRANSFER_CHUNK), 1)

        # BK4829 DDS pitch quantization matches firmware tone_gen::calc_tone_word
        from farad_dock.audio.synth import bk4829_quantize_hz, synthesize_notes_pcm

        for freq in (440, 650, 880, 1046, 1175, 1318):
            self.assertAlmostEqual(bk4829_quantize_hz(freq), float(freq), delta=0.2)
        self.assertGreater(len(synthesize_notes_pcm([(1046, 20), (880, 40)])), 1000)

        bus = EventBus()
        sec = SecurityController(bus)
        link = DockLink(bus, sec)
        _attach_mem_link(link, volume="UV-K1")
        assert link.fs_backend is not None
        with tempfile.TemporaryDirectory() as td:
            xfw_p = Path(td) / "snap.xfw"
            zip_p = Path(td) / "snap.zip"
            xfw_p.write_bytes(build_xfw_backup_from_backend(link.fs_backend, volume_name="UV-K1"))
            zip_p.write_bytes(build_zip_backup_from_backend(link.fs_backend, volume_name="UV-K1"))
            ki = inspect_backup_file(xfw_p)
            zi = inspect_backup_file(zip_p)
            self.assertEqual(ki["format"], "XFW (Ascon-Hash256)")
            self.assertEqual(zi["format"], "ZIP Archive")
            self.assertGreaterEqual(len(ki["entries"]), 4)
            self.assertGreaterEqual(len(zi["entries"]), 4)
            rest, skip = restore_backup_to_backend(zip_p, link.fs_backend, link.policy)
            self.assertGreater(rest, 0)
            self.assertGreaterEqual(skip, 1)
        link.disconnect()


class TestRuntimePluginsAndIpc(unittest.TestCase):
    def test_plugins_and_ipc_round_trip(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            sock = Path(td) / "dock.sock"
            cfg = Path(td) / "config.toml"
            rt = DockRuntime(
                DockOptions(no_tray=True),
                config_path=cfg,
                persist_config=True,
                socket_path=sock,
                enable_dbus=False,
            )
            rt.start_services()
            try:
                # Builtin + workspace example plugin discovered and active
                pids = {p["id"] for p in rt.plugins.summary()}
                self.assertTrue({"radio-bridges", "table-inspector", "connection-notifier"}.issubset(pids))
                self.assertNotIn("telemetry-monitor", pids)
                self.assertNotIn("band-presets", pids)

                # IPC client round trip
                _attach_mem_link(rt.link)
                cli = IpcClient(socket_path=sock)
                self.assertTrue(cli.call("ping")["ok"])
                self.assertTrue(cli.call("freq", {"mhz": 145.5})["ok"])
                st = cli.call("status")["result"]
                self.assertEqual(st["radio"]["rx_freq_hz"], 145_500_000)

                # Screenshot via IPC
                shot = Path(td) / "shot.png"
                sres = cli.call("screenshot", {"path": str(shot), "scope": "lcd"})
                self.assertTrue(sres["ok"] and shot.is_file() and shot.read_bytes().startswith(b"\x89PNG"))

                # Hardened mode blocks mutating IPC while keeping read-only status open
                rt.set_hardened(True)
                self.assertFalse(cli.call("freq", {"mhz": 433.5})["ok"])
                self.assertTrue(cli.call("status")["ok"])
            finally:
                rt.shutdown()

    def test_tray_get_layout_variant(self) -> None:
        items = [
            {"label": "Show Farad Dock", "handler": lambda: None},
            {"separator": True},
            {"label": "Flashlight", "checked": True, "handler": lambda: None},
            {"label": "Hardened Mode", "checked": False, "handler": lambda: None},
        ]
        svc = SystemTrayService(on_activate=lambda: None, menu_provider=lambda: items)
        v = svc._build_get_layout_variant()
        self.assertEqual(v.get_type_string(), "(u(ia{sv}av))")
        rev, root = v.unpack()
        self.assertEqual(rev, 1)
        root_id, root_props, children = root
        self.assertEqual(root_id, 0)
        self.assertEqual(root_props["children-display"], "submenu")
        self.assertEqual(len(children), 4)
        self.assertEqual(children[0][1]["label"], "Show Farad Dock")
        self.assertEqual(children[1][1]["type"], "separator")
        self.assertEqual(children[2][1]["toggle-state"], 1)
        self.assertEqual(children[3][1]["toggle-state"], 0)

    def test_kiss_tnc_and_rigctld_bridges(self) -> None:
        from farad_dock.bridges import KissTncBridge, RigctldBridge, kiss_decode_stream, kiss_encode

        # KISS framing round-trip with FEND & FESC escaping
        payload = bytes([0x82, 0xC0, 0xDB, 0xDC, 0xDD, 0x41])
        enc = kiss_encode(payload)
        buf = bytearray(enc)
        frames = kiss_decode_stream(buf)
        self.assertEqual(frames, [(0, 0, payload)])

        # Hamlib rigctld protocol round-trip
        bus = EventBus()
        sec = SecurityController(bus)
        link = DockLink(bus, sec)
        _attach_mem_link(link)
        try:
            rig = RigctldBridge(link, port=0)
            self.assertEqual(rig.handle_command("F 144800000"), "RPRT 0\n")
            self.assertEqual(rig.handle_command("f"), "144800000\n")
            self.assertEqual(rig.handle_command("M FM 12500"), "RPRT 0\n")
            self.assertTrue(rig.handle_command("m").startswith("FM\n"))
            self.assertEqual(rig.handle_command("v"), "VFOA\n")

            # KISS TNC TCP server start/stop smoke
            kiss = KissTncBridge(port=0)
            p = kiss.start()
            self.assertGreater(p, 0)
            kiss.stop()

            # TCP Command Bridge round-trip
            import socket
            from farad_dock.bridges import HttpApiBridge, TcpCommandBridge

            tcp = TcpCommandBridge(link, port=0)
            tp = tcp.start()
            try:
                with socket.create_connection(("127.0.0.1", tp), timeout=3) as s:
                    s.sendall(b"info\n")
                    reply = s.recv(512).decode("utf-8")
                    self.assertIn("Quansheng UV-K1", reply)
            finally:
                tcp.stop()

            # HTTP JSON & Live LCD PNG API Bridge round-trip
            with tempfile.TemporaryDirectory() as td:
                rt = DockRuntime(
                    DockOptions(no_tray=True, no_ipc=True, no_plugins=True),
                    config_path=Path(td) / "c.toml",
                    persist_config=False,
                    enable_dbus=False,
                )
                _attach_mem_link(rt.link)
                api = HttpApiBridge(rt, port=0)
                hp = api.start()
                try:
                    c = http.client.HTTPConnection("127.0.0.1", hp, timeout=4)
                    c.request("GET", "/api/status")
                    r1 = c.getresponse()
                    self.assertEqual(r1.status, 200)
                    self.assertIn(b'"connected": true', r1.read())
                    c.request("GET", "/api/screen.png")
                    r2 = c.getresponse()
                    self.assertEqual(r2.status, 200)
                    self.assertTrue(r2.read().startswith(b"\x89PNG"))
                    c.close()
                finally:
                    api.stop()
                    rt.shutdown()
        finally:
            link.disconnect()

    def test_headless_audio_synth_and_manager(self) -> None:
        from farad_dock.audio import AudioManager, synthesize_notes_pcm

        pcm = synthesize_notes_pcm([(880, 40), (0, 20), (1320, 60)], volume=0.4)
        # (40 + 20 + 60) ms @ 44100 Hz * 2 bytes/sample ≈ 10584 bytes
        self.assertGreater(len(pcm), 9000)
        self.assertEqual(synthesize_notes_pcm([(880, 40)], volume=0.0), b"")

        aud = AudioManager()
        self.assertTrue(aud.headphones_enabled)
        self.assertFalse(aud.mic_enabled)
        aud.set_headphones(False)
        aud.set_mic(True)
        self.assertFalse(aud.headphones_enabled)
        self.assertTrue(aud.mic_enabled)
        aud.shutdown()

    def test_flasher_preflight_and_sideload_manifest_parser(self) -> None:
        import struct
        import pack_krx
        from farad_dock.device.firmware import inspect_firmware_file
        from farad_dock.device.packages import (
            decode_caps_mask,
            discover_workspace_packages,
            encode_cap_names,
            inspect_krx_binary,
            inspect_krx_manifest,
            inspect_package_path,
        )

        # 1. Firmware pre-flight ARMv6-M vector validation & SHA-256
        with tempfile.TemporaryDirectory() as td:
            good_fw = Path(td) / "good.bin"
            # Initial SP = 0x20004000, Thumb Reset_Handler = 0x08002001
            good_fw.write_bytes(struct.pack("<II", 0x20004000, 0x08002001) + b"\x00" * 512)
            info = inspect_firmware_file(good_fw)
            self.assertTrue(info["vector_ok"])
            self.assertEqual(info["initial_sp"], 0x20004000)
            self.assertEqual(info["pages"], 3)
            self.assertEqual(len(info["sha256_short"]), 12)

            bad_fw = Path(td) / "bad.bin"
            bad_fw.write_bytes(b"\xFF" * 512)
            info_bad = inspect_firmware_file(bad_fw)
            self.assertFalse(info_bad["vector_ok"])

        # 2. Capability mask round-trip & sensitive classification
        mask = encode_cap_names(["DISPLAY_DIRECT", "KEYPAD", "RADIO_TX", "STORAGE_WRITE"])
        caps = decode_caps_mask(mask)
        by_ident = {c["ident"]: c for c in caps}
        self.assertIn("DISPLAY_DIRECT", by_ident)
        self.assertFalse(by_ident["DISPLAY_DIRECT"]["sensitive"])
        self.assertTrue(by_ident["RADIO_TX"]["sensitive"])
        self.assertTrue(by_ident["STORAGE_WRITE"]["sensitive"])

        # 3. Compiled KRX binary deep inspection (CRC-32, caps, actions, icon)
        b = pack_krx.KrxPackageBuilder("Cute App", pack_krx.CLASS_NATIVE, pack_krx.PROFILE_N1_PIC)
        b.set_identity("Cute App", "KERN-LAB", (2, 1, 0), 1)
        b.set_lifecycle(pack_krx.EXEC_APP, pack_krx.FLAG_SINGLETON)
        b.caps = mask
        b.add_action(1, 1, "Launch Cute", 0)
        b.add_icon_ascii(1, 8, 8, "\n".join(["########"] * 8))
        b.set_payload(b"\x70\x47\x00\x00")
        raw_krx = b.build()

        parsed = inspect_krx_binary(raw_krx, "cute_app.pkg")
        self.assertTrue(parsed["valid_krx"])
        self.assertTrue(parsed["crc_ok"])
        self.assertEqual(parsed["name"], "Cute App")
        self.assertEqual(parsed["version"], "v2.1.0")
        self.assertEqual(parsed["author"], "KERN-LAB")
        self.assertEqual(parsed["lifecycle"], ["Singleton"])
        self.assertEqual(parsed["actions"], ["Launch Cute"])
        self.assertIsNotNone(parsed["bitmap"])
        self.assertEqual(len(parsed["cap_list"]), 4)

        # 4. Real workspace krx.toml manifest parsing & package discovery
        pkgs = discover_workspace_packages(_REPO_ROOT)
        self.assertGreaterEqual(len(pkgs), 2)
        settings_toml = _REPO_ROOT / "packages" / "core" / "settings" / "krx.toml"
        if settings_toml.is_file():
            sm = inspect_krx_manifest(settings_toml, group="core", pkg_id="core/settings")
            self.assertEqual(sm["name"], "Settings")
            self.assertEqual(sm["filename"], "settings.pkg")
            self.assertIsNotNone(sm["bitmap"])
            self.assertGreaterEqual(len(sm["cap_list"]), 5)
            sm2 = inspect_package_path(settings_toml.parent)
            self.assertEqual(sm2["name"], "Settings")
        dfu_toml = _REPO_ROOT / "packages" / "sys" / "dfu" / "krx.toml"
        if dfu_toml.is_file():
            dm = inspect_krx_manifest(dfu_toml, group="sys", pkg_id="sys/dfu")
            self.assertIsNotNone(dm["bitmap"])
            self.assertEqual(dm["bitmap"][:2], (16, 16))

        # 5. Unknown icon returns None (falls back to native GTK4 executable icon) & narrow bitmaps decode accurately
        from farad_dock.ui.widgets.app_icon import _pack_ascii_grid, _pixel_is_set, resolve_pixel_bitmap

        self.assertIsNone(resolve_pixel_bitmap("totally_unknown_custom_app.pkg"))
        bits5 = _pack_ascii_grid(["#...#", ".#.#.", "..#..", ".#.#.", "#...#"], 5, 5)
        self.assertTrue(_pixel_is_set(bits5, 5, 0, 0))
        self.assertFalse(_pixel_is_set(bits5, 5, 1, 0))
        self.assertTrue(_pixel_is_set(bits5, 5, 4, 0))
        self.assertTrue(_pixel_is_set(bits5, 5, 2, 2))

    def test_hardware_swd_power_and_raw_serial(self) -> None:
        from farad_dock.device.firmware import parse_github_repo_slug
        from farad_dock.device.hardware import (
            RawSerialSession,
            _classify_swd_probe,
            available_hw_tools,
            classify_uart_chip,
            discover_swd_probes,
            discover_usb_power_devices,
            parse_raw_tx_input,
        )

        self.assertEqual(_classify_swd_probe("0483", "374b", "STM32 STLink", "STMicroelectronics")[1], "stlink")
        self.assertEqual(_classify_swd_probe("0d28", "0204", "DAPLink CMSIS-DAP", "ARM")[1], "cmsis-dap")
        self.assertEqual(_classify_swd_probe("1366", "0101", "J-Link", "SEGGER")[1], "jlink")
        self.assertIsNone(_classify_swd_probe("36b7", "ffff", "Quansheng UV-K1", "Farad"))

        self.assertEqual(classify_uart_chip("1a86", "7523", "USB Serial"), "WCH CH340")
        self.assertEqual(classify_uart_chip("10c4", "ea60", "CP2102"), "Silicon Labs CP2102/CP210x")
        self.assertEqual(classify_uart_chip("0403", "6001", "FT232R"), "FTDI FT232R")
        self.assertEqual(classify_usb_mode("1a86", "7523", "USB-SERIAL CH340"), ("stock_bl", True))

        self.assertEqual(parse_github_repo_slug("kern-os/kern"), "kern-os/kern")
        self.assertEqual(parse_github_repo_slug("https://github.com/kern-os/kern/releases"), "kern-os/kern")
        self.assertIsNone(parse_github_repo_slug("https://example.com/firmware.xfw"))

        tools = available_hw_tools()
        self.assertIn("openocd", tools)
        self.assertIsInstance(discover_swd_probes(), list)
        self.assertIsInstance(discover_usb_power_devices(), list)

        self.assertEqual(parse_raw_tx_input("hex: 01 aa ff"), b"\x01\xaa\xff")
        self.assertEqual(parse_raw_tx_input("AT\\r\\n"), b"AT\r\n")

        sess = RawSerialSession()
        self.assertFalse(sess.is_open)

    def test_rigwire_follow_device_display_sync(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            rt = DockRuntime(
                DockOptions(no_tray=True, no_ipc=True, no_plugins=True),
                config_path=Path(td) / "cfg.toml",
                persist_config=False,
                enable_dbus=False,
            )
            _attach_mem_link(rt.link)
            try:
                rt.set_follow_device_display(True)
                rt.link.last_telemetry.update({
                    "display_backlight": 3,
                    "display_contrast_pct": 60,
                    "display_inverted": True,
                })
                rt.events.emit("link.telemetry", rt.link.status_snapshot(), source="test")
                self.assertEqual(rt.lcd_st.backlight, 3)
                self.assertEqual(rt.lcd_st.contrast, 9)
                self.assertTrue(rt.lcd_st.invert_lcd)

                # Turning off Follow Device Display restores manual overrides
                rt.set_follow_device_display(False)
                self.assertEqual(rt.lcd_st.backlight, 8)
                self.assertEqual(rt.lcd_st.contrast, 13)
                self.assertFalse(rt.lcd_st.invert_lcd)
            finally:
                rt.shutdown()

    def test_lazy_hex_range_and_emu_helpers(self) -> None:
        import struct
        import threading
        import emu
        import kernfs_mount
        from farad_dock.ui.widgets.hex_view import _format_page_lines, decode_inspector_values

        # 1. RigWireFsBackend.read_range fetches ONLY requested byte slice (no full download)
        payload = bytes(range(256)) * 20  # 5120 bytes
        requested_offsets: list[tuple[int, int]] = []

        class _FakeWire:
            def send_record(self, svc: int, op: int, data: bytes = b"") -> bytes:
                if op == rigwire.OP_TRANSFER_OPEN:
                    return struct.pack("<HHI", 7, 120, len(payload))
                if op == rigwire.OP_TRANSFER_CHUNK:
                    _tid, off, req_len = struct.unpack("<HIH", data[:8])
                    requested_offsets.append((off, req_len))
                    chunk = payload[off : off + req_len]
                    return struct.pack("<HIH", 7, off, len(chunk)) + chunk
                if op == rigwire.OP_TRANSFER_CLOSE:
                    return b""
                return b""

        be = kernfs_mount.RigWireFsBackend(_FakeWire(), threading.Lock())
        chunk, total = be.read_range("/user/big.bin", 2048, 256)
        self.assertEqual(total, len(payload))
        self.assertEqual(chunk, payload[2048 : 2048 + 256])
        self.assertTrue(all(off >= 2048 and off < 2304 for off, _ in requested_offsets))
        self.assertLessEqual(sum(ln for _, ln in requested_offsets), 256)

        # 2. Hex formatting & inspector decode
        text = _format_page_lines(b"KERN\x00\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b", 0x100)
        lines = text.splitlines()
        self.assertEqual(len(lines), 1)
        self.assertTrue(lines[0].startswith("00000100   4B 45 52 4E"))
        self.assertIn("KERN", lines[0])
        dec = decode_inspector_values(b"\x34\x12\x00\x00", 0)
        self.assertEqual(dec["u16"], "4660 (0x1234)")

        # 3. Unified emulator helpers (zero-dep PNG + ASCII preview)
        fb = _make_test_fb(0xAA)
        png = emu.encode_fb_png(fb, scale=2)
        self.assertTrue(png.startswith(b"\x89PNG\r\n\x1a\n"))
        art = emu.render_fb_ascii(fb)
        self.assertIn("┌", art)
        self.assertIn("█", art)

        # 4. All built-in plugins (including Integrations / KISS TNC and Tables) must activate cleanly
        with tempfile.TemporaryDirectory() as td:
            rt = DockRuntime(
                DockOptions(no_tray=True, no_ipc=True),
                config_path=Path(td) / "cfg.toml",
                persist_config=False,
                enable_dbus=False,
            )
            rt.start_services()
            try:
                summary = {p["id"]: p for p in rt.plugins.summary()}
                for pid in ("radio-bridges", "table-inspector"):
                    self.assertIn(pid, summary)
                    self.assertTrue(summary[pid]["loaded"], f"Plugin {pid} failed to load: {summary[pid].get('error')}")
                    self.assertIsNone(summary[pid]["error"])
                page_titles = {p.title for p in rt.pages.ordered()}
                self.assertIn("Integrations", page_titles)
                self.assertIn("Tables", page_titles)
            finally:
                rt.shutdown()

    def test_eventbus_apps_no_publish_and_emulator_discovery(self) -> None:
        import json
        import os
        import socket
        from farad_dock.device.usb import DetectedEmulator, discover_emulators

        # 1. Regression guard: EventBus uses emit(), never publish()
        src_root = Path(__file__).resolve().parents[1] / "src" / "farad_dock"
        for py in src_root.rglob("*.py"):
            self.assertNotIn(".publish(", py.read_text(encoding="utf-8"), f"Invalid EventBus.publish() in {py}")

        seen: list[dict[str, object]] = []
        bus = EventBus()
        bus.subscribe("apps.changed", lambda e: seen.append(dict(e.payload)))
        bus.emit("apps.changed", {"path": "/tmp/settings.pkg"}, source="apps")
        self.assertEqual(seen, [{"path": "/tmp/settings.pkg"}])

        # 2. Emulator state-file discovery: live PIDs kept, stale PIDs ignored, non-default ports labeled, deduped
        with tempfile.TemporaryDirectory() as td:
            live_a = Path(td) / "farad-emu-a.json"
            live_b = Path(td) / "farad-emu-b.json"
            stale = Path(td) / "farad-emu-stale.json"
            live_a.write_text(
                json.dumps(
                    {
                        "pid": os.getpid(),
                        "wire_url": "tcp://127.0.0.1:14446",
                        "ctl_port": 14445,
                        "engine": "farad-emu",
                        "elf": "/tmp/kern-firmware.elf",
                        "turbo": True,
                    }
                ),
                encoding="utf-8",
            )
            live_b.write_text(
                json.dumps(
                    {
                        "pid": os.getpid(),
                        "wire_url": "tcp://127.0.0.1:14456",
                        "ctl_port": 14455,
                        "engine": "farad-emu",
                        "elf": "/tmp/test-fw.elf",
                        "turbo": False,
                    }
                ),
                encoding="utf-8",
            )
            stale.write_text(
                json.dumps(
                    {
                        "pid": 99999999,
                        "wire_url": "tcp://127.0.0.1:14466",
                        "engine": "farad-emu",
                    }
                ),
                encoding="utf-8",
            )

            emus = discover_emulators(extra_state_paths=[live_a, live_b, stale], probe_default_tcp=False)
            by_url = {e.wire_url: e for e in emus}
            self.assertIn("tcp://127.0.0.1:14446", by_url)
            self.assertIn("tcp://127.0.0.1:14456", by_url)
            self.assertNotIn("tcp://127.0.0.1:14466", by_url)
            self.assertEqual(by_url["tcp://127.0.0.1:14446"].name, "Farad Emulator (:14446)")
            self.assertEqual(by_url["tcp://127.0.0.1:14456"].name, "Farad Emulator (:14456)")
            self.assertEqual(by_url["tcp://127.0.0.1:14446"].engine, "farad-emu")
            self.assertIn("kern-firmware.elf", by_url["tcp://127.0.0.1:14446"].subtitle)
            self.assertIn("turbo", by_url["tcp://127.0.0.1:14446"].subtitle)

        # 3. Passive TCP listener detection on an ephemeral local listener (no client socket poked)
        from farad_dock.device.usb import _tcp_port_open

        srv = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        srv.bind(("127.0.0.1", 0))
        srv.listen(1)
        try:
            _host, port = srv.getsockname()
            self.assertTrue(_tcp_port_open("127.0.0.1", port))
            emu = DetectedEmulator(wire_url=f"tcp://127.0.0.1:{port}", name=f"Farad Emulator (:{port})")
            self.assertEqual(emu.host_port, f"127.0.0.1:{port}")
        finally:
            srv.close()
        self.assertFalse(_tcp_port_open("127.0.0.1", port))

        # Regression guard: telemetry-driven _refresh_chrome must never rebuild the open device popover
        app_src = (src_root / "ui" / "app.py").read_text(encoding="utf-8")
        refresh_body = app_src.split("def _refresh_chrome(self)", 1)[1].split("\n    def ", 1)[0]
        self.assertNotIn("_rebuild_device_popover", refresh_body)

        # 4. DockLink.is_emulated and transport_kind clearly distinguish emulator vs usb
        sec = SecurityController(bus)
        lk = DockLink(bus, sec)
        self.assertEqual(lk.transport_kind, "disconnected")
        self.assertFalse(lk.is_emulated)

        # Connected emulator vs physical USB link states
        lk.connected = True
        lk.link_mode = "rigwire"
        lk.port = "tcp://127.0.0.1:4446"
        self.assertTrue(lk.is_emulated)
        self.assertEqual(lk.transport_kind, "emulator")
        self.assertTrue(lk.status_snapshot()["is_emulated"])

        lk.port = "/dev/ttyACM0"
        self.assertFalse(lk.is_emulated)
        self.assertEqual(lk.transport_kind, "usb")
        self.assertFalse(lk.status_snapshot()["is_emulated"])
        lk.connected = False

    def test_emulator_studio_plugin_and_packed_firmware(self) -> None:
        import struct

        from farad_dock.device.firmware import inspect_firmware_file
        from farad_dock.plugins.api import VALID_CAPABILITIES
        from farad_dock.plugins.builtin import BUILTIN_PLUGINS, EmulatorStudioPlugin

        self.assertIn("emu.debug", VALID_CAPABILITIES)
        self.assertIn(EmulatorStudioPlugin, BUILTIN_PLUGINS)

        # Packed XOR firmware_packed.bin should validate ARMv6-M vectors cleanly
        obfus = bytes((0x16, 0x6C, 0x14, 0xE6, 0x2E, 0x91, 0x0D, 0x40, 0x21, 0x35, 0xD5, 0x40, 0x13, 0x03, 0xE9, 0x80))
        raw = bytearray(512)
        struct.pack_into("<II", raw, 0, 0x2000_4000, 0x0800_2809)
        packed = bytes(raw[i] ^ obfus[i % 16] for i in range(len(raw)))
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "firmware_packed.bin"
            p.write_bytes(packed)
            info = inspect_firmware_file(p)
            self.assertEqual(info["format"], "Packed BIN (XOR)")
            self.assertTrue(info["vector_ok"])
            self.assertEqual(info["initial_sp"], 0x2000_4000)
            self.assertEqual(info["reset_pc"], 0x0800_2809)

    def test_boot_media_codecs_and_provisioning(self) -> None:
        import zlib
        from farad_dock.device.media import (
            AUDIO_CFG_PATH,
            DISPLAY_CFG_PATH,
            JINGLE_DIR,
            MINI_KONG_LOGO_RLE,
            QUANSHENG_LOGO_RLE,
            ROGER_DIR,
            SPLASH_DIR,
            SPLASH_RAW_LEN,
            decode_kt_ton,
            draw_line,
            draw_rect,
            encode_kt_ton,
            flood_fill,
            get_pixel,
            packbits_compress,
            packbits_decompress,
            parse_audio_cfg,
            parse_display_cfg,
            patch_audio_cfg,
            patch_display_cfg,
            provision_media_pack,
            render_text_banner,
        )
        from farad_dock.plugins.builtin import BUILTIN_PLUGINS, BootMediaPlugin

        self.assertIn(BootMediaPlugin, BUILTIN_PLUGINS)

        # 1. PackBits RLE exact round-trip on stock ROM splashes & procedural banner
        for rle in (QUANSHENG_LOGO_RLE, MINI_KONG_LOGO_RLE):
            raw = packbits_decompress(rle)
            self.assertEqual(len(raw), SPLASH_RAW_LEN)
            self.assertEqual(packbits_decompress(packbits_compress(raw)), raw)

        banner = render_text_banner("K7DRW", "FARAD")
        self.assertEqual(len(banner), SPLASH_RAW_LEN)
        self.assertTrue(any(b != 0 for b in banner))
        draw_line(banner, 0, 0, 10, 10, True)
        draw_rect(banner, 20, 20, 30, 30, True)
        flood_fill(banner, 25, 25, True)
        self.assertTrue(get_pixel(banner, 25, 25))

        # 2. KT v1 melody encode/decode round-trip
        notes = [(523, 90), (0, 20), (1046, 280)]
        blob = encode_kt_ton(notes, "TestChime")
        self.assertEqual(blob[:3], b"KT\x01")
        name, dec = decode_kt_ton(blob)
        self.assertEqual(name, "TestChime")
        self.assertEqual(dec, notes)

        # 3. /pref/display.cfg (64 B v5) & /pref/audio.cfg (80 B) IEEE CRC-32 verification
        d_raw = patch_display_cfg(None, boot_splash_anim=3, splash_path="/user/splash/custom.rle")
        self.assertEqual(len(d_raw), 64)
        self.assertEqual(int.from_bytes(d_raw[-4:], "little"), zlib.crc32(d_raw[:-4]) & 0xFFFFFFFF)
        d_parsed = parse_display_cfg(d_raw)
        self.assertEqual(d_parsed["boot_splash_anim"], 3)
        self.assertEqual(d_parsed["splash_path"], "/user/splash/custom.rle")

        # 3b. ANIM v1 multi-frame codec & boot transition round-trip
        from farad_dock.device.media import apply_boot_transition, decode_splash_blob, encode_splash_blob, shift_raw
        f2 = shift_raw(banner, 2, 0)
        anm_blob, anm_ext, _anm_sum = encode_splash_blob([banner, f2], fmt="auto", frame_ms=70, loop=True)
        self.assertEqual(anm_ext, ".anm")
        anm_dec = decode_splash_blob(anm_blob)
        self.assertEqual(anm_dec["format"], "anm")
        self.assertEqual(anm_dec["frames"], [banner, f2])
        self.assertEqual(apply_boot_transition(banner, 1, 16, 16), banner)

        a_raw = patch_audio_cfg(None, roger_beep=1, roger_path="/user/rogers/03_quindar.ton", jingle_path="/user/jingles/02_nokia.ton")
        self.assertEqual(len(a_raw), 80)
        self.assertEqual(int.from_bytes(a_raw[-4:], "little"), zlib.crc32(a_raw[:-4]) & 0xFFFFFFFF)
        a_parsed = parse_audio_cfg(a_raw)
        self.assertEqual(a_parsed["roger_beep"], 1)
        self.assertEqual(a_parsed["roger_path"], "/user/rogers/03_quindar.ton")
        self.assertEqual(a_parsed["jingle_path"], "/user/jingles/02_nokia.ton")

        # 4. Provisioning pack into mock KernFS backend
        class _MemFs:
            def __init__(self) -> None:
                self.files: dict[str, bytes] = {}
            def mkdir(self, _p: str) -> None:
                pass
            def read_bytes(self, p: str) -> bytes:
                return self.files[p]
            def write_bytes(self, p: str, b: bytes) -> None:
                self.files[p] = b

        mem = _MemFs()
        counts = provision_media_pack(mem, splashes=True, jingles=True, rogers=True, set_defaults=True)
        self.assertGreaterEqual(counts["splashes"], 4)
        self.assertGreaterEqual(counts["jingles"], 6)
        self.assertGreaterEqual(counts["rogers"], 7)
        self.assertIn(f"{SPLASH_DIR}/01_quansheng.rle", mem.files)
        self.assertIn(f"{JINGLE_DIR}/01_chime.ton", mem.files)
        self.assertIn(f"{ROGER_DIR}/03_quindar.ton", mem.files)
        self.assertIn(DISPLAY_CFG_PATH, mem.files)
        self.assertIn(AUDIO_CFG_PATH, mem.files)

    def test_k10_pro_crc16_x25_k8_cps_and_xor128_unpack(self) -> None:
        import struct
        import flasher as _flasher
        from farad_dock.device.firmware import inspect_firmware_file
        from farad_dock.device.usb import classify_usb_mode, detect_hardware_model

        # 1. Verified CRC-16/X25 test vector matching K10 Pro bootloader 0x08000784
        self.assertEqual(_flasher.Protocol.crc16_x25(b"123456789"), 0x906E)

        # 2. Protocol.make_packet switches between XMODEM (K1) and X25 (K10 Pro)
        p = _flasher.Protocol("dummy")
        p.use_x25 = False
        pkt_k1 = p.make_packet(_flasher.MSG_PROG_FW, bytes(268))
        p.use_x25 = True
        pkt_k10 = p.make_packet(_flasher.MSG_K10_PROG_FW, bytes(272))
        # Decrypt body+crc and verify CRC-16/X25 matches
        enc = bytearray(pkt_k10[4:-2])
        p.obfuscate(enc)
        body, crc = bytes(enc[:-2]), struct.unpack_from("<H", enc, len(enc) - 2)[0]
        self.assertEqual(crc, _flasher.Protocol.crc16_x25(body))
        self.assertNotEqual(pkt_k1, pkt_k10)

        # 3. K8 CPS USB classification & model detection
        mode, is_qs = classify_usb_mode("36b7", "0001", "QUANSHENG K8 CPS")
        self.assertEqual(mode, "stock_bl")
        self.assertTrue(is_qs)
        self.assertEqual(detect_hardware_model("QUANSHENG K8 CPS"), "k10-pro")

        # 4. Synthetic K10 Pro XOR-128 stock container inspection
        import binascii
        from farad_dock.device.firmware import _QUANSHENG_XOR128

        plain = bytearray(0x2100)
        struct.pack_into("<II", plain, 0, 0x2000_4000, 0x0800_20D5)
        plain[0x2000 : 0x2000 + 7] = b"8.02.16"
        obf = bytes(b ^ _QUANSHENG_XOR128[i & 0x7F] for i, b in enumerate(plain))
        packed = obf + struct.pack("<H", binascii.crc_hqx(obf, 0))
        with tempfile.TemporaryDirectory() as td:
            k10_bin = Path(td) / "k10pro_synthetic.bin"
            k10_bin.write_bytes(packed)
            info = inspect_firmware_file(k10_bin)
            self.assertEqual(info["format"], "Quansheng Packed (XOR-128)")
            self.assertEqual(info["version"], "8.02.16")
            self.assertIn("uv-k10pro", info["targets"])
            self.assertTrue(info["vector_ok"])
            self.assertEqual(info["reset_pc"] & ~1, 0x080020D4)

    def test_farad_community_catalog_v1(self) -> None:
        import hashlib
        import json
        from farad_dock.device.catalog import (
            CATALOG_SCHEMA,
            CatalogSource,
            classify_catalog_url,
            download_catalog_package,
            export_workspace_catalog,
            load_cached_catalog,
            load_catalog_sources,
            parse_catalog_document,
            save_catalog_sources,
            sync_catalog_source,
        )

        # 1. URL classification (JSON URL, GitHub slug/URL, local file, invalid)
        self.assertEqual(classify_catalog_url("https://apps.farad.radio/catalog.json")[:2], ("json", "https://apps.farad.radio/catalog.json"))
        self.assertEqual(classify_catalog_url("farad-radio/homebrew-apps")[:2], ("github", "farad-radio/homebrew-apps"))
        self.assertEqual(classify_catalog_url("https://github.com/farad-radio/homebrew-apps/releases")[:2], ("github", "farad-radio/homebrew-apps"))
        with self.assertRaises(ValueError):
            classify_catalog_url("   ")

        with tempfile.TemporaryDirectory() as td:
            tdp = Path(td)
            # Create a dummy .pkg payload and workspace package dict
            krx_file = tdp / "aprs_beacon.pkg"
            krx_bytes = b"\xC0\xDE\x01\xFE" + b"\x42" * 128
            krx_file.write_bytes(krx_bytes)
            expected_sha = hashlib.sha256(krx_bytes).hexdigest()

            ws_pkgs = [
                {
                    "pkg_id": "radio/aprs_beacon",
                    "name": "APRS Beacon",
                    "version": "1.2.0",
                    "author": "K7DRW",
                    "group": "radio",
                    "filename": "aprs_beacon.pkg",
                    "exec_type": "App",
                    "built_exists": True,
                    "built_path": str(krx_file),
                    "cap_list": [{"label": "RadioTx", "sensitive": True}],
                    "bitmap": bytes([0xFF] * 32),
                }
            ]

            # 2. Export workspace catalog -> write JSON -> classify -> sync -> cache round-trip
            exported = export_workspace_catalog(ws_pkgs, name="Ham Community")
            self.assertEqual(exported["schema"], CATALOG_SCHEMA)
            self.assertEqual(len(exported["packages"]), 1)
            self.assertEqual(exported["packages"][0]["sha256"], expected_sha)

            cat_json = tdp / "community.json"
            cat_json.write_text(json.dumps(exported), encoding="utf-8")
            kind, norm_url, _def_name = classify_catalog_url(str(cat_json))
            self.assertEqual(kind, "file")
            self.assertEqual(norm_url, str(cat_json.resolve()))

            # Persist & reload sources
            cfg_file = tdp / "catalogs.json"
            cache_dir = tdp / "cache"
            src = CatalogSource.from_dict({"name": "Ham Community", "url": norm_url, "kind": kind})
            save_catalog_sources([src], config_path=cfg_file)
            loaded_sources = load_catalog_sources(config_path=cfg_file)
            self.assertEqual(len(loaded_sources), 1)
            self.assertEqual(loaded_sources[0].url, norm_url)

            # Sync local catalog and verify cached read
            upd_src, entries = sync_catalog_source(loaded_sources[0], cache_dir=cache_dir)
            self.assertEqual(upd_src.package_count, 1)
            self.assertEqual(len(entries), 1)
            pkg = entries[0]
            self.assertEqual(pkg["name"], "APRS Beacon")
            self.assertEqual(pkg["source_kind"], "remote")
            self.assertEqual(pkg["sha256"], expected_sha)
            self.assertEqual(len(pkg["bitmap"]), 32)
            self.assertEqual(len(load_cached_catalog(upd_src, cache_dir=cache_dir)), 1)

            # 3. Download + SHA-256 verification (pass & mismatch rejection)
            dl_path = download_catalog_package(pkg, cache_dir=cache_dir)
            self.assertTrue(dl_path.is_file())
            self.assertEqual(dl_path.read_bytes(), krx_bytes)

            bad_pkg = dict(pkg, sha256="0" * 64)
            with self.assertRaises(ValueError):
                download_catalog_package(bad_pkg, cache_dir=cache_dir)

            # 4. Rich categories & BundleSpec export/parse/resolve round-trip
            from farad_dock.device.catalog import (
                BUILTIN_BUNDLES,
                CATEGORIES,
                BundleSpec,
                load_cached_catalog_bundles,
                normalize_category,
                parse_catalog_bundles,
                resolve_bundle_packages,
            )

            self.assertGreaterEqual(len(CATEGORIES), 10)
            self.assertEqual(normalize_category("apps", filename="beacon.pkg"), "digital")
            self.assertEqual(normalize_category("apps", filename="scripts.pkg"), "scripting")
            self.assertEqual(normalize_category("apps", filename="gallery.pkg"), "media")
            self.assertEqual(normalize_category("apps", filename="buddy.pkg"), "games")
            self.assertEqual(normalize_category("radio"), "rf")
            self.assertGreaterEqual(len(BUILTIN_BUNDLES), 5)

            comm_bundle = BundleSpec(
                id="aprs-field-pack",
                name="APRS & Field Pack",
                description="Essential APRS beacon & packet tools",
                category="digital",
                icon_name="mail-send-receive-symbolic",
                packages=["aprs_beacon.pkg"],
            )
            exp_with_b = export_workspace_catalog(ws_pkgs, name="Ham Community", bundles=[comm_bundle])
            self.assertIn("bundles", exp_with_b)
            parsed_b = parse_catalog_bundles(exp_with_b, upd_src)
            self.assertEqual(len(parsed_b), 1)
            self.assertEqual(parsed_b[0].id, "aprs-field-pack")
            self.assertEqual(parsed_b[0].category, "digital")
            resolved = resolve_bundle_packages(parsed_b[0], {pkg["filename"]: pkg})
            self.assertEqual(len(resolved), 1)
            self.assertEqual(resolved[0]["name"], "APRS Beacon")

            cat_json.write_text(json.dumps(exp_with_b), encoding="utf-8")
            upd_src2, _e2 = sync_catalog_source(loaded_sources[0], cache_dir=cache_dir)
            cached_b = load_cached_catalog_bundles(upd_src2, cache_dir=cache_dir)
            self.assertEqual(len(cached_b), 1)
            self.assertEqual(cached_b[0].name, "APRS & Field Pack")


if __name__ == "__main__":
    unittest.main()
