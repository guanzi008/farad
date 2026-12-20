//! KRX Section Headers, Typed Section Parsers, and Package Directory Descriptors.

use super::{KrxExecType, KrxPreamble, KrxProfile};
use ::abi::CapabilitySet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SectionHeader {
    pub id: u16,
    pub length: u16, // Covers header + body, 4-aligned
}

impl SectionHeader {
    pub const SIZE: usize = 4;

    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let id = u16::from_le_bytes([buf[0], buf[1]]);
        let length = u16::from_le_bytes([buf[2], buf[3]]);
        Some(Self { id, length })
    }
}

/// Zero-allocation iterator over sections in a KRX header
pub struct KrxSectionIterator<'a> {
    slice: &'a [u8],
    offset: usize,
    end: usize,
}

impl<'a> KrxSectionIterator<'a> {
    pub fn new(buf: &'a [u8], header_len: usize) -> Self {
        let end = header_len.min(buf.len());
        Self {
            slice: buf,
            offset: KrxPreamble::SIZE,
            end,
        }
    }
}

impl<'a> Iterator for KrxSectionIterator<'a> {
    type Item = (SectionHeader, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.offset + SectionHeader::SIZE > self.end {
            return None;
        }
        let hdr = SectionHeader::parse(&self.slice[self.offset..])?;
        let len = hdr.length as usize;
        if len < SectionHeader::SIZE || self.offset + len > self.end {
            return None;
        }
        let body = &self.slice[self.offset + SectionHeader::SIZE..self.offset + len];
        self.offset += (len + 3) & !3; // 4-byte align
        Some((hdr, body))
    }
}

/// Locate a section body within a KRX header buffer
pub fn find_section<'a>(buf: &'a [u8], header_len: usize, target_id: u16) -> Option<&'a [u8]> {
    for (hdr, body) in KrxSectionIterator::new(buf, header_len) {
        if hdr.id == target_id {
            return Some(body);
        }
    }
    None
}

/// Identity Section (0x0001, 40 bytes normative, naturally aligned in RAM)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SectionIdentity {
    pub build_timestamp: u32,
    pub name_str: u16,
    pub min_kernel_abi: u16,
    pub icon_asset: u16,
    pub flags: u16,
    pub version: [u8; 3],
    pub author: [u8; 12],
    pub reserved: [u8; 13],
}

const _: () = {
    assert!(core::mem::size_of::<SectionIdentity>() == 40);
    assert!(core::mem::align_of::<SectionIdentity>() == 4);
};

impl SectionIdentity {
    pub const SIZE: usize = 40;

    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let name_str = u16::from_le_bytes([buf[0], buf[1]]);
        let version = [buf[2], buf[3], buf[4]];
        let min_kernel_abi = u16::from_le_bytes([buf[5], buf[6]]);
        let mut author = [0u8; 12];
        author.copy_from_slice(&buf[7..19]);
        let build_timestamp = u32::from_le_bytes([buf[19], buf[20], buf[21], buf[22]]);
        let icon_asset = u16::from_le_bytes([buf[23], buf[24]]);
        let flags = u16::from_le_bytes([buf[25], buf[26]]);
        let mut reserved = [0u8; 13];
        reserved.copy_from_slice(&buf[27..40]);

        Some(Self {
            name_str,
            version,
            min_kernel_abi,
            author,
            build_timestamp,
            icon_asset,
            flags,
            reserved,
        })
    }

    /// Extract string-pool display name if offset is valid within the header buffer
    pub fn name<'a>(&self, header_buf: &'a [u8]) -> Option<&'a str> {
        let offset = self.name_str as usize;
        if offset < KrxPreamble::SIZE || offset >= header_buf.len() {
            return None;
        }
        let mut end = offset;
        while end < header_buf.len() && header_buf[end] != 0 && (end - offset) < 32 {
            end += 1;
        }
        if end > offset {
            utils::format::ascii_str(&header_buf[offset..end])
        } else {
            None
        }
    }
}

/// Execution Manifest Section (0x0002, 28 bytes normative)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SectionExecution {
    pub min_stack_bytes: u16,
    pub min_heap_bytes: u16,
    pub page_size: u16,
    pub cache_blocks: u8,
    pub dma_burst_size: u8,
    pub entry_point: u32,
    pub payload_size: u32,
    pub reloc_offset: u16,
    pub reloc_count: u16,
    pub got_offset: u16,
    pub rt_pin_mask: u16,
    pub max_fault_latency_us: u16,
    pub reserved: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<SectionExecution>() == 28);

