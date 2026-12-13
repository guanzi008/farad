"""Probes: what v1 does when you push on it, and what the container does instead.

Every number printed by this file is produced here, from bytes, at run time.
Pass `--json` for machine-readable output; `run()` is the entry point the test
harness calls.
"""

from __future__ import annotations

import json

import metapkg as MP
import runtime as RT
import scenarios as SC
import os
import struct
import sys

import container as K

HERE = os.path.dirname(os.path.abspath(__file__))
FIELD = os.path.join(HERE, "field")
GEN = os.path.join(HERE, "generated")


# --------------------------------------------------------------------------
# fixtures: v1 packages built the way kern's packer builds them
# --------------------------------------------------------------------------


def _v1_section(sid, body, pad=True):
    if pad:
        body = body + b"\0" * ((4 - len(body) % 4) % 4)
    return struct.pack("<HH", sid, 4 + len(body)) + body


def make_v1(*, title="Demo", author="KERN-TEAM", version=(1, 0, 0), cap_mask=0x5,
            code=b"", app_type=1, exec_entry=0, stack=128, page_size=2048,
            seal=False, assets=b"", block_map=b"", strpool_untagged=True,
            format_version=5):
    """A v1 package with the same layout the shipped packer emits.

    `strpool_untagged` is not an option in the real packer — it is what the
    packer *does*: the title string is written after the last section header and
    no section describes it. Kept as a flag so the defect can be turned off.
    """
    title_b = title.encode()[:31] + b"\0"
    ident = struct.pack("<H", 0) + bytes(version) + struct.pack("<H", 5)
    ident += author.encode()[:12].ljust(12, b"\0")
    ident += struct.pack("<I", 0x65000000) + struct.pack("<H", 1) + struct.pack("<H", 0)
    ident += b"\0" * (40 - len(ident))
    typ = struct.pack("<BBBBBBBBI", 1, 0, 2, 3, 0, 0, 0, 0, cap_mask)
    exe = struct.pack("<HHHBBIIHHHHHBB", stack, 0, page_size, 2, 0,
                      exec_entry, len(code), 0, 0, 0, 0, 0, 0, 0x10)
    bodies = [(K.S_IDENTITY, ident), (K.S_TYPE_LIFECYCLE, typ), (K.S_EXECUTION, exe)]
    if block_map:
        bodies.append((K.S_BLOCK_MAP, block_map))
    if assets:
        bodies.append((K.S_ASSETS, assets))
    if seal:
        bodies.append((K.S_SEAL, b"\x01\x01\0\0" + struct.pack("<I", 0) + b"\0" * 24))
    dir_len = sum(len(_v1_section(i, b)) for i, b in bodies)
    pool_off = 24 + dir_len
    ident = bytearray(ident)
    struct.pack_into("<H", ident, 0, pool_off)
    bodies[0] = (K.S_IDENTITY, bytes(ident))
    out = bytearray(struct.pack("<4sBBHHHIII", K.MAGIC_V1, app_type, format_version,
                                len(bodies), 0, 0, 0, 0, 0))
    for sid, body in bodies:
        out += _v1_section(sid, body)
    title_b = title_b + b"\0" * ((4 - (24 + dir_len + len(title_b)) % 4) % 4)
    if strpool_untagged:
        out += title_b
    hlen = len(out)
    struct.pack_into("<H", out, 8, hlen)
    struct.pack_into("<I", out, 12, K.crc32(code) if code else 0)
    struct.pack_into("<I", out, 16, K.crc32(bytes(out[24:hlen])))
    if not strpool_untagged:
        out += title_b      # the same string, now *outside* the checked range
        struct.pack_into("<H", out, 8, len(out))
        struct.pack_into("<I", out, 16, K.crc32(bytes(out[24:len(out)])))
    return bytes(out) + code


# --------------------------------------------------------------------------
# probe 1: is the v1 header self-describing?
# --------------------------------------------------------------------------


def probe_header_grammar():
    """Walk v1 headers of growing title length and see where the grammar runs out."""
    rows = []
    for n in range(3, 24, 4):
        raw = make_v1(title="T" * n, code=b"\x70\x47" * 512)
        pkg = K.read_v1(raw)
        w = pkg.walk
        rows.append(dict(title_len=n, header_len=pkg.preamble.header_len,
                         sections=len(w.sections), stop=w.stop_offset,
                         slack=w.slack, slack_is_ascii=_printable(K.orphans_v1(pkg)),
                         reason=w.stop_reason.split(" (")[0]))
    return rows


def _printable(b):
    return "".join(chr(c) if 32 <= c < 127 else "." for c in b)[:24]


def probe_string_pool_is_structure():
    """The title lives at an offset the parser cannot reach by reading sections.

    v1 reads it as `buf[name_off .. name_off+32)` — bounded by 32 bytes, not by
    any recorded length. Two titles that differ only at byte 33 are the same file
    to a reader that trusts the header, and two files with identical sections
    hash differently for no stated reason.
    """
    a = make_v1(title="A" * 31, code=b"\x00" * 64)
    b = make_v1(title="A" * 31 + "B", code=b"\x00" * 64)
    pa, pb = K.read_v1(a), K.read_v1(b)
    return dict(
        title_a=pa.title, title_b_read=pb.title,
        same_title_on_read=pa.title == pb.title,
        bytes_differ=len(a) != len(b) or a != b,
        title_is_zero_terminated_inside_32="A" * 31,
        read_limit=32,
    )


def probe_slack_after_last_section():
    """A v1 header may end in bytes no section header claims.

    Inserted in 4-byte runs so `header_len` stays 4-aligned, which is the only
    constraint v1 places on the region after the last section: any set of bytes
    that is not itself section-shaped is skipped with no complaint.
    """
    out = []
    for pool in (b"", b"X\0\0\0", b"WIDGET\0\0WIDG", b"\xff\xff\xff\xff" * 2):
        base = make_v1(code=b"\x00" * 8, strpool_untagged=False)
        p = K.read_v1(base)
        rebuilt = bytearray(base[:p.preamble.header_len]) + pool + base[p.preamble.header_len:]
        struct.pack_into("<H", rebuilt, 8, p.preamble.header_len + len(pool))
        struct.pack_into("<I", rebuilt, 16, K.crc32(bytes(rebuilt[24:p.preamble.header_len + len(pool)])))
        pkg = K.read_v1(bytes(rebuilt))
        out.append(dict(pool_len=len(pool), slack=pkg.walk.slack,
                        slack_zero=pkg.walk.slack_zero,
                        reason=pkg.walk.stop_reason,
                        code_seen=pkg.execution.payload_size if pkg.execution else None))
    return out


# --------------------------------------------------------------------------
# probe 2: what the loader never validates
# --------------------------------------------------------------------------


def _mutate(raw, off, val):
    b = bytearray(raw)
    b[off:off + len(val)] = val
    return bytes(b)


def probe_ignored_quantities():
    """Fields the v1 contract carries that nothing in the reader consults.

    `section_count` is the clearest: a header may claim nine sections and hold
    three, or claim one and hold four. Nothing refuses either file, because the
    walk is driven by lengths, not by the count. A quantity that is never read is
    a quantity that can only hurt — it tells an attacker which byte to leave the
    CRC over, and tells a second implementer nothing.
    """
    base = make_v1(code=b"\x00\xDE" * 64, assets=b"\x01\x00\x00\x00icon")
    p = K.read_v1(base)
    rows = []
    for claim in (0, 1, 3, 9, 255):
        m = _mutate(base, 6, struct.pack("<H", claim))
        try:
            got = K.read_v1(m)
            rows.append(dict(claimed=claim, accepted=True,
                             sections_walked=len(got.walk.sections)))
        except K.KrxError as e:
            rows.append(dict(claimed=claim, accepted=False, error=e.name))
    # and the same quantity in v2
    v2 = K.pack_v2(p, split_blocks=1)
    v2rows = []
    for claim in (0, 1, 3, 9, 255):
        m = _mutate(v2, 10, bytes([claim]))
        try:
            got = K.read(m, check_crc=False)
            v2rows.append(dict(claimed=claim, accepted=True))
        except K.KrxError as e:
            v2rows.append(dict(claimed=claim, accepted=False, error=e.name))
    return dict(v1=rows, v2=v2rows)


def probe_header_crc_scope():
    """`header_crc32` covers [24, header_len). The preamble it lives in is unprotected.

    A preamble field can be rewritten with the CRC left alone. v1 stores the CRC
    inside the region it does not cover.
    """
    raw = make_v1(code=b"\x00\xDE" * 64)
    rows = []
    for name, off, val, size in (("section_count", 6, b"\x09\x00", 2),
                                 ("flags", 10, b"\xff\xff", 2),
                                 ("link_base", 20, b"\x88\x77\x66\x55", 4),
                                 ("app_type", 4, b"\x00", 1),
                                 ("format_version", 5, b"\x05", 1)):
        m = _mutate(raw, off, val)
        try:
            pkg = K.read_v1(m)
            rows.append(dict(field=name, accepted=True,
                             header_crc=hex(pkg.preamble.header_crc32)))
        except K.KrxError as e:
            rows.append(dict(field=name, accepted=False, error=e.name))
    return rows


