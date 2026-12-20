"""Bit-exact Farad Boot Splash (.rle / .img / ANIM v1 .anm), KT v1 Melody (.ton), and /pref/*.cfg codecs."""

from __future__ import annotations

import struct
import zlib
from pathlib import Path
from typing import Any, Sequence

# ── Constants & Exact Firmware Struct Layouts ────────────────────────────────

SPLASH_W = 128
SPLASH_H = 64
SPLASH_RAW_LEN = (SPLASH_W * SPLASH_H) // 8  # 1024 bytes (8 pages x 128 cols)

ANIM_MAGIC = b"ANIM"
ANIM_VERSION = 1
ANIM_HEADER_STRUCT = struct.Struct("<4sBBHHBBI")  # 16 bytes
ANIM_CODEC_RAW = 0
ANIM_CODEC_PACKBITS = 1
ANIM_CODEC_XOR_PACKBITS = 2
ANIM_CODEC_LABELS = {
    ANIM_CODEC_RAW: "Raw",
    ANIM_CODEC_PACKBITS: "PackBits",
    ANIM_CODEC_XOR_PACKBITS: "XOR-PackBits",
}
ANIM_MAX_FRAMES = 64

DITHER_MODES: tuple[tuple[str, str], ...] = (
    ("bayer", "Ordered Bayer 4×4"),
    ("floyd", "Floyd-Steinberg"),
    ("threshold", "Hard Threshold"),
)
FIT_MODES: tuple[tuple[str, str], ...] = (
    ("contain", "Contain (Letterbox)"),
    ("cover", "Cover (Crop Fill)"),
    ("stretch", "Stretch to 128×64"),
)
SPLASH_FORMATS: tuple[tuple[str, str], ...] = (
    ("auto", "Auto (Smallest)"),
    ("rle", "PackBits RLE (.rle)"),
    ("img", "Raw VRAM (.img)"),
    ("anm", "ANIM v1 (.anm)"),
)

_BAYER_4X4: tuple[tuple[int, ...], ...] = (
    (0, 8, 2, 10),
    (12, 4, 14, 6),
    (3, 11, 1, 9),
    (15, 7, 13, 5),
)

DISPLAY_CFG_PATH = "/pref/display.cfg"
AUDIO_CFG_PATH = "/pref/audio.cfg"
SPLASH_DIR = "/user/splash"
JINGLE_DIR = "/user/jingles"
ROGER_DIR = "/user/rogers"

DISPLAY_CFG_VERSION = 5
AUDIO_CFG_VERSION = 4
_DISPLAY_STRUCT = struct.Struct("<16B32s12xI")  # 64 bytes
_AUDIO_STRUCT = struct.Struct("<12B32s32sI")  # 80 bytes

KT_MAGIC = b"KT"
KT_VERSION = 1
KT_TAG_NAME = 0x01
KT_MAX_NOTES = 32

SPLASH_ANIM_NAMES = (
    "None",
    "Dither Fill",
    "Invert Dissolve",
    "Curtain Wipe",
    "Center Reveal",
    "Slide Up",
)
SPLASH_DUR_NAMES = ("Skip", "0.5 s", "1.0 s", "2.0 s", "3.0 s")

# Exact ROM presets from src/firmware/src/boot/splash.rs
QUANSHENG_LOGO_RLE = bytes([
    0x81, 0x00, 0x81, 0x00, 0xEF, 0x00, 0x06, 0x80, 0x80, 0xC0, 0xE0, 0xE0, 0xF0, 0x70, 0x8D, 0x00,
    0x0C, 0x40, 0x70, 0x7C, 0x7E, 0x1F, 0xCF, 0xE7, 0xFB, 0x79, 0x3C, 0xDE, 0xCE, 0xE6, 0xFD, 0x70,
    0x10, 0xF0, 0xF0, 0xE0, 0x00, 0xC0, 0xF0, 0xF0, 0x70, 0x00, 0x00, 0xC0, 0xF0, 0xF0, 0x70, 0x10,
    0x80, 0xE0, 0xFD, 0xF0, 0xFE, 0x00, 0x00, 0xE0, 0xFD, 0xF0, 0x0E, 0x00, 0x80, 0xF0, 0xF0, 0x70,
    0x80, 0xE0, 0xE0, 0xF0, 0xF0, 0x30, 0x70, 0x70, 0x30, 0xC0, 0xFE, 0xF0, 0x02, 0x90, 0x80, 0x80,
    0xFE, 0xF0, 0x03, 0x90, 0xE0, 0xF0, 0xF0, 0xFC, 0x30, 0x00, 0xE0, 0xFD, 0xF0, 0x08, 0x00, 0xC0,
    0xF0, 0xF0, 0x70, 0x80, 0xC0, 0xE0, 0xE0, 0xFE, 0x70, 0x03, 0x30, 0x70, 0x70, 0x30, 0xDC, 0x00,
    0x02, 0x1F, 0x1F, 0x3F, 0xFE, 0x38, 0x04, 0x7C, 0x7E, 0x2F, 0x07, 0x01, 0xFE, 0x1F, 0x08, 0x19,
    0x18, 0x1C, 0x1E, 0x0F, 0x17, 0x1B, 0x1E, 0x1F, 0xFE, 0x07, 0xFE, 0x1F, 0x05, 0x00, 0x1C, 0x1F,
    0x1F, 0x07, 0x01, 0xFD, 0x1F, 0x15, 0x0F, 0x11, 0x18, 0x18, 0x19, 0x1B, 0x1B, 0x1F, 0x0F, 0x0F,
    0x18, 0x1E, 0x1F, 0x0F, 0x03, 0x03, 0x13, 0x1F, 0x1F, 0x0F, 0x13, 0x1C, 0xFE, 0x1F, 0xFE, 0x1B,
    0x05, 0x03, 0x1C, 0x1F, 0x1F, 0x07, 0x01, 0xFD, 0x1F, 0x02, 0x0F, 0x01, 0x0E, 0xFE, 0x1F, 0x01,
    0x1A, 0x1B, 0xFE, 0x1F, 0x00, 0x0F, 0x81, 0x00, 0x81, 0x00, 0x81, 0x00, 0xF0, 0x00,
])

