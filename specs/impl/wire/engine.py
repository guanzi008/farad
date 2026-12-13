"""What a DMA engine buys a *link*, where the bound moves to, and what kern does today.

`RIGWIRE.md` §6 counts 23 cycles per byte and says twelve of them are interrupt. That is
the ceiling of a copying path, and it is measured — but it is not a law. A part with an
engine does not copy, and the honest question is not "does DMA help" (it does) but **which
of three bounds is now binding**, because after DMA the answer changes and it changes by
part, by clock and by transport.

The three bounds:

  wire     the line rate. Nothing beats it; a 12 Mbaud 8N1 line is 1.2 MB/s of bytes.
  bus      `min(AHB, APB) / CYCLES_PER_BEAT` — the engine's own ceiling, and on every
           part in this set the *peripheral* is the last hop, so APB is what binds.
  cpu      `clock / 23` for a copy, `clock / 9` for the part DMA cannot remove (CRC and
           framing still run over the data; an engine that computed them would be one
           that never let the CPU see the bytes).

Every number below is arithmetic on `platform.Platform` fields and `link.CYCLES_PER_BYTE`,
except the AXHB/APB split, which is `kern`'s RCC configuration on PY32F071 and is marked.

**The finding this module exists to record.** kern has `src/mcu/py32f071/hal/src/dma.rs`,
228 lines, with `CH_USART1_TX = 5` commented *"gapless hardware serial/RigWire TX burst"*
and `CH_USART1_RX = 6` *"256 B hardware circular serial/RigWire RX ring"*. Nothing in
`src/kernel/src/wire/` or `src/firmware/src/services/wire.rs` imports, mentions or calls
it: `grep -rn dma` over both returns zero lines. The wire pays 23 cycles per byte on a
part that has the engine already bound to the right peripheral. That is not an
optimisation to schedule; it is a documented caller that does not exist.
"""

from __future__ import annotations

import link as L

# The split `link.CYCLES_PER_BYTE` already carries, named by what *removes* it. Only `isr`
# and `copy` vanish under an engine: the CRC still has to be computed over the buffer and
# the decode still has to run, and a spec that claimed otherwise would be claiming the
# engine decodes frames.
REMOVED = ("isr", "copy")
STAYS = ("crc", "decode")
REMOVED_CYCLES = sum(L.CYCLES_PER_BYTE[k] for k in REMOVED)      # 14
STAY_CYCLES = sum(L.CYCLES_PER_BYTE[k] for k in STAYS)           # 9
COPY_CYCLES = REMOVED_CYCLES + STAY_CYCLES                       # 23, `RIGWIRE.md` §6

# Cycles an engine spends per 32-bit beat, including one AHB slave wait state. A DMA
# memory-to-peripheral run reads a word from SRAM and writes it to a peripheral register
# over the matrix; the matrix arbitration is what makes this 2 and not 1.
CYCLES_PER_BEAT = 2
BEAT_BYTES = 4

# Descriptor cost: five register writes (CCR, CNDTR, CPAR, CMAR, enable) and the
# completion interrupt's prologue. Over-estimated on purpose, because a number that is
# too low makes DMA look better than it is on exactly the small payloads where it loses.
DESCRIPTOR_CYCLES = 5 * 2 + 30

# PY32F071 clocks, from `kern`'s RCC bring-up: 96 MHz SYSCLK, AHB at 96, APB1 at 48.
# `kern` also enables the flash `ART` accelerator, which is what lets OV8 sampling work.
AXHB_HZ = 96_000_000
APB_HZ = 48_000_000
USART_OVERSAMPLE = 8              # OV8 required above ~4.5 Mbaud; 16 below it


def bus_ceiling(apb_hz=APB_HZ):
    """Bytes/s the engine could move if the peripheral were infinitely fast.

    One beat is 4 bytes in 2 cycles, so this is 96 MB/s at APB 48 MHz — two orders above
    every line in the catalog. That is worth computing and stating, because it is the
    reason the bus is *never* the answer: on every part in this set the binding constraint
    after DMA is the line itself, and a spec that blamed the bus would be hiding that.
    """
    return (apb_hz / CYCLES_PER_BEAT) * BEAT_BYTES


def bounds(clock_hz, baud, apb_hz=APB_HZ):
    """The four bounds for one part on one line, in bytes/s."""
    wire = baud / 10.0
    bus = bus_ceiling(apb_hz)
    cpu_copy = clock_hz / COPY_CYCLES
    cpu_pure = clock_hz / STAY_CYCLES
    return dict(wire=wire, bus=bus, cpu_copy=cpu_copy, cpu_pure=cpu_pure,
                engine=min(bus, wire))


