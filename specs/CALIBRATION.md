# CALIBRATION — `TRIM`, a calibration format that describes a measurement, not a register

**Status:** current. Kern's own block is implemented in
[`impl/cairn/krncalib.py`](impl/cairn/krncalib.py) (group 21); the universal container, the
conversion from kern's block and the self-calibration procedures are in
[`impl/cairn/trimmer.py`](impl/cairn/trimmer.py) (group 27); and the format is checked against
**eight real 512-byte factory calibration sectors** from four boards, kept in
[`research/calibration-samples/`](impl/caldata/) with checksums (group 28).

**One sentence:** every firmware family in the world stores calibration as *raw values at addresses*,
and none of them records what a value is measured against, how it was measured, how long it stays
true, **or whether it belongs to the individual radio at all** — so this spec defines a container
where all five are fields.

**The finding that shaped the format is in §3:** of the twelve calibration regions in a real
Quansheng sector, **RSSI thresholds, VOX thresholds and microphone sensitivity are byte-identical in
all eight sectors from four different boards.** They are not measurements. They are design constants
carried in a structure called "calibration", and a format that cannot say so invites a tool to
overwrite one radio's constants with another's, and a maintainer to "recalibrate" numbers nobody ever
measured.

---

## 1. What the world actually stores, in one table

Read out of source, service manuals and datasheets, not summarised from memory:

| family | what is stored | how it is addressed | what is missing |
|---|---|---|---|
| **kern / Quansheng UV-K5 lineage** (PY32F071, BK4819) | 512 B `#[repr(C)]` block: squelch banks, RSSI thresholds, PA bias, battery curve, VOX, mic, crystal trim | byte offset, `const _` assertions, 13 of them | unit, meaning, provenance, integrity |
| **Quansheng stock, egzumer, NUNU, f4hwn** (BK4819) | the same fields at `0x1E00..0x2000` in an 8 KB EEPROM | byte offset | CHIRP's own driver states it: *"raw values read from the EEPROM, not recalculated to dBm, dB or any particular units"* |
| **Baofeng / TYT / GD-77** (AT1846S + HR_C6000) | two blocks, `0x7C00` UHF and `0x7C70` VHF, split across two chips: TX drive, HR_C6000 modulation and bias, AT1846S gains and deviation, squelch | byte offset, per chip | which chip a byte belongs to is in the driver, not the data |
| **Motorola** (CPS/Business Radio, HT1000, CP150, SLR8000) | "softpots": one *relative* number per alignment, per frequency point, plus PA coefficients that are **printed on a sticker** because some PAs have no EEPROM | named tuning partition inside the codeplug | a softpot has a min/max/step but no unit; the value is a DAC setting, and a service monitor is required to know what it means |
| **AD9361-class transceivers** | two *different kinds* of number: measured-once-per-board (NCO phase offset, VCO fastlock profile) and must-re-measure (RF DC offset, Rx/Tx quadrature) | SPI registers, from the driver's `AD9361_InitParam` | the datasheet is explicit that quadrature "cannot be stored"; a saved value silently goes stale |
| **OpenRTX** (MD-3x0, MD-UV3x0, DM-1701, GD-77, MD-9600, CS7000, RT-4D, C62) | a per-device NVM *partition* per radio family: a calibration blob read through `nvm_readCalibData()`, plus settings and VFO records in their own erase sectors | `nvm_getPart()` index and offset **inside** the partition; different conventions per family (the CS7000's EEEP index is zero-based while `nvm_read()`'s is one-based, documented because mixing them erases the calibration) | the partition is the unit of storage, so **a partition table bug aliases the calibration**: a mistyped offset of `0x1000C000` on a 32 MiB chip wrapped the address and pointed the settings area at OEM data at zero |
| **OpenGD77** (on TYT/Radiodix hardware) | the factory 512-byte block, **copied** at first boot to normal flash at `0x10000` with an 8-byte marker `00 25 00 40 00 45 01 40` inserted, plus a RAM working copy | the firmware's own copy, not the factory registers, is what it reads | the marker is the only thing distinguishing "our copy" from "the factory block", and the importer **rescales power values with different factors per model** — a transformation no file records |
| **Ferrite** (Radtel RT-950 Pro, Rust) | factory calibration is **never written**; the Console "Back to stock" path writes channels and settings and explicitly *not* the calibration | the radio's own storage; the Console works by whole-radio backup then a list of changes | a full-radio backup is mandatory before the first install, because the tool that would recover a mistake could otherwise never run |
| **RadioFoundry** (DM-32UV, DM-1701, MD-380, …) | per-board calibration blocks with **named fields** (`cal_blocks_gd77.h` over a generic `drivers/cal/`), loaded and checked, with a documented safe fallback until every field is named | field id per block, then per-frequency-point rows | it states exactly the position this spec takes: raw fields by id until the meaning is known, and a fallback that is *named* rather than silent |