MINI_KONG_LOGO_RLE = bytes([
    0x81, 0x00, 0xDB, 0x00, 0x0E, 0x80, 0x80, 0x40, 0xE0, 0x30, 0x50, 0xC8, 0xA8, 0x1C, 0x1C, 0x36,
    0xE6, 0x8A, 0x0A, 0x08, 0xFD, 0x05, 0x1C, 0x83, 0xC3, 0xF3, 0x7B, 0x5F, 0xA3, 0x7F, 0x73, 0x4B,
    0xE7, 0x7D, 0x3D, 0x95, 0x0D, 0x6C, 0x9A, 0x4A, 0x26, 0x96, 0x1C, 0x5C, 0xA8, 0x48, 0x50, 0x30,
    0xE0, 0x40, 0x80, 0x80, 0xB7, 0x00, 0x10, 0xC0, 0x70, 0x18, 0xEC, 0x82, 0xDB, 0x25, 0xD0, 0x2B,
    0x1F, 0x7A, 0x78, 0x9C, 0xFF, 0xE0, 0x3C, 0xFE, 0xFD, 0xFF, 0xFD, 0x7F, 0xF7, 0xFF, 0xFD, 0x7F,
    0xFD, 0xFF, 0x05, 0xFE, 0x3C, 0xE6, 0xE5, 0x06, 0x02, 0xFE, 0x03, 0x07, 0x00, 0x05, 0x1B, 0x02,
    0xEC, 0x18, 0x70, 0xC0, 0xD9, 0x00, 0x16, 0xE0, 0xE0, 0xC0, 0x80, 0xC0, 0xE0, 0xE0, 0x00, 0x00,
    0xE0, 0xE0, 0x00, 0x00, 0xE0, 0xE0, 0xC0, 0x80, 0xE0, 0xE0, 0x00, 0x00, 0xE0, 0xE0, 0xFE, 0x00,
    0x11, 0xFC, 0x07, 0xF1, 0x1C, 0x03, 0x00, 0x80, 0xC0, 0x60, 0x30, 0x30, 0x98, 0x5C, 0x0C, 0x24,
    0xFF, 0xFF, 0x00, 0xFE, 0xFF, 0x15, 0xF0, 0xE0, 0xC0, 0x06, 0x06, 0x0E, 0x0C, 0x0C, 0x48, 0x48,
    0x08, 0x08, 0x48, 0x48, 0x0C, 0x0C, 0x0E, 0x06, 0x06, 0xC0, 0xE0, 0xF0, 0xFE, 0xFF, 0x02, 0x00,
    0xFF, 0xFF, 0xFE, 0x00, 0xFD, 0x80, 0xFE, 0x00, 0x04, 0x03, 0x1C, 0xF1, 0x07, 0xFC, 0xFE, 0x00,
    0x1C, 0xE0, 0xE0, 0x80, 0xC0, 0xE0, 0x60, 0x00, 0xC0, 0xE0, 0x60, 0x20, 0x60, 0xE0, 0xC0, 0x00,
    0xE0, 0xE0, 0xC0, 0x80, 0xE0, 0xE0, 0x00, 0xC0, 0xE0, 0x60, 0x20, 0x20, 0x60, 0x40, 0xFB, 0x00,
    0x16, 0x07, 0x07, 0x00, 0x03, 0x00, 0x07, 0x07, 0x00, 0x00, 0x07, 0x07, 0x00, 0x00, 0x07, 0x07,
    0x00, 0x01, 0x07, 0x07, 0x00, 0x00, 0x07, 0x07, 0xFE, 0x00, 0x11, 0x1F, 0xF0, 0x87, 0x3F, 0xFB,
    0xA9, 0x55, 0x43, 0x40, 0x49, 0x65, 0x52, 0x00, 0x80, 0xC9, 0x7F, 0x7F, 0xFC, 0xFE, 0xFF, 0x01,
    0xC3, 0x41, 0xEF, 0x40, 0x01, 0x41, 0xC3, 0xFE, 0xFF, 0x11, 0xFC, 0x7F, 0x1F, 0x00, 0x00, 0x10,
    0xB9, 0x6B, 0x5F, 0xA3, 0x2B, 0xD6, 0xC6, 0xEC, 0x3C, 0x87, 0xF0, 0x1F, 0xFE, 0x00, 0x1C, 0x07,
    0x07, 0x01, 0x03, 0x07, 0x06, 0x00, 0x03, 0x07, 0x06, 0x04, 0x06, 0x07, 0x03, 0x00, 0x07, 0x07,
    0x00, 0x01, 0x07, 0x07, 0x00, 0x03, 0x07, 0x06, 0x04, 0x05, 0x07, 0x03, 0xDF, 0x00, 0x17, 0x03,
    0x06, 0x1C, 0x13, 0x66, 0xFC, 0x98, 0x30, 0x60, 0xE0, 0xC0, 0x80, 0x00, 0x01, 0x03, 0x3F, 0x7F,
    0xFF, 0xFF, 0xFE, 0xFC, 0xF8, 0xF0, 0xF0, 0xF5, 0xE0, 0x17, 0xF0, 0xF0, 0xF8, 0xFC, 0xFE, 0xFF,
    0x7F, 0x3F, 0x1F, 0x80, 0x60, 0xD8, 0x96, 0x93, 0xFB, 0x66, 0x31, 0x9E, 0xCD, 0x66, 0x13, 0x1C,
    0x06, 0x03, 0xB6, 0x00, 0x2D, 0x01, 0x03, 0x06, 0x04, 0x01, 0x0B, 0x0F, 0x1E, 0x17, 0x3F, 0x2E,
    0x2D, 0x1B, 0x59, 0x5D, 0x7A, 0xFA, 0xF9, 0xBC, 0xBA, 0xB1, 0xB1, 0xBC, 0xB2, 0xB1, 0xB5, 0xBA,
    0xB9, 0xF9, 0xFC, 0x5F, 0x58, 0x58, 0x08, 0x2C, 0x2C, 0x36, 0x17, 0x1F, 0x0B, 0x0B, 0x01, 0x04,
    0x06, 0x03, 0x01, 0x81, 0x00, 0xD6, 0x00,
])


