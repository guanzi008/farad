//! CPX (`Codeplug Exchange v1.0`) — Truly Protocol-Agnostic Power-of-Two Radio Record Contracts.
//!
//! Zero-dependency, zero-heap, naturally aligned `#[repr(C)]` formats shared identically across
//! the microkernel, firmware, `.pkg` SDKs, `farad-emu`, `RigWire`, and external C89 firmwares
//! (`sdk/open/cpx.h`).
//!
//! Geometry Invariants:
//! - Exact power-of-two record strides (`16 B`, `32 B`, `64 B`) so records never straddle
//!   4096-byte flash erase sectors and random seeking is a single bit-shift:
//!   `byte_offset = 16 + (index << N)`.
//! - Flat, uncompressed files under `/user/` — no proprietary archive containers.

use crate::icon;

/// Compute CRC-16/CCITT-FALSE (poly `0x1021`, init `0xFFFF`, check `"123456789" == 0x29B1`).
#[inline]
pub const fn crc16_ccitt(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    let mut i = 0;
    while i < bytes.len() {
        crc ^= (bytes[i] as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
            bit += 1;
        }
        i += 1;
    }
    crc
}

/// Read a NUL-terminated UTF-8 / ASCII string from a fixed-size record field.
#[inline]
pub fn read_fixed_str(buf: &[u8]) -> &str {
    let mut len = 0;
    while len < buf.len() && buf[len] != 0 {
        len += 1;
    }
    core::str::from_utf8(&buf[..len]).unwrap_or("")
}

/// Zero-fill `dst` and copy up to `max_len` bytes of `s` into it.
#[inline]
pub fn write_fixed_str(dst: &mut [u8], s: &str, max_len: usize) {
    let mut i = 0;
    while i < dst.len() {
        dst[i] = 0;
        i += 1;
    }
    let bytes = s.as_bytes();
    let copy_len = if bytes.len() < max_len {
        bytes.len()
    } else {
        max_len
    };
    let copy_len = if copy_len < dst.len() {
        copy_len
    } else {
        dst.len()
    };
    let mut j = 0;
    while j < copy_len {
        dst[j] = bytes[j];
        j += 1;
    }
}

/// Deterministic 64-bit FNV-1a hash for hierarchical topic paths and URI strings.
#[inline]
pub const fn fnv1a_hash64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(PRIME);
        i += 1;
    }
    hash
}

// ── File Type Taxonomy & Canonical FourCC Format Identifiers ────────────────

/// System-wide file type taxonomy with natural file extensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FileType {
    GenericFile = 0,
    Directory = 1,
    Channels = 2,
    Contacts = 3,
    VfoSnapshot = 4,
    BandPlan = 5,
    FmBroadcast = 6,
    Settings = 7,
    AppExecutable = 8,
    Bitmap = 9,
    RleBitmap = 10,
    Log = 11,
    RawData = 12,
    Zones = 13,
    ScannerHits = 14,
    ToneSequence = 15,
    Calibration = 16,
    Font = 17,
    Firmware = 18,
    Signature = 19,
    Message = 20,
    Text = 21,
    Script = 22,
    Audio = 23,
    Key = 24,
    Table = 25,
    Archive = 26,
    Map = 27,
    Language = 28,
}

impl FileType {
    /// Return the canonical file extension for this table/file type.
    pub const fn extension(&self) -> &'static str {
        match self {
            FileType::GenericFile => "bin",
            FileType::Directory => "",
            FileType::Channels => "ch",
            FileType::Contacts => "ct",
            FileType::VfoSnapshot => "vfo",
            FileType::BandPlan => "bnd",
            FileType::FmBroadcast => "fm",
            FileType::Settings => "cfg",
            FileType::AppExecutable => "pkg",
            FileType::Bitmap => "bmp",
            FileType::RleBitmap => "rle",
            FileType::Log => "log",
            FileType::RawData => "raw",
            FileType::Zones => "zn",
            FileType::ScannerHits => "hit",
            FileType::ToneSequence => "ton",
            FileType::Calibration => "dat",
            FileType::Font => "fnt",
            FileType::Firmware => "xfw",
            FileType::Signature => "sig",
            FileType::Message => "msg",
            FileType::Text => "txt",
            FileType::Script => "scr",
            FileType::Audio => "aud",
            FileType::Key => "key",
            FileType::Table => "csv",
            FileType::Archive => "bak",
            FileType::Map => "map",
            FileType::Language => "lng",
        }
    }

    /// Return the `abi::icon` glyph identifier representing this file type.
    pub const fn icon_id(&self) -> u8 {
        match self {
            FileType::GenericFile => icon::FILE_UNKNOWN,
            FileType::RawData => icon::FILE_BIN,
            FileType::Directory => icon::FILE_FOLDER,
            FileType::Channels => icon::CH,
            FileType::Contacts => icon::FILE_CONTACTS,
            FileType::VfoSnapshot => icon::VFO,
            FileType::BandPlan => icon::FILE_BANDPLAN,
            FileType::FmBroadcast => icon::FILE_FM,
            FileType::Settings => icon::FILE_CFG,
            FileType::AppExecutable => icon::APPS,
            FileType::Bitmap | FileType::RleBitmap => icon::FILE_IMAGE,
            FileType::Log => icon::FILE_LOG,
            FileType::Zones => icon::FILE_ZONES,
            FileType::ScannerHits => icon::FILE_HITS,
            FileType::ToneSequence => icon::FILE_TONES,
            FileType::Calibration => icon::FILE_CALIB,
            FileType::Font => icon::FILE_FONT,
            FileType::Firmware => icon::FILE_FW,
            FileType::Signature => icon::FILE_CERT,
            FileType::Message => icon::FILE_MSG,
            FileType::Text => icon::FILE_TEXT,
            FileType::Script => icon::FILE_SCRIPT,
            FileType::Audio => icon::FILE_AUDIO,
            FileType::Key => icon::FILE_KEY,
            FileType::Table => icon::FILE_TABLE,
            FileType::Archive => icon::FILE_ARCHIVE,
            FileType::Map => icon::FILE_MAP,
            FileType::Language => icon::FONT,
        }
    }

    /// Classify a file type based on its filename or path.
    pub fn from_filename(name: &str) -> Self {
        if name.ends_with(".ch") {
            FileType::Channels
        } else if name.ends_with(".ct") {
            FileType::Contacts
        } else if name.ends_with(".vfo") {
            FileType::VfoSnapshot
        } else if name.ends_with(".bnd") {
            FileType::BandPlan
        } else if name.ends_with(".zn") {
            FileType::Zones
        } else if name.ends_with(".hit") {
            FileType::ScannerHits
        } else if name.ends_with(".fm") {
            FileType::FmBroadcast
        } else if name.ends_with(".cfg") || name.ends_with(".set") || name.ends_with(".sys") {
            FileType::Settings
        } else if name.ends_with(".pkg") || name.ends_with(".app") || name.ends_with(".mod") {
            FileType::AppExecutable
        } else if name.ends_with(".ton") {
            FileType::ToneSequence
        } else if name.ends_with(".dat") {
            FileType::Calibration
        } else if name.ends_with(".sig") {
            FileType::Signature
        } else if name.ends_with(".fnt") {
            FileType::Font
        } else if name.ends_with(".lng") {
            FileType::Language
        } else if name.ends_with(".xfw") {
            FileType::Firmware
        } else if name.ends_with(".msg") {
            FileType::Message
        } else if name.ends_with(".txt") || name.ends_with(".md") {
            FileType::Text
        } else if name.ends_with(".scr") || name.ends_with(".sh") {
            FileType::Script
        } else if name.ends_with(".aud") || name.ends_with(".wav") {
            FileType::Audio
        } else if name.ends_with(".key") {
            FileType::Key
        } else if name.ends_with(".csv") || name.ends_with(".tbl") {
            FileType::Table
        } else if name.ends_with(".bak") {
            FileType::Archive
        } else if name.ends_with(".map") || name.ends_with(".gpx") {
            FileType::Map
        } else if name.ends_with(".bmp") {
            FileType::Bitmap
        } else if name.ends_with(".rle") {
            FileType::RleBitmap
        } else if name.ends_with(".log") {
            FileType::Log
        } else if name.ends_with(".raw") || name.ends_with(".bin") {
            FileType::RawData
        } else {
            FileType::GenericFile
        }
    }

    /// Single-character visual glyph / indicator for compact file managers.
    pub const fn glyph_char(&self) -> char {
        match self {
            FileType::GenericFile => 'F',
            FileType::Directory => 'D',
            FileType::Channels => 'C',
            FileType::Contacts => 'T',
            FileType::VfoSnapshot => 'V',
            FileType::BandPlan => 'B',
            FileType::FmBroadcast => 'R',
            FileType::Settings => 'S',
            FileType::AppExecutable => 'A',
            FileType::Bitmap | FileType::RleBitmap => 'I',
            FileType::Log => 'L',
            FileType::RawData => 'W',
            FileType::Zones => 'Z',
            FileType::ScannerHits => 'H',
            FileType::ToneSequence => 'M',
            FileType::Calibration => 'K',
            FileType::Font => 'N',
            FileType::Firmware => 'U',
            FileType::Signature => 'G',
            FileType::Message => 'E',
            FileType::Text => 'X',
            FileType::Script => 'P',
            FileType::Audio => 'O',
            FileType::Key => 'Y',
            FileType::Table => 'Q',
            FileType::Archive => 'J',
            FileType::Map => 'G',
            FileType::Language => 'L',
        }
    }
}

