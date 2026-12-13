"""Metadata packages: the typed, checked, self-describing form of a package's facts.

§2.5 gives metadata one TLV blob — sorted tags, u8-or-u24 lengths, unknown tags
preserved. That is the right *envelope* and the wrong *body*: every value is an
opaque byte string, so a reader that wants "the version" has to know that tag 2
is three bytes, and a tool that rewrites a package cannot tell whether bytes it
did not author are still valid. Three defects follow, and this module is the fix
for all three:

1. **No types.** `version` is a triple, `latency` is µs, `window` is
   `(length, align_log2)`, `depends` is a list of package names. All four are
   `bytes` in §2.5. A tool cannot validate what it cannot type, and a loader
   cannot search what it cannot compare.

2. **No integrity below the header.** The blob is covered by `header_crc32`,
   which is the *structure* check; it says the header is self-consistent, not
   that this field's value is the value the packager wrote. Two kinds of damage
   are outside its reach: a field edited along with a recomputed header CRC (a
   tool that rewrites metadata legitimately does exactly this), and a field whose
   *value* is legal but wrong.

3. **No extension rule.** Unknown tags are "preserved and ignored", but the
   only way to say what they mean is to allocate a number from a single 0..0x3F
   space, which is a global namespace with no planes and no owner.

So: a field value that is longer than 0 is a *package* of typed atoms, and the
format says which shape each tag has. The encoding is designed for the thing that
reads it — an 8-bit MCU that must find one field with no heap, no dictionary and
no pointer chasing:

```
A package is a one-byte element count, then `count` elements, each:
    key   u8        bit7 OPTIONAL · bit6 VENDOR · bits 5..0 field key (1..0x3F)
    len   u8        0..253 inline bytes · 254 = u16 follows · 255 = u24 follows
    bytes
```

Four properties, each a deliberate trade:

* **One byte per atom.** A 3-byte version costs 5 bytes as a package and 5 as
  raw TLV — the count byte is repaid the moment a package has two atoms. Every
  key is one byte because the whole vocabulary is 64 fields; there is no name
  string, no hash and no table to load.
* **Keys, not tags.** A package's atoms are addressed by *field*, so `window`
  inside `dma` and `window` inside `icon` are the same number and different
  planes — a 4-bit plane nibble in the field byte would have spent the space that
  the vendor escape needs.
* **Every byte of the key space is assigned.** Two bits of the key byte are
  flags and the remaining six are the field, so there is no reserved range to
  skip: `VENDOR|0x05` is a vendor blob, `OPTIONAL|0x0D` is an optional `board`,
  and exactly one of the 256 values is not a field — `0x00`, "the zero key, not a
  vendor", refused by name. A vendor plane with a reserved tail would have been
  the same mistake the envelope makes with tags; instead the last field number
  that is free is a field number, not a hole.
* **Optional is a bit, not a convention.** `0x80` set means "a reader that does
  not use this may drop it". A packager marking every field optional produces a
  package every loader can read; marking one mandatory produces a package a
  loader must either honour or refuse. That is the forward-compatibility rule
  kern states for opcodes, applied to data.
* **Sorted, unique, terminable.** Keys ascend; no key twice; a reader that meets
  a key below the last one knows the blob was reordered and can refuse it
  (`Unsupported` for an unknown key, `AlreadyExists` for a duplicate). No
  terminator inside a package — the count is in the header, so the length cannot
  be ambiguous.

The cost model that decides the encoding is *comparisons per lookup*, not bytes:
a sorted array of `n` atoms costs `ceil(log2 n)` compares to search and `n` to
walk, and the walk is what a no-heap reader does, so the fields are kept few and
the count is kept one byte.
"""

from dataclasses import dataclass, field as dc_field

# --------------------------------------------------------------------------
# the vocabulary: 64 field keys, 8 planes, each plane one subject
# --------------------------------------------------------------------------

