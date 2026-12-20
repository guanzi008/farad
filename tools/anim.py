#!/usr/bin/env python3
"""Farad ANIM (128x64 1-bit monochrome animation) encoder, inspector & verifier.

Format (16-byte header, little-endian):
    [0..4]   b"ANIM"       FourCC format identifier
    [4]      version       Format version (1)
    [5]      codec         0 = raw 1024 B/frame
                           1 = PackBits RLE (u16 LE frame_len + payload)
                           2 = XOR-Delta + PackBits RLE (frame 0 full, 1..N-1 XOR previous)
    [6..8]   frame_count   u16 LE
    [8..10]  frame_ms      u16 LE (clamped 30..=1000 ms on device)
    [10]     width         128
    [11]     height        64
    [12..16] flags         u32 LE (bit 0 = loop)

Each decoded frame is 1,024 bytes in native ST7565 8-page x 128-column layout
(byte index = (y >> 3) * 128 + x, bit = 1 << (y & 7), 1 = pixel on).
"""

from __future__ import annotations

import argparse
import os
import struct
import sys
from pathlib import Path
from typing import Iterable, List, Sequence, Tuple

HEADER_FMT = "<4sBBHHBBI"
HEADER_SIZE = 16
FRAME_BYTES = 1024
WIDTH = 128
HEIGHT = 64

CODEC_RAW = 0
CODEC_PACKBITS = 1
CODEC_XOR_PACKBITS = 2
CODEC_NAMES = {
    CODEC_RAW: "raw",
    CODEC_PACKBITS: "packbits",
    CODEC_XOR_PACKBITS: "xor-packbits",
}


def encode_packbits(data: bytes) -> bytes:
    """Encode bytes using standard PackBits RLE."""
    out = bytearray()
    n = len(data)
    i = 0
    while i < n:
        run = 1
        while i + run < n and run < 128 and data[i + run] == data[i]:
            run += 1
        if run >= 3:
            out.append((257 - run) & 0xFF)
            out.append(data[i])
            i += run
        else:
            start = i
            lit = 0
            while i < n and lit < 128:
                if i + 2 < n and data[i] == data[i + 1] == data[i + 2]:
                    break
                i += 1
                lit += 1
            out.append(lit - 1)
            out.extend(data[start : start + lit])
    return bytes(out)


def decode_packbits(src: bytes, dst: bytearray, xor_delta: bool = False) -> int:
    """Decode PackBits RLE into a 1024-byte framebuffer (optionally XOR-delta in place)."""
    si = 0
    di = 0
    slen = len(src)
    while si < slen and di < FRAME_BYTES:
        b = src[si]
        si += 1
        if b < 128:
            cnt = b + 1
            for _ in range(cnt):
                if si >= slen or di >= FRAME_BYTES:
                    return di
                v = src[si]
                si += 1
                dst[di] = (dst[di] ^ v) if xor_delta else v
                di += 1
        elif b > 128:
            if si >= slen:
                break
            cnt = 257 - b
            v = src[si]
            si += 1
            for _ in range(cnt):
                if di >= FRAME_BYTES:
                    break
                dst[di] = (dst[di] ^ v) if xor_delta else v
                di += 1
    return di


