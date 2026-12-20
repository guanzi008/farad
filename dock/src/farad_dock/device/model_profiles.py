"""Verified hardware profiles for supported Farad OS radio targets.

Every field in this module mirrors the normative board descriptors in:
  - `src/board/uv-k1/src/pins/k1_family.rs` (UV-K1 / UV-K5v3 shared profile)
  - `src/board/uv-k1/src/pins/k10_pro.rs` (UV-K10 Pro)
  - `docs/active/silicon-dma-audio-and-k10pro.md`
"""

from __future__ import annotations

import dataclasses


@dataclasses.dataclass(frozen=True)
class ModelProfile:
    """Verified hardware capabilities and setup traits for one radio family."""

    family_id: str  # "k1" | "k5v3" | "k10-pro" | "uv5r-plus"
    display_name: str
    fw_target_slugs: tuple[str, ...]
    nav_layout: int  # 0 = UV-K1 / K10 Pro, 1 = UV-K5
    has_torch: bool
    has_rgb_backlight: bool
    has_vbat_rtc: bool
    has_gnss: bool
    has_bluetooth: bool
    has_si4732: bool
    flash_mib: int
    calib_location: str
    bootloader_steps: str
    quirk_notes: tuple[str, ...]
    default_backlight_color: int = 0  # 0 = Amber


MODEL_PROFILES: dict[str, ModelProfile] = {
    "k1": ModelProfile(
        family_id="k1",
        display_name="Quansheng UV-K1",
        fw_target_slugs=("uv-k1", "k1"),
        nav_layout=0,
        has_torch=True,
        has_rgb_backlight=False,
        has_vbat_rtc=False,
        has_gnss=False,
        has_bluetooth=False,
        has_si4732=False,
        flash_mib=2,
        calib_location="0x010000 / 0x1E0000 (PY25Q16 2 MiB NOR)",
        bootloader_steps=(
            "1. Turn your UV-K1 OFF.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight turns on in bootloader mode."
        ),
        quirk_notes=(
            "PY32F071 · 2 MiB NOR",
            "Top LED flashlight",
            "UV-K1 keypad layout",
        ),
    ),
    "k5v3": ModelProfile(
        family_id="k5v3",
        display_name="Quansheng UV-K5v3 / UV-K6",
        fw_target_slugs=("uv-k5v3", "uv-k5", "uv-k1", "k5v3", "k5"),
        nav_layout=1,
        has_torch=True,
        has_rgb_backlight=False,
        has_vbat_rtc=False,
        has_gnss=False,
        has_bluetooth=False,
        has_si4732=False,
        flash_mib=2,
        calib_location="0x010000 / 0x1E0000 (PY25Q16 2 MiB NOR)",
        bootloader_steps=(
            "1. Turn your radio OFF.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight turns on in bootloader mode."
        ),
        quirk_notes=(
            "PY32F071 · 2 MiB NOR",
            "Top LED flashlight",
            "UV-K5 keypad layout",
        ),
    ),
    "uv5r-plus": ModelProfile(
        family_id="uv5r-plus",
        display_name="Quansheng UV-5R Plus",
        fw_target_slugs=("uv-5r-plus", "uv-k5v3", "uv-k1", "k5v3"),
        nav_layout=1,
        has_torch=True,
        has_rgb_backlight=False,
        has_vbat_rtc=False,
        has_gnss=False,
        has_bluetooth=False,
        has_si4732=False,
        flash_mib=2,
        calib_location="0x010000 / 0x1E0000 (PY25Q16 2 MiB NOR)",
        bootloader_steps=(
            "1. Turn your radio OFF.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight turns on in bootloader mode."
        ),
        quirk_notes=(
            "PY32F071 · 2 MiB NOR",
            "Top LED flashlight",
            "UV-K5 keypad layout",
        ),
    ),
    "k10-pro": ModelProfile(
        family_id="k10-pro",
        display_name="Quansheng UV-K10 Pro",
        fw_target_slugs=("uv-k10pro", "k10-pro", "k10pro", "k10"),
        nav_layout=0,
        has_torch=False,
        has_rgb_backlight=True,
        has_vbat_rtc=True,
        has_gnss=True,
        has_bluetooth=True,
        has_si4732=True,
        flash_mib=2,
        calib_location="0x020000 (PY25Q16 2 MiB NOR) + 0x0A0000 Si4732 SSB patch",
        bootloader_steps=(
            "1. Turn your UV-K10 Pro OFF.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — this model has no top flashlight; "
            "the screen stays dark while waiting in bootloader mode."
        ),
        quirk_notes=(
            "PY32F071 · 2 MiB NOR",
            "RGB PWM backlight",
            "Si4732 · BLE · GNSS · LSE RTC",
        ),
        default_backlight_color=0,
    ),
}


def model_profile(model_id: str) -> ModelProfile:
    """Resolve any handset variant id (e.g. 'k1-orange', 'k5-99-red', 'k10-pro-green') to its family ModelProfile."""
    low = (model_id or "k1").strip().lower()
    if "k10" in low or "k8" in low:
        return MODEL_PROFILES["k10-pro"]
    if "5r" in low:
        return MODEL_PROFILES["uv5r-plus"]
    if "k5" in low or "k6" in low:
        return MODEL_PROFILES["k5v3"]
    return MODEL_PROFILES["k1"]


def firmware_matches_model(model_id: str, fw_info: dict[str, object]) -> tuple[bool, str]:
    """Validate whether inspected firmware metadata matches the detected radio family.

    Returns `(ok, warning_message)`. Empty warning means compatible or generic raw image.
    """
    prof = model_profile(model_id)
    targets = [str(t).strip().lower() for t in (fw_info.get("targets") or ()) if str(t).strip()]
    if not targets or targets == ["raw"]:
        return True, ""
    # Explicitly catch K10 Pro <-> K1/K5 cross-flashes before slug matching
    # (so "k1" can never substring-match "uv-k10pro").
    is_k10_fw = any("k10" in t or "k8" in t for t in targets)
    is_k10_hw = prof.family_id == "k10-pro"
    if is_k10_fw != is_k10_hw:
        return (
            False,
            f"Target mismatch: this firmware is built for {', '.join(targets)}, "
            f"but your radio is {prof.display_name}.",
        )
    if any(t in prof.fw_target_slugs for t in targets):
        return True, ""
    return (
        False,
        f"Firmware targets ({', '.join(targets)}) may not match {prof.display_name}.",
    )
