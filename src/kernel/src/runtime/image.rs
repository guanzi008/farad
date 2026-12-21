//! KRX (Farad Realtime eXecutable) Binary Container & Header Parser
//!
//! Normative implementation of KRX-ABI 2.5.0 container format and section headers.
//! Provides zero-allocation, explicit little-endian parsing safe for ARM Cortex-M0+.

mod manifest;
mod sections;

pub use manifest::{
    CFG_KIND_CHOICE, CFG_KIND_RANGE, CFG_KIND_TOGGLE, KRX_SEAL_DOMAIN, KrxActionDecl,
    KrxConfigHeader, KrxConfigItem, KrxSeal, PRIVILEGED_CAP_MASK,
};
pub use sections::{
    AssetDescriptor, BlockEntry, CapBinding, HwClaim, KrxAuxSections, KrxIndexEntry,
    KrxSectionIterator, SectionExecution, SectionHeader, SectionIdentity, SectionType,
    ServiceExport, find_section,
};

pub const KRX_IDENT: [u8; 4] = [0xC0, 0xDE, 0x01, 0xFE];
pub const BOOT_IDENT: [u8; 4] = [0xC0, 0xDE, 0x02, 0xFD];
pub const CALIB_IDENT: [u8; 4] = [0xC0, 0xDE, 0x03, 0xFC];
pub const SLAB_IDENT: [u8; 4] = [0xC0, 0xDE, 0x04, 0xFB];
pub const SWAP_IDENT: [u8; 4] = [0xC0, 0xDE, 0x05, 0xFA];
pub const KRX_PCB_IDENT: [u8; 4] = [0xC0, 0xDE, 0x06, 0xF9];
pub const KERNFS_IDENT: [u8; 4] = [0xC0, 0xDE, 0x07, 0xF8];
pub const SIG_IDENT: [u8; 4] = [0xC0, 0xDE, 0x08, 0xF7];

/// Execution class: how the payload executes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KrxClass {
    Native = 0,
    Paged = 1,
}

impl KrxClass {
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::Native),
            1 => Some(Self::Paged),
            _ => None,
        }
    }

    pub const fn as_str(&self) -> &'static str {
        const NAMES: &[u8] = b"Native\0Paged\0";
        utils::format::nth_cstr(NAMES, *self as u8)
    }
}

/// KRX Execution Profile & Executable Memory Paradigm taxonomy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KrxProfile {
    /// N0: Native-Fixed (trusted native, fixed execution VMA, zero relocation overhead, hot DSP)
    N0NativeFixed = 0,
    /// N1: Native-PIC (trusted native, dynamic PIC with GOT base r9)
    N1NativePic = 2,
    /// P1: Transparent Paged (trusted native, demand-paged fixed window with LR-thunking shadow return stack)
    P1TransparentPaged = 3,
}

impl KrxProfile {
    pub const fn from_u8(val: u8) -> Option<Self> {
        match val {
            0 => Some(Self::N0NativeFixed),
            2 => Some(Self::N1NativePic),
            3 => Some(Self::P1TransparentPaged),
            _ => None,
        }
    }

    pub const fn as_str(&self) -> &'static str {
        const NAMES: &[u8] = b"N0 (Native-Fixed)\0\0N1 (Native-PIC)\0P1 (Transparent-Paged)\0";
        utils::format::nth_cstr(NAMES, *self as u8)
    }

    #[inline(always)]
    pub const fn is_trusted_native(&self) -> bool {
        true
    }

    #[inline(always)]
    pub const fn uses_fixed_vma(&self) -> bool {
        matches!(self, Self::N0NativeFixed)
    }

    #[inline(always)]
    pub const fn raw_code(&self) -> u8 {
        0x10 + (*self as u8)
    }

    #[inline(always)]
    pub const fn from_raw_code(code: u8) -> Option<Self> {
        Self::from_u8(code.wrapping_sub(0x10))
    }

    /// Automatically infers the normative execution profile from package metadata.
    pub const fn detect(
        preamble: &KrxPreamble,
        exec: &SectionExecution,
        _has_block_map: bool,
    ) -> Self {
        if let Some(p) = exec.profile() {
            return p;
        }
        match preamble.execution_class() {
            Some(KrxClass::Paged) => Self::P1TransparentPaged,
            Some(KrxClass::Native) | None => {
                if exec.reloc_count == 0 && preamble.link_base != 0 {
                    Self::N0NativeFixed
                } else {
                    Self::N1NativePic
                }
            }
        }
    }
}

