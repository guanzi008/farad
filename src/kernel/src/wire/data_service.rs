//! Portable RigWire v2 Data & Storage Channel (`CH_DATA = 0x03`) Service.
//!
//! Operates directly over `kernfs::KernFS` (`Fd` handles) and a minimal host hook
//! for write-authentication, staging buffer access, and calibration commit.

use super::cursor::WireCursor;
use super::ops_data::*;
use abi::Status;

pub const CALIB_PATH: &str = "/sys/calib.dat";

pub trait WireDataHost {
    fn is_authenticated(&self) -> bool;
    fn require_write_auth(&self) -> Result<(), Status>;
    fn staging_buf(&mut self) -> &mut [u8; 512];
    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status>;
    fn on_path_mutated(&mut self, path: &str);
}

#[inline(never)]
fn map_fs_err(e: kernfs::FsError) -> Status {
    const LUT: [Status; 9] = [
        Status::NotFound,         // 0: NotFound
        Status::IoError,          // 1: IoError
        Status::CorruptData,      // 2: CorruptedData
        Status::IoError,          // 3: unused
        Status::NoSpace,          // 4: CapacityFull
        Status::PermissionDenied, // 5: AccessDenied
        Status::PermissionDenied, // 6: EncryptedNoKey
        Status::InvalidArg,       // 7: InvalidPath
        Status::LowPower,         // 8: LowPower
    ];
    let i = e as usize;
    if i < LUT.len() {
        unsafe { *LUT.get_unchecked(i) }
    } else {
        Status::IoError
    }
}

#[inline(never)]
fn validate_regular_file<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
    is_write: bool,
    allow_missing_or_calib: bool,
) -> Result<u32, Status> {
    let b = path.as_bytes();
    if b.len() > 31 || !utils::path::is_clean_path(b) {
        return Err(Status::InvalidArg);
    }
    let root = utils::path::root_bit(b);
    if root == 0
        || (is_write
            && root == utils::path::ROOT_SYS
            && (!allow_missing_or_calib || path != CALIB_PATH))
    {
        return Err(Status::SafetyBlocked);
    }
    match fs.stat_info(path) {
        Ok((_, true)) => Err(Status::InvalidArg),
        Ok((sz, false)) => Ok(sz as u32),
        Err(_) if allow_missing_or_calib => Ok(0),
        Err(e) => Err(map_fs_err(e)),
    }
}

#[inline(never)]
fn stream_file_crc32<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
    size: usize,
    buf: &mut [u8; 512],
) -> u32 {
    let Ok(fd) = fs.open(path, false) else {
        return 0;
    };
    let mut crc = 0xFFFF_FFFFu32;
    let mut off = 0usize;
    while off < size {
        let to_read = (size - off).min(buf.len());
        match fs.read_fd(fd, off, &mut buf[..to_read]) {
            Ok(n) if n > 0 => {
                crc = crypto::crc::CrcEngine::crc32_update(crc, &buf[..n]);
                off += n;
            }
            _ => break,
        }
    }
    !crc
}

#[inline(never)]
fn flush_write_stage<D: kernfs::BlockDevice, H: WireDataHost>(
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    host: &mut H,
) -> Result<(), Status> {
    let len = t.stage_len as usize;
    if len == 0 {
        return Ok(());
    }
    let off = t.stage_off as usize;
    t.stage_len = 0;
    let staging = host.staging_buf();
    fs.write_at(t.path_str(), off, &staging[..len])
        .map_err(map_fs_err)
}

#[inline(never)]
fn stat_or_root<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
) -> Result<(usize, bool), kernfs::FsError> {
    let p = trim_trailing_slash(path);
    if p == "/" {
        Ok((0, true))
    } else {
        fs.stat_info(p)
    }
}

#[inline(never)]
fn require_active_transfer(t: &mut ActiveTransfer, tid: u16, now: u32) -> Result<(), Status> {
    if !t.active || t.transfer_id != tid {
        return Err(Status::BadSession);
    }
    t.last_activity_ms = now;
    Ok(())
}

