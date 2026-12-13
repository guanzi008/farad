# CODEPLUG — what a codeplug is: seven nouns, two of them destinations, and the metadata that makes them navigable

**Status:** current. Record layouts are in [`CAIRN.md`](CAIRN.md) §5 and
[`impl/cairn/tfld.py`](impl/cairn/tfld.py); the directory model below is what those records
mean. Checked by `./impl/run_tests.sh` groups 4, 9, 23 and 26.

**One sentence:** a codeplug is not a list of channels — it is a **graph of seven record types** whose
edges are the reason a radio is usable: a channel is a frequency and rules, a zone is a browsable
set, a scan list is an ordered walk with priority, a contact is a destination, an **RX group list** is
the set of destinations a channel will unmute for, an alias is what you read, and a **style** is what
it looks like.

---

## 1. The model, and why it has exactly seven nouns

Every radio codeplug in the world, from a Baofeng to a DMR repeater, is these seven things. The
names differ per vendor — one vendor calls a zone a "channel group", another calls a contact a
"TG" — and the model does not:

```
   alias ──────────┐
                   ├──> CONTACT ─────┐        (a destination: group, private, all, subscriber)
   talkgroup ──────┘        │        │
                            │        v
                   RX GROUP LIST ──> CHANNEL ──> ZONE ──> (browsable set, ordered)
                   (destinations the     │  │
                    channel hears)       │  └──> SCAN LIST ──> (ordered walk, priority, revert)
                                         │
   frequency ────────────────────────────┘
                                         └──> STYLE ──> (symbol, colour slots, tags)
```

| noun | what it is | what it is *not* |
|---|---|---|
| **channel** | a receive frequency, a transmit frequency, and the rules for using that pair | not a zone membership; not an alias |
| **zone** | an ordered set of channels the operator can select | not a scan list; membership implies nothing about scanning |
| **scan list** | an **ordered** walk over *channels*, with a priority and a revert channel | not a zone; a zone is browsed, a list is walked |
| **contact** | a destination: a group call, a private call, an all-call, a subscriber id | not a channel; a channel *names* one |
| **RX group list** | an unordered set of **contacts** the channel will unmute for | not a scan list (that is channels); not a zone |
| **alias** | the text a human reads for a channel, zone, contact or list | not an identity; two aliases may be equal |
| **style** | symbol, colour slots, tags, badge | not content; a style may be dropped with no loss |

**The RX group list is why a channel is not "one talkgroup".** Factory DMR codeplugs require **one
channel per talkgroup**: to use thirty talkgroups on one repeater you create thirty channels that
differ only in their contact field, and every OpenGD77 user guide tells you so. That is a format
defect with a decade of user pain behind it — the radio's channel list becomes a cross product of
(repeaters × talkgroups) — and the fix is two different fields on one channel:

- `contact_ref` — the destination **transmitted** to when PTT is pressed;
- `rx_group_ref` — the set of destinations the channel **receives**: the radio unmutes for any group
  call whose talkgroup is in this list, and stays silent for one that is not.

An empty or absent RX group list is the classic "I hear the repeater but nothing happens" bug: the
radio receives the carrier and then filters the audio away by design. So the field is not optional
in practice even though it is optional in the format, and a codeplug whose DMR channels have no RX
group list gets a **warning**, not an error — it is legal, and it is almost never what the author
meant.

**A conversation is a channel plus a talkgroup, and a talkgroup list is how you change the
talkgroup without changing channel.** That is the whole reason the noun exists, and it is the
reason a codeplug editor must show channels and talkgroup lists as separate tables.

**A scan list is not a zone, and this is the single most common codeplug bug.** Vendors conflate
them because both are "a set of channels", and then a user cannot scan three channels that live in
two zones without creating a fake zone. Here they are separate tables: a zone is ordered for
browsing (thumbwheel order), a scan list is ordered for scanning (dwell order), and both reference
channels by slot, so one channel can be in six zones and two scan lists and cost six plus two bytes.

**On a dual-VFO radio a zone is two lists, not one.** qDMR models a zone as a channel list for VFO A
and a channel list for VFO B, and splits a single list automatically when the target radio has two
receivers. The reason is physical: two VFOs can sit on two channels at once, and "the channel I am
listening to on B" is not "the channel I am listening to on A". `Zone.members` is the A list, and a
zone whose radio reports two VFOs materialises its B list from the same membership unless the file
says otherwise. **A format with one list per zone cannot express what the operator is doing**, which
is why the dual-VFO split is a property of the zone record and not of a device profile.

