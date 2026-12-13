"""Every kind of thing a radio actually has to run, described in the format.

The layers below are the framework ones — long-lived daemons, deadline-bound
audio, privileged singletons — and *they* are what a format has to be able to
describe, because a UI app is the easy case. This module builds one package per
scenario with the fields the spec now has (role, startup contract, interfaces,
metadata package) and runs each through the reader and the admission planner, so
every claim about "KRX can describe a daemon / a driver / a supervisor" is an
object that was written, read back and ordered rather than a paragraph.

The twelve scenarios, and the thing each one proves the format can say:

  1. `logd`        daemon        outlives every app, publishes a log interface
  2. `audio`       daemon        deadline-bound, pinned buffers, critical for RX
  3. `dsp`         service       consumes audio, publishes a narrow interface
  4. `scanner`     agent         opportunistic, no deadline, yields
  5. `driver-rf`   driver        may extend boot, owns a device window
  6. `sup`         orchestrator  starts and supervises, the only supervisor cap
  7. `settings`    app           foreground, own preference store, own stack
  8. `cron`        job           scheduled, declared budget, retried
  9. `hook-ptt`    extension     patches a hook, publishes nothing, no code image
 10. `codec-plug`  middleware    between the codec and the DAC, buffers
 11. `dfu`         tool          one-shot, blocks boot by design, exits
 12. `ota-agent`   agent         flashes a package then runs it (install-time)

Twelve is the number that matters: it is more package kinds in one set than many
radios have packages at all, and the whole set has to *order* without a cycle.
"""

import container as K
import metapkg as MP
import runtime as RT

MB = 1 << 20
KB = 1 << 10


def _pkg(name, role, stack, budget, ifaces, flags=0, meta=(), data=b"", code=b""):
    """One package: code, its startup record, its metadata, and any data blobs.

    Layout is computed the way a packer must: every resident entry gets the next
    free offset in directory order, and executable content is 4-aligned. The
    writer does not get to guess and the reader does not get to repair — the
    entries have to tile the payload, so the offsets are assigned here.
    """
    st = RT.Startup(role, stack, budget, ifaces, flags)
    rec = K.startup_pack(st, st.interfaces)
    code = code or b"\x70\x47"
    secs = [
        K.Sec(K.K_CONTENT, K.R_CODE, K.W_FILE, 0, K.F_EXEC | K.F_PINNED,
              len(code), len(code), 0),
        K.Sec(K.K_CONTENT, K.R_STARTUP, K.W_FILE, 0, 0, len(rec), len(rec), 0),
    ]
    body = bytearray(code)
    secs[1].aux = len(body)
    body += rec
    if data:
        secs.append(K.Sec(K.K_CONTENT, K.R_DATA, K.W_FILE, 0, K.F_WRITE,
                          len(data), len(data), len(body)))
        body += data
    body = bytes(body)
    m = MP.Package().set(MP.F_NAME, name).set(MP.F_ROLE, role)
    for k, v in meta:
        m.set(k, v)
    blob = m.pack()
    meta_tlv = K.meta_pack([(1, name.encode()), (32, blob)])
    secs.append(K.Sec(K.K_METADATA, K.R_META, K.W_SIBLING, 3, 0, len(meta_tlv), 0, 0))
    return K.emit(secs, body, meta=meta_tlv), st


