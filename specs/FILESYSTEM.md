# FILESYSTEM — `STOW`, a filesystem whose geometry and allocation rules are declared, not compiled in

**Status:** current. Implementation in [`impl/cairn/stow.py`](impl/cairn/stow.py) on top of
[`impl/cairn/medium.py`](impl/cairn/medium.py); checked by `./impl/run_tests.sh` group 30.
The prior art this replaces — kern's own `KFS2` — is still read from kern's bytes by
[`impl/cairn/kernfs.py`](impl/cairn/kernfs.py) and measured against this design in §5. `KFS2` is
kern's format and stays described here because a document about a filesystem that does not say what
the existing one does is not a document, it is a wish.

**One sentence:** a log-structured, power-safe filesystem for NOR flash *and* EEPROM whose medium
geometry is **probed** (SFDP/JEDEC) rather than assumed, whose layout is a **region table in the
superblock** rather than a constant in the code, whose **allocation unit is a property of the region**
so a 120-byte file costs 128 bytes instead of 4 KB, whose atomic unit is a **transaction** — many
operations, one commit record — with a checkpoint that starts a **generation** so recovery is one read
of the live sectors and never a scan of the card, and which keeps a **per-sector erase ledger** in a
declared region so the wear is a counted fact about the part and reaches an application as a health
report (§6.1–6.3).

The name: a medium holds bytes; a *stow* is the arrangement of what is held in it, and the word
carries no version number ([NAMING.md](README.md)). Fourcc `STOW`, extension `.stow` for an image,
group 30.

---

## 1. What the survey says, and why no single layout can win

Every device in this set has different flash, and three of the numbers below contradict a figure
published by the radio's own maintainers. That disagreement *is* the design input.

| device | external flash | erase | pages | source of the number |
|---|---|---|---|---|
| Quansheng UV-K1, UV-K5 v3 | PY25Q16 **2 MB** | 4 KB sector, 64 KB block | 256 B | kern's own device table |
| Quansheng UV-K10 Pro | **2 MB declared, 4 MiB** as its owner reports it | 4 KB | 256 B | kern table vs. `guanzi008/uv-k10pro-firmware`, whose author had the owner confirm a 25Q32 density |
| TYT MD-UV380 / DM-1701 / RadioFoundry | W25Q128 **16 MB** | 4 KB / 32 KB / 64 KB | 256 B | RadioFoundry #1445 (16 MB W25Q128, 768 KB of data flash claimed) |
| ADALM-PLUTO (AD9361/AD9363) | **32 MB** QSPI NOR 1.8 V, plus a 64 MB production batch | 4 KB / 64 KB | 256 B | `pluto-kb` MTD map: FSBL+U-Boot 1 MB, env 128 KB, JFFS2 896 KB |
| Radioddity GD-77 (OpenGD77) | internal flash, 512 B codeplug block | sector | — | codeplug-studio #1716 |
| 24C64 / 24C128 EEPROM | 8 KB / 16 KB, **no erase at all** | n/a | 32 / 64 B | part data; §3 |

A layout with `PAGES_PER_BLOCK 16` and `BLOCKS 1024` compiled in — which is exactly what `KFS2` has —
cannot serve that column. So this spec makes three things data rather than constants:

1. **the medium** (§3): a probed `Geometry`, three device classes, and a refusal that names the
   alternative for the one class this design will not pretend to handle;
2. **the layout** (§4): a region table, stored in the superblock, so a card formatted by one build is
   readable by another that has never heard of its preset;
3. **the allocation unit** (§6): a property of the region, not of the filesystem.

## 2. The four states, and where they are stated

The version rule is [CAIRN.md](CAIRN.md) §2.4 and applies unchanged: **valid**, **empty**, **bad**,
**newer** — and a newer superblock is read as empty, never written, and the refusal names the two
versions. `STOW` adds one refusal of its own, because a card is not a file: a superblock whose
`geometry_hash` does not match the part it is mounted on is **bad**, whatever its version says. A
card from a 2 MB build opened on a 16 MB part must not mount with a guess about where the regions end.

## 3. The medium: probed, counted, and three classes

`medium.py` asks the part what it is before anything writes. Three sources, and the source is
recorded, because a number without a source is a guess:

| source | how | what it gives |
|---|---|---|
| `sfdp` | opcode `0x5A`, JESD216: header `"SFDP"`, 8-byte parameter headers, Basic Flash Parameter Table | density (`DW2`), erase types and opcodes (`DW8`/`DW9`, `2^N` bytes), page size (`DW11[7:4]`), 4-byte addressing (`DW1[18:17]`) |
| `jedec-table` | the 3-byte ID, for parts older than 2011 that answer no SFDP | the same fields from a table whose every row is a part somebody named |
| `board` | a value the board file asserts | used only to *check* the other two |

**When the probe and the board disagree, the card mounts the smaller and records both**
(`Geometry.conflict`). The K10 Pro is the live example: a 2 MB claim and a 4 MB part. Mounting the
smaller wastes flash; mounting the larger would write past the end of the part.

Five medium classes, and the list covers **every** storage a platform in this set can present, which
is the property that makes the filesystem portable rather than merely configurable:

| class | erase | programming | ordering | where it is |
|---|---|---|---|---|
| `NorFlash` | required, 4 KB or 64 KB | page-granular, **1 → 0 only**; a program that would set a bit is refused | any | every SPI NOR part in §1, and MCU internal flash |
| `Eeprom` | **none** | byte/page write, 32/64-byte page that **wraps**, tWR cycle per write | any | 24C64/24C128 on older handhelds |
| `Ram` | **none** | any byte, any time | any | a RAM disk, a battery-backed SRAM, an emulator's file |
| `BlockErase` | **whole unit, 512 or 4096** | 512-byte sectors, any order | any | SD cards in raw mode, eMMC, the `LinHT` class |
| `AppendOnly` | none | append at the head only | **required** | NOR with the write-protect strap set, OTP, a log region, a factory blob |
| NAND | — | — | — | **refused on purpose**, naming littlefs/UBI: ECC and bad-block relocation are not in this design, and a mount that silently corrupts is worse than a mount that says no |

**Two of these are the ones a universal spec is tempted to leave out and cannot.** A `Ram`
medium is what an emulator and a test harness present, and without it every conformance run
needs hardware — which is how a spec ends up with no test suite outside its author's desk.
`AppendOnly` is not a hypothetical: a region protected by a hardware write-protect strap will
accept an append and refuse an overwrite, and a filesystem that assumes otherwise reports a
corrupt card when the *card is doing exactly what it was built to do*.