# ── ST7565 128x64 Pixel & PackBits RLE Codec ─────────────────────────────────

def get_pixel(raw: bytes | bytearray, x: int, y: int) -> bool:
    if not (0 <= x < SPLASH_W and 0 <= y < SPLASH_H):
        return False
    return bool((raw[(y >> 3) * SPLASH_W + x] >> (y & 7)) & 1)


def set_pixel(raw: bytearray, x: int, y: int, on: bool) -> None:
    if not (0 <= x < SPLASH_W and 0 <= y < SPLASH_H):
        return
    idx = (y >> 3) * SPLASH_W + x
    mask = 1 << (y & 7)
    if on:
        raw[idx] |= mask
    else:
        raw[idx] &= ~mask


def invert_raw(raw: bytes | bytearray) -> bytearray:
    return bytearray(b ^ 0xFF for b in raw[:SPLASH_RAW_LEN])


def flip_h_raw(raw: bytes | bytearray) -> bytearray:
    out = bytearray(SPLASH_RAW_LEN)
    for p in range(8):
        base = p * SPLASH_W
        for x in range(SPLASH_W):
            out[base + (SPLASH_W - 1 - x)] = raw[base + x]
    return out


def flip_v_raw(raw: bytes | bytearray) -> bytearray:
    out = bytearray(SPLASH_RAW_LEN)
    for y in range(SPLASH_H):
        dst_y = SPLASH_H - 1 - y
        for x in range(SPLASH_W):
            if get_pixel(raw, x, y):
                set_pixel(out, x, dst_y, True)
    return out


def shift_raw(raw: bytes | bytearray, dx: int, dy: int) -> bytearray:
    out = bytearray(SPLASH_RAW_LEN)
    for y in range(SPLASH_H):
        ny = y + dy
        if not (0 <= ny < SPLASH_H):
            continue
        for x in range(SPLASH_W):
            nx = x + dx
            if 0 <= nx < SPLASH_W and get_pixel(raw, x, y):
                set_pixel(out, nx, ny, True)
    return out


def is_anim_blob(data: bytes | bytearray) -> bool:
    return len(data) >= ANIM_HEADER_STRUCT.size and bytes(data[:4]) == ANIM_MAGIC and data[4] == ANIM_VERSION


def encode_anim(
    frames: Sequence[bytes | bytearray],
    *,
    frame_ms: int = 80,
    codec: str = "auto",
    loop: bool = True,
) -> tuple[bytes, int]:
    """Encode 1..N 1024-byte ST7565 frames into Farad `ANIM` v1 format. Returns `(blob, codec_id)`."""
    if not frames:
        raise ValueError("ANIM requires at least one frame")
    norm = [bytes(f[:SPLASH_RAW_LEN]).ljust(SPLASH_RAW_LEN, b"\x00") for f in frames[:ANIM_MAX_FRAMES]]
    ms = max(30, min(1000, int(frame_ms)))
    flags = 1 if loop else 0

    def _build(cid: int) -> bytes:
        hdr = ANIM_HEADER_STRUCT.pack(ANIM_MAGIC, ANIM_VERSION, cid, len(norm), ms, SPLASH_W, SPLASH_H, flags)
        if cid == ANIM_CODEC_RAW:
            return hdr + b"".join(norm)
        out = bytearray(hdr)
        prev: bytes | None = None
        for fr in norm:
            src = bytes(a ^ b for a, b in zip(fr, prev)) if (cid == ANIM_CODEC_XOR_PACKBITS and prev is not None) else fr
            comp = packbits_compress(src)
            out.extend(struct.pack("<H", len(comp)))
            out.extend(comp)
            prev = fr
        return bytes(out)

    if codec == "raw":
        return _build(ANIM_CODEC_RAW), ANIM_CODEC_RAW
    if codec == "packbits":
        return _build(ANIM_CODEC_PACKBITS), ANIM_CODEC_PACKBITS
    if codec == "xor-packbits":
        return _build(ANIM_CODEC_XOR_PACKBITS), ANIM_CODEC_XOR_PACKBITS

    cands = [(_build(c), c) for c in (ANIM_CODEC_RAW, ANIM_CODEC_PACKBITS, ANIM_CODEC_XOR_PACKBITS)]
    return min(cands, key=lambda item: len(item[0]))


def decode_anim(data: bytes | bytearray) -> dict[str, Any]:
    """Decode a Farad `ANIM` v1 binary into frames + timing metadata."""
    if not is_anim_blob(data):
        raise ValueError("Invalid ANIM v1 header")
    _magic, _ver, cid, count, frame_ms, w, h, flags = ANIM_HEADER_STRUCT.unpack_from(data, 0)
    if cid not in ANIM_CODEC_LABELS or count < 1:
        raise ValueError(f"Unsupported ANIM codec/count ({cid}, {count})")
    pos = ANIM_HEADER_STRUCT.size
    frames: list[bytearray] = []
    prev = bytearray(SPLASH_RAW_LEN)
    for _ in range(min(count, ANIM_MAX_FRAMES)):
        if cid == ANIM_CODEC_RAW:
            if pos + SPLASH_RAW_LEN > len(data):
                break
            cur = bytearray(data[pos : pos + SPLASH_RAW_LEN])
            pos += SPLASH_RAW_LEN
        else:
            if pos + 2 > len(data):
                break
            flen = struct.unpack_from("<H", data, pos)[0]
            pos += 2
            if pos + flen > len(data):
                break
            dec = packbits_decompress(data[pos : pos + flen])
            pos += flen
            if cid == ANIM_CODEC_XOR_PACKBITS and frames:
                cur = bytearray(a ^ b for a, b in zip(prev, dec))
            else:
                cur = dec
        frames.append(cur)
        prev = cur
    if not frames:
        frames = [bytearray(SPLASH_RAW_LEN)]
    return {
        "format": "anm",
        "codec": cid,
        "frame_ms": max(30, min(1000, int(frame_ms))),
        "loop": bool(flags & 1),
        "width": w,
        "height": h,
        "frames": frames,
    }


