# `impl/krx` — a second implementation of `specs/ABI.md`

Two jobs:

1. **Read the pre-container format that is in the field, and write the one the
   spec now states.** If the spec cannot be implemented from its own text, that
   is the finding; this directory is where it shows up first.
2. **Produce every number in `specs/ABI.md`.** `python3 probe.py` prints them,
   `python3 probe.py --json` emits the same as data, and `impl/run_tests.sh`
   group 31 asserts them.

| file | what it is |
|---|---|
| `container.py` | the format: the v1 walk, the 64-byte header, the 12-byte entry, the reader's ordered rules, `diagnose`, the metadata blob, `verify`, `pack_v2` (migration) |
| `dispatch.py` | the ABI: 14 domains, 37 dense opcodes, 7 `Sig` profiles, 32 capability bits, per-op scheduler flags |
| `metapkg.py` | metadata as typed atoms: 64 keys in 4 planes, 10 types, the OPTIONAL/VENDOR flags, the TLV bridge, the flat-twin cross-check |
| `transport.py` | metadata in, a fetch plan out: the derived 32-byte break-even gap, coalescing, pinning, a load-time deadline refusal |
| `runtime.py` | what a package *is*: ten runtime roles, the 8-byte startup record, 5-byte interface records, and admission (order + four refusals) |
| `scenarios.py` | twelve real package kinds — daemons, drivers, services, a supervisor, a hook extension, an installer — built, read and ordered as one system |
| `dma.py` | what a transfer costs and what the metadata saves: coalescing, bounce buffers, alignment |
| `fleet.py` | the outreach tracker reduced to four open families and two MCUs |
| `seal.py` | Ascon-128-MAC and the seal construction, with the forgery and freshness probes |
| `platform.py` | ten platforms reduced to the eight numbers a loader needs, and the class derivation from two of them |
| `probe.py` | the measurements; prints and returns them (28 probes, including 17b–17f) |
| `field/demo.krx` | a real package built by **kern's** `tools/pack_krx.py` |
| `field/settings.krx` | the same builder with 21 declared settings — a 1,004 B header the kernel refuses |

Nothing here imports kern's source. `field/` exists so that claims about the
field format are made against artifacts instead of against a reconstruction.

## Regenerating `field/`

From a checkout of `qshosfw/farad`:

```sh
python3 -c "open('/tmp/payload.bin','wb').write(bytes(range(256))*8)"
python3 tools/pack_krx.py field/demo.krx --name Demo --runtime paged --type app \
    --payload /tmp/payload.bin --caps "RADIO_RX|STORAGE_READ" --sign

S=""; for i in $(seq 0 19); do S="$S --setting $i:range:1:0:9:1:label_setting_number_$i"; done
python3 tools/pack_krx.py field/settings.krx --name Big --runtime paged \
    --payload /tmp/payload.bin $S \
    --setting "20:choice:0:0:2:1:choice_label:OPTION_ONE_LONG_NAME|OPTION_TWO_LONG_NAME"
```

`probe.py` skips the cross-check cleanly if `field/` is empty, so the suite runs
without a kern checkout.

## What the probes established

Each of these is asserted in group 31, so a change that makes one false turns the
suite red:

- a v1 header may end in bytes no section describes (the string pool: 8 B in
  `demo.krx`, 428 B in `settings.krx`), and `header_len` is their only bound;
- `section_count` is written and never read: 0, 1, 3, 9 and 255 are all accepted;
- `header_crc32` does not cover the preamble, and the CRC is stored inside the
  preamble it does not cover — so `link_base` is unprotected;
- the payload check is `!is_paged && crc != 0`, so a paged package and a package
  with an empty payload are never verified: **0 of 56** payload flips caught;
- the seal is a MAC with a 16-byte key that is in the binary, over a header field
  and not over the bytes, with no generation, expiry or key id — a patched **paged**
  payload verifies against its original seal;
- the seal and the loader disagree about which execution profile is in force on a
  real package (`0x13` signed, `0x00` stored);
- `pack_krx.py` emits headers the kernel refuses (1,004 B against a 768 B limit);
- a package cut in half is accepted by a v1 loader and refused by v2;
- the same 300 KiB of code costs **1** transaction to start on eight platforms and
  **1,201** on the UV-K1's SPI part — which is why `P1` exists in the format.
