//! On-Die Hardware Monotonic Security Vault (`SECVAULT`, `0x0801_FE00..0x0802_0000`).
//!
//! Stores a power-loss-safe A/B ping-pong 128-byte (`2^7`) security anchor inside the
//! top 512 bytes (2 × 256 B pages) of PY32F071xB internal Flash — completely outside the
//! firmware image and immune to external SPI Flash wipes, swaps, or battery removal:
//! - Strictly monotonic 32-bit hardware rollback counter (`mono_counter`)
//! - Persistent `failed_attempts` & `max_tries` (cannot be rolled back via SPI Flash replay)
//! - 16-byte Ascon-128 MAC (`mod_mac`) pinning `/apps/passcode.mod` under `MCU_UID`
//! - 16-byte TRNG `salt` + 32-byte Ascon-KDF `pin_verifier`
//! - 16-byte `seal_mac` authenticating the entire record against `MCU_UID`

use crypto::ascon::Ascon128;

pub const VAULT_IDENT: [u8; 4] = *b"KSVC";
pub const VAULT_VERSION: u8 = 1;

pub const VAULT_FLAG_ARMED: u8 = 1 << 0;
pub const VAULT_FLAG_LOCK_BOOT: u8 = 1 << 1;
pub const VAULT_FLAG_STEALTH: u8 = 1 << 2;
pub const VAULT_FLAG_EXPOSE_LEN: u8 = 1 << 3;
pub const VAULT_FLAG_DIGITS_ONLY: u8 = 1 << 4;

const VAULT_DOMAIN: &[u8; 16] = b"ASCON-SECVAULT01";
const MOD_DOMAIN: &[u8; 16] = b"ASCON-PASSCODE01";

#[derive(Clone, Copy)]
#[repr(C, align(4))]
pub struct SecVault {
    pub ident: [u8; 4],
    pub version: u8,
    pub flags: u8,
    pub max_tries: u8,
    pub failed_attempts: u8,
    pub mono_counter: u32,
    pub mod_mac: [u8; 16],
    pub salt: [u8; 16],
    pub pin_verifier: [u8; 32],
    pub reserved: [u8; 36],
    pub seal_mac: [u8; 16],
}

const _: () = assert!(core::mem::size_of::<SecVault>() == 128);

impl SecVault {
    pub const fn empty() -> Self {
        Self {
            ident: VAULT_IDENT,
            version: VAULT_VERSION,
            flags: 0,
            max_tries: 5,
            failed_attempts: 0,
            mono_counter: 0,
            mod_mac: [0; 16],
            salt: [0; 16],
            pin_verifier: [0; 32],
            reserved: [0; 36],
            seal_mac: [0; 16],
        }
    }

    #[inline(always)]
    pub const fn is_armed(&self) -> bool {
        (self.flags & VAULT_FLAG_ARMED) != 0
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 128] {
        unsafe { &*(self as *const Self as *const [u8; 128]) }
    }

    pub fn from_bytes(raw: &[u8; 128]) -> Self {
        unsafe { core::ptr::read_unaligned(raw.as_ptr() as *const Self) }
    }

    /// Derive a 128-bit domain-separated key rooted strictly in the hardware-fused 96-bit `MCU_UID`.
    fn uid_key(uid: &[u8; 12], domain: &[u8; 16]) -> [u8; 16] {
        let mut k = [0u8; 16];
        k[..12].copy_from_slice(uid);
        Ascon128::new(k).compute_mac(domain, uid, domain)
    }

    /// Compute the 16-byte Ascon-128 MAC authenticating bytes `0..112` of this vault record.
    pub fn compute_seal(&self, uid: &[u8; 12]) -> [u8; 16] {
        let k = Self::uid_key(uid, VAULT_DOMAIN);
        Ascon128::new(k).compute_mac(VAULT_DOMAIN, &self.as_bytes()[..112], uid)
    }

    /// Seal this vault record in place under `uid`.
    pub fn seal(&mut self, uid: &[u8; 12]) {
        self.ident = VAULT_IDENT;
        self.version = VAULT_VERSION;
        self.seal_mac = self.compute_seal(uid);
    }

    /// Constant-time integrity & authenticity verification against `uid`.
    pub fn verify_seal(&self, uid: &[u8; 12]) -> bool {
        if self.ident != VAULT_IDENT || self.version != VAULT_VERSION || self.mono_counter == 0 {
            return false;
        }
        let expected = self.compute_seal(uid);
        let mut diff = 0u8;
        for i in 0..16 {
            diff |= self.seal_mac[i] ^ expected[i];
        }
        diff == 0
    }