**Two things follow, and they are the whole design.**

First, the quantity is the same across families and only the *encoding* differs: squelch, RSSI,
crystal trim, PA bias, battery curve and microphone gain appear four times in that table. A format
that stores "what the chip takes" therefore cannot be portable across a driver change; a format that
stores "what was measured" can.

Second, four questions are never answered, and every real failure in the field is one of them:

1. **What unit is this?** A `u8` of 32 is not 32 of anything. CHIRP's UV-K5 driver says the values are
   raw codes; the squelch table in kern's `CalibrationBlock` is indexed by level, not by dB.
2. **How was it measured, and against what?** A factory bench measurement and a value the radio
   measured from its own noise floor are not the same kind of fact, and neither is a datasheet's
   design value.
3. **How long does it stay true?** Fixed for the life of the part, re-measured every boot, every
   100 MHz of tuning, or every few degrees of temperature.
4. **What does it depend on?** A squelch threshold tuned before the crystal was trimmed is a
   threshold for an instrument that has since moved.

## 2. The two failure modes this replaces, both from shipped code

**Padding that is indistinguishable from corruption.** kern's `CalibrationBlock` is 512 B and **127 of
them (24.8 %) are named `_reserved_*`**; in the shipped `calib_default.dat` every one is `0xFF`,
which is what flash reads as *after an erase*. So the file's own padding is byte-identical to its own
corruption, and no reader can tell "region never written" from "region written as 0xFF". Every real
family has this shape in some form, because a struct grows and the address it sits at does not.

**Fallback that hides the failure.** kern's loader walks `/sys/calib.dat` → `/sys/calib.bak` → a
packbits-compressed factory default (`read_default_calib`), so a radio with corrupt calibration comes
up with the *default's* numbers and no indication. Default squelch and a default battery curve on a
real chassis is a radio transmitting at the wrong power on a band it was never measured on.

`TRIM` has no fallback file. What it has instead is **a legal, named, reportable state for "not
measured"** (§4.3), so a radio with no calibration comes up saying which quantities are nominal, and
a reader can ask.

## 3. Requirements on a device-agnostic calibration format

Eight, each of which removes something the survey and the real sectors show nobody can express:

1. **A physical quantity is the unit of storage**, identified by a stable id. A chip-specific
   encoding is a *legal unit* (`code`) but it is bound to a named component, so a code can never be
   compared with a code from another chip by accident. §5 works the example: one RSSI code reads
   −120 dBm on a BK4819 and −57 dBm on an AT1846S, a 63 dB error from treating two codes as
   interchangeable.
2. **Every value carries its method and its reference**, from small closed vocabularies (§4.2), so
   "factory", "self", "bench", "derived" and "nominal" are distinguishable without a comment.
3. **Every value carries its persistence class** (§4.3): `fixed`, `per_boot`, `per_band`, `per_temp`.
   This is the AD9361 distinction, applied to every radio.
4. **Every value carries its record class** — `device`, `model`, `design` or `vendor` — **because
   the same file contains all four and they have opposite write rules** (§3.1).
5. **Dependencies are explicit records**, so ordering is checkable and uncertainty propagates (§6).
6. **Range, step and the environmental window of the measurement are in the record**, so a value
   measured at 22 °C and −110 dBm can be *refused* at 65 °C instead of misapplied.
7. **Nothing is addressed by byte offset.** Records are `(kind, quantity, stimulus)` triples found
   through a directory, so a firmware adding a quantity does not move any other quantity's bytes, and
   an older reader skips what it does not know **and preserves it** (the `AST1` rule).
8. **A selector byte**, so that the two squelch banks, the six squelch tables inside a bank, the seven
   PA bands and the six battery bars are *one* quantity with a selector rather than thirty ad-hoc ids.

### 3.1 The record class, and the measurement that forced it