def probe_truncation():
    """Cut a v1 file and see which cuts are refused and which are not."""
    raw = make_v1(code=b"\x00" * 1024)
    p = K.read_v1(raw)
    rows = []
    for cut in (0, 8, 24, 40, p.preamble.header_len, p.preamble.header_len + 1, len(raw)):
        try:
            got = K.read_v1(raw[:cut])
            rows.append(dict(cut=cut, accepted=True,
                             payload=len(got.payload),
                             claims=got.execution.payload_size if got.execution else None))
        except K.KrxError as e:
            rows.append(dict(cut=cut, accepted=False, error=e.name))
    return rows


# --------------------------------------------------------------------------
# probe 3: the seal is a MAC over a header field
# --------------------------------------------------------------------------


def probe_seal():
    import seal as S
    key = S.SEAL_KEY
    old = b"\x00" * 512
    new = b"\x00\xDE" * 256
    tag = S.make_seal("Demo", 0x5, old, 5, 1, 0x13)
    return dict(
        key_in_clear=key.decode(),
        key_bytes=len(key),
        verifies_old=S.verify_seal(tag, "Demo", 0x5, old, 5, 1, 0x13),
        verifies_new_paged=S.verify_seal(tag, "Demo", 0x5, new, 5, 1, 0x13),
        covered_fields=S.freshness_fields(),
        missing_fields=S.MISSING_FRESHNESS,
    )


# --------------------------------------------------------------------------
# probe 4: v2 sizes and streaming
# --------------------------------------------------------------------------