    /// Compute the 16-byte Ascon-128 MAC pinning `/apps/passcode.mod` bytes to this MCU.
    pub fn compute_mod_mac(uid: &[u8; 12], mod_bytes: &[u8]) -> [u8; 16] {
        let k = Self::uid_key(uid, MOD_DOMAIN);
        Ascon128::new(k).compute_mac(MOD_DOMAIN, mod_bytes, uid)
    }

    /// Constant-time check that `/apps/passcode.mod` matches the pinned `mod_mac`.
    pub fn verify_mod_mac(&self, uid: &[u8; 12], mod_bytes: &[u8]) -> bool {
        let expected = Self::compute_mod_mac(uid, mod_bytes);
        let mut diff = 0u8;
        for i in 0..16 {
            diff |= self.mod_mac[i] ^ expected[i];
        }
        diff == 0
    }

    /// Derive a 32-byte PIN verifier bound to `MCU_UID` + `salt` via stretched Ascon-128.
    #[inline(never)]
    pub fn derive_pin_verifier(uid: &[u8; 12], salt: &[u8; 16], pin: &[u8]) -> [u8; 32] {
        let mut k = Self::uid_key(uid, VAULT_DOMAIN);
        let mut state = Ascon128::new(k).compute_mac(salt, pin, uid);
        for round in 0u32..128 {
            state = Ascon128::new(state).compute_mac(salt, &round.to_le_bytes(), pin);
        }
        let hi = Ascon128::new(state).compute_mac(MOD_DOMAIN, salt, uid);
        k.fill(0);
        let mut out = [0u8; 32];
        out[..16].copy_from_slice(&state);
        out[16..].copy_from_slice(&hi);
        out
    }

    /// Constant-time PIN verification against `self.pin_verifier`.
    #[inline(never)]
    pub fn verify_pin(&self, uid: &[u8; 12], pin: &[u8]) -> bool {
        if !self.is_armed() {
            return true;
        }
        let got = Self::derive_pin_verifier(uid, &self.salt, pin);
        let mut diff = 0u8;
        for i in 0..32 {
            diff |= got[i] ^ self.pin_verifier[i];
        }
        diff == 0
    }
}

/// Stream-MAC `/apps/passcode.mod` directly from KernFS in 256 B chunks (zero heap, full-file MAC).
#[cfg(feature = "filesystem")]
#[inline(never)]
pub fn compute_fs_mod_mac<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    uid: &[u8; 12],
) -> Option<[u8; 16]> {
    let fd = fs.open("/apps/passcode.mod", false).ok()?;
    let k = SecVault::uid_key(uid, MOD_DOMAIN);
    let mut acc = *MOD_DOMAIN;
    let mut buf = [0u8; 256];
    let mut off = 0usize;
    loop {
        let n = fs.read_fd(fd, off, &mut buf).ok()?;
        if n == 0 {
            break;
        }
        acc = Ascon128::new(k).compute_mac(&acc, &buf[..n], &(off as u32).to_le_bytes());
        off += n;
    }
    if off == 0 { None } else { Some(acc) }
}

/// Select the newest authentic vault record from A/B ping-pong pages.
/// Returns `Some((vault, active_slot))` where `active_slot` is `0` (Page A) or `1` (Page B).
pub fn select_latest(
    page_a: &[u8; 128],
    page_b: &[u8; 128],
    uid: &[u8; 12],
) -> Option<(SecVault, u8)> {
    let va = SecVault::from_bytes(page_a);
    let vb = SecVault::from_bytes(page_b);
    let ok_a = va.verify_seal(uid);
    let ok_b = vb.verify_seal(uid);
    match (ok_a, ok_b) {
        (true, true) => {
            if vb.mono_counter > va.mono_counter {
                Some((vb, 1))
            } else {
                Some((va, 0))
            }
        }
        (true, false) => Some((va, 0)),
        (false, true) => Some((vb, 1)),
        (false, false) => None,
    }
}