/// Execution Type (KRX-ABI 2.5.0 Section 5.2 & Chapter 11)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KrxExecType {
    App = 1,
    Service = 2,
    Daemon = 3,
    Driver = 4,
    Module = 5,
}

impl KrxExecType {
    #[inline(always)]
    pub const fn from_u8(val: u8) -> Option<Self> {
        if val >= 1 && val <= 5 {
            Some(unsafe { core::mem::transmute::<u8, Self>(val) })
        } else {
            None
        }
    }

    pub const fn as_str(&self) -> &'static str {
        const NAMES: &[u8] = b"App\0Service\0Daemon\0Driver\0Module\0";
        utils::format::nth_cstr(NAMES, (*self as u8) - 1)
    }

    pub const fn is_app(&self) -> bool {
        matches!(self, Self::App)
    }

    pub const fn is_service_or_daemon(&self) -> bool {
        matches!(self, Self::Service | Self::Daemon | Self::Driver)
    }

    pub const fn default_priority(&self) -> crate::sched::Priority {
        match self {
            Self::App => crate::sched::Priority::Ui,
            Self::Service | Self::Driver => crate::sched::Priority::Radio,
            Self::Daemon | Self::Module => crate::sched::Priority::Idle,
        }
    }
}

/// Normative KRX Binary Launch and Verification Errors (§12, KRX-ABI 2.5.0 Appendix C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KrxLaunchError {
    FileNotFound,
    ReadFailed,
    InvalidPreamble,
    CrcMismatch,
    MissingIdentity,
    MissingExecution,
    CapabilityDenied(Option<::abi::Cap>),
    InsufficientRam,
    InsufficientStack,
    RelocationFailed,
    ImportBindingFailed,
    PayloadTooLarge,
    ExecutionFailed,
    InvalidEntryPoint,
    TruncatedPackage,
    UnsupportedProfile,
}

// Human-language explanation for each `KrxLaunchError`, indexed by
// `KrxLaunchError::index`. One table serves the on-device dialog and host
// diagnostics so wording never drifts between surfaces.
utils::static_bytes!(
    static LAUNCH_ERR_HELP = b"\
Not installed.\0\
Read failed.\0\
Corrupt package.\0\
CRC mismatch.\0\
Missing metadata.\0\
Missing code.\0\
Unsupported cap.\0\
Out of RAM.\0\
Low stack.\0\
Reloc failed.\0\
ABI mismatch.\0\
Image too large.\0\
Start failed.\0\
Invalid entry.\0\
Truncated file.\0\
Bad profile.\0";
);

impl KrxLaunchError {
    pub const fn index(&self) -> u8 {
        match self {
            Self::FileNotFound => 0,
            Self::ReadFailed => 1,
            Self::InvalidPreamble => 2,
            Self::CrcMismatch => 3,
            Self::MissingIdentity => 4,
            Self::MissingExecution => 5,
            Self::CapabilityDenied(_) => 6,
            Self::InsufficientRam => 7,
            Self::InsufficientStack => 8,
            Self::RelocationFailed => 9,
            Self::ImportBindingFailed => 10,
            Self::PayloadTooLarge => 11,
            Self::ExecutionFailed => 12,
            Self::InvalidEntryPoint => 13,
            Self::TruncatedPackage => 14,
            Self::UnsupportedProfile => 15,
        }
    }

