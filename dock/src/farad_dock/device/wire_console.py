"""Interactive RigWire & `farad-emu` console command parser extracted from `DockLink`."""

from __future__ import annotations

import time
from typing import Any

import rigwire


def run_wire_command(link: Any, cmd_line: str, reboot_modes: dict[int, tuple[str, tuple[str, ...]]]) -> str:
    """Execute one interactive RigWire console line against a `DockLink` instance."""
    parts = cmd_line.strip().split()
    if not parts:
        return ""
    op = parts[0].lower()
    if op == "help":
        return (
            "Commands: ping, info, hello, ls [dir], stat <path>, key <name> [press|hold|release], "
            "reboot [firmware|bootloader|recovery], vfo, freq <MHz>, mode <FM|AM|USB|…>, "
            "sql <0-9>, torch <0|1>, lock <0|1>, headless <0|1>, emu <status|temp|batt|rf|brownout|powercut|torch|chord|reset|usb>, audit, clear"
        )
    if op == "emu":
        return run_emu_command(link, parts[1:])
    if op == "audit":
        entries = link.security.audit_entries(20)
        return "\n".join(f"  [{e.ts_wall}] {e.category:8s} {e.outcome:5s} {e.action}: {e.detail}" for e in entries) or "(audit log empty)"
    if op == "info":
        t = link.last_telemetry
        mv = t.get("battery_mv", 0)
        pct = t.get("battery_pct", 0)
        return (
            f"{link.volume_name} ({link.detected_model.upper()}) on {link.port}\n"
            f"  Link: {link.link_mode}{' (headless)' if link.headless else ''} · {link.fps:.0f} FPS · {link.rtt_ms:.1f} ms RTT · {link.error_count} err\n"
            f"  Battery: {mv / 1000.0:.2f} V ({pct}%) · Torch: {'ON' if link.torch_on else 'OFF'} · Lock: {'ON' if link.keypad_locked else 'OFF'}\n"
            f"  Security: {link.security.profile.value.upper()} · Status LED: {link.status_led.upper()}"
        )
    if not link.connected or link.link_mode != "rigwire":
        if link.connected and link.link_mode == "stock_bl" and link.emu_ctl_port:
            if op == "torch":
                val = (parts[1] != "0") if len(parts) > 1 else (not link.torch_on)
                link.set_flashlight(val)
                return f"Bootloader flashlight {'ON' if val else 'OFF'} (PC13)"
            if op == "reboot":
                arg = parts[1].lower() if len(parts) > 1 else "firmware"
                mode = next((m for m, (_l, alias) in reboot_modes.items() if arg in alias), None)
                if mode is None:
                    return "Usage: reboot [firmware|bootloader|recovery]"
                link.reboot(mode)
                return reboot_modes[mode][0]
            if op == "key" and len(parts) > 1:
                link.send_key(parts[1].lower(), parts[2].lower() if len(parts) > 2 else "press")
                return f"Sent bootloader key {parts[1].lower()}"
        return f"RigWire unavailable (mode={link.link_mode})."
    if op == "ping":
        with link.lock:
            t0 = time.monotonic()
            assert link.client is not None
            link.client.ping()
            link.rtt_ms = (time.monotonic() - t0) * 1000.0
            return f"PONG ({link.rtt_ms:.1f} ms)"
    if op == "hello":
        with link.lock:
            assert link.client is not None
            link.hello_info = link.client.hello()
            return str(link.hello_info)
    if op == "ls":
        path = parts[1] if len(parts) > 1 else "/"
        assert link.fs_backend is not None
        items = link.fs_backend.ls(path)
        return "\n".join(f"  {'d' if e['is_dir'] else '-'}  {e['size']:>7} B  {e['name']}" for e in items) or f"{path}: (empty)"
    if op == "stat" and len(parts) > 1:
        assert link.fs_backend is not None
        return str(link.fs_backend.stat(parts[1]))
    if op == "key" and len(parts) > 1:
        kn = parts[1].lower()
        st_n = parts[2].lower() if len(parts) > 2 else "press"
        if kn not in rigwire.KEY_CODES or st_n not in rigwire.KEY_STATES:
            return f"Invalid key/state. Keys: {', '.join(rigwire.KEY_CODES.keys())}"
        try:
            link.send_key(kn, st_n)
        except PermissionError as e:
            return str(e)
        return f"Sent key {kn} ({st_n})"
    if op == "vfo":
        link.toggle_vfo()
        return "Swapped VFO"
    if op == "reboot":
        arg = parts[1].lower() if len(parts) > 1 else "firmware"
        mode = next((m for m, (_l, alias) in reboot_modes.items() if arg in alias), None)
        if mode is None:
            return "Usage: reboot [firmware|bootloader|recovery]"
        try:
            link.reboot(mode)
        except (PermissionError, RuntimeError) as e:
            return str(e)
        return reboot_modes[mode][0]
    if op == "freq" and len(parts) > 1:
        try:
            mhz = float(parts[1])
        except ValueError:
            return f"Invalid frequency '{parts[1]}'"
        link.set_frequency_hz(int(round(mhz * 1_000_000)))
        return f"Tuned to {link.radio_state['rx_freq_hz'] / 1e6:.4f} MHz"
    if op == "mode" and len(parts) > 1:
        try:
            link.set_modulation(parts[1])
        except ValueError as e:
            return f"{e}. Modes: {', '.join(rigwire.MOD_NAMES.values())}"
        return f"Modulation {link.radio_state['mod_name']}"
    if op == "sql" and len(parts) > 1 and parts[1].isdigit():
        link.set_squelch(int(parts[1]))
        return f"Squelch {link.radio_state['squelch']}"
    if op == "torch":
        val = (parts[1] != "0") if len(parts) > 1 else (not link.torch_on)
        link.set_flashlight(val)
        return f"Flashlight {'ON' if val else 'OFF'}"
    if op == "lock":
        val = (parts[1] != "0") if len(parts) > 1 else (not link.keypad_locked)
        link.set_keypad_lock(val)
        return f"Keypad lock {'ON' if val else 'OFF'}"
    if op == "headless":
        val = (parts[1].lower() not in ("0", "off", "false")) if len(parts) > 1 else (not link.headless)
        link.set_headless(val)
        return f"Headless mode {'ON (LCD & backlight off)' if val else 'OFF (LCD active)'}"
    return f"Unknown command '{op}'. Type 'help'."