Eight 512-byte sectors, four boards (UV-K5, UV-K5(8), UV-5R Plus, plus two undated dumps), analysed
byte by byte. "Distinct" is the number of different byte sequences found across the eight:

| region | bytes | distinct in 8 sectors | verdict |
|---|---|---|---|
| RSSI thresholds, both banks | 16 | **1** | **design constant** |
| VOX on/off thresholds, both | 40 | **1** | **design constant** |
| microphone sensitivity | 5 | **1** | **design constant** |
| audio gains (`0x188`) | 8 | 5, **2 bytes differ** | near-constant |
| battery scale reference | 2 | 6, 1 byte differs | per-unit |
| squelch, both banks | 192 | 2 | per-unit |
| battery bars | 12 | 6 | per-unit |
| PA bias, 7 bands | 112 | 6 — but **4 of the 7 bands are identical in every radio** | per-unit in 3 bands |
| erased tail `0x190..0x1FF` | 112 | 1 (all `0xFF`) | empty |

So a "calibration file" contains three different kinds of number, and the field's own documentation
treats them as one. The consequence is not cosmetic:

- **`device`** — measured on *this* serial number. Writing another radio's value is the defect the
  whole file exists to prevent. Squelch, crystal trim, the battery scale, PA bias.
- **`model`** — identical on every unit of a board. Copying it is harmless *on the same board* and a
  sign that the candidate file came from somewhere else when it differs. RSSI, VOX, mic.
- **`design`** — a constant with a published formula behind it, re-derivable at any time.
- **`vendor`** — private, preserved and not interpreted.

`check_against()` is the resulting operation, and it is what every vendor tool says in a warning
label, as code:

```
writing my_calibration_uvk5_8_squelch_power_mod.bin onto my_calibration_uvk5_8_default.bin
  DEVICE_VALUE_DIFFERS  0x1010  8 of 10 samples differ from the radio's own   (squelch open, UHF)
  ...                                                            × 12 squelch records
  DEVICE_VALUE_DIFFERS  0x2001  3 of 9 / 9 of 9 / 9 of 9 samples differ       (PA bias, 3 bands)
```

Fifteen conflicts, each naming the quantity and the count. The community's own instruction is
"never restore calibration from another radio"; `TRIM` can say *which fifteen values* would be wrong.

### 3.2 What the frequency points are for, and a real bug they caused

Calibration is not a number per quantity; it is a number per quantity **at a point on the tuning
range**. Every family in §1 stores the points: OpenRTX reads a per-band table and interpolates between
the factory's points (`interpCalParameter`); Motorola calls them F1..F7 and a softpot is tuned at each;
the TYT MD-family block holds BCD RX/TX frequency pairs per band; the AD9361 invalidates its RF-DC and
quadrature numbers when the tuning moves more than 100 MHz. The points are the part of the file that
makes the numbers mean anything.

OpenRTX's driver had a defect that is the exact failure mode a format is supposed to prevent. The
MD-UV380, DM-1701 and their siblings store the calibration frequencies **divided by ten**, and the
driver multiplied the UHF ones back but not the VHF ones. The VHF points therefore came out as
13.6–17.4 MHz, the interpolator chose the last point for every 2 m channel, and **every VHF channel
transmitted with the TX power and deviation measured at about 174 MHz** — the top of the band. The
numbers were right, the table was right, and the file was wrong in exactly one field, silently, for as
long as nobody measured a 2 m radio on a bench.

`TRIM` makes that class of defect expressible in the format rather than in a code review:

- a sample is **an `i16` at the quantity's scale**, so the frequency points live in the same field as
  the values they qualify, in **Hz**, not in a vendor's divided-by-ten unit;
- the points are **ordered and bounded** by the quantity's `range`, so a table that starts at 13.6 MHz
  for a VHF band fails validation instead of interpolating;
- `stimulus` names which point a record belongs to, so `tx_power` at band 3 cannot be applied to
  `tx_power` at band 6 by an index that drifted;
- a value **outside the measured range** is a validation failure (`RANGE`), not an extrapolation.

This is the strongest reason the format stores physical units rather than register codes: a unit is
checkable against the radio's own band plan, and an unexplained vendor unit is not.

## 4. `.cal` — the `TRIM` container

### 4.1 Layout

