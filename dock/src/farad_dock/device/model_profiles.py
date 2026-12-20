"""Declarative hardware profile & quirks for supported Quansheng radio families.

Provides a single source of truth for onboarding, firmware matching, backup offsets,
bootloader entry instructions, and model-specific settings (e.g. UV-K10 Pro RGB
backlight, Si4732 SSB patch, and lack of top LED flashlight).
"""

from __future__ import annotations

import dataclasses


@dataclasses.dataclass(frozen=True)
class ModelProfile:
    """Hardware traits & setup quirks for one radio family."""

    family_id: str  # "k1" | "k5v3" | "k10-pro" | "uv5r-plus"
    display_name: str
    fw_target_slugs: tuple[str, ...]
    nav_layout: int  # 0 = UV-K1/K10, 1 = UV-K5
    has_torch: bool
    has_rgb_backlight: bool
    has_si4732: bool
    direct_usbc_data: bool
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
        has_si4732=False,
        direct_usbc_data=True,
        flash_mib=2,
        calib_location="0x1E00–0x2000 (EEPROM) / 0x010000",
        bootloader_steps=(
            "1. Turn your UV-K1 OFF.\n"
            "2. Hold down the PTT button on the left side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight will stay lit."
        ),
        quirk_notes=(
            "Direct USB-C data",
            "Top LED flashlight",
            "2 MiB NOR flash",
        ),
    ),
    "k5v3": ModelProfile(
        family_id="k5v3",
        display_name="Quansheng UV-K5 / UV-K6",
        fw_target_slugs=("uv-k5v3", "uv-k5", "uv-k1", "k5v3", "k5"),
        nav_layout=1,
        has_torch=True,
        has_rgb_backlight=False,
        has_si4732=False,
        direct_usbc_data=False,
        flash_mib=2,
        calib_location="0x1E00–0x2000 (24C64 EEPROM)",
        bootloader_steps=(
            "1. Turn your UV-K5/K6 OFF and connect the K-plug programming cable.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight will turn on."
        ),
        quirk_notes=(
            "K-plug serial cable",
            "UV-K5 keypad layout",
            "Top LED flashlight",
        ),
    ),
    "uv5r-plus": ModelProfile(
        family_id="uv5r-plus",
        display_name="Quansheng UV-5R Plus",
        fw_target_slugs=("uv-5r-plus", "uv-k5v3", "uv-k1", "k5v3"),
        nav_layout=1,
        has_torch=True,
        has_rgb_backlight=False,
        has_si4732=False,
        direct_usbc_data=False,
        flash_mib=2,
        calib_location="0x1E00–0x2000 (24C64 EEPROM)",
        bootloader_steps=(
            "1. Turn your UV-5R Plus OFF and connect the K-plug programming cable.\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — the top flashlight will turn on."
        ),
        quirk_notes=(
            "K-plug serial cable",
            "UV-K5 keypad layout",
            "Blue LCD",
        ),
    ),
    "k10-pro": ModelProfile(
        family_id="k10-pro",
        display_name="Quansheng UV-K10 Pro",
        fw_target_slugs=("uv-k10pro", "k10-pro", "k10pro", "k10"),
        nav_layout=0,
        has_torch=False,
        has_rgb_backlight=True,
        has_si4732=True,
        direct_usbc_data=True,
        flash_mib=4,
        calib_location="0x020000 (8.0x K8 CPS) + 0x0A0000 Si4732 SSB patch",
        bootloader_steps=(
            "1. Turn your UV-K10 Pro OFF (connected via USB-C).\n"
            "2. Hold down the PTT button on the side.\n"
            "3. Turn the radio ON while holding PTT — this model has NO top flashlight; "
            "the screen stays dark and the status LED indicates DFU mode."
        ),
        quirk_notes=(
            "No top flashlight",
            "RGB PWM backlight",
            "Si4732 SSB receiver",
            "4 MiB NOR flash",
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