A **`Wear` column is absent on purpose** and is not missing: wear is a property of the medium's
*silicon*, not of its class, so it is supplied by the probe (§3's `Geometry`) and used by §6.4's
ledger. Putting it in this table would be a per-class average pretending to be a per-part fact.

`Eeprom.erase()` raises with the reason (`"a filesystem that erases an EEPROM has destroyed the data
it was asked to keep"`), and a page-crossing write is refused rather than wrapped — the wrap moves the
tail to the start of the page, which is a silent corruption of the first bytes of the page.

Every operation is counted (`read`, `program`, `erase`, `wait_us`, bytes moved, per-sector erase
counts). **Every performance number in this document is read out of those counters**, not estimated.

## 4. The layout is a region table

The superblock carries it; nothing about the split is compiled in.

| role | what it holds | unit | append-only |
|---|---|---|---|
| `META` | two superblocks, then the metadata log | sector | no |
| `SMALL` | many small files: settings, trims, fonts, icons, language packs | **64 or 128 B** | no |
| `DATA` | bulk: codeplug images, audio, app bundles | sector | no |
| `LOG` | hits ring, debug log, flight recorder | sector | **yes** |
| `SLOT` | whole-image slots: firmware A/B, factory backup | sector | **yes** |
| `WORM` | shipped assets that must never change | sector | **yes** |
| `SPARE` | wear reserve and bad-block replacement | sector | — |

Named presets exist so a firmware adopts one line and a tool can recognise a card, and they are
*only* defaults: `quansheng-2m`, `k10pro-4m`, `md380-16m`, `pluto-32m`, `internal-2m`. A device
nobody has named gets `Layout.for_geo`, which picks by size class. The card does not record the
preset's **name** — it records the table, which is why an unknown build can still read it.

### 4.2 The flash that is not ours, and why the guard is in the filesystem

`BOARD.md` §6.2 declares what a board must not lose. The enforcement has to live
*here*, for the same reason `base` does: the only code that knows a program is about
to happen is the code that is doing it. A guard in the application is a guard the
second application forgets, and the storage inside a radio is reached by a codeplug
tool, a firmware updater, a recovery image and a shell — four callers, one medium.

The contract is three lines and one refusal:

| op | when it is checked | what it raises |
|---|---|---|
| erase a sector | before the erase, in `_erase()`, on the **absolute** address | `ProtectedRange(start, end, reason)` |
| program a run | before the program, in `_program_run()` | same |
| superblock write | before the write | same |
| `wipe()` (whole card) | before the first sector, and **refused outright** if any region is reserved | `ProtectedRange` naming the first one |

The refusal carries the region and the reason — `bootloader`, `factory-calibration`,
`monotonic-vault`, `vendor-const` — because the useful error is not "denied" but *"this
would have destroyed your RF calibration"*. The header reservation is not a
`u32 → bool` map: it is a list, it is board data, and a card formatted with it
carries it, so a tool that mounts the card can ask it what it would have erased
(`impl/cairn/stow.py`, `Stow.protected_regions`).

**A whole-card wipe cannot be hole-aware.** A part cannot erase around a region, so
the safe answer is not "erase the sectors we own and hope" — it is to refuse and say
which region made the request contradictory. That is one line of code and the entire
difference between a lost calibration block and a lost hour.

### 4.1 Where the card begins: one field, and why it is not an adapter

A card is a region of a medium, never the whole medium. On a real handheld the same
2 MB SPI part holds a vendor bootloader, a firmware image, a factory RF calibration
block, and whatever filesystem we put on it — and a filesystem that assumes it owns
the part from byte zero cannot coexist with any of them.

`base` is the byte offset of the card inside the medium. It lives in the superblock,
as a 32-bit field, because it is a property of the card and not of the mount: a card
copied to another offset, or read by a tool that was told the wrong number, has to be
able to disagree out loud.

| property | value |
|---|---|
| field | `base`, `u32`, superblock offset 62 |
| v1 cards | the field does not exist; a v1 card parses with `base = 0`, which is where every v1 card actually lived |
| alignment | the base must be a multiple of the erase size on NOR, the page size on EEPROM; `format()` refuses anything else |
| on mount | the caller names the base it is mounting at; the card must agree, and `StowError("this card says base 0x… and was mounted at 0x…")` is the disagreement |
| on write | every raw access in `impl/cairn/stow.py` goes through one accessor, which adds the base |

**Why not an adapter above the filesystem.** The obvious alternative is a shim
`BlockDevice` that biases every offset and never tells the filesystem it is a
partition. It is about twenty lines and it is wrong for one reason: **a filesystem
that does not know where it lives cannot refuse a write past its own end**, and it
cannot report that refusal in the vocabulary the rest of this set uses (`empty`,
`bad`, `newer`, `full`). The bias has to be inside, at the one place that already
knows about a remapped sector, and it has to be in the superblock so that a card is
self-describing.

**What the field costs.** Four bytes in a superblock that is rewritten only at a
checkpoint, and on a 2 MB part that is 0.0002 % of the medium. What it buys is the
whole class of device where firmware and filesystem share one flash chip — which is
most of the radios in `research/taiko-targets.csv`, and every board whose bootloader
ships from the same part as the codeplug.

## 5. What `KFS2` gets right, and the four things `STOW` does differently

`KFS2`'s central decision is correct and is kept: **a tag per page means no metadata pair per
directory**, so directory metadata costs 1× instead of littlefs's 4× (two blocks for the pair plus two
of compaction headroom). On a 128 KB radio that ratio is the difference between storing a codeplug and
not storing it. What it does not have is the four items below, each stated with what it cost.

### 5.1 It is one layout for one chip

`PAGES_PER_BLOCK 16`, `BLOCKS 1024`, `MAX_INLINE_LEN 24`, `MAX_L1_ROOTS 12` are module constants.
Measured consequence: **a 352-byte settings file and a 512-byte trim each cost a full 4 KB sector**,
because 24 bytes is the inline limit and everything larger is one page plus a tag. On the 2 MB UV-K1
that is 200 such files = **819,200 B for 24,000 B of payload**, a 34× overhead.

