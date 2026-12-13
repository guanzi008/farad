import sys, time; sys.path.insert(0,'.')
import medium as M, stow as S
for size, name in ((2<<20,"UV-K1 2MB"), (4<<20,"K10 Pro 4MB"), (16<<20,"MD-UV380 16MB"), (32<<20,"PLUTO 32MB")):
    geo = M.probe_sfdp.__doc__ and M.Geometry(size_bytes=size, page_bytes=256, erase_bytes=4096,
        erase_types=((4096,0x20),(65536,0xD8)), address_bytes=4 if size>(1<<24) else 3,
        jedec_id=b"", part=name, source="test")
    dev = M.NorFlash(geo)
    t0 = time.time()
    fs = S.Stow.format(dev)
    with fs.txn(): fs.makedirs("/pref"); fs.makedirs("/user"); fs.makedirs("/sys")
    for i in range(300):
        fs.write_file(f"/pref/s{i:03}.cfg", bytes(300))
    with fs.txn(): pass
    m = S.Stow.mount(dev)
    dev.reset_stats(); m2 = S.Stow.mount(dev)
    dt = time.time()-t0
    print("%-14s %6d KB: small unit %3d B, sectors %5d, mount %3d reads, 300 files in %.2fs, check %s"
          % (name, size//1024, 1<<fs.regions[fs._region_of(S.ROLE_SMALL)][3], geo.sector_count,
             dev.ops['read'], dt, "clean" if not m2.check() else m2.check()[:1]))
