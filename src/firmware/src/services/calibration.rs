//! Calibration Subsystem & Silicon Hardware Binding
//!
//! Uses a 64-byte (`ActiveCalib`) resident cache in SRAM (`-448 B` vs full 512 B block).
//! The full 512-byte `/sys/calib.dat` is read into `KERNEL_IO_SCRATCH` (`staging_buf()`)
//! only on boot, band-boundary crossing, or calibration commit/reformat.

use calib::{ActiveCalib, CalibState, CalibrationBlock};
use kernfs::{ATTR_READ_ONLY, ATTR_SYSTEM, BlockDevice, FsError, KernFS};

pub const CALIB_FILE_PATH: &str = "/sys/calib.dat";
pub const CALIB_BAK_PATH: &str = "/sys/calib.bak";
pub const CALIB_SIG_PATH: &str = "/sys/calib.sig";

pub const CALIB_SIG_IDENT: &[u8; 4] = b"CLBS";

/// 32-byte Hardware Silicon Binding Signature for calibration data.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CalibSignature {
    pub ident: [u8; 4],       // b"CLBS"
    pub version: u8,          // 1
    pub _reserved: [u8; 3],   // Alignment padding
    pub hardware_serial: u64, // MurmurHash3 64-bit hardware serial
    pub auth_tag: [u8; 16],   // Ascon-128 MAC over the 512-byte calibration data
}

impl CalibSignature {
    pub const fn empty() -> Self {
        Self {
            ident: [0; 4],
            version: 0,
            _reserved: [0; 3],
            hardware_serial: 0,
            auth_tag: [0; 16],
        }
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        const _: () = assert!(core::mem::size_of::<CalibSignature>() == 32);
        unsafe { &*(self as *const Self as *const [u8; 32]) }
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        *self.as_bytes()
    }

    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 32 || &bytes[..4] != CALIB_SIG_IDENT {
            return None;
        }
        unsafe {
            let mut sig = core::mem::MaybeUninit::<Self>::uninit();
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), sig.as_mut_ptr() as *mut u8, 32);
            Some(sig.assume_init())
        }
    }
}

/// Compute a 32-byte silicon binding signature directly into `out`.
#[inline(never)]
fn compute_sig_into(calib: &[u8; 512], mcu_uid: &[u8; 12], out: &mut [u8; 32]) {
    static NONCE: [u8; 16] = [0x5Au8; 16];
    let hw_serial = bsp::uid::get_hardware_serial64();
    #[cfg(feature = "secure_fs")]
    let auth_tag =
        crate::security::keychain::compute_hw_mac(mcu_uid, &NONCE, CALIB_SIG_IDENT, calib);
    #[cfg(not(feature = "secure_fs"))]
    let auth_tag = {
        let mut key16 = [0u8; 16];
        key16[..4].copy_from_slice(CALIB_SIG_IDENT);
        key16[4..16].copy_from_slice(mcu_uid);
        crypto::ascon::Ascon128::new(key16).compute_mac(&NONCE, CALIB_SIG_IDENT, calib)
    };
    out[0..4].copy_from_slice(CALIB_SIG_IDENT);
    out[4] = 1;
    out[5..8].fill(0);
    out[8..16].copy_from_slice(&hw_serial.to_le_bytes());
    out[16..32].copy_from_slice(&auth_tag);
}

/// Constant-time byte-slice equality to prevent timing side-channels on MAC tags.
fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Fast structural validation of a 512-byte calibration block (rejects erased `0x00`/`0xFF`
/// pages and non-monotonic battery curves; per-field safety repairs run in `sanitize_in_place`).
pub fn is_valid_calibration(calib: &[u8]) -> bool {
    if calib.len() < 512 {
        return false;
    }
    let first = calib[0];
    if (first == 0x00 || first == 0xFF) && calib[1..64].iter().all(|&b| b == first) {
        return false;
    }
    let b = CalibrationBlock::from_bytes(unsafe { &*(calib.as_ptr() as *const [u8; 512]) });
    if b.battery_curve[3].wrapping_sub(1800) > 800 {
        return false;
    }
    let mut i = 0;
    while i < 5 {
        if b.battery_curve[i + 1] <= b.battery_curve[i] {
            return false;
        }
        i += 1;
    }
    true
}

pub(crate) fn read_valid_calib<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    path: &str,
    buf: &mut [u8; 512],
) -> bool {
    matches!(vfs.read_file(path, buf), Ok(512) if is_valid_calibration(buf))
}