def encode_anim(
    frames: Sequence[bytes],
    frame_ms: int = 80,
    codec: str = "auto",
    loop: bool = True,
) -> Tuple[bytes, int]:
    """Encode ST7565 1024-byte frames into an ANIM binary. Returns (blob, chosen_codec)."""
    if not frames:
        raise ValueError("ANIM requires at least 1 frame")
    for idx, f in enumerate(frames):
        if len(f) != FRAME_BYTES:
            raise ValueError(f"Frame {idx} is {len(f)} bytes (expected {FRAME_BYTES})")

    frame_ms = max(30, min(1000, int(frame_ms)))
    flags = 1 if loop else 0

    def build(cid: int) -> bytes:
        hdr = struct.pack(
            HEADER_FMT,
            b"ANIM",
            1,
            cid,
            len(frames),
            frame_ms,
            WIDTH,
            HEIGHT,
            flags,
        )
        body = bytearray(hdr)
        if cid == CODEC_RAW:
            for f in frames:
                body.extend(f)
        elif cid == CODEC_PACKBITS:
            for f in frames:
                enc = encode_packbits(f)
                body.extend(struct.pack("<H", len(enc)))
                body.extend(enc)
        elif cid == CODEC_XOR_PACKBITS:
            prev = bytes(FRAME_BYTES)
            for idx, f in enumerate(frames):
                payload = f if idx == 0 else bytes(a ^ b for a, b in zip(prev, f))
                enc = encode_packbits(payload)
                body.extend(struct.pack("<H", len(enc)))
                body.extend(enc)
                prev = f
        else:
            raise ValueError(f"Unknown codec id: {cid}")
        return bytes(body)

    if codec == "auto":
        candidates = [(cid, build(cid)) for cid in (CODEC_RAW, CODEC_PACKBITS, CODEC_XOR_PACKBITS)]
        # Respect device 1008 B single-frame I/O buffer for compressed codecs
        valid = []
        for cid, blob in candidates:
            if cid == CODEC_RAW or _max_encoded_frame(blob, cid, len(frames)) <= 1008:
                valid.append((cid, blob))
        chosen_cid, best = min(valid, key=lambda x: len(x[1]))
        return best, chosen_cid

    cid_map = {"raw": CODEC_RAW, "rle": CODEC_PACKBITS, "xor": CODEC_XOR_PACKBITS}
    chosen_cid = cid_map[codec]
    return build(chosen_cid), chosen_cid


def _max_encoded_frame(blob: bytes, cid: int, count: int) -> int:
    if cid == CODEC_RAW:
        return FRAME_BYTES
    off = HEADER_SIZE
    hi = 0
    for _ in range(count):
        flen = struct.unpack_from("<H", blob, off)[0]
        hi = max(hi, flen)
        off += 2 + flen
    return hi


def decode_anim(blob: bytes) -> Tuple[dict, List[bytes]]:
    """Decode and validate an ANIM binary back into header metadata and 1024-byte frames."""
    if len(blob) < HEADER_SIZE:
        raise ValueError("File smaller than 16-byte ANIM header")
    ident, ver, cid, count, frame_ms, w, h, flags = struct.unpack_from(HEADER_FMT, blob, 0)
    if ident != b"ANIM":
        raise ValueError(f"Invalid format identifier: {ident!r} (expected b'ANIM')")
    if ver != 1 or w != WIDTH or h != HEIGHT or cid not in CODEC_NAMES:
        raise ValueError(f"Unsupported ANIM header: ver={ver} codec={cid} {w}x{h}")

    fb = bytearray(FRAME_BYTES)
    frames: List[bytes] = []
    off = HEADER_SIZE
    for i in range(count):
        if cid == CODEC_RAW:
            if off + FRAME_BYTES > len(blob):
                raise ValueError(f"Truncated raw frame {i}")
            fb[:] = blob[off : off + FRAME_BYTES]
            off += FRAME_BYTES
        else:
            if off + 2 > len(blob):
                raise ValueError(f"Truncated frame {i} length")
            flen = struct.unpack_from("<H", blob, off)[0]
            off += 2
            if off + flen > len(blob):
                raise ValueError(f"Truncated frame {i} payload")
            written = decode_packbits(blob[off : off + flen], fb, xor_delta=(i > 0 and cid == CODEC_XOR_PACKBITS))
            if written != FRAME_BYTES:
                raise ValueError(f"Frame {i} decoded {written} bytes (expected {FRAME_BYTES})")
            off += flen
        frames.append(bytes(fb))

    meta = {
        "version": ver,
        "codec": cid,
        "codec_name": CODEC_NAMES[cid],
        "frames": count,
        "frame_ms": frame_ms,
        "width": w,
        "height": h,
        "loop": bool(flags & 1),
        "bytes": len(blob),
        "max_frame_bytes": _max_encoded_frame(blob, cid, count),
    }
    return meta, frames


