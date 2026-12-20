//! Farad application binary interface: the one contract shared by the kernel,
//! firmware, RigWire and the C SDK.
//!
//! This crate has no dependencies. Every identifier here is declared exactly once;
//! `./farad abi` links this crate on the host and prints `sdk/c/krx_ops.h`
//! from the same tables the firmware dispatches on.
#![no_std]

/// ABI major version. Bump on any renumbered or retired operation; the loader
/// admits only packages built against this exact version.
pub const VERSION: u16 = 5;

mod cap;
mod ops;
mod pkg;
pub mod platform;
pub mod prop;
pub mod status;
pub mod tables;
pub mod types;

pub use cap::{Cap, CapIter, CapabilitySet};
pub use ops::{ArgKind, OP_TABLE, Op, OpDesc, Sig, domain, idx, missing_caps, op_flags, sub};
pub use pkg::{hash_app_action, hook, hook_id, icon, intent, scope};
pub use platform::{
    AbiStructHdr, AppGrantRecord, AuthScope, BoardCapabilities, CRASH_RECORD_IDENT, CrashRecord,
    ElevationToken, FaultCause, FaultSeverity, Handle, HandleKind, Intent, IntentAction, NavFrame,
    PkgStat, StatusBarContext, SwapPageHdr, TargetGeometry,
};
pub use status::Status;
pub use tables::{
    AddressScheme, BandPlanRecord, CodeplugManifest, ContactKind, ContactRecord, CpxSectionEntry,
    ExtRecord, FILE_ID_APP_BUNDLE, FILE_ID_APP_LEGACY, FILE_ID_BMP, FILE_ID_KRX,
    FILE_ID_RLE_BITMAP, FILE_ID_VFO, FileType, FmStationRecord, GeoRecord, IdentityRecord,
    KeyRecord, ListBlockRecord, ProfileRecord, RangePresetRecord, ScanHitRecord, TABLE_ID_BANDPLAN,
    TABLE_ID_CAPABILITIES, TABLE_ID_CHANNELS, TABLE_ID_CODEPLUG_MANIFEST, TABLE_ID_CONTACTS,
    TABLE_ID_EXT, TABLE_ID_FM_STATION, TABLE_ID_GEO, TABLE_ID_HITS, TABLE_ID_IDENTITY,
    TABLE_ID_KEYS, TABLE_ID_LISTS, TABLE_ID_META, TABLE_ID_PROFILES, TABLE_ID_RANGES,
    TABLE_ID_ZONE, TableFileHeader, TransportClass, VfoFileHeader, VfoOperatingMode, ZoneRecord,
    crc16_ccitt, fnv1a_hash64,
};
pub use types::*;

#[cfg(feature = "describe")]
pub mod describe {
    //! Names behind the numeric contract, for host-side generators only.
    pub use crate::cap::CAP_IDENTS;
    pub use crate::ops::{DOMAINS, DomainInfo, OpInfo, SUB_GROUPS, SubGroupInfo};
}
