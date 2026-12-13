"""Freshness and revocation for a signed KRX package.

The field format seals a package with an Ascon-128 MAC over a 16-byte prefix and
a nonce derived from the package's display name:

    nonce   = title[0:16] padded with NULs
    aad     = b"KRX-SEAL-V1"
    msg     = version|alg|flags|cap_mask|payload_crc32|min_abi|exec_type|profile
    tag     = Ascon-128-MAC(key, nonce, aad, msg)          (16 B)

Two properties follow from that construction and neither is written down in the
spec. This module demonstrates both rather than asserting them:

1. **The seal is a MAC, not a signature.** The key (`b"KERN-KRX-SEAL-V2"`, 16
   bytes) is a constant in an open-source firmware image. Anybody with the tree
   holds it. The seal therefore buys *accident* protection (a truncated or
   hand-edited file is refused) and buys nothing against an adversary.

2. **The MAC is a function of the title, not of the version.** A signed package
   can be re-issued with the fields the MAC covers left alone and its bytes
   changed: swap the payload and fix `payload_crc32` to match, and the seal still
   verifies, because the CRC the MAC covers is the *new* one. Even with the CRC
   left stale, a v2 platform that validates content entries individually can be
   walked around the seal one region at a time. There is also no generation,
   counter, timestamp or expiry anywhere in the covered bytes, so nothing in the
   format lets a device tell yesterday's signed release from today's.

The fix is not a bigger MAC. It is to put the things an attacker wants to change
*inside* the covered set — an image digest over content, a monotonic generation,
a key id — and to stop calling a shared-key MAC an authenticity guarantee.

Pure stdlib: the permutations are written out so the numbers in this file can be
checked against `tools/pack_krx.py` without importing it.
"""

from __future__ import annotations

import struct

MASKS = (1 << 64) - 1

SEAL_KEY = b"KERN-KRX-SEAL-V2"
SEAL_DOMAIN = b"KRX-SEAL-V1"
SEAL_SIZE = 32
SEAL_PREFIX_SIZE = 16


def _permute(s, rounds):
    x0, x1, x2, x3, x4 = s
    m = MASKS
    for r in range(12 - rounds, 12):
        x2 ^= 0xF0 - r * 0x0F
        x0 ^= x4
        x4 ^= x3
        x2 ^= x1
        t0 = x0 ^ ((~x1 & m) & x2)
        t1 = x1 ^ ((~x2 & m) & x3)
        t2 = x2 ^ ((~x3 & m) & x4)
        t3 = x3 ^ ((~x4 & m) & x0)
        t4 = x4 ^ ((~x0 & m) & x1)
        x1 = t1 ^ t0
        x0 = t0 ^ t4
        x3 = t3 ^ t2
        x2 = (~t2) & m
        x4 = t4
        x0 ^= ((x0 >> 19) | ((x0 << 45) & m)) ^ ((x0 >> 28) | ((x0 << 36) & m))
        x1 ^= ((x1 >> 61) | ((x1 << 3) & m)) ^ ((x1 >> 39) | ((x1 << 25) & m))
        x2 ^= ((x2 >> 1) | ((x2 << 63) & m)) ^ ((x2 >> 6) | ((x2 << 58) & m))
        x3 ^= ((x3 >> 10) | ((x3 << 54) & m)) ^ ((x3 >> 17) | ((x3 << 47) & m))
        x4 ^= ((x4 >> 7) | ((x4 << 57) & m)) ^ ((x4 >> 41) | ((x4 << 23) & m))
    s[0], s[1], s[2], s[3], s[4] = x0, x1, x2, x3, x4