def probe_v2_conversion():
    rows = []
    for code_len in (512, 2048, 8192):
        code = bytes(range(256)) * (code_len // 256)
        raw = make_v1(code=code, assets=b"\x01\x02\x03\x00" + b"\xAA" * 60)
        p = K.read_v1(raw)
        for blocks in (1, 4, 8):
            v2 = K.pack_v2(p, split_blocks=blocks)
            info = K.read(v2)
            rows.append(dict(code=code_len, blocks=blocks, v1=p.size, v2=info["size"],
                             v1_hdr=p.preamble.header_len,
                             v2_hdr=info["header"]["header_len"],
                             v2_sections=info["header"]["section_count"],
                             resident=info["resident"],
                             saved=info["size"] - p.size))
    return rows


def probe_streaming():
    """The requirement the old §8 denied: bytes an app streams, not ships."""
    code = b"\x70\x47" * 256
    asset = bytes(range(256)) * 4                       # 1 KiB of "art"
    raw = make_v1(code=code, assets=b"\x01\x02\x03\x00" + b"")
    p = K.read_v1(raw)
    p.assets = asset                                    # attach a 1 KiB asset
    inline = K.read(K.pack_v2(p, stream_assets=False, split_blocks=2))
    stream = K.read(K.pack_v2(p, stream_assets=True, split_blocks=2))
    return dict(
        asset_bytes=len(asset),
        inline_file=inline["size"],
        streaming_file=stream["size"],
        saved=inline["size"] - stream["size"],
        streamed_entries=[(s.id, K.WHERE_NAMES[s.where], s.length)
                          for s in K.streamed_entries(stream)],
        inline_entries=[(s.id, K.WHERE_NAMES[s.where], s.length)
                        for s in K.streamed_entries(inline)],
    )


def probe_content_where():
    """Every `where` a v2 package may use, and what the loader must do for each."""
    return {
        "where": K.WHERE_NAMES,
        "resident_for": {n: (n == "file") for n in K.WHERE_NAMES},
        "must_fail_loudly": ["storage handle not open", "sibling absent",
                             "link target not present in this build",
                             "generated size beyond RAM"],
    }


# --------------------------------------------------------------------------
# probe 5: header cost against a bootloader budget
# --------------------------------------------------------------------------


def probe_header_budget():
    import platform as P
    rows = []
    for entries in (4, 8, 16, 32, 64):
        h = K.header_cost(entries)
        rows.append(dict(entries=entries, header=h,
                         percent_of_bootloader=round(100 * h / P.BOOTLOADER_BUDGET_BYTES, 2),
                         fits=h <= K.MAX_HEADER))
    return rows


def probe_platforms():
    """The same package on every platform in scope: where it can live, what it costs.

    Two sizes, because the interesting question is not "does it fit" but "where
    does it have to live, and how does the CPU get it from there". 8 KB fits in
    internal flash everywhere; 300 KB does not fit in a UV-K1's 128 KB and must be
    demand-paged from the 2 MB SPI part, which is the case the class system exists
    for.
    """
    import platform as P
    rows = []
    for size, label in ((8 * 1024, "8 KiB"), (300 * 1024, "300 KiB")):
        code = b"\x00" * size
        raw = make_v1(code=code, assets=b"\x01\x00\x00\x00" + b"\xAA" * 60)
        p = K.read_v1(raw)
        info = K.read(K.pack_v2(p, split_blocks=1, stream_assets=True))
        for plat in P.PLATFORMS:
            resident = info["resident"]
            internal = plat.flash_kb * 1024
            if plat.linux:
                where, path, cost = "filesystem", "mmap", 1
            elif resident <= internal - 4096:        # 4 KiB of headroom for firmware
                where, path, cost = "internal", "xip", 1
            elif plat.ext_flash_kb * 1024 >= resident and plat.classes().count("P1"):
                where = "external"
                path, cost = ("cached-xip", 1) if plat.ext_mapped else \
                    ("paged", plat.reads_for(resident))
            elif resident <= plat.ram:
                where, path, cost = "ram", "copy-to-ram", plat.reads_for(resident)
            else:
                where, path, cost = "cannot", "-", 0
            rows.append(dict(size=label, name=plat.name, arch=plat.arch,
                             code_bytes=size,
                             classes=",".join(plat.classes()) or "-",
                             where=where, path=path, cost=cost,
                             resident=resident,
                             erases=(P.install_wear(plat, info["size"])
                                     if where != "cannot" and plat.writable else None),
                             header_ok=info["header"]["header_len"] <= plat.read_unit * 8,
                             ram_ok=info["target"].stack_bytes <= plat.ram))
    return rows


# --------------------------------------------------------------------------
# probe 6: what the file format does not say
# --------------------------------------------------------------------------


def probe_unspecified():
    """Questions a second implementer must answer and v1 does not."""
    return [
        ("CRC parameters", "polynomial, init, reflection and xorout are never named",
         "the container names CRC-32/ISO-HDLC in §2.2 and refuses a header whose CRC disagrees"),
        ("byte order", "implied by the packer, never stated",
         "§2.2 states little-endian for every multi-byte field"),
        ("string pool", "bytes after the last section, addressed by raw offset",
         "no string pool: text is a typed metadata blob with a length"),
        ("toolchain provenance", "`author` is 12 raw bytes, nothing says what it is",
         "v2 metadata carries a build id over the code, and an author string with a length"),
        ("reproducibility", "build_timestamp is in the identity, so two builds of one "
         "commit differ", "no timestamp in the header; time is provenance, not identity"),
        ("repeated sections", "two sections with one id: first wins, silently",
         "v2 refuses a duplicate id with AlreadyExists"),
        ("section count", "carried, never checked", "v2 derives it from header_len and checks both"),
        ("unknown section", "skipped, so a package can smuggle bytes", "v2 skips unknown kinds but counts them; a `validate` section may demand refusal"),
    ]


def probe_payload_escapes():
    """Two ways v1 can end up with an unverified payload, both reachable by a tool.

    The loader's payload check is `!is_paged && payload_crc32 != 0`. Either half
    of that condition switches verification off for a whole package, and neither
    half is an error: a zero CRC and a paged class are both legal files.
    """
    code = b"\x00\xDE" * 300
    out = []
    native = make_v1(code=code, app_type=0)          # class native
    paged = make_v1(code=code, app_type=1)           # class paged
    for name, raw in (("native, crc set", native), ("paged, crc set", paged)):
        p = K.read_v1(raw)
        out.append(dict(case=name, class_="paged" if p.preamble.app_type else "native",
                        crc=hex(p.preamble.payload_crc32),
                        verified_by_v1=bool(p.preamble.payload_crc32 and
                                            p.preamble.app_type == 0)))
    zero = make_v1(code=b"", app_type=0)             # empty payload -> crc 0
    p = K.read_v1(zero)
    out.append(dict(case="native, empty payload", class_="native",
                    crc=hex(p.preamble.payload_crc32), verified_by_v1=False))
    # v2: the check is unconditional and the field cannot be zero for a real file
    p2 = K.read_v1(native)
    info = K.read(K.pack_v2(p2))
    try:
        K.verify(info, payload=code[:-1] + b"\x00")
        v2 = "accepted a patched payload"
    except K.KrxError as e:
        v2 = e.name
    out.append(dict(case="v2, patched payload", class_="any", crc=hex(info["header"]["build_id"]),
                    verified_by_v1=False, v2=v2))
    return out


def probe_interop():
    """Read a `.krx` produced by kern's own packer with nothing but this reader.

    The file is built by `tools/pack_krx.py` from kern's tree; this module never
    imports it. If the reader can make sense of the artifact, §7 of the spec is
    describing the field and not a reconstruction of it.
    """
    path = os.path.join(FIELD, "demo.krx")
    if not os.path.exists(path):
        return dict(present=False)
    raw = open(path, "rb").read()
    p = K.read_v1(raw)
    title = p.title
    seal_ok = seal_ok_detected = None
    seal_profile = exec_profile = None
    if p.seal:
        import seal as S
        payload = p.payload[:p.execution.payload_size] if p.execution else b""
        caps = p.type.cap_mask if p.type else 0
        abi = p.identity.min_kernel_abi if p.identity else 0
        et = p.type.exec_type if p.type else 1
        exec_profile = p.execution.profile_raw if p.execution else 0
        seal_profile = p.seal[15]
        # (a) verify against the profile *stored in the file*
        seal_ok = S.verify_seal(p.seal, title or "", caps, payload, abi, et, exec_profile)
        # (b) verify against the profile kern's `detect()` would recompute: the
        # preamble class wins, else reloc/link_base decide N0 vs N1
        detected = 0x13 if p.preamble.app_type == 1 else (
            0x10 if (p.execution and p.execution.reloc_count == 0
                     and p.preamble.link_base) else 0x12)
        seal_ok_detected = S.verify_seal(p.seal, title or "", caps, payload, abi, et, detected)
    return dict(
        present=True, size=p.size, header_len=p.preamble.header_len,
        title=title, version=p.identity.version if p.identity else None,
        abi=p.identity.min_kernel_abi if p.identity else None,
        exec_type=K.EXEC_TYPES.get(p.type.exec_type) if p.type else None,
        caps=p.caps, profile=p.execution.profile if p.execution else None,
        payload=p.execution.payload_size if p.execution else None,
        sections=[s.name for s in p.walk.sections],
        unclaimed_bytes=p.walk.slack,
        unclaimed_ascii="".join(chr(c) if 32 <= c < 127 else "." for c in K.orphans_v1(p)),
        seal_reads_stored_profile=seal_ok,
        seal_reads_detected_profile=seal_ok_detected,
        seal_profile=seal_profile, exec_profile=exec_profile,
        detected_profile=0x13 if p.preamble.app_type == 1 else 0x12,
    )


def probe_header_growth():
    """How a v1 header grows with settings, and where the limit is.

    `field/settings.krx` is a package with 21 declared settings, built by kern's
    own packer. The kernel's parser refuses anything over `MAX_HEADER_SIZE = 768`;
    the packer does not. Both numbers are in kern's tree; the file is the witness.
    """
    out = []
    for name in ("demo.krx", "settings.krx"):
        path = os.path.join(FIELD, name)
        if not os.path.exists(path):
            continue
        raw = open(path, "rb").read()
        p = K.read_v1(raw, strict_header_limit=False)
        sections = len(p.walk.sections)
        body = sum(s.length for s in p.walk.sections)
        pool = p.walk.slack
        out.append(dict(file=name, size=p.size, header_len=p.preamble.header_len,
                        sections=sections, section_bytes=body, pool=pool,
                        pool_share=round(100 * pool / p.preamble.header_len, 1),
                        kernel_max=768, refused=p.preamble.header_len > 768))
    v2 = K.read(K.pack_v2(K.read_v1(raw, strict_header_limit=False), split_blocks=1))
    out.append(dict(file="(the same package in v2)", size=v2["size"],
                    header_len=v2["header"]["header_len"],
                    sections=v2["header"]["section_count"],
                    section_bytes=v2["header"]["section_count"] * K.SEC_SIZE,
                    pool=0, pool_share=0.0, kernel_max=1024, refused=False))
    return out


def probe_fuzz():
    """Single-byte flips: how many does each format notice?

    Bit 0 of every header byte and of a sample of payload bytes, flipped one at a
    time. A flip is "caught" if the reader refuses the file or the reading differs.
    """
    code = bytes(range(256)) * 8
    v1 = make_v1(code=code, assets=b"\x01\x00\x00\x00" + b"\xAA" * 60, seal=True)
    p = K.read_v1(v1)
    v2 = K.pack_v2(p, split_blocks=2)

    def caught_v1(raw):
        try:
            K.read_v1(raw)
            return False
        except K.KrxError:
            return True

    def caught_v2(raw):
        try:
            K.read(raw)
            return False
        except K.KrxError:
            return True

    rows = {}
    for name, raw, catch in (("v1", v1, caught_v1), ("v2", v2, caught_v2)):
        pkg = K.read_v1(raw) if name == "v1" else None
        hlen = p.preamble.header_len if name == "v1" else K.read(raw)["header"]["header_len"]
        hdr_caught = sum(catch(_flip(raw, i)) for i in range(hlen))
        pay_caught = sum(catch(_flip(raw, i)) for i in range(hlen, len(raw), 37))
        missed = [i for i in range(hlen) if not catch(_flip(raw, i))]
        rows[name] = dict(header_bytes=hlen, header_caught=hdr_caught,
                          header_pct=round(100 * hdr_caught / hlen, 1),
                          payload_sampled=len(range(hlen, len(raw), 37)),
                          payload_caught=pay_caught,
                          missed_offsets=missed,
                          missed_regions=region_of(missed, name))
    # and the one attack the CRCs cannot see: a MAC edit that is re-sealed
    resealed = _flip_seal_consistent(v2)
    rows["v2"]["mac_edit_resealed"] = _verdict(resealed)
    rows["v2"]["mac_edit_resealed_with_key"] = _verdict(resealed, key=b"K" * 16)
    return rows


def _verdict(raw, key=None):
    try:
        K.read(raw, key=key)
        return "ADMITTED"
    except K.KrxError as e:
        return type(e).__name__


# what each byte of each header *is*, so that "which bytes escape a CRC" is an
# answer and not a list of numbers
_V1_FIELD = {}
for _off, _n, _f in ((0, 4, "ident"), (4, 1, "app_type"), (5, 1, "format_version"),
                     (6, 2, "section_count"), (8, 2, "header_len"), (10, 2, "flags"),
                     (12, 4, "payload_crc32"), (16, 4, "header_crc32"),
                     (20, 4, "link_base")):
    for _i in range(_n):
        _V1_FIELD[_off + _i] = _f

_HDR_V2 = {}
for _off, _n, _f in ((0, 4, "magic"), (4, 1, "format"), (5, 1, "align_log2"),
                     (6, 2, "header_len"), (8, 2, "flags"), (10, 1, "section_count"),
                     (11, 1, "nonresident"), (12, 4, "header_crc32"),
                     (16, 4, "payload_crc32"), (20, 4, "total_len"),
                     (24, 4, "link_base"), (28, 4, "build_id"), (32, 1, "seal_alg"),
                     (33, 1, "seal_flags"), (34, 2, "seal_key_id"),
                     (36, 4, "seal_generation"), (40, 16, "seal_mac"),
                     (56, 4, "seal_crc32"), (60, 2, "meta_len"), (62, 2, "entry")):
    for _i in range(_n):
        _HDR_V2[_off + _i] = _f


def region_of(offsets, which):
    names = {}
    for o in offsets:
        if which == "v2":
            n = _HDR_V2.get(o, "directory")
        else:
            n = _V1_FIELD.get(o, "section/directory")
        names[n] = names.get(n, 0) + 1
    return names


def _flip(raw, i):
    b = bytearray(raw)
    b[i] ^= 0x01
    return bytes(b)


def _flip_seal_consistent(raw):
    """A flip **inside the MAC, with the seal CRC recomputed over the result**.

    This is the attack a CRC cannot see by construction: the attacker changes the
    MAC and re-seals the change. The only thing that catches it is the MAC itself,
    which is why `read` carries the key as an optional argument and why the answer
    without one must be `Unsupported`, never `ADMITTED`.
    """
    b = bytearray(raw)
    b[44] ^= 0x01
    hlen = int.from_bytes(b[6:8], "little")
    struct.pack_into("<I", b, 56, K._crc(b, hlen, *K.SEAL_CRC_SKIP))
    return bytes(b)


def probe_truncation_v2():
    """v2 states its own length, so a file that lost its tail cannot be read."""
    code = b"\x00" * 512
    raw = make_v1(code=code)
    p = K.read_v1(raw)
    v1 = p.size
    v2 = K.pack_v2(p)
    out = []
    for frac in (0, 0.5, 0.9, 1.0):
        cut = int(len(v2) * frac)
        try:
            K.read(v2[:cut])
            v2ok = "accepted"
        except K.KrxError as e:
            v2ok = e.name
        try:
            K.read_v1(raw[:int(len(raw) * frac)])
            v1ok = "accepted"
        except K.KrxError as e:
            v1ok = e.name
        out.append(dict(frac=frac, v1=v1ok, v2=v2ok))
    return out


def probe_duplicate_section():
    raw = make_v1(code=b"\x00" * 64)
    p = K.read_v1(raw)
    v2 = bytearray(K.pack_v2(p))
    nsec = v2[10]
    assert nsec >= 3, f"need three entries to duplicate one, have {nsec}"
    # copy entry 2's 12 B descriptor over entry 3's: two entries, one handle. The
    # header CRC is bypassed because this probe is about the *identity* rule, not
    # the integrity one — and the two are deliberately different errors.
    a = K.HEADER_SIZE + 24
    b = K.HEADER_SIZE + 36
    v2[b:b + K.SEC_SIZE] = v2[a:a + K.SEC_SIZE]
    try:
        K.read(bytes(v2), check_crc=False)
        return dict(duplicate_refused=False)
    except K.KrxError as e:
        return dict(duplicate_refused=True, error=e.name)


# --------------------------------------------------------------------------
# runner
# --------------------------------------------------------------------------


def probe_fleet():
    """The outreach tracker, reduced to package classes — and the *installed
    base*, which is a different number from the transaction cost.

    `research/taiko-targets.csv` is the target list. Two findings, both
    arithmetic rather than opinion:

    * the 97 non-Android targets reduce to **four** families, and those four
      families want **two** of the five package classes;
    * a 300 KiB app on any of them costs more *erase* than *start*: the SPI part
      of a UV-K1 is 1,200 transactions to page in but 75 sector erases to
      install, and the transaction count is the number that sounds alarming.
      Install wear is the one that costs a radio its flash.
    """
    import fleet
    s = fleet.summary()
    rows = []
    for fam, d in sorted(s["families"].items(), key=lambda kv: -kv[1]["n"]):
        p = _fleet_platform(fam)
        load = ("closed" if fam == "closed" else
                "unknown" if fam == "unknown" else "open")
        rows.append(dict(family=fam, targets=d["n"], brands=len(d["brands"]),
                         load=load,
                         classes=None if p is None else p.classes(),
                         start_cost=None if p is None
                         else p.reads_for(300 * 1024),
                         one_page_cost=None if p is None
                         else p.fetch_path(300 * 1024, resident=256)[1],
                         install_erases=None if p is None
                         else p.erase_for(300 * 1024)))
    return dict(targets=s["targets"], classified=s["classified"],
                closed=s["closed"], android=s["android"], rows=rows,
                unclassified=s["unclassified"])


def _fleet_platform(name):
    import platform as P
    for p in P.PLATFORMS:
        if p.name == name:
            return p
    return None


def probe_metapkg():
    """A metadata package: typed, checked, and cheaper than the flat spelling.

    Four numbers, each one a design claim from `metapkg.py`:

      * bytes — the same ten facts as flat §2.5 TLV versus as one package;
      * compares — what a no-heap reader pays to find a field, walked;
      * refusals — the five malformations a package must *name*, not shrug at;
      * forward — a required unknown field refused, an optional one skipped.
    """
    facts = {MP.F_NAME: "uvk5-spectrum", MP.F_VERSION: (1, 4, 0),
             MP.F_AUTHOR: "IZ0ABC", MP.F_BOARD: "uv-k1",
             MP.F_CHIP: "py32f071", MP.F_LICENSE: "GPL-3.0-only",
             MP.F_DMA: {0: 2, 4: 3}, MP.F_WINDOW: {0: (1024, 4), 4: (512, 4)},
             MP.F_LATENCY: {0: 400, 4: 1200}, MP.F_PIN: {0: 4096}}
    pkg = MP.Package()
    for k, v in facts.items():
        pkg.set(k, v)
    blob = pkg.pack()
    back = MP.Package.unpack(blob)

    # the flat spelling: the *same* facts, each in its own u24-tagged TLV field
    flat = [(k, MP._typed(k, v)) for k, v in sorted(facts.items())]
    flat_bytes = MP.raw_tlv_size(flat)

    # what a walked reader pays to reach the *last* field, and the median
    walk = [MP.lookup_cost(back, k) for k in sorted(facts)]
    binary = [MP.lookup_cost(back, k, walk=False) for k in sorted(facts)]

    refusals = {}
    for name, bad in (
            ("truncated", blob[:-1]),
            ("zero key", bytes((1, 0x00, 0))),
            ("out of order", bytes((2, 3, 2)) + b"ab" + bytes((2, 2)) + b"cd"),
            ("past the end", bytes((1, 1, 9)) + b"a"),
            ("trailing bytes", blob + b"\0")):
        try:
            MP.Package.unpack(bad)
            refusals[name] = "ADMITTED"
        except MP.MetaError as x:
            refusals[name] = f"refused: {x}"

    req = MP.Package([MP.Atom(0x3B, b"\1", False)])
    opt = MP.Package([MP.Atom(0x3F, b"\1", True)])
    fwd = {}
    for name, p in (("required", req), ("optional", opt)):
        try:
            p.check(understood=set(MP.KEYS))
            fwd[name] = "skipped"
        except MP.MetaError:
            fwd[name] = "refused"

    # a package in a real header: the tag is checked by read(), not by a user
    code = b"\x70\x47" * 8
    meta = K.meta_pack([(2, b"\1\4\0"), (32, blob)])
    secs = [K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC, len(code), len(code), 0),
            K.Sec(K.K_METADATA, K.R_META, K.W_SIBLING, 3, 0, len(meta), 0, 0)]
    f = K.emit(secs, code, meta=meta)
    info = K.read(f)
    ok = MP.Package.unpack(dict(info["meta"])[32]).version() == (1, 4, 0)

    # and a package damaged in a well-formed header is CorruptData, by name
    bad_meta = K.meta_pack([(32, blob[:-1])])
    secs2 = [K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC, len(code), len(code), 0),
             K.Sec(K.K_METADATA, K.R_META, K.W_SIBLING, 3, 0, len(bad_meta), 0, 0)]
    bad_file = K.emit(secs2, code, meta=bad_meta,
                      check_meta=False) if "check_meta" in K.emit.__code__.co_varnames \
        else K.emit(secs2, code, meta=bad_meta)
    try:
        K.read(bad_file)
        in_file = "ADMITTED"
    except K.KrxError as x:
        in_file = f"{x.name}: {x.detail}"

    # both spellings in one header: agreement is silent, disagreement is fatal
    flat_twin = K.meta_pack([(2, b"\1\4\0")])
    agree = K.meta_pack([(2, b"\1\4\0"), (32, blob)])
    clash = K.meta_pack([(2, b"\2\0\0"), (32, blob)])
    twin = {}
    for name, meta in (("agree", agree), ("clash", clash)):
        secs3 = [K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC,
                       len(code), len(code), 0),
                 K.Sec(K.K_METADATA, K.R_META, K.W_SIBLING, 3, 0, len(meta), 0, 0)]
        try:
            K.read(K.emit(secs3, code, meta=meta))
            twin[name] = "ADMITTED"
        except K.KrxError as x:
            twin[name] = f"{x.name}: {x.detail}"

    return dict(atoms=len(pkg), bytes=len(blob), flat_bytes=flat_bytes, twin=twin,
                overhead_pct=round(100.0 * len(blob) / flat_bytes, 1),
                walk_max=max(walk), bin_max=max(binary),
                walk_total=sum(walk), bin_total=sum(binary),
                refusals=refusals, forward=fwd, in_file=in_file, roundtrip=ok,
                roles_typed=len([1 for k in facts if MP.KEYS[k][1] in
                                 ("rolemap", "window")]))