    /// Plain-language explanation suitable for a dialog body.
    pub const fn describe(&self) -> &'static str {
        utils::format::nth_cstr(&LAUNCH_ERR_HELP, self.index())
    }
}

/// KRX Preamble (24 bytes, little-endian, non-ASCII format identifier)
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct KrxPreamble {
    pub ident: [u8; 4],
    pub app_type: u8,
    pub format_version: u8,
    pub section_count: u16,
    pub header_len: u16,
    pub flags: u16,
    pub payload_crc32: u32,
    pub header_crc32: u32,
    pub link_base: u32,
}

const _: () = assert!(core::mem::size_of::<KrxPreamble>() == 24);

impl KrxPreamble {
    pub const SIZE: usize = 24;
    pub const MAX_HEADER_SIZE: usize = 768;

    /// Parse preamble directly into `out` from a little-endian byte slice.
    pub fn parse_into(buf: &[u8], out: &mut Self) -> Result<(), ()> {
        if buf.len() < Self::SIZE {
            return Err(());
        }
        #[cfg(target_endian = "little")]
        unsafe {
            core::ptr::copy_nonoverlapping(
                buf.as_ptr(),
                (out as *mut Self).cast::<u8>(),
                Self::SIZE,
            );
        }
        #[cfg(not(target_endian = "little"))]
        {
            *out = Self {
                ident: [buf[0], buf[1], buf[2], buf[3]],
                app_type: buf[4],
                format_version: buf[5],
                section_count: u16::from_le_bytes([buf[6], buf[7]]),
                header_len: u16::from_le_bytes([buf[8], buf[9]]),
                flags: u16::from_le_bytes([buf[10], buf[11]]),
                payload_crc32: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
                header_crc32: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
                link_base: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            };
        }
        if u32::from_ne_bytes(out.ident) != u32::from_ne_bytes(KRX_IDENT)
            || out.format_version.wrapping_sub(1) > 4
        {
            return Err(());
        }
        Ok(())
    }

    /// Parse preamble from little-endian byte slice
    pub fn parse(buf: &[u8]) -> Result<Self, ()> {
        let mut p = core::mem::MaybeUninit::<Self>::uninit();
        Self::parse_into(buf, unsafe { &mut *p.as_mut_ptr() })?;
        Ok(unsafe { p.assume_init() })
    }

    #[inline(always)]
    pub const fn execution_class(&self) -> Option<KrxClass> {
        KrxClass::from_u8(self.app_type)
    }
}

const _: () = assert!(core::mem::size_of::<KrxPreamble>() == KrxPreamble::SIZE);

/// Standard KRX Section IDs
pub const SECTION_IDENTITY: u16 = 0x0001;
pub const SECTION_EXECUTION: u16 = 0x0002;
pub const SECTION_CAP_IMPORTS: u16 = 0x0003;
pub const SECTION_ASSETS: u16 = 0x0004;

/// Self-contained package icon asset kinds inside `SECTION_ASSETS` (`0x0004`).
pub const ASSET_ICON_8: u8 = 1;
pub const ASSET_ICON_16: u8 = 2;
pub const ASSET_ICON_TRAY: u8 = 3;
pub const SECTION_BLOCK_MAP: u16 = 0x0005;
pub const SECTION_SERVICE_EXPORTS: u16 = 0x0006;
pub const SECTION_CONFIG: u16 = 0x0007;
pub const SECTION_SEAL: u16 = 0x0008;
pub const SECTION_TYPE_LIFECYCLE: u16 = 0x0009;
pub const SECTION_ACTIONS: u16 = 0x000B;

