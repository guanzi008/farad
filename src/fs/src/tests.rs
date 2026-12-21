//! Host Test Suite for KernFS v2 (Power-Cut Fuzz, Wear Leveling, Large Files, Directories, Bad Blocks).

extern crate std;
use std::vec;
use std::vec::Vec;

use crate::device::{BlockDevice, FsError};
use crate::format::BlockHeader;
use crate::fs::KernFS;
use crypto::crc::CrcEngine;

struct SmallFlash {
    data: [u8; 16 * 4096],
    program_ops: usize,
    fail_on_op: Option<usize>,
    fail_erase_block: Option<usize>,
}

impl SmallFlash {
    fn new() -> Self {
        Self {
            data: [0xFF; 16 * 4096],
            program_ops: 0,
            fail_on_op: None,
            fail_erase_block: None,
        }
    }
}

impl BlockDevice for SmallFlash {
    const TOTAL_BLOCKS: usize = 16;

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
        if offset + data.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        self.program_ops += 1;
        if let Some(cut) = self.fail_on_op
            && self.program_ops >= cut
        {
            return Err(FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
        let block = sector_addr / Self::BLOCK_SIZE;
        if self.fail_erase_block == Some(block) {
            return Err(FsError::IoError);
        }
        let start = sector_addr;
        let end = start + Self::BLOCK_SIZE;
        if end > self.data.len() {
            return Err(FsError::IoError);
        }
        self.data[start..end].fill(0xFF);
        Ok(())
    }
}

struct FullFlash {
    data: Vec<u8>,
}

impl FullFlash {
    fn new() -> Self {
        Self {
            data: vec![0xFF; 512 * 4096],
        }
    }
}

impl BlockDevice for FullFlash {
    const TOTAL_BLOCKS: usize = 512;

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
        if offset + data.len() > self.data.len() {
            return Err(FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError> {
        let start = sector_addr;
        let end = start + Self::BLOCK_SIZE;
        if end > self.data.len() {
            return Err(FsError::IoError);
        }
        self.data[start..end].fill(0xFF);
        Ok(())
    }
}

#[test]
fn test_inline_direct_indirect_and_read_file_at() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // 1. Inline (<= 16 B, 0 data pages)
    fs.write_file("/pref/small.cfg", b"hello_inline").unwrap();
    let mut out = [0u8; 32];
    let n = fs
        .read_file_at("/pref/small.cfg", 6, &mut out[..6])
        .unwrap();
    assert_eq!(&out[..n], b"inline");

    // 2. Direct (256 B) + partial CoW write_at
    let mut big = [0u8; 1024];
    for (i, b) in big.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(3);
    }
    fs.write_file("/user/channels.ch", &big).unwrap();
    fs.write_at("/user/channels.ch", 300, b"PATCH").unwrap();

    let mut read_back = [0u8; 1024];
    assert_eq!(
        fs.read_file("/user/channels.ch", &mut read_back).unwrap(),
        1024
    );
    assert_eq!(&read_back[300..305], b"PATCH");
    assert_eq!(&read_back[..300], &big[..300]);
    assert_eq!(&read_back[305..], &big[305..]);

    // Remount preserves all files across reboot
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    let mut s_out = [0u8; 16];
    assert_eq!(fs2.read_file("/pref/small.cfg", &mut s_out).unwrap(), 12);
    assert_eq!(&s_out[..12], b"hello_inline");
    assert_eq!(
        fs2.read_file("/user/channels.ch", &mut read_back).unwrap(),
        1024
    );
    assert_eq!(&read_back[300..305], b"PATCH");
}

#[test]
fn test_stat_info_distinguishes_files_and_dirs() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.create_dir("/apps").unwrap();
    fs.write_file("/apps/demo.pkg", &[0xA5; 42]).unwrap();

    assert_eq!(fs.stat_info("/apps").unwrap(), (0, true));
    assert_eq!(fs.stat_info("/apps/demo.pkg").unwrap(), (42, false));
    assert_eq!(fs.stat_info("/missing"), Err(FsError::NotFound));
}

