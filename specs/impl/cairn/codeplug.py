"""CODEPLUG -- the seven-noun directory model, as code you can run a codeplug through.

A codeplug is a graph, not a list. This module is the graph: channels, zones, scan lists,
contacts, RX group lists, aliases and styles, with the invariants of CODEPLUG.md §5 on the way in.

The point of implementing it here rather than only describing it is that every invariant in
that table is a *silent* failure in a real radio -- a channel in a zone that does not exist, a
scan list whose priority channel can never be heard, a talkgroup tree with a cycle -- and a
specification that says "must not" without a checker is a specification nobody has tested.

  * `Codeplug` holds the seven tables and the membership lists.
  * A channel carries `contact_slot` (what it transmits to) and `rx_group_ref` (the set of
    contacts it unmutes for). Those are different fields because they are different questions,
    and a codeplug where they collapse into one produces the "one channel per talkgroup" cross
    product that every factory DMR codeplug suffers from.
  * `validate()` returns a list of `Problem`s, never an exception: a codeplug with one bad
    entry is a codeplug a tool should be able to *report*, not refuse to open.
  * `filter(tags=..., style=...)` is the 64-bit tag query -- one `and` per record.
"""

from __future__ import annotations

import struct

# --- tag masks: 64 named tags, so a codeplug is searchable in one AND ---------------------
TAGS = [
    "airband", "fire", "ems", "marine", "dmr", "analog", "repeater", "simplex",
    "emergency", "work", "family", "amateur", "pmr", "business", "weather", "satellite",
    "hf", "vhf", "uhf", "shf", "digital", "packet", "aprs", "nxdn",
    "dstar", "fusion", "p25", "m17", "rssi", "ctcss", "dcs", "encrypted",
    "priority", "backup", "test", "beacon", "scan", "hidden", "locked", "favorite",
    "home", "travel", "sea", "air", "rail", "event", "temporary", "permanent",
    "high_power", "low_power", "wideband", "narrowband", "voice", "data", "text", "image",
    "urgent", "routine", "public", "private", "group", "individual", "relay", "direct",
]
TAG_BIT = {name: 1 << i for i, name in enumerate(TAGS)}
assert len(TAGS) == 64 and len(set(TAGS)) == 64


def tag_mask(*names) -> int:
    """`tag_mask("dmr", "repeater")` -> a u64. Unknown tag names are an error, not a zero."""
    m = 0
    for n in names:
        if n not in TAG_BIT:
            raise KeyError(f"{n!r} is not one of the 64 tags")
        m |= TAG_BIT[n]
    return m


# --- palette slots, as the codeplug stores them ------------------------------------------
SLOT_FG, SLOT_BG, SLOT_ACCENT, SLOT_ALERT = 0, 1, 2, 3
SLOT_NAMES = {0: "foreground", 1: "background", 2: "accent", 3: "alert"}
MAX_SLOT = 255
SLOT_NONE = 255                      # "no colour": transparent, or "unset, use the style"


CONTACT_GROUP = 0     # a talkgroup id
CONTACT_PRIVATE = 1   # a subscriber id
CONTACT_ALL = 2       # everyone in range

# Per-channel scan behaviour. Three states, not two: the priority channel is the
# one a two-priority radio samples every second, and a boolean skip cannot say it.
SCAN_OFF = 0        # scanned in both modes
SCAN_SKIP_ZONE = 1  # skipped when scanning the current zone
SCAN_SKIP_ALL = 2   # skipped when scanning everything
SCAN_PRIORITY = 3   # sampled first; never skipped


class Channel:
    __slots__ = ("slot", "rx_hz", "tx_hz", "tone_tx", "tone_rx", "preset", "power",
                 "profile", "bw", "zone_slot", "contact_slot", "scan_list", "alias",
                 "symbol", "style_ref", "color_fg", "color_accent", "color_bg", "badge",
                 "tags", "squelch", "priority", "flags", "label_ref",
                 "rx_group_ref", "lat", "lon", "scan_skip")

    def __init__(self, slot, rx_hz, tx_hz=None, preset=0, alias="", zone_slot=0xFFFF,
                 contact_slot=0xFFFF, scan_list=0xFFFF, symbol=0, style_ref=0,
                 color_fg=SLOT_FG, color_accent=SLOT_ACCENT, color_bg=SLOT_BG, badge=0,
                 tags=0, squelch=0, priority=0, tone_tx=0, tone_rx=0, power=0,
                 profile=0, bw=0, flags=0, label_ref=0, rx_group_ref=0xFFFF,
                 lat=None, lon=None, scan_skip=SCAN_OFF):
        self.slot = slot
        self.rx_hz, self.tx_hz = rx_hz, tx_hz if tx_hz is not None else rx_hz
        self.tone_tx, self.tone_rx = tone_tx, tone_rx
        self.preset, self.power, self.profile, self.bw = preset, power, profile, bw
        self.zone_slot, self.contact_slot, self.scan_list = zone_slot, contact_slot, scan_list
        self.alias, self.label_ref = alias, label_ref
        self.symbol, self.style_ref = symbol, style_ref
        self.color_fg, self.color_accent, self.color_bg = color_fg, color_accent, color_bg
        self.badge, self.tags = badge, tags
        self.squelch, self.priority, self.flags = squelch, priority, flags
        self.rx_group_ref = rx_group_ref
        self.lat, self.lon = lat, lon
        self.scan_skip = scan_skip

    @property
    def is_simplex(self):
        return self.rx_hz == self.tx_hz

    def __repr__(self):
        return f"<ch{self.slot} {self.alias or self.rx_hz}Hz>"