def ascon128_mac(key: bytes, nonce: bytes, aad: bytes, msg: bytes) -> bytes:
    """NIST SP 800-232 Ascon-128 MAC, bit-identical to `crypto::ascon::Ascon128::compute_mac`."""
    k0 = int.from_bytes(key[:8], "big")
    k1 = int.from_bytes(key[8:16], "big")
    n0 = int.from_bytes(nonce[:8], "big")
    n1 = int.from_bytes(nonce[8:16], "big")
    s = [0x80400C0600000000, k0, k1, n0, n1]
    _permute(s, 12)
    s[3] ^= k0
    s[4] ^= k1
    if aad:
        whole = len(aad) - (len(aad) % 8)
        for i in range(0, whole, 8):
            s[0] ^= int.from_bytes(aad[i:i + 8], "big")
            _permute(s, 6)
        rem = aad[whole:]
        pad = bytearray(8)
        pad[:len(rem)] = rem
        pad[len(rem)] = 0x80
        s[0] ^= int.from_bytes(pad, "big")
        _permute(s, 6)
    s[4] ^= 1
    whole = len(msg) - (len(msg) % 8)
    for i in range(0, whole, 8):
        s[0] ^= int.from_bytes(msg[i:i + 8], "big")
        _permute(s, 6)
    rem = msg[whole:]
    pad = bytearray(8)
    pad[:len(rem)] = rem
    pad[len(rem)] = 0x80
    s[0] ^= int.from_bytes(pad, "big")
    s[1] ^= k0
    s[2] ^= k1
    _permute(s, 12)
    s[3] ^= k0
    s[4] ^= k1
    return (s[3] << 64 | s[4]).to_bytes(16, "big")


def nonce_for(title: str) -> bytes:
    raw = title.encode("utf-8")[:16]
    return raw + b"\0" * (16 - len(raw))


def seal_prefix(cap_mask: int, payload_crc: int, min_abi: int, exec_type: int,
                profile: int, version: int = 1, alg: int = 1, flags: int = 0) -> bytes:
    return struct.pack("<BBHIIHBB", version, alg, flags, cap_mask, payload_crc,
                       min_abi, exec_type, profile)


def make_seal(title: str, cap_mask: int, payload: bytes, min_abi: int, exec_type: int,
              profile: int, key: bytes = SEAL_KEY) -> bytes:
    import zlib
    crc = zlib.crc32(payload) & 0xFFFFFFFF
    prefix = seal_prefix(cap_mask, crc, min_abi, exec_type, profile)
    tag = ascon128_mac(key, nonce_for(title), SEAL_DOMAIN, prefix)
    return prefix + tag


def verify_seal(seal: bytes, title: str, cap_mask: int, payload: bytes, min_abi: int,
                exec_type: int, profile: int, key: bytes = SEAL_KEY) -> bool:
    """Verify as the loader does: against the CRC *stored in the seal*, not the payload.

    The loader first insists `seal.payload_crc == preamble.payload_crc32`, then
    MACs the prefix it just read. Neither step hashes the payload. Whether the
    payload is hashed at all is decided separately, and only for native images.
    """
    import zlib
    if len(seal) < SEAL_SIZE or seal[0] != 1 or seal[1] != 1:
        return False
    stored_crc = struct.unpack("<I", seal[8:12])[0]
    prefix = seal_prefix(cap_mask, stored_crc, min_abi, exec_type, profile)
    tag = ascon128_mac(key, nonce_for(title), SEAL_DOMAIN, prefix)
    return tag == seal[16:32]


def forge_without_key(title: str, cap_mask: int, old_payload: bytes, new_payload: bytes,
                      min_abi: int, exec_type: int, profile: int):
    """Change a package's code while keeping the original seal.

    No key is used and none is needed. The MAC covers `payload_crc32` as a
    *number in the header*, and the loader's payload check is the only thing
    tying that number to the bytes — and that check is compiled out for paged
    images (`if !is_paged && payload_crc32 != 0 ...`). For a paged package the
    patched bytes therefore ride under an intact seal.
    """
    seal = make_seal(title, cap_mask, old_payload, min_abi, exec_type, profile)
    via_seal = verify_seal(seal, title, cap_mask, new_payload, min_abi, exec_type, profile)
    return seal, via_seal


def freshness_fields():
    """The covered bytes, by name. Every field whose value an attacker wants to change."""
    return ["version", "alg", "flags", "cap_mask", "payload_crc32", "min_abi",
            "exec_type", "profile"]


MISSING_FRESHNESS = ["generation", "issued_at", "expires_at", "key_id", "image_digest",
                     "content_digest"]