def decode_splash_blob(data: bytes | bytearray) -> dict[str, Any]:
    """Universally decode `.rle`, raw `.img`, or `ANIM` v1 `.anm` bytes into normalized frame state."""
    if is_anim_blob(data):
        return decode_anim(data)
    fmt = "img" if len(data) == SPLASH_RAW_LEN else "rle"
    return {
        "format": fmt,
        "codec": ANIM_CODEC_RAW if fmt == "img" else ANIM_CODEC_PACKBITS,
        "frame_ms": 80,
        "loop": True,
        "width": SPLASH_W,
        "height": SPLASH_H,
        "frames": [packbits_decompress(data)],
    }


def encode_splash_blob(
    frames: Sequence[bytes | bytearray],
    *,
    fmt: str = "auto",
    frame_ms: int = 80,
    loop: bool = True,
) -> tuple[bytes, str, str]:
    """Encode 1..N frames into `(blob, ext, summary_label)` using the selected format."""
    if not frames:
        frames = [bytearray(SPLASH_RAW_LEN)]
    multi = len(frames) > 1
    chosen = ("anm" if multi else "rle") if fmt == "auto" else fmt
    if chosen == "anm":
        blob, cid = encode_anim(frames, frame_ms=frame_ms, codec="auto", loop=loop)
        cname = ANIM_CODEC_LABELS.get(cid, "ANIM")
        return blob, ".anm", f"{len(blob):,} B · {len(frames)}f {cname}"
    raw0 = bytes(frames[0][:SPLASH_RAW_LEN]).ljust(SPLASH_RAW_LEN, b"\x00")
    if chosen == "img":
        return raw0, ".img", f"{len(raw0):,} B · Raw VRAM"
    rle = packbits_compress(raw0)
    if fmt == "auto" and len(rle) >= SPLASH_RAW_LEN:
        return raw0, ".img", f"{len(raw0):,} B · Raw VRAM"
    pct = int(round(len(rle) * 100.0 / SPLASH_RAW_LEN))
    return rle, ".rle", f"{len(rle):,} B · RLE ({pct}%)"


def apply_boot_transition(raw: bytes | bytearray, anim_id: int, step: int, total_steps: int = 16) -> bytearray:
    """Preview firmware boot splash transition (`0=None, 1=Dither Fill, 2=Invert Dissolve, 3=Curtain Wipe`)."""
    src = bytes(raw[:SPLASH_RAW_LEN]).ljust(SPLASH_RAW_LEN, b"\x00")
    if anim_id == 0 or step >= total_steps:
        return bytearray(src)
    out = bytearray(SPLASH_RAW_LEN)
    thresh = max(0, min(16, step))
    if anim_id == 1:  # Bayer 4x4 Dither Fill
        for y in range(SPLASH_H):
            row = _BAYER_4X4[y & 3]
            for x in range(SPLASH_W):
                if row[x & 3] < thresh and get_pixel(src, x, y):
                    set_pixel(out, x, y, True)
        return out
    if anim_id == 2:  # Invert Dissolve
        for y in range(SPLASH_H):
            row = _BAYER_4X4[y & 3]
            for x in range(SPLASH_W):
                px = get_pixel(src, x, y)
                set_pixel(out, x, y, px if row[x & 3] < thresh else (not px))
        return out
    if anim_id == 3:  # Center-out Curtain Wipe
        half = (SPLASH_W * thresh) // (total_steps * 2)
        x0 = max(0, 64 - half)
        x1 = min(SPLASH_W, 64 + half)
        for p in range(8):
            base = p * SPLASH_W
            out[base + x0 : base + x1] = src[base + x0 : base + x1]
        return out
    return bytearray(src)


def packbits_compress(raw: bytes | bytearray) -> bytes:
    """Standard Apple/TIFF PackBits byte-run RLE matching `utils::codec::packbits_decompress_clamped`."""
    data = bytes(raw[:SPLASH_RAW_LEN])
    out = bytearray()
    i = 0
    n = len(data)
    while i < n:
        run = 1
        while i + run < n and data[i + run] == data[i] and run < 128:
            run += 1
        if run >= 3:
            out.append((257 - run) & 0xFF)
            out.append(data[i])
            i += run
        else:
            lit_start = i
            while i < n and (i - lit_start) < 128:
                if i + 2 < n and data[i] == data[i + 1] == data[i + 2]:
                    break
                i += 1
            lit_len = i - lit_start
            if lit_len > 0:
                out.append(lit_len - 1)
                out.extend(data[lit_start:i])
    return bytes(out)


def packbits_decompress(data: bytes | bytearray) -> bytearray:
    """Decode PackBits RLE (or raw 1024 B `.img`) into a 1024-byte ST7565 buffer."""
    if len(data) == SPLASH_RAW_LEN:
        return bytearray(data)
    out = bytearray()
    i = 0
    n = len(data)
    while i < n and len(out) < SPLASH_RAW_LEN:
        hdr = data[i]
        i += 1
        if hdr <= 127:
            cnt = hdr + 1
            out.extend(data[i : i + cnt])
            i += cnt
        elif hdr >= 129:
            cnt = 257 - hdr
            if i < n:
                out.extend([data[i]] * cnt)
                i += 1
    if len(out) < SPLASH_RAW_LEN:
        out.extend(b"\x00" * (SPLASH_RAW_LEN - len(out)))
    return out[:SPLASH_RAW_LEN]


def flood_fill(raw: bytearray, sx: int, sy: int, fill_on: bool) -> None:
    if not (0 <= sx < SPLASH_W and 0 <= sy < SPLASH_H):
        return
    target = get_pixel(raw, sx, sy)
    if target == fill_on:
        return
    stack = [(sx, sy)]
    while stack:
        x, y = stack.pop()
        if not (0 <= x < SPLASH_W and 0 <= y < SPLASH_H):
            continue
        if get_pixel(raw, x, y) != target:
            continue
        set_pixel(raw, x, y, fill_on)
        stack.extend(((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)))


