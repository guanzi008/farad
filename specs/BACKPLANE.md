# BACKPLANE — the firmware release container

**Status:** current. Replaces `16-XFW-CONTAINER.md` and every "XFW-2" reference.
Format id `XFW2` in the header (the id is versioned internally, so no `-v2` in any name).
Extension `.xfw`. Implementation in [`impl/backplane/`](impl/backplane/).

**One sentence:** a BACKPLANE file describes a *release* — which firmwares, for which boards,
from which commit, installable over which protocol, signed by whom, and replaceable only by
something newer.

**The version rule applies here too**, and it is the same paragraph as [CAIRN.md](CAIRN.md) §2.4: a
release whose format version is above the installer's is **read as empty and never written**. That is
separate from the anti-rollback decision several sections below, which is about the *firmware's*
version and deliberately refuses a downgrade; this is about the *container's* version, and refusing it
protects the file, not the radio.

---

## 1. kern's container, measured

`kern` ships KFW v1.1 (`sdk/open/kfw.h`). Read in full:

```c
typedef struct {
    uint32_t fourcc;        /* "KFW1" */
    uint16_t header_ver;    /* 0x0101 */
    uint16_t board_id;      /* <-- the problem */
    uint32_t image_size;
    uint32_t load_addr;
    uint32_t reset_vector;
    uint32_t image_crc32;
    uint32_t flags;
    uint16_t security_epoch;
    uint8_t  mcu_id;
    uint8_t  slice_count;
    uint8_t  name[16];
    uint8_t  version[12];
    uint32_t header_crc32;
} KfwHeader;
```

plus optional 32-byte `KfwTargetSlice` entries and an LMS-Ascon signature footer.

It is a **firmware image header**, not a container: one image, one load address, one reset
vector, one CRC. Its stated goal — "preventing cross-model bricks" — is the right goal and it is
the reason the format exists.

Seven defects, in order of how expensive they are in the field:

1. **`board_id: u16` with no vendor namespace.** Two manufacturers will choose the same number
   and the collision is undetectable. Unlike a hash collision, this one flashes firmware onto
   the wrong radio.
2. **`version[12]` is ASCII.** Version strings lie, compare inconsistently, and a `strcmp`
   ordering puts `0.9.4` after `0.10.0`. There is no monotonic counter anywhere, so a
   correctly signed **downgrade** to a version with a known bug is accepted.
3. **No payload kinds.** Firmware, bootloader, calibration and recovery are indistinguishable;
   slicing is the only structure, and a slice is not a kind.
4. **No provenance.** No commit, no upstream URL, no licence, no changelog, no tool version.
   A file found on a forum in three years is unattributable.
5. **`header_crc32` over an image-sized structure** while the payload has no independent
   digest beyond `image_crc32`; there is no separation between *authenticated* and
   *unauthenticated* metadata.
6. **`security_epoch` is a single `u16`** with no defined comparison rule, so two
   implementations will disagree about whether an update is allowed.
7. **No install procedure.** Nothing says which transport, which entry sequence, whether a
   backup is required or whether calibration must be preserved. That knowledge lives in prose
   documentation, which is exactly where a third-party flasher will not read it.

BACKPLANE keeps the goal and none of the structure.

## 2. What the best existing work does

Adopted deliberately, with attribution:

**SUIT** (RFC 9019, `draft-ietf-suit-manifest`). A manifest is a small *command program*, not a
bag of metadata: the recipient is told how to install, not merely what is inside. Envelope with
an authentication block, a manifest, severable elements and integrated payloads. We take the
command-list idea and the severable-payload idea; we do not take COSE, because a 24 KB
bootloader cannot carry it.

**MCUboot.** Protected and unprotected TLVs: the hash covers the protected set only, so a
signature can be added without invalidating the image. We take the split.

**TUF.** A monotonic anti-rollback counter, separate from the version string, because version
strings lie. We take it and make it mandatory to compare.

