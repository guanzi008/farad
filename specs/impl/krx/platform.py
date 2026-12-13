"""What a platform has to be, and has to have, to run a KRX package.

The point of v2 is that a package names a *target class*, not a board. A platform
declares itself in the same vocabulary, and the pair either matches or does not —
before a single byte of payload is read. Everything here is format arithmetic;
no device is guessed at. Where a device's numbers come from a public datasheet
they are marked; where they come from kern's own tree they are marked `kern`.

Nothing in this file may take a board's word for a number that the format needs:
the format's costs are computed from the format, and a device only supplies the
inputs (flash size, erase size, read unit, RAM, ISA).
"""

from __future__ import annotations

from dataclasses import dataclass, field

from container import (HEADER_SIZE, SEC_SIZE, MAX_HEADER, W_FILE, W_STORAGE,
                       W_SIBLING, W_LINK, W_GENERATED)

# TargetV2.LIMIT_NAMES lives on the class; re-export for readability here
LIMITS = ["sram16k", "no-fx", "no-divide", "no-unaligned"]


@dataclass
class Platform:
    """One radio, reduced to the numbers a loader actually needs."""
    name: str
    arch: str                     # isa registry id name, e.g. "armv6-m"
    isa: int                      # registry number, matches TargetV2.isa
    mcu: str
    flash_kb: int                 # code flash the loader can read from
    erase: int                    # smallest erasable unit, bytes
    read_unit: int                # smallest useful read, bytes (SPI page or flash word)
    ram_kb: int
    flash_mapped: bool = True     # code flash answers a load like RAM (XIP)
    exec_in_place: bool = True    # a fetch from it can be an instruction fetch
    ext_flash_kb: int = 0         # second, larger, slower store
    ext_mapped: bool = False      # that one answers loads too (via cache)
    linux: bool = False           # has an MMU and a filesystem
    writable: bool = True         # the device itself can program that flash
    fast_kb: int = 0              # tightly-coupled SRAM executable without a cache
    card_base: int = 0            # first byte of the medium a filesystem may own
    transports: tuple = ()        # RigWire profile names this part can offer (wire.TRANSPORTS_OF)
    dma: int = 0                  # independent DMA engines the part can lend to a transfer
    loader: bool = True           # has an image verifier: can admit, not just execute, a package
    source: str = ""
    usb: bool = True              # has a USB device controller on the USB-C port
    usb_hs: bool = False          # that controller is high speed
    usb_gpio: bool = True         # D+/D- are reachable as ordinary GPIO when unenumerated

    # -- derived ---------------------------------------------------------
    @property
    def caps(self):
        """The capability bits this part can actually grant, derived from what it has.

        `ABI.md` §4's dense space, reduced to the bits a *platform* answers for. This
        exists because `RUNTIME.md` §6 check 5 had nothing to check against: the loader
        asked `hasattr(platform, "caps")`, which was false everywhere, so the check was
        dead code with a reassuring name. A capability a part cannot honour is a bit this
        property does not set, and a package that needs it is refused by name.
        """
        bits = 0
        bits |= 1 << 0                      # store: read the medium
        if self.writable:
            bits |= 1 << 1                  # store_w
        if self.usb or self.usb_gpio:
            bits |= 1 << 2                  # link
        if self.ram >= 2048:
            bits |= 1 << 3                  # display
        if self.ram >= 8192:
            bits |= 1 << 4                  # audio
        if getattr(self, "dma", 0) and self.loader:
            bits |= 1 << 5                  # dma
        if self.loader:
            bits |= 1 << 6                  # spawn/threads
        if self.linux:
            bits |= 1 << 7                  # filesystem
        return bits

    @property
    def flash(self):
        return self.flash_kb * 1024

    @property
    def ram(self):
        return self.ram_kb * 1024

    def classes(self):
        """Which KRX execution classes this platform can actually admit.

        Read this as: how would this device run a 300 KB app? Flash size decides
        nothing — a 1 MB radio that cannot write its own flash can still run
        demand-paged code, and a 16 KB mask-ROM part can run bytecode. What
        decides is whether there is *a store the loader can read from at run
        time* and whether the ISA is one the format registers.
        """
        out = []
        if self.linux:
            return ["N1", "P1", "B0"]          # a hosted runtime, not a bare loader
        can_native = self.arch.startswith(("armv", "riscv", "xtensa", "csky"))
        if can_native and self.flash_mapped:
            out += ["N0", "N1"]
        if (self.ext_flash_kb or self.flash_mapped) and self.ram >= 2 * 1024:
            out += ["P1"]
        if self.ram >= 1024:                   # bytecode needs a stack and an interpreter
            out += ["B0"]
        return out

    @property
    def placements(self):
        """ABI §5.4, derived: where a package's code can live on this part.

        Not a board list. `xip` needs a store the core can fetch from; `fast` needs a
        window that is executable without a cache; `paged` needs any readable store
        and a page of RAM; `ram` needs only RAM. A part that has none of the first
        three still has `ram`, which is why the list is never empty on a CPU.
        """
        out = ["ram"]
        if self.flash_mapped and self.exec_in_place:
            out.append("xip")
        if self.fast_kb:
            out.append("fast")
        if (self.ext_flash_kb or self.flash_mapped) and self.ram >= 2 * 1024:
            out.append("paged")
        return out

    @property
    def clock(self):
        """MHz of core clock, as declared in `source` or by the class.

        Not a new field: `mcu` already names the part and `source` already carries the
        number, and a second copy would be a second thing to get wrong. A part whose
        clock nobody recorded answers 0, which makes every downstream derivation
        conservative instead of optimistic.
        """
        import re as _re
        m = _re.search(r"(\d+)\s*MHz", self.source or "")
        return int(m.group(1)) * 1_000_000 if m else 0

    def links(self):
        """Every RigWire profile this part can offer, derived from what it has.

        Three inputs and no board table: whether it has a USB device controller, whether
        the part has a UART the loader can afford to share, and whether its USB-C
        connector's data pins are reachable as GPIO (`usb_gpio`). A part with no USB and
        no GPIO still has a UART, so the list is never empty on anything with a pin.
        """
        import sys as _sys, os as _os
        here = _os.path.dirname(_os.path.abspath(__file__))
        wire = _os.path.join(_os.path.dirname(here), "wire")
        if wire not in _sys.path:
            _sys.path.insert(0, wire)
        import link as T
        out = ["uart-1200", "uart-9600", "uart-19200", "uart-38400", "uart-57600",
               "uart-115200", "uart-230400", "uart-460800", "uart-921600"]
        if self.usb:
            out += ["usb-cdc", "usb-cdc-hs"] if self.usb_hs else ["usb-cdc"]
        if self.usb and self.usb_gpio:
            # the USB-C port as two GPIO: clocked 2-wire, no host in the middle
            out += ["gpio-sync", "gpio-fast"] if self.fast_kb or self.clock >= 48_000_000 \
                else ["gpio-sync"]
        if self.clock >= 8_000_000 and self.ram >= 4 * 1024:
            out.append("spi")
        # a part with less than 4 KB of RAM still has the two hardware-gated paths:
        # `gpio-sync` needs a pin and a timer, and `usb-cdc` needs only its own silicon
        if not any(x.startswith("gpio") for x in out) and self.usb and self.usb_gpio:
            out.append("gpio-sync")
        return [p for p in out if p in {q.name for q in T.CATALOG}]

    def erase_for(self, size):
        """Erases needed to commit `size` bytes contiguously."""
        return (size + self.erase - 1) // self.erase

    def reads_for(self, size):
        return (size + self.read_unit - 1) // self.read_unit

    def fetch_path(self, size, resident=None):
        """How this platform gets `size` resident bytes to the CPU, and what it costs.

        A memory-mapped flash needs no fetch protocol: the loader points at it.
        A serial flash (SPI NOR behind a shift register) needs one transaction per
        `read_unit`, which is why paging exists at all — and why the same package
        can be free on one radio and 1,000 transactions on the next.

        `resident` is how much of the package has to be in code flash at once. A
        paged package keeps one page resident, so the *start* cost is one page;
        the whole payload is 1,200 transactions only if every byte is fetched,
        which is what `reads_for` measures and what §6.3 tabulates. A loader that
        had to pull it all in would not be paging. The caller passes whichever
        number it means; this function no longer guesses.
        """
        if resident is not None:
            # where the *whole* package lives decides the path; how much has to
            # be in memory at once decides the transaction count.
            if self.linux:
                return ("mmap", 1)
            if size <= self.flash and self.exec_in_place and self.flash_mapped:
                return ("xip", 1)
            if self.ext_flash_kb and self.ext_flash_kb * 1024 >= size:
                return (("cached-xip", 1) if self.ext_mapped
                        else ("paged", self.reads_for(resident)))
            return ("copy-to-ram", self.reads_for(resident))
        if self.linux:
            return ("mmap", 1)
        if self.exec_in_place and self.flash_mapped:
            return ("xip", 1)
        if self.ext_flash_kb:
            if self.ext_mapped:
                return ("cached-xip", 1)
            return ("paged", self.reads_for(size))
        return ("copy-to-ram", self.reads_for(size))


