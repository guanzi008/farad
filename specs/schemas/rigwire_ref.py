#!/usr/bin/env python3
"""RigWire SPEC-0002 reference framing implementation (host-side, stdlib only).

Implements the normative framing layer:
    frame    = magic(u16 LE) | ver(u8) | flags(u8) | seq(u16 LE) | chan(u8) | payload | crc32c(u32 LE)
    wire     = COBS(frame) | 0x00

This file exists to (a) prove the framing is implementable in <200 lines,
and (b) generate golden test vectors for conformance (see vectors.json).
No external dependencies: CRC32C is implemented per RFC 3720 / Castagnoli.
"""
import json
import struct
import sys

MAGIC = 0x5257  # "RW" little-endian
VERSION = 0x01
MAX_PAYLOAD = 4092  # keeps frame+crc under 4096-byte CBOR/MTU ceiling

# --- CRC32C (Castagnoli), reflected, poly 0x82F63B78 -------------------------
_CRC_TABLE = []
for _i in range(256):
    _c = _i
    for _ in range(8):
        _c = (_c >> 1) ^ 0x82F63B78 if _c & 1 else _c >> 1
    _CRC_TABLE.append(_c)


def crc32c(data: bytes, crc: int = 0xFFFFFFFF) -> int:
    for b in data:
        crc = _CRC_TABLE[(crc ^ b) & 0xFF] ^ (crc >> 8)
    return crc ^ 0xFFFFFFFF


# --- COBS (Consistent Overhead Byte Stuffing) -------------------------------
def cobs_encode(data: bytes) -> bytes:
    out = bytearray()
    idx = 0
    code = 1
    code_pos = 0
    out.append(0)  # placeholder for first code byte
    for b in data:
        if b == 0:
            out[code_pos] = code
            code_pos = len(out)
            out.append(0)
            code = 1
        else:
            out.append(b)
            code += 1
            if code == 0xFF:
                out[code_pos] = code
                code_pos = len(out)
                out.append(0)
                code = 1
    out[code_pos] = code
    return bytes(out)


def cobs_decode(data: bytes) -> bytes:
    out = bytearray()
    idx = 0
    n = len(data)
    while idx < n:
        code = data[idx]
        if code == 0:
            raise ValueError("zero byte in COBS payload (must be stripped)")
        idx += 1
        end = idx + code - 1
        if end > n:
            raise ValueError("truncated COBS block")
        out += data[idx:end]
        idx = end
        if code != 0xFF and idx < n:
            out.append(0)
    return bytes(out)


# --- Framing ----------------------------------------------------------------
def encode_frame(seq: int, chan: int, payload: bytes, flags: int = 0) -> bytes:
    if len(payload) > MAX_PAYLOAD:
        raise ValueError("payload exceeds MAX_PAYLOAD")
    header = struct.pack("<HBBHB", MAGIC, VERSION, flags, seq & 0xFFFF, chan)
    body = header + payload
    frame = body + struct.pack("<I", crc32c(body))
    return cobs_encode(frame) + b"\x00"


def decode_frame(wire: bytes):
    if not wire.endswith(b"\x00"):
        raise ValueError("frame not 0x00-terminated")
    frame = cobs_decode(wire[:-1])
    if len(frame) < 11:
        raise ValueError("frame too short")
    magic, ver, flags, seq, chan = struct.unpack("<HBBHB", frame[:7])
    if magic != MAGIC:
        raise ValueError("bad magic")
    if ver != VERSION:
        raise ValueError(f"unsupported version {ver}")
    body, crc_bytes = frame[:-4], frame[-4:]
    if crc32c(body) != struct.unpack("<I", crc_bytes)[0]:
        raise ValueError("CRC mismatch")
    return {"seq": seq, "chan": chan, "flags": flags, "payload": body[7:]}


# --- Golden vectors ---------------------------------------------------------
def build_vectors():
    v = []
    cases = [
        ("empty_payload", 0, 0x00, b""),
        ("control_hello", 1, 0x00, bytes.fromhex("a1617601")),      # CBOR {"v":1}
        ("payload_with_zeros", 2, 0x02, bytes([0x00] * 8)),
        ("max_mtu_uart", 3, 0x02, bytes(range(256))),
        ("seq_wrap", 0xFFFF, 0x01, bytes.fromhex("a163727373692d3835")),
        ("high_channel", 4, 0x06, bytes.fromhex("a166737461747573626f6b")),
    ]
    for name, seq, chan, payload in cases:
        wire = encode_frame(seq, chan, payload)
        v.append({
            "spec": "SPEC-0002", "version": "1.0", "case": name,
            "seq": seq, "chan": chan,
            "payload_hex": payload.hex(),
            "wire_hex": wire.hex(),
            "wire_len": len(wire),
            "expected": {"seq": seq, "chan": chan, "payload_hex": payload.hex()},
        })
    return v


def self_test() -> int:
    failures = 0
    # COBS round-trip against adversarial byte patterns
    for n in (0, 1, 254, 255, 256, 1024):
        for pattern in (b"\x00" * n, b"\xff" * n, bytes(range(256)) * (n // 256 + 1)):
            data = pattern[:n]
            if cobs_decode(cobs_encode(data)) != data:
                print(f"FAIL cobs roundtrip n={n}")
                failures += 1
    # CRC32C known-answer: "123456789" -> 0xE3069283
    if crc32c(b"123456789") != 0xE3069283:
        print("FAIL crc32c known answer")
        failures += 1
    # Frame round-trip including a payload full of zero bytes
    for seq, chan, payload in [(0, 0, b""), (7, 5, b"\x00" * 32), (0xFFFF, 6, bytes(range(200)))]:
        got = decode_frame(encode_frame(seq, chan, payload))
        if got["seq"] != seq or got["chan"] != chan or got["payload"] != payload:
            print(f"FAIL frame roundtrip seq={seq} chan={chan}")
            failures += 1
    # Corruption must be detected, not silently accepted
    wire = bytearray(encode_frame(9, 1, b"\x01\x02\x03\x04"))
    wire[3] ^= 0xFF
    try:
        decode_frame(bytes(wire))
        print("FAIL corruption not detected")
        failures += 1
    except ValueError:
        pass
    return failures


if __name__ == "__main__":
    if "--vectors" in sys.argv:
        json.dump(build_vectors(), open("rigwire-vectors.json", "w"), indent=2)
        print("wrote rigwire-vectors.json")
    fails = self_test()
    print("self-test:", "PASS" if fails == 0 else f"{fails} FAILURES")
    sys.exit(1 if fails else 0)