## 2. The records, and the fields that make them work

### 2.1 Channel — 64 bytes, 25 fields

The full descriptor is in [CAIRN.md](CAIRN.md) §5.1. What matters at this level:

```
rx_hz, tx_hz          REQUIRED — a channel without a frequency is not a channel
tone_tx, tone_rx      the subaudible pair, `tone_tx` keying and `tone_rx` opening squelch
preset                REQUIRED — which MODULATION.md entry says what kind of signal this is
zone_slot             the zone this channel is browsed under (0xFFFF = unzoned)
contact_slot          the TX destination (0xFFFF = none)
rx_group_ref          the set of destinations this channel unmutes for (§1)
scan_list             the walk this channel launches when scanning
location              lat/lon, 1e-7 degrees, or 0x80000000 = none
symbol, style,        what it looks like; see §3
label_ref             a LANG.md string id, so a channel shows in the operator's language
```

`zone_slot` is the **primary** zone — the one a thumbwheel lands on. Secondary membership is the
`MEM1` membership table, two bytes per (zone, channel). That split is deliberate: the common read is
"what zone is this channel in" and it costs one load; the common *listing* read is "what channels
are in this zone" and it costs a sorted scan of two-byte entries.

### 2.2 Zone — 32 bytes, and its ordering is a field

```
name[16]  members_ref  member_count  flags  symbol  style_ref
priority  scan_dwell  squelch  parent_zone  contact_ref  crc16
```

**Zone membership is ordered**, and the order is the browsing order. A zone whose members are
stored sorted by channel slot cannot express "the four I use first, then the rest", which is the only
ordering an operator ever wants. So `MEM1` is stored **in zone order** and deduplicated, and the
sorted-by-slot view is derived at load, not stored twice.

`parent_zone` exists for the one case that is genuinely hierarchical — a "Liguria" zone holding
"Genova", "Savona" and "La Spezia" — and it is *not* the mechanism for expressing overlap. Overlap is
membership.

### 2.3 Scan list — 24 bytes and its own membership table

```
name[16]  members_ref  member_count  flags  dwell_ms  revert_ref  priority_ref
```

- `revert_ref` — the channel the radio returns to when the carrier drops. It is a `u16` channel slot
  and **not implied by list order**, because the correct answer is usually "the channel I was on",
  which is not in the list at all.
- `priority_ref` — the channel interrupted first. One is enough; two-priority scanning is an
  option, and it is a `flags` bit that promotes `members[0]`, so the format does not need a second
  field for a feature most radios do not have.
- `dwell_ms` — how long to sit on a busy channel before moving. It is **milliseconds, not levels**,
  because "medium" means different things on an Icom and a Motorola.

### 2.4 Contact / talkgroup — 32 bytes

```
identity_type  identity_len  id24  id_hi[20]  alias[12]  symbol  style_ref
group_ref  flags  crc16
```

The identity model is [IDENTITY.md](README.md): a type, a length, and bytes — never a fixed width.
`group_ref` is a talkgroup's parent, so a "Worldwide / Europe / Italy" tree is expressible without
duplicating the leaf.

### 2.5 RX group list — 16 bytes, and the noun that replaces thirty channels

```
name[12]   members_ref   member_count   flags   contact_type
```

`contact_type` is the call type every member must share (`0` group, `1` private, `2` all). A list
that mixes them is a radio waiting for individual calls on a group-call channel, and the field makes
the mix impossible rather than discouraged.

### 2.6 Alias — and why it is not a `name` field

`alias` is the text a human reads. It appears in four records and it is **never the key**: channels
are keyed by slot, contacts by `(type, len, id)`, zones and lists by slot. That is deliberate,
because an alias is the thing users edit most and the thing an import gets wrong most, so nothing may
depend on it. Two contacts may both be `Mum`; two channels may both be `Calling`.

An alias is 12 bytes of UTF-8 with a separate `alias_len`, because a channel screen holds twelve
characters and a `name[16]` that pads with NULs cannot tell a 3-character callsign from a 3-character
one with thirteen invisible bytes. **The alias is also what a translation resolves**: the field
stores prose, and `label_ref` stores a `LANG.md` string id, so one codeplug renders in the
operator's language and exports as English text for a tool that has no language pack.