/// Canonical unbranded FourCC format identifiers for native CPX filesystem tables.
pub const TABLE_ID_CHANNELS: u32 = u32::from_be_bytes(*b"CHAN");
pub const TABLE_ID_PROFILES: u32 = u32::from_be_bytes(*b"PROF");
pub const TABLE_ID_CONTACTS: u32 = u32::from_be_bytes(*b"CONT");
pub const TABLE_ID_BANDPLAN: u32 = u32::from_be_bytes(*b"BNDP");
pub const TABLE_ID_HITS: u32 = u32::from_be_bytes(*b"HITS");
pub const TABLE_ID_ZONE: u32 = u32::from_be_bytes(*b"ZONE");
pub const TABLE_ID_LISTS: u32 = u32::from_be_bytes(*b"LIST");
pub const TABLE_ID_RANGES: u32 = u32::from_be_bytes(*b"RFSC");
pub const TABLE_ID_FM_STATION: u32 = u32::from_be_bytes(*b"FMBC");
pub const TABLE_ID_GEO: u32 = u32::from_be_bytes(*b"GEO ");
pub const TABLE_ID_IDENTITY: u32 = u32::from_be_bytes(*b"IDEN");
pub const TABLE_ID_KEYS: u32 = u32::from_be_bytes(*b"KEYS");
pub const TABLE_ID_EXT: u32 = u32::from_be_bytes(*b"XREC");
pub const TABLE_ID_META: u32 = u32::from_be_bytes(*b"META");
pub const TABLE_ID_CAPABILITIES: u32 = u32::from_be_bytes(*b"RCAP");
pub const TABLE_ID_CODEPLUG_MANIFEST: u32 = u32::from_be_bytes(*b"CPX1");
pub const FILE_ID_VFO: u32 = u32::from_be_bytes(*b"VFO ");
pub const FILE_ID_APP_BUNDLE: u32 = 0x58524B7F;
pub const FILE_ID_KRX: u32 = FILE_ID_APP_BUNDLE;
pub const FILE_ID_APP_LEGACY: u32 = 0x7F505041;
pub const FILE_ID_BMP: u16 = 0x4D42;
pub const FILE_ID_RLE_BITMAP: u32 = 0x4D424C52;

// ── 1. TableFileHeader (16 B, 2^4) ──────────────────────────────────────────

/// Naturally-aligned 16-byte header for fixed-stride ORTF record tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct TableFileHeader {
    pub ident: u32,
    pub version: u16,
    pub record_count: u16,
    pub max_records: u16,
    pub record_stride: u16,
    pub active_bank: u8,
    pub flags: u8,
    pub crc16: u16,
}

const _: () = {
    assert!(core::mem::size_of::<TableFileHeader>() == 16);
    assert!(core::mem::align_of::<TableFileHeader>() == 4);
};

impl TableFileHeader {
    pub const SIZE: usize = 16;

    pub const FLAG_SORTED: u8 = 1 << 0;
    pub const FLAG_READ_ONLY: u8 = 1 << 1;
    pub const FLAG_HAS_EXT_TAGS: u8 = 1 << 2;
    pub const FLAG_DIRTY: u8 = 1 << 3;
    pub const FLAG_FREQ_X10: u8 = 1 << 4;
    pub const FLAG_LZ4_WIRE: u8 = 1 << 5;

