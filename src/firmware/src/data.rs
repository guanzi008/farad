//! Structured Data, Documents, and Filesystem Formats for KERN OS Firmware.
//!
//! All canonical ORTF v1.0 power-of-two record & table definitions live in `abi::tables`
//! (shared zero-copy with `kernel`, `.pkg` SDKs, `kern-emu`, and external firmwares).
//! This module re-exports them alongside `VfoSnapshotFile` and the SRAM `arena`.

pub mod arena;
pub mod records;

pub use ::abi::tables::{
    AddressScheme, BandPlanRecord, CodeplugManifest, ContactKind, ContactRecord,
    FILE_ID_APP_BUNDLE, FILE_ID_APP_LEGACY, FILE_ID_BMP, FILE_ID_KRX, FILE_ID_RLE_BITMAP,
    FILE_ID_VFO, FileType, FmStationRecord, ScanHitRecord, TABLE_ID_BANDPLAN,
    TABLE_ID_CAPABILITIES, TABLE_ID_CHANNELS, TABLE_ID_CODEPLUG_MANIFEST, TABLE_ID_CONTACTS,
    TABLE_ID_FM_STATION, TABLE_ID_HITS, TABLE_ID_ZONE, TableFileHeader, TransportClass,
    VfoFileHeader, VfoOperatingMode, ZoneRecord, crc16_ccitt, fnv1a_hash64,
};
pub use arena::*;
pub use kernel::service::radio::{ChannelExtension, ChannelRecord, ExtensionTag};
pub use records::VfoSnapshotFile;
