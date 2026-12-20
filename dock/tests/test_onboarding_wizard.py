"""Unit & integration tests for Farad Dock First-Time Radio Setup & Onboarding Wizard."""

from __future__ import annotations

import datetime
import sys
import unittest
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
for p in (REPO_ROOT / "dock" / "src", REPO_ROOT / "tools"):
    s = str(p)
    if s not in sys.path:
        sys.path.insert(0, s)

from farad_dock.device.model_profiles import (  # noqa: E402
    MODEL_PROFILES,
    firmware_matches_model,
    model_profile,
)
from farad_dock.device.onboarding import (  # noqa: E402
    GOAL_CONFIGURE,
    GOAL_INSTALL_FARAD,
    GOAL_RESTORE_FACTORY,
    SETUP_FLAVORS,
    STATE_FACTORY_BOOTLOADER,
    STATE_FACTORY_FIRMWARE,
    STATE_FARAD_CONFIGURED,
    STATE_FARAD_FRESH,
    STATE_UNKNOWN,
    SetupPlan,
    build_stage_list,
    flavor_by_id,
    local_tz_quarter,
    probe_radio_state,
    run_setup_pipeline,
)
from farad_dock.device.stock_ops import (  # noqa: E402
    BackupResult,
    factory_entries_for_model,
    identify_third_party_firmware,
    save_backup_bundle,
)
from farad_dock.device.stock_calib import inspect_calib  # noqa: E402
from farad_dock.device.radio_config import (  # noqa: E402
    CONFIG_DOMAINS,
    SYS_DOMAIN_IDX,
    SYS_OFF_LANG_ACTIVE,
    SYS_OFF_LANG_PATH,
    read_field_from_bytes,
)
from farad_dock.device.usb import DetectedPort  # noqa: E402


class _MockLink:
    def __init__(self, *, mode: str = "rigwire", owner: str = "", apps: list[str] | None = None) -> None:
        self.connected = mode != "disconnected"
        self.link_mode = mode
        self.port = "/dev/ttyACM0"
        self.detected_model = "k1"
        self.firmware_name = "Farad OS"
        self.hello_info: dict[str, Any] = {"version": "0.1.0"}
        self.bootloader_info: dict[str, str] = {"version": "7.02.02", "protocol": "k1-7.0x", "uid": "deadbeef"}
        self.is_emulated = False
        self.synced_clock = False
        self.domains: dict[int, bytearray] = {i: bytearray(96) for i in range(6)}
        if owner:
            b = owner.encode("ascii")[:12]
            self.domains[SYS_DOMAIN_IDX][12 : 12 + len(b)] = b
        self._apps = list(apps or [])
        self.pushed_curated: list[tuple[str, int]] = []
        self.sideloaded: list[tuple[str, int]] = []

    @property
    def is_rigwire(self) -> bool:
        return self.connected and self.link_mode == "rigwire"

    def get_config_domain(self, idx: int) -> bytes:
        return bytes(self.domains[idx])

    def set_config_domain(self, idx: int, raw: bytes) -> None:
        self.domains[idx] = bytearray(raw)

    def list_dir(self, path: str) -> list[dict[str, Any]]:
        if path == "/apps":
            return [{"name": a, "is_dir": False, "size": 2048} for a in self._apps]
        return []

    def sync_clock(self) -> dict[str, Any]:
        self.synced_clock = True
        return {"ok": True}

    def push_curated(self, remote_path: str, data: bytes, **_kw: Any) -> None:
        self.pushed_curated.append((remote_path, len(data)))

    def sideload(self, data: bytes, filename: str, *, progress_cb=None, **_kw: Any) -> None:
        if progress_cb:
            progress_cb(len(data), len(data))
        self.sideloaded.append((filename, len(data)))


class _MockRuntime:
    def __init__(self, link: _MockLink) -> None:
        self.link = link
        self.flashing_active = False


