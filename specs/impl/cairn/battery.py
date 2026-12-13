import sys, random; sys.path.insert(0,'.')
import medium as M, stow as S

geo = M.from_jedec_id(b"\xef\x40\x15")
print("medium:", geo.describe())

# --- A. 500 random transactions, byte-exact ---
dev = M.NorFlash(geo); fs = S.Stow.format(dev)
with fs.txn(): fs.makedirs("/user"); fs.makedirs("/assets")
rng = random.Random(11); model = {}
for n in range(500):
    with fs.txn():
        name = f"/user/n{n%13}"
        r = rng.random()
        if r < 0.6:
            d = bytes(rng.randrange(256) for _ in range(rng.randint(1,700)))
            fs.write_file(name, d); model[name] = d
        elif r < 0.75 and fs._lookup(name):
            fs.unlink(name); model.pop(name, None)
        elif fs._lookup(name):
            a = b"y"*rng.randint(1,40); fs.append(name, a); model[name] += a
m = S.Stow.mount(dev)
ok = all(k in model and m.read_file(k) == v for k, v in model.items())
print("A. 500 random txns: %d files, check %s, byte-exact %s" % (len(model), m.check() or "clean", ok))

# --- B. crash matrix ---
def build(dev):
    fs = S.Stow.format(dev)
    with fs.txn(): fs.makedirs("/user")
    for i in range(6):
        with fs.txn(): fs.write_file(f"/user/base{i}", bytes([i])*300)
    return fs
rng = random.Random(2); out = {"committed":0, "rolled_back":0}; viol = []
for trial in range(80):
    dev = M.NorFlash(geo); fs = build(dev)
    before = {f"/user/base{i}": fs.read_file(f"/user/base{i}") for i in range(6)}
    fs.dev.fail_after = dev._writes + rng.randint(0, 45)
    try:
        with fs.txn():
            fs.write_file("/user/new1", b"1"*400)
            fs.write_file("/user/new2", b"2"*5000)
            fs.unlink("/user/base3")
        st = "committed"
    except IOError:
        st = "crashed"
    fs.dev.fail_after = None
    try: m = S.Stow.mount(dev)
    except S.StowError as e: viol.append(("mount", trial, str(e))); continue
    if m.check(): viol.append(("check", trial, m.check()[:2]))
    names = set(m.readdir("/user"))
    if st == "crashed":
        if {"new1","new2"} & names or "base3" not in names:
            viol.append(("half-commit", trial, sorted(names)))
        else: out["rolled_back"] += 1
    else: out["committed"] += 1
    for p, v in before.items():
        if p.endswith("base3"): continue
        try:
            if m.read_file(p) != v: viol.append(("content", trial, p))
        except S.StowError: viol.append(("missing", trial, p))
print("B. 80 crash points: %s, violations %d" % (out, len(viol)))
for v in viol[:5]: print("   ", v)

# --- C. density and wear on 200 small files ---
dev = M.NorFlash(geo); fs = S.Stow.format(dev)
with fs.txn(): fs.makedirs("/assets")
erases = []
orig = M.NorFlash.erase
M.NorFlash.erase = lambda self, sec: (erases.append(sec), orig(self, sec))[1]
for i in range(200):
    with fs.txn(): fs.write_file(f"/assets/a{i:03}.fnt", bytes([i%251])*120)
M.NorFlash.erase = orig
sm = fs._region_of(S.ROLE_SMALL)
print("C. 200 x 120 B = %d B payload: %d B of medium (%.2fx), %d erases (KFS2: 819,200 B, 200 erases)"
      % (200*120, fs.used_units(sm)*64, fs.used_units(sm)*64/(200*120), len(erases)))

# --- D. mount cost, before and after a checkpoint ---
dev.reset_stats(); m = S.Stow.mount(dev)
print("D. mount with %d files: %d reads, %d bytes" % (len(m.readdir("/assets")), dev.ops['read'], dev.bytes['read']))
cp = m.checkpoint()
dev.reset_stats(); m2 = S.Stow.mount(dev)
print("   after checkpoint %s: %d reads, %d bytes, %d files, check %s"
      % (cp, dev.ops['read'], dev.bytes['read'], len(m2.readdir("/assets")), m2.check() or "clean"))

# --- E. big files and slots ---
dev = M.NorFlash(geo); fs = S.Stow.format(dev)
with fs.txn():
    fs.makedirs("/apps")
    fs.write_file("/apps/big.bin", bytes(range(256))*200)      # 51,200 B
m = S.Stow.mount(dev)
print("E. 51,200 B file: %d extents, exact %s" % (len(m._object("/apps/big.bin").extents),
      m.read_file("/apps/big.bin") == bytes(range(256))*200))