#[inline(never)]
fn require_no_write_transfer(t: &mut ActiveTransfer, now: u32) -> Result<(), Status> {
    if t.active && now.wrapping_sub(t.last_activity_ms) >= 5_000 {
        t.active = false;
        t.stage_len = 0;
    }
    if t.active && t.mode == TRANSFER_MODE_WRITE {
        return Err(Status::Busy);
    }
    Ok(())
}

#[inline(never)]
fn op_transfer_open<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let mode = c.rd_u8()?;
    let total_size = c.rd_u32()?;
    let req_chunk = c.rd_u16()?;
    let path = c.rd_path()?;
    if mode > TRANSFER_MODE_WRITE {
        return Err(Status::InvalidArg);
    }
    let is_write = mode == TRANSFER_MODE_WRITE;
    if is_write {
        host.require_write_auth()?;
    }
    let existing = validate_regular_file(fs, path, is_write, is_write)?;
    let is_calib = is_write && path == CALIB_PATH;
    let open_ino = if is_write {
        let req_sz = total_size as usize;
        if req_sz > MAX_WIRE_FILE_SIZE {
            return Err(Status::BadLength);
        }
        if is_calib {
            if !host.is_authenticated() {
                return Err(Status::PermissionDenied);
            }
            if req_sz != 512 {
                return Err(Status::SafetyBlocked);
            }
        }
        if req_sz > fs.stats().avail_bytes() + existing as usize {
            return Err(Status::NoSpace);
        }
        if !is_calib {
            fs.write_file(path, &[]).map_err(map_fs_err)?;
        }
        0
    } else {
        fs.open(path, false).map_err(map_fs_err)?.ino
    };

    let tid = *next_tid;
    *next_tid = tid.wrapping_add(1).max(1);
    let max_c = c.max_out.saturating_sub(8).min(256) as u16;
    let chunk_size = req_chunk.max(16).min(max_c);
    unsafe { core::ptr::write_bytes(t as *mut ActiveTransfer, 0, 1) };
    t.active = true;
    t.mode = mode;
    t.transfer_id = tid;
    t.chunk_size = chunk_size;
    t.ino = open_ino;
    t.total_size = total_size;
    t.last_activity_ms = now;
    t.is_calib = is_calib;
    t.path.set(path);

    c.wr_u16(tid);
    c.wr_u16(chunk_size);
    c.wr_u32(existing);
    Ok(())
}

#[inline(never)]
fn op_transfer_chunk<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let tid = c.rd_u16()?;
    let off = c.rd_u32()? as usize;
    let length = c.rd_u16()?;
    require_active_transfer(t, tid, now)?;
    if t.mode == TRANSFER_MODE_WRITE {
        let data = c.inp;
        let end = off.checked_add(data.len()).ok_or(Status::InvalidArg)?;
        if end > MAX_WIRE_FILE_SIZE {
            return Err(Status::BadLength);
        }
        if t.is_calib {
            let staging = host.staging_buf();
            if end > staging.len() {
                return Err(Status::BadLength);
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    data.as_ptr(),
                    staging.as_mut_ptr().add(off),
                    data.len(),
                );
            }
        } else {
            let mut ptr = data.as_ptr();
            let mut left = data.len();
            let mut cur_off = off;
            while left > 0 {
                let expected_off = (t.stage_off as usize) + (t.stage_len as usize);
                if t.stage_len > 0 && cur_off != expected_off {
                    flush_write_stage(fs, t, host)?;
                }
                if t.stage_len == 0 {
                    t.stage_off = cur_off as u32;
                }
                let st_len = t.stage_len as usize;
                let take = left.min(512 - st_len);
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        ptr,
                        host.staging_buf().as_mut_ptr().add(st_len),
                        take,
                    );
                    ptr = ptr.add(take);
                }
                t.stage_len = (st_len + take) as u16;
                left -= take;
                cur_off += take;
                if t.stage_len as usize == 512 {
                    flush_write_stage(fs, t, host)?;
                }
            }
        }
        t.current_len = t.current_len.max(end as u32);
        c.wr_u16(tid);
        c.wr_u16(data.len() as u16);
        c.wr_u32(end as u32);
    } else {
        let len = (length as usize).min(c.max_out.saturating_sub(8).min(256));
        let dst = unsafe { core::slice::from_raw_parts_mut(c.out.as_mut_ptr().add(8), len) };
        let n = fs.read_ino_at(t.ino, off, dst).unwrap_or(0);
        c.wr_u16(tid);
        c.wr_u32(off as u32);
        c.wr_u16(n as u16);
        c.pos = 8 + n;
    }
    Ok(())
}

