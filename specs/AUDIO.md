# AUDIO — sampled clips, capture records, and the codec choice made by measurement

**Status:** current. Implementation in [`impl/cairn/audio.py`](impl/cairn/audio.py) and
[`impl/cairn/tonal.py`](impl/cairn/tonal.py); every number below is checked by
`./impl/run_tests.sh`, group 15.

**One sentence:** two formats — `.aud` for a sampled clip in fixed independently-decodable
frames, `.ton` for a tone written as frequency-and-duration — because a radio needs both and
confusing them is how a firmware ends up storing 480 KB to play a beep.

---

## 1. What exists

**kern** has no sample codec. `CapturedAudio` is a *lease capability*
(`src/kernel/src/proc/lease.rs`: `Cap::AudioCapture`), so an app can take audio; there is no
recorded-clip container and no library. What ships is the tone player (§5).

**f4hwn / armel's overlay API v3 and later** exposes "direct RX audio capture from PA4" and "a
precise 48 MHz cycle clock for demodulators". Applications in that firmware *sample* the receiver
— AF Scope, AF Spectro, SSTV, CW decode — but the samples are consumed live by a demodulator.
There is no clip format, because until now nobody needed to keep one.

**Talkberry** runs Codec2 1300 on a Cortex-M0+ (RP2040) and measured it: **0.473 s of CPU per
second of audio** with fixed point, ~13 KB of code plus codebooks. Real, working, and 25 % of a
125 MHz core spent on a voice memo.

## 2. The codec table, which is the whole argument

| codec | 1 s of 8 kHz mono | 30 s | 24 h | M0+ cost | in this format |
|---|---|---|---|---|---|
| PCM16 | 16,000 B | 480 KB | 1.32 GiB | `memcpy` | `0x01` |
| μ-law (G.711) | 8,000 B | 240 KB | 691 MB | one table lookup | `0x02` |
| **IMA ADPCM** | **4,163 B** | **125 KB** | **360 MB** | ~10 cycles/sample | **`0x03`, default** |
| Codec2 3200 | 400 B | 12 KB | 34.6 MB | real-time DSP | `0x06` |
| Codec2 1300 | 163 B | 4.9 KB | 14.0 MB | 0.47 s per second | `0x04` |
| Codec2 700C | 87 B | 2.6 KB | 7.6 MB | more than 1300 | `0x05` |

**ADPCM is the default** because it is the point where the cost is negligible and the saving is
4×. Codec2 is offered for long archives and for fitting a voice memo in 5 KB, and is **never the
default**: a radio that spends half its CPU decoding a memo is a radio that cannot receive.

Measured on 3 s of 8 kHz mono at 300 Hz:

| codec | bytes | SNR | B/s |
|---|---|---|---|
| PCM16 | 48,040 | 120.0 dB | 16,013 |
| mu-law | 24,040 | 39.8 dB | 8,013 |
| IMA ADPCM | 12,490 | 31.9 dB | 4,163 |

and across the whole level range at 300 Hz, ADPCM holds **33-35.5 dB** - the shape a
differential codec is supposed to have, because its SNR is set by the step adaptation and not by
level. The 3.9 dB gap to mu-law is the price of half the bytes, and it is below the noise floor
of any receiver this radio will ever be attached to.

## 3. `.aud` — one clip

```
 0   4  magic "AUD1"
 -- envelope, 24 bytes (CAIRN.md §2.2) --
24   1  codec            see the table
25   1  channels         1 = mono, 2 = stereo (rare; a radio has one speaker)
26   2  frame_ms         20 by default — the seek and recovery granularity
28   4  sample_rate_hz
32   4  sample_count
36   2  frame_bytes      fixed, derived from codec/rate/channels
38   2  frame_count
40   N  frames
```

**Frames are fixed-size and independently decodable.** That is the property that makes the format
worth having, and it buys three things:

- A player can start in the middle: `frame(blob, 37)` decodes frame 37 with no state from 0–36.
- A **torn recording plays up to the tear**. A power failure during recording loses the tail of
  one frame, not the file.
- A recorder appends without rewriting anything, which is what makes it possible to record on a
  device with no filesystem transaction.

**Getting this right costs three bytes per frame, and the first attempt got it wrong in a way
worth recording.** An ADPCM frame is not just nibbles: every nibble after the first is a delta
from a predictor that only exists if you decoded everything before it. Compressing continuously
gives the best quality, and it also means frame 200 cannot be decoded without frames 0-199,
which contradicts "independently decodable". Resetting the predictor at every frame makes the
claim true and costs **31-68 dB of SNR**: measured on a 300 Hz tone, a per-frame reset decodes
at **-12.7 dB**, worse than silence, because each 160-sample frame spends its first ~50 samples
climbing out of a predictor of zero.

So an ADPCM frame is `[predictor i16][step index u8][nibbles]` - the frame *carries its own entry
state*. The encoder still predicts continuously across the whole clip, so quality is unchanged;
the decoder can enter at any frame and produce samples **bit-identical** to a full decode. Cost:
3 bytes of 83, or 3.75 % of the payload. Proved in the test suite at frames 0, 1, 37, 100, 149.