    pub const fn new_table(ident: u32, record_stride: u16, max_records: u16) -> Self {
        Self {
            ident,
            version: 0x0100,
            record_count: 0,
            max_records,
            record_stride,
            active_bank: 0,
            flags: 0,
            crc16: 0,
        }
    }

    pub const fn new_channels(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_CHANNELS, 64, max_records)
    }

    pub const fn new_contacts(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_CONTACTS, 32, max_records)
    }

    pub const fn new_zones(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_ZONE, 32, max_records)
    }

    pub const fn new_bandplans(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_BANDPLAN, 32, max_records)
    }

    pub const fn new_hits(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_HITS, 32, max_records)
    }

    pub const fn new_fm_stations(max_records: u16) -> Self {
        Self::new_table(TABLE_ID_FM_STATION, 16, max_records)
    }

    /// Return power-of-two shift `N` where `record_stride == (1 << N)`.
    #[inline(always)]
    pub const fn stride_shift(&self) -> Option<u32> {
        match self.record_stride {
            16 => Some(4),
            32 => Some(5),
            64 => Some(6),
            _ => None,
        }
    }

    /// Compute exact byte offset `16 + (index << N)` in O(1).
    #[inline(always)]
    pub const fn record_offset(&self, index: u16) -> Option<usize> {
        match self.stride_shift() {
            Some(shift) => Some(Self::SIZE + ((index as usize) << shift)),
            None => None,
        }
    }

    /// Compute CRC-16/CCITT-FALSE over header bytes `[0..14]`.
    #[inline]
    pub fn compute_crc16(&self) -> u16 {
        crc16_ccitt(&self.as_bytes()[..14])
    }

    /// Seal `crc16` with the computed header checksum.
    #[inline]
    pub fn seal(&mut self) {
        self.crc16 = self.compute_crc16();
    }

    /// Verify `crc16` matches header bytes `[0..14]`.
    #[inline]
    pub fn verify_crc16(&self) -> bool {
        self.crc16 == self.compute_crc16()
    }

    #[inline(always)]
    pub const fn is_valid_channels(&self) -> bool {
        self.ident == TABLE_ID_CHANNELS && self.record_stride == 64
    }

    #[inline(always)]
    pub const fn is_valid_contacts(&self) -> bool {
        self.ident == TABLE_ID_CONTACTS && self.record_stride == 32
    }

    #[inline(always)]
    pub const fn is_valid_zones(&self) -> bool {
        self.ident == TABLE_ID_ZONE && self.record_stride == 32
    }

    #[inline(always)]
    pub const fn is_valid_bandplans(&self) -> bool {
        self.ident == TABLE_ID_BANDPLAN && self.record_stride == 32
    }

    #[inline(always)]
    pub const fn is_valid_hits(&self) -> bool {
        self.ident == TABLE_ID_HITS && self.record_stride == 32
    }

    #[inline(always)]
    pub const fn is_valid_fm_stations(&self) -> bool {
        self.ident == TABLE_ID_FM_STATION && self.record_stride == 16
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 16] {
        unsafe { &*(self as *const Self as *const [u8; 16]) }
    }

    #[inline(always)]
    pub fn as_bytes_mut(&mut self) -> &mut [u8; 16] {
        unsafe { &mut *(self as *mut Self as *mut [u8; 16]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 16]) -> Self {
        Self {
            ident: u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            version: u16::from_ne_bytes([bytes[4], bytes[5]]),
            record_count: u16::from_ne_bytes([bytes[6], bytes[7]]),
            max_records: u16::from_ne_bytes([bytes[8], bytes[9]]),
            record_stride: u16::from_ne_bytes([bytes[10], bytes[11]]),
            active_bank: bytes[12],
            flags: bytes[13],
            crc16: u16::from_ne_bytes([bytes[14], bytes[15]]),
        }
    }
}

// ── 2. CodeplugManifest (64 B, 2^6, FourCC "CPX1") ──────────────────────────

/// 64-byte CPX Codeplug Manifest & Single-File `.cpx` Bundle Header (`"CPX1"`).
///
/// Summarizes flat `/user/*.{ch,prf,ct,zn,lst,bnd,fm,geo,key,ox}` tables for 1-packet
/// delta sync over RigWire, radio-to-radio cloning, and zero-translation `.cpx` interchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CodeplugManifest {
    pub ident: u32,
    pub version: u16,
    pub flags: u16,
    pub channel_count: u16,
    pub profile_count: u16,
    pub contact_count: u16,
    pub zone_count: u16,
    pub list_count: u16,
    pub schema_caps: u16,
    pub channels_crc32: u32,
    pub profiles_crc32: u32,
    pub contacts_crc32: u32,
    pub zones_crc32: u32,
    pub modified_utc: u32,
    pub label: [u8; 16],
    pub region_tag: [u8; 4],
    pub section_count: u16,
    pub header_crc16: u16,
}

const _: () = {
    assert!(core::mem::size_of::<CodeplugManifest>() == 64);
    assert!(core::mem::align_of::<CodeplugManifest>() == 4);
};

impl CodeplugManifest {
    pub const SIZE: usize = 64;

    pub const CAP_CHANNELS: u16 = 1 << 0;
    pub const CAP_PROFILES: u16 = 1 << 1;
    pub const CAP_CONTACTS: u16 = 1 << 2;
    pub const CAP_ZONES: u16 = 1 << 3;
    pub const CAP_LISTS: u16 = 1 << 4;
    pub const CAP_BANDPLANS: u16 = 1 << 5;
    pub const CAP_FM_STATIONS: u16 = 1 << 6;
    pub const CAP_GEO: u16 = 1 << 7;
    pub const CAP_KEYS: u16 = 1 << 8;
    pub const CAP_EXT: u16 = 1 << 9;

    pub const fn empty() -> Self {
        Self {
            ident: TABLE_ID_CODEPLUG_MANIFEST,
            version: 0x0100,
            flags: 0,
            channel_count: 0,
            profile_count: 0,
            contact_count: 0,
            zone_count: 0,
            list_count: 0,
            schema_caps: Self::CAP_CHANNELS
                | Self::CAP_PROFILES
                | Self::CAP_CONTACTS
                | Self::CAP_ZONES
                | Self::CAP_LISTS
                | Self::CAP_BANDPLANS
                | Self::CAP_FM_STATIONS,
            channels_crc32: 0,
            profiles_crc32: 0,
            contacts_crc32: 0,
            zones_crc32: 0,
            modified_utc: 0,
            label: [0; 16],
            region_tag: *b"IARU",
            section_count: 0,
            header_crc16: 0,
        }
    }