impl SectionExecution {
    pub const SIZE: usize = 28;

    pub fn parse(buf: &[u8]) -> Option<Self> {
        let mut out = None;
        Self::parse_into(buf, &mut out);
        out
    }

    #[inline(always)]
    pub fn parse_into(buf: &[u8], dst: &mut Option<Self>) {
        if buf.len() < Self::SIZE {
            *dst = None;
            return;
        }
        let mut val = core::mem::MaybeUninit::<Self>::uninit();
        unsafe {
            core::ptr::copy_nonoverlapping(buf.as_ptr(), val.as_mut_ptr().cast::<u8>(), Self::SIZE);
            *dst = Some(val.assume_init());
        }
    }

    /// Check whether this section can safely execute given available system RAM and required stack safety margin.
    pub fn can_execute(&self, available_ram: usize, stack_margin: usize) -> bool {
        let total_required = (self.min_stack_bytes as usize)
            .saturating_add(self.min_heap_bytes as usize)
            .saturating_add(stack_margin);
        available_ram >= total_required
    }

    /// Explicitly requested execution profile if specified in reserved header bytes (0 = unspecified / autodetect).
    #[inline(always)]
    pub const fn profile(&self) -> Option<KrxProfile> {
        KrxProfile::from_raw_code(self.reserved[0])
    }
}

/// CapBinding Record (6 or 8 bytes on flash, naturally aligned in RAM)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CapBinding {
    pub interface_id: u16,
    pub min_abi: u16,
    pub flags: u16,
    pub slot_idx: u16,
}

const _: () = {
    assert!(core::mem::size_of::<CapBinding>() == 8);
    assert!(core::mem::align_of::<CapBinding>() == 2);
};

impl CapBinding {
    pub const SIZE: usize = 6;
    pub const SIZE_WITH_SLOT: usize = 8;
    pub const FLAG_MANDATORY: u16 = 1 << 0;
    pub const FLAG_OPTIONAL: u16 = 1 << 1;
    pub const FLAG_EXPORT: u16 = 1 << 2;
    pub const FLAG_PIN_PROVIDER: u16 = 1 << 3;

    /// Parse a `CapBinding` record from little-endian bytes (6-byte or 8-byte record).
    pub fn parse(buf: &[u8], default_slot_idx: u16) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let interface_id = u16::from_le_bytes([buf[0], buf[1]]);
        let min_abi = u16::from_le_bytes([buf[2], buf[3]]);
        let flags = u16::from_le_bytes([buf[4], buf[5]]);
        let slot_idx = if buf.len() >= Self::SIZE_WITH_SLOT {
            u16::from_le_bytes([buf[6], buf[7]])
        } else {
            default_slot_idx
        };
        Some(Self {
            interface_id,
            min_abi,
            flags,
            slot_idx,
        })
    }
}

/// Hardware Claim Descriptor for Drivers (4 bytes, Section 5.3 normative)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct HwClaim {
    pub kind: u8, // 0: PIN, 1: IRQ, 2: DMA_CH, 3: BUS
    pub id: u8,
    pub flags: u8,
    pub reserved: u8,
}

/// Type & Lifecycle Section (0x0009, 12 bytes base header)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SectionType {
    pub exec_type: u8, // 1: APP, 2: SERVICE, 3: DAEMON, 4: DRIVER, 5: MOD
    pub flags: u8,     // b0 STARTUP, b1 PERSISTENT, b2 RESTART_ON_FAIL, b3 SINGLETON
    pub stack_cost: u8,
    pub restart_budget: u8,
    pub depends_count: u8,
    pub provides_count: u8,
    pub hw_claim_count: u8,
    pub restart_policy: u8,
    pub cap_mask: u32,
}

const _: () = assert!(core::mem::size_of::<SectionType>() == 12);

impl SectionType {
    pub const SIZE: usize = 12;
    pub const EXEC_APP: u8 = 0x01;
    pub const EXEC_SERVICE: u8 = 0x02;
    pub const EXEC_DAEMON: u8 = 0x03;
    pub const EXEC_DRIVER: u8 = 0x04;
    pub const EXEC_MODULE: u8 = 0x05;

