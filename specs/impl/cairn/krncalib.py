"""kern's calibration sector and key containers, read from the bytes.

This module exists to make two specs honest:

  CALIBRATION.md  -- kern's 512-byte `CalibrationBlock` (src/calib/src/lib.rs:71), its
                     `CalibSignature` (src/firmware/src/services/calibration.rs:100) and the
                     shipped default image (calib_default.dat, exactly 512 B).
  SECURITY.md     -- kern's four `#[repr(C)]` key containers (security/keychain.rs).

The measured facts this file exists to prove:

  * 127 of the 512 calibration bytes are named `reserved`, and every one of them is 0xFF in the
    shipped default -- i.e. the padding is byte-identical to an erased flash sector.
  * `CalibrationBlock` is exactly 512 B and its field offsets match the `const _` assertions.
  * `PackedPasscodeKey` is 76 B (not 80), align 4, no padding, and 12 of its 76 bytes describe
    the attack (ident, flags, failed_attempts, passcode_len, max_tries, iterations).
  * `PackedDeviceKey` is 36 B and `PackedStorageKey` is 68 B, both align 1, both with no magic,
    no version and no length -- only a fourcc that names them.
"""

from __future__ import annotations

import pathlib
import struct

CALIB_SIZE = 512

# name, start, end -- straight from CalibrationBlock's field order and the offset assertions.
CALIB_SPANS = [
    ("squelch_uhf", 0x000, 0x060),
    ("squelch_vhf", 0x060, 0x0C0),
    ("rssi_uhf", 0x0C0, 0x0C8),
    ("rssi_vhf", 0x0C8, 0x0D0),
    ("tx_power", 0x0D0, 0x140),
    ("battery_curve", 0x140, 0x14C),
    ("_reserved_bat", 0x14C, 0x150),
    ("vox1_thresholds", 0x150, 0x164),
    ("_reserved_vox1", 0x164, 0x168),
    ("vox0_thresholds", 0x168, 0x17C),
    ("_reserved_vox0", 0x17C, 0x180),
    ("mic_sensitivity", 0x180, 0x185),
    ("_reserved_mic", 0x185, 0x188),
    ("misc", 0x188, 0x190),
    ("_reserved_end", 0x190, 0x200),
]

CALIB_BAND_LIMITS = [
    (50_000_000, 63_000_000, 76_000_000),
    (108_000_000, 122_500_000, 137_000_000),
    (137_000_000, 155_500_000, 174_000_000),
    (174_000_000, 262_000_000, 350_000_000),
    (350_000_000, 375_000_000, 400_000_000),
    (400_000_000, 435_000_000, 470_000_000),
    (470_000_000, 535_000_000, 600_000_000),
]


class CalibError(Exception):
    pass


def get_band_index(freq_hz: int) -> int:
    """kern's own band selection, `src/calib/src/lib.rs:124`, reproduced exactly."""
    band = 0
    while band < 6 and freq_hz >= CALIB_BAND_LIMITS[band + 1][0]:
        band += 1
    return band


class Calibration:
    """A 512-byte calibration sector, addressed the way kern addresses it."""

    def __init__(self, raw: bytes):
        if len(raw) != CALIB_SIZE:
            raise CalibError(f"a calibration sector is {CALIB_SIZE} bytes, got {len(raw)}")
        self.raw = bytes(raw)

    @classmethod
    def from_file(cls, path):
        return cls(pathlib.Path(path).read_bytes())

    def region(self, name: str) -> bytes:
        for n, a, b in CALIB_SPANS:
            if n == name:
                return self.raw[a:b]
        raise KeyError(name)

    def reserved_bytes(self) -> int:
        return sum(b - a for n, a, b in CALIB_SPANS if n.startswith("_reserved"))

    def padding_is_erased(self, fill: int = 0xFF) -> bool:
        """True when every reserved byte holds `fill`.

        This is the defect in one predicate: if it is true, the file's padding is
        indistinguishable from flash that was never written.
        """
        return all(v == fill for n, a, b in CALIB_SPANS
                   if n.startswith("_reserved") for v in self.raw[a:b])

    # -- the two accessors that show the level clamp ------------------------

    def squelch_thresholds(self, freq_hz: int, level: int):
        """Six u8s for (band, level). kern clamps `level` at 9 of a 16-entry table."""
        bank = self.region("squelch_uhf" if freq_hz >= 400_000_000 else "squelch_vhf")
        idx = min(level, 9)                      # lib.rs:484 -- `level.min(9)`
        open_rssi, close_rssi = bank[0x00 + idx], bank[0x10 + idx]
        open_noise, close_noise = bank[0x20 + idx], bank[0x30 + idx]
        close_glitch, open_glitch = bank[0x40 + idx], bank[0x50 + idx]
        return dict(open_rssi=open_rssi, close_rssi=close_rssi,
                    open_noise=open_noise, close_noise=close_noise,
                    open_glitch=open_glitch, close_glitch=close_glitch)

    def dead_squelch_bytes(self) -> int:
        """Entries 10..15 of each of the 6 tables in each of the 2 banks are unreachable."""
        return 2 * 6 * 6                               # 16 entries - 10 addressable, x 6 x 2

    def tx_power(self, freq_hz: int):
        """low/mid/high, each three PA bias bytes, for the band containing `freq_hz`."""
        band = get_band_index(freq_hz)
        rec = self.raw[0x0D0 + band * 16: 0x0D0 + (band + 1) * 16]
        return [list(rec[0:3]), list(rec[3:6]), list(rec[6:9])]