    pub fn label_as_str(&self) -> &str {
        read_fixed_str(&self.label)
    }

    pub fn set_label(&mut self, s: &str) {
        write_fixed_str(&mut self.label, s, 16);
    }

    #[inline]
    pub fn compute_crc16(&self) -> u16 {
        crc16_ccitt(&self.as_bytes()[..62])
    }

    #[inline]
    pub fn seal(&mut self) {
        self.header_crc16 = self.compute_crc16();
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        self.ident == TABLE_ID_CODEPLUG_MANIFEST && self.header_crc16 == self.compute_crc16()
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 64] {
        unsafe { &*(self as *const Self as *const [u8; 64]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 64]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 3. ContactRecord (32 B, 2^5, `/user/contacts.ct`, Header `CONT`) ────────

/// Protocol-agnostic semantic entity kind of a contact record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ContactKind {
    Endpoint = 0,
    Group = 1,
    Topic = 2,
    Relay = 3,
    Service = 4,
}

impl ContactKind {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::Group,
            2 => Self::Topic,
            3 => Self::Relay,
            4 => Self::Service,
            _ => Self::Endpoint,
        }
    }
}

/// Protocol-agnostic encoding scheme for the 64-bit `id: [u8; 8]` field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AddressScheme {
    None = 0,
    Numeric = 1,
    Ascii = 2,
    Mac48 = 3,
    Eui64 = 4,
    Base40 = 5,
    TopicHash = 6,
    ToneSeq = 7,
}

impl AddressScheme {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Self {
        match val {
            1 => Self::Numeric,
            2 => Self::Ascii,
            3 => Self::Mac48,
            4 => Self::Eui64,
            5 => Self::Base40,
            6 => Self::TopicHash,
            7 => Self::ToneSeq,
            _ => Self::None,
        }
    }
}

/// Optional physical/transport layer class hint for routing and modulation selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TransportClass {
    Any = 0,
    ToneSignaling = 1,
    BasebandFsk = 2,
    AudioAfsk = 3,
    DigitalVoice = 4,
    VernierSubHz = 5,
}

/// 32-byte naturally-aligned, power-of-two universal contact, group, and topic record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ContactRecord {
    pub id: [u8; 8],
    pub parent_group: u16,
    pub flags: u16,
    pub kind: u8,
    pub scheme: u8,
    pub transport: u8,
    pub routing_policy: u8,
    pub last_rssi_dbm: i8,
    pub link_metric: u8,
    pub name: [u8; 14],
}

const _: () = {
    assert!(core::mem::size_of::<ContactRecord>() == 32);
    assert!(core::mem::align_of::<ContactRecord>() == 2);
};

impl ContactRecord {
    pub const SIZE: usize = 32;
    pub const STRIDE_SHIFT: u32 = 5;

    pub const FLAG_MUTE_UNTIL_MATCH: u16 = 1 << 0;
    pub const FLAG_FAVORITE: u16 = 1 << 1;
    pub const FLAG_ACTIVE_NEIGHBOR: u16 = 1 << 2;
    pub const FLAG_ENCRYPTED: u16 = 1 << 3;
    pub const FLAG_AUTO_ACK: u16 = 1 << 4;
    pub const FLAG_SUBSCRIBED: u16 = 1 << 5;
    pub const FLAG_TX_PRESENCE: u16 = 1 << 6;
    pub const FLAG_RELAY_ALLOW: u16 = 1 << 7;
    pub const FLAG_PRIORITY_ALERT: u16 = 1 << 8;
    pub const FLAG_BEACON_TARGET: u16 = 1 << 9;
    pub const FLAG_SYSTEM_LOCKED: u16 = 1 << 10;

    pub const fn empty() -> Self {
        Self {
            id: [0; 8],
            parent_group: 0,
            flags: 0,
            kind: ContactKind::Endpoint as u8,
            scheme: AddressScheme::None as u8,
            transport: TransportClass::Any as u8,
            routing_policy: 0x03,
            last_rssi_dbm: -128,
            link_metric: 0,
            name: [0; 14],
        }
    }

    pub fn new_mac48(kind: ContactKind, mac: [u8; 6], sub_port: u16, name: &str) -> Self {
        let mut rec = Self::empty();
        rec.kind = kind as u8;
        rec.scheme = AddressScheme::Mac48 as u8;
        rec.id[0..6].copy_from_slice(&mac);
        rec.id[6..8].copy_from_slice(&sub_port.to_be_bytes());
        rec.set_name(name);
        rec
    }

    pub fn new_numeric(kind: ContactKind, id: u32, name: &str) -> Self {
        let mut rec = Self::empty();
        rec.kind = kind as u8;
        rec.scheme = AddressScheme::Numeric as u8;
        rec.id[4..8].copy_from_slice(&id.to_be_bytes());
        rec.set_name(name);
        rec
    }

    pub fn new_group(group_id: u32, name: &str) -> Self {
        let mut rec = Self::new_numeric(ContactKind::Group, group_id, name);
        rec.flags = Self::FLAG_SUBSCRIBED;
        rec
    }

    pub fn new_topic(topic_uri: &str, display_name: &str) -> Self {
        let mut rec = Self::empty();
        rec.kind = ContactKind::Topic as u8;
        rec.flags = Self::FLAG_SUBSCRIBED;
        let uri_bytes = topic_uri.as_bytes();
        if !uri_bytes.is_empty() && uri_bytes.len() <= 8 {
            rec.scheme = AddressScheme::Ascii as u8;
            rec.id[..uri_bytes.len()].copy_from_slice(uri_bytes);
        } else {
            rec.scheme = AddressScheme::TopicHash as u8;
            rec.id = fnv1a_hash64(uri_bytes).to_be_bytes();
        }
        rec.set_name(display_name);
        rec
    }

    pub fn new_ascii(kind: ContactKind, ascii_id: &str, name: &str) -> Self {
        let mut rec = Self::empty();
        rec.kind = kind as u8;
        rec.scheme = AddressScheme::Ascii as u8;
        let bytes = ascii_id.as_bytes();
        let len = bytes.len().min(8);
        rec.id[..len].copy_from_slice(&bytes[..len]);
        rec.set_name(name);
        rec
    }