def _dither_atkinson(gray: List[List[float]]) -> List[List[int]]:
    h = len(gray)
    w = len(gray[0])
    out = [[0] * w for _ in range(h)]
    for y in range(h):
        for x in range(w):
            old = gray[y][x]
            new = 255.0 if old >= 128.0 else 0.0
            out[y][x] = 1 if new == 0.0 else 0  # dark pixel -> LCD pixel ON
            err = (old - new) / 8.0
            for dx, dy in ((1, 0), (2, 0), (-1, 1), (0, 1), (1, 1), (0, 2)):
                nx, ny = x + dx, y + dy
                if 0 <= nx < w and 0 <= ny < h:
                    gray[ny][nx] += err
    return out


def _pack_st7565(bits: List[List[int]], invert: bool) -> bytes:
    fb = bytearray(FRAME_BYTES)
    for page in range(8):
        base = page * WIDTH
        for x in range(WIDTH):
            acc = 0
            for bit in range(8):
                px = bits[page * 8 + bit][x]
                if invert:
                    px ^= 1
                if px:
                    acc |= 1 << bit
            fb[base + x] = acc
    return bytes(fb)


def load_frames_from_inputs(
    inputs: Sequence[Path],
    dither: str,
    invert: bool,
    threshold: int,
    override_ms: int | None,
) -> Tuple[List[bytes], int]:
    """Load frames from a GIF or sequence of images using Pillow."""
    try:
        from PIL import Image, ImageSequence
    except ImportError as exc:
        raise SystemExit(
            "Pillow is required for image/GIF conversion: pip install pillow"
        ) from exc

    pil_frames: List[Image.Image] = []
    durations: List[int] = []

    for path in inputs:
        if path.is_dir():
            for child in sorted(path.iterdir()):
                if child.suffix.lower() in {".png", ".bmp", ".pbm", ".gif", ".jpg", ".jpeg"}:
                    with Image.open(child) as im:
                        pil_frames.append(im.convert("RGBA"))
                        durations.append(im.info.get("duration", 80))
        else:
            with Image.open(path) as im:
                for fr in ImageSequence.Iterator(im):
                    pil_frames.append(fr.convert("RGBA"))
                    durations.append(fr.info.get("duration", im.info.get("duration", 80)))

    if not pil_frames:
        raise SystemExit("No input frames found")

    st_frames: List[bytes] = []
    for im in pil_frames:
        # Composite onto white background so transparent pixels map cleanly to LCD-off
        bg = Image.new("RGBA", im.size, (255, 255, 255, 255))
        bg.alpha_composite(im)
        gray_im = bg.convert("L").resize((WIDTH, HEIGHT), Image.Resampling.LANCZOS)
        if dither == "floyd":
            bw = gray_im.convert("1", dither=Image.Dither.FLOYDSTEINBERG)
            px = bw.load()
            bits = [[1 if px[x, y] == 0 else 0 for x in range(WIDTH)] for y in range(HEIGHT)]
        elif dither == "atkinson":
            px = gray_im.load()
            grid = [[float(px[x, y]) for x in range(WIDTH)] for y in range(HEIGHT)]
            bits = _dither_atkinson(grid)
        else:
            px = gray_im.load()
            bits = [[1 if px[x, y] < threshold else 0 for x in range(WIDTH)] for y in range(HEIGHT)]
        st_frames.append(_pack_st7565(bits, invert=invert))

    if override_ms is not None:
        frame_ms = override_ms
    else:
        valid_d = [d for d in durations if d and d >= 20]
        frame_ms = int(sum(valid_d) / len(valid_d)) if valid_d else 80
    return st_frames, max(30, min(1000, frame_ms))