#[test]
fn test_directories_metadata_rename_and_remove() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    fs.create_dir("/user/vault").unwrap();
    fs.write_file("/user/vault/note.txt", b"secret_note_payload_123456")
        .unwrap();
    fs.set_permission("/user/vault/note.txt", 0x08).unwrap();

    fs.rename("/user/vault/note.txt", "/user/renamed.txt")
        .unwrap();
    assert!(!fs.exists("/user/vault/note.txt"));
    assert_eq!(fs.get_permission("/user/renamed.txt").unwrap(), 0x08);

    let mut items = 0usize;
    fs.list_dir("/user", 0, &mut |_name, _sz, _perm, _dir, _ino| {
        items += 1;
        true
    })
    .unwrap();
    assert_eq!(items, 2); // vault dir + renamed.txt

    // Non-empty dir delete denied; empty dir delete succeeds
    fs.write_file("/user/vault/x", b"1").unwrap();
    assert_eq!(fs.remove("/user/vault"), Err(FsError::AccessDenied));
    fs.remove("/user/vault/x").unwrap();
    fs.remove("/user/vault").unwrap();
}

#[test]
fn test_power_cut_fuzz_every_program_op() {
    let mut base = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut base);
        fs.format(None).unwrap();
        fs.write_file("/pref/a.cfg", b"v1_payload_keep_safe")
            .unwrap();
        fs.write_file("/user/b.dat", &[0xA5; 600]).unwrap();
    }

    // Determine how many program ops an update takes
    let op_count = {
        let mut probe = SmallFlash::new();
        probe.data = base.data;
        {
            let mut fs = KernFS::new(&mut probe);
            fs.mount().unwrap();
            fs.dev.program_ops = 0;
            fs.write_file("/pref/a.cfg", b"v2_new_payload_value!")
                .unwrap();
        }
        probe.program_ops
    };
    assert!(op_count >= 3);

    // Cut power after EVERY possible program op from 1..=op_count and verify volume always mounts with valid v1 OR v2!
    for cut_at in 1..=op_count {
        let mut flash = SmallFlash::new();
        flash.data = base.data;
        flash.fail_on_op = Some(cut_at);
        {
            let mut fs = KernFS::new(&mut flash);
            fs.mount().unwrap();
            let _ = fs.write_file("/pref/a.cfg", b"v2_new_payload_value!");
        }
        flash.fail_on_op = None;
        let mut fs2 = KernFS::new(&mut flash);
        fs2.mount().unwrap();
        let mut out = [0u8; 64];
        let n = fs2.read_file("/pref/a.cfg", &mut out).unwrap();
        let got = &out[..n];
        assert!(
            got == b"v1_payload_keep_safe" || got == b"v2_new_payload_value!",
            "power cut at op {cut_at} corrupted /pref/a.cfg: {:?}",
            got
        );
        // Untouched file must also stay 100% intact
        let mut bout = [0u8; 600];
        assert_eq!(fs2.read_file("/user/b.dat", &mut bout).unwrap(), 600);
        assert!(bout.iter().all(|&b| b == 0xA5));
    }
}

#[test]
fn test_format_resurrection_prevented_by_epoch() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        for _ in 0..10 {
            fs.write_file("/user/ghost.txt", b"old_epoch_data").unwrap();
        }
    }
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    assert!(!fs.exists("/user/ghost.txt"));
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    assert!(!fs2.exists("/user/ghost.txt"));
}

#[test]
fn test_bit_rot_detection_on_data_page() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();
        let payload = [0x5Au8; 300];
        fs.write_file("/user/rot.bin", &payload).unwrap();
    }

    // Flip a bit in a committed data page payload on flash
    let mut corrupted = false;
    for b in 2..16 {
        let base = b * 4096;
        if &flash.data[base..base + 4] == b"K2BL" {
            for s in 1..=15 {
                let tag_off = base + s * 16;
                if flash.data[tag_off + 8] == 0x3F && flash.data[tag_off + 9] == 1 {
                    flash.data[base + s * 256 + 10] ^= 0x01;
                    corrupted = true;
                    break;
                }
            }
        }
        if corrupted {
            break;
        }
    }
    assert!(corrupted);

    let mut fs = KernFS::new(&mut flash);
    fs.mount().unwrap();
    let mut out = [0u8; 300];
    assert_eq!(
        fs.read_file("/user/rot.bin", &mut out),
        Err(FsError::CorruptedData)
    );
}