```
 0   4  ident "TRIM"
 4   2  version
 6   2  record_count
 8   8  subject        the device this belongs to, §7
16   4  board          fourcc of the board it was measured on
20   4  created        seconds since 2020-01-01, 0 = unknown
24   2  directory_bytes  = record_count * 11
26   1  flags          bit0 sealed, bit1 factory, bit2 provisional
27   1  tag_kind       0 none, 1 Ascon-128 MAC, 2 signature
28   4  crc32          over the directory and the payload
32   .. directory: record_count × 11 B, ascending by (kind, quantity, stimulus)
      2  kind         1 = values, 2 = dependencies
      2  quantity
      2  stimulus     which band / level / temperature point this record is for
      2  length
      4  offset       into the payload, relative to the end of the directory
     .. payload: records back to back, in directory order
     .. tag: 16 B, or absent when tag_kind is 0
```

A **values** record is 24 fixed bytes and two per sample:

```
 2 quantity      2 unit         1 method|ref<<3|class<<6   4 component
 1 persist|state<<2            1 samples
 2 range_min     2 range_max   2 step
 1 temp_lo       1 temp_hi     1 vbat_lo         1 vbat_hi
 2 stimulus      1 class       1 selector
 .. samples, i16 each
```

**Every one of those bytes is a field.** `class` says whose number it is (§3.1); `selector` says
which table of that quantity it belongs to — bank 0 or 1 of the squelch, table 0..5 inside a bank,
band 1..7 of the PA bias, bar 0..5 of the battery. Without a selector those would be thirty separate
quantity ids repeating one meaning, and the published table would be unreadable. The value bytes are
`i16` at the quantity's own scale, so a battery curve in millivolts (4,868..7,769) and a squelch code
(0..255) live in the same field.

A **dependencies** record is 3 bytes and two per dependency: `quantity`, `count`, then the quantities
it must be measured after.

**The directory is 11 bytes and every one is a field.** No offset is stored as a "reserved" slot, no
record repeats its own length inside itself, and the tag is absent rather than zero when there is
none — `tag_kind = 0` is a statement, not an omission.

### 4.2 How it was measured

| method | meaning | may be written to a device? |
|---|---|---|
| `factory` | measured at manufacture on a bench | yes, and it is the normal case |
| `self` | measured by this device from something it already measures (§8) | yes |
| `bench` | measured by a human with instruments | yes |
| `imported` | copied from another radio | **never** — the one thing a calibration may not be |
| `derived` | computed from other quantities, not measured | yes, and it inherits their uncertainty |
| `nominal` | the design value from a datasheet | yes, and the radio must say so |

| reference | meaning |
|---|---|
| `external` | a bench instrument the device does not have (a signal generator, a frequency counter) |
| `internal` | another quantity this device can measure itself |
| `none` | nothing: the record is derived or nominal |

**`nominal` and `design` are different claims and both are legal.** A `design` record is the
vendor's value with a formula behind it, and it belongs to the model. A `nominal` record is this
radio's value never having been measured. The eight real sectors show that most of what people call
"calibration" is `design` wearing a `device` label.

`imported` is not a warning. A calibration file whose provenance is another serial number is refused
at `check()`, because that is the one write that turns a working radio into a deaf one — and it is a
mistake people make constantly, which is why CHIRP's own driver documentation warns *"You will not be
able to restore those setting using some other radios settings."*

### 4.3 How long it stays true, and what state it is in

| persistence | invalidated by | the AD9361 analogue |
|---|---|---|
| `fixed` | nothing before the part ages out | NCO phase offset, VCO fastlock profile |
| `per_boot` | every power-up | RF DC offset, Rx/Tx quadrature |
| `per_band` | tuning further than a band edge | "any time LO frequency changes more than 100 MHz" |
| `per_temp` | temperature leaving `temp_lo..temp_hi` | the drift the datasheet tells you to re-run for |

| state | meaning |
|---|---|
| `valid` | measured, in range, in its environmental window |
| `stale` | valid once, outside its window now |
| `suspect` | failed a check: the radio uses it but reports it |
| `nominal` | never measured |
| `degraded` | valid, but a dependency is nominal or degraded |

**`nominal` is the state that makes the no-fallback rule work.** A radio with no calibration file
loads a full set of nominal records — 43 of them, 1,553 bytes measured — and every one of them is
reported by `degraded()`. It is legal to transmit on a nominal PA bias, and it is not legal to do so
silently.

