//! KRX Executable Runtime Contracts: Binary Image Format, Relocation, Paging, Swap & Faults.
//!
//! Decoupled from process accounting (`crate::proc`) so binary container parsing,
//! demand-paged overlays, Thumb-1 delta relocations, hibernation codecs, and guest
//! fault records live in clean, focused modules.

pub mod fault;
pub mod image;
pub mod paged;
pub mod reloc;
pub mod swap;

#[cfg(test)]
mod tests;

pub use fault::{AppFault, Exception, KRX_FAULT_SENTINEL};
pub use image::{
    ASSET_ICON_8, ASSET_ICON_16, ASSET_ICON_TRAY, AssetDescriptor, BOOT_IDENT, BlockEntry,
    CALIB_IDENT, CFG_KIND_CHOICE, CFG_KIND_RANGE, CFG_KIND_TOGGLE, CapBinding, HwClaim,
    KERNFS_IDENT, KRX_IDENT, KRX_PCB_IDENT, KRX_SEAL_DOMAIN, KrxActionDecl,
    KrxAuxSections, KrxClass, KrxConfigHeader, KrxConfigItem, KrxExecType, KrxIndexEntry,
    KrxLaunchError, KrxPreamble, KrxProfile, KrxSeal, KrxSectionIterator, KrxSummary,
    PRIVILEGED_CAP_MASK, SECTION_ACTIONS, SECTION_ASSETS, SECTION_BLOCK_MAP, SECTION_CAP_IMPORTS,
    SECTION_CONFIG, SECTION_EXECUTION, SECTION_IDENTITY, SECTION_SEAL, SECTION_SERVICE_EXPORTS,
    SECTION_TYPE_LIFECYCLE, SIG_IDENT, SLAB_IDENT, SWAP_IDENT, SectionExecution, SectionHeader,
    SectionIdentity, SectionType, ServiceExport, find_section,
};
pub use paged::{
    BLOCK_FLAG_HINT_NEXT, BLOCK_FLAG_LZSS, BLOCK_FLAG_PINNED, BLOCK_FLAG_RT, CacheWayMeta,
    EMPTY_PAGE_ID, MAX_STREAMED_IMAGE_BYTES, PageReturnFrame, PagedError, ShadowReturnStack,
    StreamedPageDesc, StreamedWindowCache,
};
pub use reloc::{RelocError, apply_relocs};
pub use swap::{
    KrxSwapHeader, ParkedFrame, SWAP_FLAG_COMPRESSED_RLE, SWAP_PAGE_FLAG_AEAD,
    SWAP_PAGE_FLAG_COMMIT, SWAP_PAGE_FLAG_PARKED, SWAP_PAGE_FLAG_PERSIST, SWAP_PAGE_IDENT,
    SWAP_PAGE_PAYLOAD, SwapDedupTracker, SwapPageHdr, packbits_compress, packbits_decompress,
};