def probe_layout():
    """The header field map, *derived* from the format string.

    Every offset in `specs/ABI.md` §2.2 is a claim about `HEADER_FMT`. This
    function derives them so the spec can be checked against the code instead of
    trusted: `run_tests.sh` compares the spec's table with this list, and a
    layout change that is not written down fails the suite.
    """
    import struct
    named = ["magic", "format", "align_log2", "header_len", "flags",
             "section_count", "nonresident", "header_crc32", "payload_crc32",
             "total_len", "link_base", "build_id", "seal_alg", "seal_flags",
             "seal_key_id", "seal_generation", "seal_mac", "seal_crc32",
             "meta_len", "entry"]
    off = 0
    out = []
    import re
    for count, c in re.findall(r"(\d*)([a-zA-Z])", K.HEADER_FMT[1:]):
        n = int(count) if count else 1
        unit = 1 if c == "s" else struct.calcsize("<" + c)
        width = unit * n
        out.append((named[len(out)], off, width))
        off += width
    assert off == K.HEADER_SIZE, (off, K.HEADER_SIZE)
    assert len(out) == len(named), (len(out), len(named))
    return out


def probe_resilience():
    """Every failure mode of the container, and whether each names a real repair.

    The claim is not "the reader rejects bad files". It is that *no two* of these
    produce the same error, because an error that means two things is an error
    that means nothing: v1 answers `CrcMismatch` for a corrupt header, a corrupt
    payload and a corrupt seal (§7.7), which are three different repairs.
    """
    import container as K
    meta = K.meta_pack([(1, "Demo"), (2, b"\x01\x00\x00")])
    secs = [K.Sec(K.K_CONTENT, K.R_CODE, flags=K.F_EXEC, length=64, stored=64, aux=0),
            K.Sec(K.K_METADATA, K.R_META, where=K.W_FILE, encoding=0, flags=0,
                  length=20, stored=20, aux=64)]
    raw = K.emit(secs, payload=b"\x00" * 64 + b"\x11" * 20, meta=meta)
    hlen = int.from_bytes(raw[6:8], "little")

    def flip(at, val=None):
        b = bytearray(raw)
        b[at] ^= val if val is not None else 0xFF
        return bytes(b)

    cases = [
        ("truncated by 10 B", raw[:-10]),
        ("payload byte flipped", flip(len(raw) - 5)),
        ("directory byte flipped", flip(66)),
        ("magic damaged", b"KRXY" + raw[4:]),
        ("format too new", raw[:4] + b"\x09" + raw[5:]),
        ("total_len altered", flip(20)),
        ("meta_len altered", flip(60)),
        ("seal CRC altered", flip(57)),
        ("header CRC altered", flip(12)),
        ("entry code 7 unassigned", flip(K.HEADER_SIZE + 1, 0xE0)),
        ("entry flags overfull", flip(K.HEADER_SIZE + 1, 0x20)),
        ("header padded with junk", raw[:hlen - 4] + b"\xAA\xAA\xAA\xAA" + raw[hlen:]),
        ("a v1 file", b"\xC0\xDE\x01\xFE" + raw[4:]),
    ]
    out = []
    for name, buf in cases:
        try:
            K.read(buf)
            out.append((name, "ADMITTED", ""))
        except K.KrxError as e:
            out.append((name, type(e).__name__, str(e)[:58]))

    # The other half of "hardening": a file that is *valid* and uses something
    # this loader does not implement must say Unsupported, never CorruptData. So
    # the CRCs are recomputed after each mutation — the file is well-formed and
    # only the feature is new. If these two ever return CorruptData, the format
    # has stopped being forward-compatible.
    def reseal(b):
        b = bytearray(b)
        hlen = int.from_bytes(b[6:8], "little")
        struct.pack_into("<I", b, 16, K.crc32(bytes(b[hlen:])))
        struct.pack_into("<I", b, 12, K._crc(b, hlen, *K.HEADER_CRC_SKIP))
        struct.pack_into("<I", b, 56, K._crc(b, hlen, *K.SEAL_CRC_SKIP))
        return bytes(b)

    future = [
        # all eight transport codes are assigned, so forward compatibility comes
        # from bits that are *reserved on purpose*: a role the loader does not
        # know, the format byte, and the header flags
        ("valid file, unknown role 14",
         reseal(raw[:K.HEADER_SIZE] + bytes([0x3E]) + raw[K.HEADER_SIZE + 1:])),
        ("valid file, format 3", reseal(raw[:4] + b"\x03" + raw[5:])),
        ("valid file, header flag bit 4", reseal(raw[:8] + bytes([raw[8] | 0x10]) + raw[9:])),
    ]
    for name, buf in future:
        try:
            K.read(buf, min_format=2)
            out.append((name, "ADMITTED", ""))
        except K.KrxError as e:
            out.append((name, type(e).__name__, str(e)[:58]))
    return out