/// Prepare the next strictly monotonic vault record & target ping-pong slot (`0` = A, `1` = B).
/// Guarantees `next.mono_counter == current + 1` (fails on `u32::MAX` overflow).
pub fn prepare_next(
    current: Option<(SecVault, u8)>,
    mut next: SecVault,
    uid: &[u8; 12],
) -> Option<(SecVault, u8)> {
    let (cur_cnt, target_slot) = match current {
        Some((v, slot)) => (v.mono_counter, slot ^ 1),
        None => (0, 0),
    };
    next.mono_counter = cur_cnt.checked_add(1)?;
    next.seal(uid);
    Some((next, target_slot))
}

/// Read the active authentic vault from PY32F071 internal Flash (`SECVAULT_PAGE_A`/`B`).
pub fn read_active() -> Option<(SecVault, u8)> {
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        let uid = bsp::uid::read_mcu_uid();
        let page_a = unsafe { &*(py32_hal::flash::SECVAULT_PAGE_A as *const [u8; 128]) };
        let page_b = unsafe { &*(py32_hal::flash::SECVAULT_PAGE_B as *const [u8; 128]) };
        select_latest(page_a, page_b, &uid)
    }
    #[cfg(not(all(not(test), target_arch = "arm")))]
    {
        None
    }
}

/// Commit a new vault state to the opposite A/B internal Flash page with strict monotonic increment.
pub fn commit_next(next: SecVault) -> Result<SecVault, ()> {
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        let uid = bsp::uid::read_mcu_uid();
        let cur = read_active();
        let (sealed, target_slot) = prepare_next(cur, next, &uid).ok_or(())?;
        let mut page = [0xFFu8; py32_hal::flash::FLASH_PAGE_SIZE];
        page[..128].copy_from_slice(sealed.as_bytes());
        let addr = if target_slot == 0 {
            py32_hal::flash::SECVAULT_PAGE_A
        } else {
            py32_hal::flash::SECVAULT_PAGE_B
        };
        py32_hal::flash::InternalFlash::program_page(addr, &page).map_err(|_| ())?;
        Ok(sealed)
    }
    #[cfg(not(all(not(test), target_arch = "arm")))]
    {
        let _ = next;
        Err(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_UID: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];

    #[test]
    fn ab_ping_pong_and_monotonic_rollback_protection() {
        let mut page_a = [0xFFu8; 128];
        let mut page_b = [0xFFu8; 128];
        assert!(select_latest(&page_a, &page_b, &TEST_UID).is_none());

        // Commit #1 -> Page A, mono_counter = 1
        let mut v1 = SecVault::empty();
        v1.flags = VAULT_FLAG_ARMED | VAULT_FLAG_LOCK_BOOT;
        v1.mod_mac = SecVault::compute_mod_mac(&TEST_UID, b"fake-passcode-mod-v1");
        let (s1, slot1) = prepare_next(None, v1, &TEST_UID).unwrap();
        assert_eq!(slot1, 0);
        assert_eq!(s1.mono_counter, 1);
        page_a.copy_from_slice(s1.as_bytes());

        let (r1, rs1) = select_latest(&page_a, &page_b, &TEST_UID).unwrap();
        assert_eq!(rs1, 0);
        assert_eq!(r1.mono_counter, 1);
        assert!(r1.verify_mod_mac(&TEST_UID, b"fake-passcode-mod-v1"));
        assert!(!r1.verify_mod_mac(&TEST_UID, b"fake-passcode-mod-v2"));

        // Commit #2 -> Page B, mono_counter = 2 (increment failed_attempts)
        let mut v2 = r1;
        v2.failed_attempts = 1;
        let (s2, slot2) = prepare_next(Some((r1, rs1)), v2, &TEST_UID).unwrap();
        assert_eq!(slot2, 1);
        assert_eq!(s2.mono_counter, 2);
        page_b.copy_from_slice(s2.as_bytes());

        let (r2, rs2) = select_latest(&page_a, &page_b, &TEST_UID).unwrap();
        assert_eq!(rs2, 1);
        assert_eq!(r2.mono_counter, 2);
        assert_eq!(r2.failed_attempts, 1);

        // Power-loss / tamper on Page B falls back cleanly to authentic Page A
        page_b[7] ^= 0x01;
        let (rf, rsf) = select_latest(&page_a, &page_b, &TEST_UID).unwrap();
        assert_eq!(rsf, 0);
        assert_eq!(rf.mono_counter, 1);

        // Wrong MCU UID rejects both pages
        let other_uid = [9u8; 12];
        assert!(select_latest(&page_a, &page_b, &other_uid).is_none());
    }
}