    pub const FLAG_STARTUP: u8 = 1 << 0;
    pub const FLAG_PERSISTENT: u8 = 1 << 1;
    pub const FLAG_RESTART_ON_FAIL: u8 = 1 << 2;
    pub const FLAG_SINGLETON: u8 = 1 << 3;
    pub const FLAG_AUTO_UPDATE_OK: u8 = 1 << 4;
    pub const FLAG_RTC: u8 = 1 << 5;

    pub fn exec_type(&self) -> Option<KrxExecType> {
        KrxExecType::from_u8(self.exec_type)
    }

    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            exec_type: buf[0],
            flags: buf[1],
            stack_cost: buf[2],
            restart_budget: buf[3],
            depends_count: buf[4],
            provides_count: buf[5],
            hw_claim_count: buf[6],
            restart_policy: buf[7],
            cap_mask: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        })
    }

    #[inline(always)]
    pub fn capabilities(&self) -> ::abi::CapabilitySet {
        ::abi::CapabilitySet::from_raw(self.cap_mask)
    }

    #[inline(always)]
    pub fn set_capabilities(&mut self, caps: ::abi::CapabilitySet) {
        self.cap_mask = caps.raw();
    }
}

/// Compact, zero-allocation metadata summary extracted from a KRX package header.
#[derive(Debug, Clone, Copy, Default)]
pub struct KrxAuxSections<'a> {
    pub assets: Option<&'a [u8]>,
    pub block_map: Option<&'a [u8]>,
    pub service_exports: Option<&'a [u8]>,
    pub config: Option<&'a [u8]>,
    pub seal: Option<&'a [u8]>,
    pub actions: Option<&'a [u8]>,
}

/// Paged Block Directory Entry (0x0005, 8 bytes)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct BlockEntry {
    pub block_id: u8,
    pub flags: u8,
    pub size: u16,
    pub flash_offset: u32,
}

/// Service Export Descriptor (0x0006, 16-byte power-of-two layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ServiceExport {
    pub interface_id: u16,
    pub abi_version: u16,
    pub vtable_offset: u32,
    pub flags: u16,
    pub reserved: [u8; 6],
}

const _: () = assert!(core::mem::size_of::<ServiceExport>() == 16);

impl ServiceExport {
    pub const SIZE: usize = 16;
    pub const FLAG_PINNED: u16 = 1 << 0;

    pub const fn empty() -> Self {
        Self {
            interface_id: 0,
            abi_version: 0,
            vtable_offset: 0,
            flags: 0,
            reserved: [0u8; 6],
        }
    }

    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        Some(Self {
            interface_id: u16::from_le_bytes([buf[0], buf[1]]),
            abi_version: u16::from_le_bytes([buf[2], buf[3]]),
            vtable_offset: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            flags: u16::from_le_bytes([buf[8], buf[9]]),
            reserved: [buf[10], buf[11], buf[12], buf[13], buf[14], buf[15]],
        })
    }

    #[inline(always)]
    pub const fn is_pinned(&self) -> bool {
        (self.flags & Self::FLAG_PINNED) != 0
    }
}

/// Asset Descriptor (0x0004, 20 bytes)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct AssetDescriptor {
    pub kind: u8,
    pub id: u8,
    pub flags: u16,
    pub offset: u32,
    pub length: u32,
    pub meta: u32,
    pub meta2: u32,
}

/// Fixed-size 32-byte Index Entry for two-pass zero-alloc launcher scanner
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct KrxIndexEntry {
    pub name: [u8; 16],
    pub class: u8,
    pub exec_type: u8,
    pub icon_id: u16,
    pub caps: u32,
    pub file_size: u32,
    pub crc16: u16,
    pub flags: u16,
}

const _: () = assert!(core::mem::size_of::<KrxIndexEntry>() == 32);

impl KrxIndexEntry {
    pub const fn empty() -> Self {
        Self {
            name: [0; 16],
            class: 0,
            exec_type: 1, // App
            icon_id: 0,
            caps: 0,
            file_size: 0,
            crc16: 0,
            flags: 0,
        }
    }

    pub fn name_str(&self) -> &str {
        let len = self.name.iter().position(|&b| b == 0).unwrap_or(16);
        unsafe { core::str::from_utf8_unchecked(&self.name[..len]) }
    }

    pub fn capability_set(&self) -> CapabilitySet {
        CapabilitySet::from_raw(self.caps)
    }
}
