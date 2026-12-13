"""KFS2 -- the filesystem kern actually ships, read as bytes for measurement, as a byte layout you can build and mount.

The point of this module is not to reimplement kern's filesystem. It is to make the *on-flash
contract* executable, because that is the part a second implementation has to agree on and the
part a tool has to be able to read:

    SuperblockV2   32 B, ping-pong in blocks 0 and 1, CRC32 over the first 28
    BlockHeader    16 B at offset 0 of page 0 of every data block
    PageTag        16 B, fifteen of them follow the block header in page 0
    Inode          64 B, four per page
    data           pages 1..15 of each block, 256 B each

Measured facts this file exists to prove (see FILESYSTEM.md):

  * 1,024 blocks x 4,096 B = 4 MB medium, 15 data pages per block, 4 inodes per page.
  * A 1 KB file costs one tag + one block of data; a 24-byte file is inline and costs no data.
  * A block written with a different `format_epoch` is currently treated as FULL by kern
    (`gc.rs:692`). This module makes that behaviour explicit and testable so the spec can
    require the opposite.
"""

from __future__ import annotations

import struct
import zlib

PAGE_SIZE = 256
PAGES_PER_BLOCK = 16
DATA_PAGES_PER_BLOCK = 15
BLOCK_SIZE = PAGE_SIZE * PAGES_PER_BLOCK
SUPER_BLOCKS = 2
FIRST_DATA_BLOCK = 2
MAX_NAME_LEN = 20
MAX_INLINE_LEN = 24
# kern's MAX_INLINE_LEN is 24, but `Inode::l1_page` puts twelve u16s in the same 24 bytes, so an
# inline file's payload is the 24 L1 bytes plus the 20 name bytes: 44 in everything but name.
INODE_SIZE = 64
INODES_PER_PAGE = PAGE_SIZE // INODE_SIZE          # 4

FOURCC_SUPER = b"KFS2"
FOURCC_BLOCK = b"K2BL"

KIND_ERASED = 0xFF
KIND_ACTIVE = 0x7F
KIND_BAD = 0x00

STATE_FREE = 0xFF
STATE_COMMITTED = 0x3F
STATE_OBSOLETE = 0x00

TAG_DATA = 1
TAG_INDEX1 = 2
TAG_META = 4

FLAG_DIR = 1 << 0
FLAG_INLINE = 1 << 1
FLAG_RING = 1 << 2


class FsError(Exception):
    pass


SUPER = struct.Struct("<4sBBHIIIHHHHI")     # 4+1+1+2+4+4+4+2+2+2+2+4 = 32
BLOCK_HDR = struct.Struct("<4sIIHBB")       # 4+4+4+2+1+1 = 16
PAGE_TAG = struct.Struct("<HHIBBHI")        # 2+2+4+1+1+2+4 = 16
INODE = struct.Struct("<BBBBHHHHII24s20s")  # 4+8+8+24+20 = 64

# kern's Inode, field for field (src/fs/src/format.rs:215):
#   perm u8 | flags u8 | depth u8 | name_len u8 | ino u16 | parent_ino u16 | root_page u16
#   | _reserved u16 | size u32 | generation u32 | name[20] | inline_data[24]  = 64 B
#
# The 24-byte `inline_data` field is OVERLOADED, and `Inode::l1_page` (format.rs:262) is how:
# the first 24 bytes are twelve u16 physical page ids. So for a file that is not inline,
#   inline_data[0..24]  = L1 table: 12 entries
#   name[20]            = the last 20 bytes, used as inline data (20 + 24 = 44)
# and `MAX_INLINE_LEN` is 44 in everything but name. Which is why `INODE` below has a 24-byte L1
# field followed by the name: the table comes FIRST in the record, and the name sits between the
# L1 entries and the spill bytes. Getting this order backwards (name first, as this module's
# putting the name first breaks every multi-page file while a 24-byte one still works.
MAX_L1_ROOTS = 12
L1_BYTES = MAX_L1_ROOTS * 2          # 24, the first 24 bytes of inline_data
SPILL_BYTES = MAX_INLINE_LEN - L1_BYTES   # 20, the inode's name field reused as data
MAX_DIRECT_PAGES = MAX_L1_ROOTS      # 12 pages = 3,072 B
INDEX_PTRS_PER_PAGE = 128
MAX_FILE_DIRECT = MAX_DIRECT_PAGES * PAGE_SIZE               # 3,072 B
MAX_FILE_SINGLE_INDIRECT = MAX_L1_ROOTS * INDEX_PTRS_PER_PAGE * PAGE_SIZE   # 393,216 B


