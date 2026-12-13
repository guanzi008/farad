#!/usr/bin/env python3
"""BRD-1: a hardware description for radios, small enough to flash.

The landscape, measured:
  - CMSIS-SVD: XML, 200-800 KB per MCU, register-level, no board concept, no
    radio concept. Excellent source of truth, unusable on a 24 KB bootloader.
  - Zephyr devicetree: expressive, needs a 2 MB Python toolchain and a 100 KB
    binding corpus, and knows nothing about RF front ends.
  - HAL headers: hand-written, vendor coupled, wrong every silicon revision.

BRD-1 takes the SVD's *idea* (a machine-readable register map) and Zephyr's
*idea* (a board is a tree of devices with bindings), drops both file formats,
and adds the thing neither has: RF front ends, band capabilities and tuning
curves as first-class objects, because this is a radio.

It compiles to two artefacts:
  - a C header the firmware includes (compile-time constants, zero runtime cost)
  - a compact binary the runtime can read (for hot-plug / unknown boards)

The binary form exists because a radio can be *reflashed* with an OS built for a
different board, and the OS must refuse before it writes the wrong registers.
A compile-time-only description cannot express "I am running on a board I was
not built for"; a runtime table can.

Licence: CC0-1.0
"""
from __future__ import annotations
import struct

MAGIC = b"BRD1"
VER = 1

# ---- device classes: fixed vocabulary, so a driver can bind by class -------
CLASSES = {
    "mcu": 0x01, "rf_transceiver": 0x02, "rf_receiver": 0x03, "rf_pa": 0x04,
    "audio_codec": 0x05, "display": 0x06, "keypad": 0x07, "encoder": 0x08,
    "flash": 0x09, "eeprom": 0x0A, "gps": 0x0B, "usb": 0x0C, "uart": 0x0D,
    "i2c": 0x0E, "spi": 0x0F, "adc": 0x10, "dac": 0x11, "pwm": 0x12,
    "rtc": 0x13, "watchdog": 0x14, "pmic": 0x15, "led": 0x16, "gpio": 0x17,
    "temperature": 0x18, "antenna_switch": 0x19, "external_amp": 0x1A,
}
CLASS_NAMES = {v: k for k, v in CLASSES.items()}

BUSES = {"internal": 0, "apb": 1, "ahb": 2, "i2c": 3, "spi": 4, "uart": 5,
         "usb": 6, "i2s": 7, "sdio": 8, "gpio": 9, "analog": 10, "unknown": 255}

# Capability flags, a bit per property that matters to a codeplug.
CAP = {
    "rx": 1 << 0, "tx": 1 << 1, "full_duplex": 1 << 2, "half_duplex": 1 << 3,
    "ctcss_tx": 1 << 4, "ctcss_rx": 1 << 5, "dcs_tx": 1 << 6, "dcs_rx": 1 << 7,
    "dtmf": 1 << 8, "selcall": 1 << 9, "squelch_digital": 1 << 10,
    "agc": 1 << 11, "afc": 1 << 12, "rssi": 1 << 13, "snr": 1 << 14,
    "freq_inversion": 1 << 15, "am": 1 << 16, "fm": 1 << 17, "ssb": 1 << 18,
    "cw": 1 << 19, "raw_iq": 1 << 20, "packet_hw": 1 << 21, "scan_hw": 1 << 22,
}

TIERS = {"T0": 0, "T1": 1, "T2": 2, "T3": 3}

ARCHS = {"armv6-m": 0x01, "armv7-m": 0x02, "armv7e-m": 0x03, "armv8-m": 0x04,
         "riscv32ec": 0x11, "riscv32imc": 0x12, "riscv32imac": 0x13,
         "xtensa-lx6": 0x21, "xtensa-lx7": 0x22, "csky-ck803": 0x31,
         "mcs51": 0x41, "proprietary-8bit": 0x42, "wasm32": 0x51}