    pub fn new_tone_seq(digits: &[u8], name: &str) -> Self {
        let mut rec = Self::empty();
        rec.kind = ContactKind::Endpoint as u8;
        rec.scheme = AddressScheme::ToneSeq as u8;
        rec.transport = TransportClass::ToneSignaling as u8;
        rec.id = [0xFF; 8];
        let count = digits.len().min(16);
        let mut i = 0;
        while i < count {
            let nib = digits[i] & 0x0F;
            let byte_idx = i >> 1;
            if (i & 1) == 0 {
                rec.id[byte_idx] = (nib << 4) | 0x0F;
            } else {
                rec.id[byte_idx] = (rec.id[byte_idx] & 0xF0) | nib;
            }
            i += 1;
        }
        rec.set_name(name);
        rec
    }

    pub fn decode_tone_seq(&self, out: &mut [u8; 16]) -> usize {
        if self.address_scheme() != AddressScheme::ToneSeq {
            return 0;
        }
        let mut count = 0;
        let mut i = 0;
        while i < 8 {
            let hi = (self.id[i] >> 4) & 0x0F;
            if hi == 0x0F {
                break;
            }
            out[count] = hi;
            count += 1;
            let lo = self.id[i] & 0x0F;
            if lo == 0x0F {
                break;
            }
            out[count] = lo;
            count += 1;
            i += 1;
        }
        count
    }

    #[inline(always)]
    pub const fn contact_kind(&self) -> ContactKind {
        ContactKind::from_u8(self.kind)
    }

    #[inline(always)]
    pub const fn address_scheme(&self) -> AddressScheme {
        AddressScheme::from_u8(self.scheme)
    }

    #[inline(always)]
    pub const fn is_occupied(&self) -> bool {
        self.scheme != (AddressScheme::None as u8) || self.name[0] != 0
    }

    #[inline(always)]
    pub const fn is_group_or_topic(&self) -> bool {
        matches!(self.contact_kind(), ContactKind::Group | ContactKind::Topic)
    }

    #[inline(always)]
    pub const fn is_subscribed(&self) -> bool {
        (self.flags & Self::FLAG_SUBSCRIBED) != 0
    }

    #[inline(always)]
    pub const fn numeric_id(&self) -> u32 {
        u32::from_be_bytes([self.id[4], self.id[5], self.id[6], self.id[7]])
    }

    #[inline(always)]
    pub const fn numeric_id_u64(&self) -> u64 {
        u64::from_be_bytes(self.id)
    }

    #[inline(always)]
    pub const fn mac48(&self) -> [u8; 6] {
        [
            self.id[0], self.id[1], self.id[2], self.id[3], self.id[4], self.id[5],
        ]
    }

    #[inline(always)]
    pub const fn sub_port(&self) -> u16 {
        u16::from_be_bytes([self.id[6], self.id[7]])
    }

    #[inline(always)]
    pub const fn max_hops(&self) -> u8 {
        self.routing_policy & 0x0F
    }

    #[inline(always)]
    pub const fn qos_priority(&self) -> u8 {
        (self.routing_policy >> 4) & 0x0F
    }

    #[inline(always)]
    pub fn set_routing_policy(&mut self, qos: u8, max_hops: u8) {
        self.routing_policy = ((qos & 0x0F) << 4) | (max_hops & 0x0F);
    }

    pub fn matches_topic(&self, topic_uri: &str) -> bool {
        if self.contact_kind() != ContactKind::Topic {
            return false;
        }
        let uri_bytes = topic_uri.as_bytes();
        match self.address_scheme() {
            AddressScheme::Ascii => {
                if uri_bytes.len() > 8 {
                    return false;
                }
                let mut expected = [0u8; 8];
                expected[..uri_bytes.len()].copy_from_slice(uri_bytes);
                self.id == expected
            }
            AddressScheme::TopicHash => self.id == fnv1a_hash64(uri_bytes).to_be_bytes(),
            _ => false,
        }
    }

    pub fn name_as_str(&self) -> &str {
        read_fixed_str(&self.name)
    }

    pub fn set_name(&mut self, s: &str) {
        write_fixed_str(&mut self.name, s, 14);
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        unsafe { &*(self as *const Self as *const [u8; 32]) }
    }

    #[inline(always)]
    pub fn as_bytes_mut(&mut self) -> &mut [u8; 32] {
        unsafe { &mut *(self as *mut Self as *mut [u8; 32]) }
    }

    #[inline]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 4. ZoneRecord (32 B, 2^5, `/user/zones.zn`, Header `ZONE`) ──────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ZoneRecord {
    pub zone_id: u16,
    pub flags: u16,
    pub home_uid: u16,
    pub pri1_uid: u16,
    pub pri2_uid: u16,
    pub list_head: u16,
    pub resume_mode: u8,
    pub dwell_100ms: u8,
    pub name: [u8; 16],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<ZoneRecord>() == 32);
    assert!(core::mem::align_of::<ZoneRecord>() == 2);
};

impl ZoneRecord {
    pub const SIZE: usize = 32;
    pub const STRIDE_SHIFT: u32 = 5;

    pub const FLAG_OCCUPIED: u16 = 1 << 0;
    pub const FLAG_SCAN_INCLUDED: u16 = 1 << 1;
    pub const FLAG_FAVORITE: u16 = 1 << 2;
    pub const FLAG_TX_INHIBIT: u16 = 1 << 3;
    pub const FLAG_LOCKED: u16 = 1 << 4;
    pub const FLAG_DUAL_WATCH: u16 = 1 << 5;
    pub const FLAG_BY_DISTANCE: u16 = 1 << 6;

    pub const fn empty() -> Self {
        Self {
            zone_id: 0,
            flags: 0,
            home_uid: 0,
            pri1_uid: 0xFFFF,
            pri2_uid: 0xFFFF,
            list_head: 0xFFFF,
            resume_mode: 0,
            dwell_100ms: 20,
            name: [0; 16],
            record_crc: 0,
        }
    }

    pub fn new(zone_id: u16, name: &str, home_uid: u16) -> Self {
        let mut rec = Self::empty();
        rec.zone_id = zone_id;
        rec.flags = Self::FLAG_OCCUPIED | Self::FLAG_SCAN_INCLUDED;
        rec.home_uid = home_uid;
        rec.set_name(name);
        rec.seal();
        rec
    }

    #[inline(always)]
    pub const fn is_occupied(&self) -> bool {
        (self.flags & Self::FLAG_OCCUPIED) != 0
    }

    pub fn name_as_str(&self) -> &str {
        read_fixed_str(&self.name)
    }

    pub fn set_name(&mut self, s: &str) {
        write_fixed_str(&mut self.name, s, 16);
    }

