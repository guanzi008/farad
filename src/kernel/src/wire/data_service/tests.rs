extern crate std;
use super::*;
use std::vec::Vec;

struct MemFlash {
    data: [u8; 16 * 4096],
}

impl MemFlash {
    fn new() -> Self {
        Self {
            data: [0xFF; 16 * 4096],
        }
    }
}

impl kernfs::BlockDevice for MemFlash {
    const TOTAL_BLOCKS: usize = 16;

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), kernfs::FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), kernfs::FsError> {
        if offset + data.len() > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), kernfs::FsError> {
        let start = sector_addr & !(Self::BLOCK_SIZE - 1);
        if start + Self::BLOCK_SIZE > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        self.data[start..start + Self::BLOCK_SIZE].fill(0xFF);
        Ok(())
    }
}

struct TestHost {
    staging: [u8; 512],
    auth: bool,
    mutated_count: u32,
}

impl TestHost {
    fn new() -> Self {
        Self {
            staging: [0u8; 512],
            auth: true,
            mutated_count: 0,
        }
    }
}

impl WireDataHost for TestHost {
    fn is_authenticated(&self) -> bool {
        self.auth
    }
    fn require_write_auth(&self) -> Result<(), Status> {
        if self.auth {
            Ok(())
        } else {
            Err(Status::PermissionDenied)
        }
    }
    fn staging_buf(&mut self) -> &mut [u8; 512] {
        &mut self.staging
    }
    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        _fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status> {
        Ok(crypto::crc::CrcEngine::crc32(&self.staging))
    }
    fn on_path_mutated(&mut self, _path: &str) {
        self.mutated_count += 1;
    }
}

fn call(
    op: u8,
    req: &[u8],
    fs: &mut kernfs::KernFS<'_, MemFlash>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut TestHost,
) -> (Status, Vec<u8>) {
    let mut out = [0u8; 264];
    let mut c = WireCursor::new(req, &mut out, 264);
    let st = dispatch_data_op(op, &mut c, fs, t, next_tid, now, host).unwrap();
    let len = c.pos;
    (st, out[..len].to_vec())
}

fn req_open(mode: u8, total: u32, chunk: u16, path: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.push(mode);
    v.extend_from_slice(&total.to_le_bytes());
    v.extend_from_slice(&chunk.to_le_bytes());
    v.push(path.len() as u8);
    v.extend_from_slice(path.as_bytes());
    v
}

fn req_path(path: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.push(path.len() as u8);
    v.extend_from_slice(path.as_bytes());
    v
}