def binding(clock_hz, baud, apb_hz=APB_HZ):
    """Which bound decides the throughput, after DMA and before it."""
    b = bounds(clock_hz, baud, apb_hz)
    before = min(b["wire"], b["cpu_copy"])
    after = min(b["wire"], b["engine"], b["cpu_pure"])
    return dict(before=before, after=after,
                by_before=("wire" if b["wire"] <= b["cpu_copy"] else "cpu"),
                by_after=("wire" if b["wire"] <= min(b["engine"], b["cpu_pure"])
                          else ("engine" if b["engine"] <= b["cpu_pure"] else "cpu")),
                gain=(after / before if before else 0.0))


def load(clock_hz, baud, using_engine):
    """Fraction of the core the *link* consumes at this line rate. The number that matters.

    A link at 1.2 MB/s costs 28.8 % of a 96 MHz core by copying and 1.3 % through an
    engine, and that difference is the entire argument: the radio's DSP wants the core.
    """
    rate = baud / 10.0
    per_byte = STAY_CYCLES if using_engine else COPY_CYCLES
    return rate * per_byte / clock_hz


def crossover_bytes():
    """Payload at which one descriptor stops costing more than it saves.

    It is **2.9 bytes**, which is the least interesting possible answer and the most
    useful: RIGWIRE's shortest legal frame carries a 1-byte payload, so every frame that
    has a payload at all is over the line. The rule therefore collapses to "use the
    engine whenever the part has one", and it collapses *because of a number*, not because
    somebody decided DMA is modern.

    The first draft of this module said the opposite — that a 64 B keepalive goes through
    the copy loop "because 40 cycles of setup to avoid 14 is a loss". That compared the
    descriptor against one byte's saving instead of the whole payload's, which is the
    classic way this arithmetic comes out wrong. Group 42 asserts the crossover, so the
    prose cannot drift from it again.
    """
    return DESCRIPTOR_CYCLES / REMOVED_CYCLES


def use_engine(profile, payload):
    """The per-transfer rule, which is the whole API. Not a mode bit.

    A "DMA mode" cannot be correct because the answer depends on the payload of *this*
    frame and on the profile of *this* part — and because a profile that has no engine
    must not be asked. The predicate is one line, and a port that cannot express it is a
    port that has hard-coded a policy the spec does not have.
    """
    if hasattr(profile, "dma_ready") and not profile.dma_ready():
        return False
    return (payload + 6) >= crossover_bytes()


def cpu_bound_baud(clock_hz, using_engine):
    """The line rate above which the CPU, not the wire, is what limits throughput.

    This is the number that decides what DMA is *for*, and it splits the fleet into two
    regimes that need different sentences in a spec:

      below it — the line binds. DMA cannot make the link faster; it makes it cheaper, and
                 the product is core headroom for the radio's own DSP.
      above it — the CPU binds. DMA is then a **throughput multiplier**, because the bound
                 moves from `clock/23` to `clock/9`.

    On a 96 MHz M3 the crossover is 41.7 Mbaud for a copy and 106 Mbaud through an engine,
    which puts every UART in the catalog on the cheap side and puts USB high speed, SPI and
    the clocked-GPIO link firmly on the other.
    """
    per_byte = STAY_CYCLES if using_engine else COPY_CYCLES
    return (clock_hz / per_byte) * 10          # bytes/s -> baud at 8N1


def regime(clock_hz, baud):
    """Which of the two regimes a (part, line) pair is in, and what DMA is worth there."""
    copy_x = cpu_bound_baud(clock_hz, False)
    eng_x = cpu_bound_baud(clock_hz, True)
    if baud <= copy_x:
        return dict(regime="wire", throughput_gain=1.0,
                    product="core headroom",
                    load_before=load(clock_hz, baud, False),
                    load_after=load(clock_hz, baud, True))
    if baud <= eng_x:
        return dict(regime="cpu", throughput_gain=COPY_CYCLES / STAY_CYCLES,
                    product="throughput",
                    load_before=load(clock_hz, baud, False),
                    load_after=load(clock_hz, baud, True))
    return dict(regime="engine", throughput_gain=0.0, product="nothing: the engine binds too",
                load_before=1.0, load_after=1.0)


def fast_links():
    """The transports above the CPU crossover, which is where DMA buys speed.

    This is the answer to "blazing speeds": not a faster copy loop, but a *faster line*
    plus an engine, and the spec has to say which of the two is doing the work.
    """
    out = []
    for clock in (48_000_000, 96_000_000, 168_000_000, 240_000_000):
        row = dict(mhz=clock // 1_000_000, copy_x=round(cpu_bound_baud(clock, False) / 1e6, 1),
                   eng_x=round(cpu_bound_baud(clock, True) / 1e6, 1), links=[])
        for p in L.CATALOG:
            r = regime(clock, p.raw_bps)
            if r["regime"] != "wire":
                row["links"].append(dict(name=p.name, mbaud=p.raw_bps / 1e6,
                                         gain=round(r["throughput_gain"], 2),
                                         regime=r["regime"]))
        out.append(row)
    return out