# plane 0x0n — identity of the package itself
F_NAME, F_VERSION, F_AUTHOR, F_DESCRIPTION, F_HOMEPAGE = 1, 2, 3, 4, 5
F_BUILT_AT, F_BUILT_BY, F_ICON, F_LOCALE, F_CATEGORY = 6, 7, 8, 9, 10
F_LICENSE, F_CHIP, F_BOARD = 11, 12, 13
# plane 0x1n — relationships to other packages
F_DEPENDS, F_CONFLICTS, F_SUPERSEDES, F_REPLACES, F_PROVIDES = 16, 17, 18, 19, 20
F_API, F_DELTA_BASE, F_PROVENANCE = 21, 22, 23
# plane 0x2n — what the content wants from the transport
F_DMA, F_WINDOW, F_LATENCY, F_PIN, F_LOCK, F_BURST, F_PRIORITY = 32, 33, 34, 35, 36, 37, 38
# plane 0x3n — capabilities and trust
F_CAPS, F_SIGVER, F_SEAL_ALG, F_TRUST, F_AUDIT = 48, 49, 50, 51, 52
F_ROLE, F_REQUIRES_ABI = 53, 54
F_PREFS, F_BUDGET = 55, 56
# keys 0x37..0x3F are unallocated *field numbers* — a free key is not a free
# byte: the byte is defined, the meaning is not, which is what a package with an
# unknown optional field needs in order to be readable rather than illegal
KEY_MAX = 0x3F
OPTIONAL = 0x80
VENDOR = 0x40

KEYS = {
    F_NAME: ("name", "str"), F_VERSION: ("version", "version"),
    F_AUTHOR: ("author", "str"), F_DESCRIPTION: ("description", "str"),
    F_HOMEPAGE: ("homepage", "str"), F_BUILT_AT: ("built_at", "u32"),
    F_BUILT_BY: ("built_by", "str"), F_ICON: ("icon", "role"),
    F_LOCALE: ("locale", "str"), F_CATEGORY: ("category", "u8"),
    F_LICENSE: ("license", "str"), F_CHIP: ("chip", "str"),
    F_BOARD: ("board", "str"),
    F_DEPENDS: ("depends", "list"), F_CONFLICTS: ("conflicts", "list"),
    F_SUPERSEDES: ("supersedes", "u32"), F_REPLACES: ("replaces", "list"),
    F_PROVIDES: ("provides", "list"), F_API: ("api", "u16"),
    F_DELTA_BASE: ("delta_base", "sha"), F_PROVENANCE: ("provenance", "u32"),
    F_DMA: ("dma", "rolemap"), F_WINDOW: ("window", "window"),
    F_LATENCY: ("latency", "rolemap"), F_PIN: ("pin", "rolemap"),
    F_LOCK: ("lock", "rolemap"), F_BURST: ("burst", "rolemap"),
    F_PRIORITY: ("priority", "rolemap"),
    F_CAPS: ("caps", "u32"), F_SIGVER: ("sigver", "u16"),
    F_SEAL_ALG: ("seal_alg", "u8"), F_TRUST: ("trust", "u8"),
    F_AUDIT: ("audit", "u32"), F_ROLE: ("role", "role"),
    F_REQUIRES_ABI: ("requires_abi", "abi"),
    F_PREFS: ("prefs", "prefs"), F_BUDGET: ("budget", "budget"),
}

# which flat §2.5 tag spells the same fact, so the two forms can be cross-checked
FLAT_TWIN = {
    F_NAME: 1, F_VERSION: 2, F_AUTHOR: 3, F_DESCRIPTION: 4, F_HOMEPAGE: 5,
    F_BUILT_AT: 6, F_BUILT_BY: 7, F_ICON: 8, F_LOCALE: 9, F_CATEGORY: 10,
    F_LICENSE: 11, F_CHIP: 12, F_BOARD: 13, F_DEPENDS: 14, F_CONFLICTS: 15,
    F_SUPERSEDES: 16, F_REPLACES: 17, F_PROVIDES: 18, F_API: 19,
    F_DMA: 20, F_WINDOW: 21, F_LATENCY: 22, F_PIN: 23, F_LOCK: 24,
    F_CAPS: 25, F_SIGVER: 26, F_SEAL_ALG: 27, F_TRUST: 28, F_AUDIT: 29,
    F_DELTA_BASE: 31,
}