No other codec needs the header. PCM16 and mu-law are already self-contained, and a Codec2 frame
carries its own 40 ms window by construction.

## 4. `.rec` — the capture record

48 bytes, fixed stride, a CAIRN-shaped record. Not a new format: the catalogue of recordings is a
*table*, so listing 500 of them is one linear pass and there is no separate index to keep in sync
(the defect [`index2.py`](impl/cairn/index2.py) exists to remove).

| offset | field |
|---|---|
| 0 | `started_unix` u32 |
| 4 | `rx_hz` u32 |
| 8 | `duration_ms` u32 |
| 12 | `slot` u16 — which recording slot holds the clip |
| 14 | `clip_len` u16 |
| 16 | `codec` u8 |
| 17 | `flags` u8 |
| 18 | `rssi_dbm` u8, biased by +127 so 0 means −127 |
| 20 | `tone_tenths` u16 — the CTCSS or sub-tone that was open, if any |
| 22 | `name` 20 bytes |
| 42 | `crc16` |
| 44 | `sample_count` u32 |

The fields that are there because they are the ones you want later: frequency, signal strength,
and which tone was open. A recording you cannot place is a recording you cannot use.

## 5. `.ton` — sequential tones, played over simultaneous voices

**A `.ton` file is a set of voices; a voice is an instrument; an event is what an instrument plays
for a while, and it may be two tones at once.**

The hardware decides this. A BK4819 or BK4829 has **two independent DDS tone generators**, each with
its own frequency word and its own gain:

```
REG_70   bit 15      TONE1 enable          bits 14:8  TONE1 gain
         bit  7      TONE2 enable          bits  6:0  TONE2 gain
REG_71   TONE1 frequency word = round(f * 10.32444)      (13/26 MHz crystal)
REG_72   TONE2 frequency word, and also the FSK/MDC rate register
```

kern already exposes this: `engine.rs` has `set_dual_tones_hz(t1, g1, t2, g2)` and
`set_dtmf(digit, gain)`, and `tone_gen.rs` computes the frequency word as
`(freq * 42525 + 65536) >> 17` — a 16-bit word for a 26 MHz crystal. So the silicon can send two
frequencies at the same instant, and the format that describes what to send must be able to say so.

**A format with one frequency per event cannot express these, and they are not exotic:**

| signalling | what it is | tones at once |
|---|---|---|
| DTMF | a row frequency plus a column frequency, per digit | **2** |
| Quik-Call I / "2+2" | two tones together, silence, then another pair | **2** |
| Quik-Call II / "1+1" | tone A for 1 s, then tone B for 3 s | 1 (sequential) |
| five-tone SELCALL (ZVEI, CCIR, EEA, EIA) | 66 ms per digit, one tone each | 1 |
| MDC-1200 / FFSK | 1200 baud FSK, 1200 and 1800 Hz | belongs in a modulator |
| CTCSS / DCS | one subaudible tone, or a Golay codeword | 1 |
| a chime | a fundamental plus its harmonics | **2** |

The first, second and last rows are single tones-on-two-generators, and they are the majority of
what a radio ever transmits as a *tone* rather than as speech.

### 5.1 The event — 6 bytes, 48 bits, no spare bit

```
 0  12  f1           u12  Hz, 1..4095; 0 = rest
12  12  f2           u12  Hz, 0 = no second tone
24   2  tones        u2   0 rest, 1 single, 2 two at once
26  11  duration     u11  counts of `unit`
37   1  unit         u1   0 = 1 ms per count, 1 = 8 ms per count
38   4  attack       u4   sixteenths of the event, 0 = instant
42   3  release      u3   eighths of the event, 0 = hard cut
45   3  shift        u3   phase the event starts at: 180 120 240 90 60 45 30 degrees
```

**12-bit frequencies are not a luxury.** DTMF's highest column is 1633 Hz, Quik-Call II's group 11
reaches 2600 Hz, the European repeater burst is 1750 Hz, and the subaudible scope runs 67.0 to
254.1 Hz — so the field needs four kilohertz at one-hertz resolution, and ten bits holds one
kilohertz. A ten-bit field cannot encode a telephone digit, which is the most common
signalling a radio sends.

**`unit` is why 11 bits is enough.** 11 bits of 1 ms reaches 2,047 ms; 11 bits of 8 ms reaches
16,376 ms. Quik-Call II's B tone is 3 s, an all-call is 8 s, and a key click is 6 ms, so the same
field covers all three and the format has no second time base. A tone that needs both
one-millisecond precision *and* more than two seconds is two events, and an event costs six bytes.

**`shift` is a real signalling control, not decoration.** A 180-degree phase shift before the tone
stops is how a repeater is told to close its audio without a click (the "reverse burst"); 120, 240,
90, 60, 45 and 30 degrees are the same trick at other angles, and kern's `CssTailMode` enum has
exactly these values and nowhere to store the number. Three bits, and the tail is expressible.