## 3. Style — symbol, colour, tags, badge

The thing a UI actually draws. **Sixteen bytes, and it lives once per record that has one:**

```
 0   2  symbol          u16  ICN1 pack id, or a unicode codepoint in the private range
 2   1  style_ref       u8   into the STYLE table, 0 = default for this record type
 3   1  badge           u8   0..6: none, unread, priority, emergency, muted, scanning, recording
 4   1  color_primary   u8   a PALETTE.md slot, not a colour
 5   1  color_accent    u8   a slot
 6   1  color_fg        u8   a slot
 7   1  flags           u8   bit0 invert, bit1 dim, bit2 blink, bit3 struck
 8   8  tags            u64  a bitmask: 64 named tags, defined in the codeplug's tag table
```

**A colour is a slot, not a number.** `color_primary = 3` means "whatever slot 3 is on this radio",
and slot 3 is `alert` by convention. That single indirection is what lets one codeplug file render on
a mono LCD (slot 3 = inverted), a 16-colour STN (slot 3 = red) and a 65 k TFT (slot 3 = `#FF3020`)
without a per-panel file, and it is what [COLOR.md](COLOR.md) specifies as the wire format.

**The tag mask is the field that makes a codeplug searchable.** 64 tags, `u64`, defined once in the
codeplug's tag table: `airband fire ems marine dmr analog repeater simplex emergency work family`.
A zone can filter on a tag, a scan list can select by a tag, and a menu can show "everything I marked
*dmr*" without a second table. Eight bytes buys query-by-attribute, which is the thing 60,000-channel
codeplugs actually need and never have.

**`style_ref` versus inline style fields:** the four colour slots and the symbol are inline because
they are what a *record* wears, and a `STYLE` table holds the combinations that are reused — so a
firmware writes the slots it cares about and the table once. A record with all-zero style fields
inherits its type's default and costs nothing.

### 3.1 Three more fields that four real projects proved necessary

Read off CHIRP, qdmr, dmrconfig and OpenGD77, each of which arrived at these independently:

**`lat`/`lon`, per channel.** OpenGD77's codeplugs geolocate every channel so the radio can show
the distance and bearing to the selected repeater, and CHIRP's channel editor carries the same
pair. Four bytes of latitude and four of longitude at 1e-7 degrees (≈1.1 cm resolution, enough for
a repeater site and no more) turn a channel list into navigation, and the field is absent-able
(`0x80000000` = unknown) so a codeplug without GPS data costs eight zero bytes per channel, not a
gap.

**`ts_override` is a property of a *contact*, not of a channel.** OpenGD77 lets a transmit contact
override the channel's time slot; qdmr models this as a device extension on the contact
(`timeSlotOverride`). The reason it belongs on the contact is that the same repeater carries
different talkgroups on different slots, so the slot follows the destination, not the frequency.
One bit and one value on the contact record, and thirty channels collapse back into one.

**`scan_skip` has three states, not two.** CHIRP's Skip column is `Off / S / P`, where `P` is the
**priority** channel — the radio leaves its scan on this one first. A boolean "skip" cannot express
priority, and priority is the only reason anybody programs a scan list. Two bits on the channel.

### 3.2 Scanning is not a list on this hardware, and the format has to admit it

Every codeplug editor models scanning as a **scan list**: a named, ordered set of channels. Almost no
DMR handheld actually implements one. The OpenGD77 firmware, which is the reference implementation
for these radios, has **no scan lists at all**: the operator scans *everything* or *the current zone*,
and each channel carries two skip bits — `scanZoneSkip` and `scanAllSkip` — one per mode. So the real
scanning model is:

```
scan mode = ALL      walks every channel, skipping those with scan_all_skip
scan mode = ZONE     walks the selected zone, skipping those with scan_zone_skip
revert               returns to the last-heard channel, or the selected channel
priority             the channel a two-priority radio samples every ~1 s
```

That is three fields, not a record type, and it explains why the scan list below is optional: **a
codeplug whose scan lists are present but whose skip bits are all zero scans differently from what
its author intended**, because the radio's own scan mode ignores the lists. The format therefore
carries both, and states that a radio implementing lists and a radio implementing skip bits will
differ — which is a documented divergence, not a bug to be papered over.

