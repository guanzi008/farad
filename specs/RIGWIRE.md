# RigWire — the link, not the complaint

**Status:** current, v3. Supersedes `archive/01-RigWire-SPEC-0002.md` and the audit that
this document was until this round (`archive/02-RIGWIRE-AUDIT.md`). The audit asked for a
transport profile negotiation and a resumable transfer and specified neither. This is the
wire format, the transports, the schedule and the services, with every number computed by
`impl/wire/` and asserted by conformance group 38.

**What this document is for.** Every radio in `ABI.md` §6.2 already speaks a serial
protocol, and every one of them is a different, worse protocol: no integrity, or no
length, or an ack per 128-byte block, or a 2 MB image written with no authentication at
all. RigWire's claim is narrow and testable: **any of them can be replaced by this, one at
a time, from a 1 KB 8-bit core to a Cortex-M3 to a Linux handheld, and the replacement is
strictly more capable at every size.** The four properties that make that true are a
negotiated transport, a length-prefixed frame with no escaping, a schedule that keeps a
deadline, and peers that are symmetric.

---

## 0. The one-page version

```
 sync   ctl   seq   len8  [len16]      payload ...      crc16
  1      1     1     1      2           0..65535          2
```

| fact | value | where it is computed |
|---|---|---|
| frame overhead | **6 B** short, **8 B** long | `frame.overhead` |
| efficiency at 256 B payload | **96.97 %** (the long form: 256 B is one past the short form's maximum) | `frame.efficiency` |
| CPU cost of a 256 B frame | **63 us on a 96 MHz M3**, 753 us on an 8 MHz 8-bit core | `link.frame_cost_us` |
| CRC | CCITT-FALSE over everything but sync, table-driven, 512 B flash, 0 RAM | `frame.crc16` |
| channels | 32; 5 classes; 0 is control | `channels.py` |
| transports | UART 1.2 k–12 M, USB CDC FS/HS, 2-wire GPIO 100 k/8 M, SPI 24 M | `link.CATALOG` |
| negotiation | highest **goodput**, not highest baud | `link.negotiate` |
| smallest supported part | 8-bit, 1 MHz, 1 KB RAM, 9 UART profiles | `link.sustained` |
| a 2 MiB image at 9600 | **37.5 min** (v2: 40.5, acked: 81) — and the protocol says so before it starts | `link.Profile.seconds` |
| a 160x128 RGB565 full frame at 115200 | **3.56 s**: dirty rectangles, never frames | `services.full_frame` |
| the same frame on `gpio-fast` | **195 fps** — the mirror case | `services.full_frame` |
| links per platform | **9** (mask-ROM 8-bit) to **13** (AP8048), derived | `Platform.links` |

---

## 1. The frame, and why it is this frame

Three framings were considered and two rejected with a number.

**Escaping is rejected because it moves the cost ceiling into the payload.** SLIP and
HDLC spend one byte per 0x7E, so a payload of nothing but 0x7E — which is a legitimate
PCM silence, a blank framebuffer, a zeroed settings block — doubles. COBS is the good
version of the idea and costs a **flat two bytes** however many zeros are in the payload
(`kern.cobs_len`, checked exhaustively against a reference encoder), so the objection is
not COBS's overhead: it is that a delimiter-based receiver has no length to check before
it commits, and that the escape alphabet is a property of the payload rather than of the
protocol. A length prefix makes the worst case equal to the average case, which is what
lets §6 quote a number. A length-prefixed frame has a
flat 6-byte cost and resynchronises off the CRC rather than off a delimiter, which is the
second reason: a delimiter-based receiver that loses a delimiter has to wait for the next
one, and a CRC-based receiver can start anywhere.

**Two lengths, because most frames are small.** A keepalive is 2 bytes of payload. A
16-bit length on every frame in both directions for the life of a link is 4 bytes per
frame forever to save one branch. `len8 = 0` escapes to `len16`, so control traffic pays
6 bytes of overhead (67 % at 2 bytes of payload, which is still nothing) and a bulk
transfer pays 8 in 264 (3.0 %). The escape is unambiguous because **there is no empty
frame**: every message carries at least its opcode byte, so `len8 = 0` can never mean
"nothing". An encoding that could mean two things is the class of defect this set exists
to not ship, and it was caught by group 38 on its first run.

**One magic byte, because the CRC earns it.** Two-byte sync sequences exist because a
receiver that scans for a single byte can lock onto payload. Here the version, the
channel and the length are all checked against the CRC before any of them is believed, so
a false lock costs one failed CRC and one byte of scan — not a mis-parsed frame. The
receiver never trusts the length before the CRC: a corrupted length of 60,000 on a
256-byte MTU is rejected *before* buffering, so a corrupt frame cannot stall a parser.

```
 offset  size  field
   0      1    sync      0xAB
   1      1    ctl       bits 7-6 version (3), bit 5 dir, bits 4-0 channel
   2      1    seq       per (channel, direction), wraps at 256
   3      1    len8      payload length, 0 = long form
   4      2    len16     present only when len8 == 0
  ..      n    payload
  ..      2    crc16     CCITT-FALSE over ctl..payload inclusive
```

There is no reserved byte and no separate version byte. `ctl` is a field the protocol
needs anyway, and the version lives in two of its bits; a dedicated version byte would be
one byte per frame for the life of the format in exchange for a tidier diagram.

## 2. The channels, and the one line that makes audio work

32 channels, five classes, fixed ids for the first eight so a host hard-codes nothing:

| ch | class | name | what it carries |
|---|---|---|---|
| 0 | control | link | keepalive, ack, key exchange, errors |
| 1 | audio | audio-tx | one 20 ms buffer, transmit side |
| 2 | audio | audio-rx | one 20 ms buffer, receive side |
| 3 | display | display | the newest dirty rectangle, only |
| 4 | tn | terminal | text pages, a shell |
| 5 | bulk | bulk | arbitrary payload, no deadline |
| 6 | control | capability | the description both ends must publish |
| 7 | bulk | firmware | a `.xfw` install |

`8..31` are negotiated at session start; a channel number is meaningless until both ends
have agreed what it is, which is why capability discovery is bidirectional (§4).

**The audio rule.** An AUDIO item whose deadline has passed is **dropped, not sent
late**. A late frame is a click in the ear; a dropped one is a 20 ms gap nobody hears.
This is the single most important sentence in the document, because it inverts the
intuition every buffered protocol has: for audio, the schedule's job is to throw work
away, on time.

**The bulk rule.** BULK gets one slot in every `bulk_share` (default 8) even when AUDIO is
saturating the link. Strict priority without this is a starvation machine: a 50 %-loaded
audio stream would mean a firmware image never finishes, and the progress bar would be
honest about nothing.

**The display rule.** A DISPLAY channel holds exactly one pending item — the newest.
Rendering 60 rectangles a second into a 115200-baud link is a losing game, and the answer
is not a bigger buffer, it is discarding frame 1 because frame 2 makes it wrong.

## 3. Transports, and the negotiation that is the whole point

| transport | wire | framing | duplex | where |
|---|---|---|---|---|
| `uart-*` | 1.2 k – 12 M baud, 15 steps | 8N1, 10 bit times/byte | half | every radio in this set |
| `usb-cdc` | 12 Mbit/s FS | USB bulk, 64 B packets | full | USB-C ports |
| `usb-cdc-hs` | 480 Mbit/s | USB bulk, 512 B | full | parts with a HS PHY |
| `gpio-sync` | 800 kbit/s | 2-wire clocked, 8 bits/byte | half | **USB-C D+/D− as GPIO** |
| `gpio-fast` | 64 Mbit/s | 2-wire via shift register / SPI | half | the same pins, hardware-clocked |
| `spi` | 192 Mbit/s | hardware SPI, 1 CS per peer | full | bench wiring |

**The GPIO transports are not a fallback.** They are the answer to "one radio connects to
another radio": the USB-C port on these radios exposes D+/D− as ordinary GPIO when it is
not enumerated, and a 2-wire clocked link over those two pins is 800 kbit/s bit-banged
and 64 Mbit/s from a shift register. That is 69x to 5,555x a 9600-baud UART, over a cable
the user already owns, with no host in the middle. `gpio-3wire` adds a frame line for
several radios on one link.

**Which parts can offer which.** The list is derived in `impl/krx/platform.py` from three
booleans and two numbers — has USB, has its USB-C data pins as GPIO, is high speed, clock,
RAM — and appears as the `links` column of `ABI.md` §6.2. No board is named in the
derivation, and the range it produces is the range this document has to work across:

| part | links | the interesting one |
|---|---|---|
| AP8048 (M3, 96 MHz) | 13 | `gpio-fast`, `spi`, `usb-cdc` |
| UV-K5 class (M0+, 16 KB RAM) | 11 | `gpio-sync` — two-pin radio-to-radio on the USB-C connector |
| 8-bit DMR (CK803) | 10 | no USB: UARTs plus `spi` |
| EM78P568-class (mask ROM, 1 KB) | 9 | **UART only**, and it still carries a RigWire link |

**Negotiation picks the highest goodput for the workload, not the highest baud.**
A 12 Mbaud half-duplex UART with a 50 Hz request/response pattern loses to an 8 Mbaud
full-duplex link, because every direction switch costs turnaround time and the schedule
knows it. `link.negotiate(mine, theirs, payload_bytes, requests_per_s)` returns the
winner and the sentence to show; refusing is a first-class answer, because two devices
whose only common transport is a 1200-baud UART should be told that *before* a 2 MB
transfer, not 90 minutes into it.

**And the CPU is part of negotiation.** A 12 Mbaud UART on an 8 MHz 8-bit core is
85 kB/s, CPU-bound, because the per-byte cost is a table CRC plus a copy plus a decode
(6 + 2 + 3 cycles) and 25 % of the core is the most a link may take. On a 96 MHz M3 the
same link is wire-bound at 1,019 kB/s. `link.sustained()` is the arithmetic, and the
spec quotes its answer rather than its intention:

| part | 115200 UART | 12 Mbaud UART | `usb-cdc` | `gpio-fast` |
|---|---|---|---|---|
| 8-bit, 8 MHz, 8 cycles/B | 11 kB/s (wire) | 85 kB/s (**cpu**) | 85 kB/s (**cpu**) | 85 kB/s (**cpu**) |
| Cortex-M3, 96 MHz | 11 kB/s (wire) | 1,019 kB/s (**cpu**) | 1,019 kB/s (**cpu**) | 1,019 kB/s (**cpu**) |

The lesson in that table is not "faster is better". It is that **above about 10 Mbaud the
CPU is the link**, and a protocol that does not say so sells a number the device cannot
deliver. Two consequences, both of them decided by group 38's first run:

- **Negotiation bounds the link by the slower CORE, not only by the wire.** A 921600-baud
  UART between a 1 MHz 8-bit part and a 96 MHz M3 is a **10.8 kB/s** link whatever the
  baud rate says, and a display or audio plan computed from the wire rate would be a
  fantasy. `peer_plan` reports `limit: "cpu"` in that case.
- **A codec that fits the wire and not the core is a stutter with a good excuse.** µ-law
  is the answer on the pair above (8,000 B/s of the 10,870 available), and PCM16 at
  16 kHz — which "fits" a 921600 UART by a factor of three — is the wrong answer by a
  factor of three the other way. `services.audio_fits` takes the CPU bound as an argument
  for exactly this reason.

The way past the CPU bound is not a bigger UART: it is DMA plus a CRC the hardware
computes (§6), after which the cost per byte is zero and the wire is the limit again. The way past it is not a bigger UART: it is DMA plus a CRC the hardware computes
(§6), after which the CPU cost per byte is zero and the wire is the limit again.

## 4. Both ends declare

Capability discovery was one-directional in v2 — a host asked, a device answered — which
meant a host that could not be described was a host that could not be trusted with TX.
v3 requires both ends to publish the same structure before any channel above 5 is
opened: transports, mtu, window, classes it can receive, codecs it can decode, whether it
can be an initiator, and its clock and RAM. A peer that cannot be described is a peer
that is not admitted.

## 5. The protocols this replaces

There is no per-board branch and there cannot be one. A platform's existing protocol is
replaced in exactly one of two ways, and the choice is a property of the *device*, not of
its model number:

- **native** — the firmware gains RigWire and the old protocol is deleted. Everything in
  §3 applies.
- **gateway** — the firmware cannot change (closed, mask-ROM, warranty). RigWire carries
  the old protocol as data on a tunnel channel, and the translator is a host or an
  intermediate radio. The old device gains framing, integrity, resumability, priorities
  and a peer model **without a byte of new firmware**, because all five live in the
  wrapper.

The tunnel is a table: sync bytes, length rule, checksum rule, chunk size, op width. The
same discipline as `BOARD.md` §6.2 — the device supplies numbers, the code supplies one
algorithm.

| protocol | sync | length | CRC | chunk | obfuscation | a 1.46 MB codeplug |
|---|---|---|---|---|---|---|
| `tk11` (AP8048) | `AB CD` … `DC BA` | 2, **LE**, counts the CRC | XMODEM, LE | 256 | XOR, 16 B, indexed from the length | 2.32x the stock rate at the same baud |
| `xmodem` | — | none in the frame | XMODEM | 128 | — | merge four blocks: 2.3 % → 0.4 % of header |
| `bare-2byte` | — | none | **none** | — | — | a gateway supplies both, which is a gain in itself |

The TK11 row is the dossier's, not a guess, and getting it wrong is how a gateway
corrupts a radio: every `0x100`-byte image whose length is big-endian, or whose type
field sits *outside* the count, is one byte off from the first chunk. `07-tk11-builds-swd-
and-protocol.md` recovers `AB CD <len:u16 LE> <payload> <crc16 LE> DC BA` with the
payload XOR'd by a 16-byte table indexed from the length field, type in `payload[0:2]`,
and a reach of `0x080000–0x0820FF` — settings and calibration only, **not** the code
bank (`-91` for anything outside). The obfuscation is a transport wrapper and
`SECURITY.md` says so; a gateway reproduces it bit for bit and gains nothing from it but
compatibility.

**One number that is not obvious, and it decides the tunnel's design.** The merge of four
XMODEM blocks saves 3.2 percentage points of framing; the merge of four TK11 frames saves
1.6 **and** costs a 1,064-byte reassembly buffer on a part with 1 KB of RAM. So the rule
is not "always merge": it is **merge when the vendor's overhead exceeds RigWire's**, which
is a comparison the table can make because both sides are numbers.

Measured: RadioFoundry wrote 1.46 MB in **309 s** over the stock cable — 4.7 kB/s, which
is **41 % of what a 115200 link physically allows**. The loss is not the baud rate; it is
an ack per block and no window. RigWire at the same baud, same cable, is 2.32x that, and
the number is a property of the schedule rather than of anybody's firmware.

## 6. Speed, honestly

Four things limit a link, in the order they bind on real hardware:

1. **the wire** — 11.5 kB/s at 115200, 1.2 MB/s at 12 Mbaud;
2. **the CPU** — 8 kHz–96 MHz times a 25 % budget over 11 cycles/byte (§3);
3. **the turnaround** — a half-duplex direction switch, 20 bits here;
4. **the schedule** — what is worth sending, which is where display and audio are won.

(1) and (2) are negotiated. (3) is in the goodput arithmetic. (4) is §7. The only one
that can be *removed* is (2), and only by hardware: DMA on the UART, the SPI peripheral's
own shift register, and a CRC engine where the part has one. On a part with none of those,
the CPU is the link and this document says so — which is the difference between a
standard and a brochure.

## 7. Services, and what each one costs

**Display.** A full 160x128 RGB565 frame is 40,960 B — 3.56 s at 115200, and 5 ms at
`gpio-fast` (195 fps). So the display channel carries **dirty rectangles**, and the
protocol's contribution is that a rectangle is cheap: 4 bytes of header, coalesced by
cheapest-merge until at most 8 remain, each merged rectangle costing only the pixels it
adds. On a 128x64 1-bit panel at 115200 a full frame is 0.09 s and dirty rectangles are
the whole game; on the GPIO link a full frame is 16 ms and the same code is a 60 fps
mirror.

| panel | full frame | at 115200 | at `gpio-fast` |
|---|---|---|---|
| 128x64 1-bit (UV-K5) | 1,024 B | 0.09 s | 11 fps ... 1,900 fps |
| 168x48 1-bit (UV-K5 segment) | 1,008 B | 0.09 s | 1,900 fps |
| 160x128 RGB565 (MD-380, TK11) | 40,960 B | 3.56 s | 195 fps |

**Audio.** The schedule sends one item per 20 ms. At 115200 the honest answer is µ-law
(8,000 B/s against 11,118 B/s in 160-byte items on a 115200 8N1 link, 39.8 dB measured in `AUDIO.md`) — PCM16 at 16 kHz needs 32 kB/s and does not
fit, and a protocol that pretends otherwise is how a user gets a stutter instead of a
message. On `gpio-fast`, PCM16 at 16 kHz fits with room to spare. `services.audio_fits`
returns the number rather than a verdict, including how much of a 20 ms budget the 6-byte
header consumes.

**Peer to peer.** Two radios, a cable, no host. Every programming protocol in scope
assumes a PC; M17 is radio-to-radio for voice over RF and not for data. A RigWire link is
symmetric — either end can initiate — so two radios exchange codeplugs, calibration
blocks and firmware directly, and the negotiation tells each what the other can decode
before anybody moves a byte. `services.peer_plan(a, b)` is that plan as data.

**Terminal and files.** A terminal page is TN class: no deadline, ordered, retried. A file
transfer is BULK with a block index and a persisted high-water mark, which is the
resumable transfer v2 asked for and did not have.

## 8. The security defect, unambiguously

**Location, verified in the tree:** `src/firmware/src/services/wire.rs:207`

```rust
.handle_auth_step(inp, py32_hal::delay::micros(), auth_out)?;
```

The path is `src/firmware/services/wire.rs`; `research/10-RIGWIRE-REVIEW.md` cites it as
`firmware/src/services/wire.rs`, the same file under a shorter prefix.

**The chain, read end to end in `src/kernel/src/wire/session.rs`:**

```rust
// step 0, line ~126: build the seed
let mut seed = [0u8; 16];
seed[..4].copy_from_slice(&self.session_epoch.to_le_bytes());   // host chooses
seed[4..8].copy_from_slice(&entropy.to_le_bytes());            // micros() uptime
if let Some(cn) = payload.get(1..9) { seed[8..16].copy_from_slice(cn); }  // host chooses

let tag = ascon_mac(&self.auth_key, &seed, b"RW2-SALT");
self.session_salt.copy_from_slice(&tag[..8]);

// step 1, line ~154
let nonce = self.build_chal_nonce();          // = session_salt || 0xFE || 0x00 || epoch[4] || seq[2]
self.session_key = ascon_mac(&self.auth_key, &nonce, b"RIGWIRE-V2-SESS");
```

So the session key is a **deterministic function of four inputs**:

| input | who chooses it |
|---|---|
| `auth_key` | fixed per device |
| `session_epoch` | **the host** |
| 8-byte client nonce | **the host** |
| `micros()` | device uptime, starting near zero at every boot |

**Three of the four are under the peer's control, and one restarts at zero on every boot.** There
is no fresh device-side randomness anywhere in the derivation.

**The consequence.** `begin_session` resets `expected_seq = 1` while the frame nonce
(`build_frame_nonce`) is built from `session_salt || dir || channel || epoch || seq`. If two
sessions produce the same `session_salt` — same epoch, same client nonce, similar uptime — then:

1. the same `session_key` is derived;
2. the frame nonce is identical for identical `(dir, channel, seq)`;
3. `seq` restarts at 1;
4. therefore **the same keystream encrypts two different plaintexts**.

That is textbook nonce reuse. Two ciphertexts XOR to the XOR of the plaintexts, and the
authentication tag becomes a forgery oracle. A rebooting radio has `micros()` near zero, so the
input space is small and predictable rather than merely repeatable.

**The fix, and the half of it that matters:**

```rust
seed[4..8]  = boot_counter as u32;              // persisted, monotonic
seed[8..16] = hardware_rng()?;                  // ERROR if unavailable
salt = ascon_mac(auth_key, device_uid[12] || seed, "RW2-SALT");
```

If the hardware RNG is unavailable, the radio **refuses to start an authenticated session**
rather than degrading to a counter. A counter-based fallback that "usually works" is how this
class of bug survives review — and it is exactly how the current code reached a release.

A cheap structural fix also removes a whole class: derive the **frame nonce from a per-frame
counter that never resets across sessions** (persisted, or combined with a stored high-water
mark), so an identical salt cannot produce an identical nonce even if the salt repeats.

## 9. Throughput on the stock wire, stated as a number

9600 baud, 8N1, is 960 bytes/s. A 2 MiB firmware image is:

| mode | time |
|---|---|
| **v3, one-way, no ACKs** | **37.5 min** |
| v2's framing (290 B records, a 16 B AEAD tag on each) | 40.5 min |
| with one ACK per frame | 81 min |
| with a 1200 baud fallback and one retry per 10 blocks | over 3 hours |

The difference between the first two rows is 3 minutes and it is not cleverness: v2 put a
**16-byte authenticated tag on every record**, which is 16 B of a 290-byte record — 5.5 %
of every frame spent re-proving something the session already proved on every byte it
carries. v3 authenticates the session (§8) and
puts a **2-byte CRC** on each frame, which is exactly what a CRC is for — detecting a
corrupted frame on a noisy wire — and leaves authenticity to the layer that can afford
it. A per-frame AEAD tag is the single most expensive mistake a link protocol makes, and
it is invisible until somebody times a firmware update.

Nothing in §1-§7 makes a 9600-baud link fast; §3 makes it *replaceable*, which is the
only honest answer. What the protocol must do is stop pretending otherwise:
What the protocol must do is stop pretending otherwise:

1. **Report an honest estimate before starting**, from `est_seconds` in BACKPLANE, and refuse to
   start if the estimate exceeds a user-set ceiling.
2. **Resumable by design.** An interrupted 81-minute transfer must resume, not restart. This
   requires a block index in the framing and a persisted high-water mark — which v2 does not
   have.
3. **Offer the alternative.** Most radios in scope have USB. A link that takes 81 minutes over
   UART should say so and point at the faster path rather than silently being slow.

### 9.1 Against kern's own v2, field by field

`impl/wire/kern.py` transcribes the v2 layout from `kern-src@97e5365` — 8 B header, 2 B
CRC, 16 B Ascon tag, COBS with a `0x00` delimiter, 264 B payload, a 32 B RX stage and a
296 B frame buffer. The comparison is a difference of two functions, not a claim. Two rows
matter more than the rest and **both go against v3**: plain bulk transfer, and RAM when a
node wants both a receive buffer and a transmit queue.

| property | kern v2 | RigWire v3 | winner |
|---|---|---|---|
| header | 8 B | **6 B** (8 B long form) | v3 |
| framing overhead measured, 264 B payload | 10 B (8 + 2 CRC + COBS's 2) | 8 B at 256 | v3, by 2 B |
| **one-way bytes for a 1.46 MB codeplug** | **1,515,310** | 1,494,356 | **v2**, by 1.4 % |
| the same, sealed | 1,603,806 | 1,494,356 | **v3**, by 7.3 % |
| a **2 B keepalive**, measured on the wire | **12 B** | **8 B** | v3, by 33 % — and keepalives are the traffic with no payload to amortise against |
| AEAD tag | 16 B on **every** frame (5.5 % of all traffic) | 0 on the frame; the session is authenticated once | v3, by 109,450 B on that codeplug (`kern.compare`) |
| receive buffering, one way | 32 B stage + 296 B buffer = **328 B static** | **263 B** for the same 255-byte MTU (198 B of it, 60 %, is v2's 264→296 rounding and its stage) | v3, by 65 B |
| the same with a 1-frame **transmit** queue | 328 B (v2 reuses `rx_buf` to send, which is why it needs the window) | 526 B | **v2** — and that is the price of a sender not borrowing the receiver's buffer |
| a node that only receives | 328 B | 263 B | v3 |
| a node that only sends | 328 B | one frame, no parser state | v3 |
| cost of a per-byte interrupt | in `WireEngine.poll`, 12 of 23 cycles/byte | same, and §6 says so | tie |
| negotiation | `transport_profile: u16`, **never read**; MTU clamped by a hard-coded `active_interface == 1` test in the firmware | goodput, CPU headroom, and a refusal | v3 |

**The RAM table has a row v2 wins too, and it is the interesting one.** v2 sends a
response by sealing it into `rx_buf` — the same 296-byte buffer the request was validated
in — so its 328 B covers both directions. v3 keeps the parser's state in the caller's
array and owns nothing, which makes a receive-only node 263 B and a send-only node 8 B, but
a node that wants a receive buffer *and* a queued transmit frame pays 526 B. That is 198 B
more, and it buys two things v2 cannot offer: a node that does not receive reserves no
receive buffer at all, and a transmit frame cannot be corrupted by the next request
arriving while it is being written. On a 1 KB part 198 B is 19 % of RAM and that trade is
worth arguing about; on a 16 KB part it is 1.2 % and it is not.

**The row v2 wins on framing is the other one.** On unsealed bulk data, v2's COBS costs a flat
two bytes and its 264-byte chunk beats v3's 255, so v2 moves a codeplug 1.4 % faster. v3
does not win by framing and must not claim to. It wins by *not putting an authenticated
tag on every frame*: 7.3 % on sealed traffic, which at 9600 baud is 2.8 minutes off a
firmware update. COBS itself is not the problem — this module first assumed COBS charges a
byte per zero and the probe's exhaustive check against a reference encoder disproved it.
A claim about somebody else's format has to be run.

**What v2 got right, and v3 changed nothing about.** The in-place design is correct: the
response is sealed into the same buffer the request was validated in, and `rx_buf` is
reused instead of allocating 296 B on the stack. That discipline is why v2 fits an M0+
with 16 KB of RAM at all, and v3's parser is designed to the same budget — it reads into
the caller's buffer and holds no staging copy.

### 9.2 Should kern be refactored, and if so what exactly

The question is not "is v3 nicer" — it is whether a rewrite buys something a patch cannot.
Measured against the tree, three changes do and the rest do not:

**Do these three, in this order, and they are not a rewrite.**

| # | change | files | why it pays | risk |
|---|---|---|---|---|
| 1 | **the salt derivation** (§8): a persisted boot counter and a hardware RNG, refusing to start without one | `session.rs` (~20 lines), one call in `firmware/services/wire.rs` | it is a **nonce-reuse keystream defect**, the only security bug in the tree | low; no wire change |
| 2 | **`transport_profile` becomes real**: negotiate MTU from the goodput table instead of `active_interface == 1` | `engine.rs` + `ops_core.rs` HELLO (~40 lines) | the field exists and nothing reads it; the hard-coded branch is why a 12 Mbaud UART is forever capped at a 208-byte payload | low; the field is already in the HELLO reply |
| 3 | **the AEAD tag moves to the session**: authenticate `begin_session`, seal the stream with a per-frame counter, leave a 2 B CRC per frame | `session.rs`, `engine.rs` | 16 B per frame × 5,531 frames = **109,450 B** on one codeplug (`kern.compare(auth=True)`), and 16 B of static RAM per buffer | **medium**: it changes what `FLAG_AUTH` means, so both ends must agree |

**Do not do these.** An 8-byte header → 6 is 2 B × 5,726 frames = 11 kB on a codeplug and
saves nothing on RAM; the parser rewrite is a correct design already in the right shape
(328 B to 263 B is 65 B, and on a 16 KB part that is 0.4 %); the 264 → 255 payload cap
would *lose* 2 B per frame. Two of those are what a rewrite would spend its budget on.

**The shape of the refactor, if it is one.** The three changes land in `session.rs` and
`engine.rs`, which are together 913 lines of the 2,711 in `src/kernel/src/wire`. Nothing
in `data_service.rs` (885 lines) changes, because it is above the layer being fixed, and
nothing in the 344-line `crypto/cobs.rs` changes, because COBS is fine. That is a **patch
of about 9 % of the module and 0 % of its surface area** — which is the answer to "should
we refactor kern": no, we should fix three things in it, and the reason v3 exists is to be
the version of the format those three fixes add up to.

**What would justify a rewrite.** One thing, and it is stated so it can be checked:
if the session-authenticated stream (§9.2 row 3) needs the frame format to change anyway —
a per-frame counter that does not fit in the 8-bit `seq`, or a tag that must cover
something the current layout cannot address — then the format changes and the patch
becomes a migration. Until somebody measures that, the patch is the work.

## 10. What the earlier audit found, and where each finding now lives

| # | finding | where it is now |
|---|---|---|
| 1 | short auth payloads accepted | reject anything below the AEAD tag length before verification — §8, still to apply |
| 2 | no rate limit on failed auth | per-peer backoff after N failures; a 9600-baud link is trivially brute-forced — §8, not built |
| 3 | capability discovery is one-directional | **closed**: §4 requires both ends to publish, and a peer that cannot be described is not admitted |
| 4 | replay window is 32 bits wide | fine for a radio, documented explicitly so nobody raises it without measuring — unchanged |
| 5 | no transport profile negotiation | **closed**: §3, `link.negotiate`, negotiated by goodput and by CPU headroom |

## 11. What is built, what is specified, and what is not

| item | state |
|---|---|
| frame, CRC, stream parser, resynchronisation | **built and tested** (`frame.py`, group 38) |
| 32 channels, 5 classes, schedule, audio drop-on-deadline | **built and tested** (`channels.py`, group 38) |
| transport catalogue, negotiation by goodput, CPU-bound arithmetic | **built and tested** (`link.py`, group 38) |
| vendor tunnelling, three real protocols, the 2.32x number | **built and tested** (`compat.py`, group 38) |
| display rectangles, coalescing, audio codec fit, peer plan | **built and tested** (`services.py`, group 38) |
| the salt defect (§8) | specified, **not applied** — the code is in kern and unmodified |
| rate limiting on failed auth (§10) | specified, not built |
| resumable transfer with a persisted high-water mark | specified (§7), not built |
| DMA + hardware CRC path that removes the CPU bound (§6) | specified, not built |
| a second implementation | **none.** Nothing here has been tested against a non-RigWire peer |

The last row is the one that matters for the word "standard". A format with one
implementation is a proposal. What makes the other eight rows credible is that they are
arithmetic that a second implementation can disagree with, and the conformance group is
written so that disagreement is a failure rather than an opinion.


## 12. DMA: what it buys, and the two regimes nobody separates

**§6 said 23 cycles per byte and twelve of them are interrupt.** That is a measurement of
a copying path, and it is the reason the ceiling looked like `clock / 23`. A part with a
DMA engine does not copy. This section states what changes, in the only form that is
checkable: three bounds, a crossover, and a table computed from `impl/wire/engine.py`.

### 12.1 Three bounds, and the one that is never binding

| bound | formula | at 96 MHz / APB 48 MHz |
|---|---|---|
| wire | `baud / 10` | 1,200,000 B/s at 12 Mbaud |
| bus | `(APB / cycles_per_beat) × 4` | **96,000,000 B/s** |
| cpu, copying | `clock / 23` | **4,173,913 B/s** |
| cpu, engine | `clock / 9` | **10,666,667 B/s** |

**The bus bound is two orders above the line and is in the table only to be dismissed.**
It is there because a spec that omits it invites the reader to believe the bus is the
problem; it is not, on any part in this set, at any rate in the catalog.

The engine removes **14** of the 23 cycles — `isr` 12 and `copy` 2 — and keeps **9**,
because the CRC still has to be computed over the buffer and the frame still has to be
decoded. An engine that did those would be one that never let the CPU see the bytes, which
is a definition of a link that cannot have a protocol on it. **9 is the floor** and it is
what every number below is divided by.

### 12.2 The crossover is 2.9 bytes, so the rule collapses

One descriptor costs 40 cycles (five register writes and a completion interrupt's
prologue, over-estimated on purpose). It saves 14 cycles per byte. The break-even is
**2.9 bytes of payload**:

> **Every frame with a payload at all uses the engine.**

There is no "DMA mode" in this protocol, because a mode bit cannot express a predicate
that depends on the payload of the frame in front of it — and because on this arithmetic
the predicate is constant. What a port implements is `use_engine(profile, payload)`: one
comparison, which is `True` for every legal frame on every part with an engine and
`False` on every part without one.

**This was wrong in the first draft, in the flattering direction.** The draft argued a
64-byte keepalive should *skip* DMA because "40 cycles to save 14 is a loss" — comparing a
per-descriptor cost against a per-*byte* saving, the classic way this arithmetic comes out
backwards. Group 42 asserts the crossover against the two cycle counts, so the prose cannot
drift from it again.

### 12.3 The two regimes, which is the whole answer to "blazing speeds"

DMA does two different things at two different line rates, and every document in this field
conflates them:

| regime | condition | what DMA buys | how to say it |
|---|---|---|---|
| **wire-bound** | `baud ≤ clock / 23 × 10` | **core headroom**, not throughput | "the link stops costing 28.7 % of the core and starts costing 11.2 %" |
| **cpu-bound** | `clock/23 × 10 < baud ≤ clock/9 × 10` | **2.56× throughput**, wire permitting | "the same wire now runs 2.56× faster" |
| **engine-bound** | above both | nothing: the engine is now the limit | "this part cannot run this link; negotiate down" |

At 96 MHz the copy crossover is **41.7 Mbaud** and the engine crossover is **106.7 Mbaud**.
That puts every UART in the catalog on the wire-bound side — 12 Mbaud is 3.5× below the
crossover — and puts the clocked-GPIO link at 64 Mbaud and USB high speed at 480 Mbaud on
the CPU-bound side, where the 2.56× is real. **So "blazing speeds via DMA" is true of the
fast transports and false of the UART**, and the spec says which is which instead of
claiming the multiplier everywhere.

### 12.4 The table, per part

Every part with an engine, on the fastest line `link.sustained` says it can actually run:

| part | clock | engines | transport | wire bound | copy bound | engine bound | core load, copying → engine |
|---|---|---|---|---|---|---|---|
| UV-K1 / UV-K5v3 / K10 Pro | 48 MHz | 5 | uart-3000000 | 300,000 | 2,086,957 | 300,000 | 14.4 % → 5.6 % |
| MD-380 / MD-UV380 / RT3S | 168 MHz | 16 | uart-12000000 | 1,200,000 | 7,304,348 | 1,200,000 | 16.4 % → 6.4 % |
| GD-77 / DM-1801 | 168 MHz | 16 | uart-12000000 | 1,200,000 | 7,304,348 | 1,200,000 | 16.4 % → 6.4 % |
| Module17 | 168 MHz | 16 | uart-12000000 | 1,200,000 | 7,304,348 | 1,200,000 | 16.4 % → 6.4 % |
| M17_3310 mainboard | 168 MHz | 16 | uart-12000000 | 1,200,000 | 7,304,348 | 1,200,000 | 16.4 % → 6.4 % |
| ESP32 handheld | 240 MHz | 8 | uart-12000000 | 1,200,000 | 10,434,783 | 1,200,000 | 11.5 % → 4.5 % |
| AP8048 (Cortex-M3) | 96 MHz | 8 | uart-6000000 | 600,000 | 4,173,913 | 600,000 | 14.4 % → 5.6 % |

Every row is wire-bound, and that is the finding rather than a disappointment: **the wire
was already the limit on every UART in the catalog, so DMA cannot be sold here as speed.
It is sold as the difference between a link that eats a sixth of a 168 MHz core and one
that eats a sixteenth of it** — and on a radio, those cycles are the DSP.

### 12.5 What kern does today, stated as a defect and not as a gap

kern **has** the engine and **has** the channels bound to the right peripheral:

- `src/mcu/py32f071/hal/src/dma.rs`, 228 lines, with `CH_USART1_TX = 5` commented
  *"gapless hardware serial/RigWire TX burst"* and `CH_USART1_RX = 6` *"256 B hardware
  circular serial/RigWire RX ring"*;
- a separate `hal/src/audio_dma.rs`, 230 lines, running `DMA1_Ch1`/`Ch7` in circular mode
  for baseband audio, which proves the driver works;
- `emu/src/soc.rs` models seven `DmaChRegs` and actually transfers on channel 5.

And the wire never calls any of it: `grep -rn dma` over `src/kernel/src/wire/` and
`src/firmware/src/services/wire.rs` returns **zero lines**. The service layer copies, byte
by byte, on a part where the engine is already bound to the same peripheral:

| line | rate | core consumed, copying | through kern's own engine | the gap |
|---|---|---|---|---|
| 115,200 baud | 11,520 B/s | 0.3 % | 0.1 % | 0.2 points |
| 921,600 baud | 92,160 B/s | 2.2 % | 0.9 % | 1.3 points |
| 12 Mbaud | 1,200,000 B/s | **28.7 %** | **11.2 %** | **17.5 points** |

At 12 Mbaud — a rate the tree's own catalog lists — kern spends more than a quarter of its
core on a link whose engine is configured and idle. That is the defect this section exists
to name, and it is a bigger number than any framing change in §9.

**One consequence for this spec, and it is not a compliment to us:** `image.rs:454` carries
`dma_burst_size: u8` in the 28-byte execution manifest. It is written as `0` in both
constructors (`image.rs:905`, `loader.rs:588`) and **read by nothing** — it is §8's
`transport_profile` defect a second time, in the same tree, in the same shape: a field that
promises a DMA path exists, holds a constant, and has no reader. `RIGWIRE` does not inherit
it. There is no `dma_burst_size` here, because burst size is a property of the part's
engine and a package cannot know it — `RUNTIME.md` §3's `Dma` op takes a buffer and a
length, and the profile decides how the engine is programmed.