    #[inline]
    pub fn seal(&mut self) {
        self.record_crc = crc16_ccitt(&self.as_bytes()[..30]);
    }

    #[inline]
    pub fn verify_crc(&self) -> bool {
        self.record_crc == crc16_ccitt(&self.as_bytes()[..30])
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        unsafe { &*(self as *const Self as *const [u8; 32]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 4b. ListBlockRecord (64 B, 2^6, `/user/lists.lst`, Header `LIST`) ──────

/// Unified chained membership block for Multi-Zone, ScanLists, RX Group Lists, and Roaming Zones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ListBlockRecord {
    pub list_id: u16,
    pub kind: u8,
    pub count: u8,
    pub next_block: u16,
    pub aux_ref: u16,
    pub items: [u16; 27],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<ListBlockRecord>() == 64);
    assert!(core::mem::align_of::<ListBlockRecord>() == 2);
};

impl ListBlockRecord {
    pub const SIZE: usize = 64;
    pub const STRIDE_SHIFT: u32 = 6;

    pub const KIND_ZONE_CH: u8 = 0;
    pub const KIND_SCAN_LIST: u8 = 1;
    pub const KIND_RX_GROUP: u8 = 2;
    pub const KIND_ROAM_ZONE: u8 = 3;
    pub const KIND_ZONE_CH_B: u8 = 4;
    pub const KIND_SKIP_REF: u8 = 5;

    pub const fn empty(list_id: u16, kind: u8) -> Self {
        Self {
            list_id,
            kind,
            count: 0,
            next_block: 0xFFFF,
            aux_ref: 0xFFFF,
            items: [0xFFFF; 27],
            record_crc: 0,
        }
    }

    #[inline]
    pub fn seal(&mut self) {
        self.record_crc = crc16_ccitt(&self.as_bytes()[..62]);
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 64] {
        unsafe { &*(self as *const Self as *const [u8; 64]) }
    }
}

// ── 4c. GeoRecord (16 B, 2^4, `/user/geo.geo`, Header `GEO `) ──────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct GeoRecord {
    pub lat_e7: i32,
    pub lon_e7: i32,
    pub alt_m: i16,
    pub radius_km: u16,
    pub ch_uid: u16,
    pub flags: u16,
}

const _: () = {
    assert!(core::mem::size_of::<GeoRecord>() == 16);
    assert!(core::mem::align_of::<GeoRecord>() == 4);
};

// ── 4d. RangePresetRecord (32 B, 2^5, `/user/ranges.rng`, Header `RFSC`) ───

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RangePresetRecord {
    pub start_freq_hz: u32,
    pub end_freq_hz: u32,
    pub step_x10: u16,
    pub skip_list_head: u16,
    pub modulation: u8,
    pub bw_50hz_div2: u8,
    pub resume_mode: u8,
    pub flags: u8,
    pub name: [u8; 14],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<RangePresetRecord>() == 32);
    assert!(core::mem::align_of::<RangePresetRecord>() == 4);
};

// ── 4e. ProfileRecord (64 B, 2^6, `/user/profiles.prf`, Header `PROF`) ────

/// Reusable Layer-2 Modem & Protocol Profile (`"PROF"`, 48 B naturally aligned payload).
///
/// Decouples Layer-1 RF channels from Layer-2/3 framing: AX.25/APRS/FX.25/IL2P,
/// LoRa/RNode/Meshtastic, FreeDV/FT8/WSPR, DMR/M17/P25/NXDN/D-STAR/YSF/TETRA, or future FourCCs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ProfileRecord {
    pub phy_tag: u32,
    pub profile_id: u16,
    pub flags: u16,
    pub cfg: [u8; 48],
    pub name: [u8; 6],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<ProfileRecord>() == 64);
    assert!(core::mem::align_of::<ProfileRecord>() == 4);
};

// ── 4e2. IdentityRecord (64 B, 2^6, `/user/identity.id`, Header `IDEN`) ───

/// Separated operator identity record (`"IDEN"`). Omitted from shared community `.cpx`
/// bundles so importing a club/RepeaterBook codeplug never clobbers own callsign/DMR ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct IdentityRecord {
    pub dmr_id: u32,
    pub p25_id: u32,
    pub nxdn_id: u16,
    pub aprs_ssid: u8,
    pub m17_can: u8,
    pub callsign: [u8; 12],
    pub grid: [u8; 8],
    pub owner_name: [u8; 24],
    pub country_iso: [u8; 2],
    pub itu_region: u8,
    pub flags: u8,
    pub reserved: u16,
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<IdentityRecord>() == 64);
    assert!(core::mem::align_of::<IdentityRecord>() == 4);
};

/// 16-byte O(1) section directory entry in `.cpx` interchange bundles (`64 + (i << 4)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CpxSectionEntry {
    pub fourcc: u32,
    pub offset: u32,
    pub stored_len: u32,
    pub flags: u16,
    pub crc16: u16,
}

const _: () = {
    assert!(core::mem::size_of::<CpxSectionEntry>() == 16);
    assert!(core::mem::align_of::<CpxSectionEntry>() == 4);
};

// ── 4f. KeyRecord (64 B, 2^6, `/user/keys.key`, Header `KEYS`) ─────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KeyRecord {
    pub key_id: u16,
    pub alg: u8,
    pub key_len: u8,
    pub sys_id: u16,
    pub flags: u16,
    pub key_bytes: [u8; 32],
    pub label: [u8; 22],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<KeyRecord>() == 64);
    assert!(core::mem::align_of::<KeyRecord>() == 2);
};

// ── 4g. ExtRecord (64 B, 2^6, `/user/ext.ox`, Header `XREC`) ───────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ExtRecord {
    pub fourcc: u32,
    pub parent_uid: u16,
    pub parent_crc16: u16,
    pub next_ext: u16,
    pub flags: u8,
    pub payload_len: u8,
    pub payload: [u8; 50],
    pub record_crc: u16,
}

const _: () = {
    assert!(core::mem::size_of::<ExtRecord>() == 64);
    assert!(core::mem::align_of::<ExtRecord>() == 4);
};

// ── 5. BandPlanRecord (32 B, 2^5, `/user/bandplans.bnd`, Header `BNDP`) ─────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct BandPlanRecord {
    pub start_freq_hz: u32,
    pub end_freq_hz: u32,
    pub last_freq_hz: u32,
    pub repeater_offset_khz: i16,
    pub max_power_mw: u16,
    pub default_step_x10: u16,
    pub flags: u16,
    pub default_modulation: u8,
    pub default_bandwidth: u8,
    pub calib_band_index: u8,
    pub max_pa_bias: u8,
    pub name: [u8; 8],
}