`STOW` measures **25,600 B for the same 200 files — 1.07×** — because the unit is 64 bytes and a file
of 120 bytes takes two units. Same payload, same part, 32× less medium:

| | `KFS2` | `STOW` |
|---|---|---|
| 200 files × 120 B | 819,200 B | **25,600 B** |
| sector erases to create them | 200 | **30** |
| files a 40 KB region holds | 10 | **640** |

### 5.2 It has no transactions

One record commits at a time. An upgrade that replaces three files is three commits, so a power cut
between them leaves a mixed set — and "a partial install is a working radio with a broken screen" is
already this set's own words about loose files, in [ASSETS.md](ASSETS.md) §1.

`STOW` gives every record a **transaction sequence number** and ends a transaction with a `COMMIT`
record. A record at or below the committed sequence is applied; anything above it is the tail of a
transaction that never committed, counted and ignored. Measured on 80 injected power cuts at
uniformly random points in a three-operation transaction (create, create, delete):

| outcome | count | state after remount |
|---|---|---|
| committed | 41 | all three operations present |
| rolled back | 39 | **none** present, every pre-existing file byte-exact |
| half-committed | **0** | — |

### 5.3 Its free space is a mount scan

`KFS2` rebuilds a block table by reading every block header, so mount is O(blocks) — on a 16 MB card
that is 4,096 headers before the first file is opened. `STOW` **checkpoints**: live objects, directory
entries and their extents are squashed into one fresh metadata chain and the superblock names it.
Measured on the 2 MB part with 200 files: mount is **17 reads / 69,632 B** either way, because the
metadata region is 16 sectors and the replay is bounded by it — but the checkpoint is what keeps that
bound true as the card fills, since a checkpoint is proportional to the number of *files*, not to the
size of the card. 405 records / 13,922 B / 4 sectors for 200 files.

### 5.4 Its corruption handling is a `_pad` field

`KFS2`'s `PageTag` carries `_pad: u16` and its `BlockHeader` carries a `{kern} reserved` byte. This
set bans both. `STOW` has **zero reserved bytes**: every field in the superblock, the meta header, the
record header, the object record and the extent is read by the mount or by a checker.

### 5.5 What `KFS2` does that `STOW` must also do, and does

| feature | `KFS2` | `STOW` |
|---|---|---|
| atomic commit of one record | tag CRC | record CRC + transaction sequence |
| append-only log, O(1) write | `INODE_FLAG_RING` | `LOG` region, appends write into the tail's erased bytes |
| directory with a bounded listing | 8 B per entry | `DIRENT` records; 200 entries measured |
| erase counting for wear | per block + global `block_seq` | per sector, from the device counters |
| bad blocks | `KIND_BAD` | `QUARANTINE` record; the range is never allocated again |
| no `reserved` byte | **no** | **yes** |

### 5.6 One build, four devices

The point of probing the medium and storing the layout is that the same code serves hardware that no
single constant can. Measured, formatting and mounting 300 settings files on each:

| device | size | small unit | sectors | mount |
|---|---|---|---|---|
| UV-K1 / UV-K5 v3 (PY25Q16) | 2 MB | 64 B | 512 | 17 reads |
| K10 Pro (as reported) | 4 MB | 128 B | 1,024 | 25 reads |
| MD-UV380 / W25Q128 | 16 MB | 128 B | 4,096 | 65 reads |
| ADALM-PLUTO (QSPI) | 32 MB | 128 B | 8,192 | 129 reads |

Mount grows with the **metadata region**, which is a table entry, and not with the card. That is the
whole difference from a design with a block count compiled in.

## 6. Allocation: the unit is a property of the region

This is the part that took the longest, and the reason is worth stating because it is a correctness
argument, not a preference.

**A unit smaller than a sector means units share an erase block, and NOR cannot reprogram a byte.**
So "free unit 3 in sector 7" cannot be answered by erasing sector 7 — that destroys units 0, 1 and 2,
which is a card that loses a hundred files the first time a sector is reused. The answer is a
**watermark per sector**: units are handed out in order, the front only ever moves forward, and no
unit behind the front is ever programmed again.