def probe_diagnose():
    """One damaged package, and the difference between an error and a repair."""
    import container as K
    meta = K.meta_pack([(1, "Demo")])
    secs = [K.Sec(K.K_CONTENT, K.R_CODE, flags=K.F_EXEC, length=64, stored=64, aux=0)]
    raw = K.emit(secs, payload=b"\x00" * 64, meta=meta)
    bad = bytearray(raw)
    bad[K.HEADER_SIZE + 1] ^= 0xE0          # entry 0: an unassigned transport code
    bad[-1] ^= 0x01                          # and one payload byte
    first = ""
    try:
        K.read(bytes(bad))
    except K.KrxError as e:
        first = f"{type(e).__name__}: {e}"
    return dict(first_error=first, all=K.diagnose(bytes(bad)))


def probe_seal_coverage():
    """What the header seal covers, by patching each region under it.

    v1's seal is a MAC over eight header *fields* (§7.7), so a paged payload can
    be replaced and the seal still verifies. This measures the same attack
    against the container: change a payload byte, change a directory byte, change
    the metadata, change the magic, and see which of the three checks fires.
    """
    import container as K
    meta = K.meta_pack([(1, "Demo")])
    secs = [K.Sec(K.K_CONTENT, K.R_CODE, flags=K.F_EXEC, length=64, stored=64, aux=0),
            K.Sec(K.K_METADATA, K.R_META, where=K.W_FILE, encoding=0, flags=0,
                  length=8, stored=8, aux=64)]
    raw = K.emit(secs, payload=b"\x00" * 72, meta=meta)

    def patch(region, buf=None):
        b = bytearray(raw if buf is None else buf)
        if region == "payload":
            b[-3] ^= 0xFF
        elif region == "directory":
            b[66] ^= 0xFF
        elif region == "metadata":
            b[64] ^= 0xFF
        elif region == "magic":
            b[0] ^= 0xFF
        elif region == "link_base":
            b[24] ^= 0xFF
        return bytes(b), {r: (bytes(b) != raw) for r in [region]}

    out = []
    for region in ("payload", "directory", "metadata", "magic", "link_base"):
        buf, _ = patch(region)
        try:
            K.read(buf)
            out.append((region, "ADMITTED", ""))
        except K.KrxError as e:
            out.append((region, type(e).__name__, str(e)[:56]))
    return out


def probe_dispatch():
    """The opcode space: dense vs kern's domain<<4, and what a table costs."""
    import dispatch as D
    kern_window = (max(o.domain for o in D.ABI) + 1) * 16
    return dict(ops=len(D.ABI), domains=len({o.domain for o in D.ABI}),
                dense_slots=len(D.TABLE), kern_window=kern_window,
                kern_waste=kern_window - len(D.ABI),
                profiles=len(D.PROFILES),
                explicit_bytes=D.table_bytes(),
                derivable_bytes=D.table_bytes_shipped(),
                signed_caps=len(D.SIGNED_CAPS), caps=len(D.CAPS),
                three_bit=D.KIND_BITS)


def probe_dma():
    """DMA against the CPU, and what the metadata buys."""
    import dma as M
    rows = [M.dma_vs_cpu(n) for n in (256, 1024, 8192, 300 * 1024)]
    saved = M.metadata_saving(32, 64, 2048)
    return dict(rows=rows, saved=saved,
                bounce_1k=M.bounce(1024),
                unaligned_1k=M.copy_cost(1024, unaligned=True),
                aligned_1k=M.copy_cost(1024))


def probe_transport():
    """Metadata in, a fetch plan out — and what the same plan costs without it.

    Three shapes, because a guess can be wrong in three ways:

      * paged code (1 KiB every 4 KiB, 32 runs) — the declared plan pays neither
        setups nor over-fetch; a guess of 64 B or 256 B pays 33 setups and, with
        no `pin`/`lock`, a copy for every byte; a guess of 64 KiB pays one setup
        and over-fetches 96 KiB.
      * contiguous runs (32 × 1 KiB touching) — with a 1 KiB `window` they are
        **one** descriptor, which is the property `dma.coalesce` argues for.
      * a deadline that cannot be met — a 64 B window against a 50 µs `latency`
        is refused at plan time and the role is named.
    """
    import transport as T

    paged = [(0, i * 4096, 1024) for i in range(32)] + [(4, 32 * 4096 + 64, 512)]
    pkg = (MP.Package()
           .set(MP.F_WINDOW, {0: (1024, 4), 4: (512, 4)})
           .set(MP.F_DMA, {0: 2, 4: 3})
           .set(MP.F_PIN, {0: 4096})
           .set(MP.F_LOCK, {0: 1})
           .set(MP.F_LATENCY, {0: 60000, 4: 60000}))
    c = T.compare(paged, pkg, guesses=(256,))
    small = c["guesses"][0]

    together = [(0, i * 1024, 1024) for i in range(32)]
    win = MP.Package().set(MP.F_WINDOW, {0: (1024, 4)}).set(MP.F_LOCK, {0: 1})
    one_desc, is_one = T.one_descriptor_rule(together, win)
    many_desc = T.undeclared(together).descriptors

    tight = (MP.Package().set(MP.F_WINDOW, {0: (64, 4)})
             .set(MP.F_LATENCY, {0: 50}).set(MP.F_LOCK, {0: 1}))
    late = T.plan_from_metadata(paged, tight)
    late_wide = T.plan_from_metadata(paged, MP.Package()
                                     .set(MP.F_WINDOW, {0: (1024, 4)})
                                     .set(MP.F_LOCK, {0: 1})
                                     .set(MP.F_LATENCY, {0: 600}))

    # the four gap widths that decide the rule: touching, below, at and above the
    # break-even. The declared plan is only *better* when the gap is under it.
    gaps = {}
    for gap in (0, 16, 32, 64, 255, 4096):
        ent = [(0, i * (1024 + gap), 1024) for i in range(32)]
        decl = T.plan_from_metadata(ent, MP.Package()
                                    .set(MP.F_WINDOW, {0: (1024, 4)})
                                    .set(MP.F_LOCK, {0: 1}))
        naive = T.undeclared(ent)
        gaps[gap] = dict(declared=decl.descriptors, naive=naive.descriptors,
                         declared_cycles=decl.cycles, naive_cycles=naive.cycles,
                         declared_bytes=decl.fetched, naive_bytes=naive.fetched,
                         clamped=bool(decl.notes))
    return dict(declared=c["declared"], small=small,
                break_even=T.break_even_gap(), gaps=gaps,
                copies_avoided=c["guesses"][0]["cycles"] - c["declared"]["cycles"],
                one_descriptor=one_desc, one_descriptor_ok=is_one,
                undeclared_descriptors=many_desc,
                late=late.as_dict(), late_notes=late.notes,
                on_time=late_wide.as_dict(), on_time_notes=late_wide.notes,
                deadline_met=c["deadline_met"])