const _: () = {
    assert!(core::mem::size_of::<BandPlanRecord>() == 32);
    assert!(core::mem::align_of::<BandPlanRecord>() == 4);
};

impl BandPlanRecord {
    pub const SIZE: usize = 32;
    pub const STRIDE_SHIFT: u32 = 5;

    pub const FLAG_OCCUPIED: u16 = 1 << 0;
    pub const FLAG_TX_ALLOWED: u16 = 1 << 1;
    pub const FLAG_AUTO_MODULATION: u16 = 1 << 2;
    pub const FLAG_AUTO_STEP: u16 = 1 << 3;
    pub const FLAG_AUTO_OFFSET: u16 = 1 << 4;
    pub const FLAG_UHF_RF_PATH: u16 = 1 << 5;
    pub const FLAG_AMATEUR_BAND: u16 = 1 << 6;
    pub const FLAG_LICENSE_FREE: u16 = 1 << 7;
    pub const FLAG_AIRBAND: u16 = 1 << 8;
    pub const FLAG_MARINE: u16 = 1 << 9;

    pub const fn empty() -> Self {
        Self {
            start_freq_hz: 0,
            end_freq_hz: 0,
            last_freq_hz: 0,
            repeater_offset_khz: 0,
            max_power_mw: 0,
            default_step_x10: 1250,
            flags: 0,
            default_modulation: 0,
            default_bandwidth: 1,
            calib_band_index: 0,
            max_pa_bias: 0xA0,
            name: [0; 8],
        }
    }

    pub fn new(
        start_freq_hz: u32,
        end_freq_hz: u32,
        default_step_x10: u16,
        default_modulation: u8,
        tx_allowed: bool,
        name: &str,
    ) -> Self {
        let mut rec = Self::empty();
        rec.start_freq_hz = start_freq_hz;
        rec.end_freq_hz = end_freq_hz;
        rec.last_freq_hz = start_freq_hz;
        rec.default_step_x10 = default_step_x10;
        rec.default_modulation = default_modulation;
        rec.max_power_mw = if tx_allowed { 5000 } else { 0 };
        rec.flags = Self::FLAG_OCCUPIED
            | Self::FLAG_AUTO_MODULATION
            | Self::FLAG_AUTO_STEP
            | if tx_allowed { Self::FLAG_TX_ALLOWED } else { 0 }
            | if start_freq_hz >= 280_000_000 {
                Self::FLAG_UHF_RF_PATH
            } else {
                0
            };
        rec.set_name(name);
        rec
    }

    #[inline(always)]
    pub const fn contains_freq(&self, freq_hz: u32) -> bool {
        (self.flags & Self::FLAG_OCCUPIED) != 0
            && freq_hz >= self.start_freq_hz
            && freq_hz <= self.end_freq_hz
    }

    #[inline(always)]
    pub const fn is_tx_allowed(&self, freq_hz: u32) -> bool {
        self.contains_freq(freq_hz)
            && (self.flags & Self::FLAG_TX_ALLOWED) != 0
            && self.max_power_mw > 0
    }

    pub fn name_as_str(&self) -> &str {
        read_fixed_str(&self.name)
    }

