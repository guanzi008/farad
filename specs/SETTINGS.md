# SETTINGS — `.cfg` files that never need a firmware rebuild to gain a field

**Status:** current. Implementation in [`impl/cairn/settings.py`](impl/cairn/settings.py);
every number below is checked by `./impl/run_tests.sh`.

**One sentence:** a setting is a 24-bit key, a typed value and an optional bounds overlay, stored
as a TLV field in one `.cfg` file per scope, so changing one setting writes one field and adding
a setting the firmware has never seen is a field every layer already preserves.

---

## 1. What kern does, measured

From `src/firmware/src/config/`:

- **49 durable properties** in a `u8` id space, `(domain << 5) | offset` — 32 addressable
  settings per domain, six domains.
- `min`/`max`/`step` for each in a `.rodata` table (`Prop`, 4 bytes each = 196 bytes).
- The values themselves live in **six fixed `#[repr(C)]` structs** — `SystemConfig`,
  `DisplayConfig`, `AudioConfig`, `BatteryConfig`, `KeyConfig`, `AppsConfig` — one file each
  under `/pref/*.cfg`, validated by **one CRC-32 over the whole struct** plus a `VERSION: u8`.
- `SystemConfig` is 80 bytes, of which 3 are an explicit padding array (`_lang_pad`) and 32 are
  `lang_path: [u8; 32]` — the filesystem path to a language pack, stored as text inside a struct
  that is compared with a checksum.

Four consequences, each a user-visible defect rather than a style complaint:

1. **One setting cannot be committed independently of another.** Writing a new backlight value
   rewrites and re-CRCs the whole `DisplayConfig` block. A power failure during that write loses
   *every* display setting, not the one being changed.
2. **Adding a field moves every field after it**, so `VERSION` must be bumped and every stored
   block is migrated or discarded. There is no way to add a setting the radio does not already
   know, which means an app cannot have settings, a fork cannot have settings, and a feature
   flag cannot be added without a firmware release.
3. **A value outside `min..=max` has nowhere to live.** The bounds are compiled in, so a
   regional build cannot widen a range and a diagnostic cannot record an out-of-range reading.
4. **Bounds cost 4 bytes per property in every build**, including the properties this radio does
   not expose.

## 2. The model

| | |
|---|---|
| **key** | 24 bits: `(domain << 16) \| offset`. 256 domains × 65,535 settings. Kern has 32 per domain, which a keypad menu exhausts. |
| **kind** | `int`, `bool`, `enum`, `str`, `quantity`, `blob` — and a `quantity` is a scaled integer plus a unit code, so `8` can never be mistaken for `8 %` |
| **file** | one per scope: `system.cfg display.cfg audio.cfg keys.cfg radio.cfg apps.cfg` |
| **value** | a TLV field (`sdr.py`), so a bool is one varint, an int is one to three, a quantity is five |
| **bounds** | an **optional overlay**. The firmware ships defaults; a file may override; `min > max` is refused; a value outside the range is refused unless the writer asked for clamping, and is never silently truncated |
| **presence** | absent = default (R3). An id the reader lacks is preserved and re-emitted (R2) |
| **commit** | the journal from [`journal.py`](impl/cairn/journal.py), one entry per scope — not one CRC over a fixed struct |

The wire format is not new. It is the TLV record layer that CAIRN already uses, wrapped in the
shared envelope, with the scope in TLV `0x0002`. There is no fourth parser to get wrong.

## 3. Measured

A table of **48 settings** across six scopes — more than kern's 49 properties, with room to
spare, and including quantities, enums, strings, a blob and two read-only status values:

| file | settings | bytes |
|---|---|---|
| `system.cfg` | 8 | 51 |
| `display.cfg` | 12 | 66 |
| `audio.cfg` | 12 | 79 |
| `keys.cfg` | 5 | 48 |
| `radio.cfg` | 10 | 98 |
| **total** | **48** | **342** |