#[inline(never)]
fn op_transfer_close<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let tid = c.rd_u16()?;
    let expected_crc = c.rd_u32()?;
    require_active_transfer(t, tid, now)?;
    t.active = false;
    let mut actual_crc = 0u32;
    if t.mode == TRANSFER_MODE_WRITE {
        let total_len = t.current_len as usize;
        if t.is_calib {
            if total_len != 512 {
                return Err(Status::SafetyBlocked);
            }
            actual_crc = host.commit_calib(fs)?;
            if expected_crc != 0 && expected_crc != actual_crc {
                return Err(Status::CorruptData);
            }
        } else {
            flush_write_stage(fs, t, host)?;
            let path = t.path_str();
            actual_crc = stream_file_crc32(fs, path, total_len, host.staging_buf());
            if expected_crc != 0 && expected_crc != actual_crc {
                let _ = fs.remove(path);
                return Err(Status::CorruptData);
            }
        }
        host.on_path_mutated(t.path_str());
    }
    c.wr_u16(tid);
    c.wr_u32(actual_crc);
    Ok(())
}

#[inline(never)]
fn op_transfer_list<D: kernfs::BlockDevice>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
) -> Result<(), Status> {
    let start = c.rd_u16()?;
    let path = trim_trailing_slash(c.rd_path()?);
    require_no_write_transfer(t, now)?;
    match stat_or_root(fs, path) {
        Ok((_, true)) => {}
        Ok((_, false)) => return Err(Status::InvalidArg),
        Err(e) => return Err(map_fs_err(e)),
    }
    let mut idx = 0u16;
    let mut next_cursor = 0xFFFFu16;
    let mut written = 0u8;
    let max_pos = c.max_out;
    c.pos = 3;
    fs.list_dir(path, |name, size, _perm, is_dir| {
        if next_cursor == 0xFFFF {
            if idx >= start {
                let b = name.as_bytes();
                let nlen = b.len().min(24);
                if c.pos + 6 + nlen > max_pos {
                    next_cursor = idx;
                    return;
                }
                c.wr_u8(is_dir as u8);
                c.wr_u32(size as u32);
                c.wr_u8(nlen as u8);
                c.put(&b[..nlen]);
                written += 1;
            }
            idx += 1;
        }
    })
    .map_err(map_fs_err)?;
    let end_pos = c.pos;
    c.pos = 0;
    c.wr_u16(next_cursor);
    c.wr_u8(written);
    c.pos = end_pos;
    Ok(())
}