def _crc16(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if crc & 0x8000 else (crc << 1) & 0xFFFF
    return crc


class Device:
    def __init__(self, cls, name, bus="unknown", addr=0, irq=None, driver="",
                 caps=0, props=None, bindings=None):
        self.cls = CLASSES.get(cls, cls)
        self.name = name
        self.bus = BUSES.get(bus, 255)
        self.addr = addr                 # bus address / MMIO base, 0 = none
        self.irq = irq                   # interrupt number, None = polled
        self.driver = driver             # driver id the firmware should bind
        self.caps = caps
        self.props = props or {}         # class-specific ints/strings
        self.bindings = bindings or {}   # named resources: "tx" -> Device.name

    def to_map(self):
        m = {"class": self.cls, "name": self.name, "bus": self.bus,
             "addr": self.addr, "driver": self.driver, "caps": self.caps,
             "props": self.props}
        if self.irq is not None: m["irq"] = self.irq
        if self.bindings: m["bindings"] = self.bindings
        return m


class Band:
    """A tuning range the front end can actually reach, with its own limits."""
    def __init__(self, lo_hz, hi_hz, step_hz=0, max_bw_hz=0, caps=None, name=""):
        self.lo_hz, self.hi_hz = lo_hz, hi_hz
        self.step_hz, self.max_bw_hz = step_hz, max_bw_hz
        self.caps = caps if caps is not None else (CAP["rx"] | CAP["tx"])
        self.name = name

    def to_map(self):
        return {"lo_hz": self.lo_hz, "hi_hz": self.hi_hz, "step_hz": self.step_hz,
                "max_bw_hz": self.max_bw_hz, "caps": self.caps, "name": self.name}


class Profile:
    """A named RF operating point. This is what a channel's profile_id means.

    A channel record stores `profile_id` (1 byte), never a register dump. The
    board maps the id to concrete values, so the same codeplug works on a BK4819
    and on an AT1846S, and a radio reports "profile 3 unavailable" instead of
    programming the wrong chip.
    """
    def __init__(self, id, name, band_index=0, power_index=0, deviation_hz=0,
                 bw_hz=0, bias_ma=0, extra=None):
        self.id, self.name = id, name
        self.band_index, self.power_index = band_index, power_index
        self.deviation_hz, self.bw_hz = deviation_hz, bw_hz
        self.bias_ma = bias_ma
        self.extra = extra or {}

    def to_map(self):
        return {"id": self.id, "name": self.name, "band": self.band_index,
                "power": self.power_index, "deviation_hz": self.deviation_hz,
                "bw_hz": self.bw_hz, "bias_ma": self.bias_ma, "extra": self.extra}


class Board:
    def __init__(self, vendor_id, board_id, rev, name, arch, tier,
                 flash_kb, sram_kb, mcu="", vendor="", devices=(), bands=(),
                 profiles=(), notes=""):
        self.vendor_id, self.board_id, self.rev = vendor_id, board_id, rev
        self.name, self.arch, self.tier = name, arch, tier
        self.flash_kb, self.sram_kb, self.mcu = flash_kb, sram_kb, mcu
        self.vendor = vendor
        self.devices = list(devices)
        self.bands = list(bands)
        self.profiles = list(profiles)
        self.notes = notes

    @property
    def hwid(self): return (self.vendor_id << 16) | self.board_id

    # ---- manifest ----
    def to_map(self):
        return {"format": "brd/1", "name": self.name, "vendor": self.vendor,
                "vendor_id": self.vendor_id, "board_id": self.board_id,
                "hwid": self.hwid, "rev": self.rev,
                "arch": ARCHS.get(self.arch, 0), "tier": TIERS.get(self.tier, 9),
                "flash_kb": self.flash_kb, "sram_kb": self.sram_kb,
                "mcu": self.mcu,
                "devices": [d.to_map() for d in self.devices],
                "bands": [b.to_map() for b in self.bands],
                "profiles": [p.to_map() for p in self.profiles],
                "notes": self.notes}

    # ---- compact binary ----
    def to_bytes(self) -> bytes:
        """Flat, pointer-free, fixed-size entries so a runtime can index them
        without parsing, plus a string pool at the end. 0 allocations to read."""
        pool = bytearray()
        pool_ix = {}

        def sref(s):
            if not s: return 0
            if s not in pool_ix:
                pool_ix[s] = len(pool)
                pool.extend(s.encode() + b"\x00")
            return pool_ix[s]

        devs = bytearray()
        dev_count = 0
        for d in self.devices:
            body = bytearray()
            body += struct.pack("<BBBBIII", d.cls, d.bus, 0, 0, d.addr,
                                0xFFFFFFFF if d.irq is None else d.irq, d.caps)
            body += struct.pack("<HH", sref(d.name), sref(d.driver))
            props = sorted((k, v) for k, v in d.props.items() if isinstance(v, int))
            body += struct.pack("<H", len(props))
            for k, v in props:
                body += struct.pack("<HH", sref(k), v & 0xFFFF)
            binds = sorted((k, v) for k, v in d.bindings.items())
            body += struct.pack("<H", len(binds))
            for k, v in binds:
                body += struct.pack("<HH", sref(k), sref(v))
            devs += struct.pack("<H", len(body)) + body
            dev_count += 1

        bands = bytearray()
        for b in self.bands:
            bands += struct.pack("<QQIIIIH", b.lo_hz, b.hi_hz, b.step_hz,
                                 b.max_bw_hz, b.caps, 0, sref(b.name))

        profs = bytearray()
        for p in self.profiles:
            profs += struct.pack("<BBBBIIHHH", p.id, p.band_index, p.power_index, 0,
                                 p.deviation_hz, p.bw_hz, p.bias_ma, 0, sref(p.name))

        hdr_len = 70
        dev_off = hdr_len
        band_off = dev_off + len(devs)
        prof_off = band_off + len(bands)
        pool_off = prof_off + len(profs)
        total = pool_off + len(pool)

        h = bytearray(hdr_len)
        h[0:4] = MAGIC
        # --- shared envelope, 24 bytes ---
        h[4] = 17                                        # kind = board
        h[5] = VER
        h[6] = 1                                         # min_reader
        h[7] = 0                                         # flags
        struct.pack_into("<IIIHH", h, 8, hdr_len, total, 0, 0, 0)
        struct.pack_into("<H", h, 22, _crc16(bytes(h[:22])))
        # --- BOARD continues. Every byte assigned; nothing held back. ---
        h[24] = 0                                        # minor
        h[25] = ARCHS.get(self.arch, 0)
        h[26] = TIERS.get(self.tier, 9)
        h[27] = 0                                        # revision of the pins doc
        struct.pack_into("<HH", h, 28, self.vendor_id, self.board_id)
        struct.pack_into("<H", h, 32, self.rev)
        struct.pack_into("<HH", h, 34, self.flash_kb, self.sram_kb)
        struct.pack_into("<III", h, 36, dev_off, dev_count, band_off)
        struct.pack_into("<III", h, 48, len(self.bands), prof_off, len(self.profiles))
        struct.pack_into("<II", h, 60, pool_off, total)
        struct.pack_into("<H", h, 68, _crc16(bytes(h[:68])))
        return bytes(h) + bytes(devs) + bytes(bands) + bytes(profs) + bytes(pool)

    @classmethod
    def from_bytes(cls, blob: bytes) -> dict:
        """Read enough to identify and refuse safely -- not a full reconstruction."""
        if blob[0:4] != MAGIC: raise ValueError(f"bad magic {blob[0:4]!r}")
        if blob[4] != 17: raise ValueError(f"not a board file (kind {blob[4]})")
        if _crc16(blob[:22]) != struct.unpack_from("<H", blob, 22)[0]:
            raise ValueError("envelope CRC mismatch")
        ver = blob[5]
        if ver != VER: raise ValueError(f"unsupported BRD version {ver}")
        if _crc16(blob[:68]) != struct.unpack_from("<H", blob, 68)[0]:
            raise ValueError("header CRC mismatch")
        arch, tier = blob[25], blob[26]
        vendor_id, board_id = struct.unpack_from("<HH", blob, 28)
        rev = struct.unpack_from("<H", blob, 32)[0]
        flash_kb, sram_kb = struct.unpack_from("<HH", blob, 34)
        dev_off, dev_n, band_off = struct.unpack_from("<III", blob, 36)
        band_n, prof_off, prof_n = struct.unpack_from("<III", blob, 48)
        pool_off, total = struct.unpack_from("<II", blob, 60)
        hdr_len = struct.unpack_from("<I", blob, 8)[0]
        if hdr_len != 70:
            raise ValueError(f"header_len {hdr_len}, expected 70")
        if blob[12:16] != struct.pack("<I", total):
            raise ValueError("the envelope and the header disagree on total_len")
        if total != len(blob): raise ValueError(f"header says {total} B, file has {len(blob)} B")
        return {"hwid": (vendor_id << 16) | board_id, "vendor_id": vendor_id,
                "board_id": board_id, "rev": rev, "arch": arch, "tier": tier,
                "flash_kb": flash_kb, "sram_kb": sram_kb,
                "devices": dev_n, "bands": band_n, "profiles": prof_n,
                "bytes": len(blob)}

    # ---- C header ----
    def to_c_header(self) -> str:
        L = []
        L.append("/* Generated by brd.py from BRD-1. Do not edit. CC0-1.0. */")
        L.append("#ifndef BRD_GENERATED_H")
        L.append("#define BRD_GENERATED_H")
        L.append("")
        L.append(f'#define BRD_NAME        "{self.name}"')
        L.append(f"#define BRD_VENDOR_ID   0x{self.vendor_id:04X}u")
        L.append(f"#define BRD_BOARD_ID    0x{self.board_id:04X}u")
        L.append(f"#define BRD_HWID        0x{self.hwid:08X}u")
        L.append(f"#define BRD_REV         {self.rev}u")
        L.append(f"#define BRD_FLASH_KB    {self.flash_kb}u")
        L.append(f"#define BRD_SRAM_KB     {self.sram_kb}u")
        L.append(f"#define BRD_TIER        {TIERS.get(self.tier, 9)}u")
        L.append("")
        for d in self.devices:
            tag = "".join(ch if ch.isalnum() else "_" for ch in d.name.upper())
            L.append(f"/* {CLASS_NAMES.get(d.cls,'?')} on {list(BUSES)[list(BUSES.values()).index(d.bus)] if d.bus in BUSES.values() else 'bus'} */")
            if d.addr:
                L.append(f"#define BRD_{tag}_BASE      0x{d.addr:08X}u")
            if d.irq is not None:
                L.append(f"#define BRD_{tag}_IRQ       {d.irq}u")
            L.append(f"#define BRD_{tag}_DRIVER    \"{d.driver}\"")
            if d.caps:
                L.append(f"#define BRD_{tag}_CAPS      0x{d.caps:08X}u")
            for k, v in sorted(d.props.items()):
                if isinstance(v, int):
                    L.append(f"#define BRD_{tag}_{k.upper()} {v}u")
            L.append("")
        for i, b in enumerate(self.bands):
            nm = (b.name or f"BAND{i}").upper().replace("-", "_").replace(" ", "_")
            L.append(f"#define BRD_BAND_{nm}_LO_HZ   {b.lo_hz}u")
            L.append(f"#define BRD_BAND_{nm}_HI_HZ   {b.hi_hz}u")
            if b.step_hz: L.append(f"#define BRD_BAND_{nm}_STEP_HZ {b.step_hz}u")
        L.append("")
        for p in self.profiles:
            nm = p.name.upper().replace("-", "_").replace(" ", "_")
            L.append(f"#define BRD_PROFILE_{nm} {p.id}u")
        L.append("#endif /* BRD_GENERATED_H */")
        return "\n".join(L) + "\n"