class Zone:
    __slots__ = ("slot", "alias", "members", "symbol", "style_ref", "color_primary",
                 "badge", "tags", "flags", "parent", "contact_ref", "scan_dwell", "squelch")

    def __init__(self, slot, alias, members=(), symbol=0, style_ref=0, color_primary=SLOT_ACCENT,
                 badge=0, tags=0, flags=0, parent=0xFFFF, contact_ref=0xFFFF,
                 scan_dwell=0, squelch=0):
        self.slot, self.alias = slot, alias
        self.members = list(members)
        self.symbol, self.style_ref = symbol, style_ref
        self.color_primary, self.badge, self.tags = color_primary, badge, tags
        self.flags, self.parent = flags, parent
        self.contact_ref, self.scan_dwell, self.squelch = contact_ref, scan_dwell, squelch

    def __repr__(self):
        return f"<zone{self.slot} {self.alias!r} {len(self.members)} members>"


class ScanList:
    """An ordered walk over channels. Optional: a radio that scans all-or-zone
    (CODEPLUG.md §3.2) uses Channel.scan_skip and ignores this table entirely.
    Neither model is wrong; a codeplug must not pretend they are the same."""
    __slots__ = ("slot", "alias", "members", "dwell_ms", "revert_ref", "priority_ref", "flags")

    def __init__(self, slot, alias, members=(), dwell_ms=0, revert_ref=0xFFFF,
                 priority_ref=0xFFFF, flags=0):
        self.slot, self.alias, self.members = slot, alias, list(members)
        self.dwell_ms, self.revert_ref = dwell_ms, revert_ref
        self.priority_ref, self.flags = priority_ref, flags

    def __repr__(self):
        return f"<scan{self.slot} {self.alias!r} {len(self.members)} members>"


class Contact:
    __slots__ = ("slot", "identity_type", "identity", "alias", "group_ref", "symbol",
                 "style_ref", "color_primary", "badge", "tags")

    def __init__(self, slot, identity_type, identity, alias="", group_ref=0xFFFF,
                 symbol=0, style_ref=0, color_primary=SLOT_FG, badge=0, tags=0):
        self.slot, self.identity_type, self.identity = slot, identity_type, bytes(identity)
        self.alias, self.group_ref = alias, group_ref
        self.symbol, self.style_ref = symbol, style_ref
        self.color_primary, self.badge, self.tags = color_primary, badge, tags

    @property
    def key(self):
        """Deduplication is by this and never by alias -- see IDENTITY.md."""
        return (self.identity_type, len(self.identity), self.identity)

    def __repr__(self):
        return f"<contact{self.slot} {self.alias or self.identity.hex()}>"


class RxGroup:
    """A set of contacts a channel unmutes for (CODEPLUG.md §2.5). Unordered by
    definition: the radio does not walk it, it tests membership. An empty list
    means the channel hears the carrier and plays nothing, which is the most
    common DMR misconfiguration there is, so validate() warns on it rather than
    staying silent."""
    __slots__ = ("slot", "alias", "members", "contact_type", "flags")

    def __init__(self, slot, alias, members=(), contact_type=CONTACT_GROUP, flags=0):
        self.slot, self.alias = slot, alias
        self.members = list(members)
        self.contact_type, self.flags = contact_type, flags

    @property
    def is_empty(self):
        return not self.members

    def __repr__(self):
        return f"<rxgroup{self.slot} {self.alias!r} {len(self.members)} members>"