#[test]
fn test_bad_block_retirement_and_append_ring_log() {
    let mut flash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut flash);
        fs.format(None).unwrap();

        // Test append and cyclic ring log
        fs.append_file("/log/events.log", b"ev1:").unwrap();
        fs.append_file("/log/events.log", b"ev2:").unwrap();
        let mut buf = [0u8; 16];
        let n = fs.read_file("/log/events.log", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"ev1:ev2:");

        for i in 0..8u8 {
            fs.write_ring("/log/ring.bin", 300, &[i; 64]).unwrap();
        }
        assert!(fs.file_size("/log/ring.bin").unwrap() <= 300);
    }

    // Inject erase failure on block 5 during GC/writes
    flash.fail_erase_block = Some(5);
    let mut fs = KernFS::new(&mut flash);
    fs.mount().unwrap();
    for i in 0..40u8 {
        let _ = fs.write_file("/user/churn.dat", &[i; 300]);
    }
    // Filesystem remains usable and intact
    fs.write_file("/user/churn.dat", b"survives_bad_block_payload")
        .unwrap();
    let mut check = [0u8; 32];
    let n = fs.read_file("/user/churn.dat", &mut check).unwrap();
    assert_eq!(&check[..n], b"survives_bad_block_payload");
}

#[test]
fn test_wear_leveling_ratio_under_heavy_rewrites() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    for i in 0..300u32 {
        fs.write_file("/pref/churn.bin", &[i as u8; 512]).unwrap();
    }

    let mut min_ec = u32::MAX;
    let mut max_ec = 0u32;
    for b in 2..16 {
        let hdr = BlockHeader::from_bytes(&flash.data[b * 4096..b * 4096 + 16]);
        min_ec = min_ec.min(hdr.erase_count);
        max_ec = max_ec.max(hdr.erase_count);
    }
    assert!(min_ec >= 1);
    assert!(
        max_ec * 2 <= min_ec * 3 + 3,
        "wear spread too wide: min={min_ec}, max={max_ec}"
    );
}

#[test]
fn test_large_volume_1000_files_and_double_indirect_file() {
    let mut flash = FullFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // Write a 96 KB double-indirect file (> 32 KB single indirect limit)
    let mut large = [0u8; 96 * 1024];
    for (i, b) in large.iter_mut().enumerate() {
        *b = (i ^ (i >> 8)) as u8;
    }
    fs.write_file("/apps/waterfall.pkg", &large).unwrap();

    let mut verify = [0u8; 96 * 1024];
    assert_eq!(
        fs.read_file("/apps/waterfall.pkg", &mut verify).unwrap(),
        large.len()
    );
    assert_eq!(CrcEngine::crc32(&verify), CrcEngine::crc32(&large));

    // Create 1,000 files across chained MetaIdx pages
    for i in 0..1000usize {
        let mut path = [0u8; 16];
        path[..7].copy_from_slice(b"/dir/f_");
        path[7] = b'0' + ((i / 100) % 10) as u8;
        path[8] = b'0' + ((i / 10) % 10) as u8;
        path[9] = b'0' + (i % 10) as u8;
        let p = core::str::from_utf8(&path[..10]).unwrap();
        fs.write_file(p, &[(i & 0xFF) as u8; 8]).unwrap();
    }

    let mut listed = 0usize;
    let returned = fs
        .list_dir("/dir", 0, &mut |_, _, _, _, _| {
            listed += 1;
            true
        })
        .unwrap();
    assert_eq!(listed, 1000);
    assert_eq!(returned, 1000);

    // Remount and verify 1000th file + 96 KB double-indirect file
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    let mut tiny = [0u8; 8];
    assert_eq!(fs2.read_file("/dir/f_999", &mut tiny).unwrap(), 8);
    assert_eq!(tiny, [(999usize & 0xFF) as u8; 8]);
    assert_eq!(
        fs2.read_file("/apps/waterfall.pkg", &mut verify).unwrap(),
        large.len()
    );
    assert_eq!(CrcEngine::crc32(&verify), CrcEngine::crc32(&large));
}