def build():
    """The twelve packages, as bytes and as contracts, keyed by handle."""
    out, contracts = {}, {}
    I = RT.Iface

    f, st = _pkg("driver-rf", RT.R_DRIVER, 1024, 100, [
        I(0x0100, 1, 0, RT.D_PUBLISH),
        I(0x0101, 1, 0, RT.D_PUBLISH)], RT.Startup.S_MAY_BLOCK_BOOT,
        meta=[(MP.F_CHIP, "py32f071"), (MP.F_BOARD, "uv-k1")], code=b"\x70\x47" * 32)
    out[0x01], contracts[0x01] = f, st

    f, st = _pkg("logd", RT.R_DAEMON, 768, 200, [
        I(0x0200, 1, 2, RT.D_PUBLISH),
        I(0x0100, 1, 1, RT.D_CONSUME, RT.I_CRITICAL)],
        meta=[(MP.F_PREFS, {0: 1024}), (MP.F_BUDGET, {0: 2000})], code=b"\x70\x47" * 16)
    out[0x02], contracts[0x02] = f, st

    f, st = _pkg("audio", RT.R_DAEMON, 1536, 200, [
        I(0x0201, 1, 1, RT.D_PUBLISH),
        I(0x0200, 1, 2, RT.D_CONSUME, RT.I_CRITICAL),
        I(0x0100, 1, 1, RT.D_CONSUME, RT.I_CRITICAL)],
        meta=[(MP.F_WINDOW, {0: (1024, 4), 4: (512, 4)}),
              (MP.F_PIN, {0: 4096}), (MP.F_LOCK, {0: 1}),
              (MP.F_LATENCY, {0: 600}), (MP.F_BUDGET, {2: 8192})],
        data=b"\xa5" * 2048, code=b"\x70\x47" * 48)
    out[0x03], contracts[0x03] = f, st

    f, st = _pkg("dsp", RT.R_SERVICE, 1024, 50, [
        I(0x0202, 1, 0, RT.D_PUBLISH),
        I(0x0201, 1, 1, RT.D_CONSUME, RT.I_CRITICAL)],
        meta=[(MP.F_BUDGET, {4: 1200})], code=b"\x70\x47" * 64)
    out[0x04], contracts[0x04] = f, st

    f, st = _pkg("codec-plug", RT.R_MIDDLEWARE, 512, 100, [
        I(0x0203, 1, 0, RT.D_PUBLISH),
        I(0x0202, 1, 0, RT.D_CONSUME, RT.I_CRITICAL),
        I(0x0201, 1, 0, RT.D_CONSUME)],
        meta=[(MP.F_BUDGET, {2: 4096})], code=b"\x70\x47" * 24)
    out[0x05], contracts[0x05] = f, st

    f, st = _pkg("scanner", RT.R_AGENT, 512, 0, [
        I(0x0100, 1, 0, RT.D_CONSUME, RT.I_OPTIONAL)],
        RT.Startup.S_YIELDABLE,
        meta=[(MP.F_BUDGET, {5: 3000})], code=b"\x70\x47" * 40)
    out[0x06], contracts[0x06] = f, st

    f, st = _pkg("settings", RT.R_APP, 2048, 0, [
        I(0x0203, 1, 0, RT.D_CONSUME, RT.I_CRITICAL),
        I(0x0200, 1, 0, RT.D_CONSUME, RT.I_OPTIONAL)],
        meta=[(MP.F_PREFS, {1: 2048, 2: 512}),
              (MP.F_CAPS, 0x0000_0110)], code=b"\x70\x47" * 96)
    out[0x07], contracts[0x07] = f, st

    f, st = _pkg("sup", RT.R_ORCHESTRATOR, 512, 500, [
        I(0x0300, 1, 0, RT.D_BOTH)], 0,
        meta=[(MP.F_CAPS, 0x0020_0000)], code=b"\x70\x47" * 20)
    out[0x08], contracts[0x08] = f, st

    f, st = _pkg("cron", RT.R_JOB, 256, 0, [
        I(0x0200, 1, 0, RT.D_CONSUME)],
        meta=[(MP.F_BUDGET, {0: 1000})], code=b"\x70\x47" * 8)
    out[0x09], contracts[0x09] = f, st

    # an extension has no code image of its own: it is a table of hook points
    ext = RT.Startup(RT.R_EXTENSION, 256, 0, [
        I(0x0200, 1, 0, RT.D_CONSUME, RT.I_FALLBACK)])
    rec = K.startup_pack(ext, ext.interfaces)
    m = MP.Package().set(MP.F_NAME, "hook-ptt").set(MP.F_ROLE, RT.R_EXTENSION)
    tlv = K.meta_pack([(1, b"hook-ptt"), (32, m.pack())])
    secs = [K.Sec(K.K_CONTENT, K.R_STARTUP, K.W_FILE, 0, 0, len(rec), len(rec), 0),
            K.Sec(K.K_METADATA, K.R_META, K.W_SIBLING, 3, 0, len(tlv), 0, 0)]
    out[0x0A] = K.emit(secs, rec, meta=tlv)
    contracts[0x0A] = ext

    f, st = _pkg("dfu", RT.R_TOOL, 512, 0, [], RT.Startup.S_MAY_BLOCK_BOOT,
                 meta=[(MP.F_CAPS, 0x8000_0000)], code=b"\x70\x47" * 12)
    out[0x0B], contracts[0x0B] = f, st

    f, st = _pkg("ota-agent", RT.R_AGENT, 768, 0, [
        I(0x0100, 1, 0, RT.D_CONSUME)],
        meta=[(MP.F_BUDGET, {3: 65536})], code=b"\x70\x47" * 56)
    out[0x0C], contracts[0x0C] = f, st
    return out, contracts


def measure():
    """Read every package, admit the set, and report what the format decided."""
    files, contracts = build()
    read = {}
    for h, b in files.items():
        info = K.read(b)
        read[h] = info
    order, refusals = RT.admit(contracts)
    cost = RT.boot_cost(contracts, order)

    sizes = {h: len(b) for h, b in files.items()}
    startup_bytes = {h: info["startup"] is not None for h, info in read.items()}
    declared = {h: info["startup"].role if info["startup"] else None
                for h, info in read.items()}
    # a no-heap loader's view: what it must hold per resident package
    resident = [h for h in order if RT.ROLE_LIFETIME[contracts[h].role] == "resident"]
    rss = {h: contracts[h].stack + sum(
        s.stored for s in read[h]["sections"]
        if s.role == K.R_CODE and s.flags & K.F_PINNED) for h in resident}

    return dict(
        packages=len(files),
        total_bytes=sum(sizes.values()),
        order=order,
        roles=[RT.ROLE_NAME[contracts[h].role] for h in order],
        refusals=[str(r) for r in refusals],
        cost=cost,
        resident=resident,
        resident_stack=sum(contracts[h].stack for h in resident),
        resident_rss=sum(rss.values()),
        biggest=max(sizes.values()),
        with_startup=sum(1 for v in startup_bytes.values() if v),
        declared_ok=all(declared[h] == contracts[h].role for h in read),
        streams=[h for h, info in read.items()
                 if any(s.where != K.W_FILE for s in info["sections"])],
        writable=[h for h, info in read.items()
                  if any(s.flags & K.F_WRITE for s in info["sections"])],
        interfaces=sum(len([i for i in c.interfaces if c]) for c in contracts.values()),
        critical_edges=sum(len(c.critical()) for c in contracts.values()),
    )