class Style:
    """20 bytes: a reusable combination of slots and a symbol offset (CODEPLUG.md §3)."""
    __slots__ = ("slot", "symbol", "color_fg", "color_accent", "color_bg", "badge", "flags",
                 "priority", "blink_ms", "tags")

    def __init__(self, slot, symbol=0, color_fg=SLOT_FG, color_accent=SLOT_ACCENT,
                 color_bg=SLOT_BG, badge=0, flags=0, priority=0, blink_ms=0, tags=0):
        self.slot, self.symbol = slot, symbol
        self.color_fg, self.color_accent, self.color_bg = color_fg, color_accent, color_bg
        self.badge, self.flags, self.tags = badge, flags, tags
        self.priority, self.blink_ms = priority, blink_ms

    # 20 bytes, every one of them a field:
    #   2 slot | 2 symbol | 1 fg | 1 accent | 1 bg | 1 badge | 1 flags | 2 priority
    #   | 1 blink_ms | 8 tags = 20.
    # The tag mask is the same 64-bit word every record uses, so a STYLE answers the same query
    # a channel does. 20 is not a power of two and does not need to be: a style is reached by
    # index from a channel's 8-bit `style_ref` and a table holds tens of records.
    SIZE = 20

    def to_bytes(self):
        return struct.pack("<HHBBBBBHBQ", self.slot, self.symbol, self.color_fg,
                           self.color_accent, self.color_bg, self.badge, self.flags,
                           self.priority, self.blink_ms, self.tags & 0xFFFFFFFFFFFFFFFF)


class Problem:
    __slots__ = ("kind", "where", "detail")

    def __init__(self, kind, where, detail):
        self.kind, self.where, self.detail = kind, where, detail

    def __repr__(self):
        return f"{self.kind} at {self.where}: {self.detail}"