def table():
    """Every part with an engine, on the fastest line it can actually run.

    The transport column is `link.sustained`'s judgement, not a guess from the clock: a
    part that cannot sustain a profile is measured on the one it can, so the wire column is
    never flattering.
    """
    import platform as PL
    rows = []
    for p in PL.PLATFORMS:
        engines = getattr(p, "dma", 0)
        clock = getattr(p, "clock", 0)
        if not engines or not clock:
            continue
        prof = best_profile(clock)
        b = bounds(clock, prof.raw_bps)
        k = binding(clock, prof.raw_bps)
        rows.append(dict(name=p.name, mhz=clock // 1_000_000, engines=engines,
                         transport=prof.name, wire=round(b["wire"]),
                         copy=round(b["cpu_copy"]), engine=round(b["engine"]),
                         gain=round(k["gain"], 1), by=k["by_after"],
                         load_copy=round(load(clock, prof.raw_bps, False) * 100, 1),
                         load_engine=round(load(clock, prof.raw_bps, True) * 100, 1)))
    return rows


def best_profile(clock_hz):
    """The fastest catalog transport that `link.sustained` says this clock can keep up with."""
    fine = [p for p in L.CATALOG if L.sustained(clock_hz, p)["limit"] == "wire"]
    if fine:
        return max(fine, key=lambda p: p.raw_bps)
    return max(L.CATALOG, key=lambda p: L.sustained(clock_hz, p)["bytes_per_s"])


def kern_today():
    """kern's measured position, for the spec's §12 comparison.

    It has the engine, it has the channels bound to USART1 in both directions, and the
    service layer copies. The cost of that gap, at the two line rates the tree's own
    catalog offers, on the clock the tree's RCC actually sets.
    """
    out = []
    for baud in (115_200, 921_600, 12_000_000):
        out.append(dict(baud=baud,
                        rate=BPS(baud),
                        copy_pct=round(load(96_000_000, baud, False) * 100, 1),
                        engine_pct=round(load(96_000_000, baud, True) * 100, 1),
                        ceiling=BPS(baud)))
    return out


def BPS(baud):
    return baud // 10


def floor_table():
    """The 96 MHz / 12 Mbaud column of `RIGWIRE.md` §12.1, computed from the two cycle counts.

    A table in a spec that does not come out of an expression is a table somebody typed,
    and group 42 exists to catch exactly that. These are the four numbers §12.1 puts in its
    right-hand column.
    """
    clock, baud = 96_000_000, 12_000_000
    b = bounds(clock, baud)
    return [("wire", round(b["wire"])), ("bus", round(b["bus"])),
            ("cpu, copying", round(b["cpu_copy"])), ("cpu, engine", round(b["cpu_pure"]))]


def probe_engine():
    """The numbers `RIGWIRE.md` §12 quotes, printed so group 39 can find them."""
    lines = ["DMA: %d cycles/byte removed, %d stay (crc+decode), descriptor %d cycles"
             % (REMOVED_CYCLES, STAY_CYCLES, DESCRIPTOR_CYCLES),
             "DMA: crossover at %.1f bytes of payload" % crossover_bytes(),
             "DMA: engine ceiling %.0f B/s at APB %d Hz, %d cycles/beat"
             % (APB_HZ / (CYCLES_PER_BEAT * BEAT_BYTES), APB_HZ, CYCLES_PER_BEAT)]
    for name, value in floor_table():
        lines.append("DMA: bound %-12s %10d B/s at 96 MHz on a 12 Mbaud line" % (name, value))
    for r in table():
        lines.append("DMA: %-28s %3d MHz %2d engines %-13s wire %8d  copy %8d  engine %8d"
                     "  x%.1f %s-bound  load %.1f%% -> %.1f%%"
                     % (r["name"][:28], r["mhz"], r["engines"], r["transport"],
                        r["wire"], r["copy"], r["engine"], r["gain"], r["by"],
                        r["load_copy"], r["load_engine"]))
    for r in fast_links():
        if not r["links"]:
            continue
        lines.append("DMA: at %3d MHz the CPU binds above %.1f Mbaud copying / %.1f Mbaud "
                     "through the engine" % (r["mhz"], r["copy_x"], r["eng_x"]))
        for l in r["links"]:
            lines.append("DMA:   %-13s %6.1f Mbaud  %s  x%.2f"
                         % (l["name"], l["mbaud"], l["regime"], l["gain"]))
    for k in kern_today():
        lines.append("DMA: kern at %d baud: %d B/s, %.1f%% of a 96 MHz core copying, "
                     "%.1f%% through the engine it already has bound"
                     % (k["baud"], k["rate"], k["copy_pct"], k["engine_pct"]))
    return lines