### 5.2 The voice — 5 bytes, and where shape, gain and transposition live

```
 0   8  role          u8   what the voice is for (see the role registry)
 8   3  shape         u3   sine square triangle saw chime noise sampled vendor
11   4  gain          u4   0 = default; 1..15 = -1..-15 dB
15   1  unison        u1   0 = f2 is a literal frequency, 1 = f2 is `ratio`/64 of f1
16   8  ratio         u8   32..255 sixty-fourths; 96 = a perfect fifth, 128 = an octave
24   1  hold          u1   1 = the last event repeats until stopped
25   7  event_count   u7   1..127
```

**Shape and gain belong to the instrument, not to the note**, and that is what frees the four bits
the envelope needs. It is also how the chip is wired: one gain per generator, one waveform per DDS.
A jingle that wants a bell over a square bass is two voices, because that is what it is.

**`unison` is the one field that makes this a music format rather than a beep format.** With
`unison = 1` and `ratio = 96`, every event's second tone is a perfect fifth above its first, so a
melody transposes into a harmony without rewriting a single event. With `unison = 0`, `f2` is a
literal frequency: that is DTMF, and that is Quik-Call I.

**`hold` is the all-call tone.** A continuous tone that lasts until the operator releases PTT is one
event with a bit set, not eight seconds written out three times.

### 5.3 The file

```
 0  4  ident "TON1"
 4  2  version
 6  1  voice_count     1..4
 7  1  gain            0..15, the sequence's own level
 8  2  loop            repeat count, 0 = play once
10  1  loop_from       event index to restart at, per voice
11  2  tempo_ms        scale every duration by this / 1000, 0 = as written
13  1  name_len
14  2  flags
16 16  name            chars
32  .. voices, back to back: preamble then its events
```

Measured, from `impl/cairn/tonal.py`, group 15:

| sequence | voices | events | bytes |
|---|---|---|---|
| `roger_tiny` (one 40 ms blip) | 1 | 1 | **58** |
| `roger_classic` | 1 | 3 | 70 |
| `dtmf_1` (one telephone digit) | 1 | 1 | **58** |
| `quikcall1_2plus2` (2+2, the whole page) | 1 | 3 | 70 |
| `chime` (fundamental plus a fifth, decaying) | 1 | 2 | 64 |
| `nokia` (the whole jingle, square wave) | 1 | 15 | 142 |

A DTMF digit is 58 bytes because the file's overhead is 32 bytes for the header, 5 for the voice and
6 for the event. **A whole DTMF string is one file and one voice**: `dtmf_string("0123")` is 7
events, 74 bytes, and it is the page a control operator sends, not seven files.

### 5.4 Envelope — why attack and release are fractions

`attack` is sixteenths of the event's own duration and `release` is eighths, so four and three bits
do the work of two full time fields: a 6 ms key click with `attack = 1` ramps over 0.4 ms, and a 2 s
chime with `attack = 4` swells over 500 ms, from the same number. A fixed time unit cannot express
both — 0.125 ms steps cannot make a swell, and 1 ms steps cannot make a click without a click.

Measured: every one of the fifteen presets renders a sequence whose final sample is exactly 0, so
the step into silence is zero samples wide. Without the envelope a 1750 Hz burst ends at 98 % of
peak, and that step is the click.

### 5.5 What is deliberately not here

**A third tone.** Two generators is what the silicon has; a third simultaneous frequency is a
harmonic ratio of two of them, which is what `unison` is for. A voice that needs a literal third
frequency is two voices, and `Sequence` holds up to four of those.

**An arbitrary waveform table.** `sampled` references an `.aud` clip by id, so a radio that wants a
recorded jingle uses the audio format and the tone format does not grow a PCM branch. This is what
replaces kern's `CustomFile = 12` enum value: an escape hatch, not an enum slot.

**MDC-1200 as a tone.** It is 1200 baud FFSK with a sync word and a CRC, and it belongs in
`MODULATION.md`'s territory as a modulator, not in a chime format that would have to grow a bit
clock. The `mdc_chirp` preset is the audible part and says so.

**Five-tone SELCALL as a tone.** It *is* a sequence of single tones at 66 ms, so it encodes here —
`quikcall`-style, 33 ms if the system is fast — and a decoder is a different problem.

## 6. The CTCSS table, included because every codeplug needs it

47 tones from 67.0 to 254.1 Hz, stored in **tenths of a hertz** — the standard's own resolution,
and the reason `settings.UNITS` has a `dHz` unit. `nearest_ctcss(886)` returns `885` and says it
adjusted: a codeplug that stores 88.6 should be told it is transmitting a tone no repeater will
decode, rather than silently doing so.

## 7. Not done

Codec2 is not implemented here — the sizes are computed from the published bit rates and the CPU
figure is Talkberry's measurement, both cited above, and they must be re-measured on the target
before anyone relies on them. No μ-law or ADPCM C implementation yet; both are small enough that
the port is days, not weeks. No recording UI. Nothing tested on hardware.