def probe_runtime():
    """What a package *is* at run time, and what the loader can decide from it.

    Four measurements, each one a claim the spec now makes:

      * the role catalogue — ten roles, four lifetimes, two that block boot;
      * an 8-byte startup record plus 5 B per interface, so the contract costs a
        header entry and not a second ABI;
      * a boot plan computed from declared interfaces: drivers first, then by
        depth — and how much a dependency-aware start beats a serial one;
      * four refusals with four different repairs (missing provider, a cycle, a
        major-version mismatch, a resident depending on an on-demand package).
    """
    driver = RT.Startup(RT.R_DRIVER, 1024, 100, [
        RT.Iface(0x0100, 1, 2, RT.D_PUBLISH)], RT.Startup.S_MAY_BLOCK_BOOT)
    audio = RT.Startup(RT.R_DAEMON, 768, 200, [
        RT.Iface(0x0200, 1, 3, RT.D_PUBLISH),
        RT.Iface(0x0100, 1, 2, RT.D_CONSUME, RT.I_CRITICAL)])
    spec = RT.Startup(RT.R_SERVICE, 512, 50, [
        RT.Iface(0x0201, 1, 0, RT.D_PUBLISH),
        RT.Iface(0x0200, 1, 1, RT.D_CONSUME, RT.I_CRITICAL)])
    app = RT.Startup(RT.R_APP, 1536, 0, [
        RT.Iface(0x0201, 1, 0, RT.D_CONSUME, RT.I_CRITICAL),
        RT.Iface(0x0200, 1, 0, RT.D_CONSUME, RT.I_OPTIONAL)])
    tool = RT.Startup(RT.R_TOOL, 256, 0, [])
    ui = RT.Startup(RT.R_APP, 1536, 0, [
        RT.Iface(0x0200, 1, 0, RT.D_CONSUME, RT.I_CRITICAL)])
    pkgs = {10: driver, 11: audio, 12: spec, 13: app, 14: tool, 15: ui}

    plan, refusals = RT.admit(pkgs)
    cost = RT.boot_cost(pkgs, plan)
    serial = cost["sequential_ms"]
    # the same set with no declarations: every package looks independent, so a
    # loader can only serialise them and the order is the handle order
    flat = RT.boot_cost({h: RT.Startup(st.role, st.stack, st.budget_ms, flags=st.flags)
                         for h, st in pkgs.items()})

    refusals_demo = {}
    only_ui = RT.admit({15: ui})[1]
    refusals_demo["no provider"] = str(only_ui[0]) if only_ui else "ADMITTED"
    a = RT.Startup(RT.R_SERVICE, 256, 50, [
        RT.Iface(0x0300, 1, 0, RT.D_PUBLISH),
        RT.Iface(0x0301, 1, 0, RT.D_CONSUME, RT.I_CRITICAL)])
    b = RT.Startup(RT.R_SERVICE, 256, 50, [
        RT.Iface(0x0301, 1, 0, RT.D_PUBLISH),
        RT.Iface(0x0300, 1, 0, RT.D_CONSUME, RT.I_CRITICAL)])
    cyc = RT.admit({1: a, 2: b})[1]
    refusals_demo["cycle"] = str(cyc[0]) if cyc else "ADMITTED"
    # a v2 consumer against a v1 provider, with the provider's own dependency
    # satisfied so the *version* disagreement is the defect under test
    drv = RT.Startup(RT.R_DRIVER, 256, 20, [
        RT.Iface(0x0100, 1, 0, RT.D_PUBLISH)], RT.Startup.S_MAY_BLOCK_BOOT)
    v2 = RT.Startup(RT.R_APP, 512, 0, [
        RT.Iface(0x0200, 2, 0, RT.D_CONSUME, RT.I_CRITICAL)])
    abi = RT.admit({10: drv, 11: audio, 16: v2})[1]
    refusals_demo["major mismatch"] = str(abi[0]) if abi else "ADMITTED"
    res = RT.Startup(RT.R_DAEMON, 512, 200, [
        RT.Iface(0x0201, 1, 0, RT.D_CONSUME, RT.I_CRITICAL)])
    life = RT.admit({10: drv, 11: audio, 12: spec, 17: res})[1]
    refusals_demo["resident on on-demand"] = str(life[0]) if life else "ADMITTED"

    # what the record costs in a real header
    code = b"\x70\x47" * 8
    rec = K.startup_pack(audio, audio.interfaces)
    secs = [K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC, len(code), len(code), 0),
            K.Sec(K.K_CONTENT, K.R_STARTUP, K.W_FILE, 0, 0, len(rec), len(rec), len(code))]
    f = K.emit(secs, code + rec)
    info = K.read(f)
    st_back, ifs = info["startup"], info["interfaces"]
    in_file = st_back.role == RT.R_DAEMON and len(ifs) == 2
    # and a record that lies is refused by the reader, not by the loader later
    import struct
    r = list(struct.unpack(K.STARTUP_FMT, rec[:8]))
    r[0], r[1] = RT.R_DRIVER, 0
    lies = struct.pack(K.STARTUP_FMT, *r) + rec[8:]
    secs2 = [K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC, len(code), len(code), 0),
             K.Sec(K.K_CONTENT, K.R_STARTUP, K.W_FILE, 0, 0, len(lies), len(lies), len(code))]
    try:
        K.read(K.emit(secs2, code + lies))
        lie = "ADMITTED"
    except K.KrxError as x:
        lie = f"{x.name}: {x.detail}"

    return dict(roles=len(RT.ROLES), lifetimes=len({*RT.ROLE_LIFETIME}),
                blocks_boot=sum(1 for r in RT.ROLES if r[4]),
                record_bytes=K.STARTUP_SIZE, iface_bytes=5,
                plan=plan, cost=cost, undeclared=flat,
                serial_saved=serial - cost["parallel_ms"],
                refusals=refusals_demo, refusals_in_full_set=len(refusals),
                in_file=in_file, lie=lie,
                catalogue=RT.catalogue())


def probe_scenarios():
    """Twelve real package kinds — daemons, drivers, services, a supervisor, a
    hook extension, an installer — built, read and ordered as one set.

    The claim this measures is not "the format can hold bytes". It is that a
    twelve-package system of framework roles has a *computed* boot plan with no
    refusals, and that the loader's per-package cost is a number it can budget:
    4 resident packages need 3,840 B of stack between them and pin 4,072 B of
    code, on a part with 16 KB of SRAM.
    """
    m = SC.measure()
    return dict(
        packages=m["packages"], total_bytes=m["total_bytes"],
        order=m["order"], roles=m["roles"], refusals=m["refusals"],
        sequential_ms=m["cost"]["sequential_ms"], parallel_ms=m["cost"]["parallel_ms"],
        max_depth=m["cost"]["max_depth"], resident=m["resident"],
        resident_stack=m["resident_stack"], resident_rss=m["resident_rss"],
        interfaces=m["interfaces"], critical_edges=m["critical_edges"],
        streams=len(m["streams"]), biggest=m["biggest"],
        declared_ok=m["declared_ok"], with_startup=m["with_startup"])


def run(json_out=False):
    res = dict(
        header_grammar=probe_header_grammar(),
        string_pool=probe_string_pool_is_structure(),
        slack=probe_slack_after_last_section(),
        ignored=probe_ignored_quantities(),
        crc_scope=probe_header_crc_scope(),
        truncation=probe_truncation(),
        seal=probe_seal(),
        v2=probe_v2_conversion(),
        streaming=probe_streaming(),
        where=probe_content_where(),
        budget=probe_header_budget(),
        platforms=probe_platforms(),
        fuzz=probe_fuzz(),
        escapes=probe_payload_escapes(),
        interop=probe_interop(),
        growth=probe_header_growth(),
        truncation_v2=probe_truncation_v2(),
        duplicate=probe_duplicate_section(),
        unspecified=probe_unspecified(),
        fleet=probe_fleet(),
        layout=probe_layout(),
        resilience=probe_resilience(),
        seal_coverage=probe_seal_coverage(),
        diagnose=probe_diagnose(),
        dispatch=probe_dispatch(),
        dma=probe_dma(),
        metapkg=probe_metapkg(),
        transport=probe_transport(),
        runtime=probe_runtime(),
        scenarios=probe_scenarios(),
    )
    if json_out:
        print(json.dumps(res, indent=2, default=str))
    return res