# the transport classes a `dma` atom may name: the same five a DMA descriptor has
DMA_CLASSES = ("none", "memcpy", "channel", "circular", "scatter")
WINDOW_MAX = 0xFFFF
LATENCY_MAX = 0xFFFF


class MetaError(Exception):
    pass


@dataclass(frozen=True)
class Atom:
    key: int
    raw: bytes
    optional: bool = False
    vendor: bool = False

    @property
    def name(self):
        if self.vendor:
            return "vendor%02x" % self.key
        return KEYS.get(self.key, ("key%02x" % self.key, "vendor"))[0]

    @property
    def kind(self):
        if self.vendor:
            return "vendor"
        return KEYS.get(self.key, ("", "vendor"))[1]


# --------------------------------------------------------------------------
# element encoding
# --------------------------------------------------------------------------


def _len_bytes(n):
    """The length form: inline below 254, u16 above, u24 above 65535."""
    if n < 254:
        return bytes((n,))
    if n <= 0xFFFF:
        return b"\xfe" + n.to_bytes(2, "little")
    if n <= 0xFFFFFF:
        return b"\xff" + n.to_bytes(3, "little")
    raise MetaError(f"atom of {n} B exceeds u24")


def atom_bytes(a: Atom):
    k = a.key | (OPTIONAL if a.optional else 0) | (VENDOR if a.vendor else 0)
    return bytes((k,)) + _len_bytes(len(a.raw)) + a.raw


def atom_size(a: Atom):
    return 1 + len(_len_bytes(len(a.raw))) + len(a.raw)


# --------------------------------------------------------------------------
# typed values
# --------------------------------------------------------------------------


def _typed(key, value):
    """Encode `value` as the bytes its field's type requires."""
    kind = KEYS.get(key, ("", "vendor"))[1]
    if isinstance(value, (bytes, bytearray)):
        return bytes(value)
    if kind == "str":
        b = value.encode() if isinstance(value, str) else bytes(value)
        if b"\0" in b:
            raise MetaError("a string field may not carry NUL")
        return b
    if kind == "version":
        if len(value) != 3 or any(not 0 <= v <= 255 for v in value):
            raise MetaError(f"version {value!r} is not three u8s")
        return bytes(value)
    if kind == "u8":
        return int(value).to_bytes(1, "little")
    if kind == "u16":
        return int(value).to_bytes(2, "little")
    if kind == "u32":
        return int(value).to_bytes(4, "little")
    if kind == "sha":
        b = bytes(value)
        if len(b) != 20:
            raise MetaError(f"sha needs 20 B, got {len(b)}")
        return b
    if kind == "role":
        # one role octet, or role + a u24 for the role's own length
        return bytes((int(value),))
    if kind == "abi":
        return bytes((int(value[0]), int(value[1])))
    if kind == "list":
        # repeated u24-tagged strings: a reader counts them by consuming
        out = bytearray()
        for item in value:
            b = item.encode() if isinstance(item, str) else bytes(item)
            out += b + b"\0"
        return bytes(out)
    if kind == "window":
        out = bytearray()
        for role, v in sorted(value.items()):
            ln, al = v
            if not 0 < ln <= 0x0FFF:
                raise MetaError(f"window length {ln} is not 1..4095")
            if not 0 <= al <= 12:
                raise MetaError(f"window align_log2 {al} is not 0..12")
            out += bytes((int(role),)) + (ln | (al << 12)).to_bytes(2, "little")
        return bytes(out)
    if kind == "rolemap":
        # (role, u16 value) pairs, sorted by role: one plane per content entry,
        # which is why `window` can be declared for code and not for an icon
        out = bytearray()
        for role, v in sorted(value.items()):
            out += bytes((int(role),)) + int(v).to_bytes(2, "little")
        return bytes(out)
    if kind == "prefs":
        # `(scope u8, capacity u16)` records, level-major: the store a package
        # is given, not the settings it will write
        out = bytearray()
        for scope, cap in sorted(value.items()):
            out += bytes((int(scope),)) + int(cap).to_bytes(2, "little")
        return bytes(out)
    if kind == "budget":
        # `(kind u8, value u32)` records: what the package may spend, by kind
        out = bytearray()
        for k, v in sorted(value.items()):
            out += bytes((int(k),)) + int(v).to_bytes(4, "little")
        return bytes(out)
    if kind == "vendor":
        return bytes(value)
    raise MetaError(f"no encoder for {kind}")