#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct KrxSummary<'a> {
    // Hot scalars first (offsets 0..12) for 1-insn Cortex-M0+ Thumb-1 ldrb/ldrh.
    pub exec_type: KrxExecType,
    pub type_flags: u8,
    pub has_exec: bool,
    pub icon_id: u16,
    /// ABI version the package was built against (identity `min_kernel_abi`).
    pub abi: u16,
    /// Package semantic version `[major, minor, patch]` from `SECTION_IDENTITY`.
    pub version: [u8; 3],
    pub caps: ::abi::CapabilitySet,
    pub exec_raw: SectionExecution,
    pub preamble: KrxPreamble,
    pub title: Option<&'a str>,
    pub aux: KrxAuxSections<'a>,
}

impl<'a> KrxSummary<'a> {
    #[inline(always)]
    pub fn title(&self) -> &'a str {
        self.title.unwrap_or("")
    }

    #[inline(always)]
    pub fn exec(&self) -> Option<&SectionExecution> {
        self.has_exec.then_some(&self.exec_raw)
    }

    #[inline(always)]
    pub fn is_startup(&self) -> bool {
        (self.type_flags & SectionType::FLAG_STARTUP) != 0
    }

    #[inline(always)]
    pub fn is_persistent(&self) -> bool {
        (self.type_flags & SectionType::FLAG_PERSISTENT) != 0
    }

    #[inline(always)]
    pub fn is_singleton(&self) -> bool {
        (self.type_flags & SectionType::FLAG_SINGLETON) != 0
    }

    #[inline(always)]
    pub fn profile(&self, exec: &SectionExecution) -> KrxProfile {
        KrxProfile::detect(&self.preamble, exec, self.aux.block_map.is_some())
    }
}

impl<'a> Default for KrxSummary<'a> {
    fn default() -> Self {
        Self {
            preamble: KrxPreamble {
                ident: [0u8; 4],
                app_type: 0,
                format_version: 0,
                section_count: 0,
                header_len: 0,
                flags: 0,
                payload_crc32: 0,
                header_crc32: 0,
                link_base: 0,
            },
            title: None,
            icon_id: 0,
            abi: 0,
            version: [0; 3],
            exec_type: KrxExecType::App,
            type_flags: 0,
            has_exec: false,
            caps: ::abi::CapabilitySet::NONE,
            exec_raw: SectionExecution {
                min_stack_bytes: 0,
                min_heap_bytes: 0,
                page_size: 0,
                cache_blocks: 0,
                dma_burst_size: 0,
                entry_point: 0,
                payload_size: 0,
                reloc_offset: 0,
                reloc_count: 0,
                got_offset: 0,
                rt_pin_mask: 0,
                max_fault_latency_us: 0,
                reserved: [0; 2],
            },
            aux: KrxAuxSections {
                assets: None,
                block_map: None,
                service_exports: None,
                config: None,
                seal: None,
                actions: None,
            },
        }
    }
}

impl KrxPreamble {
    /// Read a NUL-terminated ASCII string from a parsed KRX header buffer at `off`.
    #[inline(always)]
    pub fn read_hdr_str(hdr: &[u8], off: u16) -> Option<&str> {
        Self::scan_hdr_str(hdr, off, false)
    }

    /// Read a `\0\0`-terminated packed Choice options slice (preserving internal `\0` separators).
    #[inline(always)]
    pub fn read_hdr_packed(hdr: &[u8], off: u16) -> Option<&str> {
        Self::scan_hdr_str(hdr, off, true)
    }

    fn scan_hdr_str(hdr: &[u8], off: u16, packed: bool) -> Option<&str> {
        let s = off as usize;
        if s < Self::SIZE || s >= hdr.len() {
            return None;
        }
        let max = if packed {
            hdr.len()
        } else {
            hdr.len().min(s + 32)
        };
        let mut i = s;
        let end = loop {
            if i >= max {
                if !packed {
                    break i;
                }
                return None;
            }
            if hdr[i] == 0 {
                if !packed {
                    break i;
                }
                if i + 1 < max && hdr[i + 1] == 0 {
                    break i + 1;
                }
            }
            i += 1;
        };
        if end == s {
            return None;
        }
        utils::format::ascii_str(&hdr[s..end])
    }