/// Dispatch a `CH_DATA` (0x03) opcode directly against `KernFS`.
#[inline(never)]
pub fn dispatch_data_op<D: kernfs::BlockDevice, H: WireDataHost>(
    opcode: u8,
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut H,
) -> Option<Status> {
    if opcode == 0 || opcode > OP_TRANSFER_SECTOR_HASH {
        return None;
    }
    let res: Result<(), Status> = (|| match opcode {
        OP_TRANSFER_OPEN => op_transfer_open(c, fs, t, next_tid, now, host),
        OP_TRANSFER_CHUNK => op_transfer_chunk(c, fs, t, now, host),
        OP_TRANSFER_CLOSE => op_transfer_close(c, fs, t, now, host),
        OP_TRANSFER_ABORT => {
            let tid = c.rd_u16()?;
            let _ = c.rd_u8()?;
            if t.active && t.transfer_id == tid {
                t.active = false;
                t.stage_len = 0;
                let path = t.path_str();
                if t.mode == TRANSFER_MODE_WRITE && !t.is_calib {
                    let _ = fs.remove(path);
                    host.on_path_mutated(path);
                }
            }
            c.wr_u16(tid);
            Ok(())
        }
        OP_TRANSFER_STAT => {
            let path = c.rd_path()?;
            let (sz, is_dir) = match stat_or_root(fs, path) {
                Ok(info) => info,
                Err(kernfs::FsError::NotFound) => {
                    c.zeroes(10);
                    return Ok(());
                }
                Err(e) => return Err(map_fs_err(e)),
            };
            let sz = if is_dir { 0 } else { sz };
            let crc = if sz > 0 {
                require_no_write_transfer(t, now)?;
                stream_file_crc32(fs, path, sz, host.staging_buf())
            } else {
                0
            };
            c.wr_u16(1 | (u16::from(is_dir) << 8));
            c.wr_u32(sz as u32);
            c.wr_u32(crc);
            Ok(())
        }
        OP_TRANSFER_LIST => op_transfer_list(c, fs, t, now),
        OP_TRANSFER_REMOVE => {
            host.require_write_auth()?;
            let path = c.rd_path()?;
            validate_regular_file(fs, path, true, false)?;
            fs.remove(path).map_err(map_fs_err)?;
            host.on_path_mutated(path);
            Ok(())
        }
        OP_TRANSFER_SECTOR_HASH => {
            let start_page = c.rd_u16()? as usize;
            let path = c.rd_path()?;
            require_no_write_transfer(t, now)?;
            let sz = validate_regular_file(fs, path, false, false)? as usize;
            let fd = fs.open(path, false).map_err(map_fs_err)?;
            let total_pages = (sz + 255) >> 8;
            let max_hashes = (c.max_out.saturating_sub(3) >> 2).min(64);
            let count = total_pages.saturating_sub(start_page).min(max_hashes);
            c.wr_u16(total_pages as u16);
            c.wr_u8(count as u8);
            let buf = &mut host.staging_buf()[..256];
            for page in start_page..start_page + count {
                let n = fs.read_fd(fd, page << 8, buf).unwrap_or(0);
                c.wr_u32(crypto::crc::CrcEngine::crc32(&buf[..n]));
            }
            Ok(())
        }
        _ => Err(Status::Unsupported),
    })();
    Some(res.err().unwrap_or(Status::Ok))
}

#[cfg(test)]
mod tests {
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

        // Stat check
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

        // Read back via OP_TRANSFER_OPEN(READ) + OP_TRANSFER_CHUNK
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

        // 0 B, inline (17 B), partial page (100 B), exact 512 B, unaligned multi-page (1337 B)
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

        // Verify sector hashes match per-256B page CRC-32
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

        // Remove and confirm NOT_FOUND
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

        // Create an existing file so stat() would otherwise stream CRC through staging_buf
        push_and_pull_roundtrip(
            &mut fs,
            &mut t,
            &mut next_tid,
            &mut host,
            "/apps/a.bin",
            &[0x5Au8; 64],
            64,
        );

        // 32-byte path must be rejected cleanly as InvalidArg (KernFS max is 31 bytes)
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

        // LowPower must surface Status::LowPower instead of generic Status::IoError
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

        // Start a write transfer with buffered bytes in staging_buf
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

        // Concurrent STAT / LIST / SECTOR_HASH must return Busy rather than clobbering staging_buf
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

        // After 5s inactivity timeout, stale write transfer is automatically evicted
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
}
