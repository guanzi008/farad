"""Canonical binary schema & zero-copy codec for Farad OS's 6 `/pref/*.cfg` domains.

Matches `src/firmware/src/config/{display,audio,keys,system,battery,apps}.rs` byte-for-byte.
Pure Python with zero GTK dependencies so CLI, tests, LanguagesView, and RadioSettingsView share one source of truth.
"""

from __future__ import annotations

import dataclasses
import struct
from typing import Any

# Canonical SystemConfig (domain 3) language field offsets
SYS_DOMAIN_IDX = 3
SYS_OFF_LANG_ACTIVE = 5
SYS_OFF_LANG_PATH = 44
SYS_LEN_LANG_PATH = 32


@dataclasses.dataclass(frozen=True)
class FieldSpec:
    """Declarative field mapping inside one CRC32-protected `/pref/*.cfg` domain struct."""

    key: str
    offset: int
    kind: str  # "choice" | "switch" | "spin" | "str" | "u32" | "i16" | "u16"
    title: str
    subtitle: str = ""
    choices: tuple[str, ...] = ()
    lo: int = 0
    hi: int = 255
    step: int = 1
    length: int = 1


@dataclasses.dataclass(frozen=True)
class DomainSpec:
    index: int
    id: str
    title: str
    icon: str
    path: str
    fields: tuple[FieldSpec, ...]