## 5. Units, and the mistake they prevent

Twelve units, integer-scaled so that a record holds `i16` samples: `ppm_100` (0.01 ppm), `dbm_10`,
`db_10`, `ma`, `mv`, `degc_10`, `pct_10`, `code`, `hz`, `counts`, `us`, `ratio_1000`.

**`code` is the honest unit for what a firmware actually stores.** A squelch threshold in a BK4819
driver is a 5-bit code; a tuning softpot is a DAC setting; an RSSI threshold in kern's block is a
`u16`. None of them is a dB. So `code` exists, and it is bound to a `component` fourcc: a `BK19` code
and an `A184` code are different quantities even when the number is the same.

The measurement that shows why: the published RSSI conversion is `RSSI = code/2 − 160` for a BK4819
and `RSSI = code − 137` for an AT1846S. At code 80 those are **−120 dBm and −57 dBm** — a 63 dB
disagreement from one integer. Any format that stores the integer and calls it "RSSI" is one driver
change away from a radio that reports full scale on a dead channel.

Where a conversion *is* published, `TRIM` stores both: the code as `factory`/`code`, and a
`derived`/`dbm_10` record that names the code as its dependency. Two records for one subsystem is
correct — one is what the chip takes, one is what a log needs — and §6 makes the second inherit the
first's error bar instead of inventing a better one.

### 5.1 The battery field is not a curve, and the real sectors prove it

kern calls `0x140..0x14B` a six-point "battery ADC curve". It is not a curve. The community's own
battery tool (`batt_calibrator.py`, kept in `research/calibration-samples/`) reads it as **eight
`u16`s and writes exactly one of them**, and states the arithmetic:

```
V = 7.6 * adc / level3          level3 = 1F40h[3]
```

So the six values are **bar thresholds**, and **level 3 is simultaneously the voltmeter's scale
reference**. Measured on a factory sector: `[1267, 1760, 1892, 1978, 2022, 2300]` with
`level3 = 1978` gives `[4.87, 6.76, 7.27, 7.60, 7.77, 8.84] V` — a flat Li-ion discharge curve with
one point at exactly 7.60 V, which is not a coincidence but the definition: level 3 *is* 7.60 V by
construction, and the calibration is the count that makes it so.

Three things follow, and all three are in the format:

1. The bars are stored as **millivolts after the division**, and they **depend on the scale record**
   (`0x4001` depends on `0x4003`), because without it the five numbers are ADC counts.
2. The real self-calibration is **one point**, not a two-point fit: read a multimeter, read the ADC,
   write `level3 = 7.6 * adc / V`. It is available to any user with a voltmeter and needs no bench.
3. **The top bar is overwritten.** `batt_calibrator.py` records that bar 5 is "overwritten by radio
   to 2300 anyway" -- the firmware recomputes the top threshold, so a value written there does not
   survive a boot. `level 0` is a separate matter (§5.2).

### 5.2 Squelch level 0 is a sentinel in all six tables

Across the eight sectors, of the six squelch tables, **only the two RSSI tables rise monotonically
from level 1**; the noise and glitch tables fall monotonically from level 1 and jump *up* at level 0:

```
open_rssi    10  75  83  86  89  92  95  98 100 102     (rises; level 0 = 10, an outlier)
open_noise   90  45  41  38  35  32  29  26  23  20     (falls; level 0 = 90, an outlier)
```

Level 0 is "squelch always open" in the operator's menu, and it is a mode, not a threshold. A format
that stored the ten values as one array and interpolated between them would produce nonsense at the
bottom of every table. `TRIM` stores them with `selector = table` and flags a non-monotonic table as
`SUSPECT`, which is exactly what `import_sector()` does with the four noise and glitch tables.

## 6. Dependencies and uncertainty

A record lists the quantities that must be measured before it. `TRIM` uses that for two things no
calibration format in the survey does:

**Ordering is checked.** `check()` refuses a value whose dependency is absent, and refuses a cycle.
A squelch threshold tuned against an untrimmed crystal is exactly this error, and it is invisible
without the graph.

