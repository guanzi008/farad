"""The transport plan: metadata in, a fetch plan out, verified against a cost model.

§3.4 argues that the transport metadata removes work. An argument is not a
property: `dma`, `window`, `latency`, `pin` and `lock` are declarations, and a
declaration that no code consumes is a comment with a length. This module is the
consumer, and it exists so the claim can be *checked* — for every package shape
the probes build, the plan is computed and compared to the plan a loader would
have to invent without the metadata.

What a plan is, and the three things it must get right:

  * **what to fetch, in what order, in how many descriptors.** Runs whose gap is
    below the declared `window` are over-fetched into one descriptor, because a
    setup costs more than the bytes it skips. `window` is per role, so code can
    coalesce at 1 KiB while an icon does not.
  * **what to keep.** A run with `pin` bytes is loaded once and stays; a run with
    `lock` must never move, so the loader reserves its address before the first
    fetch rather than copying it later. `pin` is a *budget* (bytes), `lock` is a
    *constraint* (address), and they are different promises.
  * **whether the deadline is met.** `latency` is a per-role deadline in µs. A
    plan that needs more fetches than the deadline allows at the platform's fetch
    rate is not slow, it is *wrong*, and the planner must say so at load time
    instead of letting a codec miss its deadline at run time.

The cost model is the one `dma.py` already uses: `setup + ceil(len/unit)` cycles
per descriptor, a copy cost for anything unpinned, and one fetch per descriptor at
the platform's transaction rate. Nothing here is a new measurement; the point is
that the same numbers are applied to the *declaration* and to the *absence of it*,
so the difference is attributable.
"""

from dataclasses import dataclass, field

import dma

# one transaction per descriptor on the pinned path; a bounce adds two copies
FETCH_US_PER_DESCRIPTOR = 12       # a QSPI paged read + a wait, at 48 MHz
COPY_CYCLES = dma.M0_LOAD_STORE


def break_even_gap(setup=None, burst=None, unit=4):
    """The largest gap worth skipping, in bytes — derived, not chosen.

    Coalescing two runs over-fetches the gap: `ceil(gap/unit)` beats at
    `burst` cycles each. Describing them separately costs one more setup. So
    skipping a gap is a win exactly when

        ceil(gap/unit) * burst < setup      ->      gap <= setup * unit / burst

    which on these parts is `8 * 4 / 1` = **32 bytes**. That number is the whole
    reason `window` is metadata and not a loader heuristic: a packager that
    declares 1 KiB for 4 KiB-apart runs is asking for 31 extra descriptors to be
    replaced by a kilobyte of over-fetch, and that is a *pessimisation* the loader
    must be allowed to refuse. A loader clamps the declared window to the
    platform's break-even and says so; the declaration then means "I would like
    this granularity", not "skip any gap at all".
    """
    setup = dma.SETUP_CYCLES if setup is None else setup
    burst = dma.BURST_CYCLES if burst is None else burst
    return (setup * unit) // burst


@dataclass
class Run:
    role: int
    off: int
    length: int
    pinned: bool = False
    locked: bool = False
    window: int = 0        # 0 = the loader's default
    align: int = 0


@dataclass
class Plan:
    descriptors: int
    fetched: int           # bytes actually moved, including over-fetch
    resident: int          # bytes the plan keeps
    copies: int            # bytes that must be copied (unpinned, unlocked)
    cycles: int
    us: int
    notes: list = field(default_factory=list)

    def as_dict(self):
        return dict(descriptors=self.descriptors, fetched=self.fetched,
                    resident=self.resident, copies=self.copies,
                    cycles=self.cycles, us=self.us, notes=self.notes)