def draw_line(raw: bytearray, x0: int, y0: int, x1: int, y1: int, on: bool, brush: int = 1) -> None:
    dx = abs(x1 - x0)
    dy = -abs(y1 - y0)
    sx = 1 if x0 < x1 else -1
    sy = 1 if y0 < y1 else -1
    err = dx + dy
    x, y = x0, y0
    while True:
        for oy in range(brush):
            for ox in range(brush):
                set_pixel(raw, x + ox, y + oy, on)
        if x == x1 and y == y1:
            break
        e2 = 2 * err
        if e2 >= dy:
            err += dy
            x += sx
        if e2 <= dx:
            err += dx
            y += sy


def draw_rect(raw: bytearray, x0: int, y0: int, x1: int, y1: int, on: bool, filled: bool = False) -> None:
    xa, xb = min(x0, x1), max(x0, x1)
    ya, yb = min(y0, y1), max(y0, y1)
    if filled:
        for y in range(ya, yb + 1):
            for x in range(xa, xb + 1):
                set_pixel(raw, x, y, on)
    else:
        for x in range(xa, xb + 1):
            set_pixel(raw, x, ya, on)
            set_pixel(raw, x, yb, on)
        for y in range(ya, yb + 1):
            set_pixel(raw, xa, y, on)
            set_pixel(raw, xb, y, on)


# Crisp 5x7 uppercase/digits bitmap font for procedural Callsign / Banner generation
_FONT_5X7: dict[str, tuple[int, ...]] = {
    " ": (0x00, 0x00, 0x00, 0x00, 0x00),
    "-": (0x08, 0x08, 0x08, 0x08, 0x08),
    ".": (0x00, 0x60, 0x60, 0x00, 0x00),
    "/": (0x20, 0x10, 0x08, 0x04, 0x02),
    ":": (0x00, 0x36, 0x36, 0x00, 0x00),
    "0": (0x3E, 0x51, 0x49, 0x45, 0x3E),
    "1": (0x00, 0x42, 0x7F, 0x40, 0x00),
    "2": (0x42, 0x61, 0x51, 0x49, 0x46),
    "3": (0x21, 0x41, 0x45, 0x4B, 0x31),
    "4": (0x18, 0x14, 0x12, 0x7F, 0x10),
    "5": (0x27, 0x45, 0x45, 0x45, 0x39),
    "6": (0x3C, 0x4A, 0x49, 0x49, 0x30),
    "7": (0x01, 0x71, 0x09, 0x05, 0x03),
    "8": (0x36, 0x49, 0x49, 0x49, 0x36),
    "9": (0x06, 0x49, 0x49, 0x29, 0x1E),
    "A": (0x7E, 0x11, 0x11, 0x11, 0x7E),
    "B": (0x7F, 0x49, 0x49, 0x49, 0x36),
    "C": (0x3E, 0x41, 0x41, 0x41, 0x22),
    "D": (0x7F, 0x41, 0x41, 0x22, 0x1C),
    "E": (0x7F, 0x49, 0x49, 0x49, 0x41),
    "F": (0x7F, 0x09, 0x09, 0x09, 0x01),
    "G": (0x3E, 0x41, 0x49, 0x49, 0x7A),
    "H": (0x7F, 0x08, 0x08, 0x08, 0x7F),
    "I": (0x00, 0x41, 0x7F, 0x41, 0x00),
    "J": (0x20, 0x40, 0x41, 0x3F, 0x01),
    "K": (0x7F, 0x08, 0x14, 0x22, 0x41),
    "L": (0x7F, 0x40, 0x40, 0x40, 0x40),
    "M": (0x7F, 0x02, 0x0C, 0x02, 0x7F),
    "N": (0x7F, 0x04, 0x08, 0x10, 0x7F),
    "O": (0x3E, 0x41, 0x41, 0x41, 0x3E),
    "P": (0x7F, 0x09, 0x09, 0x09, 0x06),
    "Q": (0x3E, 0x41, 0x51, 0x21, 0x5E),
    "R": (0x7F, 0x09, 0x19, 0x29, 0x46),
    "S": (0x46, 0x49, 0x49, 0x49, 0x31),
    "T": (0x01, 0x01, 0x7F, 0x01, 0x01),
    "U": (0x3F, 0x40, 0x40, 0x40, 0x3F),
    "V": (0x1F, 0x20, 0x40, 0x20, 0x1F),
    "W": (0x3F, 0x40, 0x38, 0x40, 0x3F),
    "X": (0x63, 0x14, 0x08, 0x14, 0x63),
    "Y": (0x07, 0x08, 0x70, 0x08, 0x07),
    "Z": (0x61, 0x51, 0x49, 0x45, 0x43),
}


def _draw_text(raw: bytearray, text: str, cx: int, y: int, scale: int = 1, on: bool = True) -> None:
    s = text.upper()
    char_w = 6 * scale
    total_w = max(0, len(s) * char_w - scale)
    x0 = cx - total_w // 2
    for ci, ch in enumerate(s):
        cols = _FONT_5X7.get(ch, _FONT_5X7[" "])
        gx = x0 + ci * char_w
        for col_i, bits in enumerate(cols):
            for row_i in range(7):
                if (bits >> row_i) & 1:
                    for sy in range(scale):
                        for sx in range(scale):
                            set_pixel(raw, gx + col_i * scale + sx, y + row_i * scale + sy, on)


def render_text_banner(title: str, subtitle: str = "FARAD", *, border: bool = True) -> bytearray:
    """Render a crisp 128x64 callsign / boot banner directly into ST7565 VRAM."""
    raw = bytearray(SPLASH_RAW_LEN)
    if border:
        draw_rect(raw, 2, 2, 125, 61, True, filled=False)
        draw_rect(raw, 4, 4, 123, 59, True, filled=False)
    t = (title or "KERN").strip()[:10]
    scale = 2 if len(t) <= 9 else 1
    ty = 16 if subtitle else 25
    _draw_text(raw, t, 64, ty, scale=scale, on=True)
    if subtitle:
        draw_line(raw, 16, 36, 111, 36, True)
        _draw_text(raw, subtitle.strip()[:18], 64, 43, scale=1, on=True)
    return raw


