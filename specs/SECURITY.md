# SECURITY — keys, the key store, and the one place version checks actually get checked

**Status:** current. Implementation in [`impl/cairn/krnlib.py`](README.md) — a
byte-exact reader for kern's four key containers. Every number below is measured by
`./impl/run_tests.sh`, group 22, from `kern-src/keys/`.

**One sentence:** kern ships four `#[repr(C)]` key containers with no magic, no version, no
length, and — in `PackedPasscodeKey` — a verifier that is several bytes shorter than the
`u32` field it sits next to, which means the bytes that make the container trustworthy are not in
it.

---

## 1. The containers, as they are, measured

`src/firmware/src/security/keychain.rs` defines three; `calibration.rs` defines the fourth.

| container | fields | size | magic | version | length | checksum |
|---|---|---|---|---|---|---|
| `PackedDeviceKey` | `ident[4]`, `hardware_nonce[16]`, `device_signature[16]` | 36 | `ident` | no | no | no |
| `PackedPasscodeKey` | `ident[4]`, `flags`, `failed_attempts`, `passcode_len`, `max_tries`, `iterations u32`, `salt[16]`, `passcode_verifier[32]`, `mac[16]` | **76** | `ident` | no | no | `mac` |
| `PackedStorageKey` | `ident[4]`, `storage_nonce[16]`, `salt[16]`, `encrypted_mk[32]` | 68 | `ident` | no | no | no |
| `CalibSignature` | `ident[4]`, `version`, `_reserved[3]`, `hardware_serial u64`, `auth_tag[16]` | 32 | `ident` | **yes** | no | `auth_tag` |

Only one of the four carries a version byte. The ident is a fourcc (`"CLBS"`), which is a name and
not a version, and identically-named containers with different layouts are the exact defect this
whole set exists to prevent — it is what happened to `FNT1`.

`PackedDeviceKey` is 36 bytes with a `[u8; 4]` first field: `#[repr(C)]` puts the next `[u8; 16]`
at offset 4, so the file is **36 contiguous bytes with no padding**, and nothing in the header says
so. A reader has to know that a device key is 36 bytes and that a storage key is 68. That is a
struct's size leaking into a file format.

## 2. The passcode container is the one that matters

`PackedPasscodeKey` is an offline-attack target sitting in flash, and its layout deserves to be
read field by field:

```
 ident[4]            a fourcc, name only
 flags u8            what is in the file
 failed_attempts u8  how many tries are gone
 passcode_len u8     how long the passcode was
 max_tries u8        how many tries are allowed
 iterations u32      PBKDF rounds
 salt [16]
 passcode_verifier [32]
 mac [16]            76 bytes total (4+4+4+16+32+16: align 4, no padding)
```

**`passcode_len` is in the file.** The length of the secret is stored next to the secret's verifier,
in plaintext, unauthenticated. An attacker with flash access reads one byte and knows the search
space; a dictionary of 4-digit codes is 10,000 candidates and a 6-digit code is 1,000,000, and the
file says which before a single hash is computed. The verifier itself is 32 bytes, which is the
right size for a real KDF output and completely wasted if the input space is 10,000.

**`failed_attempts` is in the file.** The lockout counter is a byte the attacker can also write,
unless the write path is protected by the same flash the counter is in — and if it is, the counter
is not needed. A counter that lives in the same container as the thing it protects protects
nothing. It has to live in the KEK-protected region and be authenticated.

**`max_tries` and `iterations` are in the file and only `mac` covers them**, and the `mac` is
computed over the container by a key derived from what? Not stated in the struct. If it is derived
from the UID (as `CalibSignature` is), then the attacker who can read flash can also read the UID,
and the MAC is a checksum.

**`passcode_verifier` is 32 B, `salt` is 16 B, `mac` is 16 B — 64 of the record's 76 bytes are
cryptographic material.** The other 12 are `ident` (4), the four scalar bytes and `iterations` (4).
Measured with the actual struct: 76 bytes, `align_of == 4`, so there is no padding either. **12 of
76 bytes (16 %) describe the attack rather than resist it.**