#[test]
fn test_list_dir_returns_exact_count_and_nested_dir() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/user/splash/demo_01.rle", b"RLE1").unwrap();
    fs.write_file("/user/splash/second.img", b"IMG2").unwrap();
    fs.write_file("/user/splash/deleted.rle", b"DEL3").unwrap();
    fs.remove("/user/splash/deleted.rle").unwrap();

    let mut seen = 0usize;
    let count = fs
        .list_dir("/user/splash", 0, &mut |_name, _sz, _perm, is_dir, _ino| {
            assert!(!is_dir);
            seen += 1;
            true
        })
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(seen, 2);
}

#[test]
fn test_mount_restores_active_files_and_rename_safety() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/a/one.txt", b"1").unwrap();
    fs.write_file("/a/two.txt", b"22").unwrap();
    fs.write_file("/a/tmp.txt", b"333").unwrap();
    fs.remove("/a/tmp.txt").unwrap();
    assert_eq!(fs.stats().active_files, 2);

    // Remount from flash and verify active_files is restored from live non-dir inodes.
    let mut fs2 = KernFS::new(&mut flash);
    fs2.mount().unwrap();
    assert_eq!(fs2.stats().active_files, 2);

    // Prevent directory self-nesting cycle (/a -> /a/sub).
    assert_eq!(fs2.rename("/a", "/a/sub"), Err(FsError::InvalidPath));

    // Rename must invalidate hot cache so old path resolves NotFound cleanly.
    fs2.rename("/a/one.txt", "/a/moved.txt").unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(
        fs2.read_file("/a/one.txt", &mut buf),
        Err(FsError::NotFound)
    );
    assert_eq!(fs2.read_file("/a/moved.txt", &mut buf).unwrap(), 1);
}