def run_self_test() -> int:
    """Verify bit-exact round-trip across raw, PackBits, and XOR-Delta PackBits codecs."""
    frames: List[bytes] = []
    for idx in range(6):
        fb = bytearray(FRAME_BYTES)
        # Detailed static logo band (center 4 pages) + clean border + moving sprite
        for page in range(2, 6):
            for x in range(24, 104):
                fb[page * WIDTH + x] = ((x * 37) ^ (page * 53)) & 0xFF
        bx = 16 + idx * 14
        for x in range(bx, min(bx + 12, WIDTH)):
            fb[3 * WIDTH + x] ^= 0xFF
        frames.append(bytes(fb))

    sizes = {}
    for name in ("raw", "rle", "xor", "auto"):
        blob, cid = encode_anim(frames, frame_ms=65, codec=name, loop=True)
        meta, decoded = decode_anim(blob)
        assert decoded == frames, f"Round-trip mismatch for codec={name}"
        assert meta["frames"] == len(frames) and meta["frame_ms"] == 65 and meta["loop"]
        sizes[name] = (len(blob), CODEC_NAMES[cid])

    assert sizes["xor"][0] < sizes["rle"][0] and sizes["xor"][0] < sizes["raw"][0]
    assert sizes["auto"][0] == min(sizes["raw"][0], sizes["rle"][0], sizes["xor"][0])
    print(
        "ANIM self-test PASS:",
        ", ".join(f"{k}={sz}B ({cn})" for k, (sz, cn) in sizes.items()),
    )
    return 0


def main(argv: Sequence[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Convert GIF/images to Farad ANIM (.anm) or inspect .anm files.")
    ap.add_argument("inputs", nargs="*", type=Path, help="Input .gif, image files, or frame directory")
    ap.add_argument("-o", "--output", type=Path, help="Output .anm path")
    ap.add_argument("--codec", choices=("auto", "raw", "rle", "xor"), default="auto")
    ap.add_argument("--dither", choices=("floyd", "atkinson", "none"), default="floyd")
    ap.add_argument("--threshold", type=int, default=128, help="Luma threshold when --dither none")
    ap.add_argument("--invert", action="store_true", help="Invert monochrome polarity")
    ap.add_argument("--frame-ms", type=int, default=None, help="Override frame delay in ms (30..1000)")
    ap.add_argument("--fps", type=float, default=None, help="Override frame rate in FPS")
    ap.add_argument("--no-loop", action="store_true", help="Disable loop flag")
    ap.add_argument("--info", type=Path, help="Inspect and validate an existing .anm file")
    ap.add_argument("--verify", action="store_true", help="Run built-in codec round-trip self-test")
    args = ap.parse_args(argv)

    if args.verify:
        return run_self_test()

    if args.info:
        blob = args.info.read_bytes()
        meta, _ = decode_anim(blob)
        raw_total = meta["frames"] * FRAME_BYTES
        ratio = (100.0 * meta["bytes"] / raw_total) if raw_total else 0.0
        print(
            f"{args.info}: ANIM v{meta['version']} {meta['width']}x{meta['height']} "
            f"codec={meta['codec_name']} frames={meta['frames']} "
            f"frame_ms={meta['frame_ms']} loop={meta['loop']} "
            f"size={meta['bytes']} B ({ratio:.1f}% of raw, max_frame={meta['max_frame_bytes']} B)"
        )
        return 0

    if not args.inputs or not args.output:
        ap.error("Provide input file(s) and -o/--output, or use --info / --verify")

    override_ms = args.frame_ms
    if args.fps is not None and args.fps > 0:
        override_ms = int(round(1000.0 / args.fps))

    frames, frame_ms = load_frames_from_inputs(
        args.inputs,
        dither=args.dither,
        invert=args.invert,
        threshold=args.threshold,
        override_ms=override_ms,
    )
    blob, cid = encode_anim(frames, frame_ms=frame_ms, codec=args.codec, loop=not args.no_loop)
    # Always verify lossless round-trip before writing
    _, check = decode_anim(blob)
    assert check == frames
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_bytes(blob)
    raw_total = len(frames) * FRAME_BYTES
    print(
        f"Wrote {args.output}: {len(frames)} frames @ {frame_ms} ms, "
        f"codec={CODEC_NAMES[cid]}, {len(blob)} B ({100.0 * len(blob) / raw_total:.1f}% of raw)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