    pub fn set_name(&mut self, s: &str) {
        write_fixed_str(&mut self.name, s, 8);
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        unsafe { &*(self as *const Self as *const [u8; 32]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 6. ScanHitRecord (32 B, 2^5, `/user/scanner.hit`, Header `HITS`) ────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ScanHitRecord {
    pub freq_hz: u32,
    pub last_seen_sec: u32,
    pub subaudible: u16,
    pub hit_count: u16,
    pub active_duration_sec: u16,
    pub flags: u16,
    pub peak_rssi_dbm: i8,
    pub noise_floor: u8,
    pub modulation: u8,
    pub bandwidth: u8,
    pub matched_contact: u16,
    pub label: [u8; 10],
}

const _: () = {
    assert!(core::mem::size_of::<ScanHitRecord>() == 32);
    assert!(core::mem::align_of::<ScanHitRecord>() == 4);
};

impl ScanHitRecord {
    pub const SIZE: usize = 32;
    pub const STRIDE_SHIFT: u32 = 5;

    pub const FLAG_OCCUPIED: u16 = 1 << 0;
    pub const FLAG_LOCKED_OUT: u16 = 1 << 1;
    pub const FLAG_BOOKMARKED: u16 = 1 << 2;
    pub const FLAG_CLOSE_CALL: u16 = 1 << 3;
    pub const FLAG_FSK_DATA: u16 = 1 << 4;
    pub const FLAG_SAVED_TO_CH: u16 = 1 << 5;

    pub const fn empty() -> Self {
        Self {
            freq_hz: 0,
            last_seen_sec: 0,
            subaudible: 0,
            hit_count: 0,
            active_duration_sec: 0,
            flags: 0,
            peak_rssi_dbm: -128,
            noise_floor: 0,
            modulation: 0,
            bandwidth: 1,
            matched_contact: 0,
            label: [0; 10],
        }
    }

    pub fn new_hit(freq_hz: u32, rssi_dbm: i8, subaudible: u16, timestamp_sec: u32) -> Self {
        let mut rec = Self::empty();
        rec.freq_hz = freq_hz;
        rec.last_seen_sec = timestamp_sec;
        rec.subaudible = subaudible;
        rec.hit_count = 1;
        rec.flags = Self::FLAG_OCCUPIED;
        rec.peak_rssi_dbm = rssi_dbm;
        rec
    }

    pub fn record_observation(&mut self, rssi_dbm: i8, subaudible: u16, timestamp_sec: u32) {
        self.hit_count = self.hit_count.saturating_add(1);
        self.last_seen_sec = timestamp_sec;
        if rssi_dbm > self.peak_rssi_dbm {
            self.peak_rssi_dbm = rssi_dbm;
        }
        if subaudible != 0 {
            self.subaudible = subaudible;
        }
    }

    #[inline(always)]
    pub const fn is_locked_out(&self) -> bool {
        (self.flags & Self::FLAG_LOCKED_OUT) != 0
    }

    pub fn label_as_str(&self) -> &str {
        read_fixed_str(&self.label)
    }

    pub fn set_label(&mut self, s: &str) {
        write_fixed_str(&mut self.label, s, 10);
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 32] {
        unsafe { &*(self as *const Self as *const [u8; 32]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 32]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 7. FmStationRecord (16 B, 2^4, `/user/fm_radio.fm`, Header `FMBC`) ──────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct FmStationRecord {
    pub freq_khz: u32,
    pub rds_pi: u16,
    pub flags: u8,
    pub last_rssi_dbm: i8,
    pub name: [u8; 8],
}

const _: () = {
    assert!(core::mem::size_of::<FmStationRecord>() == 16);
    assert!(core::mem::align_of::<FmStationRecord>() == 4);
};

impl FmStationRecord {
    pub const SIZE: usize = 16;
    pub const STRIDE_SHIFT: u32 = 4;

    pub const FLAG_OCCUPIED: u8 = 1 << 0;
    pub const FLAG_FAVORITE: u8 = 1 << 1;
    pub const FLAG_FORCE_MONO: u8 = 1 << 2;
    pub const FLAG_RDS_VALID: u8 = 1 << 3;

    pub const fn empty() -> Self {
        Self {
            freq_khz: 0,
            rds_pi: 0,
            flags: 0,
            last_rssi_dbm: -128,
            name: [0; 8],
        }
    }

    pub fn new(freq_khz: u32, name: &str) -> Self {
        let mut rec = Self::empty();
        rec.freq_khz = freq_khz;
        rec.flags = Self::FLAG_OCCUPIED;
        rec.set_name(name);
        rec
    }

    pub fn name_as_str(&self) -> &str {
        read_fixed_str(&self.name)
    }

    pub fn set_name(&mut self, s: &str) {
        write_fixed_str(&mut self.name, s, 8);
    }

    #[inline(always)]
    pub fn as_bytes(&self) -> &[u8; 16] {
        unsafe { &*(self as *const Self as *const [u8; 16]) }
    }

    #[inline(always)]
    pub fn from_bytes(bytes: &[u8; 16]) -> Self {
        unsafe { core::ptr::read_unaligned(bytes.as_ptr() as *const Self) }
    }
}

// ── 8. VfoFileHeader (32 B, 2^5, `/user/vfo_*.vfo`, Header `VFO `) ───────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum VfoOperatingMode {
    FrequencyVfo = 0,
    MemoryChannel = 1,
    ZoneChannel = 2,
    RangeScan = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct VfoFileHeader {
    pub ident: u32,
    pub version: u16,
    pub vfo_slot: u8,
    pub operating_mode: u8,
    pub memory_index: u16,
    pub active_zone: u8,
    pub active_bank: u8,
    pub fine_offset_dhz: i16,
    pub rit_offset_hz: i16,
    pub scan_lower_hz: u32,
    pub scan_upper_hz: u32,
    pub bandplan_index: u8,
    pub flags: u8,
    pub reserved: u16,
    pub crc32: u32,
}

const _: () = {
    assert!(core::mem::size_of::<VfoFileHeader>() == 32);
    assert!(core::mem::align_of::<VfoFileHeader>() == 4);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc16_matches_ccitt_false_standard_vector() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
    }

    #[test]
    fn table_header_seal_verify_and_stride_seeking() {
        let mut ch = TableFileHeader::new_channels(200);
        ch.record_count = 42;
        ch.active_bank = 3;
        ch.flags = TableFileHeader::FLAG_SORTED | TableFileHeader::FLAG_HAS_EXT_TAGS;
        ch.seal();
        assert!(ch.verify_crc16());
        assert!(ch.is_valid_channels());
        assert_eq!(ch.record_offset(0), Some(16));
        assert_eq!(ch.record_offset(10), Some(16 + (10 << 6)));

        let decoded = TableFileHeader::from_bytes(ch.as_bytes());
        assert_eq!(decoded, ch);
        assert!(decoded.verify_crc16());
    }

    #[test]
    fn codeplug_manifest_64b_roundtrip_and_crc() {
        let mut mf = CodeplugManifest::empty();
        mf.channel_count = 128;
        mf.profile_count = 10;
        mf.contact_count = 32;
        mf.zone_count = 8;
        mf.list_count = 12;
        mf.channels_crc32 = 0xDEAD_BEEF;
        mf.set_label("IU2AAA EU-2M");
        mf.seal();
        assert!(mf.is_valid());
        let dec = CodeplugManifest::from_bytes(mf.as_bytes());
        assert_eq!(dec, mf);
        assert_eq!(dec.label_as_str(), "IU2AAA EU-2M");
        assert!(dec.is_valid());
    }

    #[test]
    fn rtab_records_roundtrip_and_geometry() {
        let mut zn = ZoneRecord::new(512, "AIR & RPT", 10);
        zn.pri1_uid = 15;
        zn.flags |= ZoneRecord::FLAG_BY_DISTANCE;
        zn.seal();
        assert!(zn.verify_crc());
        assert_eq!(ZoneRecord::from_bytes(zn.as_bytes()), zn);

        let mut lst = ListBlockRecord::empty(1, ListBlockRecord::KIND_RX_GROUP);
        lst.items[0] = 100;
        lst.count = 1;
        lst.seal();
        assert_eq!(lst.as_bytes().len(), 64);

        let bnd = BandPlanRecord::new(118_000_000, 136_991_660, 833, 1, false, "AIRBAND");
        assert!(bnd.contains_freq(121_500_000));
        assert!(!bnd.is_tx_allowed(121_500_000));
        assert_eq!(BandPlanRecord::from_bytes(bnd.as_bytes()), bnd);

        let mut hit = ScanHitRecord::new_hit(433_500_000, -72, 885, 1000);
        hit.record_observation(-64, 885, 1025);
        assert_eq!(ScanHitRecord::from_bytes(hit.as_bytes()), hit);

        let fm = FmStationRecord::new(102_500, "RTL 1025");
        assert_eq!(FmStationRecord::from_bytes(fm.as_bytes()), fm);

        let ct = ContactRecord::new_topic("mesh/eu/alpine/emergency", "#ALPINE-SOS");
        assert!(ct.matches_topic("mesh/eu/alpine/emergency"));
        assert_eq!(ContactRecord::from_bytes(ct.as_bytes()), ct);
    }

    #[test]
    fn every_file_type_maps_to_valid_system_glyph() {
        assert_eq!(FileType::AppExecutable.icon_id(), icon::APPS);
        assert_eq!(FileType::from_filename("farad.xfw"), FileType::Firmware);
        assert_eq!(FileType::from_filename("channels.ch"), FileType::Channels);
        assert_eq!(FileType::from_filename("contacts.ct"), FileType::Contacts);
    }
}