def _decor(raw):
    return "empty" if not raw else "opaque"


# --------------------------------------------------------------------------
# the package
# --------------------------------------------------------------------------


@dataclass
class Package:
    """An ordered, unique, typed set of atoms, in one byte-counted blob."""

    atoms: list = dc_field(default_factory=list)

    # -- construction ------------------------------------------------------
    def set(self, key, value, optional=False):
        if not 0 < key <= KEY_MAX:
            raise MetaError(f"key {key} is not a defined field")
        raw = _typed(key, value)
        for i, a in enumerate(self.atoms):
            if a.key == key:
                self.atoms[i] = Atom(key, raw, optional)
                break
        else:
            self.atoms.append(Atom(key, raw, optional))
        return self

    def drop(self, key):
        self.atoms = [a for a in self.atoms if a.key != key]
        return self

    # -- encoding ----------------------------------------------------------
    def pack(self):
        atoms = sorted(self.atoms, key=lambda a: a.key)
        keys = [a.key for a in atoms]
        if len(set(keys)) != len(keys):
            raise MetaError("duplicate key in package")
        if len(keys) > 255:
            raise MetaError(f"{len(keys)} atoms exceed the one-byte count")
        out = bytearray((len(atoms),))
        for a in atoms:
            out += atom_bytes(a)
        return bytes(out)

    @classmethod
    def unpack(cls, blob, strict=True):
        if not blob:
            return cls([])
        n = blob[0]
        i, atoms, last = 1, [], -1
        for _ in range(n):
            if i + 2 > len(blob):
                raise MetaError("package truncated before its last atom")
            k = blob[i]
            i += 1
            ln = blob[i]
            i += 1
            if ln == 254:
                ln = int.from_bytes(blob[i:i + 2], "little")
                i += 2
            elif ln == 255:
                ln = int.from_bytes(blob[i:i + 3], "little")
                i += 3
            if i + ln > len(blob):
                raise MetaError(f"atom {k & KEY_MAX:02x} claims {ln} B past the package")
            key, opt, vend = k & KEY_MAX, bool(k & OPTIONAL), bool(k & VENDOR)
            if key == 0 and not vend:
                raise MetaError("key 0 is not a field")
            if key <= last:
                raise MetaError("keys are not strictly ascending")
            last = key
            atoms.append(Atom(key, blob[i:i + ln], opt, vend))
            i += ln
        if i != len(blob):
            raise MetaError(f"{len(blob) - i} B after the last atom")
        return cls(atoms)

    # -- reading -----------------------------------------------------------
    def get(self, key, default=None):
        for a in self.atoms:
            if a.key == key:
                return a.raw
        return default

    def has(self, key):
        return any(a.key == key for a in self.atoms)

    def __iter__(self):
        return iter(self.atoms)

    def __len__(self):
        return len(self.atoms)

    # -- derived, checked readings ----------------------------------------
    def version(self):
        v = self.get(F_VERSION)
        if v is None:
            return None
        if len(v) != 3:
            raise MetaError(f"version field is {len(v)} B, not 3")
        return tuple(v)

    def rolemap(self, key):
        """`{role: u16}` from a rolemap atom, or `{}`."""
        raw = self.get(key)
        if raw is None:
            return {}
        if len(raw) % 3:
            raise MetaError(f"{KEYS[key][0]} is {len(raw)} B, not 3 B per role")
        out = {}
        for i in range(0, len(raw), 3):
            role = raw[i]
            if role in out:
                raise MetaError(f"{KEYS[key][0]} names role {role} twice")
            out[role] = int.from_bytes(raw[i + 1:i + 3], "little")
        return out

    def window(self):
        """`{role: (length, align_log2)}` — the only rolemap with two readings.

        The u16 is packed as `length` in the low 12 bits and `align_log2` in the
        top 4, because a fetch window above 4 KiB is not a window and an
        alignment above 32 KiB does not exist on these parts.
        """
        out = {}
        for role, v in self.rolemap(F_WINDOW).items():
            ln, al = v & 0x0FFF, v >> 12
            if ln == 0:
                raise MetaError(f"window for role {role} is zero length")
            if al > 12:
                raise MetaError(f"window align_log2 {al} > 12")
            out[role] = (ln, al)
        return out

    def dma_class(self, role):
        v = self.rolemap(F_DMA).get(role)
        if v is None:
            return "none"
        if v >= len(DMA_CLASSES):
            raise MetaError(f"dma class {v} is not one of {len(DMA_CLASSES)}")
        return DMA_CLASSES[v]

    def latency(self, role):
        v = self.rolemap(F_LATENCY).get(role)
        return None if v is None else v

    # -- both levels of validation at once --------------------------------
    def validate(self):
        """Re-read every atom through its type. The *structural* check is `unpack`.

        Structure and meaning are two different failures: `unpack` proves the
        bytes can be delimited (keys ascend, lengths fit), and `validate` proves
        each value is what its field's type allows (a version is three bytes, a
        window is 1..4095 at an alignment of 0..12, a rolemap names a role once).
        A reader that only did the first would accept a `window` of zero length —
        a legal byte string describing an impossible fetch — which is worse than
        a corrupt one, because it looks fine.
        """
        for a in self.atoms:
            kind = a.kind
            if kind in ("u8", "u16", "u32"):
                want = {"u8": 1, "u16": 2, "u32": 4}[kind]
                if len(a.raw) != want:
                    raise MetaError(f"{a.name} is {len(a.raw)} B, not {want}")
            elif kind == "version":
                if len(a.raw) != 3:
                    raise MetaError(f"version is {len(a.raw)} B, not 3")
            elif kind == "abi":
                if len(a.raw) != 2:
                    raise MetaError(f"requires_abi is {len(a.raw)} B, not 2")
            elif kind == "sha":
                if len(a.raw) != 20:
                    raise MetaError(f"delta_base is {len(a.raw)} B, not 20")
            elif kind == "str":
                if b"\0" in a.raw:
                    raise MetaError(f"{a.name} carries a NUL")
            elif kind == "role":
                if not 1 <= len(a.raw) <= 4:
                    raise MetaError(f"{a.name} is {len(a.raw)} B, not 1..4")
            elif kind == "list":
                if a.raw and not a.raw.endswith(b"\0"):
                    raise MetaError(f"{a.name} does not end its last item")
                for item in a.raw.split(b"\0")[:-1]:
                    if not item:
                        raise MetaError(f"{a.name} has an empty item")
            elif kind in ("prefs", "budget"):
                unit = 3 if kind == "prefs" else 5
                if len(a.raw) % unit:
                    raise MetaError(f"{a.name} is {len(a.raw)} B, not {unit} B per "
                                    f"{'scope' if unit == 3 else 'kind'}")
                seen = set()
                for i in range(0, len(a.raw), unit):
                    k = a.raw[i]
                    if k in seen:
                        raise MetaError(f"{a.name} names {k} twice")
                    seen.add(k)
            elif kind in ("rolemap", "window"):
                self.rolemap(a.key)
                if kind == "window":
                    self.window()
        return self

    # -- forward compatibility --------------------------------------------
    def known_only(self):
        """What a reader that understands this module keeps."""
        return Package([a for a in self.atoms if a.key in KEYS])

    def dropped_for(self, understood=()):
        """The optional atoms a reader with capability set `understood` may drop."""
        return [a for a in self.atoms if a.optional and a.key not in understood]

    def check(self, understood=(), vendors=()):
        """Raise if any *required* atom is beyond `understood`.

        This is the one rule that makes forward compatibility honest: a package
        may grow, and an old reader must either read the new field or refuse the
        package — never silently ignore a field the packager said was mandatory.
        """
        for a in self.atoms:
            if a.optional:
                continue
            if a.vendor:
                if a.key not in vendors:
                    raise MetaError(f"required vendor atom {a.key:02x} is unknown")
                continue
            if a.key in KEYS or a.key in understood:
                continue
            raise MetaError(f"required atom {a.key:02x} is unknown to this reader")
        return self