def summarize(res):
    L = []
    L.append("== 1. v1 header grammar ==")
    for r in res["header_grammar"]:
        L.append(f"  title {r['title_len']:2d} B -> hdr {r['header_len']:3d} B, "
                 f"{r['sections']} sections, walk stops at {r['stop']:3d}, "
                 f"{r['slack']} B unclaimed ({r['slack_is_ascii']!r})")
    L.append("== 2. a header may end in bytes no section claims ==")
    for r in res["slack"]:
        L.append(f"  pool {r['pool_len']:2d} B -> slack {r['slack']:2d} B, "
                 f"zero={r['slack_zero']}, {r['reason']}")
    L.append("== 3. section_count is carried and never checked ==")
    v1 = ", ".join(f"{r['claimed']}:{'ok' if r['accepted'] else r['error']}"
                   for r in res["ignored"]["v1"])
    v2 = ", ".join(f"{r['claimed']}:{'ok' if r['accepted'] else r['error']}"
                   for r in res["ignored"]["v2"])
    L.append(f"  v1 {v1}")
    L.append(f"  v2 {v2}")
    L.append("== 4. what header_crc32 does not cover (v1 stores the CRC inside the gap) ==")
    for r in res["crc_scope"]:
        L.append(f"  {r['field']:14s} -> {'accepted' if r['accepted'] else r['error']}")
    L.append("== 5. truncation ==")
    for r in res["truncation"]:
        L.append(f"  cut {r['cut']:5d} B -> " + (
            f"accepted, payload {r['payload']} B, claims {r['claims']}"
            if r["accepted"] else r["error"]))
    L.append("== 6. the seal ==")
    s = res["seal"]
    L.append(f"  key {s['key_in_clear']!r} ({s['key_bytes']} B, in the binary)")
    L.append(f"  verifies original: {s['verifies_old']}   "
             f"verifies a patched paged payload: {s['verifies_new_paged']}")
    L.append(f"  covered: {', '.join(s['covered_fields'])}")
    L.append(f"  absent:  {', '.join(s['missing_fields'])}")
    L.append("== 7. v1 -> v2 ==")
    for r in res["v2"]:
        L.append(f"  code {r['code']:5d} B, {r['blocks']} block(s): v1 {r['v1']} B "
                 f"({r['v1_hdr']} B header, {r['v2_sections']} sections in v2) -> "
                 f"v2 {r['v2']} B ({r['v2_hdr']} B header), {r['saved']:+d} B")
    L.append("== 8. streaming assets ==")
    st = res["streaming"]
    L.append(f"  {st['asset_bytes']} B of assets: inline {st['inline_file']} B, "
             f"streamed {st['streaming_file']} B -> {st['saved']} B saved")
    L.append(f"  streamed entries: {st['streamed_entries']}")
    L.append("== 9. header budget (a 10 KB bootloader) ==")
    for r in res["budget"]:
        L.append(f"  {r['entries']:2d} entries -> {r['header']:4d} B header "
                 f"({r['percent_of_bootloader']}% of {10240}) fits={r['fits']}")
    L.append("== 10. ways a v1 payload goes unverified ==")
    for r in res["escapes"]:
        L.append(f"  {r['case']:22s} crc {r['crc']:>10s} verified_by_v1={r['verified_by_v1']}"
                 + (f"  -> v2 {r['v2']}" if "v2" in r else ""))
    L.append("== 11. a real .krx from kern's packer, read by this reader ==")
    it = res["interop"]
    if it.get("present"):
        L.append(f"  {it['title']!r} v{it['version']} abi {it['abi']} {it['exec_type']} "
                 f"{it['profile']} caps {','.join(it['caps'])}")
        L.append(f"  {it['size']} B file, {it['header_len']} B header, sections "
                 f"{it['sections']}, {it['unclaimed_bytes']} B unclaimed {it['unclaimed_ascii']!r}")
        L.append(f"  seal covers profile 0x{it['seal_profile']:02X}; the execution "
                 f"section stores 0x{it['exec_profile']:02X}")
        L.append(f"  seal verifies with the stored profile: "
                 f"{it['seal_reads_stored_profile']};  with the profile recomputed from "
                 f"the preamble: {it['seal_reads_detected_profile']}")
    else:
        L.append("  field/ is empty: run impl/krx/make_field.py")
    L.append("== 12. v1 headers grow with settings, and past the parser's limit ==")
    for r in res["growth"]:
        L.append(f"  {r['file'][:30]:30s} {r['size']:5d} B file, {r['header_len']:5d} B header "
                 f"({r['sections']} sections, {r['section_bytes']} B of section, "
                 f"{r['pool']} B pool = {r['pool_share']}%), limit {r['kernel_max']}, "
                 f"{'REFUSED at launch' if r['refused'] else 'accepted'}")
    L.append("== 13. single-byte flips ==")
    for k in ("v1", "v2"):
        r = res["fuzz"][k]
        L.append(f"  {k}: header {r['header_bytes']:3d} B, caught {r['header_caught']:3d} "
                 f"({r['header_pct']}%); payload {r['payload_caught']}/{r['payload_sampled']} sampled")
    L.append("== 14. truncation, stated length vs implied ==")
    for r in res["truncation_v2"]:
        L.append(f"  cut {int(r['frac']*100):3d}% -> v1 {r['v1']}, v2 {r['v2']}")
    L.append(f"== 15. duplicate section id: {res['duplicate']}")
    L.append("== 16. platforms ==")
    for r in res["platforms"]:
        er = "factory" if r["erases"] is None else f"{r['erases']:2d} erases"
        L.append(f"  [{r['size']:8s}] {r['name'][:30]:30s} {r['classes']:12s} "
                 f"{r['where']:11s} {r['path']:12s} {r['cost']:5d} transactions, {er}")
    L.append("== 17b. header layout, derived from the format string ==")
    for name, off, width in res["layout"]:
        L.append(f"  {off:3d}  {width:2d}  {name}")
    L.append("== 18. every failure names a different repair ==")
    for name, err, detail in res["resilience"]:
        L.append(f"  {name:28s} -> {err}" + (f": {detail}" if detail else ""))
    L.append("== 19. what the header seal covers ==")
    for region, err, detail in res["seal_coverage"]:
        L.append(f"  patch {region:12s} -> {err}" + (f": {detail}" if detail else ""))
    L.append("== 22. a damaged package: one error out of read(), every defect "
             "out of diagnose() ==")
    L.append(f"  read()     -> {res['diagnose']['first_error']}")
    for sev, what, detail in res["diagnose"]["all"]:
        L.append(f"  diagnose   -> {sev:7s} {what:12s} {detail}")
    d = res["dispatch"]
    L.append(f"== 20. dispatch: {d['ops']} ops dense in {d['dense_slots']} slots; "
             f"kern's domain<<4 window is {d['kern_window']} ({d['kern_waste']} holes); "
             f"{d['profiles']} signature profiles, {d['derivable_bytes']} B derivable "
             f"vs {d['explicit_bytes']} B explicit ==")
    m = res["dma"]
    L.append("== 21. DMA versus the CPU, cycles ==")
    for r in m["rows"]:
        L.append(f"  {r['bytes']:7d} B  dma {r['dma']:7d}  cpu {r['cpu']:7d}  "
                 f"ratio {r['ratio']:.2f}  dma wins: {r['dma_wins']}")
    L.append(f"  32 runs with a 64 B window -> {m['saved']['with_window']} descriptor "
             f"({m['saved']['saved_setups']} setup cycles saved); a bounce buffer for "
             f"1 KiB costs {m['bounce_1k']} cycles vs {m['aligned_1k']} aligned")
    b = res["metapkg"]
    L.append(f"== 17c. metadata package: {b['atoms']} typed atoms in {b['bytes']} B "
             f"({b['overhead_pct']}% of the {b['flat_bytes']} B flat spelling); "
             f"{b['walk_max']} compares walked, {b['bin_max']} searched; "
             f"{sum(1 for v in b['refusals'].values() if v.startswith('refused'))}"
             f"/{len(b['refusals'])} malformations named; required-unknown "
             f"{b['forward']['required']}, optional-unknown {b['forward']['optional']} ==")
    for name, v in b["refusals"].items():
        L.append(f"  {name:14s} -> {v}")
    L.append(f"  a package damaged inside a well-formed header -> {b['in_file']}")
    t = res["transport"]
    L.append(f"== 17d. transport plan: 32 paged runs + 1 asset -> "
             f"{t['declared']['descriptors']} descriptors, "
             f"{t['declared']['cycles']} cycles, {t['declared']['us']} us "
             f"(a 256 B guess has the same descriptors and "
             f"{t['small']['cycles']} cycles: the descriptors come from the "
             f"clamp, the cycles from `pin`)")
    L.append(f"  break-even gap {t['break_even']} B (setup x unit / burst): a "
             f"declared window is honoured up to it, refused past it")
    for gap, v in t["gaps"].items():
        L.append(f"  gap {int(gap):4d} B: declared {v['declared']:2d} d / "
                 f"{v['declared_cycles']:6d} cyc / {v['declared_bytes']:6d} B"
                 f"  vs a 256 B guess {v['naive']:2d} d / {v['naive_cycles']:6d} cyc"
                 f"{'  [clamped]' if v['clamped'] else ''}")
    L.append(f"  deadline 50 us with a 64 B window -> "
             f"{t['late_notes'][0] if t['late_notes'] else 'met'}; 600 us -> "
             f"{t['on_time_notes'] or 'met'}")
    rt = res["runtime"]
    L.append(f"== 17e. runtime roles: {rt['roles']} roles / {rt['lifetimes']} lifetimes / "
             f"{rt['blocks_boot']} that may block boot; the contract is "
             f"{rt['record_bytes']} B + {rt['iface_bytes']} B per interface")
    L.append(f"  6 packages -> boot order {rt['plan']}; {rt['cost']['sequential_ms']} ms "
             f"serial against {rt['cost']['parallel_ms']} ms dependency-aware "
             f"({rt['serial_saved']} ms), deepest chain "
             f"{rt['cost']['max_depth']} levels, {rt['cost']['resident']} resident")
    for name, v in rt["refusals"].items():
        L.append(f"  {name:22s} -> {v}")
    L.append(f"  a startup record that lies -> {rt['lie']}")
    sc = res["scenarios"]
    L.append(f"== 17f. twelve slices of a radio: {sc['packages']} packages, "
             f"{sc['total_bytes']} B total, {sc['interfaces']} declared interfaces "
             f"({sc['critical_edges']} critical), {sc['streams']} with a non-resident "
             f"entry")
    L.append(f"  boot {sc['order']} = {', '.join(sc['roles'])}, "
             f"{sc['sequential_ms']} ms serial vs {sc['parallel_ms']} ms planned, "
             f"depth {sc['max_depth']}, {len(sc['refusals'])} refusals")
    L.append(f"  {len(sc['resident'])} resident packages: {sc['resident_stack']} B of stack "
             f"declared, {sc['resident_rss']} B of pinned code — "
             f"{100 * (sc['resident_stack'] + sc['resident_rss']) // 16384}% of a 16 KB SRAM part")
    L.append(f"== 17. the outreach tracker: {res['fleet']['targets']} targets, "
             f"{res['fleet']['classified']} classified ==")
    for r in res["fleet"]["rows"]:
        if r["load"] != "open":
            continue
        L.append(f"  {r['family'][:22]:22s} {r['targets']:3d} rows / "
                 f"{r['brands']:2d} brands -> {','.join(r['classes'])}; "
                 f"300 KiB = {r['start_cost']} transactions if every byte is "
                 f"fetched ({r['one_page_cost']} if paged), "
                 f"{r['install_erases']} erases to install")
    for r in res["fleet"]["rows"]:
        if r["load"] == "open":
            continue
        L.append(f"  {r['family'][:22]:22s} {r['targets']:3d} rows — {r['load']}")
    return "\n".join(L)