**Hang times and preamble are format fields, not settings buried in a menu.** A DMR channel keeps
receiving after a call ends, a private call and a group call for different periods, and the
transmitted preamble is what a repeater uses to lock on:

| field | where | typical | why it is in the codeplug |
|---|---|---|---|
| `private_call_hang_ms` | settings | 5,000 | a private call that cuts at 3 s drops the reply |
| `group_call_hang_ms` | settings | 3,000 | the same for a talkgroup, which is chattier |
| `preamble_ms` | settings | 100 | too short and the repeater misses the first syllable |
| `talker_alias_encoding` | settings | UTF-8 | `Iso7`/`Iso8` restricted a callsign to ASCII punctuation |

Every one of these is a number an operator has had to guess at because the firmware hardcoded it,
and every one of them is a `u16` here.

## 4. What a codeplug file is

A `.cpg` is a `.krx`-shaped container ([ABI.md](ABI.md)) holding one CAIRN table per noun, plus a
manifest:

| member | table | records | stride |
|---|---|---|---|
| `channels` | CAIRN | N | 64 |
| `zones` | CAIRN | N | 32 |
| `zone_members` | CAIRN | N | 2 (a sorted `u16`) |
| `scan_lists` | CAIRN | N | 24 |
| `scan_members` | CAIRN | N | 2 |
| `contacts` | CAIRN | N | 32 |
| `rx_groups` | CAIRN | N | 16 (a name, a member ref, a count) |
| `rx_group_members` | CAIRN | N | 2 (a sorted `u16` contact slot) |
| `styles` | CAIRN | N | 16 |
| `tag_names` | CAIRN | 64 | 16 |
| `labels` | CAIRN | N | 2 (a `label_ref` → LANG id) |
| `manifest` | TLV | — | — |

**No member is required.** A codeplug with only `channels` is legal and is what a radio with no zones
loads; a codeplug with only `labels` is a translation drop-in. A reader that finds no `zones` table
shows every channel in one implicit zone and says so, rather than refusing the file.

## 5. The invariants a codeplug must satisfy, and where each is checked

| invariant | why | enforced by |
|---|---|---|
| every `zone_slot` is either `0xFFFF` or a zone that exists | a dangling zone is a channel a user cannot find | load-time check, `RANGE` |
| no `MEM1` entry names a channel past `record_count` | the classic "channel in CPS but not on the radio" bug | `ABSENT`, never clamped |
| a scan list's `priority_ref` is a member **or** `0xFFFF` | a priority channel outside the list can never be heard | load-time, `INCONSISTENT` |
| a contact's `group_ref` is not itself | a one-node cycle is a hang in every listing that recurses | `CYCLE` at load |
| every `rx_group_member` names a contact | a member past the table is a talkgroup that can never be heard | `ABSENT` |
| no RX group list mixes private and group calls | a private-call id in a group list makes a radio wait for individual calls it will never get | `MIXED_CALL_TYPE` warning |
| `alias` is not used as a key anywhere | two `Mum`s are two contacts | never stored as a key |
| every `color_*` is a valid slot for the target panel, or `0` | a palette that cannot resolve hides a whole row | render-time fallback to slot 0 |
| a codeplug round-trips byte-exactly | a file that changes on save cannot be signed | whole-table CRC |

## 6. Measured

From `./impl/run_tests.sh`:

- a **64-byte channel**, a **32-byte contact**, a **32-byte zone**: powers of two, one shift to
  address, no reserved bytes, all three asserted against `tfld.py`'s descriptors;
- a 1,000-channel codeplug with 40 zones, 3 scan lists and 200 contacts is
  **64,000 + 1,280 + 4,000 + ... ≈ 71 kB**, which is the size of the flash budget that is not
  firmware — so the layout's density is not academic;
- **the tag mask makes a 60,000-channel codeplug searchable in one `and`**, and group 23 checks the
  filter against a brute-force scan.

## 7. Not done

- **`STYLE` table defaults are not chosen.** The format has the field; the sixteen default style
  rows a new codeplug starts with are a design decision (which channel types get which symbol and
  which slots) and nobody has made it.
- **The browse order within a zone is stored but not tested against a real thumbwheel dataset.** The
  claim that operators want "the four I use first" is from the DMR codeplug literature and matches
  practice; it is not measured.
- **No import from a vendor CPS.** That is a converter, and the vendor formats are not in this repo.