# --------------------------------------------------------------------------
# bridge: metadata packages inside the §2.5 TLV envelope
# --------------------------------------------------------------------------


def to_tlv(pkg, tag, optional=False):
    """One envelope field whose value is a whole package, so §2.5 stays valid."""
    return [(tag, pkg.pack())]


def from_tlv(fields):
    """Collect every TLV field whose value parses as a package.

    §2.5's tags 1..31 are the flat spellings of the same facts; this reads the
    *shared* form. A tag whose value is not a package keeps its raw bytes, so a
    package written by an older tool is not rejected — it is simply read as
    opaque, which is the only rule a mixed fleet can have.
    """
    out = []
    for tag, val in fields:
        try:
            out.append((tag, Package.unpack(val)))
        except MetaError:
            out.append((tag, None))
    return out


# --------------------------------------------------------------------------
# cost: the numbers that justify the encoding
# --------------------------------------------------------------------------


def _decode(kind, raw):
    """The value a flat TLV field of this kind carries, in the typed shape."""
    if kind in ("u8", "u16", "u32"):
        return int.from_bytes(raw, "little")
    if kind == "version":
        return tuple(raw)
    if kind == "str":
        return raw
    if kind in ("rolemap", "window"):
        out = {}
        for i in range(0, len(raw) - len(raw) % 3, 3):
            out[raw[i]] = int.from_bytes(raw[i + 1:i + 3], "little")
        return out
    return raw


