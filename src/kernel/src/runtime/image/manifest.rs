//! KRX Cryptographic Capability Seal, Declarative App Config, and Action Declarations.

use super::KrxSummary;
use super::sections::SectionExecution;

pub const KRX_SEAL_DOMAIN: &[u8] = b"KRX-SEAL-V1";

/// Capabilities in the Signed System Tier requiring a valid cryptographic seal (`SECTION_SEAL = 0x0008`).
pub const PRIVILEGED_CAP_MASK: u32 = (1u32 << (::abi::Cap::FactoryCalib.bit() & 31))
    | (1u32 << (::abi::Cap::RawPeripheral.bit() & 31))
    | (1u32 << (::abi::Cap::StorageAdmin.bit() & 31));

/// 32-byte ($2^5$) Cryptographic Capability & Payload Seal (`SECTION_SEAL = 0x0008`).
///
/// Never uses a compiled-in symmetric key: callers MUST supply either a per-device
/// hardware-rooted secret key (`verify_summary_with_key`, `ALG_ASCON128_MAC`) or a
/// pinned post-quantum `LmsPublicKey` (`verify_lms`, `ALG_LMS_ASCON`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxSeal {
    pub version: u8,
    pub alg: u8,
    pub flags: u16,
    pub cap_mask: u32,
    pub payload_crc32: u32,
    pub min_abi: u16,
    pub exec_type: u8,
    pub profile_raw: u8,
    pub mac_tag: [u8; 16],
}

const _: () = assert!(core::mem::size_of::<KrxSeal>() == 32);

impl KrxSeal {
    pub const SIZE: usize = 32;
    pub const VERSION_V1: u8 = 1;
    pub const ALG_ASCON128_MAC: u8 = 1;
    pub const ALG_LMS_ASCON: u8 = 2;

    pub fn nonce_for_title(title: &str) -> [u8; 16] {
        let mut nonce = [0u8; 16];
        let b = title.as_bytes();
        let n = b.len().min(16);
        nonce[..n].copy_from_slice(&b[..n]);
        nonce
    }

    fn header_fields_match(summary: &KrxSummary<'_>, exec: &SectionExecution, body: &[u8]) -> bool {
        if body.len() < 16 || body[0] != Self::VERSION_V1 {
            return false;
        }
        let cap_mask = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        let payload_crc = u32::from_le_bytes([body[8], body[9], body[10], body[11]]);
        let min_abi = u16::from_le_bytes([body[12], body[13]]);
        let exec_type = body[14];
        let profile_raw = body[15];
        cap_mask == summary.caps.raw()
            && payload_crc != 0
            && payload_crc == summary.preamble.payload_crc32
            && min_abi == summary.abi
            && exec_type == (summary.exec_type as u8)
            && profile_raw == summary.profile(exec).raw_code()
    }

    /// Verify a device-bound `Ascon-128-MAC` capability seal using a per-device hardware-rooted key.
    #[inline(never)]
    pub fn verify_summary_with_key(
        summary: &KrxSummary<'_>,
        exec: &SectionExecution,
        device_seal_key: &[u8; 16],
    ) -> bool {
        let Some(body) = summary.aux.seal else {
            return false;
        };
        if body.len() < Self::SIZE
            || body[1] != Self::ALG_ASCON128_MAC
            || !Self::header_fields_match(summary, exec, body)
        {
            return false;
        }
        let mut tag = [0u8; 16];
        tag.copy_from_slice(&body[16..32]);
        let nonce = Self::nonce_for_title(summary.title.unwrap_or("App"));
        crypto::ascon::Ascon128::new(*device_seal_key)
            .verify_mac(&nonce, KRX_SEAL_DOMAIN, &body[..16], &tag)
            .is_ok()
    }