## 3. What the standard says instead

```
 0  4  ident "KEY1"
 4  2  version
 6  2  record_count
 8  2  generation   bumped on every successful write; a reader takes the highest valid
10  1  kind         device | passcode | storage | calib
11  1  flags
12  2  record_len
14  2  crc16        over the directory + records
16  .. directory: (slot u8, offset u16, len u16) × record_count
   .. records, opaque to this header
   .. 0: the whole file is exactly as long as its directory says
```

Three rules, each answering a measured defect:

1. **No field describes its own security.** `passcode_len`, `failed_attempts` and `max_tries` are
   not in the file. The verifier is computed over a fixed-length padded input, so the length of
   the real secret is not information the file gives away, and the lockout counter lives in a
   separate authenticated slot whose generation a reader checks.
2. **Every record is authenticated by something outside itself.** The tag key is the device key
   from `KEY1` kind `device` (§5), not the UID and not a string literal. A tag that anyone with a
   debugger can recompute is a checksum wearing a tag's name.
3. **`generation` is a copy-on-write epoch, not a counter in the record.** A power loss during
   write leaves two records and the higher valid `generation` wins; a rollback attack has to beat
   the storage's own monotonic epoch, which is where the binding actually lives.

## 4. What is measurably right in kern and should be kept

- **`ct_eq_bytes`** (`calibration.rs:158`) compares in constant time with `diff |= a[i] ^ b[i]`.
  It is correct, and it is the kind of function that is usually written with `==`. Keep it.
- **Ascon-128** (`src/crypto/src/ascon.rs`) is the right choice for an M0+ with no AES
  accelerator, and `SecretBuf` keeps keys out of plain arrays.
- **`passcode_verifier` is 32 bytes, not 16.** That is a 256-bit output, not a truncated one, and
  it is the correct instinct; a 16-byte verifier with a 10,000-candidate search space is a 13-bit
  problem wearing a 128-bit hat.
- **`salt` is per-device, 16 bytes**, not a constant. Also correct.

## 5. The key store, and the one thing it must guarantee

`PackedDeviceKey` holds `hardware_nonce[16]` and `device_signature[16]` — a per-device pair. What
the set requires of `KEY1` kind `device` is only this: **one record per device, written once, never
rewritten, and the root of every other MAC on the radio.** A key that can be re-derived is not a
key; a key that can be replaced is a key an attacker replaces. `generation` on the device slot is
fixed at write time and a mismatch means the radio is not the radio the file was made for.

## 6. The release trust store, which is the other half

`keys/trusted-keys.json` is the *release* trust anchor — LMS-Ascon signatures over firmware images,
read by `tools/kfw.py:1460` and `tools/builder.py:475`, with channels `stable,beta,nightly`. It is
JSON with a `schema: 1` field and, in this checkout, **`"keys": []`**.

An empty trust ring is the correct default — refuse everything until a user adds a key — and it is
worth stating explicitly because the alternative (a vendor key baked in) is how a radio ends up
unable to run community firmware. The set's requirement is only that the trust store is *versioned
by content*, not by a filename: `schema: 1` is a version field in a file whose extension says
nothing, which is the rule this set enforces everywhere else and it happens to be followed here.

What is missing is a signature over the *list*: replacing the JSON file with one containing an
attacker's key requires only write access to the SD card, and there is nothing in the file that the
bootloader can check without already trusting something in it. That is not an argument for a
different design — it is why the release image is signed by a key from this file and the file
itself must be provisioned out of band.

## 7. Not done

No reference implementation of Ascon-128 yet — `impl/cairn/krnlib.py` reads the containers, it does
not compute or verify their MACs, because the MAC's key derivation is not fully stated in kern and
guessing it would be exactly the kind of assertion this set forbids. The measured CPU cost of
Ascon-128 on M0+ is **cited** from `src/crypto/src/ascon.rs`'s own numbers, not measured here.
What is needed next: `KEY1` written, `ascon.py` with a NIST test vector, and a rule that the
passcode KDF's iteration count is a *constant chosen by the firmware*, never a file field.