#[test]
fn test_write_at_streaming_large_files_and_gc_promotion() {
    let mut flash = FullFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();

    // 1. write_at on missing file at non-zero offset creates zero-filled prefix.
    fs.write_at("/user/sparse.bin", 300, b"TAIL").unwrap();
    assert_eq!(fs.file_size("/user/sparse.bin").unwrap(), 304);
    let mut sparse = vec![0u8; 304];
    assert_eq!(fs.read_file("/user/sparse.bin", &mut sparse).unwrap(), 304);
    assert!(sparse[..300].iter().all(|&b| b == 0));
    assert_eq!(&sparse[300..304], b"TAIL");

    // 2. Stream a 192 KiB file in 96-byte write_at chunks (crosses inline->direct->single_indirect & 6 L1 index pages).
    let big_size = 192 * 1024;
    let payload: Vec<u8> = (0..big_size)
        .map(|i| ((i * 31 + (i >> 8) * 17) & 0xFF) as u8)
        .collect();
    fs.write_file("/apps/huge_app.pkg", &[]).unwrap();
    let mut off = 0usize;
    while off < big_size {
        let end = (off + 96).min(big_size);
        fs.write_at("/apps/huge_app.pkg", off, &payload[off..end])
            .unwrap();
        off = end;
    }
    assert_eq!(fs.file_size("/apps/huge_app.pkg").unwrap(), big_size);
    let mut readback = vec![0u8; big_size];
    let mut r_off = 0usize;
    while r_off < big_size {
        let got = fs
            .read_file_at("/apps/huge_app.pkg", r_off, &mut readback[r_off..])
            .unwrap();
        assert!(got > 0);
        r_off += got;
    }
    assert_eq!(readback, payload);

    // 3. Reject single-indirect ceiling > 384 KiB (12 L1 roots) cleanly without orphan corruption.
    assert_eq!(
        fs.write_at("/apps/huge_app.pkg", 384 * 1024, b"X"),
        Err(FsError::CapacityFull)
    );
    assert_eq!(fs.file_size("/apps/huge_app.pkg").unwrap(), big_size);

    // 4. Verify list_dir reports exact non-zero sizes for huge & small files.
    let mut seen_huge = 0usize;
    fs.list_dir("/apps", 0, &mut |name, sz, _, is_dir, _ino| {
        if name == "huge_app.pkg" {
            assert!(!is_dir);
            seen_huge = sz;
        }
        true
    })
    .unwrap();
    assert_eq!(seen_huge, big_size);

    // 5. Force GC during DEPTH_DIRECT -> DEPTH_SINGLE_INDIRECT promotion.
    let mut sflash = SmallFlash::new();
    let mut sfs = KernFS::new(&mut sflash);
    sfs.format(None).unwrap();
    let init_2k: Vec<u8> = (0..2048).map(|i| (i & 0xFF) as u8).collect();
    sfs.write_file("/user/promo.bin", &init_2k).unwrap();
    // Exhaust free blocks with churn so promoting past 2048 B must trigger GC mid-promotion.
    for round in 0..80u8 {
        sfs.write_file("/user/churn.bin", &[round; 256]).unwrap();
    }
    sfs.write_at("/user/promo.bin", 2048, b"PROMOTED_PAST_2K")
        .unwrap();
    let mut out = vec![0u8; 2064];
    assert_eq!(sfs.read_file("/user/promo.bin", &mut out).unwrap(), 2064);
    assert_eq!(&out[..2048], &init_2k[..]);
    assert_eq!(&out[2048..2064], b"PROMOTED_PAST_2K");
}

#[test]
fn test_file_extents_indirect_physical_walk() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();
    fs.create_dir("/boot").unwrap();
    let mut payload = [0u8; 4096];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i * 37) ^ (i >> 4)) as u8;
    }
    fs.write_file("/boot/test.xfw", &payload).unwrap();

    let mut l1 = [0u16; 8];
    let (depth, size) = fs.file_extents("/boot/test.xfw", &mut l1).unwrap();
    assert_eq!(depth, crate::format::DEPTH_SINGLE_INDIRECT);
    assert_eq!(size, 4096);
    assert_ne!(l1[0], 0);

    // Simulate bare-metal SPI2 read directly from raw flash backing store via L1 extents
    let raw = &fs.dev.data;
    for lpage in 0u16..16u16 {
        let idx_page = l1[(lpage >> 7) as usize] as usize;
        let idx_off = (idx_page << 8) + (((lpage & 0x7F) as usize) << 1);
        let phys = u16::from_le_bytes([raw[idx_off], raw[idx_off + 1]]) as usize;
        assert_ne!(phys, 0);
        let page_bytes = &raw[(phys << 8)..(phys << 8) + 256];
        let off = (lpage as usize) << 8;
        assert_eq!(page_bytes, &payload[off..off + 256]);
    }
}

