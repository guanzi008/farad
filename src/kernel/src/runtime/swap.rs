//! KRX State Hibernation Swap Header & PackBits RLE Codec.

use super::image::SWAP_IDENT;

/// Swap image flag: payload compressed using PackBits RLE byte-run algorithm
pub const SWAP_FLAG_COMPRESSED_RLE: u16 = 0x0001;

/// Fixed 16-byte power-of-two swap header for state hibernation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct KrxSwapHeader {
    pub ident: [u8; 4],
    pub app_id: u16,
    pub original_len: u16,
    pub compressed_len: u16,
    pub flags: u16,
    pub crc16: u16,
    pub reserved: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<KrxSwapHeader>() == 16);

impl KrxSwapHeader {
    pub const SIZE: usize = 16;

    pub const fn new(
        app_id: u16,
        original_len: u16,
        compressed_len: u16,
        flags: u16,
        crc16: u16,
    ) -> Self {
        Self {
            ident: SWAP_IDENT,
            app_id,
            original_len,
            compressed_len,
            flags,
            crc16,
            reserved: [0; 2],
        }
    }

    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let mut hdr = core::mem::MaybeUninit::<Self>::uninit();
        #[cfg(target_endian = "little")]
        let hdr = unsafe {
            core::ptr::copy_nonoverlapping(buf.as_ptr(), hdr.as_mut_ptr().cast::<u8>(), Self::SIZE);
            hdr.assume_init()
        };
        #[cfg(not(target_endian = "little"))]
        let hdr = Self {
            ident: [buf[0], buf[1], buf[2], buf[3]],
            app_id: u16::from_le_bytes([buf[4], buf[5]]),
            original_len: u16::from_le_bytes([buf[6], buf[7]]),
            compressed_len: u16::from_le_bytes([buf[8], buf[9]]),
            flags: u16::from_le_bytes([buf[10], buf[11]]),
            crc16: u16::from_le_bytes([buf[12], buf[13]]),
            reserved: [buf[14], buf[15]],
        };
        hdr.is_valid().then_some(hdr)
    }

    pub fn to_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        #[cfg(target_endian = "little")]
        unsafe {
            core::ptr::copy_nonoverlapping(
                (self as *const Self).cast::<u8>(),
                out.as_mut_ptr(),
                Self::SIZE,
            );
        }
        #[cfg(not(target_endian = "little"))]
        {
            out[0..4].copy_from_slice(&self.ident);
            out[4..6].copy_from_slice(&self.app_id.to_le_bytes());
            out[6..8].copy_from_slice(&self.original_len.to_le_bytes());
            out[8..10].copy_from_slice(&self.compressed_len.to_le_bytes());
            out[10..12].copy_from_slice(&self.flags.to_le_bytes());
            out[12..14].copy_from_slice(&self.crc16.to_le_bytes());
            out[14..16].copy_from_slice(&self.reserved);
        }
        out
    }

    #[inline(always)]
    pub fn is_valid(&self) -> bool {
        u32::from_ne_bytes(self.ident) == u32::from_ne_bytes(SWAP_IDENT)
    }

    pub fn is_rle(&self) -> bool {
        (self.flags & SWAP_FLAG_COMPRESSED_RLE) != 0
    }
}

pub use utils::codec::{packbits_compress, packbits_decompress};

/// Two-byte format identifier for 256 B `/sys/swap.bin` ring pages.
pub const SWAP_PAGE_IDENT: [u8; 2] = *b"SW";
/// Payload bytes per 256 B NOR flash swap page (`16 B` header + `240 B` payload = `256 B`).
pub const SWAP_PAGE_PAYLOAD: usize = 240;

pub const SWAP_PAGE_FLAG_COMMIT: u8 = 1 << 0;
pub const SWAP_PAGE_FLAG_PERSIST: u8 = 1 << 1;
pub const SWAP_PAGE_FLAG_PARKED: u8 = 1 << 2;
pub const SWAP_PAGE_FLAG_AEAD: u8 = 1 << 3;

/// Fixed 16-byte (`2^4`) page header for pre-allocated `/sys/swap.bin` circular ring (`256 B` NOR page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct SwapPageHdr {
    pub ident: [u8; 2],
    pub pid: u8,
    pub flags: u8,
    pub generation: u16,
    pub chunk_idx: u8,
    pub len: u8,
    pub pkg_crc16: u16,
    pub rsvd: u16,
    pub page_crc32: u32,
}

const _: () = assert!(core::mem::size_of::<SwapPageHdr>() == 16);

impl SwapPageHdr {
    pub const SIZE: usize = 16;