# --------------------------------------------------------------------------
# the platforms in scope. Provenance on every line: `kern` = kern's tree,
# `ds` = vendor datasheet / public hardware documentation, `obs` = observed in
# the project's own source (OpenRTX, M17).
# --------------------------------------------------------------------------

PLATFORMS = [
    Platform("UV-K1 / UV-K5v3 / K10 Pro", "armv6-m", 0x01, "PY32F071xB",
             128, 4096, 256, 16, exec_in_place=True, ext_flash_kb=2048, ext_mapped=False, dma=5,
             source="kern: TargetGeometry, 128 KB int + 2 MB SPI, 16 KB SRAM, 48 MHz"),
    Platform("MD-380 / MD-UV380 / RT3S", "armv7e-m", 0x03, "STM32F405",
             1024, 2048, 4, 192, exec_in_place=True, ext_flash_kb=0, dma=16,
             source="ds: STM32F405RG, 168 MHz, 1 MB, 2 KB sectors, 192 KB SRAM + 64 KB CCM"),
    Platform("GD-77 / DM-1801", "armv7e-m", 0x03, "STM32F405",
             1024, 2048, 4, 192, exec_in_place=True, dma=16,
             source="ds: STM32F405 class, 168 MHz, OpenRTX target list"),
    Platform("Module17", "armv7e-m", 0x03, "STM32F4",
             1024, 2048, 4, 192, exec_in_place=True, dma=16,
             source="obs: OpenRTX/Module17 target, STM32F4 at 168 MHz"),
    Platform("M17_3310 mainboard", "armv7e-m", 0x03, "STM32F405",
             1024, 2048, 4, 192, exec_in_place=True, dma=16,
             source="ds: M17-Project/M17_3310, STM32F405 at 168 MHz"),
    Platform("LinHT (Linux SDR)", "aarch64", 0x51, "MCM-iMX93",
             32768, 4096, 512, 2048 * 1024, exec_in_place=False, linux=True,
             source="obs: LinHT-hw README, 2 GB LPDDR4 / 32 GB eMMC, 1500 MHz"),
    Platform("ESP32 handheld", "xtensa-lx6", 0x21, "ESP32-D0WD",
             4096, 4096, 32, 520, exec_in_place=True, ext_flash_kb=0, dma=8,
             flash_mapped=True, ext_mapped=True,
             source="ds: ESP32-D0WD, 240 MHz dual core, 4 MB SPI NOR behind a cache, 520 KB SRAM"),
    Platform("8-bit DMR (CK803 class)", "csky-ck803", 0x31, "CK803S",
             256, 512, 4, 96, exec_in_place=True, usb=False, usb_gpio=False, dma=0,
             loader=False, flash_mapped=False,
             source="ds: 8 MHz class, 256 KB / 32 KB, bytecode only"),
    # The 96 MHz M3 class: 2 MB of code on external SPI NOR behind the vendor's fetch
    # cache, 128 KB of SRAM as one contiguous run (XMEM 64 K + VMEM 32 K + PMEM 32 K),
    # and a 4 KB tightly-coupled window. Every number below is the part's, not the
    # board's: `card_base` is where the filesystem may start, which is above the
    # bootloader and the factory calibration block. Nothing here names a radio.
    Platform("AP8048 (Cortex-M3 96 MHz)", "armv7-m", 0x02, "AP8048",
             2048, 4096, 256, 128, exec_in_place=True, ext_flash_kb=2048,
             ext_mapped=True, fast_kb=4, card_base=0x021000, usb_gpio=True, dma=8,
             source="kern: 96 MHz M3, 2 MB SPI NOR XIP via FSHC, 128 KB SRAM, 4 KB TCM, APB 48 MHz"),
    # the mask-ROM 8-bit part: no USB, no self-flash, a UART and nothing else. Included
    # because a link list that is never short is a list nobody checked.
    Platform("EM78P568-class 8-bit", "proprietary-8bit", 0x42, "EM78P568",
             16, 1024, 1, 1, exec_in_place=True, flash_mapped=False, writable=False,
             usb=False, usb_gpio=False, dma=0, loader=False,
             source="ds: 1 MHz class, mask ROM, no self-flash, no store to page from"),
]