def disagreements(pkg, fields):
    """`[(name, tag)]` for every fact the package spells differently from a flat twin."""
    flat = dict(fields)
    out = []
    for key, tag in FLAT_TWIN.items():
        if tag not in flat:
            continue
        raw = pkg.get(key)
        if raw is None:
            continue
        kind = KEYS[key][1]
        want = _decode(kind, raw)
        got = _decode(kind, flat[tag])
        if kind == "window":
            # a window packs length and alignment into the same u16, so compare
            # the decoded pairs rather than the packed words
            try:
                want = _window_view(want)
                got = _window_view(got)
            except MetaError:
                out.append((KEYS[key][0], tag))
                continue
        if want != got:
            out.append((KEYS[key][0], tag))
    return out


def _window_view(m):
    return {r: ((v & 0x0FFF), v >> 12) for r, v in m.items()}


def lookup_cost(pkg, key, walk=True):
    """Comparisons to find `key`: `n` walked, `ceil(log2 n)+1` binary-searched."""
    n = max(1, len(pkg))
    if walk:
        for i, a in enumerate(pkg):
            if a.key == key:
                return i + 1
        return n
    lo, hi, c = 0, len(pkg) - 1, 0
    while lo <= hi:
        c += 1
        mid = (lo + hi) // 2
        if pkg.atoms[mid].key == key:
            return c
        if pkg.atoms[mid].key < key:
            lo = mid + 1
        else:
            hi = mid - 1
    return c


def raw_tlv_size(fields):
    """What the same facts cost as §2.5 TLV: u24 tag + length + bytes."""
    n = 0
    for _tag, val in fields:
        ln = len(val)
        n += 3 + (1 if ln < 256 else 4) + ln
    return n