Kern's six structs are roughly 360 bytes of struct plus a CRC32 each *before* any value is
stored, because a fixed struct stores defaults. These files store only what differs from the
default, so a radio at factory settings has empty files and a radio that has been configured for
ten years has 342 bytes.

Changing one setting rewrites **66 bytes of one file** and no other file, and the journal entry
that commits it is 16 bytes. Nothing else can be lost by a power failure during that write.

## 4. What makes it addable

Three rules, in code rather than in prose:

**A reader that meets an unknown key preserves it.** `decode_values` returns the unknown ids
alongside the values, and `encode_unknown` re-emits them byte-for-byte. An old firmware editing
`display.cfg` therefore cannot delete a setting a newer firmware added — which is the failure
that makes people afraid of config files in the first place.

**A value that does not fit is refused, not clamped.** `Setting.admits` checks the kind, the
enum table and the range, and `encode_values` raises with the setting's name in the message.
Clamping is available when a writer asks for it. A truncating writer is how `800` becomes `32`
in a byte.

**A read-only value at its default is not a write.** `SystemConfig.model` and a live uptime
counter cannot be set, but encoding a whole scope at defaults must not fail because they are
present. They are dropped if equal to their default and refused otherwise.

## 5. `.conf`, and why there is only one format

`.cfg` and `.conf` are kept as extensions because they are what people already type and what
editors and tools already recognise. Both name the same format; `.conf` is what a *package-wide*
file uses when several scopes are shipped together, and it is the same envelope with several
scope TLVs instead of one.

The format underneath is not an INI file and does not pretend to be. There is no text form and
no parser, because a text config format on a radio with 6 KB of RAM is a parser, a tokeniser and
an error-reporting UI that the radio cannot afford, and because a text config file cannot be
committed atomically.

### 5.1 The keyed area, and the four rules that make it adoptable

`SETTINGS.md`'s `.cfg` is a file of TLV fields. When those settings live *inside a radio's flash*
rather than in a file of their own, the same semantics have to survive a device that a stranger's
tool writes to, and five rules do it. They are the ones RadioFoundry states for its own keyed area,
and they are stated here because they are not derivable from "TLV" alone:

| rule | why the obvious alternative fails |
|---|---|
| **an unknown key is kept byte for byte** | dropping it makes a codeplug from a newer tool silently lossy: the radio boots, the setting is gone, nobody sees it |
| **absent is not zero** | a written `0` means "off"; absent means "the radio's own value". Conflating them makes an unset field override a correct value |
| **the first duplicate wins, and a writer drops later ones** | a duplicated key with two answers is an unreportable ambiguity; picking the last one makes the meaning depend on scan direction |
| **an area whose version is newer than the reader's is never written** | the alternative is a reader destroying every key it cannot parse (§2.4's fourth row) |
| **an area that fails its checksum reads as empty, and is written as new** | refusing to write a corrupt area strands the radio; treating it as valid turns corruption into settings |

The key space is the same split as `CAIRN.md`'s TLV vendor classes: `0x0001-0x7FFF` assigned,
`0x8000-0xFFFE` for development and vendors, `0x0000` and `0xFFFF` not keys.

**Why this belongs in `SETTINGS.md` and not in `FILESYSTEM.md`:** the keyed area is a *data
structure*, not storage policy. It says what a key is and what a reader must do with one it does not
know. Where the bytes live — a sector, a journal, a file, a spare region of another image — is the
filesystem's or the board's business, and this spec deliberately says nothing about it. A format that
specified its own allocation strategy would be a filesystem with a settings parser bolted on.
FILESYSTEM.md §10 states this boundary once for the whole set and tabulates what each artifact
leaves out.

## 6. Not done

No C implementation yet. No migration path from kern's existing structs — that is a one-time
converter reading the six known blocks and emitting six `.cfg` files, and it needs kern's
`VERSION` history to be trustworthy, which is not currently documented anywhere.