def header_cost(entries: int) -> int:
    """Bytes of v2 header: 28 B fixed + a 16 B directory entry per section.

    `entries` is every section, content or not — metadata, target and requires are
    directory entries too, because in v2 they are stored the same way code is.
    """
    return HEADER_SIZE + SEC_SIZE * entries


def min_package(platform: Platform, entries=1):
    """Smallest `.krx` this platform could be handed: header plus one read unit of code."""
    return header_cost(entries) + platform.read_unit


def launch_reads(platform: Platform, size: int, cached_bytes: int = 0) -> int:
    """Read transactions to fetch a package's resident bytes at load time."""
    payload = max(0, size - cached_bytes)
    return platform.reads_for(payload)


def install_wear(platform: Platform, size: int) -> int:
    return platform.erase_for(size)


# --------------------------------------------------------------------------
# conformance: what a platform must implement to claim a class
# --------------------------------------------------------------------------

PROFILES = {
    # class -> mandatory obligations a loader must meet
    "N0": ["fixed link address, refused if it differs",
           "relocation table applied before first instruction",
           "payload CRC verified before control transfer"],
    "N1": ["PIC or relocation stream applied at any 4-byte-aligned base",
           "GOT base register bound before entry",
           "per-content digest verified"],
    "P1": ["demand fetch from a non-executable store through a window",
           "relocation of a page when it lands at a different window slot",
           "a page fault that cannot escape as an infinite loop"],
    "B0": ["interpreter present", "bytecode version handshake",
           "no native pointer ever dereferenced on the platform's behalf"],
}

# what the v1 format demands of a *loader*, in bytes of code, is not stated
# anywhere; v2 states it as an obligation and a bootloader budget.
BOOTLOADER_BUDGET_BYTES = 10240        # kern's kboot class
MAX_HEADER_BYTES = MAX_HEADER
HEADER_READS_FOR_BOOTLOADER = MAX_HEADER // 256 + 1


def obligations(platform: Platform, cls: str):
    return PROFILES.get(cls, [])
