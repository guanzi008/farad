# MODULATION — what a signal is, described so no firmware has to be consulted

**Status:** current. Implementation in [`impl/cairn/modulation.py`](impl/cairn/modulation.py);
every number below is checked by `./impl/run_tests.sh`, group 13.

**One sentence:** a channel's modulation is nine to twenty-eight bytes of self-describing data — a
packed ITU emission designator plus only the numbers a transmitter actually needs — so that a radio
which has never heard of DMR can still store, list, sort and copy a DMR channel, and can tell the
user it will not transmit it.

---

## 1. What exists, and the flaw in each

**kern** (`src/kernel/src/service/radio/modulation.rs`) has eleven values:

```rust
Fm Am AmB Usb Dsb Cw Wfm PktFm Dig Raw Byp
```

Four defects, all of which reach the user:

1. **Everything digital is `Dig = 8`.** FT8, WSPR, JS8Call, DMR, P25, NXDN, M17, APRS and a
   1200-baud AFSK packet are one value. The firmware resolves `Dig` against driver registers,
   so a codeplug carrying `Dig` means nothing on a radio with a different chip. Two radios
   that disagree about what `Dig` is cannot be told apart by any reader.
2. **`from_u8` returns `Fm` for every unknown byte.** An app writing the wrong value does not
   get an error; it transmits FM. That is a silent reinterpretation of a value nobody
   validated, on the one field where being wrong puts a carrier on the air.
3. **`AmB` is not a modulation.** It is AM with an active baseband demodulator and AGC
   correction — a *receiver implementation*, sitting in the same enum as `Am`, which is what
   arrives at the antenna. Mixing "what is on the air" with "how this chip receives it" is why
   the list cannot be extended without a firmware change.
4. **`Bandwidth` is a three-value enum** (`Wide25k`, `Narrow12k5`, `Narrow6k25`) that is
   *separate* from the mode, so "narrow FM" and "wide FM" are expressible only in those three
   sizes and `12K5` vs `8K50` — the difference between a Japanese and a European channel —
   cannot be stated at all.

**CHIRP** has a flat `Mode` column: `FM, NFM, AM, USB, LSB, CW, RTTY, DV, DMR, ...`. `DV` is
Icom's proprietary digital voice, so the list has already absorbed a vendor, and `NFM` had to be
invented as a separate mode because bandwidth is not independent of mode.

**OpenRTX** selects modes with `CONFIG_PRX_*` compile-time flags and has no on-air description
at all.

**ITU Radio Regulations Appendix 1** has an emission *designator* — bandwidth, modulation of the
main carrier, nature of the modulating signal, type of information — in every type approval on
earth since the 1950s. It is the only universally agreed, vendor-neutral vocabulary that exists,
and no codeplug format uses it. It is also **not sufficient**: `16K0F3E` says analogue telephony
on FM and nothing about CTCSS, modulation index, or a 9600-baud scrambler.

## 2. Two layers

**Layer 1 — the emission**, as a regulator or a spectrum analyser would describe it. The 32-bit
packed ITU designator from [`impl/cairn/presets.py`](impl/cairn/presets.py), unchanged: mantissa
100–999, unit, decimal places, modulation of the main carrier, nature of the modulating signal,
type of information, details, multiplexing. Twenty real designators round-trip byte-exactly.

**Layer 2 — the specifics**: the numbers a transmitter needs and an ITU designator does not carry.
Thirteen field ids, all integers, no floats anywhere:

| id | field | wire | notes |
|---|---|---|---|
| `01` | `deviation_hz` | u16 | 0–65,535 Hz: covers 2.5 kHz narrow through 25 kHz wide |
| `02` | `baud` | u24 | symbol rate |
| `03` | `tone_tenths` | u16 | CTCSS in tenths of a hertz, the standard's own grid |
| `04` | `dcs` | u16 | 9-bit octal code << 1 \| polarity |
| `05` | `shift_hz` | s16 | repeater shift, signed |
| `06` | `occupied_hz` | u24 | measured occupied bandwidth, distinct from the designator |
| `07` | `symbol` | u16 | bits/symbol << 8 \| shaping enum (raised-cosine, RRC, gaussian BT…) |
| `08` | `scramble` | u8 | 0 none, 1–8 inversion, `0x10+n` vendor |
| `09` | `mux` | u8 | multiplexing when layer 1 says `X` |
| `0A` | `microbits` | u16 | subdivision for narrow modes (FT8's 6.25 Hz, WSPR's 1.46 Hz) |
| `0B` | `wideband` | u8 | 0 narrow, 1 wide, 2 ultra — so a filter can be sized |
| `0C` | `voice_net` | u16 | opaque vendor network id: DMR colour code, P25 NAC, M17 CAN |
| `0D` | `call_type` | u8 | individual, group, broadcast, system |

Every field has a defined default, so **defaults are omitted** — the `sdr` R3 rule applied at
the value level. Measured:

| description | bytes |
|---|---|
| plain narrowband FM (`12K5F3E`) | **9** |
| FM + 2.5 kHz deviation + 88.5 Hz CTCSS | **17** |
| FM + DCS 023 + −600 kHz repeater shift | **17** |
| a fully specified DMR channel | **28** |
| a fully specified M17 channel | **21** |
| FT8 with its 6.25 Hz tone spacing | **17** |
| a private code with a vendor specifier | **22** |

## 3. The forty-one names, and why they are only names

`0x01`–`0x3F` are a convenience table so a human reading a channel list sees `dmr` rather than
`12K5FXDX`. The format implements none of them and never branches on one. They exist because
"which of these is DMR" is a question every UI asks, and answering it with a name costs nothing.

Each name carries a **default bandwidth**, which is a default and not a property of the
emission — the same `F3E` channel is 12.5 kHz in Europe and 25 kHz in the Americas. It exists
because a channel's width is the one number that must never be guessed: `by_name("ft8")` is
50 Hz and `by_name("wspr")` is 6 Hz, and a format that stored "digital" with no width could not
tell either of them apart from a voice channel.

Some designators therefore collide, and that is honest rather than a defect. `12K5FXDX` is the
ITU's answer for *any* proprietary digital voice on a 12.5 kHz carrier — it genuinely cannot
tell DMR from P25, and neither can a spectrum analyser. The distinction lives in the `mod` byte.
An ITU designator is a description of what the signal looks like on the air, not a registry of
brands, and a format that pretended otherwise would be inventing vocabulary.

**`0x80`–`0xBF` is 64 private codes. `0xC0`–`0xFF` is unknown.** A description in either range
**must carry a vendor specifier**, because a number nobody can resolve is not a description:

```python
modulation.private(0x81, "dmr-tier2", bw_hz=12_500,
                  spec={F_BAUD: 4800, F_VOICE_NET: 1, F_SYMBOL: (2 << 8) | 1})
```

That is a complete description of a DMR Tier II channel as far as *any* radio needs to know:
4FSK, 4800 baud, colour code 1. A radio without a DMR stack lists it, refuses to transmit on it
if its policy says so, and hands it intact to the radio that can.

This is what "agnostic" has to mean to be worth anything. Not *"we don't model it"* but
**"we model it without knowing what it is"**.

## 4. Two ITU alphabets that are easy to confuse

An emission designator like `2K80F1D` has **seven characters and two alphabets in it**, and they
are not interchangeable: the fifth character is the *nature of the modulating signal* and the sixth
is the *type of information*. Admitting both into one field lets a table say "nature N", which is a
symbol that does not exist. The RR uses two:

- **nature of the modulating signal** is a **digit**: `0` none, `1` digital-no-subcarrier,
  `2` digital-with-subcarrier, `3` analogue, `7` two-or-more, `X` other.
- **type of information** is a **letter**: `N` none, `A` aural telegraphy, `B` machine
  telegraphy, `C` facsimile, `D` data, `E` telephony, `F` video, `W` combination.

So `12K5F2DB` is AFSK 1200 — FM carrier, digital information on a sub-carrier, machine-read
data — and `12K5F1DB` is 9600 G3RUH, which drives the carrier directly and has no sub-carrier.
That distinction is real, it is the difference between two packet systems that do not
interoperate, and no codeplug format on earth currently states it. The implementation now
validates every letter against the ITU alphabet and refuses an entry that is not in it, so the
mistake cannot recur.

## 5. What the reader does with all this

`resolve(description, capabilities)` returns one of three answers, and the third is the
important one:

| answer | when |
|---|---|
| **supported** | the radio has a stack for this and can transmit |
| **receive-only** | it can demodulate but not modulate (SSB on a UV-K5, for instance) |
| **opaque** | it stores, lists and copies this and will not transmit it |

`Capabilities` is a set of `(modulation id, bandwidth)` pairs for transmit and for receive,
and bandwidth is part of it because bandwidth is the part the hardware filter actually
enforces. Transmit implies receive; the reverse does not hold, and that asymmetry is exactly
the SSB case above.

Measured on a UV-K5-shaped capability set (FM at 12.5 and 25 kHz, receive-only AM/USB/LSB/CW
and AFSK):

| channel | designator | bytes | answer |
|---|---|---|---|
| FM 12.5 kHz | `12K5F3E` | 9 | supported |
| FM 25 kHz | `25K0F3E` | 9 | supported |
| FM 6.25 kHz | `6K25F3E` | 9 | opaque |
| AM | `6K00A3E` | 9 | receive-only |
| USB | `2K70J3E` | 9 | receive-only |
| APRS 1200 | `12K5F2DB` | 9 | receive-only |
| DMR | `12K5FXDX` | 9 | opaque |
| FT8 | `50H0F1DX` | 9 | opaque |

The radio never throws on a modulation it does not know. A channel it cannot transmit is a
channel it can still show, sort, rename, export and hand to another radio. "Unknown" is not an
error condition — treating it as one is what makes a codeplug vendor-locked.