#[test]
fn test_list_dir_ino_reads_match_path_reads() {
    let mut flash = SmallFlash::new();
    let mut fs = KernFS::new(&mut flash);
    fs.format(None).unwrap();
    fs.write_file("/apps/alpha.pkg", b"ALPHA_PAYLOAD").unwrap();
    fs.write_file("/apps/beta.mod", b"BETA").unwrap();
    fs.write_file("/apps/gamma.pkg", b"GAMMA_SECRET").unwrap();
    fs.set_permission("/apps/gamma.pkg", crate::format::ATTR_ENCRYPTED)
        .unwrap();

    let mut inos = [(0u16, [0u8; 20], 0usize); 3];
    let mut n = 0usize;
    fs.list_dir("/apps", 0, &mut |name, _sz, _perm, _dir, ino| {
        inos[n].0 = ino;
        inos[n].1[..name.len()].copy_from_slice(name.as_bytes());
        inos[n].2 = name.len();
        n += 1;
        true
    })
    .unwrap();
    assert_eq!(n, 3);
    // Inode-cursor resume: one entry per call walks the same children in the same order.
    let mut cursor = 0u16;
    for &(ino, _, _) in &inos[..n] {
        let mut got = 0u16;
        fs.list_dir("/apps", cursor, &mut |_, _, _, _, i| {
            got = i;
            false
        })
        .unwrap();
        assert_eq!(got, ino);
        cursor = got + 1;
    }
    assert_eq!(
        fs.list_dir("/apps", cursor, &mut |_, _, _, _, _| true)
            .unwrap(),
        0
    );
    for &(ino, name, len) in &inos[..n] {
        let mut path = [0u8; 32];
        path[..6].copy_from_slice(b"/apps/");
        path[6..6 + len].copy_from_slice(&name[..len]);
        let p = core::str::from_utf8(&path[..6 + len]).unwrap();
        let mut by_ino = [0u8; 16];
        if p == "/apps/gamma.pkg" {
            // Encrypted payloads stay sealed through the inode fast path too.
            assert_eq!(
                fs.read_ino_at(ino, 0, &mut by_ino),
                Err(FsError::EncryptedNoKey)
            );
            continue;
        }
        let mut by_path = [0u8; 16];
        let a = fs.read_ino_at(ino, 0, &mut by_ino).unwrap();
        let b = fs.read_file_at(p, 0, &mut by_path).unwrap();
        assert_eq!(a, b);
        assert_eq!(by_ino[..a], by_path[..b]);
    }
}

#[test]
fn test_read_ino_at_and_page_cache_coherence() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();

    // Create a >3 KiB DEPTH_SINGLE_INDIRECT file (like .lng / .fnt packs)
    let mut data = [0u8; 4096];
    for (i, b) in data.iter_mut().enumerate() {
        *b = ((i * 13) ^ (i >> 5)) as u8;
    }
    fs.write_file("/user/ja.lng", &data).unwrap();
    fs.lookup_inode("/user/ja.lng").unwrap();
    let ino = fs.cur_ino();
    assert!(ino >= 2);

    // Repeated 8-byte binary-search-style probes within the same 256B page hit the cache
    let mut probe = [0u8; 8];
    for off in [16usize, 64, 128, 240, 1024, 1040, 1048, 3840, 4088] {
        assert_eq!(fs.read_ino_at(ino, off, &mut probe).unwrap(), 8);
        assert_eq!(&probe, &data[off..off + 8]);
    }

    // Partial write_at updates page and invalidates read cache cleanly
    let patch = *b"PATCHED!";
    fs.write_at("/user/ja.lng", 1040, &patch).unwrap();
    assert_eq!(fs.read_ino_at(ino, 1040, &mut probe).unwrap(), 8);
    assert_eq!(&probe, &patch);

    // Full overwrite preserves inode and reflects new bytes immediately
    let mut data2 = [0xAAu8; 4096];
    data2[1040..1048].copy_from_slice(b"UPDATED!");
    fs.write_file("/user/ja.lng", &data2).unwrap();
    assert_eq!(fs.read_ino_at(ino, 1040, &mut probe).unwrap(), 8);
    assert_eq!(&probe, b"UPDATED!");

    // Deleting file invalidates inode cleanly
    fs.remove("/user/ja.lng").unwrap();
    assert_eq!(fs.read_ino_at(ino, 0, &mut probe), Err(FsError::NotFound));
}