**Uncertainty propagates.** Each record states `step`, the smallest change the measurement can
resolve. Relative uncertainty is `step / |value|`, and a dependent quantity carries the root-sum-square
of its own and its dependencies': `u = sqrt(u_own² + Σ u_dep²)`. `step = 0` on a `derived` record is
what makes a translation a translation: a dBm readout derived from an RSSI code reports exactly the
code's 4.0 % and no more, while a *measured* squelch threshold that depends on that code reports
5.2 %. The difference is the whole point: it is the error bar the radio actually has.

The one rule that follows, and it is a rule about honesty rather than arithmetic: **a nominal value
has uncertainty 1.0**, not 0. An unmeasured quantity is not precisely known; it is unknown, and the
arithmetic must not turn "nobody measured this" into "this is exact".

## 7. Identity: the field that must not be portable

Everything else in this set exists so a file *can* move; this one exists so it *can't*. kern's
`compute_device_signature` (`calibration.rs:135`) builds a `CalibSignature`:

```
"CLBS" | version 1 | _reserved[3] | hardware_serial u64 | auth_tag[16]
```

and the MAC is `Ascon128::compute_mac(NONCE, "CLBS", calib)` where, without the `secure_fs` feature,
the key is `"CLBS" || mcu_uid[0..12]`. Three defects that `TRIM` does not inherit:

1. **The key is derived from data the attacker also has.** The MCU UID is readable over the
   programming interface and `"CLBS"` is in the binary, so the tag proves "whoever wrote this could
   read the chip" — not "this radio produced it". `TRIM`'s subject is derived from the UID for
   *identification*, and the tag is keyed from the per-device key store (`SECURITY.md`).
2. **The nonce is a static constant, `[0x5A; 16]`, and appears twice with two key derivations**, so
   the two code paths produce tags that cannot be checked against each other.
3. **`_reserved[3]` and `version` sit inside the tag but outside the layout**, so a v2 signature
   changes the bytes and the length in one step with no way to ask which came first.

The subject (8 bytes) and board (4) are in the clear so a **tool** can refuse to write a file onto the
wrong radio before it computes any MAC. The MAC is the authority; the serial is the courtesy. And the
tag kind is a field: an unsigned file says `tag_kind = 0` rather than carrying sixteen zero bytes that
a careless reader might accept as a MAC of zeros.

## 8. Self-calibration: what a radio can calibrate about itself

The most useful calibration is the one nobody has to be present for. Three procedures are
implemented, and each is rounded to the accuracy of the reference it rests on, not to the arithmetic:

**Squelch, from the noise floor (any FM chip).** With no antenna signal, sample the RSSI, take the
mean, and put the open threshold `+3.0 dB` above it and the close threshold `1.5 dB` below that.
Measured: 256 noise samples at 1.5 dB of per-sample noise gives **0.756 dB** of combined uncertainty;
16 samples gives 0.839 dB and 1024 gives 0.751 dB, so the hysteresis, not the sample count, sets the
floor — which is why 256 is the sensible default and 1024 is pointless.

This is the one the Quansheng lineage needs most. The factory squelch tables in the UV-K5 lineage are
notoriously unspread (`level.min(9)`, six dead entries per table, 72 unreachable values in kern's
block) and CHIRP drivers ship a "squelch more sensitive" build flag to compensate. A self-measured
threshold is *per radio*, which is the thing a shipped table cannot be.

**Battery, from one voltmeter reading.** The field's own procedure, and the simplest calibration
there is: read the pack voltage with a multimeter, read the ADC, and solve the single coefficient.
For the Quansheng family the divider model is `V = 7.6 * adc / scale`, so
`scale = 7.6 * adc / V`. Measured: an actual 7.90 V at an ADC count of 1978 gives `scale = 1903`
(from 1978), and the result reads back within **0.5 mV** of 7.90 V after integer rounding. The
uncertainty is the multimeter's (**0.5 %** for a cheap one), not the arithmetic's, because the ADC
count is exact by comparison.

That is a third of the *measured* regions of a real sector — the scale reference is one of the six
numbers that actually differ between radios (§3.1) — for the price of a voltmeter. Two-point fits and
charge-termination anchors are also expressible as `derived` records, and the one-point procedure is
the one worth shipping because it needs nothing a user does not already own.

**Crystal, from the RF chip's own frequency counter (BK4819 and relatives).** The BK4819 application
note documents a hardware counter: `0x32` starts it, the result is in `0x0D`/`0x0E` in **10 Hz
units**. Put a carrier on it, compare with what it should be, and the trim follows. Measured: an
85 Hz error at 145.5 MHz is **0.58 ppm**, and the counter's own quantisation is **0.06 ppm**, so the
counter — not the algorithm — is the limit. This is also the mechanism behind the "hidden frequency
calibration menu" that ships in several custom firmwares; the spec's version is the same measurement
with its uncertainty stated.