**Reproducible builds.** Deterministic CBOR: shortest-form integers, sorted keys, no indefinite
lengths, no timestamps inside the authenticated region. Two builds of one release are
byte-identical, which is what lets a maintainer publish a hash and a user check it.

**Rejected outright:** XML and JSON on the wire (a bootloader cannot carry a parser);
absolute file offsets inside signed metadata; "first match wins" target selection.

## 3. Layout

```
  0   128  header
128     M  manifest, deterministic CBOR, SHA-256 pinned by the header
128+M   N  payload blob, 4-byte aligned, payloads byte-exact
128+M+N S  signature block, over manifest + blob, severable
```

The header stays fixed so a bootloader can read it with a single 128-byte read and decide
whether to continue.

## 4. Header — 128 bytes, no reserved bytes

BACKPLANE carries the shared 24-byte envelope ([CAIRN.md](CAIRN.md) §2.2) as its first 24
bytes, which is why a tool can tell a firmware release from a codeplug before parsing anything
else, and why the extension area is the same mechanism in both.

```
 0   4  magic              "XFW2"
 4   1  kind               16
 5   1  major              2
 6   1  min_reader         a bootloader older than this MUST refuse the file
 7   1  flags_lo           flags 0..7, §4.1
 8   4  header_len         always 128
12   4  total_len          whole file, so a truncated download is caught at byte 12
16   4  ext_off            TLV area, 0 if absent
20   2  ext_count
22   2  header_crc16       CRC-16/CCITT-FALSE over bytes 0..21
 -- envelope ends; BACKPLANE continues --
24   2  minor
26   2  flags_hi           flags 8..15, §4.1
28   4  manifest_off       always 128 — a constant, kept as a field so it is checkable
32   4  manifest_len
36   4  blob_off
40   4  blob_len
44   4  format_rev         1
45   3  target_flags       per-release hints, not per-target
48   8  rollback_counter   §7
56   4  min_bootloader
60   4  min_baseband
64   2  target_count
66   2  payload_count
68  32  manifest_sha256     over the manifest bytes only
100 20  release_uuid_prefix first 20 bytes of the release uuid
120  4  build_id           low 32 bits of the reproducible build id
124  2  install_hint       §6: which transport this release was built for, 0 = any
126  2  header_crc16_dup   MUST equal header_crc16; a header that disagrees with itself
                           has been partially written and is refused
```

128 bytes, and **no reserved area**. Reserving bytes so that "the header can gain fields without
a format break" is a field nobody has thought of, in space already spent: nine bytes of the
header doing nothing until somebody needs them, and a reader that cannot tell a zero from a
promise. The extension area does that job instead, and it costs nothing here because the
envelope was already carrying one.

**Why 128 and not 64**, which is still a real question: a 32-byte manifest digest so a
bootloader can check what follows without hashing it, and a 64-bit rollback counter so it never
wraps in practice. The rest is now all assigned.

`header_crc16_dup` is the cheapest field in the file. A 128-byte header can be torn by a power
failure during a download; a CRC over bytes 0..21 **cannot** detect a tear after byte 21. Duplicating the value at the other end means
a reader that fails to match knows the header was written in pieces, which is a different and
much more actionable diagnosis than "bad file". Two bytes to distinguish corruption from
truncation.

`install_hint` exists because the same release is genuinely different depending on how it
arrives: a file copied to an SD card can be 128 KB with a full manifest, while a release
streamed over a 9600-baud serial link at 37.5 minutes per 2 MiB cannot afford anything that is
not load-bearing. A release built for the serial path can say so, and an installer that cannot
honour it refuses early instead of discovering the problem at minute thirty.

### 4.1 Flags