def _pil_frame_to_st7565(
    pil_img: Any,
    *,
    threshold: int = 128,
    dither: str = "bayer",
    fit: str = "contain",
    invert: bool = False,
) -> bytearray:
    """Quantize a single PIL Image into a 128x64 ST7565 VRAM buffer."""
    from PIL import Image, ImageOps

    # Composite transparent images onto white so dark ink maps cleanly
    if pil_img.mode in ("RGBA", "LA") or (pil_img.mode == "P" and "transparency" in pil_img.info):
        rgba = pil_img.convert("RGBA")
        bg = Image.new("RGBA", rgba.size, (255, 255, 255, 255))
        gray = Image.alpha_composite(bg, rgba).convert("L")
    else:
        gray = pil_img.convert("L")

    if fit == "cover":
        canvas = ImageOps.fit(gray, (SPLASH_W, SPLASH_H), Image.Resampling.LANCZOS)
    elif fit == "stretch":
        canvas = gray.resize((SPLASH_W, SPLASH_H), Image.Resampling.LANCZOS)
    else:
        fitted = ImageOps.contain(gray, (SPLASH_W, SPLASH_H), Image.Resampling.LANCZOS)
        canvas = Image.new("L", (SPLASH_W, SPLASH_H), 255)
        canvas.paste(fitted, ((SPLASH_W - fitted.width) // 2, (SPLASH_H - fitted.height) // 2))

    raw = bytearray(SPLASH_RAW_LEN)
    px_data = list(canvas.getdata())
    if dither == "floyd":
        buf = [float(v) for v in px_data]
        for y in range(SPLASH_H):
            row_off = y * SPLASH_W
            for x in range(SPLASH_W):
                i = row_off + x
                old = buf[i]
                new = 0.0 if old < threshold else 255.0
                err = old - new
                if (new == 0.0) ^ invert:
                    set_pixel(raw, x, y, True)
                if x + 1 < SPLASH_W:
                    buf[i + 1] += err * (7.0 / 16.0)
                if y + 1 < SPLASH_H:
                    ni = i + SPLASH_W
                    if x > 0:
                        buf[ni - 1] += err * (3.0 / 16.0)
                    buf[ni] += err * (5.0 / 16.0)
                    if x + 1 < SPLASH_W:
                        buf[ni + 1] += err * (1.0 / 16.0)
    elif dither == "bayer":
        bias = threshold - 128
        for y in range(SPLASH_H):
            brow = _BAYER_4X4[y & 3]
            row_off = y * SPLASH_W
            for x in range(SPLASH_W):
                t = max(1, min(254, brow[x & 3] * 16 + 8 + bias))
                if (px_data[row_off + x] < t) ^ invert:
                    set_pixel(raw, x, y, True)
    else:
        for y in range(SPLASH_H):
            row_off = y * SPLASH_W
            for x in range(SPLASH_W):
                if (px_data[row_off + x] < threshold) ^ invert:
                    set_pixel(raw, x, y, True)
    return raw


def image_to_st7565(
    path: Path | str,
    *,
    threshold: int = 128,
    dither: bool | str = "bayer",
    fit: str = "contain",
    invert: bool = False,
) -> bytearray:
    """Convert any PNG/JPG/BMP/WebP/GIF first frame into a 128x64 ST7565 buffer."""
    from PIL import Image

    mode = ("floyd" if dither else "threshold") if isinstance(dither, bool) else str(dither)
    with Image.open(path) as img:
        return _pil_frame_to_st7565(img, threshold=threshold, dither=mode, fit=fit, invert=invert)


def import_media_frames(
    path: Path | str,
    *,
    threshold: int = 128,
    dither: str = "bayer",
    fit: str = "contain",
    invert: bool = False,
    max_frames: int = ANIM_MAX_FRAMES,
) -> dict[str, Any]:
    """Import static images, animated GIF/WebP/APNG, or native `.rle`/`.img`/`.anm` files."""
    p = Path(path)
    ext = p.suffix.lower()
    if ext in (".rle", ".img", ".anm"):
        return decode_splash_blob(p.read_bytes())

    from PIL import Image, ImageSequence

    frames: list[bytearray] = []
    durations: list[int] = []
    with Image.open(p) as img:
        for idx, frame in enumerate(ImageSequence.Iterator(img)):
            if idx >= max_frames:
                break
            dur = int(frame.info.get("duration", img.info.get("duration", 80)) or 80)
            durations.append(dur)
            frames.append(_pil_frame_to_st7565(frame.copy(), threshold=threshold, dither=dither, fit=fit, invert=invert))
    if not frames:
        frames = [bytearray(SPLASH_RAW_LEN)]
    avg_ms = max(30, min(1000, int(round(sum(durations) / max(1, len(durations)))))) if durations else 80
    return {
        "format": "anm" if len(frames) > 1 else "rle",
        "codec": ANIM_CODEC_XOR_PACKBITS if len(frames) > 1 else ANIM_CODEC_PACKBITS,
        "frame_ms": avg_ms,
        "loop": True,
        "width": SPLASH_W,
        "height": SPLASH_H,
        "frames": frames,
    }


def export_splash_png(raw: bytes | bytearray, dest: Path | str, *, scale: int = 4) -> Path:
    """Export a 128x64 ST7565 frame as a crisp scaled PNG image."""
    from PIL import Image

    out_path = Path(dest)
    im = Image.new("1", (SPLASH_W, SPLASH_H), 1)
    px = im.load()
    for y in range(SPLASH_H):
        for x in range(SPLASH_W):
            if get_pixel(raw, x, y):
                px[x, y] = 0
    if scale > 1:
        im = im.resize((SPLASH_W * scale, SPLASH_H * scale), Image.Resampling.NEAREST)
    im.save(out_path, format="PNG")
    return out_path


# ── KT v1 Melody Codec (.ton) ────────────────────────────────────────────────

def encode_kt_ton(notes: Sequence[tuple[int, int]], name: str = "") -> bytes:
    """Encode `(freq_hz, duration_ms)` pairs into Farad's binary KT v1 `.ton` format."""
    clipped = [(max(0, min(20000, int(f))), max(5, min(5000, int(d)))) for f, d in list(notes)[:KT_MAX_NOTES]]
    out = bytearray(KT_MAGIC)
    out.append(KT_VERSION)
    out.append(len(clipped))
    for freq_hz, dur_ms in clipped:
        out.extend(struct.pack(">HH", freq_hz, dur_ms))
    clean_name = name.strip().encode("utf-8")[:24]
    if clean_name:
        out.append(KT_TAG_NAME)
        out.append(len(clean_name))
        out.extend(clean_name)
    return bytes(out)


def decode_kt_ton(data: bytes | bytearray) -> tuple[str, list[tuple[int, int]]]:
    """Decode Farad KT v1 `.ton` bytes into `(display_name, [(freq_hz, duration_ms), ...])`."""
    if len(data) < 4 or data[0:2] != KT_MAGIC or data[2] != KT_VERSION:
        raise ValueError("Invalid KT v1 melody header")
    count = min(int(data[3]), (len(data) - 4) // 4)
    notes: list[tuple[int, int]] = []
    pos = 4
    for _ in range(count):
        freq, dur = struct.unpack_from(">HH", data, pos)
        notes.append((freq, dur))
        pos += 4
    name = ""
    while pos + 2 <= len(data):
        tag = data[pos]
        tlen = data[pos + 1]
        pos += 2
        if pos + tlen > len(data):
            break
        if tag == KT_TAG_NAME:
            name = bytes(data[pos : pos + tlen]).decode("utf-8", errors="replace")
        pos += tlen
    return name, notes


# ── Curated Built-In Media Presets ───────────────────────────────────────────

BUILTIN_SPLASH_PRESETS: tuple[tuple[str, str, bytes], ...] = (
    ("01_quansheng.rle", "Quansheng Stock", QUANSHENG_LOGO_RLE),
    ("02_minikong.rle", "Mini-Kong", MINI_KONG_LOGO_RLE),
    ("03_kern_os.rle", "Kern Microkernel", packbits_compress(render_text_banner("KERN", "MICROKERNEL OS"))),
    ("04_radio_lab.rle", "Ham Radio Lab", packbits_compress(render_text_banner("QRV", "145.500 / 433.500"))),
)

BUILTIN_JINGLE_PRESETS: tuple[tuple[str, str, tuple[tuple[int, int], ...]], ...] = (
    ("01_chime.ton", "Chime", ((523, 90), (659, 90), (784, 90), (1046, 280))),
    (
        "02_nokia.ton",
        "Nokia",
        (
            (1318, 140), (1175, 140), (740, 160), (830, 180),
            (1109, 140), (988, 140), (587, 160), (659, 180),
            (988, 140), (880, 140), (554, 160), (659, 160), (880, 360),
        ),
    ),
    ("03_chirp.ton", "Chirp", ((900, 45), (0, 25), (1500, 70))),
    ("04_gameboy.ton", "GameBoy", ((1046, 25), (0, 15), (2093, 380))),
    ("05_starlight.ton", "Starlight", ((659, 75), (988, 75), (1318, 85), (1568, 220))),
    ("06_cyber.ton", "Cyber", ((440, 50), (880, 50), (659, 50), (1318, 160))),
)

BUILTIN_ROGER_PRESETS: tuple[tuple[str, str, tuple[tuple[int, int], ...]], ...] = (
    ("01_classic.ton", "Classic", ((500, 60), (700, 60))),
    ("02_tiny.ton", "Tiny", ((1250, 20), (0, 10), (1500, 20))),
    ("03_quindar.ton", "NASA Quindar", ((2475, 250),)),
    ("04_apollo.ton", "Apollo", ((1540, 60), (1310, 60))),
    ("05_morse_k.ton", "Morse K", ((800, 140), (0, 50), (800, 50), (0, 50), (800, 140))),
    ("06_chirper.ton", "Chirper", ((910, 40), (0, 20), (910, 40), (0, 20), (910, 60))),
    ("07_upstep.ton", "Up-Step", ((430, 60), (870, 60), (1740, 60))),
)

NOTE_FREQS_HZ: tuple[tuple[str, int], ...] = (
    ("Rest", 0),
    ("C4", 262), ("D4", 294), ("E4", 330), ("F4", 349), ("G4", 392), ("A4", 440), ("B4", 494),
    ("C5", 523), ("D5", 587), ("E5", 659), ("F5", 698), ("G5", 784), ("A5", 880), ("B5", 988),
    ("C6", 1046), ("D6", 1175), ("E6", 1318), ("G6", 1568), ("C7", 2093), ("2475", 2475),
)


# ── /pref/display.cfg & /pref/audio.cfg Binary Patchers (IEEE CRC-32) ────────

def _crc32_le(payload: bytes) -> int:
    return zlib.crc32(payload) & 0xFFFFFFFF


def _read_cstr(raw: bytes) -> str:
    nul = raw.find(0)
    return (raw[:nul] if nul >= 0 else raw).decode("ascii", errors="replace")


def _encode_cstr(text: str, width: int) -> bytes:
    b = text.encode("ascii", errors="ignore")[: width - 1]
    return b + b"\x00" * (width - len(b))


def default_display_cfg_bytes() -> bytes:
    body = _DISPLAY_STRUCT.pack(
        DISPLAY_CFG_VERSION, 1, 10, 0, 50, 0, 1, 1, 2, 1, 2, 1, 0, 7, 4, 0,
        _encode_cstr("/user/splash/01_quansheng.rle", 32),
        0,
    )[:-4]
    return body + struct.pack("<I", _crc32_le(body))


def parse_display_cfg(data: bytes | None) -> dict[str, Any]:
    raw = data if (data and len(data) == _DISPLAY_STRUCT.size and data[0] == DISPLAY_CFG_VERSION) else default_display_cfg_bytes()
    vals = _DISPLAY_STRUCT.unpack(raw)
    return {
        "version": vals[0],
        "backlight_mode": vals[1],
        "backlight_max": vals[2],
        "backlight_min": vals[3],
        "contrast": vals[4],
        "inverted": vals[5],
        "boot_splash_anim": vals[6],
        "boot_splash_mode": vals[7],
        "boot_splash_duration": vals[8],
        "shading_mode": vals[9],
        "ui_animations": vals[10],
        "refresh_rate": vals[11],
        "backlight_color": vals[12],
        "backlight_r": vals[13],
        "backlight_g": vals[14],
        "backlight_b": vals[15],
        "splash_path": _read_cstr(vals[16]),
    }


def patch_display_cfg(data: bytes | None, **updates: Any) -> bytes:
    cfg = parse_display_cfg(data)
    cfg.update({k: v for k, v in updates.items() if k in cfg})
    body = _DISPLAY_STRUCT.pack(
        DISPLAY_CFG_VERSION,
        int(cfg["backlight_mode"]),
        int(cfg["backlight_max"]),
        int(cfg["backlight_min"]),
        int(cfg["contrast"]),
        int(cfg["inverted"]),
        int(cfg["boot_splash_anim"]),
        int(cfg["boot_splash_mode"]),
        int(cfg["boot_splash_duration"]),
        int(cfg["shading_mode"]),
        int(cfg["ui_animations"]),
        int(cfg["refresh_rate"]),
        int(cfg["backlight_color"]),
        int(cfg["backlight_r"]),
        int(cfg["backlight_g"]),
        int(cfg["backlight_b"]),
        _encode_cstr(str(cfg["splash_path"]), 32),
        0,
    )[:-4]
    return body + struct.pack("<I", _crc32_le(body))


def default_audio_cfg_bytes() -> bytes:
    body = _AUDIO_STRUCT.pack(
        AUDIO_CFG_VERSION, 5, 1, 20, 0, 1, 5, 1, 0, 0, 0, 1,
        _encode_cstr("/user/rogers/01_classic.ton", 32),
        _encode_cstr("/user/jingles/01_chime.ton", 32),
        0,
    )[:-4]
    return body + struct.pack("<I", _crc32_le(body))


def parse_audio_cfg(data: bytes | None) -> dict[str, Any]:
    raw = data if (data and len(data) == _AUDIO_STRUCT.size and data[0] == AUDIO_CFG_VERSION) else default_audio_cfg_bytes()
    vals = _AUDIO_STRUCT.unpack(raw)
    return {
        "version": vals[0],
        "volume": vals[1],
        "key_beep": vals[2],
        "mic_gain": vals[3],
        "roger_beep": vals[4],
        "voice_prompt": vals[5],
        "beep_gain": vals[6],
        "boot_jingle": vals[7],
        "audio_profile": vals[8],
        "compander": vals[9],
        "af_filter": vals[10],
        "squelch_tail": vals[11],
        "roger_path": _read_cstr(vals[12]),
        "jingle_path": _read_cstr(vals[13]),
    }


def patch_audio_cfg(data: bytes | None, **updates: Any) -> bytes:
    cfg = parse_audio_cfg(data)
    cfg.update({k: v for k, v in updates.items() if k in cfg})
    body = _AUDIO_STRUCT.pack(
        AUDIO_CFG_VERSION,
        int(cfg["volume"]),
        int(cfg["key_beep"]),
        int(cfg["mic_gain"]),
        int(cfg["roger_beep"]),
        int(cfg["voice_prompt"]),
        int(cfg["beep_gain"]),
        int(cfg["boot_jingle"]),
        int(cfg["audio_profile"]),
        int(cfg["compander"]),
        int(cfg["af_filter"]),
        int(cfg["squelch_tail"]),
        _encode_cstr(str(cfg["roger_path"]), 32),
        _encode_cstr(str(cfg["jingle_path"]), 32),
        0,
    )[:-4]
    return body + struct.pack("<I", _crc32_le(body))


# ── One-Click RigWire KernFS Media Provisioner ───────────────────────────────

def _ensure_dir(fs_backend: Any, path: str) -> None:
    if hasattr(fs_backend, "mkdir"):
        try:
            fs_backend.mkdir(path)
        except Exception:
            pass


def provision_media_pack(
    fs_backend: Any,
    *,
    splashes: bool = True,
    jingles: bool = True,
    rogers: bool = True,
    set_defaults: bool = False,
) -> dict[str, int]:
    """Provision curated `.rle` boot splashes, `.ton` boot jingles & roger tones over RigWire KernFS."""
    counts = {"splashes": 0, "jingles": 0, "rogers": 0}
    _ensure_dir(fs_backend, "/user")
    if splashes:
        _ensure_dir(fs_backend, SPLASH_DIR)
        for fname, _label, rle in BUILTIN_SPLASH_PRESETS:
            fs_backend.write_bytes(f"{SPLASH_DIR}/{fname}", rle)
            counts["splashes"] += 1
    if jingles:
        _ensure_dir(fs_backend, JINGLE_DIR)
        for fname, label, notes in BUILTIN_JINGLE_PRESETS:
            fs_backend.write_bytes(f"{JINGLE_DIR}/{fname}", encode_kt_ton(notes, label))
            counts["jingles"] += 1
    if rogers:
        _ensure_dir(fs_backend, ROGER_DIR)
        for fname, label, notes in BUILTIN_ROGER_PRESETS:
            fs_backend.write_bytes(f"{ROGER_DIR}/{fname}", encode_kt_ton(notes, label))
            counts["rogers"] += 1

    if set_defaults:
        _ensure_dir(fs_backend, "/pref")
        try:
            cur_d = fs_backend.read_bytes(DISPLAY_CFG_PATH)
        except Exception:
            cur_d = None
        fs_backend.write_bytes(
            DISPLAY_CFG_PATH,
            patch_display_cfg(cur_d, boot_splash_mode=1, splash_path=f"{SPLASH_DIR}/01_quansheng.rle"),
        )
        try:
            cur_a = fs_backend.read_bytes(AUDIO_CFG_PATH)
        except Exception:
            cur_a = None
        fs_backend.write_bytes(
            AUDIO_CFG_PATH,
            patch_audio_cfg(
                cur_a,
                boot_jingle=1,
                jingle_path=f"{JINGLE_DIR}/01_chime.ton",
                roger_beep=1,
                roger_path=f"{ROGER_DIR}/01_classic.ton",
            ),
        )
    return counts