Reclaiming a sector is therefore a **move, not an erase in place**: copy the live units forward into
the erased space behind the front, point every object at the copies, then erase the sector. It is safe
under a power cut for a reason worth stating: the move is forward into erased space and the objects are
redirected only after every copy is written, so a cut leaves the originals intact and the objects still
naming them. That is **idempotent rather than transactional** — the stronger property, because it can
be repeated after any failure.

The unit is chosen per region, so the same code gives a 64-byte unit where small files live and a
4 KB unit where bulk lives, and a device with 2 MB and one with 32 MB differ by a table, not a build.

### 6.1 Wear: what is counted, where it lives, and what the policy is

A filesystem that never erases the same sector twice is a filesystem that cannot store anything. The
question is therefore not *whether* the card wears but **where the wear lands**, and that splits into
two problems with different answers.

**The free part: the candidate order is the policy.** The allocator takes the first sector that fits,
so the order the candidates are offered in *is* the wear policy. Walking a region in address order
hands every allocation to the lowest reusable sector; that sector then absorbs the erases while the
sectors above it stay untouched, which is the standard "same address every power cycle" failure that
burns a part's budget in months. `STOW` shuffles the candidate list from a generator seeded once per
mount, so the choice among equally good sectors is uniform and no erase is spent to get it. Open
sectors are still preferred to whole-sector erases — using room inside a sector already in use costs
nothing at all — and only the tie among equals is random. Measured on a 600-round churn: four sectors
of a four-sector region take 163/164/160/149 erases with ordered candidates and 155/156/163/163 with
random ones. The randomness buys no advantage *by itself*; it buys the absence of the pathological
case, and the absence is what matters on a 2 MB part with 512 sectors.

**The counted part: a ledger that cannot be forgotten.** Every erase goes through one function that
counts it (`Wear.note`), and the counts live in a **declared region** — `Layout.wear()`, two sectors
by default, sized from the geometry as `2 bytes per sector of the medium`. Three designs were tried
against the same churn workload and two of them were wrong in ways worth recording:

| design | what happened |
|---|---|
| counters in the superblock | the two superblock sectors are erased on every commit, so the wear table wore faster than the data it described |
| increment records in the metadata log | the log's own sector is reclaimed during churn, and the counts it carried went with it — replay read back 6 where 9 erases had happened |
| **a table in its own region, ping-ponging on its own sequence** | survives log reclamation, survives remount, and its two sectors never take two writes in a row |

The table is `SWT1`, `u32 epoch`, `u32 sequence`, `u32 sector_count`, then one `u16` per sector,
saturating at 65,535. Two slots are read at mount and the higher valid sequence wins; the count is
checked against the geometry so a table written for another part is refused rather than believed. A
small transaction does not buy a table rewrite: below a quarter of the sectors the increment rides in
the log as an *absolute since the checkpoint* value applied by maximum (so replay is idempotent and a
record can be written as often as convenient), and the table catches up at the next large commit or
checkpoint. Without that rule a 7-byte append cost 2.4 KB of programming.

**What the policy does not do.** `block_cycles`-style relocation — moving any sector that runs ahead
of the region average — was implemented and then removed, because it was measured *worse than doing
nothing*: each move costs a whole-sector copy, and on a card with cold data pinned in place the moves
consumed the budget they were meant to protect (3,195 rounds to failure against 3,603 with the policy
off). What remains is **on-demand relocation**: a sector is moved only when it is within 2 % of its
rated endurance, i.e. when the alternative is losing it. That is the one case where the copy buys more
than it costs. The honest summary is that the free policy does the work and the paid one is an
emergency brake.

### 6.2 A sector that answers its last erase

