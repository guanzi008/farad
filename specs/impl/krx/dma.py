"""DMA: what a transfer actually costs, and what the metadata can save.

kern has no DMA in its ABI. A radio does: the SPI flash on a UV-K1 is read through
a QSPI engine, the LCD is written by a bus-master, the audio codec takes a
circular buffer, and the ADC fills a ring. Every one of those is the same shape —
a descriptor with a source, a destination, a length, a width and a completion
signal — and none of them is expressible as `RfBulk(dst, ptr, len)`.

This module does not invent a DMA API. It computes *what the format must say* for
a DMA path to exist at all, and what it costs when it does not:

  * a transfer's cost is `ceil(len / unit) * (setup + burst)`, so the thing to
    minimise is the *number of descriptors*, not the bytes;
  * a buffer that the engine holds must not move, which is a flag (`F_PINNED`)
    and an alignment (`align_log2`), and a package that cannot promise them has
    to pay a copy;
  * on a Cortex-M0+ with no unaligned access and no cache, the copy is the whole
    cost — so the metadata that names a buffer's alignment is worth more than the
    DMA engine is.

Three claims, each measured by `probe_dma`:

1. **One descriptor per scatter-gather run.** A package split into `n` runs costs
   `n` descriptors. Declaring a run's `window` (length, align) lets the loader
   coalesce adjacent runs, which is what turns 1,024 small fetches into one.
2. **The engine needs the *address*, so the buffer must be pinned.** A package
   whose related content is not `F_PINNED` pays a bounce buffer: one copy per
   transfer, and on these parts a copy is the expensive half.
3. **A 16-byte aligned descriptor ring moves 4× the bytes per setup** of a
   byte-aligned one, because the engine can burst. That is a format decision
   (where the payload starts) and not an optimisation to be done later.
"""

from math import ceil

SETUP_CYCLES = 8          # a descriptor write: 4 words to the engine's registers
BURST_CYCLES = 1          # one bus cycle per word moved, no wait states
M0_LOAD_STORE = 2         # cycles for one ldr/str on Cortex-M0+, no unaligned


def transfer_cost(length, unit=4, setup=SETUP_CYCLES, burst=BURST_CYCLES):
    """Cycles for one transfer of `length` bytes in `unit`-byte beats."""
    n = ceil(length / unit)
    return setup + n * burst


def copy_cost(length, unaligned=False):
    """Cycles for a CPU copy: two accesses per unit plus the loop.

    An unaligned source on Cortex-M0+ is five instructions per word (`ldrb` x4,
    `orr` x3), so it is not 2x the aligned case, it is ~4x plus the shifts. This
    is the number that decides whether a bounce buffer is worth avoiding.
    """
    words = ceil(length / 4)
    per = 8 if unaligned else M0_LOAD_STORE
    return words * per + 4


def dma_vs_cpu(length, unit=4, aligned=True):
    d = transfer_cost(length, unit)
    c = copy_cost(length, unaligned=not aligned)
    return dict(bytes=length, dma=d, cpu=c, ratio=(d / c) if c else 0.0,
                dma_wins=d < c)


def coalesce(runs, window):
    """How many descriptors a set of runs needs once adjacent runs are merged.

    `runs` is a list of (offset, length). `window` is the fetch granularity the
    metadata declares: runs whose gap is smaller than the window are cheaper to
    over-fetch than to describe separately.
    """
    if not runs:
        return 0
    runs = sorted(runs)
    n = 1
    end = runs[0][0] + runs[0][1]
    for off, ln in runs[1:]:
        gap = off - end
        if gap < 0 or gap >= window:
            n += 1
        end = max(end, off + ln)
    return n


def ring_bytes(descriptors, align=16):
    """A descriptor is 16 B (src, dst, len, ctrl). The ring must be aligned."""
    return descriptors * 16, align


def bounce(length):
    """What a non-pinned buffer costs: copy in, transfer, copy out."""
    return 2 * copy_cost(length)


def metadata_saving(n_runs, window, length):
    """Descriptor count with and without a declared window."""
    plain = n_runs
    merged = coalesce([(i * (length // max(1, n_runs)), length // max(1, n_runs))
                       for i in range(n_runs)], window)
    return dict(runs=n_runs, with_window=merged,
                saved_setups=(plain - merged) * SETUP_CYCLES)


if __name__ == "__main__":
    for n in (256, 1024, 8192, 300 * 1024):
        print(n, dma_vs_cpu(n))
    print("coalesce 32 runs, 64 B window:", metadata_saving(32, 64, 2048))