fn push_and_pull_roundtrip(
    fs: &mut kernfs::KernFS<'_, MemFlash>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    host: &mut TestHost,
    path: &str,
    payload: &[u8],
    chunk_sz: usize,
) {
    let (st, resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(
            TRANSFER_MODE_WRITE,
            payload.len() as u32,
            chunk_sz as u16,
            path,
        ),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    let tid = u16::from_le_bytes([resp[0], resp[1]]);
    let neg_chunk = u16::from_le_bytes([resp[2], resp[3]]) as usize;
    assert!(neg_chunk >= 16 && neg_chunk <= 256);

    let mut off = 0usize;
    while off < payload.len() {
        let take = (payload.len() - off).min(neg_chunk);
        let mut req = Vec::with_capacity(8 + take);
        req.extend_from_slice(&tid.to_le_bytes());
        req.extend_from_slice(&(off as u32).to_le_bytes());
        req.extend_from_slice(&(take as u16).to_le_bytes());
        req.extend_from_slice(&payload[off..off + take]);
        let (st, _) = call(OP_TRANSFER_CHUNK, &req, fs, t, next_tid, 100, host);
        assert_eq!(st, Status::Ok);
        off += take;
    }

    let expected_crc = crypto::crc::CrcEngine::crc32(payload);
    let mut close_req = Vec::new();
    close_req.extend_from_slice(&tid.to_le_bytes());
    close_req.extend_from_slice(&expected_crc.to_le_bytes());
    let (st, close_resp) = call(OP_TRANSFER_CLOSE, &close_req, fs, t, next_tid, 100, host);
    assert_eq!(st, Status::Ok);
    let actual_crc = u32::from_le_bytes(close_resp[2..6].try_into().unwrap());
    assert_eq!(actual_crc, expected_crc);

    let (st, stat_resp) = call(
        OP_TRANSFER_STAT,
        &req_path(path),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(stat_resp[0], 1);
    assert_eq!(stat_resp[1], 0);
    assert_eq!(
        u32::from_le_bytes(stat_resp[2..6].try_into().unwrap()) as usize,
        payload.len()
    );
    if !payload.is_empty() {
        assert_eq!(
            u32::from_le_bytes(stat_resp[6..10].try_into().unwrap()),
            expected_crc
        );
    }

    let (st, r_open) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_READ, 0, chunk_sz as u16, path),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    let rtid = u16::from_le_bytes([r_open[0], r_open[1]]);
    let rchunk = u16::from_le_bytes([r_open[2], r_open[3]]) as usize;
    let rsz = u32::from_le_bytes(r_open[4..8].try_into().unwrap()) as usize;
    assert_eq!(rsz, payload.len());

    let mut got = Vec::with_capacity(rsz);
    while got.len() < rsz {
        let want = (rsz - got.len()).min(rchunk);
        let mut req = Vec::new();
        req.extend_from_slice(&rtid.to_le_bytes());
        req.extend_from_slice(&(got.len() as u32).to_le_bytes());
        req.extend_from_slice(&(want as u16).to_le_bytes());
        let (st, rchunk_resp) = call(OP_TRANSFER_CHUNK, &req, fs, t, next_tid, 100, host);
        assert_eq!(st, Status::Ok);
        let n = u16::from_le_bytes([rchunk_resp[6], rchunk_resp[7]]) as usize;
        assert!(n > 0);
        got.extend_from_slice(&rchunk_resp[8..8 + n]);
    }
    assert_eq!(got.as_slice(), payload);

    let mut rclose = Vec::new();
    rclose.extend_from_slice(&rtid.to_le_bytes());
    rclose.extend_from_slice(&0u32.to_le_bytes());
    let (st, _) = call(OP_TRANSFER_CLOSE, &rclose, fs, t, next_tid, 100, host);
    assert_eq!(st, Status::Ok);
}

#[test]
fn write_read_stat_hash_remove_across_geometries() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    let sizes = [0usize, 17, 100, 512, 1337];
    for (i, &sz) in sizes.iter().enumerate() {
        let payload: Vec<u8> = (0..sz).map(|k| ((k * 37 + i * 13) & 0xFF) as u8).collect();
        push_and_pull_roundtrip(
            &mut fs,
            &mut t,
            &mut next_tid,
            &mut host,
            "/apps/t.bin",
            &payload,
            200,
        );
    }

    let expected_payload: Vec<u8> = (0..1337)
        .map(|k| ((k * 37 + 4 * 13) & 0xFF) as u8)
        .collect();
    let mut sh_req = Vec::new();
    sh_req.extend_from_slice(&0u16.to_le_bytes());
    sh_req.extend_from_slice(&req_path("/apps/t.bin"));
    let (st, sh_resp) = call(
        OP_TRANSFER_SECTOR_HASH,
        &sh_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let total_pages = u16::from_le_bytes([sh_resp[0], sh_resp[1]]) as usize;
    let count = sh_resp[2] as usize;
    assert_eq!(total_pages, 6);
    assert_eq!(count, 6);
    for p in 0..count {
        let got_crc = u32::from_le_bytes(sh_resp[3 + p * 4..7 + p * 4].try_into().unwrap());
        let slice = &expected_payload[p * 256..((p + 1) * 256).min(expected_payload.len())];
        assert_eq!(got_crc, crypto::crc::CrcEngine::crc32(slice));
    }

    let (st, _) = call(
        OP_TRANSFER_REMOVE,
        &req_path("/apps/t.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let (st, _) = call(
        OP_TRANSFER_REMOVE,
        &req_path("/apps/t.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::NotFound);
}

#[test]
fn guards_staging_buf_and_maps_fs_errors_precisely() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/apps/a.bin",
        &[0x5Au8; 64],
        64,
    );

    let path32 = "/apps/abcdefghijklmnopqrstuvwxyz";
    assert_eq!(path32.len(), 32);
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 10, 64, path32),
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::InvalidArg);

    fs.set_low_power(true);
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 10, 64, "/apps/lp.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::LowPower);
    fs.set_low_power(false);

    let (st, open_resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 128, 64, "/apps/b.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        1_000,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let tid = u16::from_le_bytes([open_resp[0], open_resp[1]]);
    let mut ch = Vec::new();
    ch.extend_from_slice(&tid.to_le_bytes());
    ch.extend_from_slice(&0u32.to_le_bytes());
    ch.extend_from_slice(&64u16.to_le_bytes());
    ch.extend_from_slice(&[0xA5u8; 64]);
    let (st, _) = call(
        OP_TRANSFER_CHUNK,
        &ch,
        &mut fs,
        &mut t,
        &mut next_tid,
        1_000,
        &mut host,
    );
    assert_eq!(st, Status::Ok);

    let (st, _) = call(
        OP_TRANSFER_STAT,
        &req_path("/apps/a.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        1_100,
        &mut host,
    );
    assert_eq!(st, Status::Busy);
    let mut ls_req = Vec::new();
    ls_req.extend_from_slice(&0u16.to_le_bytes());
    ls_req.extend_from_slice(&req_path("/apps"));
    let (st, _) = call(
        OP_TRANSFER_LIST,
        &ls_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        1_100,
        &mut host,
    );
    assert_eq!(st, Status::Busy);

    let (st, _) = call(
        OP_TRANSFER_LIST,
        &ls_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        6_500,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
}