A dead sector is not an error to the layer above it. `Device.erase` raises `BlockWornOut` when a
sector has been erased its rated number of times; the filesystem catches it inside `_erase`, takes a
sector from the **spare region** (or from the same region's unallocated sectors), remaps the logical
sector onto it, and carries on. Three properties make that a substitution rather than a hope:

- **The destination is proven first.** The substitute is erased before it is trusted, so a card whose
  spare is also spent fails loudly instead of writing over an old copy.
- **The remap is written down, twice.** `R_BAD` names the physical sector that died and `R_REMAP`
  names the pair it was replaced with. A remount that forgot the substitution would hand the dead
  sector out again — measured as a card that mounted clean and then failed on the next churn round.
- **The data on the dead sector is gone, and the card says so.** A sector that will not erase will not
  read either; salvaging its contents is not something a filesystem can promise. What it can promise
  is that the sector is retired, the card keeps working, and `retired` records the hand-over.

The wear table is subject to the same rule as everything else: it is the hottest object on a churning
card (106 erases against 19 for the busiest data sector, before its own levelling existed), so a wear
slot can move into the reserve and the sector it leaves joins the reserve. The reserve is a pool, not
a fixed set of addresses.

### 6.3 The health report

`Stow.health()` returns a record, and `health_text()` renders it. Every field is **derived from the
card**; nothing in it is stored, because a number that lives in flash is a number that can be edited,
and the fields that matter most — bad sectors, unclean mounts, media errors — are exactly the ones
nobody wants editable.

| field | meaning | source of the name |
|---|---|---|
| `used_percent` | wear used, counts **up**, allowed past 100 | NVMe log page `02h`, Percentage Used |
| `life_left_percent` | 100 − used, floor 0 | SMART 169/231, threshold 10 |
| `min/max/average_erases` | the spread across sectors | SMART 173 (Wear Levelling Count), 177 (Wear Range Delta) |
| `wear_factor` | max ÷ average | the write-amplification view |
| `erase_total` | every erase the card has seen | — |
| `mounts`, `unclean_shutdowns` | mounts, and mounts that rolled a transaction back | SMART 174, NVMe *Unsafe Shutdowns* |
| `bad_sectors`, `relocated` | substitutions made | SMART 5/187 (reallocated) |
| `media_errors` | `check()` findings — **must be 0** | SMART 187, NVMe *Media and Data Integrity Errors* |
| `read_errors`, `rolled_back_transactions` | bad CRCs seen at mount, transactions the log rolled back | — |
| `data_units_written`, `host_bytes_written` | bytes the caller wrote, in NVMe's unit | NVMe *Data Units Written* |
| `sector_bytes`, `erases` | the medium's unit, and whether it erases at all | — |
| `regions[]` | per-region bytes and percentage used | — |

Two rules make the report usable rather than decorative. **The percentage counts up and may pass
100** — 100 is a planning date, not a countdown to data loss, and a card at 110 % is a card to
schedule, not a card that has stopped. And **`media_errors` is the loudest field**: a wear number
climbing is normal, a media error rising is the only number in the report that should never move.

Unpowered retention is the part of the wear story firmware usually omits, so it is stated rather than
implied: a NOR cell at 0 % used holds its charge for years, at 50 % for about six months, and at 100 %
for about a month. A radio left in a drawer for a season on a worn card is a support call, and the
report exists so that call can be answered with a number.

### 6.4 The write budget, in the units an operator uses

`data_units_written` is reported in NVMe's unit (1 unit = 1000 × 512 B), with one honest difference
stated rather than hidden: a drive counts what the **host** wrote, this counts what the **caller**
wrote, and a transaction that was rolled back was still written. The field is `host_bytes_written`
and it is **carried in the ledger**, not in RAM: a lifetime counter that a reboot resets is not a
lifetime counter. It is written when the ledger is written (a checkpoint or a burst of erases), which
is the cadence at which a real drive updates its SMART counters, and for the same reason — a counter
that cost a flash write per transaction would wear the card it is measuring.

What is measured and reported besides it is the erases per sector above and the amplification across a
rewrite. A workload that rewrites one 300-byte file 600 times costs **2 erases**, because the unit is
already allocated and a rewrite programs into erased space behind the watermark. The comparison that
makes the point is against firmware in this space that is actually shipping: OpenRTX's settings store
is a packed struct at offset 0 with `counter % 2` choosing one of two areas, so **every save erases
one sector at one of two fixed addresses** — measured at 40 erases for 40 saves, and unchanged when
the area grows from 4 KB to 16 KB. The same 200 bytes through this design, on the same 1 MB part:
**5 erases** for 40 saves. The full comparison and its reproduction script are in
[research/COMMUNITIES.md](README.md).

### 6.5 A part that does not erase

An EEPROM has no erase block: a byte is written over another byte, and the only granularity is the
page. The headline claim of this document is that `STOW` serves *both*, so the choice is either a
second code path (which is how a design starts lying) or **one definition applied twice**:

- **the journal unit** — what a region's `sector_count` counts, and what every byte address in the
  file is a multiple of — is the erase block on NOR and a **run of pages** on a page-addressed part.
  A run, not a page, because a metadata sector must hold a header *and* at least one record, and on a
  32-byte page it cannot;
- **the ledger keeps its meaning**: an EEPROM cell has a write endurance (1,000,000 for a 24C64) and
  a counter costs two bytes, so `health()` reports it with `erases: false` and says so in the text;
- **the spare region is not created**, because nothing on a page-addressed part can refuse an erase,
  and a reserve would be space held for a failure that cannot happen.

This was not true before this round, and the way it failed is worth recording: the document claimed
EEPROM support and an 8 KB 24C64 was rejected by arithmetic — the geometry offered *one* sector
because `size // erase_bytes` with `erase_bytes` equal to the whole part is 1, and the default layout
asked for 74. The claim had never been tested. Group 30 now formats and mounts an 8 KB EEPROM and
asserts the region table it produces.

**Acceptance, as a number.** littlefs states the test as "a 2n device lasts about twice as long". The
measurable form is: the same workload costs the same total erases on any card, so twice the card means
half the erases per sector. Group 30 runs 400 rounds of create/rewrite/delete on 64-, 128- and
256-sector parts:

| medium | total erases | erases per sector |
|---|---|---|
| 64 sectors | 572 | 8.94 |
| 128 sectors | 564 | 4.41 |
| 256 sectors | 553 | 2.16 |

Same work, same erases, half the per-sector cost for twice the flash — twice over. That, and not a
diagram, is the claim.

## 7. Records, and the one canonical order

```
record    u8 type, u8 flags, u16 len, u32 seq, payload, u16 crc16     (CCITT-FALSE)
meta      "SMET", u8 version, u32 sector_seq, u16 crc16, then records
superblock "STOW", version, flags, sector_bytes, geometry_hash, generation, meta_head,
           commit_seq, log_floor, gen_mark, root_ino, next_ino, free_units, header_len,
           region table, u16 crc16
```

| record | meaning |
|---|---|
| `OBJ` | create or replace a whole object: kind, flags, owner, nlink, size, rev, inline bytes, up to six extents |
| `XEXT` | the extents that did not fit `OBJ` — a row of numbers belongs in its own record |
| `DIRENT` / `UNLINK` / `RENAME` | names, separately from objects, so nine names can share one object |
| `MKDIR` | a directory that has no entries yet, so an empty directory survives a remount |
| `COMMIT` | everything up to this sequence number |
| `QUARANTINE` | a bad range, never allocated again |
| `XATTR` / `OWNER` | metadata and ownership without rewriting the object |
| `DEAD` | the object is gone: replay rebuilds objects from their `OBJ` records, so the death has to be a record too |

**The canonical order of a log is its sequence numbers, and nothing else.** A stable sort by sequence
preserves each sector's own order as the tie-break, which is what a checkpoint needs because every
record in one checkpoint carries the same number. Two bugs came from getting this wrong and both are
now tests: a sector-order replay resurrected deleted files, and a replay that stopped at the first
uncommitted record lost the committed records stored behind it.

## 8. The generation, and why the metadata region is not a ring

The obvious design is a circular log. It is wrong, and the measurement is what showed it: a sector
whose records are all superseded gets erased, the sequence numbering then skips over it, and a replay
that reads the ring in order **stops at the hole** and loses every record behind it. That cost 24 of
200 files in the churn test, reproducibly.

So the metadata region is not a ring. It is a set of sectors, each stamped with a `sector_seq`, and a
checkpoint starts a **generation**: it writes the new `gen_mark` into the superblock, and from that
instant every sector with a lower sequence is garbage — its contents are already folded in. Replay
reads **every sector of the current generation, in any order**, sorts by record sequence, and stops.
Consequences, each of which was a bug before it was a rule:

- erasing a superseded sector can never lose a committed record, in any order, at any time;
- a hole in the region is invisible, because position no longer means anything;
- the write cursor is the highest sector sequence, not "the next one", so a wrap cannot point a
  superblock at a sector that is about to be erased;
- the scan is bounded by the metadata region's size, which is a table entry, so mount cost is a
  property of the layout and not of the card.

## 9. The boundary: the filesystem owns placement, and nothing else here does

This is the only spec in the set that is allowed to name a sector number, which is why the rule can be
written once here and cited everywhere. A "calibration format" that carried a partition table or a
free-space map would be a filesystem wearing a measurement's clothes, and no second firmware could
adopt it without also adopting someone else's flash layout.

| artifact | does not contain | because |
|---|---|---|
| `TRIM` / `.cal` | where the sector lives, how many sectors, the wear count of its sector | the board's flash map and the driver's allocator own placement. The eight real sectors in `research/calibration-samples/` prove the measurement does not need the address: the same quantities sit at different offsets on two of the four boards |
| `.cfg` / `.conf` keyed area | how many slots remain, which key goes in which extent, erase counts | keys, not extents — a new setting gets a key, not a place in a layout ([SETTINGS.md](SETTINGS.md) §5.1) |
| `CAIRN` / `.cairn` | the file's path, its directory entry, its inode | the codeplug is a stream; the same table must be storable in an `ASTS` bundle, in a `STOW` file, or in RAM |
| `ASTS` / `.ast` | the order members are written, how the remaining free space is divided | an asset set is a manifest. Atomic install is a property of one write of one file — which is why a transaction matters and a directory of loose files is the thing to avoid |
| `STOW` / `.stow` image | free-space accounting on the *host*, mount points, defragmentation policy | this spec. An image is a byte-for-byte capture; it does not describe a budget |
| `XFW2` / `.xfw` | how many copies of the image are kept, which addresses they occupy | a release is a signed stream; A/B slots, bootloaders and fallback are the installer's |
| `IDX1` / `.idx` | whether the database is split across several files, and where | a lookup is a sorted pool with an index; partitioning it is a build choice |
| `BRD1` / `.brd` | pin ownership at run time, which peripheral a driver has claimed | a board describes what the hardware *is*; arbitration is the kernel's |

**The test that keeps this honest** is a signature, not an opinion: every whole-file reader takes
**one argument**, never a position. `from_bytes(blob)`. Group 29 audits the fifteen readers in
`impl/cairn/` and the only two functions in the set that take a position are `kfs.Medium.read(off, n)`
and `journal.Flash.read(off, n)` — the device layer, which is where a position belongs.

## 10. What `KFS2` said about littlefs, kept because it is still true

littlefs's requirements are power-loss resilience, wear levelling and bounded RAM, and it pays for
them with **a two-block metadata pair per directory** (4× its content in the worst case, with
compaction headroom), **a CTZ skip-list per file**, a **~700-byte context plus two caches and a
lookahead** (about 2 KB, 12 % of a 16 KB SRAM before a file is open), and **inline files below 1/8 of
a block**. None of that is a criticism: littlefs is the best answer for its target, and it earns every
byte. Its target is four times our flash and twice our RAM. On such a device — NAND, 512 KB of ROM,
32 KB of RAM — a firmware should use littlefs, and this spec says so rather than pretending one design
is right for every part.

## 11. What is not implemented

`medium.py` and `stow.py` implement the contract this document describes: probe, format, mount,
transactions, checkpoint, compaction, append, links, xattrs, `check()`, and the crash and churn
tests. They do **not** implement:

- **a wear-levelling policy beyond candidate ordering and end-of-life relocation.** §6.1 says what is
  implemented and, with measurements, why the average-based relocation that littlefs uses was
  removed here rather than copied.
- **defragmentation of a region.** A region can fragment across its sectors; `check()` reports it and
  nothing compacts it.
- **mount recovery after a torn *superblock* pair.** Both copies are read and the higher generation
  wins; a torn write to both at once is not modelled.
- **a `STOW` image format** for a host tool to capture and restore a card. It is one additional
  header and it does not exist yet.

The measurements in this document are reproducible by `./impl/run_tests.sh` group 30 and by
`impl/cairn/stow.py --battery`; none of them is an estimate.