pub(crate) fn read_valid_calib_any<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    buf: &mut [u8; 512],
) -> bool {
    read_valid_calib(vfs, CALIB_FILE_PATH, buf) || read_valid_calib(vfs, CALIB_BAK_PATH, buf)
}

#[inline(never)]
fn write_protected_sys_file<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    path: &str,
    data: &[u8],
) -> Result<(), FsError> {
    let _ = vfs.set_permission(path, 0);
    let res = vfs.write_file(path, data);
    let _ = vfs.set_permission(path, ATTR_SYSTEM | ATTR_READ_ONLY);
    res
}

fn sign_and_save_sig<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    data: &[u8; 512],
    mcu_uid: &[u8; 12],
) {
    let mut sig_bytes = [0u8; 32];
    compute_sig_into(data, mcu_uid, &mut sig_bytes);
    let _ = write_protected_sys_file(vfs, CALIB_SIG_PATH, &sig_bytes);
}

#[inline(never)]
pub(crate) fn persist_calib_bundle<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    raw_calib: &[u8; 512],
) -> Result<(), FsError> {
    let _ = vfs.create_dir("/sys");
    write_protected_sys_file(vfs, CALIB_FILE_PATH, raw_calib)?;
    let _ = write_protected_sys_file(vfs, CALIB_BAK_PATH, raw_calib);
    let mcu_uid = bsp::uid::read_mcu_uid();
    sign_and_save_sig(vfs, raw_calib, &mcu_uid);
    Ok(())
}

#[cfg(feature = "filesystem")]
pub fn reformat_storage<D: BlockDevice>(
    vfs: &mut KernFS<'_, D>,
    keep_calib: bool,
) -> Result<(), ()> {
    let Some(staging) = crate::data::arena::try_staging_buf() else {
        return Err(());
    };
    let has_valid = keep_calib && read_valid_calib_any(vfs, staging);
    if vfs.format(None).is_err() {
        return Err(());
    }
    if has_valid {
        let _ = persist_calib_bundle(vfs, staging);
    }
    Ok(())
}

/// Populate `ActiveCalib` with honest `TrimState::Nominal` defaults (`specs/CALIBRATION.md`).
#[inline(always)]
pub fn init_active_defaults(active: &mut ActiveCalib) {
    active.load_nominal(145_500_000, 3, 0);
}

#[inline(never)]
fn apply_staging_calib(
    active: &mut ActiveCalib,
    staging: &mut [u8; 512],
    freq_hz: u32,
    squelch_lvl: u8,
    vox_lvl: u8,
    bound: bool,
) {
    let block = CalibrationBlock::from_bytes_mut(staging);
    let repaired = block.sanitize_in_place();
    active.load_from_block(block, freq_hz, squelch_lvl, vox_lvl, bound, repaired);
}

/// Load `/sys/calib.dat` via `KERNEL_IO_SCRATCH`, verify silicon binding, and populate `ActiveCalib`.
/// If no valid calibration exists on flash, enters honest `CalibState::Nominal` without fabricating
/// a fake factory file on disk (`specs/CALIBRATION.md`).
pub fn load_active_calib<D: BlockDevice>(
    active: &mut ActiveCalib,
    vfs: &mut KernFS<'_, D>,
    mcu_uid: &[u8; 12],
) {
    let Some(staging) = crate::data::arena::try_staging_buf() else {
        active.load_nominal(145_500_000, 3, 0);
        return;
    };
    let loaded = if read_valid_calib(vfs, CALIB_FILE_PATH, staging) {
        true
    } else if read_valid_calib(vfs, CALIB_BAK_PATH, staging) {
        let _ = write_protected_sys_file(vfs, CALIB_FILE_PATH, staging);
        true
    } else {
        false
    };

    if !loaded {
        active.load_nominal(145_500_000, 3, 0);
        return;
    }

    const _: () = {
        assert!(core::mem::offset_of!(CalibSignature, hardware_serial) == 8);
        assert!(core::mem::offset_of!(CalibSignature, auth_tag) == 16);
    };
    let mut bound = false;
    let mut sig_buf = [0u8; 32];
    let mut sig_present = false;
    if let Ok(n) = vfs.read_file(CALIB_SIG_PATH, &mut sig_buf) {
        sig_present = true;
        if n >= 32 && &sig_buf[..4] == CALIB_SIG_IDENT {
            let mut computed = [0u8; 32];
            compute_sig_into(staging, mcu_uid, &mut computed);
            bound = ct_eq_bytes(&sig_buf[8..32], &computed[8..32]);
        }
    }
    if !sig_present {
        sign_and_save_sig(vfs, staging, mcu_uid);
        bound = true;
    }

    apply_staging_calib(active, staging, 145_500_000, 3, 0, bound);
}