def run_emu_command(link: Any, args: list[str]) -> str:
    """Execute one `emu <subcommand>` console command against `farad-emu`."""
    if not link.emu_ctl_port:
        return "Emulator control socket unavailable (connect to a farad-emu tcp:// port)."
    sub = args[0].lower() if args else "status"
    if sub == "status":
        st = link.emu_ctl("status")
        if not st or not st.get("ok"):
            return "Emulator status failed."
        link._apply_emu_status(st)
        temp_c = st.get("mcu_temp_deci_c", 250) / 10.0
        return (
            f"EMU [{st.get('boot_mode', '?')}] {st.get('mips', 0):.1f} MIPS · "
            f"Batt {st.get('battery_mv', 0)} mV · Die {temp_c:.1f} C · "
            f"Torch {'ON' if st.get('flashlight') else 'OFF'} · LED {str(st.get('led', 'off')).upper()} · "
            f"TX {'ON' if st.get('tx_active') else 'OFF'} · "
            f"StackPeak {st.get('stack_peak_used', 0)} B · HF {st.get('hardfault_count', 0)} · "
            f"Flash erases={st.get('flash_erases', 0)} prog={st.get('flash_program_bytes', 0)} B"
        )
    if sub == "temp" and len(args) > 1:
        try:
            deci_c = int(round(float(args[1]) * 10.0))
        except ValueError:
            return "Usage: emu temp <celsius>"
        res = link.emu_ctl("set_temp", deci_c=deci_c)
        return f"Die temperature set to {deci_c / 10.0:.1f} C" if res and res.get("ok") else "Failed"
    if sub == "batt" and len(args) > 1 and args[1].isdigit():
        mv = int(args[1])
        res = link.emu_ctl("set_battery_mv", mv=mv)
        return f"Battery set to {mv} mV" if res and res.get("ok") else "Failed"
    if sub == "rf" and len(args) > 1:
        try:
            rssi = int(args[1])
        except ValueError:
            return "Usage: emu rf <rssi_dbm> [carrier 0|1] [ctcss 0|1] [dcs 0|1]"
        carrier = (args[2] != "0") if len(args) > 2 else (rssi > -110)
        ctcss = (args[3] != "0") if len(args) > 3 else False
        dcs = (args[4] != "0") if len(args) > 4 else False
        res = link.emu_ctl("set_rf", rssi_dbm=rssi, carrier=carrier, ctcss=ctcss, dcs=dcs)
        return f"RF set: {rssi} dBm carrier={int(carrier)} ctcss={int(ctcss)} dcs={int(dcs)}" if res and res.get("ok") else "Failed"
    if sub == "brownout" and len(args) > 1:
        active = args[1].lower() not in ("0", "off", "false")
        res = link.emu_ctl("set_brownout", active=active)
        return f"VDD PVD brownout {'ACTIVE (<2.8V)' if active else 'CLEARED'}" if res and res.get("ok") else "Failed"
    if sub == "powercut" and len(args) > 1:
        writes = -1 if args[1].lower() in ("off", "clear", "none") else int(args[1])
        res = link.emu_ctl("set_power_cut", writes=writes)
        return f"NOR flash power-cut {'CLEARED' if writes < 0 else f'ARMED after {writes} writes'}" if res and res.get("ok") else "Failed"
    if sub == "torch":
        val = (args[1] != "0") if len(args) > 1 else (not link.torch_on)
        link.set_flashlight(val)
        return f"Emulator PC13 flashlight {'ON' if val else 'OFF'}"
    if sub == "knob" and len(args) > 1:
        on = args[1].lower() not in ("0", "off", "false")
        vol = int(args[2]) if len(args) > 2 and args[2].isdigit() else (link.volume_pct or 35)
        link.set_power_knob(on, vol)
        return f"Power knob {'ON' if on else 'OFF'} (vol {vol if on else 0}%)"
    if sub == "chord" and len(args) > 1:
        ms = int(args[2]) if len(args) > 2 and args[2].isdigit() else 1200
        res = link.emu_ctl("press_chord", keys=args[1], hold_ms=ms)
        return f"Chord '{args[1]}' ({ms} ms)" if res and res.get("ok") else "Failed"
    if sub == "reset":
        warm = len(args) > 1 and args[1].lower() == "warm"
        chord = args[2] if len(args) > 2 else (args[1] if len(args) > 1 and args[1].lower() not in ("warm", "cold") else None)
        params: dict[str, Any] = {"warm": warm}
        if chord:
            params["chord"] = chord
            params["hold_ms"] = 1500
        res = link.emu_ctl("reset", **params)
        return f"Emulator reset ({'warm' if warm else 'cold'}): boot_mode={res.get('boot_mode')}" if res and res.get("ok") else "Failed"
    if sub == "usb" and len(args) > 1:
        conn = args[1].lower() not in ("0", "off", "false")
        chg = (args[2].lower() not in ("0", "off", "false")) if len(args) > 2 else False
        res = link.emu_ctl("set_usb", connected=conn, charging=chg)
        return f"USB VBUS={'ON' if conn else 'OFF'} charging={'ON' if chg else 'OFF'}" if res and res.get("ok") else "Failed"
    if sub == "boot" and len(args) > 1:
        res = link.emu_ctl("set_boot_mode", mode=args[1].lower())
        return f"Boot mode switched to {res.get('boot_mode')}" if res and res.get("ok") else "Failed"
    if sub == "halt":
        res = link.emu_ctl("halt")
        return f"CPU halted at PC=0x{int(res.get('pc', 0)):08X}" if res and res.get("ok") else "Failed"
    if sub == "resume":
        res = link.emu_ctl("resume")
        return f"CPU resumed from PC=0x{int(res.get('pc', 0)):08X}" if res and res.get("ok") else "Failed"
    if sub == "step":
        cnt = int(args[1]) if len(args) > 1 and args[1].isdigit() else 1
        res = link.emu_ctl("step", count=cnt)
        return f"Stepped {cnt}: PC=0x{int(res.get('pc', 0)):08X} LR=0x{int(res.get('lr', 0)):08X} MSP=0x{int(res.get('msp', 0)):08X}" if res and res.get("ok") else "Failed"
    if sub == "regs":
        res = link.emu_ctl("regs")
        if not res or not res.get("ok"):
            return "Failed"
        rs = res.get("r", [])
        r_str = " ".join(f"R{i}={int(v):08X}" for i, v in enumerate(rs[:8]))
        return (
            f"PC=0x{int(res.get('pc', 0)):08X} LR=0x{int(res.get('lr', 0)):08X} "
            f"MSP=0x{int(res.get('msp', 0)):08X} xPSR=0x{int(res.get('xpsr', 0)):08X} "
            f"{'[HALTED:' + str(res.get('halt_reason', '')) + ']' if res.get('halted') else '[RUN]'}\n  {r_str}"
        )
    if sub == "bp" and len(args) > 1:
        op_bp = args[1].lower()
        if op_bp == "clear":
            res = link.emu_ctl("bp_clear")
            return "Breakpoints cleared" if res and res.get("ok") else "Failed"
        if op_bp == "list":
            res = link.emu_ctl("bp_list")
            bps = [f"0x{int(a):08X}" for a in (res or {}).get("breakpoints", [])]
            return "Breakpoints: " + (", ".join(bps) if bps else "(none)")
        if op_bp in ("add", "del") and len(args) > 2:
            res = link.emu_ctl(f"bp_{op_bp}", addr=args[2])
            bps = [f"0x{int(a):08X}" for a in (res or {}).get("breakpoints", [])]
            return "Breakpoints: " + (", ".join(bps) if bps else "(none)")
    if sub == "peek" and len(args) > 1:
        length = int(args[2]) if len(args) > 2 and args[2].isdigit() else 32
        res = link.emu_ctl("peek", addr=args[1], len=length)
        return str(res.get("hex", "")) if res and res.get("ok") else "Failed"
    if sub == "poke" and len(args) > 2:
        res = link.emu_ctl("poke", addr=args[1], hex=args[2])
        return f"Wrote {res.get('written', 0)} byte(s) to SRAM" if res and res.get("ok") else "Failed"
    if sub == "load" and len(args) > 1:
        res = link.emu_ctl("load_firmware", path=" ".join(args[1:]))
        return f"Loaded firmware ({res.get('size', 0)} B, VTOR=0x{int(res.get('vtor', 0)):08X})" if res and res.get("ok") else f"Failed: {(res or {}).get('error', '')}"
    return "Usage: emu <status|boot <fw|bl|rec>|halt|resume|step [N]|regs|bp <add|del|clear|list>|peek|poke|load <path>|temp|batt|rf|brownout|powercut|torch|chord|reset|usb>"