def plan_from_metadata(entries, pkg, default_window=256, fetch_us=FETCH_US_PER_DESCRIPTOR):
    """`entries` are `(role, offset, length)`; `pkg` is a `metapkg.Package` or None.

    Without a package the loader has one choice: one descriptor per run, no
    coalescing, no pinning and a copy for anything that must move. With one it has
    a declaration per role and can do better; the two plans are what the probe
    compares, so every claim about the metadata is a difference between two
    computed numbers rather than a sentence.
    """
    win = pkg.window() if pkg else {}
    pins = pkg.rolemap(35) if pkg else {}
    locks = pkg.rolemap(36) if pkg else {}
    lats = pkg.rolemap(34) if pkg else {}
    gap_max = break_even_gap()

    runs = []
    for role, off, ln in entries:
        w, al = win.get(role, (default_window, 0)) if pkg else (default_window, 0)
        runs.append(Run(role, off, ln,
                        pinned=bool(pins.get(role, 0)),
                        locked=bool(locks.get(role, 0)),
                        window=w, align=al))
    runs.sort(key=lambda r: r.off)

    # coalesce adjacent runs whose gap is below *both* the declared windows and
    # the break-even gap: skipping bytes costs beats, describing runs costs setups,
    # and only one of those two is cheaper at any given gap width
    groups = []
    blocked = 0
    for r in runs:
        if groups:
            g = groups[-1]
            gap = r.off - (g["end"])
            w = min(r.window or default_window, g["window"] or default_window)
            if 0 <= gap < w and gap > gap_max:
                blocked += 1        # the declaration asked, the break-even refused
            if 0 <= gap < w and gap <= gap_max:
                g["end"] = max(g["end"], r.off + r.length)
                g["fetched"] += r.length
                g["window"] = min(g["window"] or w, w)
                g["roles"].append(r.role)
                continue
        groups.append(dict(start=r.off, end=r.off + r.length, fetched=r.length,
                           window=r.window, roles=[r.role]))

    descriptors = len(groups)
    fetched = sum(g["end"] - g["start"] for g in groups)
    resident = 0
    copies = 0
    cycles = 0
    notes = []
    for r in runs:
        if r.pinned:
            resident += r.length
        if not r.locked:
            copies += r.length
            cycles += dma.copy_cost(r.length, unaligned=(r.align == 0 or r.off % 4))
        else:
            cycles += dma.transfer_cost(r.length, unit=4)
    cycles += descriptors * dma.SETUP_CYCLES
    # over-fetch is not free: every byte moved past a run that was asked for is a
    # beat on the bus, and if the coalescing saved fewer setups than that, the
    # plan is worse than the naive one -- which is why the clamp above exists
    overfetch = fetched - sum(r.length for r in runs)
    cycles += (overfetch + 3) // 4 * dma.BURST_CYCLES
    us = descriptors * fetch_us

    over = []
    for role, dl in lats.items():
        r_roles = [r for r in runs if r.role == role]
        if not r_roles:
            continue
        mine = max(1, sum(1 for g in groups if role in g["roles"]))
        need = mine * fetch_us
        if need > dl:
            over.append(f"role {role}: {mine} fetches = {need} µs > {dl} µs")
    if over:
        notes.append("deadline missed for " + "; ".join(over))
    if blocked:
        notes.append(f"{blocked} gap(s) inside the declared window exceed the "
                     f"{gap_max} B break-even, so they keep their own descriptor")

    return Plan(descriptors=descriptors, fetched=fetched, resident=resident,
                copies=copies, cycles=cycles, us=us, notes=notes)


def undeclared(entries, default_window=256):
    """The same plan with no metadata: a loader that has to guess."""
    return plan_from_metadata(entries, None, default_window=default_window)


def compare(entries, pkg, guesses=(64, 256, 65536)):
    """The package's plan, and the same plan for a loader that has to guess.

    A guess can be wrong in two directions and both are expensive: too small and
    every gap costs a descriptor (a setup each), too large and every gap is
    over-fetched (bytes that must be moved out of flash for nothing). The declared
    window is the only value that is neither, which is why it is metadata and not
    a heuristic in the loader.
    """
    a = plan_from_metadata(entries, pkg)
    rows = []
    for g in guesses:
        p = undeclared(entries, default_window=g)
        rows.append(dict(guess=g, descriptors=p.descriptors, fetched=p.fetched,
                         us=p.us, cycles=p.cycles,
                         descriptors_vs_declared=p.descriptors - a.descriptors,
                         bytes_vs_declared=p.fetched - a.fetched,
                         us_vs_declared=p.us - a.us))
    return dict(declared=a.as_dict(), guesses=rows,
                deadline_met=not a.notes, notes=a.notes)


def one_descriptor_rule(entries, pkg, window=None):
    """The property the format exists for: a contiguous set of runs is one fetch.

    Returns `(descriptors, ok)` — `ok` means every run collapsed into exactly one
    descriptor, which is what "the metadata removes the setup cost" means when it
    is true rather than asserted.
    """
    p = plan_from_metadata(entries, pkg, default_window=window or 256)
    return p.descriptors, p.descriptors == 1