What follows from these three, and is not implemented because it needs a radio on a bench, is that
**the second-order calibrations are reachable**: a squelch measured against a self-calibrated noise
floor, a noise floor against a self-calibrated RSSI, and an RSSI against nothing at all until someone
attaches a generator. §6's arithmetic makes that chain visible instead of hiding it behind one number.

## 9. What is calibration and what is a user setting

The boundary matters because both live on the same flash and a factory reset must treat them
oppositely.

| | calibration (`TRIM`) | user setting (`SETTINGS.md`) |
|---|---|---|
| per device | **yes**, and must not be copied | no: a codeplug is meant to move |
| written by | factory, bench, or the radio's own self-cal | the operator, at any time |
| lost by a factory reset | **never** | yes |
| survives a firmware update | yes | yes, by field id |
| has an uncertainty | yes | no: it is a preference |
| can make the radio unsafe | yes: PA bias, deviation | no |

The grey cases are decided in favour of the setting: **volume, squelch *level* (not threshold), power
level, mic gain *in the menu*, VOX on/off, contrast and backlight** are preferences. Their
*calibration* behind them — the speaker gain per level, the threshold table, the bias per power level,
the mic preamp — is calibration. `TRIM` stores only the second column of each pair.

Deliberately **not** in the file: a firmware version (calibration must survive an update), a per-channel
correction (a symptom of a bad PA model; it belongs in a codeplug's transmit profile), and any value
that only the operator can choose.

### 9.1 What is not calibration but keeps being put in the calibration file

Placement is excluded for a second reason as well: *where* a sector lives is the board's business, not
the measurement's. FILESYSTEM.md §10 states the boundary once for every format in this set — a trim
forgets the address it came from, and `from_bytes(blob)` takes no offset argument.

Four of the projects in §1 reached the same conclusion independently, and it is worth stating as a rule
because it is the most common structural mistake in this area:

| thing | where it belongs | why not here | evidence |
|---|---|---|---|
| crystal trim | calibration | it is a number about this part | Motorola's "reference oscillator warp" is a softpot; OpenRTX's reference tune is `byte - 128` applied to the HR_C6000 |
| **reference frequency / band edges** | calibration | the *frequency points* the trim was measured at are part of the measurement | OpenRTX's VHF defect (§3.2) |
| **TX power per level per band** | calibration | measured on this PA at this point | Motorola PA coefficients printed on the PA's own sticker when the PA has no EEPROM |
| **deviation per bandwidth per point** | calibration | measured on this modulator | the C62 journal holds BK4819 deviations for 12.5 and 25 kHz at each point |
| channel, name, zone, contact | codeplug | nothing device-specific | every CPS in existence |
| squelch *level*, power *setting*, volume | settings | a preference | §9's table |
| **the calibration of a key slot** | security | the key is not portable and the slot is a reference | RadioFoundry keeps the Basic Privacy key in the settings store and a *slot number* in the channel |
| **a firmware version** | neither | a calibration outlives every firmware | §10 |

The row that catches people out is the first and last of the calibration group: **the frequency points
are calibration data**, not a device descriptor. Store them, bound them, and validate against the
radio's band plan — that single rule would have caught the OpenRTX defect before a radio shipped, and
it is why `TRIM` puts `stimulus` and the points inside the record rather than in a board file.

## 10. kern's block, converted and accounted for

`from_kern_block()` converts a 512-byte `CalibrationBlock` into 31 `TRIM` records / **1,492 bytes**,
and group 27 asserts the conversion value by value:

| kern region | becomes | checked |
|---|---|---|
| squelch banks 0x000–0x0BF, 2 bands × 6 tables × 16 levels | 12 records of 10 samples | every addressable level equal for both bands; **72 dead levels named and dropped** |
| RSSI thresholds 0x0C0–0x0CF | 2 records of 4 codes | codes kept as codes, `component = BK19` |
| PA bias 0x0D0–0x13F, 7 bands | **7 records of one quantity**, keyed by stimulus | all 63 bytes equal, band by band |
| battery curve 0x140–0x14B | 1 record, 6 mV samples | equal |
| VOX1/VOX0 0x150–0x17B | 2 records, 10 codes each | equal |
| mic 0x180–0x184 + misc 0x188 | 6 records | equal |
| **127 bytes named `_reserved_*`** | nothing | counted and reported, never copied |

Two decisions in that table are the format working as intended. **Seven bands of PA bias are seven
records of one quantity, not one record of seven answers**: the stimulus field says which band each
number belongs to, and without it a reader has to guess an array's order. And **the 72 unreachable
squelch levels are dropped rather than preserved**: copying a value the code cannot index into a
format where every byte is a field would preserve a lie.

## 11. The eight real sectors, and what they changed

The samples in [`research/calibration-samples/`](impl/caldata/) are unmodified
factory sectors with published checksums; group 28 re-verifies the checksums before asserting anything
about them. Reading them changed the format four times, and each change is a field that would
otherwise have been absent:

| what the files showed | what changed |
|---|---|
| RSSI, VOX and mic are byte-identical across four boards | **`class` was added**: `model` and `design` values exist and must not be treated as per-radio |
| only 3 of 7 PA-bias bands differ between radios | PA bias is `device` **per band**, with the band in `stimulus`; four bands are effectively `design` |
| the battery field is thresholds plus a scale reference | the bars became millivolts **dependent on** a separate scale record |
| squelch level 0 is a sentinel and four of six tables are non-monotonic | `selector` per table, monotonicity a `SUSPECT` flag rather than an assumption |
| `0x190..0x1FF` is `0xFF` in every unmodified sector, but `0x1F0..0x1F7` is written in two of them | nothing is skipped for being empty; the tail is a region, and a region with five live bytes is a region |

The last row is the one that matters for anyone else adopting this. kern's `CalibrationBlock` names
`0x190..0x1FF` `_reserved_end`, and in six of eight real sectors it is indeed erased — but in the two
sectors whose uploader edited the power settings, `0x1F0` holds `29 13 ... 0a 00 40`. Meanwhile the
firmware source shows what lives at the *end* of an 8 KB EEPROM (`0x1FF0`) is a build-option bitmap,
with a `0` terminator at `0x1FF7`, which is the only explanation consistent with the bytes.

**One byte of that tail is still unexplained, and it is left unexplained.** `0x1F7 = 0x40` while its
neighbours are `0x0A`, `0x00`, `0x40`: five non-`0xFF` bytes where the firmware source accounts for
four. A formatter that fills in the fifth with a plausible value would be inventing a calibration;
`TRIM` carries the tail as a `vendor`/`code` record, preserved and uninterpreted, and the spec says so
instead of guessing.

## 12. Not done

- **Nothing has been written to a radio.** Eight real sectors have been *read* and converted, and
  the conversion is asserted value by value; no `TRIM` value has been written back and read again from
  hardware, and nothing has been keyed in front of a service monitor. The round trip that matters —
  sector → `TRIM` → sector, byte-exact — is checked against kern's reader (§10) and not against a
  radio's own EEPROM.
- **No `TRIM` writer for a live board.** The container is written and read; nothing drives a BK4819 or
  an AT1846S to *take* a value, because that is board code and this set has not run on hardware.
- **The BK4819 counter's accuracy is the datasheet's, not ours.** 10 Hz units, `0x32` to start; the
  actual resolution at 145 MHz versus 433 MHz is not measured here.
- **Per-temperature tables are specified and not populated.** `per_temp` and the `temp_lo..temp_hi`
  window make a table possible (one record per stimulus, where the stimulus is a temperature point);
  no radio has been measured at more than one temperature.
- **The Ascon-128 tag is not computed by this module.** `tag_kind`, the length and the subject check
  are implemented; the MAC itself is `SECURITY.md`'s, and the key store is still not written.
- **The eight sectors are Quansheng-family only.** Every claim in §3.1 is measured on four boards of
  one lineage. The AT1846S, Motorola and AD9361 rows of §1 are sourced from manuals and datasheets,
  not from bytes in hand, and no such file has been compared.
- **No AT1846S or Motorola sector has been imported.** `import_sector()` knows the Quansheng layout;
  a GD-77 sector (`0x7C00`/`0x7C70`) and a Motorola tuning partition are the next two importers, and
  until they exist the "universal" claim rests on one lineage plus four manuals.