    /// Verify an asymmetric post-quantum `LMS-Ascon` capability seal (`ALG_LMS_ASCON = 2`)
    /// against a pinned 32-byte `LmsPublicKey`.
    pub fn verify_lms(
        summary: &KrxSummary<'_>,
        exec: &SectionExecution,
        pinned_pk: &crypto::lms::LmsPublicKey,
    ) -> bool {
        let Some(body) = summary.aux.seal else {
            return false;
        };
        if body.len() <= 16
            || body[1] != Self::ALG_LMS_ASCON
            || !Self::header_fields_match(summary, exec, body)
        {
            return false;
        }
        let mut h = crypto::ascon::AsconHash256::new_hasher();
        h.update(KRX_SEAL_DOMAIN);
        h.update(&body[..16]);
        let digest = h.finalize();
        crypto::lms::verify_lms_ascon(&body[16..], &digest, pinned_pk).is_some()
    }
}

/// Declarative App Config Header (`SECTION_CONFIG = 0x0007`, 16 bytes)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxConfigHeader {
    pub version: u16,
    pub item_count: u8,
    pub cfg_bytes: u8,
    pub schema_crc: u32,
    pub reserved: [u8; 8],
}

impl KrxConfigHeader {
    pub const SIZE: usize = 16;

    pub fn parse(body: &[u8]) -> Option<Self> {
        if body.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            version: u16::from_le_bytes([body[0], body[1]]),
            item_count: body[2],
            cfg_bytes: body[3],
            schema_crc: u32::from_le_bytes([body[4], body[5], body[6], body[7]]),
            reserved: [0; 8],
        })
    }
}

const _: () = assert!(core::mem::size_of::<KrxConfigHeader>() == 16);

pub const CFG_KIND_TOGGLE: u8 = 0;
pub const CFG_KIND_CHOICE: u8 = 1;
pub const CFG_KIND_RANGE: u8 = 2;

/// Declarative App Config Field Descriptor (`SECTION_CONFIG = 0x0007`, 16 bytes per field)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxConfigItem {
    pub offset: u8,
    pub kind: u8,
    pub flags: u8,
    pub step: u8,
    pub default_v: i16,
    pub min_v: i16,
    pub max_v: i16,
    pub label_off: u16,
    pub aux_off: u16,
    pub reserved: u16,
}

impl KrxConfigItem {
    pub const SIZE: usize = 16;

    pub fn parse(body: &[u8], idx: usize) -> Option<Self> {
        let off = (idx + 1) << 4;
        if off + Self::SIZE > body.len() {
            return None;
        }
        let s = &body[off..off + Self::SIZE];
        Some(Self {
            offset: s[0],
            kind: s[1],
            flags: s[2],
            step: s[3],
            default_v: i16::from_le_bytes([s[4], s[5]]),
            min_v: i16::from_le_bytes([s[6], s[7]]),
            max_v: i16::from_le_bytes([s[8], s[9]]),
            label_off: u16::from_le_bytes([s[10], s[11]]),
            aux_off: u16::from_le_bytes([s[12], s[13]]),
            reserved: 0,
        })
    }
}

const _: () = assert!(core::mem::size_of::<KrxConfigItem>() == 16);

/// Declared App Action Entry (`SECTION_ACTIONS = 0x000B`, 16 bytes)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxActionDecl {
    /// App-local action ID passed to `entry(event)` via launch args (0 = default launch)
    pub action_id: u16,
    /// Scope mask of `abi::scope` bits: where the OS surfaces this action
    pub scope_mask: u8,
    pub flags: u8,
    /// ASCII NUL-terminated label
    pub label: [u8; 12],
}

impl KrxActionDecl {
    pub const SIZE: usize = 16;

    #[inline(always)]
    pub const fn count(body: &[u8]) -> usize {
        body.len() >> 4
    }

    pub fn parse(body: &[u8], idx: usize) -> Option<Self> {
        let off = idx << 4;
        if off + Self::SIZE > body.len() {
            return None;
        }
        let s = &body[off..off + Self::SIZE];
        let mut label = [0u8; 12];
        label.copy_from_slice(&s[4..16]);
        Some(Self {
            action_id: u16::from_le_bytes([s[0], s[1]]),
            scope_mask: s[2],
            flags: s[3],
            label,
        })
    }

    pub fn label_str(&self) -> &str {
        let len = self.label.iter().position(|&b| b == 0).unwrap_or(12);
        utils::format::ascii_str(&self.label[..len]).unwrap_or("")
    }
}

const _: () = assert!(core::mem::size_of::<KrxActionDecl>() == 16);
