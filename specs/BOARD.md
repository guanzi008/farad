# Backplane board description

**Status:** current. Format id `BRD1`. One document, one format, no superseding chain.
**Scope:** describes one physical radio well enough that a firmware core written for another
radio can decide, before writing a single register, whether it is safe to run on this one.

Format id `BRD1` in the header. Extension `.brd`. Binary for the radio, TOML for humans.

---

## 1. What already exists, and the holes in it

Both serious projects in this field independently converged on the same architecture:
**one core that never asks which radio it is on, plus a thin declarative per-radio layer.**
That convergence is worth trusting, so this specification is a superset of both rather than a
new idea.

### 1.1 kern

`src/board/uv-k1/board.toml` is genuinely good. It is source-grounded, it separates flash
geometry from SRAM from display from pins, and it has two fields I had not thought of:

```toml
[tx_safety]
pa_kill_mechanism = "bk4829-bus-quench-and-audio-pa-low"
ptt_active = "low"
boot_release_required = true
pvd_quench = true

[evidence]
build = "verified"
hil_rx = "community-tested"
hil_tx_dummy_load = "pending-scope-capture"
```

`[tx_safety]` exists because **a radio that transmits into its own front end destroys itself**.
That is not a hardware abstraction concern in the usual sense; it is the single most dangerous
thing this software does, and kern makes it declarative. `[evidence]` distinguishes *verified
on hardware* from *someone wrote it down*, which is the most honest field in either project.

RF is a list of chains, each with its own chip and bands:

```toml
[[rf.chain]]
id = 0
chip = "beken.bk4829"
roles = ["rx", "tx"]
bands_hz = [[18_000_000, 1_300_000_000]]
features = ["fm", "nfm", "am-rx", "ssb-rx", "fsk", "ctcss", "dcs"]

[[rf.chain]]
id = 1
chip = "beken.bk1080"        # broadcast FM, receive only
roles = ["rx"]
bands_hz = [[64_000_000, 108_000_000]]
features = ["wfm"]
```

So far, so correct.

### 1.2 The hole: what happens at runtime

That rich TOML is compiled into `abi/src/platform.rs` `BoardCapabilities`, 32 bytes:

```rust
pub struct BoardCapabilities {
    pub schema_ver: u8,  pub isa_id: u8,  pub rf_chains: u8,  pub display_format: u8,
    pub board_id: u16,
    pub display_width: u16, pub display_height: u16,
    pub input_flags: u16, pub rf_mode_mask: u16, pub tx_safety_flags: u16,
    pub declared_features: u32,
    pub internal_flash_kb: u16, pub sram_kb: u16, pub ext_flash_kb: u32,
    pub _reserved: u32,
}
```

Everything from the `[[rf.chain]]` list collapses into **one bit per chip kind** in
`declared_features`:

```rust
pub const FEAT_RADIO_BK4829: u32 = 1 << 0;
pub const FEAT_FM_BK1080:    u32 = 1 << 1;
pub const FEAT_HF_SI4732:    u32 = 1 << 2;
```

Three consequences, all of which matter when the goal is *every ham radio, eventually*:

1. **Chip identity becomes a bitmap.** At runtime you can learn "a BK4829 is present". You
   cannot learn which chain it is, what frequency range *that chain* covers, or which of its
   features are enabled. `rf_chains: u8` tells you how many, never which.