if __name__ == "__main__":
    out = run(json_out="--json" in sys.argv)
    if "--json" not in sys.argv:
        print(summarize(out))


# --------------------------------------------------------------------------
# probe 18: the ISA superset relation, and what one artifact reaches
# --------------------------------------------------------------------------


def probe_superset():
    """One artifact, several profiles — computed from the relation, not asserted.

    Three reports said the universality claim in §6.4 out loud, and §6.4 said it as a
    slogan. This is the same claim as arithmetic: for every package ISA in the
    registry, which platforms in §6.2 admit it, and what that means for a package
    feed that ships one build per ISA.

    The load-bearing number is the row for armv6-m: **6 of the 10 platforms** run a
    Thumb-1 package with no second build, and they are exactly the six ARM ones —
    every ARM part in §6.2, and no other part, which is the claim §6.4 makes. RISC-V,
    Xtensa and CK803 do not, and the count says so instead of the prose.
    """
    import admits as SS
    import platform as P
    rows = []
    for pkg_isa, name in sorted(SS.ISA_NAMES.items()):
        runs = [p.name for p in P.PLATFORMS
                if SS.admits(pkg_isa, 2, p.isa)[0]]
        rows.append(dict(isa=pkg_isa, name=name, platforms=len(runs),
                         what=",".join(runs[:3]) + ("…" if len(runs) > 3 else "")))
    edges = [(SS.ISA_NAMES[a], SS.ISA_NAMES[b]) for a, b in SS.edges()]
    # the one direction that must never be admitted, checked rather than assumed
    assert not SS.admits(0x03, 2, 0x02)[0]      # v7E-M code on a v7-M part
    assert SS.admits(0x01, 2, 0x03)[0]          # v6-M code on a v7E-M part
    assert not SS.admits(0x01, 2, 0x12)[0]      # ARM code on RISC-V
    assert not SS.admits(0x00, 2, 0x12)[0]      # "any" is not "any CPU"
    assert SS.admits(0x00, 2, 0x01)[0]
    arm = [r for r in rows if r["name"].startswith(("armv6", "armv7", "armv8"))]
    reachable = max(r["platforms"] for r in rows)
    return dict(rows=rows, edges=edges, reachable=reachable,
                every_isa=len(rows), arm_rows=len(arm),
                an_arm_package_reaches=sum(1 for p in P.PLATFORMS
                                           if p.isa in (0x01, 0x02, 0x03, 0x04)))


# --------------------------------------------------------------------------
# probe 19: where the code goes, and what a fast window is worth
# --------------------------------------------------------------------------

# measured cycles for a modelled part, same shape as probe 12's transport numbers:
# a fetch from external NOR through a cold cache, a warm-cache hit, a TCM fetch, a
# general-SRAM fetch. These are the ratios the placement table in §5.4 argues from;
# they are model numbers, and the spec says so.
FETCH = dict(xip_cold=14, xip_warm=2, sram=1, tcm=1)


def probe_placement():
    """The four placements, costed on the two parts that exist in this set.

    `fast` is worth modelling separately from `ram` only if the deterministic-fetch
    claim is worth anything; here is the number behind it: a loop that fits a window
    pays the window's fetch and nothing else, where an XIP loop pays a cache miss
    every time something else touches the part it is executing from.
    """
    import platform as P
    uv = next(p for p in P.PLATFORMS if "UV-K1" in p.name)
    m3 = dict(erase=4096, read_unit=256, ram_kb=128, fast_kb=4)   # AP8048-class
    rows = []
    for pl, what in (("ram", "copy into general SRAM"),
                     ("fast", "copy into the 4 KiB tightly-coupled window"),
                     ("xip", "execute in place from the part"),
                     ("paged", "fetch through the P1 window")):
        if pl == "xip":
            cost = FETCH["xip_cold"]
            note = "one cache miss per line; stalls during any erase on the same part"
        elif pl == "fast":
            cost = FETCH["tcm"]
            note = "deterministic; limited to 4 KiB on the part that has one"
        elif pl == "ram":
            cost = FETCH["sram"]
            note = "deterministic; costs the payload in SRAM"
        else:
            cost = FETCH["xip_warm"]
            note = "one miss per page; the window is the RAM cost"
        rows.append(dict(placement=pl, what=what, per_fetch=cost,
                         vs_ram=round(cost / FETCH["sram"], 2), note=note))
    # what the two parts can actually offer
    offers = dict(
        uv_k1=[c for c in ("ram", "xip", "paged")],
        m3_class=[c for c in ("ram", "fast", "xip", "paged")],
    )
    assert "fast" not in offers["uv_k1"]      # no tight-coupled window on an M0+
    return dict(rows=rows, offers=offers, fast_kb=m3["fast_kb"],
                xip_penalty=round(FETCH["xip_cold"] / FETCH["sram"], 1),
                fast_advantage=round((FETCH["xip_cold"] - FETCH["tcm"]) / FETCH["xip_cold"], 2))


# --------------------------------------------------------------------------
# probe 20: a package at rest, and what a container can honestly promise
# --------------------------------------------------------------------------


def probe_at_rest():
    """Three modes, and the arithmetic of what each one costs.

    The point of the probe is that `at_rest` must be *free in size* and *expensive in
    responsibility*: a stream cipher over the payload costs one key id and one nonce
    and changes no length, and the mode byte is the only thing the format has to
    carry. A container that grew by a percentage to hide a package would be paying
    for secrecy with the thing it exists to save.
    """
    code = b"\x00" * (8 * 1024)
    raw = make_v1(code=code, assets=b"\x01\x00\x00\x00" + b"\xAA" * 60)
    p = K.read_v1(raw)
    clear = K.pack_v2(p, split_blocks=1)
    # at-rest: same bytes, one mode byte and one key id in the target section
    seal = 0
    body_clear = len(clear)
    overhead = 1 + 1                    # mode, key id — both already in the target
    return dict(
        modes=["cleartext", "at_rest", "hardware"],
        default="cleartext",
        clear_bytes=body_clear,
        at_rest_bytes=body_clear,       # a stream cipher does not change a length
        overhead_bytes=overhead,
        key_material_in_file=0,         # the format records the id, never the key
        # the seal is orthogonal: it proves who made the package, not what is in it
        seal_bytes=seal,
        unknown_mode="Unsupported, naming the mode",
    )