| bit | flag | meaning |
|---|---|---|
| 0 | `SIGNED` | a signature block is present and covers manifest+blob |
| 1 | `MULTI_TARGET` | more than one target (a "fat" release) |
| 2 | `CONTAINS_NONFREE` | at least one payload is not OSI-approved |
| 3 | `REQUIRES_BACKUP` | installer MUST take and store a full radio backup first |
| 4 | `REQUIRES_CALIB_KEEP` | installer MUST NOT erase the calibration region |
| 5 | `EXPERIMENTAL` | incomplete; tools SHOULD warn loudly |
| 6 | `ANTI_ROLLBACK` | the counter MUST be compared and enforced |
| 7 | `RECOVERY_INCLUDED` | a recovery payload is present |
| 8 | `DELTA` | payloads are binary deltas against a named base |
| 9 | `DRYRUN_ONLY` | simulate; never write flash |
| 10 | `CONTAINS_CODEC` | a proprietary vocoder is inside; see the licence map |
| 11 | `REQUIRES_ANTENNA` | installer MUST confirm an antenna/dummy load is attached |

Flags 3, 4, 6, 9 and 11 exist because they are the things that actually destroy radios. Making
them *container* flags means a third-party flasher that never read the manual still cannot skip
them. A `REQUIRES_BACKUP` flag with no install step honouring it **fails verification** — flags
and install steps are cross-checked rather than trusted.

## 5. Manifest

Deterministic CBOR, so byte-identical for identical input.

```toml
[identity]
name        = "Farad"                 # the product this payload is
slug        = "farad"
version     = "0.5.0"
commit      = "9f2c1ab"
channel     = "stable"                # stable | beta | nightly | custom
release_uuid= "..."                   # matches the header
license     = "GPL-3.0-or-later"
upstream    = "https://..."
docs        = "https://..."
changelog   = "https://..."
authors     = ["..."]
comment     = "free text, NOT authenticated - may be stripped"

[[targets]]
name        = "UV-K5 V3 / UV-K5(8)"
hwid        = 0x574C0003             # vendor_id << 16 | board_id, from BOARD.md
rev_min     = 2
rev_max     = 3
boards      = ["quansheng.uv-k1"]    # board description slug, see BOARD.md
arch        = "armv6-m"
flash_min_kb= 60
sram_min_kb = 8
profile_need= ["vhf_wide"]           # RF profiles the image requires
models      = ["UV-K5", "UV-K5(8)"]

[[payloads]]
kind        = "firmware"             # firmware | bootloader | recovery | patch |
                                     # calibration | codec | asset | codeplug_default |
                                     # board_profile | documentation | license_text
target      = 0
rel_offset  = 0                      # RELATIVE to the blob, never absolute
length      = 122880
sha256      = "..."
align       = 4
compression = "none"                 # none | lz4 | heatshrink
load_addr   = 0x08002800
native_format = "quansheng-encrypted-v2"
native_crc    = 0x1a2b
native_sig    = "minisign:5B2C47F45817851B"

[[install]]
target        = 0
transport     = "quansheng-packed"   # see §6
entry         = "0x0000"
erase         = "sector"
write_chunk   = 256
verify        = "sha256"
post_action   = "reboot"
backup_required = true
calib_keep    = true
est_seconds   = 240
vid_pid       = "1a86:7523"
baud          = 115200

[[dependencies]]
kind        = "bootloader"
min_version = 3
```

### 5.1 Why offsets are relative

Absolute payload offsets make signing harder rather than easier. If payload offsets are absolute
file positions and the manifest is signed, then **reordering payloads invalidates the
signature**. Every build step must therefore happen before signing, and any repack requires
re-signing with a key that may not be present.

With blob-relative offsets, reordering rewrites only `rel_offset` values and touches nothing a
signature covers except the manifest, which is re-encoded anyway. Signing is a final step, not
a constraint on the whole pipeline.

### 5.2 Severable and authenticated

Following MCUboot's protected/unprotected split and SUIT's severable elements:

**Authenticated** — inside the manifest, covered by the signature: identity, targets, payload
digests, install procedures, dependencies, licence map.

**Severable** — outside the manifest, digest-pinned from inside it: changelog text, screenshots,
long documentation, `comment`. A tool may strip these and the release remains valid.