# ---------------------------------------------------------------------------
# CalibSignature -- src/firmware/src/services/calibration.rs:100
# ---------------------------------------------------------------------------

CALIB_SIG_SIZE = 32
CALIB_SIG_IDENT = b"CLBS"
CALIB_NONCE = bytes([0x5A] * 16)         # the static nonce in compute_device_signature


class CalibSignature:
    """`"CLBS" | version | _reserved[3] | hardware_serial u64 | auth_tag[16]` = 32 B."""

    FORMAT = struct.Struct("<4sB3sQ16s")

    def __init__(self, ident, version, pad, serial, tag):
        self.ident, self.version, self.pad = ident, version, pad
        self.hardware_serial, self.auth_tag = serial, tag

    @classmethod
    def from_bytes(cls, blob: bytes) -> "CalibSignature":
        if len(blob) < CALIB_SIG_SIZE:
            raise CalibError("a calibration signature is 32 bytes")
        ident, ver, pad, serial, tag = cls.FORMAT.unpack_from(blob)
        if ident != CALIB_SIG_IDENT:
            raise CalibError("not a CLBS signature")
        return cls(ident, ver, pad, serial, tag)

    def to_bytes(self) -> bytes:
        return self.FORMAT.pack(self.ident, self.version, self.pad,
                                self.hardware_serial, self.auth_tag)


# ---------------------------------------------------------------------------
# kern's key containers -- src/firmware/src/security/keychain.rs
# ---------------------------------------------------------------------------

KEY_CONTAINERS = {
    # name: (struct format, size, has_magic, has_version, has_length, align)
    "device":   (struct.Struct("<4s16s16s"), 36, True, False, False, 1),
    "passcode": (struct.Struct("<4sBBBB I 16s 32s 16s"), 76, True, False, False, 4),
    "storage":  (struct.Struct("<4s16s16s32s"), 68, True, False, False, 1),
    "calibsig": (struct.Struct("<4sB3sQ16s"), 32, True, True, False, 8),
}


def container_sizes():
    """Measured sizes from the actual field lists -- not hand arithmetic."""
    return {name: fmt.size for name, (fmt, *_rest) in KEY_CONTAINERS.items()}


def passcode_metadata_bytes() -> int:
    """ident(4) + flags + failed_attempts + passcode_len + max_tries (4) + iterations(4) = 12."""
    return 4 + 4 + 4


class PasscodeKey:
    """The container whose metadata describes the attack on it."""

    def __init__(self, ident, flags, failed_attempts, passcode_len, max_tries,
                 iterations, salt, verifier, mac):
        self.ident = ident
        self.flags, self.failed_attempts = flags, failed_attempts
        self.passcode_len, self.max_tries = passcode_len, max_tries
        self.iterations = iterations
        self.salt, self.verifier, self.mac = salt, verifier, mac

    @classmethod
    def from_bytes(cls, blob: bytes) -> "PasscodeKey":
        vals = KEY_CONTAINERS["passcode"][0].unpack_from(blob)
        return cls(*vals)

    def to_bytes(self) -> bytes:
        return KEY_CONTAINERS["passcode"][0].pack(
            self.ident, self.flags, self.failed_attempts, self.passcode_len,
            self.max_tries, self.iterations, self.salt, self.verifier, self.mac)

    def search_space(self) -> int:
        """If the passcode is digits, this is the size of the whole attack."""
        return 10 ** self.passcode_len
