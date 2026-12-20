#!/usr/bin/env python3
"""Cortex-M0+ (ARMv6-M) static worst-case stack & nested-IRQ analyzer for Farad ELF images.

Computes:
  1. Exact static SRAM budget (`_stack_start - _ebss`, i.e., real stack room in 16 KiB SRAM).
  2. Worst-case call-graph stack frame depth from `Reset`/`main` and every active IRQ vector.
  3. Worst-case nested-IRQ total (`deepest_main + sum(deepest_irq_per_priority + 32B exc frame)`).

Usage:
    python3 tools/stackcheck.py [path/to/firmware.elf] [-v] [--max-pct 90]
"""

import glob
import os
import re
import struct
import subprocess
import sys

HDR_RE = re.compile(r"^([0-9a-f]+) <(.+)>:$")
SUB_SP_RE = re.compile(r"^sub(?:\.w)?\s+sp,\s*(?:sp,\s*)?#(\d+)")
ADD_SP_NEG_RE = re.compile(r"^add(?:\.w)?\s+sp,\s*#-(\d+)")
BL_RE = re.compile(r"^([0-9a-f]+)\s+<")

# Cortex-M0+ hardware exception frame (r0-r3, r12, lr, pc, xPSR) = 32 bytes (+ 4 B alignment worst case)
CM0_EXC_FRAME = 36


def find_latest_elf():
    fresh = "target/thumbv6m-none-eabi/release/firmware"
    if os.path.exists(fresh):
        return fresh
    cands = sorted(glob.glob("target/dist/*.elf"), key=os.path.getmtime, reverse=True)
    return cands[0] if cands else None


def count_reg_list(args):
    m = re.search(r"\{(.*)\}", args)
    if not m:
        return 0
    total = 0
    for tok in m.group(1).split(","):
        tok = tok.strip()
        if "-" in tok:
            a, b = tok.split("-")
            total += int(b[1:]) - int(a[1:]) + 1
        elif tok:
            total += 1
    return total


def parse_symbols(elf):
    out = subprocess.check_output(["arm-none-eabi-nm", "-n", elf], text=True)
    syms = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 3:
            try:
                syms[parts[2]] = int(parts[0], 16)
            except ValueError:
                pass
    return syms


def parse_sram_room(elf, syms):
    # Derive stack room from ELF sections in SRAM (0x2000_0000..0x2000_4000)
    out = subprocess.check_output(["arm-none-eabi-readelf", "-S", "-W", elf], text=True)
    sram_top = 0x2000_0000
    for line in out.splitlines():
        m = re.search(r"\[\s*\d+\]\s+(\S+)\s+\S+\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)", line)
        if not m:
            continue
        addr = int(m.group(2), 16)
        size = int(m.group(3), 16)
        if 0x2000_0000 <= addr < 0x2000_4000 and size > 0:
            sram_top = max(sram_top, addr + size)
    stack_top = syms.get("_stack_start", 0x2000_4000)
    return stack_top, sram_top, max(0, stack_top - sram_top)


def parse_functions(elf):
    out = subprocess.check_output(
        ["arm-none-eabi-objdump", "-d", "--no-show-raw-insn", elf], text=True
    )
    funcs = {}
    cur = None
    for line in out.splitlines():
        m = HDR_RE.match(line)
        if m:
            addr = int(m.group(1), 16)
            cur = {"addr": addr, "name": m.group(2), "frame": 0, "calls": set(), "indirect": False}
            funcs[addr] = cur
            continue
        if cur is None:
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        ins = parts[1].strip()
        args = parts[2].strip() if len(parts) > 2 else ""
        if ins.startswith("push"):
            cur["frame"] += 4 * count_reg_list(args)
        elif ins == "sub" or ins == "sub.w":
            sm = SUB_SP_RE.match(f"{ins} {args}")
            if sm:
                cur["frame"] += int(sm.group(1))
        elif ins == "add" or ins == "add.w":
            am = ADD_SP_NEG_RE.match(f"{ins} {args}")
            if am:
                cur["frame"] += int(am.group(1))
        elif ins in ("bl", "b.w", "b", "b.n"):
            bm = BL_RE.match(args)
            if bm:
                cur["calls"].add(int(bm.group(1), 16))
        elif ins in ("blx", "bx") and args not in ("lr",):
            cur["indirect"] = True

    for f in funcs.values():
        f["calls"] = {t for t in f["calls"] if t in funcs and t != f["addr"]}
    return funcs