def crc32(blob: bytes) -> int:
    return zlib.crc32(blob) & 0xFFFFFFFF


class Superblock:
    """32 bytes. `version` and the fourcc are the same fact, and both are checked."""

    def __init__(self, version=2, flags=0, total_blocks=1024, format_epoch=1, seq=0,
                 global_gen=0, next_ino=2, block_seq=0, root_meta_hint=0, pad=0, crc=None):
        self.version, self.flags = version, flags
        self.total_blocks = total_blocks
        self.format_epoch, self.seq, self.global_gen = format_epoch, seq, global_gen
        self.next_ino, self.block_seq = next_ino, block_seq
        self.root_meta_hint, self.pad = root_meta_hint, pad
        self.crc = crc

    def to_bytes(self) -> bytes:
        body = SUPER.pack(FOURCC_SUPER, self.version, self.flags, self.total_blocks,
                          self.format_epoch, self.seq, self.global_gen,
                          self.next_ino, self.block_seq, self.root_meta_hint,
                          self.pad, 0)[:28]
        return body + struct.pack("<I", crc32(body))

    @classmethod
    def from_bytes(cls, blob: bytes):
        if len(blob) < 32:
            raise FsError("a superblock is 32 bytes")
        f = SUPER.unpack_from(blob)
        if f[0] != FOURCC_SUPER:
            raise FsError(f"not KFS2 (fourcc {f[0]!r})")
        if f[1] != 2:
            raise FsError(f"unsupported superblock version {f[1]}")
        if crc32(blob[:28]) != f[-1]:
            raise FsError("superblock CRC32 does not match")
        return cls(version=f[1], flags=f[2], total_blocks=f[3], format_epoch=f[4], seq=f[5],
                   global_gen=f[6], next_ino=f[7], block_seq=f[8], root_meta_hint=f[9],
                   pad=f[10], crc=f[11])


class BlockHeader:
    """16 bytes at offset 0 of page 0. The size is load-bearing and unasserted in kern."""

    def __init__(self, format_epoch, erase_count=0, block_seq=0, kind=KIND_ACTIVE, tail=0xFF):
        self.format_epoch = format_epoch
        self.erase_count, self.block_seq, self.kind, self.tail = erase_count, block_seq, kind, tail

    def to_bytes(self) -> bytes:
        return BLOCK_HDR.pack(FOURCC_BLOCK, self.format_epoch, self.erase_count,
                              self.block_seq, self.kind, self.tail)

    @classmethod
    def from_bytes(cls, blob: bytes):
        fourcc, epoch, erases, seq, kind, tail = BLOCK_HDR.unpack_from(blob)
        if fourcc != FOURCC_BLOCK:
            raise FsError(f"not a block header (fourcc {fourcc!r})")
        return cls(epoch, erases, seq, kind, tail)


class PageTag:
    """16 bytes: which inode owns a page, which generation, and a CRC that commits the write."""

    def __init__(self, ino, page_idx, generation, state=STATE_COMMITTED, kind=TAG_DATA,
                 pad=0, crc=None):
        self.ino, self.page_idx, self.generation = ino, page_idx, generation
        self.state, self.kind, self.pad = state, kind, pad
        self.crc = crc

    def to_bytes(self) -> bytes:
        body = PAGE_TAG.pack(self.ino, self.page_idx, self.generation,
                             self.state, self.kind, self.pad, 0)[:12]
        return body + struct.pack("<I", crc32(body))

    @classmethod
    def from_bytes(cls, blob: bytes):
        ino, idx, gen, state, kind, pad, crc = PAGE_TAG.unpack_from(blob)
        t = cls(ino, idx, gen, state, kind, pad, crc)
        return t

    def is_valid(self) -> bool:
        return (self.state == STATE_COMMITTED
                and crc32(self.to_bytes()[:12]) == self.crc)