CONFIG_DOMAINS: tuple[DomainSpec, ...] = (
    DomainSpec(
        0, "display", "Display", "video-display-symbolic", "/pref/display.cfg",
        (
            FieldSpec("backlight_mode", 1, "choice", "Backlight Timeout", choices=("Off", "5s", "10s", "30s", "1m", "Always On")),
            FieldSpec("backlight_max", 2, "spin", "Max Brightness", lo=1, hi=10),
            FieldSpec("backlight_min", 3, "spin", "Min Brightness", lo=0, hi=10),
            FieldSpec("contrast", 4, "spin", "LCD Contrast (%)", lo=0, hi=100, step=5),
            FieldSpec("inverted", 5, "switch", "Invert Pixels", "Swap black and white pixels"),
            FieldSpec("boot_splash_mode", 7, "switch", "Boot Splash", "Show startup graphic on boot"),
            FieldSpec("boot_splash_anim", 6, "choice", "Splash Animation", choices=("None", "Dither Fill", "Invert Dissolve", "Curtain Wipe", "Center Reveal", "Slide Up")),
            FieldSpec("boot_splash_duration", 8, "choice", "Splash Duration", choices=("Skip", "0.5s", "1.0s", "2.0s", "3.0s")),
            FieldSpec("shading_mode", 9, "choice", "Shading Mode", choices=("Grayscale", "Dither", "Monochrome")),
            FieldSpec("ui_animations", 10, "choice", "UI Animations", choices=("Off", "Fast", "Normal", "Smooth")),
            FieldSpec("refresh_rate", 11, "choice", "Refresh Rate", choices=("Quiet (50ms)", "Standard (18ms)", "Turbo (15ms)", "Ultra (12ms)")),
            FieldSpec("backlight_color", 12, "choice", "RGB Backlight Preset", "UV-K10 Pro PWM color", choices=("Amber", "Ice Cyan", "Emerald", "Cobalt", "Night Red", "Daylight", "Violet", "Custom")),
        ),
    ),
    DomainSpec(
        1, "audio", "Audio", "audio-speakers-symbolic", "/pref/audio.cfg",
        (
            FieldSpec("volume", 1, "spin", "AF Volume", "Preamp / DAC gain", lo=0, hi=10),
            FieldSpec("key_beep", 2, "choice", "Key Beep", choices=("Off", "Tone", "Click", "Double", "Warning", "Scroll", "Custom")),
            FieldSpec("mic_gain", 3, "spin", "Microphone Gain (dB)", lo=0, hi=31),
            FieldSpec("roger_beep", 4, "switch", "Roger Beep", "Play end-of-transmission tone"),
            FieldSpec("voice_prompt", 5, "switch", "Voice / Audio Prompts"),
            FieldSpec("beep_gain", 6, "spin", "Tone Beep Gain", lo=0, hi=10),
            FieldSpec("boot_jingle", 7, "choice", "Boot Jingle", choices=("Off", "Chime", "Nokia", "Chirp", "GameBoy")),
            FieldSpec("audio_profile", 8, "choice", "Audio EQ Profile", choices=("Flat", "Clean", "Mid", "Boost", "Max")),
            FieldSpec("compander", 9, "choice", "Compander", choices=("Off", "RX+TX", "RX Only", "TX Only")),
            FieldSpec("af_filter", 10, "choice", "AF Filter", choices=("Standard", "Flat Data", "Bright")),
            FieldSpec("squelch_tail", 11, "choice", "Squelch Tail Elimination", choices=("Off", "55Hz STE", "120 Deg", "180 Deg")),
        ),
    ),
    DomainSpec(
        2, "keys", "Keys", "input-keyboard-symbolic", "/pref/keys.cfg",
        (
            FieldSpec("nav_layout", 1, "choice", "Navigation Layout", choices=("UV-K1", "UV-K5")),
            FieldSpec("auto_lock", 2, "choice", "Auto Keypad Lock", choices=("Off", "15s", "30s", "1 min", "2 min")),
            FieldSpec("f_key_timeout", 3, "choice", "F-Key Timeout", choices=("Toggle", "1s", "2s", "3s", "5s")),
            FieldSpec("fast_scroll", 4, "switch", "Fast Scroll", "Accelerate list navigation when holding Up/Down"),
            FieldSpec("hold_delay", 5, "choice", "Long-Press Delay", choices=("250ms", "350ms", "500ms", "750ms")),
            FieldSpec("repeat_rate", 6, "choice", "Key Repeat Rate", choices=("30ms (Turbo)", "50ms (Fast)", "80ms (Norm)", "120ms (Slow)")),
            FieldSpec("ptt_mode", 7, "choice", "PTT Mode", choices=("Momentary", "Toggle / Latch", "2x Press Latch")),
            FieldSpec("f_drawer", 8, "switch", "F-Shortcut Drawer", "Show slide-up shortcut badges when F is active"),
        ),
    ),
    DomainSpec(
        3, "system", "System", "preferences-system-symbolic", "/pref/system.cfg",
        (
            FieldSpec("owner", 12, "str", "Owner Callsign", "Up to 12 ASCII characters", length=12),
            FieldSpec("tag", 24, "str", "Device Tag", "Up to 8 ASCII characters", length=8),
            FieldSpec("custom_model", 32, "str", "Custom Model Label", "Up to 12 ASCII characters", length=12),
            FieldSpec("radio_id", 8, "u32", "Radio / DMR ID", lo=0, hi=16_777_215),
            FieldSpec("cpu_clock", 3, "choice", "MCU Clock", choices=("16 MHz", "24 MHz", "32 MHz", "48 MHz", "72 MHz")),
            FieldSpec("uart_baud", 2, "choice", "UART Baud Rate", choices=("115200", "38400", "230400", "460800", "921600", "1.5M")),
            FieldSpec("tx_lock", 4, "switch", "Global TX Lock (RX-Only)", "Hardware-wide transmit inhibit"),
            FieldSpec("tz_quarter", 7, "spin", "Timezone (15m steps + 48)", "48 = UTC+00:00", lo=0, hi=104),
        ),
    ),
    DomainSpec(
        4, "battery", "Battery", "battery-good-symbolic", "/pref/battery.cfg",
        (
            FieldSpec("battery_type", 1, "choice", "Battery Pack", choices=("1600 mAh", "2200 mAh", "3500 mAh", "1500 mAh (K1)", "2500 mAh (K1)", "External")),
            FieldSpec("power_profile", 3, "choice", "Power Profile", choices=("Power Save", "Balanced", "Performance")),
            FieldSpec("auto_power_off_min", 4, "choice", "Auto Power Off", choices=("Off", "15 Mins", "30 Mins", "1 Hour")),
            FieldSpec("charging_detect", 5, "switch", "Charge Detection", "Detect USB-C / cradle charging"),
            FieldSpec("calib_tweak_mv", 6, "i16", "Voltage Calibration Tweak (mV)", lo=-500, hi=500, step=10),
            FieldSpec("low_bat_warn_mv", 8, "u16", "Low Battery Warning (mV)", lo=5500, hi=8400, step=50),
            FieldSpec("low_bat_shut_mv", 10, "u16", "Low Battery Cutoff (mV)", lo=5000, hi=8000, step=50),
        ),
    ),
    DomainSpec(
        5, "apps", "Apps", "application-x-executable-symbolic", "/pref/apps.cfg",
        (
            FieldSpec("launcher_style", 1, "choice", "Home Launcher Style", choices=("Grid (3×2)", "Kinetic List")),
            FieldSpec("show_numbers", 2, "switch", "Show Key Badges (1..6)"),
            FieldSpec("show_labels", 3, "switch", "Show App Labels"),
            FieldSpec("startup_app", 4, "choice", "Startup App", choices=("Home Launcher", "Radio (VFO)", "Custom App")),
            FieldSpec("pager_policy", 6, "choice", "Pager Policy", choices=("Balanced", "Fast (1 KB Window)", "Max Concurrent")),
            FieldSpec("swap_policy", 7, "choice", "Swap Policy", choices=("Off", "SRAM LZSS", "Flash Suspend")),
            FieldSpec("daemon_budget_ms", 12, "spin", "Daemon Tick Budget (ms)", lo=2, hi=16),
            FieldSpec("hook_budget_ms", 13, "spin", "UI/VFO Hook Budget (ms)", lo=2, hi=32),
            FieldSpec("max_strikes", 14, "spin", "Crash-Loop Quarantine Strikes", lo=0, hi=3),
            FieldSpec("zone_b_cache_kb", 15, "spin", "Pager Cache Ceiling (KB)", lo=1, hi=4),
        ),
    ),
)