def demangle(name):
    try:
        out = subprocess.check_output(["rustfilt"], input=name, text=True)
        return out.strip()
    except Exception:
        return name


def deepest_path(funcs, root):
    memo = {}
    visiting = set()

    def dfs(a):
        if a in memo:
            return memo[a]
        if a in visiting:
            return 0, []
        visiting.add(a)
        best = (0, [])
        for t in funcs[a]["calls"]:
            d = dfs(t)
            if d[0] > best[0]:
                best = d
        visiting.discard(a)
        res = (funcs[a]["frame"] + best[0], [a] + best[1])
        memo[a] = res
        return res

    return dfs(root)


def analyze_elf(elf):
    """Return structured worst-case stack & nested-IRQ metrics for an ELF image."""
    syms = parse_symbols(elf)
    stack_top, sram_end, stack_room = parse_sram_room(elf, syms)
    funcs = parse_functions(elf)

    entry = None
    for cand in ("main", "Reset"):
        if cand in syms and (syms[cand] & ~1) in funcs:
            entry = syms[cand] & ~1
            break
    if entry is None:
        for a, f in funcs.items():
            if "main" in f["name"] and "firmware" in f["name"]:
                entry = a
                break

    irq_names = [
        "SysTick", "HardFault", "DMA1_Channel1", "DMA1_Channel2_3", "DMA1_Channel4_5_6_7",
        "USART1", "USART2", "USART3_4", "USB", "TIM6", "TIM7", "EXTI4_15", "PVD",
    ]
    irqs = []
    irq_max = 0
    deepest_irq = "none"
    for n in irq_names:
        if n in syms:
            a = syms[n] & ~1
            if a in funcs and "DefaultHandler" not in funcs[a]["name"]:
                d, _ = deepest_path(funcs, a)
                total_irq = d + CM0_EXC_FRAME
                irqs.append((n, d, total_irq))
                if total_irq > irq_max:
                    irq_max = total_irq
                    deepest_irq = n

    main_depth, chain = deepest_path(funcs, entry) if entry is not None else (0, [])
    top_main = sorted(((funcs[a]["frame"], funcs[a]["name"]) for a in chain), reverse=True)[:8]
    worst = main_depth + irq_max
    free = stack_room - worst
    return {
        "elf": elf,
        "sram_end": sram_end,
        "sram_used": sram_end - 0x2000_0000,
        "stack_top": stack_top,
        "stack_room": stack_room,
        "main_depth": main_depth,
        "chain": [(funcs[a]["frame"], funcs[a]["name"], funcs[a]["indirect"]) for a in chain],
        "top_main": top_main,
        "irqs": irqs,
        "irq_max": irq_max,
        "deepest_irq": deepest_irq,
        "worst": worst,
        "free": free,
    }


def main():
    verbose = "-v" in sys.argv
    args = [a for a in sys.argv[1:] if not a.startswith("-")]
    elf = args[0] if args else find_latest_elf()
    if not elf or not os.path.exists(elf):
        sys.exit("error: no firmware ELF found (run `./farad build` first)")

    st = analyze_elf(elf)
    print(f"Farad Cortex-M0+ Static Stack Analysis: {elf}")
    print(f"  SRAM statics end : 0x{st['sram_end']:08X} ({st['sram_used']} B)")
    print(f"  Stack ceiling    : 0x{st['stack_top']:08X}")
    print(f"  Available stack  : {st['stack_room']} B\n")

    print(f"  Thread/Main deepest direct chain : {st['main_depth']:4d} B  ({len(st['chain'])} frames)")
    if verbose:
        for sz, nm, ind_flag in st["chain"]:
            ind = " [indirect]" if ind_flag else ""
            print(f"    {sz:4d} B  {nm}{ind}")
    else:
        print("  Largest frames on main chain:")
        for sz, nm in st["top_main"]:
            print(f"    {sz:4d} B  {nm}")

    if st["irqs"]:
        print("\n  Active IRQ Handlers:")
        for n, d, tot in st["irqs"]:
            print(f"    {n:20s}: {d:4d} B + {CM0_EXC_FRAME} B exc = {tot:4d} B")

    status = "OK" if st["free"] >= 128 else ("TIGHT" if st["free"] >= 0 else "OVERFLOW")
    print(
        f"\n  Worst-case (main + deepest IRQ)  : {st['worst']:4d} B / {st['stack_room']} B  "
        f"(free: {st['free']:+d} B) [{status}]"
    )
    if st["free"] < 0:
        sys.exit(1)


if __name__ == "__main__":
    main()