    /// Zero-allocation, single-pass inspection of a KRX package header buffer into uninitialized `out`.
    #[inline(never)]
    pub fn summarize_into<'a, 'b>(
        buf: &'a [u8],
        out: &'b mut core::mem::MaybeUninit<KrxSummary<'a>>,
    ) -> Result<&'b mut KrxSummary<'a>, KrxLaunchError> {
        let ptr = out.as_mut_ptr();
        unsafe { core::ptr::write_bytes(ptr, 0, 1) };
        let preamble = unsafe { &mut *core::ptr::addr_of_mut!((*ptr).preamble) };
        Self::parse_into(buf, preamble).map_err(|_| KrxLaunchError::InvalidPreamble)?;
        let h_len = preamble.header_len as usize;
        if h_len.wrapping_sub(Self::SIZE) > Self::MAX_HEADER_SIZE - Self::SIZE || (h_len & 3) != 0 {
            return Err(KrxLaunchError::InvalidPreamble);
        }
        let hdr = buf.get(..h_len).ok_or(KrxLaunchError::TruncatedPackage)?;

        // Hardened CRC32 verification of the header payload before populating `out`
        if preamble.header_crc32 != 0
            && crypto::crc::CrcEngine::crc32(&hdr[Self::SIZE..]) != preamble.header_crc32
        {
            return Err(KrxLaunchError::CrcMismatch);
        }

        let out = unsafe { &mut *ptr };
        out.exec_type = KrxExecType::App;

        const AUX_SLOTS: [(u16, u8); 6] = [
            (
                SECTION_ASSETS,
                core::mem::offset_of!(KrxAuxSections<'static>, assets) as u8,
            ),
            (
                SECTION_BLOCK_MAP,
                core::mem::offset_of!(KrxAuxSections<'static>, block_map) as u8,
            ),
            (
                SECTION_SERVICE_EXPORTS,
                core::mem::offset_of!(KrxAuxSections<'static>, service_exports) as u8,
            ),
            (
                SECTION_CONFIG,
                core::mem::offset_of!(KrxAuxSections<'static>, config) as u8,
            ),
            (
                SECTION_SEAL,
                core::mem::offset_of!(KrxAuxSections<'static>, seal) as u8,
            ),
            (
                SECTION_ACTIONS,
                core::mem::offset_of!(KrxAuxSections<'static>, actions) as u8,
            ),
        ];

        let mut rest = unsafe { hdr.get_unchecked(Self::SIZE..) };
        while rest.len() >= SectionHeader::SIZE {
            let rp = rest.as_ptr();
            let sec_id = unsafe { u16::from_le_bytes([*rp, *rp.add(1)]) };
            let sec_len = unsafe { u16::from_le_bytes([*rp.add(2), *rp.add(3)]) } as usize;
            if sec_len < SectionHeader::SIZE || sec_len > rest.len() {
                break;
            }
            let body = unsafe { rest.get_unchecked(SectionHeader::SIZE..sec_len) };
            let bp = body.as_ptr();
            match sec_id {
                SECTION_IDENTITY if body.len() >= 25 => unsafe {
                    out.title = Self::read_hdr_str(hdr, u16::from_le_bytes([*bp, *bp.add(1)]));
                    out.version = [*bp.add(2), *bp.add(3), *bp.add(4)];
                    out.abi = u16::from_le_bytes([*bp.add(5), *bp.add(6)]);
                    out.icon_id = u16::from_le_bytes([*bp.add(23), *bp.add(24)]);
                },
                SECTION_TYPE_LIFECYCLE if body.len() >= 12 => unsafe {
                    if let Some(et) = KrxExecType::from_u8(*bp) {
                        out.exec_type = et;
                    }
                    out.type_flags = *bp.add(1);
                    out.caps = ::abi::CapabilitySet::from_raw(u32::from_le_bytes([
                        *bp.add(8),
                        *bp.add(9),
                        *bp.add(10),
                        *bp.add(11),
                    ]));
                },
                SECTION_EXECUTION if body.len() >= SectionExecution::SIZE => {
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            bp,
                            (&raw mut out.exec_raw).cast::<u8>(),
                            SectionExecution::SIZE,
                        );
                    }
                    out.has_exec = true;
                }
                _ => {
                    for &(id, off) in &AUX_SLOTS {
                        if id == sec_id {
                            unsafe {
                                let slot_ptr = (&raw mut out.aux)
                                    .cast::<u8>()
                                    .add(off as usize)
                                    .cast::<Option<&'a [u8]>>();
                                slot_ptr.write(Some(body));
                            }
                            break;
                        }
                    }
                }
            }
            let step = (sec_len + 3) & !3;
            if step >= rest.len() {
                break;
            }
            rest = unsafe { rest.get_unchecked(step..) };
        }

        Ok(out)
    }

    /// Zero-allocation, single-pass inspection of a KRX package header buffer.
    pub fn summarize<'a>(buf: &'a [u8]) -> Result<KrxSummary<'a>, KrxLaunchError> {
        let mut summary = core::mem::MaybeUninit::uninit();
        let _ = Self::summarize_into(buf, &mut summary)?;
        Ok(unsafe { summary.assume_init() })
    }

    /// Scan a `SECTION_ASSETS (0x0004)` body slice for `want_kind` (`ASSET_ICON_8`, `ASSET_ICON_16`, `ASSET_ICON_TRAY`).
    pub fn find_icon_in_assets<'a>(
        mut assets: &'a [u8],
        want_kind: u8,
    ) -> Option<(u8, u8, &'a [u8])> {
        while assets.len() >= 4 {
            let ap = assets.as_ptr();
            let blen = unsafe { *ap.add(3) } as usize;
            if 4 + blen > assets.len() {
                break;
            }
            if unsafe { *ap } == want_kind {
                return Some(unsafe {
                    (*ap.add(1), *ap.add(2), assets.get_unchecked(4..4 + blen))
                });
            }
            let step = (4 + blen + 3) & !3;
            if step >= assets.len() {
                break;
            }
            assets = unsafe { assets.get_unchecked(step..) };
        }
        None
    }

    /// Look up a self-contained icon bitmap (`ASSET_ICON_8`, `ASSET_ICON_16`, `ASSET_ICON_TRAY`)
    /// inside a package header's `SECTION_ASSETS (0x0004)` without allocating or expanding `KrxSummary`.
    pub fn find_icon_asset<'a>(buf: &'a [u8], want_kind: u8) -> Option<(u8, u8, &'a [u8])> {
        if buf.len() < Self::SIZE {
            return None;
        }
        let h_len = u16::from_le_bytes([buf[8], buf[9]]) as usize;
        let hdr = buf.get(..h_len)?;
        let mut rest = hdr.get(Self::SIZE..)?;
        while rest.len() >= SectionHeader::SIZE {
            let rp = rest.as_ptr();
            let sec_id = unsafe { u16::from_le_bytes([*rp, *rp.add(1)]) };
            let sec_len = unsafe { u16::from_le_bytes([*rp.add(2), *rp.add(3)]) } as usize;
            if sec_len < SectionHeader::SIZE || sec_len > rest.len() {
                break;
            }
            if sec_id == SECTION_ASSETS {
                if let Some(hit) = Self::find_icon_in_assets(
                    unsafe { rest.get_unchecked(SectionHeader::SIZE..sec_len) },
                    want_kind,
                ) {
                    return Some(hit);
                }
            }
            let step = (sec_len + 3) & !3;
            if step >= rest.len() {
                break;
            }
            rest = unsafe { rest.get_unchecked(step..) };
        }
        None
    }
}