def read_field_from_bytes(buf: bytes, f: FieldSpec) -> Any:
    """Decode one FieldSpec value from raw `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        return buf[f.offset] if f.offset < len(buf) else 0
    if f.kind == "u32":
        return struct.unpack_from("<I", buf, f.offset)[0] if f.offset + 4 <= len(buf) else 0
    if f.kind == "i16":
        return struct.unpack_from("<h", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "u16":
        return struct.unpack_from("<H", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "str":
        raw = buf[f.offset : f.offset + f.length]
        return raw.split(b"\x00", 1)[0].decode("ascii", errors="ignore").rstrip(" ")
    return 0


def write_field_to_bytes(buf: bytearray, f: FieldSpec, value: Any) -> None:
    """Encode one FieldSpec value in-place into mutable `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        if f.offset < len(buf):
            buf[f.offset] = max(0, min(255, int(value)))
    elif f.kind == "u32":
        if f.offset + 4 <= len(buf):
            struct.pack_into("<I", buf, f.offset, max(0, int(value)))
    elif f.kind == "i16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<h", buf, f.offset, max(-32768, min(32767, int(value))))
    elif f.kind == "u16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<H", buf, f.offset, max(0, min(65535, int(value))))
    elif f.kind == "str":
        if f.offset + f.length <= len(buf):
            enc = str(value).encode("ascii", errors="ignore")[: f.length]
            buf[f.offset : f.offset + f.length] = enc.ljust(f.length, b"\x00")


def read_system_lang_path(raw_sys: bytes) -> str:
    """Extract the active `/user/lang/<code>.lng` path from raw `SystemConfig` bytes (empty if English)."""
    if len(raw_sys) < SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH or raw_sys[SYS_OFF_LANG_ACTIVE] == 0:
        return ""
    return (
        raw_sys[SYS_OFF_LANG_PATH : SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH]
        .split(b"\x00", 1)[0]
        .decode("ascii", errors="ignore")
    )


def patch_system_lang(raw_sys: bytes, *, active: bool, lang_path: str = "") -> bytes:
    """Return updated `SystemConfig` bytes with `lang_active` and `lang_path` patched."""
    buf = bytearray(raw_sys)
    if len(buf) < SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH:
        return bytes(buf)
    buf[SYS_OFF_LANG_ACTIVE] = 1 if active else 0
    if active and lang_path:
        enc = lang_path.encode("ascii", errors="ignore")[: SYS_LEN_LANG_PATH - 1].ljust(SYS_LEN_LANG_PATH, b"\x00")
    else:
        enc = bytes(SYS_LEN_LANG_PATH)
    buf[SYS_OFF_LANG_PATH : SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH] = enc
    return bytes(buf)