/// Reload `ActiveCalib` when crossing into a new calibration frequency band or squelch level.
pub fn refresh_active_band<D: BlockDevice>(
    active: &mut ActiveCalib,
    vfs: &mut KernFS<'_, D>,
    freq_hz: u32,
    squelch_lvl: u8,
) {
    let band = calib::get_band_index(freq_hz) as u8;
    if active.is_valid() && active.band_idx == band && active.squelch_lvl == squelch_lvl.min(9) {
        return;
    }
    let vox_lvl = active.vox_lvl;
    if active.state() == CalibState::Nominal {
        active.load_nominal(freq_hz, squelch_lvl, vox_lvl);
        return;
    }
    let Some(staging) = crate::data::arena::try_staging_buf() else {
        return;
    };
    if !read_valid_calib(vfs, CALIB_FILE_PATH, staging) {
        active.load_nominal(freq_hz, squelch_lvl, vox_lvl);
        return;
    }
    let bound = active.is_device_bound();
    apply_staging_calib(active, staging, freq_hz, squelch_lvl, vox_lvl, bound);
}

/// Atomically commit a validated 512-byte calibration slice, update backup & signature, and refresh `ActiveCalib`.
/// Relies on KernFS copy-on-write atomic page commits (old inode remains intact if power fails mid-write).
#[inline(never)]
pub fn commit_calib_slice<D: BlockDevice>(
    active: &mut ActiveCalib,
    vfs: &mut KernFS<'_, D>,
    data: &[u8],
) -> Result<(), ()> {
    if data.len() != 512 || !is_valid_calibration(data) {
        return Err(());
    }
    let new_calib: &[u8; 512] = unsafe { &*(data.as_ptr() as *const [u8; 512]) };
    if persist_calib_bundle(vfs, new_calib).is_err() {
        return Err(());
    }
    let freq_hz = calib::CALIB_BAND_LIMITS[(active.band_idx as usize).min(6)].1;
    let sql = active.squelch_lvl;
    let vox = active.vox_lvl;
    active.load_from_block(
        CalibrationBlock::from_bytes(new_calib),
        freq_hz,
        sql,
        vox,
        true,
        0,
    );
    unsafe {
        (*core::ptr::addr_of_mut!(crate::POWER_SERVICE))
            .battery_driver
            .set_calib_const(active.battery_calib_const());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calib_signature_byte_roundtrip() {
        let mut sig = CalibSignature::empty();
        sig.ident = *CALIB_SIG_IDENT;
        sig.version = 1;
        sig._reserved = [0xAA, 0xBB, 0xCC];
        sig.hardware_serial = 0x0123_4567_89AB_CDEF;
        sig.auth_tag = [0x42; 16];

        let encoded = sig.to_bytes();
        let decoded = CalibSignature::from_bytes(&encoded).expect("valid CalibSignature");
        assert_eq!(decoded.ident, *CALIB_SIG_IDENT);
        assert_eq!(decoded.version, 1);
        assert_eq!(decoded._reserved, [0xAA, 0xBB, 0xCC]);
        assert_eq!(decoded.hardware_serial, 0x0123_4567_89AB_CDEF);
        assert_eq!(decoded.auth_tag, [0x42; 16]);

        let mut bad = encoded;
        bad[0] = b'X';
        assert!(CalibSignature::from_bytes(&bad).is_none());
        assert!(CalibSignature::from_bytes(&encoded[..31]).is_none());
    }
}
