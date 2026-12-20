#!/usr/bin/env python3
"""
FARAD Realtime eXecutable (KRX) Binary Container Packaging Tool.
Normative implementation of KRX-ABI 2.5.0 / 3.2.0 (§1, §5, §6, §7, §8, §12).
Generates strictly aligned, CRC32-verified .pkg binary packages for ARM Cortex-M0+.
"""

import argparse
import os
import struct
import sys
import zlib

KRX_IDENT = bytes([0xC0, 0xDE, 0x01, 0xFE])
FORMAT_VERSION = 0x05  # 2.5.0
KRX_SEAL_KEY = b"KERN-KRX-SEAL-V2"
KRX_SEAL_DOMAIN = b"KRX-SEAL-V1"
PRIVILEGED_CAP_NAMES = ("FACTORY_CALIB", "RAW_PERIPHERAL", "STORAGE_ADMIN")


def _ascon_permute(s: list[int], rounds: int) -> None:
    x0, x1, x2, x3, x4 = s
    m = 0xFFFFFFFFFFFFFFFF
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


def compute_ascon128_mac(key: bytes, nonce: bytes, aad: bytes, msg: bytes) -> bytes:
    """Bit-exact NIST SP 800-232 Ascon-128 MAC matching `crypto::ascon::Ascon128::compute_mac`."""
    k0 = int.from_bytes(key[:8], "big")
    k1 = int.from_bytes(key[8:16], "big")
    n0 = int.from_bytes(nonce[:8], "big")
    n1 = int.from_bytes(nonce[8:16], "big")
    s = [0x80400C0600000000, k0, k1, n0, n1]
    _ascon_permute(s, 12)
    s[3] ^= k0
    s[4] ^= k1
    if aad:
        for i in range(0, len(aad) - (len(aad) % 8), 8):
            s[0] ^= int.from_bytes(aad[i : i + 8], "big")
            _ascon_permute(s, 6)
        rem_ad = aad[(len(aad) // 8) * 8 :]
        pad_ad = bytearray(8)
        pad_ad[: len(rem_ad)] = rem_ad
        pad_ad[len(rem_ad)] = 0x80
        s[0] ^= int.from_bytes(pad_ad, "big")
        _ascon_permute(s, 6)
    s[4] ^= 1
    for i in range(0, len(msg) - (len(msg) % 8), 8):
        s[0] ^= int.from_bytes(msg[i : i + 8], "big")
        _ascon_permute(s, 6)
    rem_m = msg[(len(msg) // 8) * 8 :]
    pad_m = bytearray(8)
    pad_m[: len(rem_m)] = rem_m
    pad_m[len(rem_m)] = 0x80
    s[0] ^= int.from_bytes(pad_m, "big")
    s[1] ^= k0
    s[2] ^= k1
    _ascon_permute(s, 12)
    s[3] ^= k0
    s[4] ^= k1
    return s[3].to_bytes(8, "big") + s[4].to_bytes(8, "big")

# Resident arena limits (must match `TRANSIENT_ARENA_BYTES` and `ZONE_A_MAX_BYTES` in firmware).
RESIDENT_ARENA_BYTES = 6144
ZONE_A_ARENA_BYTES = 4096
# Scratch reserve at top of TRANSIENT_ARENA when a resident app also exports services.
LOADER_SCRATCH_RESERVE_BYTES = 512 + 160

# KRX Classes
CLASS_NATIVE = 0
CLASS_PAGED = 1
CLASS_VM = 2
CLASS_DECLARE = 3

CLASS_NAMES = {
    CLASS_NATIVE: "Native",
    CLASS_PAGED: "Paged",
    CLASS_VM: "VMachine",
    CLASS_DECLARE: "Declare",
}

# KRX Execution Types
EXEC_APP = 1
EXEC_SERVICE = 2
EXEC_DAEMON = 3
EXEC_DRIVER = 4
EXEC_MODULE = 5

EXEC_TYPE_NAMES = {
    EXEC_APP: "App",
    EXEC_SERVICE: "Service",
    EXEC_DAEMON: "Daemon",
    EXEC_DRIVER: "Driver",
    EXEC_MODULE: "Module",
}

# Lifecycle Flags
FLAG_STARTUP = 1 << 0
FLAG_PERSISTENT = 1 << 1
FLAG_RESTART_ON_FAIL = 1 << 2
FLAG_SINGLETON = 1 << 3
FLAG_AUTO_UPDATE_OK = 1 << 4
FLAG_RTC = 1 << 5

# KRX Runtime Profiles (wire codes)
PROFILE_N0_FIXED = 0x10
RETIRED_PROFILE_P0 = 0x11  # Retired: StructuredPaged / LeafMap — rejected by packer & verifier
PROFILE_N1_PIC = 0x12
PROFILE_P1_PAGED = 0x13
PROFILE_V0_VM = 0x20
PROFILE_D0_DECLARE = 0x30
PROFILE_F0_FLOW = 0x31

PROFILE_NAMES = {
    PROFILE_N0_FIXED: "fixed (0x10)",
    PROFILE_N1_PIC: "resident (0x12)",
    PROFILE_P1_PAGED: "paged (0x13)",
    PROFILE_V0_VM: "vm (0x20)",
    PROFILE_D0_DECLARE: "declare (0x30)",
    PROFILE_F0_FLOW: "flow (0x31)",
}

RUNTIME_MODES = {
    "resident": (CLASS_NATIVE, PROFILE_N1_PIC),
    "paged": (CLASS_PAGED, PROFILE_P1_PAGED),
    "fixed": (CLASS_NATIVE, PROFILE_N0_FIXED),
    "declare": (CLASS_DECLARE, PROFILE_D0_DECLARE),
    # Legacy aliases (accepted during migration)
    "n1": (CLASS_NATIVE, PROFILE_N1_PIC),
    "p1": (CLASS_PAGED, PROFILE_P1_PAGED),
    "n0": (CLASS_NATIVE, PROFILE_N0_FIXED),
    "d0": (CLASS_DECLARE, PROFILE_D0_DECLARE),
}


def resolve_runtime_mode(mode: str) -> tuple[int, int]:
    """Resolve an architecture-agnostic runtime mode ('resident', 'paged', 'fixed', 'declare')."""
    key = mode.strip().lower()
    if key == "p0":
        raise ValueError("Runtime mode 'p0' (StructuredPaged / LeafMap) is retired; use 'paged' instead.")
    if key not in RUNTIME_MODES:
        raise ValueError(f"Unknown KRX runtime mode '{mode}'; expected one of: resident, paged, fixed, declare")
    return RUNTIME_MODES[key]

# Section IDs
SEC_IDENTITY = 0x0001
SEC_EXECUTION = 0x0002
SEC_CAP_IMPORTS = 0x0003
SEC_ASSETS = 0x0004
SEC_BLOCK_MAP = 0x0005
SEC_SERVICE_EXPORTS = 0x0006
SEC_CONFIG = 0x0007
SEC_SEAL = 0x0008
SEC_TYPE_LIFECYCLE = 0x0009
SEC_LEAF_MAP = 0x000A
SEC_ACTIONS = 0x000B

SEC_NAMES = {
    SEC_IDENTITY: "Identity",
    SEC_EXECUTION: "Execution",
    SEC_CAP_IMPORTS: "CapImports",
    SEC_ASSETS: "Assets",
    SEC_BLOCK_MAP: "BlockMap",
    SEC_SERVICE_EXPORTS: "ServiceExports",
    SEC_CONFIG: "Config",
    SEC_SEAL: "Seal",
    SEC_TYPE_LIFECYCLE: "TypeLifecycle",
    SEC_LEAF_MAP: "LeafMap",
    SEC_ACTIONS: "Actions",
}

SDK_HEADER = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "sdk", "c", "krx_ops.h")


def sdk_names(prefix: str) -> dict[str, int]:
    """Identifiers `<prefix>_<NAME>` from the generated SDK header (`./farad abi`), keyed by NAME."""
    names = {}
    with open(SDK_HEADER) as f:
        for line in f:
            parts = line.split(None, 2)
            if len(parts) == 3 and parts[0] == "#define" and parts[1].startswith(prefix + "_"):
                expr = parts[2].split("/*")[0].strip().replace("u", "")
                names[parts[1][len(prefix) + 1 :]] = eval(expr, {"__builtins__": {}})
    return names


def resolve_mask(prefix: str, value) -> int:
    """Accept an integer, or `|`-separated / listed identifier names from the SDK header."""
    if isinstance(value, int):
        return value
    items = value if isinstance(value, list) else value.split("|")
    try:
        return int(items[0], 0) if len(items) == 1 else sum(int(i, 0) for i in items)
    except ValueError:
        pass
    table = sdk_names(prefix)
    mask = 0
    for item in items:
        key = item.strip().upper()
        if key not in table:
            raise SystemExit(f"ERROR: unknown {prefix}_{key}; see sdk/c/krx_ops.h")
        mask |= table[key]
    return mask


def align4(data: bytearray) -> bytearray:
    pad = (4 - (len(data) % 4)) % 4
    if pad:
        data.extend(b"\x00" * pad)
    return data


class KrxPackageBuilder:
    def __init__(self, name: str, app_class: int, profile: int):
        if profile == RETIRED_PROFILE_P0:
            raise ValueError("Retired P0 profile (0x11) cannot be packed; use runtime = 'paged' (0x13).")
        self.name = name
        self.app_class = app_class
        self.profile = profile
        self.exec_type = EXEC_APP
        self.type_flags = 0
        self.version = (1, 0, 0)
        self.author = b"KERN-TEAM"
        self.icon_asset = 1
        self.min_abi = sdk_names("KRX_ABI")["VERSION"]
        self.link_base = 0
        self.entry_point = 0
        self.min_stack = 128
        self.min_heap = 0
        self.page_size = 1024
        self.cache_blocks = 2
        self.got_offset = 0
        self.reloc_offset = 0
        self.reloc_count = 0
        self.auto_page = False
        self.caps = resolve_mask("KRX_CAP", "DISPLAY_DIRECT|KEYPAD")
        self.payload = bytearray()
        self.cap_imports = []
        self.block_map = []
        self.block_files = []
        self.resident_payload_size = 0
        self.service_exports = []
        self.actions = []
        self.cfg_bytes = 16
        self.settings = []
        self.assets = bytearray()
        self.sign = False
        self.seal_key = KRX_SEAL_KEY

    def set_identity(self, name: str, author: str = "KERN-TEAM", version=(1, 0, 0), icon_asset: int = 1):
        self.name = name
        self.author = author.encode("utf-8")[:12]
        self.version = version
        self.icon_asset = icon_asset

    def set_lifecycle(self, exec_type: int = EXEC_APP, flags: int = 0):
        self.exec_type = exec_type
        self.type_flags = flags

    def set_execution(
        self,
        entry_point: int,
        link_base: int = 0,
        got_offset: int = 0,
        min_stack: int = 128,
        min_heap: int = 0,
        page_size: int = 1024,
        cache_blocks: int = 2,
    ):
        self.entry_point = entry_point
        self.link_base = link_base
        self.got_offset = got_offset
        self.min_stack = min_stack
        self.min_heap = min_heap
        self.page_size = page_size
        self.cache_blocks = cache_blocks

    def add_cap_import(self, interface_id: int, slot_idx: int, min_abi: int = 1, mandatory: bool = True):
        flags = 0x0001 if mandatory else 0x0000
        self.cap_imports.append((interface_id, min_abi, flags, slot_idx))

    def add_block(self, block_id: int, size: int, flash_offset: int, flags: int = 0):
        self.block_map.append((block_id, flags, size, flash_offset))

    def add_block_file(self, block_id: int, file_path: str, flags: int = 0):
        with open(file_path, "rb") as f:
            data = f.read()
        self.block_files.append((block_id, flags, data))

    def add_service_export(self, interface_id: int, vtable_offset: int, abi_version: int = 1, pinned: bool = False):
        flags = 0x0001 if pinned else 0x0000
        self.service_exports.append((interface_id, abi_version, vtable_offset, flags))

    def add_action(self, action_id: int, scope_mask: int, label: str, flags: int = 0):
        self.actions.append((action_id & 0xFFFF, scope_mask & 0xFF, flags & 0xFF, label.encode("utf-8")[:12]))

    def add_setting(self, offset: int, kind: int, default_v: int, min_v: int, max_v: int, step: int, label: str, aux: str = "", flags: int = 0):
        self.settings.append((offset & 0xFF, kind & 0xFF, flags & 0xFF, step & 0xFF, default_v, min_v, max_v, label, aux))

    def add_icon_ascii(self, kind: int, width: int, height: int, art: str):
        """Pack an ASCII-art (`#` / `.`) icon bitmap into `SEC_ASSETS (0x0004)`."""
        rows = [ln.strip() for ln in art.strip().splitlines() if ln.strip() and not ln.strip().startswith("//")]
        if len(rows) != height or any(len(r) != width for r in rows):
            raise SystemExit(f"ERROR: icon art for {width}x{height} has dimensions {len(rows)}x{[len(r) for r in rows]}")
        bits = bytearray()
        for r in rows:
            val = 0
            for x, ch in enumerate(r):
                if ch == "#":
                    val |= 1 << (width - 1 - x)
            if width <= 8:
                bits.append(val & 0xFF)
            else:
                bits.extend(struct.pack(">H", val & 0xFFFF))
        self.assets.extend(struct.pack("<BBBB", kind & 0xFF, width & 0xFF, height & 0xFF, len(bits) & 0xFF))
        self.assets.extend(bits)
        align4(self.assets)

    def add_raw_asset(self, kind: int, width: int, height: int, data: bytes):
        """Pack a raw binary media blob (<= 255 B, e.g. streamed font atlas) into `SEC_ASSETS (0x0004)`."""
        if len(data) > 255:
            raise SystemExit(f"ERROR: SEC_ASSETS blob kind={kind} exceeds 255 B ({len(data)} B)")
        self.assets.extend(struct.pack("<BBBB", kind & 0xFF, width & 0xFF, height & 0xFF, len(data) & 0xFF))
        self.assets.extend(data)
        align4(self.assets)

    def set_payload(self, payload_data: bytes):
        self.payload = bytearray(payload_data)

    def add_delta_relocs(self, reloc_offsets: list[int]):
        """Encode relocation offsets into delta relocation stream v2 with 16-bit escapes."""
        if not reloc_offsets:
            return
        relocs = sorted(reloc_offsets)
        stream = bytearray()
        prev = 0
        for off in relocs:
            delta = off - prev
            prev = off
            if delta < 0xFF:
                stream.append(delta)
            else:
                stream.append(0xFF)
                stream.extend(struct.pack("<H", delta))
        stream.append(0)  # Terminal byte

        self.reloc_offset = len(self.payload)
        self.reloc_count = len(relocs)
        self.payload.extend(stream)
        align4(self.payload)

    def build(self) -> bytes:
        string_pool = bytearray()

        def add_string(s: str) -> int:
            nonlocal string_pool
            offset = len(string_pool)
            string_pool.extend(s.encode("utf-8") + b"\x00")
            return offset

        name_str_offset = add_string(self.name)
        setting_pool_offs = []
        for s in self.settings:
            l_off = add_string(s[7])
            if s[1] == 1 and s[8]:
                a_off = len(string_pool)
                string_pool.extend(s[8].replace("|", "\x00").encode("utf-8") + b"\x00\x00")
            elif s[8]:
                a_off = add_string(s[8])
            else:
                a_off = 0xFFFF
            setting_pool_offs.append((l_off, a_off))

        # Pre-compute total_header_len to resolve block flash offsets
        if self.block_files:
            num_blocks = len(self.block_files)
        elif self.block_map:
            num_blocks = len(self.block_map)
        elif self.auto_page and self.app_class == CLASS_PAGED and len(self.payload) > 0:
            step = self.page_size if self.page_size in (512, 1024) else 1024
            num_blocks = (len(self.payload) + step - 1) // step
        else:
            num_blocks = 0

        # Canonical section sizing: Identity (44), TypeLifecycle (16), Execution (32)
        sec_sizes = [
            4 + 40,  # Identity
            4 + 12,  # TypeLifecycle
            4 + 28,  # Execution
        ]
        if self.cap_imports:
            sec_sizes.append(4 + len(self.cap_imports) * 8)
        if num_blocks > 0:
            sec_sizes.append(4 + num_blocks * 8)
        if self.service_exports:
            sec_sizes.append(4 + len(self.service_exports) * 16)
        if self.actions:
            sec_sizes.append(4 + len(self.actions) * 16)
        priv_mask = 0
        cap_tbl = sdk_names("KRX_CAP")
        for pname in PRIVILEGED_CAP_NAMES:
            if pname in cap_tbl:
                priv_mask |= cap_tbl[pname]
        need_seal = self.sign or ((self.caps & priv_mask) != 0)

        if self.settings:
            sec_sizes.append(4 + 16 + len(self.settings) * 16)
        if need_seal:
            sec_sizes.append(4 + 32)
        if self.assets:
            sec_sizes.append(4 + len(self.assets))

        sec_hdr_len = 0
        for sz in sec_sizes:
            sec_hdr_len += sz
            pad = (4 - (sz % 4)) % 4
            sec_hdr_len += pad

        str_pool_off = 24 + sec_hdr_len
        tot_hdr = str_pool_off + len(string_pool)
        h_pad = (4 - (tot_hdr % 4)) % 4
        tot_hdr += h_pad

        # Resolve block files into payload with exact flash offsets (preserving any resident root)
        if self.block_files:
            root_data = bytes(self.payload) if len(self.payload) > 2 else b""
            self.resident_payload_size = len(root_data)
            self.payload = bytearray(root_data)
            if root_data and self.got_offset == 0:
                self.got_offset = (len(root_data) + 7) & ~7
            self.block_map = []
            cur_flash_off = tot_hdr + len(root_data)
            for block_id, flags, bdata in self.block_files:
                pad = (4 - (len(self.payload) % 4)) % 4
                self.payload.extend(b"\x00" * pad)
                cur_flash_off += pad
                self.block_map.append((block_id, flags, len(bdata), cur_flash_off))
                self.payload.extend(bdata)
                cur_flash_off += len(bdata)
        elif self.auto_page and self.app_class == CLASS_PAGED and len(self.payload) > 0:
            step = self.page_size if self.page_size in (512, 1024) else 1024
            raw_payload = bytes(self.payload)
            self.payload = bytearray()
            self.block_map = []
            cur_flash_off = tot_hdr
            for i in range(0, len(raw_payload), step):
                chunk = raw_payload[i : i + step]
                bid = len(self.block_map)
                pad = (4 - (len(self.payload) % 4)) % 4
                self.payload.extend(b"\x00" * pad)
                cur_flash_off += pad
                self.block_map.append((bid, 0, len(chunk), cur_flash_off))
                self.payload.extend(chunk)
                cur_flash_off += len(chunk)

        # Build Canonical Section Sequence:
        # 1. Identity -> 2. TypeLifecycle -> 3. Execution -> 4. CapImports -> 5. BlockMap -> 6. LeafMap -> 7. ServiceExports
        sections = []

        # 1. Identity Section (40 bytes body)
        ident_body = bytearray()
        author_bytes = self.author.ljust(12, b"\x00")[:12]
        ident_body.extend(struct.pack("<H", 0))  # name_str offset (filled after sizing)
        ident_body.extend(bytes([self.version[0], self.version[1], self.version[2]]))
        ident_body.extend(struct.pack("<H", self.min_abi))
        ident_body.extend(author_bytes)
        ident_body.extend(struct.pack("<I", 0x67000000))  # timestamp
        ident_body.extend(struct.pack("<H", self.icon_asset))
        ident_body.extend(struct.pack("<H", 0))           # flags
        ident_body.extend(b"\x00" * 13)                   # reserved
        assert len(ident_body) == 40
        sections.append((SEC_IDENTITY, ident_body))

        # 2. Type & Lifecycle Section (12 bytes body) - Placed 2nd for fast 80-byte header cataloging
        type_body = bytearray()
        type_body.append(self.exec_type)
        type_body.append(self.type_flags)
        type_body.append(1)  # stack_cost
        type_body.append(0)  # restart_budget
        type_body.extend(b"\x00" * 4)  # depends_count, provides_count, hw_claim_count, restart_policy
        type_body.extend(struct.pack("<I", self.caps))
        assert len(type_body) == 12
        sections.append((SEC_TYPE_LIFECYCLE, type_body))

        # 3. Execution Section (28 bytes body)
        exec_body = bytearray()
        exec_body.extend(struct.pack("<H", self.min_stack))
        exec_body.extend(struct.pack("<H", self.min_heap))
        page_sz = self.page_size if self.app_class == CLASS_PAGED else 0
        cache_blks = self.cache_blocks if self.app_class == CLASS_PAGED else 0
        exec_body.extend(struct.pack("<H", page_sz))
        exec_body.append(cache_blks)
        exec_body.append(0)  # dma_burst_size
        exec_body.extend(struct.pack("<I", self.entry_point))
        payload_size = self.resident_payload_size if self.resident_payload_size > 0 else len(self.payload)
        exec_body.extend(struct.pack("<I", payload_size))
        exec_body.extend(struct.pack("<H", self.reloc_offset))
        exec_body.extend(struct.pack("<H", self.reloc_count))
        got_off = self.got_offset
        if got_off == 0 and self.app_class in (CLASS_NATIVE, CLASS_PAGED):
            got_off = (payload_size + 3) & ~3
        exec_body.extend(struct.pack("<H", got_off))
        exec_body.extend(struct.pack("<H", 0))  # rt_pin_mask
        exec_body.extend(struct.pack("<H", 0))  # max_fault_latency_us
        exec_body.append(self.profile)          # reserved[0] = explicit profile
        exec_body.append(0)                     # reserved[1]
        assert len(exec_body) == 28
        sections.append((SEC_EXECUTION, exec_body))

        # 4. CapImports Section (if present)
        if self.cap_imports:
            cap_body = bytearray()
            for iface_id, min_abi, flags, slot_idx in self.cap_imports:
                cap_body.extend(struct.pack("<HHHH", iface_id, min_abi, flags, slot_idx))
            sections.append((SEC_CAP_IMPORTS, cap_body))

        # 5. BlockMap Section (if present)
        if self.block_map:
            block_body = bytearray()
            for block_id, flags, size, flash_off in self.block_map:
                block_body.append(block_id)
                block_body.append(flags)
                block_body.extend(struct.pack("<H", size))
                block_body.extend(struct.pack("<I", flash_off))
            sections.append((SEC_BLOCK_MAP, block_body))

        # 6. ServiceExports Section (if present, 16 bytes per entry)
        if self.service_exports:
            export_body = bytearray()
            for iface_id, abi_ver, vtable_off, flags in self.service_exports:
                export_body.extend(struct.pack("<HHIH", iface_id, abi_ver, vtable_off, flags))
                export_body.extend(b"\x00" * 6)
            assert len(export_body) % 16 == 0
            sections.append((SEC_SERVICE_EXPORTS, export_body))

        # 8. Config Section (if present, 16B header + 16B per item)
        cfg_body = None
        if self.settings:
            cfg_body = bytearray()
            cfg_body.extend(struct.pack("<HBBI", 1, len(self.settings), self.cfg_bytes, 0))
            cfg_body.extend(b"\x00" * 8)
            for idx, s in enumerate(self.settings):
                cfg_body.extend(struct.pack("<BBBBhhhHHH", s[0], s[1], s[2], s[3], s[4], s[5], s[6], 0, 0, 0))
            sections.append((SEC_CONFIG, cfg_body))

        # 9. Actions Section (if present, 16 bytes per entry)
        if self.actions:
            act_body = bytearray()
            for action_id, scope_mask, aflags, label_bytes in self.actions:
                act_body.extend(struct.pack("<HBB", action_id, scope_mask, aflags))
                act_body.extend(label_bytes.ljust(12, b"\x00")[:12])
            assert len(act_body) % 16 == 0
            sections.append((SEC_ACTIONS, act_body))

        # 9b. Cryptographic Capability & Payload Seal (`SEC_SEAL = 0x0008`, 32 bytes)
        payload_crc = zlib.crc32(self.payload) & 0xFFFFFFFF
        if need_seal:
            seal_prefix = struct.pack(
                "<BBHIIHBB",
                1,                  # version
                1,                  # alg = Ascon-128-MAC
                0,                  # flags
                self.caps,
                payload_crc,
                self.min_abi,
                self.exec_type,
                self.profile,
            )
            assert len(seal_prefix) == 16
            nonce = self.name.encode("utf-8")[:16].ljust(16, b"\x00")
            seal_tag = compute_ascon128_mac(self.seal_key, nonce, KRX_SEAL_DOMAIN, seal_prefix)
            sections.append((SEC_SEAL, seal_prefix + seal_tag))

        # 10. Assets Section (if present, self-contained package icons & bitmaps)
        if self.assets:
            sections.append((SEC_ASSETS, bytes(self.assets)))

        # Calculate section headers offset
        # Preamble is 24 bytes (KRX_IDENT..link_base)
        preamble_len = 24
        sec_header_len = 0
        for sec_id, sec_body in sections:
            sec_header_len += 4 + len(sec_body)
            pad = (4 - (len(sec_body) % 4)) % 4
            sec_header_len += pad

        str_pool_offset = preamble_len + sec_header_len
        # Fixup name_str offset in Identity Section and Config string pool offsets
        ident_body[0:2] = struct.pack("<H", str_pool_offset + name_str_offset)
        if cfg_body is not None:
            for idx, (l_off, a_off) in enumerate(setting_pool_offs):
                base = 16 + idx * 16
                cfg_body[base + 10 : base + 12] = struct.pack("<H", str_pool_offset + l_off)
                cfg_body[base + 12 : base + 14] = struct.pack("<H", 0 if a_off == 0xFFFF else str_pool_offset + a_off)

        total_header_len = str_pool_offset + len(string_pool)
        # Pad total header to 4-byte boundary
        hdr_pad = (4 - (total_header_len % 4)) % 4
        total_header_len += hdr_pad
        assert total_header_len == tot_hdr, f"Precomputed header len {tot_hdr} != actual {total_header_len}"
        if total_header_len > 768:
            raise ValueError(
                f"KRX header too large: {total_header_len} B exceeds KrxPreamble::MAX_HEADER_SIZE (768 B); "
                f"reduce paged leaf count or move bulk data to /user/."
            )

        # Serialize Section Headers
        encoded_sections = bytearray()
        for sec_id, sec_body in sections:
            sec_len = 4 + len(sec_body)
            encoded_sections.extend(struct.pack("<HH", sec_id, sec_len))
            encoded_sections.extend(sec_body)
            align4(encoded_sections)

        header_content = encoded_sections + string_pool + (b"\x00" * hdr_pad)
        header_crc = zlib.crc32(header_content) & 0xFFFFFFFF

        # Build 24-byte Preamble
        preamble = bytearray()
        preamble.extend(KRX_IDENT)
        preamble.append(self.app_class)
        preamble.append(FORMAT_VERSION)
        preamble.extend(struct.pack("<H", len(sections)))
        preamble.extend(struct.pack("<H", total_header_len))
        preamble.extend(struct.pack("<H", 0))  # flags
        preamble.extend(struct.pack("<I", payload_crc))
        preamble.extend(struct.pack("<I", header_crc))
        preamble.extend(struct.pack("<I", self.link_base))
        assert len(preamble) == 24

        full_package = preamble + header_content + self.payload
        return bytes(full_package)


def verify_package(package_bytes: bytes) -> dict:
    """Rigorous pre-flight verification of a packed KRX binary."""
    if len(package_bytes) < 24:
        raise ValueError("Package is shorter than normative preamble size (24 B)")
    if package_bytes[:4] != KRX_IDENT:
        raise ValueError(f"Invalid KRX format identifier: {package_bytes[:4].hex()}")

    app_class = package_bytes[4]
    version = package_bytes[5]
    if version == 0 or version > 5:
        raise ValueError(f"Unsupported KRX format version: {version}")

    section_count, total_header_len, flags, payload_crc, header_crc, link_base = struct.unpack(
        "<HHHIII", package_bytes[6:24]
    )
    if total_header_len < 24 or (total_header_len & 3) != 0:
        raise ValueError(f"Unaligned or invalid total header length: {total_header_len}")
    if len(package_bytes) < total_header_len:
        raise ValueError(f"Truncated file: size {len(package_bytes)} < header {total_header_len}")

    header_content = package_bytes[24:total_header_len]
    actual_hdr_crc = zlib.crc32(header_content) & 0xFFFFFFFF
    if header_crc != 0 and actual_hdr_crc != header_crc:
        raise ValueError(f"Header CRC32 mismatch: expected 0x{header_crc:08X}, calculated 0x{actual_hdr_crc:08X}")

    payload = package_bytes[total_header_len:]
    actual_payload_crc = zlib.crc32(payload) & 0xFFFFFFFF
    if payload_crc != 0 and actual_payload_crc != payload_crc:
        raise ValueError(f"Payload CRC32 mismatch: expected 0x{payload_crc:08X}, calculated 0x{actual_payload_crc:08X}")

    # Inspect sections
    offset = 24
    seen_sections = []
    profile_code = None
    exec_type = EXEC_APP
    exec_payload_size = len(payload)
    exec_min_heap = 0
    exec_got_offset = 0
    has_service_exports = False
    while offset + 4 <= total_header_len:
        sec_id, sec_len = struct.unpack("<HH", package_bytes[offset : offset + 4])
        if sec_id not in SEC_NAMES:
            break  # string pool reached
        if sec_len < 4 or offset + sec_len > total_header_len:
            raise ValueError(f"Invalid section 0x{sec_id:04X} length: {sec_len}")
        if sec_id == SEC_LEAF_MAP:
            raise ValueError("Retired P0 LeafMap section (0x000A) is unsupported; rebuild with runtime = 'paged'.")
        if sec_id == SEC_EXECUTION and sec_len >= 32:
            body = package_bytes[offset + 4 : offset + 32]
            _min_stack, exec_min_heap, _page_sz, _cache_blks, _dma, _entry, exec_payload_size, _ro, _rc, exec_got_offset = (
                struct.unpack_from("<HHHBBIIHHH", body, 0)
            )
            profile_code = body[26]
            if profile_code == RETIRED_PROFILE_P0:
                raise ValueError("Retired P0 profile (0x11) is unsupported; rebuild with runtime = 'paged'.")
        elif sec_id == SEC_TYPE_LIFECYCLE and sec_len >= 8:
            exec_type = package_bytes[offset + 4]
        elif sec_id == SEC_SERVICE_EXPORTS and sec_len > 4:
            has_service_exports = True
        seen_sections.append((sec_id, SEC_NAMES.get(sec_id, f"0x{sec_id:04X}"), sec_len))
        offset += (sec_len + 3) & ~3

    # Enforce exact resident arena bounds matching `src/firmware/src/runtime/loader.rs`.
    is_resident = profile_code in (PROFILE_N0_FIXED, PROFILE_N1_PIC) or (
        profile_code is None and app_class == CLASS_NATIVE
    )
    if is_resident:
        is_bg = exec_type in (EXEC_SERVICE, EXEC_DAEMON, EXEC_DRIVER)
        if is_bg:
            slot_bytes = max(exec_payload_size, exec_got_offset + 16) + exec_min_heap
            aligned = (slot_bytes + 7) & ~7
            if aligned > ZONE_A_ARENA_BYTES:
                kind = EXEC_TYPE_NAMES.get(exec_type, "Background")
                raise ValueError(
                    f"background {kind} footprint {aligned} B "
                    f"(payload {exec_payload_size} B + heap/BSS {exec_min_heap} B) "
                    f"exceeds {ZONE_A_ARENA_BYTES} B Zone A arena"
                )
        else:
            limit = RESIDENT_ARENA_BYTES - (LOADER_SCRATCH_RESERVE_BYTES if has_service_exports else 0)
            footprint = exec_payload_size + exec_min_heap
            if exec_payload_size > limit or exec_got_offset >= limit:
                raise ValueError(
                    f"resident payload {exec_payload_size} B (GOT @ {exec_got_offset} B) "
                    f"exceeds {limit} B arena; switch to runtime = 'paged' with auto_page = true"
                )
            if footprint > limit:
                raise ValueError(
                    f"resident footprint {footprint} B (payload {exec_payload_size} B + "
                    f"heap/BSS {exec_min_heap} B) exceeds {limit} B arena; "
                    f"switch to runtime = 'paged' with auto_page = true"
                )

    return {
        "class": app_class,
        "class_name": CLASS_NAMES.get(app_class, f"Unknown ({app_class})"),
        "profile": profile_code,
        "runtime": PROFILE_NAMES.get(profile_code, f"Unknown ({profile_code})"),
        "version": version,
        "sections": seen_sections,
        "header_len": total_header_len,
        "header_crc": header_crc,
        "payload_len": len(payload),
        "payload_crc": payload_crc,
    }


def main():
    parser = argparse.ArgumentParser(description="KRX Executable Packaging Tool")
    parser.add_argument("output", help="Output .pkg file path")
    parser.add_argument("--name", default="App", help="Application display name")
    parser.add_argument("--author", default="KERN-TEAM", help="Author name")
    parser.add_argument(
        "--runtime",
        "--profile",
        dest="runtime",
        choices=["resident", "paged", "fixed", "declare", "n0", "n1", "p1", "d0"],
        default="resident",
        help="KRX runtime mode (resident, paged, fixed, declare)",
    )
    parser.add_argument(
        "--type",
        choices=["app", "service", "daemon", "driver", "module"],
        default="app",
        help="KRX execution type (§5.2 / Chapter 11)",
    )
    parser.add_argument("--startup", action="store_true", help="Mark package with FLAG_STARTUP (boot auto-start)")
    parser.add_argument("--persistent", action="store_true", help="Mark package with FLAG_PERSISTENT (exempt from reaper)")
    parser.add_argument("--singleton", action="store_true", help="Mark package with FLAG_SINGLETON (single instance)")
    parser.add_argument("--restart-on-fail", action="store_true", help="Mark package with FLAG_RESTART_ON_FAIL")
    parser.add_argument("--icon", type=lambda x: resolve_mask("KRX_ICON", x), default=1, help="Icon: KRX_ICON_* name or ID")
    parser.add_argument("--version", default="1.0.0", help="Package semantic version (e.g. 1.2.0)")
    parser.add_argument("--payload", help="Binary payload input file")
    parser.add_argument("--entry", type=lambda x: int(x, 0), default=0, help="Entry point offset")
    parser.add_argument("--link-base", type=lambda x: int(x, 0), default=0, help="Link base VMA")
    parser.add_argument("--got-offset", type=lambda x: int(x, 0), default=0, help="GOT offset")
    parser.add_argument("--min-stack", type=int, default=128, help="Minimum stack bytes")
    parser.add_argument("--min-heap", type=int, default=0, help="Minimum heap bytes (0 for no_std)")
    parser.add_argument("--page-size", type=lambda x: int(x, 0), default=1024, help="Page/block size")
    parser.add_argument("--cache-blocks", type=int, default=2, help="Number of cache blocks")
    parser.add_argument("--auto-page", action="store_true", help="Automatically partition continuous payload into page-sized demand blocks")
    parser.add_argument("--caps", type=lambda x: resolve_mask("KRX_CAP", x), default=None, help="Capabilities: `|`-separated KRX_CAP_* names or a bitmask")
    parser.add_argument("--block", action="append", default=[], help="Add demand block: <id>:<path>")
    parser.add_argument(
        "--service-export",
        action="append",
        default=[],
        help="Export service: <iface_id>:<vtable_offset>[:abi_ver][:pinned]",
    )
    parser.add_argument(
        "--cap-import",
        action="append",
        default=[],
        help="Import capability: <iface_id>:<slot_idx>[:min_abi][:mandatory]",
    )
    parser.add_argument(
        "--action",
        action="append",
        default=[],
        help="Declare action: <action_id>:<KRX_SCOPE_* names or mask>:<label>[:flags]",
    )
    parser.add_argument("--cfg-bytes", type=int, default=16, help="App preference struct size in bytes")
    parser.add_argument(
        "--setting",
        action="append",
        default=[],
        help="Declare app setting: <offset>:<toggle|choice|range>:<def>:<min>:<max>:<step>:<label>[:aux]",
    )
    parser.add_argument("--sign", action="store_true", help="Emit Ascon-128 SEC_SEAL section")
    parser.add_argument("--verify", action="store_true", help="Print detailed verification report")

    args = parser.parse_args()

    type_map = {
        "app": EXEC_APP,
        "service": EXEC_SERVICE,
        "daemon": EXEC_DAEMON,
        "driver": EXEC_DRIVER,
        "module": EXEC_MODULE,
    }

    app_class, profile_code = resolve_runtime_mode(args.runtime)
    builder = KrxPackageBuilder(args.name, app_class, profile_code)
    builder.auto_page = args.auto_page
    builder.sign = args.sign

    ver_parts = [int(p) for p in args.version.split(".")[:3]]
    while len(ver_parts) < 3:
        ver_parts.append(0)
    builder.set_identity(args.name, args.author, tuple(ver_parts), args.icon)

    flags = 0
    if args.startup:
        flags |= FLAG_STARTUP
    if args.persistent:
        flags |= FLAG_PERSISTENT
    if args.singleton:
        flags |= FLAG_SINGLETON
    if args.restart_on_fail:
        flags |= FLAG_RESTART_ON_FAIL

    builder.set_lifecycle(type_map[args.type], flags)

    builder.set_execution(
        entry_point=args.entry,
        link_base=args.link_base,
        got_offset=args.got_offset,
        min_stack=args.min_stack,
        min_heap=args.min_heap,
        page_size=args.page_size,
        cache_blocks=args.cache_blocks,
    )

    if args.caps is not None:
        builder.caps = args.caps

    if args.payload and os.path.exists(args.payload):
        with open(args.payload, "rb") as f:
            builder.set_payload(f.read())
    else:
        # Default minimal NOP Thumb-1 payload: bx lr (0x4770)
        builder.set_payload(struct.pack("<H", 0x4770))

    for item in args.block:
        parts = item.split(":", 1)
        bid = int(parts[0], 0)
        bpath = parts[1]
        builder.add_block_file(bid, bpath)

    for item in args.service_export:
        parts = item.split(":")
        iface_id = int(parts[0], 0)
        vtable_off = int(parts[1], 0)
        abi_ver = int(parts[2], 0) if len(parts) > 2 else 1
        pinned = bool(int(parts[3], 0)) if len(parts) > 3 else False
        builder.add_service_export(iface_id, vtable_off, abi_ver, pinned)

    for item in args.cap_import:
        parts = item.split(":")
        iface_id = int(parts[0], 0)
        slot_idx = int(parts[1], 0)
        min_abi = int(parts[2], 0) if len(parts) > 2 else 1
        mandatory = bool(int(parts[3], 0)) if len(parts) > 3 else True
        builder.add_cap_import(iface_id, slot_idx, min_abi, mandatory)

    for item in args.action:
        parts = item.split(":")
        action_id = int(parts[0], 0)
        scope_mask = resolve_mask("KRX_SCOPE", parts[1])
        label = parts[2]
        aflags = int(parts[3], 0) if len(parts) > 3 else 0
        builder.add_action(action_id, scope_mask, label, aflags)

    builder.cfg_bytes = args.cfg_bytes
    kind_map = {"toggle": 0, "choice": 1, "range": 2}
    for item in args.setting:
        parts = item.split(":", 7)
        off = int(parts[0], 0)
        kind = kind_map[parts[1]] if parts[1] in kind_map else int(parts[1], 0)
        def_v = int(parts[2], 0)
        min_v = int(parts[3], 0)
        max_v = int(parts[4], 0)
        step = int(parts[5], 0)
        label = parts[6]
        aux = parts[7] if len(parts) > 7 else ""
        builder.add_setting(off, kind, def_v, min_v, max_v, step, label, aux)

    package_bytes = builder.build()

    # Perform strict normative validation before writing
    report = verify_package(package_bytes)

    with open(args.output, "wb") as f:
        f.write(package_bytes)

    prof_label = PROFILE_NAMES.get(profile_code, f"0x{profile_code:02X}")
    type_label = EXEC_TYPE_NAMES.get(type_map[args.type], "Unknown")
    print(
        f"OK: Packed KRX {type_label} '{args.name}' v{args.version} -> {args.output} "
        f"({len(package_bytes)} B | {prof_label} | Hdr: {report['header_len']} B CRC:0x{report['header_crc']:08X} | Pay: {report['payload_len']} B)"
    )


if __name__ == "__main__":
    main()