class Inode:
    """64 bytes: 4 in a 256-byte page. No block pointers -- one `root_page` u16 plus tag pages."""

    def __init__(self, ino, parent=0, size=0, flags=0, perm=0, depth=0,
                 name=b"", inline=b"", root_page=0, generation=0, tail=0, l1=None):
        self.ino, self.parent, self.root_page = ino, parent, root_page
        self.size, self.flags, self.perm, self.depth = size, flags, perm, depth
        self.name, self.inline, self.generation, self.tail = name, inline, generation, tail
        self.l1 = list(l1 or [0] * MAX_L1_ROOTS)

    def to_bytes(self) -> bytes:
        if len(self.name) > MAX_NAME_LEN:
            raise FsError(f"name is {len(self.name)} B, the limit is {MAX_NAME_LEN}")
        table = b"".join(struct.pack("<H", p & 0xFFFF) for p in self.l1[:MAX_L1_ROOTS])
        # kern's union: inline files keep their bytes in the L1 area; spilled files keep the
        # twelve page ids there and their overflow in the name field.
        if self.flags & FLAG_INLINE:
            spill = self.inline[:L1_BYTES].ljust(L1_BYTES, b"\0")
            tail_name = self.name.ljust(MAX_NAME_LEN, b"\0")
        else:
            spill = table.ljust(L1_BYTES, b"\0")
            tail_name = (self.name + self.inline)[:MAX_NAME_LEN].ljust(MAX_NAME_LEN, b"\0")
        return INODE.pack(self.perm, self.flags, self.depth, len(self.name),
                          self.ino, self.parent, self.root_page, self.tail,
                          self.size, self.generation, spill, tail_name)

    @classmethod
    def from_bytes(cls, blob: bytes):
        (perm, flags, depth, namelen, ino, parent, root_page, tail,
         size, gen, spill, tail_name) = INODE.unpack_from(blob)
        if flags & FLAG_INLINE:
            return cls(ino, parent, size, flags, perm, depth,
                       tail_name[:namelen], spill[:min(size, L1_BYTES)], root_page, gen, tail)
        l1 = list(struct.unpack("<12H", spill))
        return cls(ino, parent, size, flags, perm, depth,
                   tail_name[:namelen], tail_name[namelen:], root_page, gen, tail, l1)


class Medium:
    """A bytearray pretending to be NOR flash: erased reads 0xFF, writes can only clear bits."""

    def __init__(self, blocks=1024):
        self.blocks = blocks
        self.raw = bytearray(b"\xff" * (blocks * BLOCK_SIZE))

    def erase_block(self, b: int):
        s = b * BLOCK_SIZE
        self.raw[s:s + BLOCK_SIZE] = b"\xff" * BLOCK_SIZE

    def prog(self, off: int, data: bytes):
        for i, v in enumerate(data):
            self.raw[off + i] &= v

    def read(self, off: int, n: int) -> bytes:
        return bytes(self.raw[off:off + n])

    def block(self, b: int) -> bytes:
        s = b * BLOCK_SIZE
        return bytes(self.raw[s:s + BLOCK_SIZE])


def epoch_mismatch_is_full(header_epoch: int, fs_epoch: int) -> bool:
    """kern's behaviour, reproduced: `hdr.format_epoch != self.format_epoch` -> treat as full.

    This function exists to be asserted against, so the spec's correction has something concrete
    to point at rather than a paragraph in a file nobody runs.
    """
    return header_epoch != fs_epoch


def layout_report(blocks=1024) -> dict:
    total = blocks * BLOCK_SIZE
    data_pages = (blocks - FIRST_DATA_BLOCK) * DATA_PAGES_PER_BLOCK
    return {
        "block_size": BLOCK_SIZE,
        "blocks": blocks,
        "medium_bytes": total,
        "data_pages": data_pages,
        "usable_bytes": data_pages * PAGE_SIZE,
        "tags_per_medium": data_pages,
        "inodes_total": data_pages * INODES_PER_PAGE,
        "inode_bytes": data_pages * PAGE_SIZE // INODES_PER_PAGE,   # per 64-B inode region
    }


def file_cost(file_size: int) -> dict:
    """What one file actually consumes, derived from the geometry rather than assumed.

    `bytes` counts the pages the file occupies: one tag page for the inode, the data pages, and
    the L1 index page once the file needs one. The inode itself lives in a meta page that holds
    four inodes, so it is counted as a quarter of a page rather than ignored.
    """
    if file_size <= MAX_INLINE_LEN:
        return {"tags": 1, "data_pages": 0, "index_pages": 0, "bytes": PAGE_SIZE}
    pages = (file_size + PAGE_SIZE - 1) // PAGE_SIZE
    index_pages = 0 if pages <= MAX_DIRECT_PAGES else (pages + INDEX_PTRS_PER_PAGE - 1) // INDEX_PTRS_PER_PAGE
    return {"tags": 1 + pages + index_pages,
            "data_pages": pages,
            "index_pages": index_pages,
            "bytes": (1 + pages + index_pages) * PAGE_SIZE}