2. **Two of the same chip are unrepresentable.** A radio with two BK4829s (dual watch, or
   the MD-9600's two bands) produces `rf_chains: 2` and one bit. That is the single most
   common modern hardware topology and the bitmask cannot express it.
3. **`declared_features: u32` is a hard ceiling of 32 chip kinds.** RadioFoundry already
   supports three DMR modems and four RF chips, OpenRTX supports four more, and UV-K5 forks
   add at least three. 32 is not a theoretical limit; it is a decade.

Add a third hole: **`board_id: u16`, with no vendor namespace.** Two manufacturers can pick
`0x0001` and the collision is undetectable — and unlike a hashing collision, this one flashes
firmware onto the wrong radio.

### 1.3 OpenRTX

The most widely ported open-source radio firmware, so it is the most useful prior art for a
board description: sixteen targets from the MD-3x0 to the Module17, an SDL emulator and a WASM
build. Its hardware interface is one struct, `hwInfo_t` in `openrtx/include/interfaces/platform.h`:

```c
typedef struct {
    char     name[10];
    uint16_t hw_version;
    uint16_t flags;
    uint8_t  _unused:6, uhf_band:1, vhf_band:1;
    uint16_t uhf_maxFreq, uhf_minFreq, vhf_maxFreq, vhf_minFreq;   /* in MHz */
} hwInfo_t;
```

Everything the rest of the firmware knows about a board's RF capability is that struct. It is
minimal, it ships, and it is worth taking seriously precisely because it is minimal — the
constraints it imposes are the constraints any real firmware will hit.

**Six flaws, each measured against this specification:**

1. **Exactly two band slots.** `vhf_band` and `uhf_band` are bitfields. A radio with 6 m, 10 m,
   23 cm or HF cannot describe itself, and a quad-band mobile cannot express its third band
   without a new field. Measured: **2 bands expressible**, against an `[[rfic.band]]` array that
   has no limit.
2. **Band edges in MHz.** `145.7625 MHz` round-trips to `145 MHz` — a **762.5 kHz error**, and
   the band edge is what the firmware checks a transmit frequency against. Resolution is not a
   cosmetic issue in a field that gates PTT. Here band edges are Hz in `u64`, and the suite
   checks that a 12.5 kHz channelisation survives.
3. **`0 MHz` is indistinguishable from "band absent".** The struct has no separate present/absent
   bit, so a board with a genuine 0–0 range and a board with no UHF look identical. A present
   flag per band removes the ambiguity.
4. **Four LED colours.** `led_t` is GREEN/RED/YELLOW/WHITE. No indicator count, no brightness, no
   pattern, no RGB. A board whose LEDs are on a shift register, or that has eight of them, has
   nowhere to say so.
5. **Optional hardware is compile-time only.** GPS, RTC and vibration are selected with
   `CONFIG_GPS`, `CONFIG_RTC`, `CONFIG_VIBRATION` — in the build, not in the board. Two radios
   built from one binary cannot differ in what they have, and a codeplug cannot ask "does this
   radio have an RTC" at runtime. Here every device is a record with a `present` state and an
   evidence level (§10), and a family can vary per unit (§8).
6. **Power is normalised 0..255 with no named operating point.** `platform_setTxPower` takes a
   raw level, so "high power" means whatever the driver says it means. That is the same hole as
   §1.4, and it is why a CHIRP CSV cannot carry power at all — CHIRP's own maintainers state
   that "high" on a mobile may be 25 W and 2 W on a handheld, so power is not a setting that
   transfers between radios. An RF profile (§6.1) is the field that makes it transferable.

Also worth copying: `platform_getHwInfo()` returns `const hwInfo_t *` owned by the platform with
an explicit "the caller must never free it" warning. Ownership of a board description is a real
question and OpenRTX answers it correctly.

### 1.4 RadioFoundry

Cleaner in one respect: boards are directories with `board.toml`, `pins.h`, `memory.ld`,
`board.c`, and **a shared family directory when several radios are one design with different
data**. On the MD-UV380 bring-up the DM-1701's board code moved to `boards/uv380_family`
(prefix `uvf_`), and each radio kept only its own `board.mk`, `pins.h`, `uvf_variant`, key
matrix, battery divider, volume curve, power fractions and calibration k-factors.

That family-plus-data pattern is the right answer to "a dozen near-identical radios", and
neither a register dump nor a pin list expresses it.

### 1.5 What all three leave out

None of the three has **RF profiles**. A channel in every real codeplug points at an operating
point — "wide FM on VHF, high power" — and all three projects leave the mapping from that to
concrete registers to imperative driver code. That is why a codeplug cannot be moved between a
BK4819 radio and an AT1846S radio and be *understood*: the meaning of a channel is a driver
detail. CHIRP proves the cost: its CSV export cannot carry power at all, because power has no
portable name.

One more shared omission, and it is the one that costs hardware time: **none of them can say how
sure it is.** kern has evidence levels in `[evidence]`, OpenRTX has none, RadioFoundry has none.
A board description that cannot distinguish "this pin is documented in the vendor SDK" from
"this pin was found by probing with a multimeter" invites a firmware to drive an undocumented pin
as if it were documented.

---

## 2. The model

```
Board
├── identity      vendor_id, board_id, revisions, HWID
├── compute       MCU, ISA, clock, flash, SRAM, MPU
├── storage       internal + external flash geometry
├── safety        TX interlocks — the fields that keep the PA alive
├── family        shared design + this board's variant data
├── rfic[]        one entry per physical RF chain, rich, indexed, addressable
│   ├── chip, roles, bands, features
│   ├── bus + address (how to reach it)
│   └── profile[]  named operating points this chain supports
├── ui            display[], input[], indicators
├── peripheral[]  codec, GPS, USB, audio, anything else on a bus
├── pin[]         named pads, per revision
└── evidence      what is verified, on what, by whom
```

Three rules that make it work across a decade of chips:

**R1 — arrays are indexed and nameable, never bitmasks.** `rfic[i].chip` is a *string id*
(`beken.bk4829`), not a bit. Two identical chips are two entries. A chip nobody anticipated
needs no registry entry and no format change.

**R2 — capability is a length, not a bitfield.** Where kern has `declared_features: u32`, this
has `peripheral[]` of variable length. The only fixed-width bitfields are reserved for things
that are genuinely a closed set (band roles, safety interlocks).

**R3 — every capability claim carries an evidence level.** `declared`, `build`, `emu`,
`hil_rx`, `hil_tx`. An unverified claim is not a claim.

---

## 3. Identity

```toml
[identity]
vendor   = "quansheng"          # lowercase ascii slug
board    = "uv-k1"              # lowercase ascii slug, unique within vendor
rev_min  = 0
rev_max  = 3
model    = ["UV-K1", "UV-K5 v3"]   # retail names, for humans and for the flasher
alias    = ["Retevis A58"]         # other badges on the same board
```

The 32-bit `HWID` is `vendor_id << 16 | board_id`, where both are assigned from a registry
file (`boards/vendors.toml`, one line per vendor). It is **denormalised into the binary** so a
bootloader never parses a string to make a safety decision. `model` and `alias` are for the
flasher's UI, never for matching.

Revision is a **range**, because one image usually covers several board revisions and the
differences are in the pin map (§8), not in the firmware.

---

## 4. Compute and storage

```toml
[compute]
mcu        = "puya.py32f071xB"
isa        = "armv6-m"
clock_hz   = 48_000_000
flash_kb   = 128
sram_kb    = 16
mpu        = false              # armour: makes a bad pointer a fault, not a hang
endianness = "little"

[storage.internal]
base           = 0x0800_0000
bytes          = 131_072
bootloader     = 10_240
app_origin     = 0x0800_2800
erase_bytes    = 4096
page_bytes     = 256

[storage.external]
bus            = "spi2"
chip           = "puya.py25q16"
bytes          = 2_097_152
erase_bytes    = 4096
page_bytes     = 256
```

`erase_bytes` and `page_bytes` are mandatory. They are what make a flash write driver correct
on the first try instead of after the first brick, and they differ between two chips in the
same socket.

---

## 5. Safety — the part that must never be optional

```toml
[safety.tx]
pa_kill           = "bk4829-bus-quench-and-audio-pa-low"
ptt_pin           = "PB10"
ptt_active        = "low"
boot_release      = true        # the PA must be released from kill at boot, not assumed
brownout_quench   = true        # PVD cuts the PA before the MCU browns out
max_duty_percent  = 50
tx_inhibit_pin    = null
over_temp_c       = 75          # if a sensor exists; null otherwise
notes             = "Killing the audio PA alone is not enough: the BK4829 bus must be quenched too."
```

A firmware that cannot satisfy `pa_kill` **must refuse to boot into a transmit-capable state**,
not boot anyway and warn. The mechanism is a string id so an unknown mechanism is a refusal
rather than a silent no-op — the failure mode of a bool.

This section exists because kern got it right and it is the reason a stranger's firmware can
be trusted on a stranger's radio.

---

## 6. RF chains — the core of the specification

```toml
[[rfic]]
id       = 0
chip     = "beken.bk4829"
roles    = ["rx", "tx"]
duplex   = "half"
bus      = "spi1"               # or "internal", "i2c1", "gpio"
addr     = 0x00                 # bus address; 0 for a chip-select device
cs_pin   = "PF9"
irq      = null

[[rfic.band]]
name      = "vhf"
lo_hz     = 136_000_000
hi_hz     = 174_000_000
step_hz   = 2_500
max_bw_hz = 16_000
roles     = ["rx", "tx"]

[[rfic.band]]
name      = "uhf"
lo_hz     = 400_000_000
hi_hz     = 480_000_000
step_hz   = 2_500
max_bw_hz = 25_000
roles     = ["rx", "tx"]

[rfic.features]
fm       = true      # narrow FM
wfm      = false
am       = "rx"      # "rx" | "tx" | true | false
ssb      = "rx"
cw       = false
ctcss    = "tx+rx"
dcs      = "tx+rx"
dtmf     = true
raw_iq   = false
hw_scan  = true
rssi     = true
snr      = false
```

```toml
[[rfic]]
id       = 1
chip     = "beken.bk1080"
roles    = ["rx"]
duplex   = "half"
bus      = "i2c1"
addr     = 0x11

[[rfic.band]]
name      = "bcast"
lo_hz     = 64_000_000
hi_hz     = 108_000_000
step_hz   = 50_000
max_bw_hz = 200_000
roles     = ["rx"]

[rfic.features]
wfm = true
```

Points that are deliberate:

- **`chip` is a string id, `namespace.name`.** No registry needed to add a chip, no bit
  budget, no collisions. It matches kern's `beken.bk4829` convention exactly, and
  RadioFoundry's driver names (`at1846s`, `bk4819`, `fd6818`, `sky72310`) map onto it.
- **`band` is per chain.** The BK1080 cannot receive 2 m and the BK4829 cannot receive
  64 MHz. A single global band list — which both projects effectively have — cannot say that.
- **`max_bw_hz` per band** is what lets a firmware reject "channel 4 needs 25 kHz but this
  chain's VHF path tops out at 16 kHz" before transmitting.
- **`duplex`** is `half`, `full` or `split` (`split` = two chains, one per direction). The
  MD-9600's two-band mobile and the split-duplex hotspot configurations both need this.
- **Two identical chains are two `[[rfic]]` entries** with different `id`. Nothing special.
- **`features` is an open map**, not a fixed bitfield. `ctcss = "tx+rx"` because RX tone
  decode and TX tone encode are separately implemented and one is often missing (RadioFoundry
  lists "CTCSS both ways" as a per-radio check, which implies it is not always both).

### 6.0 What a chain record still cannot say, and the three fields that fix it

`[[rfic]]` names a chip, its bus, its bands and its features. That is enough to
describe a board somebody designed and is not enough to describe a radio somebody
**measured**, which is the case this set exists for. Three things are missing, and
each one was found on a real device rather than imagined:

| missing | the device that shows it | the field |
|---|---|---|
| **which chain a register write goes to** | two transceivers (a BK4819 and a BK4829) on one SPI bus, with separate chip selects | `chain` — an index, and the driver contract is `select(chain)` then `read`/`write` |
| **an intermediate frequency** | an HF path that is a VHF/UHF transceiver tuned out of spec behind a 21.4 MHz crystal filter | `if_hz` per band, `0` meaning "direct conversion, no IF" |
| **a receive path that is not a tuner** | "wideband HF" implemented as a BK4819 in a non-standard LO configuration, not a separate tuner IC | `backend` — one of `transceiver`, `broadcast_fm`, `wideband_hf`, `digital_baseband` |

The `if_hz` field is the interesting one, because it is where an out-of-spec trick
becomes data. `lo_for(rf_hz)`: does the chain reach `rf_hz` directly, or does it have
to be tuned to `rf_hz ± if_hz` and let the filter do the rest? That is one pure
function of a `u32`, so it is host-testable with no hardware, and it keeps the VFO and
the channel model from ever learning that a radio is being abused politely.

**What this specification refuses to do** is model the trick as a tuner. A separate
`si4732`-class HF chip and a BK4819 tuned to 21.4 MHz above the band are the same
thing to a channel record and different things to a driver, which is exactly what the
`backend` field is for: the codeplug says "HF, this frequency, this mode" and the
board decides which of its three answers that is.

### 6.1 RF profiles

A profile is a named operating point on a chain. This is what a codeplug channel's
`profile` byte resolves to.

```toml
[[rfic.profile]]
id          = 1
name        = "vhf_wide"
band        = "vhf"
power_mw    = 5000
deviation_hz= 5000
bw_hz       = 16000
bias_ma     = 120
```

The channel stores `rfic = 0, profile = 1`. On a board where profile 1 is unavailable the
radio reports *"profile 1 unavailable on this chain"*, with a list of what is available. It
never guesses and never programs a neighbouring value.

**Why this matters for portability.** The same codeplug, with the same channel records, can be
applied to a BK4819 radio and an AT1846S radio because the channel says *"vhf narrow, mid
power"* and each board decides what that means electrically. Without profiles, the meaning of
a channel lives in driver code and a codeplug cannot cross hardware. This is the single
largest structural change in this specification and it is what makes "every ham radio" an
achievable target rather than a slogan.

---

### 6.2 The flash a board must not lose

Every board in this set has a piece of flash that no operation may touch: a factory
calibration block, the bootloader, a monotonic counter. In one vendor's firmware that
protection is a hard-coded `if` in the storage path; here it is board data, because
the numbers belong to the board and not to the filesystem.

```
[[storage]]
medium      = "spi-nor"
size_kb     = 2048
sector_b    = 4096
page_b      = 256
card_base   = 0x010000     # where STOW may start; everything below is not ours

[[storage.protected]]
start  = 0x000000
end    = 0x010000
reason = "bootloader"

[[storage.protected]]
start  = 0x010000
end    = 0x021000
reason = "factory-calibration"
```

Three rules, and the third is the one that matters:

1. `card_base` is where the filesystem starts (`FILESYSTEM.md` §4.1). Everything
   before it is somebody else's.
2. `protected` regions are checked **before** any erase or program, and a write that
   would touch one is refused by name (`ProtectedRange`) rather than half-performed.
3. **A whole-chip erase is refused whenever a protected region exists**, because a
   chip erase cannot preserve a hole. This is not pedantry: the difference between
   "the format command refused" and "the format command wiped somebody's RF alignment
   and the radio now transmits out of band" is one file.

The reason strings are an enumeration, not free text — `bootloader`,
`factory-calibration`, `monotonic-vault`, `vendor-const` — because a tool has to be
able to say which one it would have destroyed. The enforcement is in the storage
layer and not in a policy layer above it (`FILESYSTEM.md` §4.2): `ProtectedRange` is
raised by the erase, the program and the superblock write, and a whole-card wipe is
refused whenever the list is non-empty.

## 7. Display, input, indicators

```toml
[[ui.display]]
bus        = "spi1"
chip       = "novatek.st7565"
width      = 128
height     = 64
format     = "mono1"           # mono1 | gray2 | gray4 | rgb444 | rgb565 | rgb888
tile_w     = 32
tile_h     = 8
a0_pin     = "PA6"
cs_pin     = "PB2"
rotation   = 0
backlight  = "direct"          # "direct" | "pwm" | "rgb"
```

```toml
[[ui.input]]
kind       = "keypad_matrix"
rows       = ["PB15", "PB14", "PB13", "PB12"]
cols       = ["PB6", "PB5", "PB4", "PB3"]
map        = [[0, 1, 2, 3], [4, 5, 6, 7], [8, 9, 10, 11], [12, 13, 14, 15]]
keynames   = ["1","2","3","Menu","4","5","6","Exit","7","8","9","Up","Star","0","Hash","Down"]

[[ui.input]]
kind       = "encoder"
a_pin      = "PA1"
b_pin      = "PA2"
button_pin = "PA3"
detents    = 4
```

The `keynames` list is the important field. kern's `KeyCode` enum is a fixed set of 21
Quansheng keys; a radio with a different key count and layout needs a name for each legend, and
the *core* binds behaviour to names, not to matrix positions. `"PTT"`, `"Side1"`, `"Side2"`
are reserved names with defined meaning; everything else is the board's business.

```toml
[[ui.onboard]]
kind  = "led"
pin   = "PF8"
color = "white"
```

```toml
[[ui.peripheral]]
kind   = "audio_codec"
bus    = "analog"
chip   = "internal.adc_dac"
```

---

## 8. Families and variants

The pattern RadioFoundry worked out, made explicit.

```toml
[family]
extends = "uv380_family"        # shared design; omit for a standalone board
variant = "md_uv380"

[family.data]
lcd_visible_rows = 8
panel_type       = 2
battery_divider  = 40.3
volume_pot_min   = 0x22
volume_pot_max   = 0xE5
power_fraction   = [0.20, 0.35, 0.50, 0.75, 1.00]
cal_k_factor     = [1.02, 0.99, 1.00, 1.01, 0.98]
```

The **family** holds the code; the **data** holds what differs between radios that share the
physical design. A family can declare required data keys, and a board that omits one is
rejected at build time — which is what stops a new radio silently inheriting a wrong
calibration factor.

This is also how the same board ships under several badges: `model`/`alias` in §3 differ, the
data does not.

---

## 9. Pins and revisions

```toml
[[pin]]
name = "ptt"
pad  = "PB10"

[[pin]]
name = "lcd_a0"
pad  = "PA6"

# a revision that moves a pad says so, and only that
[[pin]]
name     = "ptt"
pad      = "PC13"
rev_min  = 2
```

Revision overrides are per-pin and additive. A board that changed one pin does not restate the
other 30.

Pads are named by the MCU's own port naming (`PA6`, `PF9`) because that is what the schematic,
the datasheet and the probe all say, and translating it to `gpio.A.6` helps nobody.

---

## 10. Evidence

```toml
[evidence]
declared          = "2026-11-30"
build             = "verified"
emu               = "verified"
hil_rx            = "community-tested"
hil_tx_dummy_load = "pending"
hil_tx_antenna    = "unverified"
tester            = ["callsign1", "callsign2"]
notes             = "RX checked against a signal generator on both bands."
```

Levels: `unverified` < `declared` < `build` < `emu` < `hil_rx` < `hil_tx_dummy_load` <
`hil_tx_antenna`. A firmware SHOULD refuse `hil_tx_*` below `hil_tx_dummy_load` unless the user
explicitly opts in.

---

## 11. The binary form

Two artefacts from one source, both generated. This is not duplication; they answer different
questions.

| | TOML | binary `.brd` | C header `.h` |
|---|---|---|---|
| reader | humans, CI | the radio at runtime | the compiler |
| size | ~4 KB | ~700 B | ~2 KB of `#define`s |
| cost at runtime | — | 64 B header + indexed reads | **zero** |
| answers "am I the right board?" | build time | **runtime** | build time |

The binary exists for exactly one failure that the C header cannot express: **a radio reflashed
with an image built for a different board.** The compiler cannot help; the running code must
compare its own HWID against the image and refuse before touching a register.

### 11.1 Layout

70 bytes, carrying the shared 24-byte envelope ([CAIRN.md](CAIRN.md) §2.2):

```
 0   4  magic              "BRD1"
 4   1  kind               17
 5   1  version            1
 6   1  min_reader
 7   1  flags
 8   4  header_len         70
12   4  total_len
16   4  ext_off            TLV area, 0 if absent
20   2  ext_count
22   2  crc16              over bytes 0..21
 -- envelope ends --
24   1  minor
25   1  isa                ISA registry id (ABI.md §5.1), 0 = unknown
26   1  tier               T0..T3 capability tier
27   1  pins_rev           revision of the pin document this was generated from
28   2  vendor_id
30   2  board_id           hwid = vendor_id << 16 | board_id
32   2  rev_min            the lowest board revision these facts were verified on
34   2  flash_kb
36   2  sram_kb
38   4  off_rfic
42   2  n_rfic
44   4  off_band
48   2  n_band
50   4  off_profile
54   2  n_profile
56   4  off_strings
60   4  off_ui             UI and pin tables, 0 = absent
64   4  off_pin
68   2  header_crc16       CRC-16 over bytes 0..67
```

Note `rev_min` and no `rev_max`. A board description states the revision its facts were
**verified on**; claiming a range asserts facts about hardware nobody measured. A radio whose
revision is not covered uses the mount-time derivation in §9 and its `[evidence]` level says so.

Variable-length tables, fixed-size entries, a shared string pool. **String ids replace
bitfields**: `chip` is a `u16` index into the pool, so the format does not need a chip registry
and cannot run out of chips. `pins_rev` exists because the pin document and the binary can drift,
and a firmware that knows which one it is holding can say "these pins are for revision 3" instead
of driving whatever it finds.

All 68 bytes of the protected span are covered by a single CRC, and the suite flips each of them
one at a time to prove it.

---

## 12. What this buys, stated as a comparison

| | kern `BoardCapabilities` | RadioFoundry `board.toml` | **this** |
|---|---|---|---|
| board identity | `u16`, no vendor space | directory name | `vendor_id:u16 + board_id:u16` |
| RF chains | `rf_chains: u8` + one bit per chip kind | list, build time | **indexed list, runtime** |
| two identical chips | unrepresentable | expressible | expressible |
| chip count ceiling | 32 bits | none | none (string pool) |
| per-chain bands | global | per board | **per chain** |
| per-chain features | global bitmask | per board | **per chain, open map** |
| RF profiles | absent | absent | **first-class** |
| TX safety | **present, good** | present | present, mechanism as refused-if-unknown id |
| evidence levels | **present, good** | absent | present, 7 levels |
| family/variant | absent | **present, good** | present, with required-data validation |
| runtime form | 32 B, lossy | none | 700 B, complete |
| compile-time form | const per board | Rust/C | **generated C header** |

kern's `[safety]` and `[evidence]` are better than anything I had designed, and are adopted
with attribution. The runtime representation is where kern loses information, and this fixes
it.

---

## 13. Coverage: the target you actually stated

The test of this format is not whether it describes a UV-K5 well. It is whether it can
describe radios it was not designed around. Checked against the hardware landscape:

| radio | MCU / ISA | RF chains | display | notes on fit |
|---|---|---|---|---|
| UV-K5 / K6, many badges | PY32F071 / armv6-m | 1 BK4829, or BK4829+BK4819 | 128×64 mono | the reference case |
| UV-K10 Pro | PY32F071 | BK4829 + SI4732 | 128×64 mono | two different chips, two bands |
| TYT MD-380 / MD-390 | STM32F405 / armv7e-m | AT1846S + HR-C5000 modem | 160×128 colour | dual-chip TX and RX path |
| MD-9600 mobile | STM32F405 | **two** AT1846S + modem | mono | **two identical chips** — where the bitmask fails |
| DM-1701 / RT84 | C-SKY CK803S | AT1846S + HR-C6000 | 160×128 colour | non-ARM ISA |
| DM-32UV | ? | + FD6818 | 240×320 colour | wider display class |
| DB25-D PRO | — | FD6818 batches vary | colour | **same image, untested batches** → `evidence` |
| GD-77 / RD-5R | NXP | — | mono | third MCU family |
| UV-5R / UV-82 | EM78P568 OTP | BK4819 | 7-seg | **cannot run firmware**; codeplug only |
| M17 handhelds | STM32 / armv7e-m | — | varies | opaque mode slot in §… of CAIRN |

Every row is expressible: string chip ids cover chips that did not exist when this was written;
per-chain bands cover dual-band; two chains with the same chip cover the MD-9600; `evidence`
covers "works on FD6818 batches, untested on others"; `format = "rgb565"` covers the colour
panels. The UV-5R is expressible as a *board* too, which matters because CAIRN codeplugs still
have to be written for it even though it can never run the firmware.

---

## 14. Open questions

- **Antenna switching across chains.** The MD-9600 routes two chains to one connector with a
  relay; there is no field for that yet. Proposed: `[safety.antenna] switch = ...` with the
  same refuse-if-unknown rule.
- **Calibration data location.** Per-unit calibration lives in a flash region that must never
  be erased. The board says where it is (`[storage.calibration]`), but the interaction with
  BACKPLANE's `REQUIRES_CALIB_KEEP` is not yet specified in one place.
- **Interrupt priority map.** A dual-chain radio needs to say "the RFIC IRQ must preempt the
  display DMA". Currently implicit in the driver.