class TestOnboardingWizard(unittest.TestCase):
    def test_local_tz_quarter_offsets(self) -> None:
        utc = datetime.datetime(2026, 6, 1, 12, 0, tzinfo=datetime.timezone.utc)
        self.assertEqual(local_tz_quarter(utc), (48, "UTC+00:00"))

        cest = datetime.datetime(2026, 6, 1, 12, 0, tzinfo=datetime.timezone(datetime.timedelta(hours=2)))
        self.assertEqual(local_tz_quarter(cest), (56, "UTC+02:00"))

        ist = datetime.datetime(2026, 6, 1, 12, 0, tzinfo=datetime.timezone(datetime.timedelta(hours=5, minutes=30)))
        self.assertEqual(local_tz_quarter(ist), (70, "UTC+05:30"))

        est = datetime.datetime(2026, 1, 1, 12, 0, tzinfo=datetime.timezone(datetime.timedelta(hours=-5)))
        self.assertEqual(local_tz_quarter(est), (28, "UTC-05:00"))

    def test_flavors_and_stage_list(self) -> None:
        self.assertGreaterEqual(len(SETUP_FLAVORS), 4)
        self.assertEqual(flavor_by_id("standard").id, "standard")
        self.assertEqual(flavor_by_id("unknown-id").id, "standard")

        plan = SetupPlan(
            goal=GOAL_INSTALL_FARAD,
            skip_flash=False,
            firmware_path="/tmp/farad.xfw",
            backup_calib=True,
            sync_rtc=True,
            lang_code="de",
            chirp_csv_path="/tmp/repeaters.csv",
            selected_packages=["vfo.pkg", "settings.pkg"],
        )
        stages = [s.id for s in build_stage_list(plan)]
        self.assertEqual(stages, ["backup", "flash", "rtc", "settings", "language", "channels", "apps"])

        plan_restore = SetupPlan(
            goal=GOAL_RESTORE_FACTORY,
            firmware_path="/tmp/stock.bin",
            backup_calib=True,
        )
        self.assertEqual([s.id for s in build_stage_list(plan_restore)], ["backup", "flash"])

        plan_no_flash = SetupPlan(
            goal=GOAL_CONFIGURE,
            skip_flash=True,
            backup_calib=False,
            sync_rtc=False,
            lang_code="en",
            selected_packages=[],
        )
        self.assertEqual([s.id for s in build_stage_list(plan_no_flash)], ["settings"])

    def test_third_party_firmware_id_and_backup_bundle(self) -> None:
        import tempfile

        self.assertIn("IJV", identify_third_party_firmware("IJV_v3.20"))
        self.assertIn("Egzumer", identify_third_party_firmware("egzumer_0.22"))
        self.assertIn("F4HWN", identify_third_party_firmware("F4HWN v3.5"))
        self.assertIn("K10 Pro", identify_third_party_firmware("8.02.16"))

        entries = factory_entries_for_model("k10-pro")
        self.assertEqual(entries[0].model_id, "k10-pro")

        calib = bytes(512)
        res = BackupResult(
            source_label="IJV Firmware (v3.20)",
            model_id="k1",
            calib_original=calib,
            calib_farad=calib,
            inspection=inspect_calib(calib),
            full_dump=bytes(8192),
            full_ext=".eeprom.bin",
        )
        with tempfile.TemporaryDirectory() as tmp:
            saved = save_backup_bundle(res, Path(tmp))
            assert saved.saved_dir is not None
            self.assertTrue((saved.saved_dir / "calib_original.bin").is_file())
            self.assertTrue((saved.saved_dir / "radio_backup.eeprom.bin").is_file())
            self.assertTrue((saved.saved_dir / "backup_info.json").is_file())

    def test_probe_radio_state_classification(self) -> None:
        bl_link = _MockLink(mode="stock_bl")
        res_bl = probe_radio_state(bl_link)
        self.assertEqual(res_bl.state, STATE_FACTORY_BOOTLOADER)
        self.assertTrue(res_bl.is_factory)
        self.assertTrue(res_bl.needs_flash)

        fresh_link = _MockLink(mode="rigwire", owner="", apps=[])
        res_fresh = probe_radio_state(fresh_link)
        self.assertEqual(res_fresh.state, STATE_FARAD_FRESH)
        self.assertTrue(res_fresh.is_farad)

        cfg_link = _MockLink(mode="rigwire", owner="N0CALL", apps=["vfo.pkg", "settings.pkg", "clock.pkg"])
        res_cfg = probe_radio_state(cfg_link)
        self.assertEqual(res_cfg.state, STATE_FARAD_CONFIGURED)
        self.assertEqual(res_cfg.owner_callsign, "N0CALL")
        self.assertEqual(res_cfg.installed_apps, 3)

        # Fallback factory hint on unconnected stock_bl port
        pinfo = DetectedPort(
            device="/dev/nonexistent-ttyACM99",
            pretty_name="Quansheng UV-K1",
            vid="36b7",
            pid="0001",
            mode_hint="stock_bl",
            is_quansheng=True,
        )
        res_fac = probe_radio_state(None, pinfo.device, pinfo)
        self.assertEqual(res_fac.state, STATE_FACTORY_FIRMWARE)
        self.assertTrue(res_fac.needs_bootloader_entry)

        res_unk = probe_radio_state(None, "")
        self.assertEqual(res_unk.state, STATE_UNKNOWN)

    def test_model_profiles_quirks_and_firmware_matching(self) -> None:
        self.assertIn("k1", MODEL_PROFILES)
        self.assertIn("k5v3", MODEL_PROFILES)
        self.assertIn("k10-pro", MODEL_PROFILES)

        k1 = model_profile("k1-orange")
        self.assertEqual(k1.family_id, "k1")
        self.assertTrue(k1.has_torch)
        self.assertFalse(k1.has_rgb_backlight)

        k5 = model_profile("k5-99-red")
        self.assertEqual(k5.family_id, "k5v3")
        self.assertEqual(k5.nav_layout, 1)

        k10 = model_profile("k10-pro-green")
        self.assertEqual(k10.family_id, "k10-pro")
        self.assertEqual(k10.flash_mib, 2)
        self.assertFalse(k10.has_torch)
        self.assertTrue(k10.has_rgb_backlight)
        self.assertTrue(k10.has_vbat_rtc)
        self.assertTrue(k10.has_si4732)
        self.assertIn("no top flashlight", k10.bootloader_steps)

        # Firmware cross-flash guard
        ok_k1, _ = firmware_matches_model("k1", {"targets": ["uv-k1"]})
        self.assertTrue(ok_k1)
        bad_cross, warn = firmware_matches_model("k10-pro", {"targets": ["uv-k1"]})
        self.assertFalse(bad_cross)
        self.assertIn("Target mismatch", warn)
        bad_cross2, warn2 = firmware_matches_model("k1", {"targets": ["uv-k10pro"]})
        self.assertFalse(bad_cross2)
        self.assertIn("Target mismatch", warn2)
        ok_raw, _ = firmware_matches_model("k10-pro", {"targets": ["raw"]})
        self.assertTrue(ok_raw)

    def test_run_setup_pipeline_applies_rtc_settings_language_and_apps(self) -> None:
        link = _MockLink(mode="rigwire")
        rt = _MockRuntime(link)
        plan = SetupPlan(
            port="/dev/ttyACM0",
            skip_flash=True,
            backup_calib=False,
            launcher_style=1,
            startup_app=1,
            ui_animations=2,
            backlight_mode=3,
            key_beep=2,
            roger_beep=True,
            boot_jingle=2,
            nav_layout=1,
            owner_callsign="DL1ABC",
            device_tag="K1-MOB",
            lang_code="de",
            sync_rtc=True,
            tz_quarter=52,
            selected_packages=[],
        )

        stage_log: list[tuple[str, str]] = []
        progress_log: list[float] = []
        summary = run_setup_pipeline(
            plan,
            rt,
            on_stage=lambda sid, st, _d: stage_log.append((sid, st)),
            on_progress=lambda f, _h, _s: progress_log.append(f),
        )

        self.assertTrue(summary["rtc_synced"])
        self.assertTrue(link.synced_clock)
        self.assertTrue(summary["settings_applied"])
        self.assertEqual(summary["language_installed"], "Deutsch")

        # Verify written /pref/system.cfg fields
        sys_dom = CONFIG_DOMAINS[SYS_DOMAIN_IDX]
        sys_raw = bytes(link.domains[SYS_DOMAIN_IDX])
        owner_f = next(f for f in sys_dom.fields if f.key == "owner")
        tag_f = next(f for f in sys_dom.fields if f.key == "tag")
        tz_f = next(f for f in sys_dom.fields if f.key == "tz_quarter")
        self.assertEqual(read_field_from_bytes(sys_raw, owner_f), "DL1ABC")
        self.assertEqual(read_field_from_bytes(sys_raw, tag_f), "K1-MOB")
        self.assertEqual(read_field_from_bytes(sys_raw, tz_f), 52)
        self.assertEqual(sys_raw[SYS_OFF_LANG_ACTIVE], 1)
        self.assertTrue(sys_raw[SYS_OFF_LANG_PATH:].startswith(b"/user/lang/de.lng\x00"))

        # Verify /pref/apps.cfg shell & startup settings
        apps_dom = CONFIG_DOMAINS[5]
        apps_raw = bytes(link.domains[5])
        ls_f = next(f for f in apps_dom.fields if f.key == "launcher_style")
        sa_f = next(f for f in apps_dom.fields if f.key == "startup_app")
        self.assertEqual(read_field_from_bytes(apps_raw, ls_f), 1)
        self.assertEqual(read_field_from_bytes(apps_raw, sa_f), 1)

        # Verify progress reached 1.0 and stages completed cleanly
        self.assertEqual(progress_log[-1], 1.0)
        self.assertIn(("rtc", "done"), stage_log)
        self.assertIn(("settings", "done"), stage_log)
        self.assertIn(("language", "done"), stage_log)
        self.assertTrue(any(p == "/user/lang/de.lng" for p, _sz in link.pushed_curated))


if __name__ == "__main__":
    unittest.main()