#[test]
fn test_coalesced_direct_dma_reads_and_cur_inode_extents() {
    let mut sflash = SmallFlash::new();
    let mut fs = KernFS::new(&mut sflash);
    fs.format(None).unwrap();

    let mut payload = [0u8; 5120];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = ((i * 29) ^ (i >> 3) ^ 0x5A) as u8;
    }
    fs.write_file("/user/big.pkg", &payload).unwrap();
    fs.lookup_inode("/user/big.pkg").unwrap();

    let mut l1 = [0u16; crate::format::MAX_L1_ROOTS];
    let (ino, depth, size) = fs.cur_inode_extents(&mut l1).expect("extents");
    assert!(ino >= 2);
    assert_eq!(depth, crate::format::DEPTH_SINGLE_INDIRECT);
    assert_eq!(size, 5120);
    assert_ne!(l1[0], 0);

    // Full multi-page read + unaligned cross-page reads
    let mut full = [0u8; 5120];
    assert_eq!(fs.read_ino_at(ino, 0, &mut full).unwrap(), 5120);
    assert_eq!(full, payload);

    let mut unaligned = [0u8; 2777];
    assert_eq!(fs.read_ino_at(ino, 137, &mut unaligned).unwrap(), 2777);
    assert_eq!(&unaligned[..], &payload[137..137 + 2777]);
}

#[test]
fn fuzz_kernfs_power_cut_gc_and_mount_replay() {
    let scale: usize = std::env::var("KERN_FUZZ_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
        .clamp(1, 200);
    let rounds = 40 * scale;
    let mut rng: u64 = 0x4B46_5332_9988_7766;
    let mut next_u64 = || {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };

    const PATHS: [&str; 4] = ["/user/a.bin", "/user/b.bin", "/pref/c.cfg", "/user/d.dat"];
    let mut sflash = SmallFlash::new();
    {
        let mut fs = KernFS::new(&mut sflash);
        fs.format(None).unwrap();
    }
    let mut shadow: [Option<Vec<u8>>; 4] = [None, None, None, None];

    for round in 0..rounds {
        let slot = (next_u64() as usize) % PATHS.len();
        let op = next_u64() % 10;
        let len = (next_u64() as usize) % 700;
        let mut payload = vec![0u8; len];
        for b in payload.iter_mut() {
            *b = (next_u64() & 0xFF) as u8;
        }

        // Inject simulated power cut every 7th round and verify crash consistency on remount
        let inject_cut = round % 7 == 6;
        if inject_cut {
            sflash.program_ops = 0;
            sflash.fail_on_op = Some(1 + ((next_u64() as usize) % 4));
        } else {
            sflash.fail_on_op = None;
        }

        let res = {
            let mut fs = KernFS::new(&mut sflash);
            fs.mount().expect("mount must survive all prior power cuts");
            if op < 7 {
                fs.write_file(PATHS[slot], &payload)
            } else {
                fs.remove(PATHS[slot])
            }
        };

        // Clear fault injection and remount to verify atomic all-or-nothing durability
        sflash.fail_on_op = None;
        let mut fs = KernFS::new(&mut sflash);
        fs.mount().expect("remount after power cut must succeed");

        let intended = if op < 7 { Some(payload) } else { None };
        let mut rbuf = [0u8; 768];
        if res.is_ok() {
            shadow[slot] = intended;
        } else {
            // Power cut during write/remove must be strictly atomic: either old state OR new state!
            let on_flash = match fs.read_file(PATHS[slot], &mut rbuf) {
                Ok(n) => Some(rbuf[..n].to_vec()),
                Err(_) => None,
            };
            assert!(
                on_flash == shadow[slot] || on_flash == intended,
                "torn/corrupted file after power cut on {}",
                PATHS[slot]
            );
            shadow[slot] = on_flash;
        }

        // Every file in the filesystem must match its exact committed shadow content.
        for (idx, path) in PATHS.iter().enumerate() {
            match &shadow[idx] {
                Some(expected) => {
                    let n = fs.read_file(path, &mut rbuf).unwrap_or_else(|e| {
                        let st = fs.stats();
                        panic!(
                            "round={round} slot={slot} op={op} inject={inject_cut} res={res:?} path={path} err={e:?} stats={st:?} meta={:?}",
                            fs.meta_pages
                        );
                    });
                    assert_eq!(&rbuf[..n], expected.as_slice());
                }
                None => {
                    assert!(fs.read_file(path, &mut rbuf).is_err());
                }
            }
        }
    }
}
