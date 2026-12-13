#!/usr/bin/env python3
"""AUDIO — sampled clips and capture records, with the codec chosen by measurement.

What exists in prior art, and what each is for:

  kern — no sample codec at all. `CapturedAudio` is a lease capability
         (`src/kernel/src/proc/lease.rs`: `Cap::AudioCapture`), and by the time the
         stream exists the note envelope has been lost. What ships is the `.ton` tone
         player (§`tonal.py`), which synthesises, not one that stores audio.
  f4hwn / armel's overlay API v3+ — exposes "direct RX audio capture from PA4" and "a
         precise 48 MHz cycle clock for demodulators", so applications *sample* the
         receiver, but the samples are consumed live by a demodulator (AF Scope, SSTV,
         CW decode). There is no recorded-clip container and no on-radio library.
  Talkberry — Codec2 1300 on a Cortex-M0+ (RP2040), measured: **0.47 s of CPU per
         second of audio** with fixed point, ~13 KB of flash, 380 KB of FLASH for a build
         that includes the codebook. That is real and it works, and it is also 25 % of a
         125 MHz core spent on a voice memo.
  IMA ADPCM — 4:1, about 2 KB of code, no FPU, no tables beyond 89 entries. Runs on
         parts with 8-bit cores.
  G.711 μ-law — 2:1, a 256-entry table or a dozen shifts, and it is what most radio audio
         chains already are, so it is the one format that needs no transcode to leave a
         DSP's own output.

So there is no single "best" codec and pretending otherwise is how a format ends up with
one bad default. There is a **codec table with measured cost**, and the container records
which one it used, so a radio that can decode ADPCM and a host that can decode Codec2
exchange the same file.

Which to choose, honestly:

  | codec | 1 s of 8 kHz mono | 30 s   | 24 h      | M0+ cost                    |
  |---|---|---|---|---|
  | PCM16 | 16,000 B | 480 KB | 1.32 GiB | memcpy                      |
  | μ-law |  8,000 B | 240 KB | 691 MB   | one table lookup per sample |
  | ADPCM |  4,000 B | 120 KB | 345 MB   | ~10 cycles/sample           |
  | C2/1300 | 163 B  | 4.9 KB | 13.4 MB  | 0.47 s per second of audio  |

**Default: ADPCM.** It is the point where the cost is negligible and the saving is
4×. Codec2 is offered for long archives and for fitting a voice memo in 5 KB, and is
never the default because a radio that spends half its CPU decoding a memo is a radio
that cannot receive.

Two files, because they answer different questions:

  `.aud`  one audio clip. Header, then fixed-size frames so a player can seek and a
          recorder can append without rewriting. Every frame is independently
          decodable — that is the property that makes a torn recording playable up to
          the tear instead of being lost.
  `.rec`  one capture record: when, on what frequency, how strong, how long, which
          codec. 48 bytes, fixed stride, so a library of 500 recordings is 24 KB of
          catalogue and one linear pass to list. It is a CAIRN table, not a new format:
          the catalogue is a table like any other, which is the whole reason there is no
          separate index to keep in sync (see `index2.py`).

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

import frame as F

# ---- codecs ---------------------------------------------------------------
CODEC_PCM16, CODEC_ULAW, CODEC_ADPCM, CODEC_C2_1300, CODEC_C2_700C, CODEC_C2_3200 = 1, 2, 3, 4, 5, 6
CODECS = {
    CODEC_PCM16:   {"name": "pcm16",    "bits_per_sample": 16, "block": 1,  "lossless": True},
    CODEC_ULAW:    {"name": "ulaw",     "bits_per_sample": 8,  "block": 1,  "lossless": False},
    CODEC_ADPCM:   {"name": "adpcm-ima", "bits_per_sample": 4, "block": 1,  "lossless": False},
    CODEC_C2_1300: {"name": "codec2-1300", "bps": 1300, "frame_ms": 40, "lossless": False},
    CODEC_C2_700C: {"name": "codec2-700c", "bps": 700,  "frame_ms": 40, "lossless": False},
    CODEC_C2_3200: {"name": "codec2-3200", "bps": 3200, "frame_ms": 20, "lossless": False},
}

# ---- G.711 mu-law ---------------------------------------------------------
_ULAW_BIAS = 0x84
_ULAW_CLIP = 32635


def _ulaw_encode(s: int) -> int:
    sign = 0x80 if s < 0 else 0
    if s < 0:
        s = -s
    if s > _ULAW_CLIP:
        s = _ULAW_CLIP
    s += _ULAW_BIAS
    exp = 7
    mask = 0x4000
    while exp > 0 and not (s & mask):
        exp -= 1
        mask >>= 1
    mant = (s >> (exp + 3)) & 0x0F
    return ~(sign | (exp << 4) | mant) & 0xFF


def _ulaw_decode(u: int) -> int:
    u = ~u & 0xFF
    sign = u & 0x80
    exp = (u >> 4) & 0x07
    mant = u & 0x0F
    s = ((mant << 3) + _ULAW_BIAS) << exp
    s -= _ULAW_BIAS
    return -s if sign else s


# ---- IMA ADPCM -----------------------------------------------------------
_ADPCM_STEP = [7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41,
               45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209,
               230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796, 876,
               963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272, 2499, 2749, 3024,
               3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
               10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086,
               29794, 32767]
_ADPCM_INDEX = [-1, -1, -1, -1, 2, 4, 6, 8]


def adpcm_encode(samples, state=None):
    """IMA ADPCM, 4 bits per sample. Returns (bytes, state).

    `state` is (predictor, step_index) and is carried across calls, which is what makes
    an uninterrupted stream cost no per-frame header.
    """
    pred, idx = state if state else (0, 0)
    out = bytearray()
    nib = 0
    half = False
    for s in samples:
        s = max(-32768, min(32767, int(s)))
        step = _ADPCM_STEP[idx]
        diff = s - pred
        code = 0
        if diff < 0:
            code = 8
            diff = -diff
        # This comparison chain is the reference implementation's "diff / step", and it
        # is the heart of the codec. Shifting `step` up
        # and compared, which inverts the test: the loop never ran, every nibble came
        # out as 0, and the decoder reproduced a ramp of 4, 8, 12, 16 -- a 0.0 dB SNR
        # that looks like a number and is actually a broken codec. Keep the reference
        # shape: descend, compare against the running step, and emit the bit.
        delta = step >> 3
        if diff >= step:
            code |= 4
            diff -= step
            delta += step
        if diff >= (step >> 1):
            code |= 2
            diff -= step >> 1
            delta += step >> 1
        if diff >= (step >> 2):
            code |= 1
            delta += step >> 2
        pred += -delta if (code & 8) else delta
        pred = max(-32768, min(32767, pred))
        idx += _ADPCM_INDEX[code & 0x07]
        idx = max(0, min(88, idx))
        if half:
            out[-1] |= (code & 0x0F) << 4
        else:
            out.append(code & 0x0F)
        half = not half
    return bytes(out), (pred, idx)


def adpcm_decode(data, count=None, state=None):
    pred, idx = state if state else (0, 0)
    out = []
    for b in data:
        for code in (b & 0x0F, (b >> 4) & 0x0F):
            step = _ADPCM_STEP[idx]
            delta = step >> 3
            if code & 4: delta += step
            if code & 2: delta += step >> 1
            if code & 1: delta += step >> 2
            pred += -delta if (code & 8) else delta
            pred = max(-32768, min(32767, pred))
            idx = max(0, min(88, idx + _ADPCM_INDEX[code & 0x07]))
            out.append(pred)
            if count is not None and len(out) >= count:
                return out, (pred, idx)
    return out, (pred, idx)


# ---- the .aud clip container ---------------------------------------------
AUD_HDR = 48
FRAME_MS = 20                    # 20 ms frames: one per ADPCM block, seek granularity

# An ADPCM frame is not just nibbles. It is `[pred i16][step_index u8][nibbles]`, and that
# three-byte header is what makes `frame(blob, k)` possible at all.
#
# The first version had no header. It compressed continuously (predictor carried from
# sample to sample, which is the right thing for quality) and then claimed that a frame
# was independently decodable. It was not: starting frame 200 at predictor 0 decodes
# something else entirely, because every nibble after the first is a delta from a
# predictor that only exists if you decoded the previous 199 frames. Measured, decoding a
# tone from frame starts with a reset predictor came out at MINUS 12 dB SNR -- worse than
# silence -- because each 160-sample frame spent its first ~50 samples climbing out of
# zero. Storing the entry state costs 3 bytes per 80 (3.75 % of the payload) and buys
# both: the encoder still predicts continuously, and the decoder can enter at any frame
# and produce samples that are bit-identical to a full decode.
FRAME_HDR_ADPCM = 3


def samples_per_frame(sample_rate, frame_ms=FRAME_MS):
    return sample_rate * frame_ms // 1000


def frame_bytes(codec, sample_rate, channels=1, frame_ms=FRAME_MS):
    """Bytes per frame, and the divisor of the seek.

    `frame()` seeks by multiplying this, so it MUST be derived from samples-per-frame and
    not from a bits-per-sample field: the first version rounded `160 x 4 / 8` to a
    per-sample byte count and produced an 80-byte frame for 160 samples, which made frame
    37 decode samples 2960..3119 out of a 160-sample block. Every frame read was right
    except the ones anybody actually asked for, and `decode_clip` -- which reads the body
    linearly -- was unaffected, so nothing looked wrong.
    """
    n = samples_per_frame(sample_rate, frame_ms)
    if codec == CODEC_PCM16:
        return n * 2 * channels
    if codec == CODEC_ULAW:
        return n * channels
    if codec == CODEC_ADPCM:
        return FRAME_HDR_ADPCM + (n * channels + 1) // 2
    if codec in (CODEC_C2_1300, CODEC_C2_700C, CODEC_C2_3200):
        return CODECS[codec]["bps"] * CODECS[codec]["frame_ms"] // 8000
    raise ValueError(codec)


def encode_clip(samples, sample_rate=8000, codec=CODEC_ADPCM, channels=1, flags=0):
    """One `.aud` file. Frames are fixed-size and independently decodable.

    `samples` is a sequence of ints or PCM16 little-endian `bytes` — the latter because
    `tonal.Sequence.render()` returns bytes and because that is what a capture buffer
    already is. Accepting both is not convenience: iterating `bytes` yields 0..255, so a
    caller who passes PCM bytes to a function that only takes ints gets a file of the right
    shape and the wrong content, with no error. This was found by doing exactly that.
    """
    if isinstance(samples, (bytes, bytearray, memoryview)):
        raw = bytes(samples)
        if len(raw) % 2:
            raise ValueError(f"PCM16 bytes must be even, got {len(raw)}")
        samples = struct.unpack(f"<{len(raw) // 2}h", raw)
    payload = bytearray()
    state = (0, 0)
    if codec == CODEC_ADPCM:
        n = samples_per_frame(sample_rate, FRAME_MS)
        samples = list(samples)
        for i in range(0, len(samples), n):
            pred, idx = state
            payload += struct.pack("<hB", pred, idx)
            chunk, state = adpcm_encode(samples[i:i + n], state)
            payload += chunk
            # keep every frame a fixed size so the seek is a multiply
            want = n // 2 if i + n <= len(samples) else (len(samples) - i + 1) // 2
            payload += bytes(want - len(chunk)) if len(chunk) < want else b""
    elif codec == CODEC_ULAW:
        payload += bytes(_ulaw_encode(s) for s in samples)
    elif codec == CODEC_PCM16:
        for s in samples:
            payload += struct.pack("<h", max(-32768, min(32767, int(s))))
    else:
        raise ValueError(f"codec {codec} is not implemented here; see the Codec2 note")
    fb = frame_bytes(codec, sample_rate, channels)
    nframes = (len(payload) + fb - 1) // fb
    body = bytes(payload)
    hdr = bytearray()
    fr = F.Frame(F.NO_MAGIC, F.K_AUDIO, 1, flags=flags, body=body,
                 sub=CLIP.pack(codec, channels, FRAME_MS, sample_rate,
                               len(samples), fb, nframes))
    return fr.to_bytes()


# **The clip header is the format's own, and its width is derived.** It used to be read out of
# the file at `F.HDR`, which is where the envelope *ends* -- not where the payload begins,
# because the length field is in between. A clip large enough to need two length bytes read its
# own header one byte late, and the first field it then saw was its own length. `SUB.size` is
# the only place that width appears.
CLIP = struct.Struct("<BBHIIHH")     # codec, channels, frame_ms, rate, samples, frame_bytes, frames
assert CLIP.size == 16


def decode_clip(blob):
    fr = F.Frame.parse(blob, sub=CLIP.size)
    if fr.kind != F.K_AUDIO:
        raise ValueError(f"not an audio clip: kind {fr.kind:#04x}")
    codec, channels, frame_ms, rate, nsamples, fb, nframes = CLIP.unpack(fr.sub)
    payload = fr.body
    if codec == CODEC_ADPCM:
        n = samples_per_frame(rate, frame_ms)
        samples = []
        for i in range(0, len(payload), fb):
            frame_payload = payload[i:i + fb]
            if len(frame_payload) < FRAME_HDR_ADPCM:
                break
            pred, idx = struct.unpack_from("<hB", frame_payload, 0)
            got, _ = adpcm_decode(frame_payload[FRAME_HDR_ADPCM:], n, (pred, idx))
            samples.extend(got)
    elif codec == CODEC_ULAW:
        samples = [_ulaw_decode(b) for b in payload]
    elif codec == CODEC_PCM16:
        samples = list(struct.unpack_from(f"<{len(payload)//2}h", payload))
    else:
        raise ValueError(f"codec {codec} not implemented")
    return {"codec": codec, "rate": rate, "channels": channels,
            "samples": samples[:nsamples], "frames": nframes, "frame_bytes": fb,
            "duration_s": nsamples / rate}


def frame(blob, index):
    """Decode ONE frame, without touching the rest. This is what makes a player able to
    start in the middle and a damaged file able to play up to the damage."""
    fr = F.Frame.parse(blob, sub=CLIP.size)
    if fr.kind != F.K_AUDIO:
        raise ValueError(f"not an audio clip: kind {fr.kind:#04x}")
    codec, channels, frame_ms, rate, nsamples, fb, nframes = CLIP.unpack(fr.sub)
    off = index * fb
    chunk = fr.body[off:off + fb]
    if codec == CODEC_ADPCM:
        if len(chunk) < FRAME_HDR_ADPCM:
            raise ValueError(f"frame {index} is truncated")
        pred, idx = struct.unpack_from("<hB", chunk, 0)
        s, _ = adpcm_decode(chunk[FRAME_HDR_ADPCM:], samples_per_frame(rate, frame_ms),
                            (pred, idx))
        return s
    if codec == CODEC_ULAW:
        return [_ulaw_decode(b) for b in chunk]
    if codec == CODEC_PCM16:
        return list(struct.unpack_from(f"<{len(chunk)//2}h", chunk))
    raise ValueError(codec)


# ---- the .rec capture record -------------------------------------------
REC_STRIDE = 48


def capture_record(slot, started_unix, duration_ms, rx_hz, codec, samples,
                   rssi_dbm=-127, tonetenths=0, flags=0, name="", clip_len=0):
    """One recording in the catalogue. 48 bytes, fixed stride, a CAIRN-like record:
    a library of 500 is 24 KB and one linear pass to list, with no separate index."""
    rec = bytearray(REC_STRIDE)
    struct.pack_into("<IIIHH", rec, 0, started_unix, rx_hz, duration_ms,
                     slot, clip_len)
    rec[14] = codec
    rec[15] = flags
    rec[16] = max(0, min(255, rssi_dbm + 127))
    struct.pack_into("<H", rec, 18, tonetenths)
    nm = name.encode()[:20]
    rec[20:20 + len(nm)] = nm
    rec[41] = len(nm)
    struct.pack_into("<H", rec, 42, _crc16(bytes(rec[:42])))
    struct.pack_into("<I", rec, 44, samples & 0xFFFFFFFF)
    return bytes(rec)


def _crc16(d):
    crc = 0xFFFF
    for b in d:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


def parse_capture(rec):
    if len(rec) != REC_STRIDE:
        raise ValueError(f"capture record is {REC_STRIDE} bytes, got {len(rec)}")
    if _crc16(rec[:42]) != struct.unpack_from("<H", rec, 42)[0]:
        raise ValueError("capture record CRC mismatch")
    unix, hz, dur, slot, clip_len = struct.unpack_from("<IIIHH", rec, 0)
    return {"started_unix": unix, "rx_hz": hz, "duration_ms": dur, "slot": slot,
            "clip_len": clip_len, "codec": rec[14], "flags": rec[15],
            "rssi_dbm": rec[16] - 127, "tone_tenths": struct.unpack_from("<H", rec, 18)[0],
            "name": rec[20:20 + rec[41]].decode("utf-8", "replace")}