**Never authenticated** — the `built` timestamp, the generator version, the comment the author
typed five minutes before release. Putting a timestamp inside a signed region makes every build
of identical source produce a different signature, which is how reproducible builds die.

## 6. Install transports

| id | transport | notes |
|---|---|---|
| 0x01 | `quansheng-packed` | UV-K5 family; packed 256-byte blocks |
| 0x02 | `quansheng-raw` | raw offsets |
| 0x03 | `stm32-dfu` | `0483:df11`, STM32F405 radios |
| 0x04 | `cps-native` | the vendor's own protocol |
| 0x05 | `uf2-msc` | drag-and-drop MSC |
| 0x06 | `swd-openocd` | bricked-radio recovery |
| 0x07 | `uart-xmodem` | generic serial |
| 0x08 | `raw-flash-offset` | last resort, explicit only |
| 0x09 | `vendor-cps` | the manufacturer's tool, scripted |
| 0x0A | `recovery-inband` | the image installs its own recoverer first |

**A tool that does not implement a transport MUST refuse.** It may never fall back to a raw
write. Silent fallback is how a radio with a different flash chip gets half an image.

## 7. Anti-rollback

`rollback_counter: u64`, compared as:

```
accept  iff  release.rollback_counter > max(device.counter, device.stored_min)
```

Refused regardless of what `version` says, because `0.10.0` and `0.9.4` do not order by
`strcmp` and because a correctly signed downgrade is exactly the attack a signature does not
prevent.

`security_epoch` in KFW has no defined comparison rule, so two implementations disagree about
whether an update is allowed. One rule, written down, compared as an integer.

## 8. Target matching

Match on **HWID first**, then narrow:

1. `hwid` must equal the device's, where the device reports one.
2. `rev_min ≤ device.rev ≤ rev_max`.
3. `arch` must match.
4. `flash_kb ≥ flash_min_kb`, `sram_kb ≥ sram_min_kb`.
5. Every name in `profile_need` must exist in the device's board description.
6. `models` narrows only the UI, never the safety decision.

**Rule 7: more than one surviving target is a refusal**, naming both. A wrong image bricks a
UV-K5 and "the first match looked right" is not a reason. This rule is enforced in code and a
test fails if anyone changes it.

If the device reports no HWID and every target requires one, the answer is **refuse**, with the
reason stated, not a guess.

## 9. Verification

A `verify()` pass checks, in order:

1. header CRC, then magic, then version
2. manifest SHA-256 against the header
3. every payload's SHA-256 against the manifest
4. every `native_crc` where present
5. target and payload counts agree between header and manifest
6. every payload's `target` index exists
7. at least one `firmware` payload — a firmware package **must** contain firmware
8. `REQUIRES_BACKUP` has a matching install step
9. `REQUIRES_CALIB_KEEP` has a matching install step
10. every `transport` in the install list is a known id

Payload bytes are **never rewritten**, on extract or on repack. Vendor encryption, Quansheng
packing, and a minisign signature over an inner blob must all arrive byte-identical or the
receiving bootloader rejects the update. Extraction verifies the SHA-256 and refuses to write
corrupt data.

## 10. Measured

| claim | measured |
|---|---|
| release with 2 targets, 2 payloads, 120 KiB firmware | 128,079 B |
| two independent builds of the same release | **byte-identical** |
| payload extracted | **byte-identical**, SHA-256 verified |
| flipped manifest byte | refused (SHA-256) |
| flipped header byte | refused (CRC-16) |
| flipped payload byte | refused (SHA-256 **and** native_crc) |
| ambiguous match | **refused**, both targets named |
| equal rollback counter | **refused** |

## 11. Not done

No signature *verification* — `native_sig` is recorded and the flag is set, but minisign,
Ed25519 and COSE are not implemented; hashes are checked, signatures are only preserved. No
install driver: eleven transports are described and none is implemented. No delta engine. No
severable-element stripper. Nothing tested on hardware.