    #[inline(always)]
    pub const fn new(
        pid: u8,
        flags: u8,
        generation: u16,
        chunk_idx: u8,
        len: u8,
        pkg_crc16: u16,
        page_crc32: u32,
    ) -> Self {
        Self {
            ident: SWAP_PAGE_IDENT,
            pid,
            flags,
            generation,
            chunk_idx,
            len,
            pkg_crc16,
            rsvd: 0,
            page_crc32,
        }
    }

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        self.ident[0] == SWAP_PAGE_IDENT[0]
            && self.ident[1] == SWAP_PAGE_IDENT[1]
            && (self.len as usize) <= SWAP_PAGE_PAYLOAD
    }
}

/// Fixed 64-byte (`2^6`) Mode B mid-call live-stack hibernation frame (`Hibernated_Parked`).
///
/// Captures callee-saved Cortex-M0+ registers (`r4..r11`), link register (`lr`), relative stack
/// offset from `TRANSIENT_ARENA` stack top (`sp_rel`), saved stack slice length (`stack_len`),
/// and an integrity digest (`flags_crc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct ParkedFrame {
    pub regs: [u32; 8],
    pub lr: u32,
    pub sp_rel: u16,
    pub stack_len: u16,
    pub flags_crc: u64,
    pub reserved: [u8; 16],
}

const _: () = assert!(core::mem::size_of::<ParkedFrame>() == 64);

impl ParkedFrame {
    pub const fn zeroed() -> Self {
        Self {
            regs: [0; 8],
            lr: 0,
            sp_rel: 0,
            stack_len: 0,
            flags_crc: 0,
            reserved: [0; 16],
        }
    }
}

/// Per-chunk CRC-32 deduplication tracker for `/sys/swap.bin` wear elimination.
///
/// Tracks the last committed CRC-32 and ring page index for up to `N` chunks; unchanged chunks
/// return `None` from [`Self::needs_write`] so SPI NOR flash is never reprogrammed redundantly.
#[derive(Debug, Clone, Copy)]
pub struct SwapDedupTracker<const N: usize> {
    pub prev_crc: [u32; N],
    pub ring_page: [u16; N],
    pub valid_mask: u32,
}

impl<const N: usize> SwapDedupTracker<N> {
    pub const fn new() -> Self {
        Self {
            prev_crc: [0; N],
            ring_page: [0; N],
            valid_mask: 0,
        }
    }

    #[inline(always)]
    pub fn clear(&mut self) {
        self.valid_mask = 0;
    }

    /// Returns `Some(existing_ring_page)` if chunk `idx` already matches `crc32` on flash,
    /// or `None` if the chunk is dirty and must be programmed.
    #[inline]
    pub fn lookup_unchanged(&self, idx: usize, crc32: u32) -> Option<u16> {
        if idx < N
            && idx < 32
            && (self.valid_mask & (1u32 << idx)) != 0
            && self.prev_crc[idx] == crc32
        {
            Some(self.ring_page[idx])
        } else {
            None
        }
    }

    #[inline]
    pub fn record_written(&mut self, idx: usize, crc32: u32, page: u16) {
        if idx < N && idx < 32 {
            self.prev_crc[idx] = crc32;
            self.ring_page[idx] = page;
            self.valid_mask |= 1u32 << idx;
        }
    }

    #[inline(always)]
    pub fn invalidate(&mut self, idx: usize) {
        if idx < N && idx < 32 {
            self.valid_mask &= !(1u32 << idx);
        }
    }
}

#[cfg(test)]
mod swap_ring_tests {
    use super::*;

    #[test]
    fn swap_page_hdr_and_parked_frame_geometries_and_dedup() {
        assert_eq!(core::mem::size_of::<SwapPageHdr>(), 16);
        assert_eq!(core::mem::size_of::<ParkedFrame>(), 64);

        let hdr = SwapPageHdr::new(
            3,
            SWAP_PAGE_FLAG_COMMIT | SWAP_PAGE_FLAG_PERSIST,
            7,
            0,
            128,
            0xBEEF,
            0x1234_5678,
        );
        assert!(hdr.is_valid());
        assert_eq!(hdr.pid, 3);
        assert_eq!(hdr.generation, 7);

        let mut dedup = SwapDedupTracker::<8>::new();
        assert_eq!(dedup.lookup_unchanged(0, 0xAABB_CCDD), None);
        dedup.record_written(0, 0xAABB_CCDD, 42);
        assert_eq!(dedup.lookup_unchanged(0, 0xAABB_CCDD), Some(42));
        assert_eq!(dedup.lookup_unchanged(0, 0x1122_3344), None);
        dedup.clear();
        assert_eq!(dedup.lookup_unchanged(0, 0xAABB_CCDD), None);
    }
}