class Codeplug:
    """The seven tables. Anything absent is legal; nothing is implicit."""

    def __init__(self):
        self.rx_groups = []
        self.channels = []
        self.zones = []
        self.scan_lists = []
        self.contacts = []
        self.styles = []
        self.tag_names = {i: n for i, n in enumerate(TAGS)}

    # -- lookups are by slot, never by alias ------------------------------------
    def rx_group(self, slot):
        return self.rx_groups[slot] if 0 <= slot < len(self.rx_groups) else None

    def channel(self, slot):
        return self.channels[slot] if 0 <= slot < len(self.channels) else None

    def zone(self, slot):
        return self.zones[slot] if 0 <= slot < len(self.zones) else None

    def scan_list(self, slot):
        return self.scan_lists[slot] if 0 <= slot < len(self.scan_lists) else None

    def contact(self, slot):
        return self.contacts[slot] if 0 <= slot < len(self.contacts) else None

    # -- the invariants of CODEPLUG.md §5 ---------------------------------------
    def validate(self):
        out = []
        nch, nz = len(self.channels), len(self.zones)
        ns, nc = len(self.scan_lists), len(self.contacts)
        for ch in self.channels:
            if ch.zone_slot != 0xFFFF and ch.zone_slot >= nz:
                out.append(Problem("RANGE", f"channel {ch.slot}",
                                   f"zone_slot {ch.zone_slot} names no zone ({nz} exist)"))
            if ch.contact_slot != 0xFFFF and ch.contact_slot >= nc:
                out.append(Problem("RANGE", f"channel {ch.slot}",
                                   f"contact_slot {ch.contact_slot} names no contact"))
            if ch.scan_skip not in (SCAN_OFF, SCAN_SKIP_ZONE, SCAN_SKIP_ALL, SCAN_PRIORITY):
                out.append(Problem("RANGE", f"channel {ch.slot}",
                                   f"scan_skip {ch.scan_skip} is not one of four states"))
            if (ch.lat is None) != (ch.lon is None):
                out.append(Problem("INCONSISTENT", f"channel {ch.slot}",
                                   "latitude without longitude, or the reverse"))
            elif ch.lat is not None and not (-90.0 <= ch.lat <= 90.0 and -180.0 <= ch.lon <= 180.0):
                out.append(Problem("RANGE", f"channel {ch.slot}",
                                   f"({ch.lat}, {ch.lon}) is not a position"))
            if ch.scan_list != 0xFFFF and ch.scan_list >= ns:
                out.append(Problem("RANGE", f"channel {ch.slot}",
                                   f"scan_list {ch.scan_list} names no list"))
            if ch.rx_hz < 1_000_000 or ch.rx_hz > 1_300_000_000:
                out.append(Problem("FREQ", f"channel {ch.slot}", f"rx_hz {ch.rx_hz} is not a radio frequency"))
            if len(ch.alias.encode()) > 12:
                out.append(Problem("ALIAS", f"channel {ch.slot}",
                                   f"{len(ch.alias.encode())} B of alias, the field is 12"))
        for z in self.zones:
            for m in z.members:
                if m >= nch:
                    out.append(Problem("ABSENT", f"zone {z.slot}",
                                       f"member {m} is past the {nch} channels that exist"))
            if z.parent != 0xFFFF and z.parent >= nz:
                out.append(Problem("RANGE", f"zone {z.slot}", f"parent {z.parent} names no zone"))
        # A zone's members are CHANNEL slots and its parent is a ZONE slot, so the two id
        # spaces never meet: a zone cannot contain itself. What can cycle is the parent chain,
        # and a cycle there is an infinite descent in every listing that walks it.
        for z in self.zones:
            seen, cur = set(), z
            while cur.parent != 0xFFFF:
                if cur.slot in seen:
                    out.append(Problem("CYCLE", f"zone {z.slot}", "parent_zone loop"))
                    break
                seen.add(cur.slot)
                nxt = self.zone(cur.parent)
                if nxt is None:
                    break                       # already an RANGE problem
                cur = nxt
        # An RX group list is a set of CONTACTS, and a channel that names one it cannot
        # reach is silent -- the radio receives, filters, and plays nothing. That is the
        # single most common DMR codeplug mistake, so it is checked three ways.
        nrg = len(self.rx_groups)
        for rg in self.rx_groups:
            for m in rg.members:
                if m >= nc:
                    out.append(Problem("ABSENT", f"rxgroup {rg.slot}",
                                       f"member {m} names no contact ({nc} exist)"))
                else:
                    t = self.contacts[m].identity_type
                    if t != rg.contact_type:
                        out.append(Problem("MIXED_CALL_TYPE", f"rxgroup {rg.slot}",
                                           f"member {m} is type {t}, the list is type {rg.contact_type}"))
        for ch in self.channels:
            if ch.rx_group_ref != 0xFFFF:
                if ch.rx_group_ref >= nrg:
                    out.append(Problem("RANGE", f"channel {ch.slot}",
                                       f"rx_group_ref {ch.rx_group_ref} names no list"))
                elif self.rx_groups[ch.rx_group_ref].is_empty:
                    out.append(Problem("EMPTY_RX_GROUP", f"channel {ch.slot}",
                                       "names an RX group list with no members: the channel stays silent"))
            elif ch.contact_slot != 0xFFFF and self.contacts[ch.contact_slot].identity_type != CONTACT_PRIVATE:
                # a group-call destination and no group list is legal and almost never meant
                out.append(Problem("INCONSISTENT", f"channel {ch.slot}",
                                   "transmits to a group but has no RX group list"))

        for sl in self.scan_lists:
            for m in sl.members:
                if m >= nch:
                    out.append(Problem("ABSENT", f"scan {sl.slot}", f"member {m} names no channel"))
            if sl.priority_ref != 0xFFFF and sl.priority_ref not in sl.members:
                out.append(Problem("INCONSISTENT", f"scan {sl.slot}",
                                   f"priority {sl.priority_ref} is not a member, so it is never heard"))
            if sl.revert_ref != 0xFFFF and sl.revert_ref >= nch:
                out.append(Problem("RANGE", f"scan {sl.slot}", "revert names no channel"))
        # a talkgroup tree must be acyclic
        for c in self.contacts:
            seen, cur = set(), c
            while cur.group_ref != 0xFFFF:
                if cur.slot in seen:
                    out.append(Problem("CYCLE", f"contact {c.slot}", "group_ref loop"))
                    break
                seen.add(cur.slot)
                nxt = self.contact(cur.group_ref)
                if nxt is None:
                    out.append(Problem("RANGE", f"contact {c.slot}",
                                       f"group_ref {cur.group_ref} names no contact"))
                    break
                cur = nxt
        for r, what in ((self.channels, "channels"), (self.zones, "zones"),
                        (self.scan_lists, "scan lists"), (self.contacts, "contacts"),
                        (self.styles, "styles")):
            for i, rec in enumerate(r):
                if getattr(rec, "slot", i) != i:
                    out.append(Problem("SLOT", what, f"record {i} says its slot is {rec.slot}"))
        return out

    # -- the 64-bit query ------------------------------------------------------
    def filter(self, tags=0, match_all=True, style_ref=None, zone=None):
        """Records carrying `tags`. One AND per record; this is what 60,000 channels need."""
        def ok(rec):
            t = getattr(rec, "tags", 0)
            if tags and not ((t & tags) == tags if match_all else (t & tags)):
                return False
            if style_ref is not None and getattr(rec, "style_ref", None) != style_ref:
                return False
            if zone is not None and getattr(rec, "zone_slot", None) != zone:
                return False
            return True
        return [c for c in self.channels if ok(c)]

    # -- colour resolution: slot -> palette -----------------------------------
    def resolve_color(self, slot, palette):
        """A slot and a `.pal` map to a colour. No colour is ever stored in a record."""
        if slot == SLOT_NONE or not palette:
            return None
        return palette[slot % len(palette)]

    def __repr__(self):
        return (f"<codeplug {len(self.channels)}ch {len(self.zones)}z "
                f"{len(self.scan_lists)}sc {len(self.contacts)}ct {len(self.styles)}st>")
