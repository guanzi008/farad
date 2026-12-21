//! BlockDevice trait for underlying flash hardware drivers.

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsError {
    NotFound = 0,
    IoError = 1,
    CorruptedData = 2,
    CapacityFull = 4,
    AccessDenied = 5,
    EncryptedNoKey = 6,
    InvalidPath = 7,
    LowPower = 8,
}

/// Why a physical flash range is write-protected at the `BlockDevice` boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProtectionReason {
    FactoryCalibration = 1,
    Bootloader = 2,
    VendorConst = 3,
    Otp = 4,
}

/// Half-open `[start, end)` physical flash range that must never be programmed or erased.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ProtectedRegion {
    pub start: u32,
    pub end: u32,
    pub reason: ProtectionReason,
    pub flags: u8,
}

impl ProtectedRegion {
    #[inline(always)]
    pub const fn hits(&self, off: u32, len: u32) -> bool {
        len > 0 && off < self.end && off.saturating_add(len) > self.start
    }
}

/// Zero-cost write-fence guard: constant-folds to `Ok(())` (0 B Flash) when `regions` is empty.
#[inline(always)]
pub const fn guard_write(regions: &[ProtectedRegion], off: u32, len: u32) -> Result<(), FsError> {
    let mut i = 0;
    while i < regions.len() {
        if regions[i].hits(off, len) {
            return Err(FsError::AccessDenied);
        }
        i += 1;
    }
    Ok(())
}

pub trait BlockDevice {
    const READ_SIZE: usize = 256;
    const WRITE_SIZE: usize = 256;
    const BLOCK_SIZE: usize = 4096;
    const TOTAL_BLOCKS: usize = 512; // 2MB SPI Flash (512 * 4KB)
    /// Board-declared write-protected physical ranges (empty by default -> 0 B overhead).
    const PROTECTED: &'static [ProtectedRegion] = &[];

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), FsError>;
    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError>;
    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), FsError>;

    /// Optional SPI NOR Program/Erase Suspend (0x75) hook for zero-lag RX/UI reads.
    fn suspend_erase(&mut self) -> Result<(), FsError> {
        Ok(())
    }

    /// Optional SPI NOR Program/Erase Resume (0x7A) hook.
    fn resume_erase(&mut self) -> Result<(), FsError> {
        Ok(())
    }

    /// Erase the entire block device to `0xFF` (raw factory flash state), skipping `PROTECTED` regions.
    fn chip_erase(&mut self) -> Result<(), FsError> {
        for block in 0..Self::TOTAL_BLOCKS {
            let addr = block * Self::BLOCK_SIZE;
            if guard_write(Self::PROTECTED, addr as u32, Self::BLOCK_SIZE as u32).is_err() {
                continue;
            }
            self.erase_sector(addr)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protected_region_guard_blocks_calibration_fences_and_straddles() {
        const TK11_CAL: &[ProtectedRegion] = &[ProtectedRegion {
            start: 0x090000,
            end: 0x0A1000,
            reason: ProtectionReason::FactoryCalibration,
            flags: 1,
        }];
        assert_eq!(guard_write(TK11_CAL, 0x08FF00, 256), Ok(()));
        assert_eq!(
            guard_write(TK11_CAL, 0x090000, 1),
            Err(FsError::AccessDenied)
        );
        assert_eq!(
            guard_write(TK11_CAL, 0x0A0FFF, 1),
            Err(FsError::AccessDenied)
        );
        assert_eq!(guard_write(TK11_CAL, 0x0A1000, 1), Ok(()));
        assert_eq!(
            guard_write(TK11_CAL, 0x08F000, 0x2000),
            Err(FsError::AccessDenied)
        );
        assert_eq!(
            guard_write(TK11_CAL, 0x0A0000, 0x2000),
            Err(FsError::AccessDenied)
        );
        assert_eq!(guard_write(&[], 0, u32::MAX), Ok(()));
    }
}
