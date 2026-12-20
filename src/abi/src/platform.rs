//! Agnostic Platform Contracts for ABI v6 & Cross-Target Portability.
//!
//! All structures are `#![no_std]`, zero-dependency, naturally aligned `#[repr(C)]`,
//! and strictly power-of-two sized (`8 B`, `16 B`, `32 B`, `64 B`, `256 B`).

// ── 1. Object-Capability Handle (16-bit) ────────────────────────────────────

/// Resource kind encoded in the low 4 bits of a `Handle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum HandleKind {
    Invalid = 0,
    File = 1,
    Dir = 2,
    Stream = 3,
    Timer = 4,
    Ipc = 5,
    Service = 6,
    SharedBuf = 7,
}

impl HandleKind {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Self {
        match v & 0x0F {
            1 => Self::File,
            2 => Self::Dir,
            3 => Self::Stream,
            4 => Self::Timer,
            5 => Self::Ipc,
            6 => Self::Service,
            7 => Self::SharedBuf,
            _ => Self::Invalid,
        }
    }
}

/// Generation-tagged opaque resource handle: `(gen_4b << 12) | (slot_8b << 4) | kind_4b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct Handle(pub u16);

impl Handle {
    pub const INVALID: Self = Self(0);

    #[inline(always)]
    pub const fn new(kind: HandleKind, slot: u8, gen_tag: u8) -> Self {
        Self((((gen_tag as u16) & 0x0F) << 12) | ((slot as u16) << 4) | ((kind as u16) & 0x0F))
    }

    #[inline(always)]
    pub const fn is_valid(self) -> bool {
        (self.0 & 0x0F) != 0
    }

    #[inline(always)]
    pub const fn kind(self) -> HandleKind {
        HandleKind::from_u8((self.0 & 0x0F) as u8)
    }

    #[inline(always)]
    pub const fn slot(self) -> u8 {
        ((self.0 >> 4) & 0xFF) as u8
    }

    #[inline(always)]
    pub const fn generation(self) -> u8 {
        ((self.0 >> 12) & 0x0F) as u8
    }
}

// ── 2. Self-Sized Struct Header (4 B) ───────────────────────────────────────

/// Mandatory prefix for forward/backward binary-compatible ABI structs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct AbiStructHdr {
    pub size: u16,
    pub flags: u16,
}

const _: () = assert!(core::mem::size_of::<AbiStructHdr>() == 4);

// ── 3. Runtime Target Geometry (64 B, 2^6) ──────────────────────────────────

/// Runtime hardware & memory geometry queried by packages so one binary runs
/// cleanly across `UV-K1`, `UV-K5v3`, `UV-K10 Pro`, `DP32G030`, and color rigs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct TargetGeometry {
    pub size: u16,
    pub arch_id: u8,
    pub mcu_id: u8,
    pub board_id: u16,
    pub hw_rev: u16,
    pub app_flash_base: u32,
    pub app_flash_limit: u32,
    pub kboot_base: u32,
    pub flash_page_bytes: u16,
    pub sram_size_kb: u16,
    pub ext_storage_kb: u32,
    pub display_w: u16,
    pub display_h: u16,
    pub display_mode: u8,
    pub key_layout: u8,
    pub reserved: u16,
    pub rf_caps: u32,
    pub io_caps: u32,
    pub board_tag: [u8; 8],
    pub pad: [u8; 12],
}

const _: () = {
    assert!(core::mem::size_of::<TargetGeometry>() == 64);
    assert!(core::mem::align_of::<TargetGeometry>() == 4);
};

impl TargetGeometry {
    pub const ARCH_THUMB_V6M: u8 = 1;
    pub const ARCH_THUMB_V7EM: u8 = 2;
    pub const ARCH_RV32IMC: u8 = 3;

    pub const MCU_PY32F071XB: u8 = 1;
    pub const MCU_PY32F071C1: u8 = 2;
    pub const MCU_DP32G030: u8 = 3;

    pub const BOARD_UV_K1: u16 = 0x0101;
    pub const BOARD_UV_K5V3: u16 = 0x0102;
    pub const BOARD_UV_K10PRO: u16 = 0x0110;
    pub const BOARD_UV_K5_DP32: u16 = 0x0201;

    pub const DISP_MONO_1BPP: u8 = 0;
    pub const DISP_GRAY_2BPP_FRC: u8 = 1;
    pub const DISP_MONO_RGB_BL: u8 = 2;
    pub const DISP_RGB565: u8 = 3;

    pub const RF_VHF_UHF: u32 = 1 << 0;
    pub const RF_SI4732_HF: u32 = 1 << 1;
    pub const RF_WFM_RX: u32 = 1 << 2;
    pub const RF_CLOSED_LOOP_PA: u32 = 1 << 3;
    pub const RF_DISC_AF_TAP: u32 = 1 << 4;

    pub const IO_USB_CDC: u32 = 1 << 0;
    pub const IO_UART_KPLUG: u32 = 1 << 1;
    pub const IO_BLE_WIRELESS: u32 = 1 << 2;
    pub const IO_GNSS_MUX: u32 = 1 << 3;
    pub const IO_TORCH_LED: u32 = 1 << 4;
    pub const IO_RGB_BACKLIGHT: u32 = 1 << 5;

    pub const fn uv_k1() -> Self {
        Self {
            size: 64,
            arch_id: Self::ARCH_THUMB_V6M,
            mcu_id: Self::MCU_PY32F071XB,
            board_id: Self::BOARD_UV_K1,
            hw_rev: 1,
            app_flash_base: 0x0800_2800,
            app_flash_limit: 0x0802_0000,
            kboot_base: 0x0801_E800,
            flash_page_bytes: 256,
            sram_size_kb: 16,
            ext_storage_kb: 2048,
            display_w: 128,
            display_h: 64,
            display_mode: Self::DISP_MONO_1BPP,
            key_layout: 0x44,
            reserved: 0,
            rf_caps: Self::RF_VHF_UHF,
            io_caps: Self::IO_USB_CDC | Self::IO_UART_KPLUG | Self::IO_TORCH_LED,
            board_tag: *b"UVK1\0\0\0\0",
            pad: [0; 12],
        }
    }

    pub const fn uv_k10pro() -> Self {
        Self {
            size: 64,
            arch_id: Self::ARCH_THUMB_V6M,
            mcu_id: Self::MCU_PY32F071C1,
            board_id: Self::BOARD_UV_K10PRO,
            hw_rev: 1,
            app_flash_base: 0x0800_2000,
            app_flash_limit: 0x0802_0000,
            kboot_base: 0x0801_E800,
            flash_page_bytes: 256,
            sram_size_kb: 16,
            ext_storage_kb: 2048,
            display_w: 128,
            display_h: 64,
            display_mode: Self::DISP_MONO_RGB_BL,
            key_layout: 0x54,
            reserved: 0,
            rf_caps: Self::RF_VHF_UHF
                | Self::RF_SI4732_HF
                | Self::RF_WFM_RX
                | Self::RF_CLOSED_LOOP_PA
                | Self::RF_DISC_AF_TAP,
            io_caps: Self::IO_USB_CDC
                | Self::IO_UART_KPLUG
                | Self::IO_BLE_WIRELESS
                | Self::IO_GNSS_MUX
                | Self::IO_RGB_BACKLIGHT,
            board_tag: *b"UVK10PRO",
            pad: [0; 12],
        }
    }
}

// ── 4. Inter-App Intent (16 B, 2^4) & Navigation Frame (8 B, 2^3) ───────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum IntentAction {
    None = 0,
    Launch = 1,
    View = 2,
    Edit = 3,
    Pick = 4,
    Info = 5,
    Share = 6,
}

/// 16-byte inter-app handoff descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct Intent {
    pub size: u16,
    pub action: u8,
    pub flags: u8,
    pub kind: [u8; 4],
    pub handle_or_id: u32,
    pub aux: u32,
}

const _: () = {
    assert!(core::mem::size_of::<Intent>() == 16);
    assert!(core::mem::align_of::<Intent>() == 4);
};

impl Intent {
    pub const FLAG_EXPECT_RESULT: u8 = 1 << 0;
    pub const FLAG_READ_ONLY: u8 = 1 << 1;
    pub const FLAG_REPLACE_TOP: u8 = 1 << 2;

    pub const fn new(action: IntentAction, kind: [u8; 4], handle_or_id: u32, aux: u32) -> Self {
        Self {
            size: 16,
            action: action as u8,
            flags: 0,
            kind,
            handle_or_id,
            aux,
        }
    }
}

/// 8-byte navigation stack frame preserving exact caller view, selection, and scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct NavFrame {
    pub caller_pid: u8,
    pub view_id: u8,
    pub sel_idx: u8,
    pub flags: u8,
    pub scroll_px: i16,
    pub context_arg: u16,
}

const _: () = {
    assert!(core::mem::size_of::<NavFrame>() == 8);
    assert!(core::mem::align_of::<NavFrame>() == 2);
};

// ── 5. Context-Aware Status Bar Mode ────────────────────────────────────────

/// Strict screen-context mode enforcing zero unsolicited text in the status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum StatusBarContext {
    /// Home Launcher (Grid/List): pure icon strip + live RF cluster, zero text titles.
    #[default]
    IconicHome = 0,
    /// VFO / Scope / Fox: pure hardware/mode icons, suppresses redundant RF/RSSI meter.
    IconicRadio = 1,
    /// Settings / Pkgman / Hexview / Calib / Explorer: concise single-token title + live RF cluster.
    TitledApp = 2,
    /// Active Modal / ActionSheet / TextInput: minimal right-aligned safety strip.
    MinimalOverlay = 3,
    /// Panic BSOD / DFU / Recovery: module owns full display canvas.
    BareFullscreen = 4,
}

// ── 6. Package Telemetry (64 B, 2^6) & Persistent Grant Record (16 B, 2^4) ──

/// 64-byte live package metadata & runtime health returned by `PROC.Pkg::STAT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct PkgStat {
    pub size: u16,
    pub ver_major: u8,
    pub ver_minor: u8,
    pub ver_patch: u8,
    pub exec_type: u8,
    pub profile: u8,
    pub run_state: u8,
    pub pid: u8,
    pub fault_strikes: u8,
    pub persist_mode: u8,
    pub flags: u8,
    pub file_size: u32,
    pub data_size: u32,
    pub declared_caps: u32,
    pub revoked_caps: u32,
    pub build_crc32: u32,
    pub stack_peak: u16,
    pub stack_max: u16,
    pub desc_off: u16,
    pub icon_id: u16,
    pub author: [u8; 12],
    pub filename: [u8; 12],
}

const _: () = {
    assert!(core::mem::size_of::<PkgStat>() == 64);
    assert!(core::mem::align_of::<PkgStat>() == 4);
};

/// 16-byte persistent per-package capability revocation record in `/pref/apps.cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct AppGrantRecord {
    pub pkg_id_crc32: u32,
    pub revoked_caps: u32,
    pub flags: u16,
    pub stack_div16: u8,
    pub persist_override: u8,
    pub record_crc32: u32,
}

const _: () = {
    assert!(core::mem::size_of::<AppGrantRecord>() == 16);
    assert!(core::mem::align_of::<AppGrantRecord>() == 4);
};

// ── 7. Security Elevation Token (32 B, 2^5) & DMA Swap Page Header (16 B) ───

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthScope {
    None = 0,
    FlashUnsigned = 1,
    StorageAdmin = 2,
    DebugPeek = 3,
    FactoryCalib = 4,
    PkgAdmin = 5,
}

/// 32-byte scoped, target-hash-bound, time-boxed elevation token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct ElevationToken {
    pub scope: u8,
    pub transport: u8,
    pub ttl_sec: u16,
    pub session_epoch: u32,
    pub target_hash: [u8; 16],
    pub token_mac: u64,
}

const _: () = {
    assert!(core::mem::size_of::<ElevationToken>() == 32);
    assert!(core::mem::align_of::<ElevationToken>() == 8);
};

/// 16-byte header for every 256-byte physical NOR page in `/sys/swap.bin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct SwapPageHdr {
    pub ident: [u8; 2],
    pub pid: u8,
    pub flags: u8,
    pub gen_id: u16,
    pub chunk_idx: u8,
    pub payload_len: u8,
    pub pkg_crc16: u16,
    pub reserved: u16,
    pub page_crc32: u32,
}

const _: () = {
    assert!(core::mem::size_of::<SwapPageHdr>() == 16);
    assert!(core::mem::align_of::<SwapPageHdr>() == 4);
};

impl SwapPageHdr {
    pub const IDENT: [u8; 2] = *b"SW";
    pub const FLAG_COMMIT_TAIL: u8 = 1 << 0;
    pub const FLAG_PERSIST_REBOOT: u8 = 1 << 1;
    pub const FLAG_STACK_PARKED: u8 = 1 << 2;
    pub const FLAG_AEAD_SEALED: u8 = 1 << 3;
}

// ── 8. Forensic Crash Record (256 B, 2^8, FourCC "KCRD") ────────────────────

/// FourCC identifier for the 256-byte `BBOX` (BlackBox) forensic crash record (`"BBRC"`).
pub const CRASH_RECORD_IDENT: u32 = u32::from_le_bytes(*b"BBRC");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FaultSeverity {
    App = 1,
    Daemon = 2,
    Kernel = 3,
    Watchdog = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FaultCause {
    Unknown = 0,
    HardFault = 1,
    StackGuard = 2,
    CapDenied = 3,
    BadPointer = 4,
    PageFault = 5,
    AbiSig = 6,
    PanicMsg = 7,
    WatchdogTimeout = 8,
}

/// 256-byte `.uninit` multi-arch `BBOX` (BlackBox) crash record written by the bare-metal trap
/// and consumed by `panic.mod`, `/sys/log/crash.log`, `farad-emu`, and RigWire `.bbox` dumps.
///
/// Byte-exact parity with `BboxRecord` in `sdk/open/bbox.h`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CrashRecord {
    pub ident: u32,
    pub version: u16,
    pub arch_id: u8,
    pub severity: u8,
    pub cause: u8,
    pub pid: u8,
    pub app_id: u8,
    pub active_op: u8,
    pub fw_build_id: u32,
    pub pkg_crc32: u32,
    pub uptime_ms: u32,
    pub rcc_csr: u32,
    pub stack_peak: u16,
    pub strikes: u8,
    pub flags: u8,
    pub regs: [u32; 12],
    pub callers: [u32; 4],
    pub pc_window: [u8; 16],
    pub flight_ring: [u32; 8],
    pub stack_snap: [u8; 108],
    pub record_crc32: u32,
}

impl CrashRecord {
    pub const FLAG_PC_VALID: u8 = 1 << 0;
    pub const FLAG_FLIGHT_VALID: u8 = 1 << 1;
    pub const FLAG_STACK_VALID: u8 = 1 << 2;
    pub const FLAG_IN_IRQ: u8 = 1 << 3;

    /// Pack one 32-bit black-box flight-recorder event (`[31:24]=op_or_irq | [23:16]=tag | [15:0]=arg16`).
    #[inline(always)]
    pub const fn pack_flight(op_or_irq: u8, tag: u8, arg16: u16) -> u32 {
        ((op_or_irq as u32) << 24) | ((tag as u32) << 16) | (arg16 as u32)
    }
}

const _: () = {
    assert!(core::mem::size_of::<CrashRecord>() == 256);
    assert!(core::mem::align_of::<CrashRecord>() == 4);
};

/// 32-byte ($2^5$) versioned board capability & TX-safety descriptor (Blueprint Rev 2 §2/§3).
///
/// Emitted as `const` per board profile and shared with host tools/KRX apps; enforces
/// `compiled_features ⊆ board_declared_features` at compile time or boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct BoardCapabilities {
    pub schema_ver: u8,
    pub isa_id: u8,
    pub rf_chains: u8,
    pub display_format: u8,
    pub board_id: u16,
    pub display_width: u16,
    pub display_height: u16,
    pub input_flags: u16,
    pub rf_mode_mask: u16,
    pub tx_safety_flags: u16,
    pub declared_features: u32,
    pub internal_flash_kb: u16,
    pub sram_kb: u16,
    pub ext_flash_kb: u32,
    pub _reserved: u32,
}

const _: () = {
    assert!(core::mem::size_of::<BoardCapabilities>() == 32);
    assert!(core::mem::align_of::<BoardCapabilities>() == 4);
};

impl BoardCapabilities {
    pub const ISA_ARMV6M: u8 = 1;
    pub const ISA_ARMV7EM: u8 = 2;
    pub const ISA_RV32IMC: u8 = 3;

    pub const TX_SAFE_PA_DEFAULT_OFF: u16 = 1 << 0;
    pub const TX_SAFE_BOOT_PTT_LOCKOUT: u16 = 1 << 1;
    pub const TX_SAFE_PVD_QUENCH: u16 = 1 << 2;

    pub const FEAT_RADIO_BK4829: u32 = 1 << 0;
    pub const FEAT_FM_BK1080: u32 = 1 << 1;
    pub const FEAT_HF_SI4732: u32 = 1 << 2;
    pub const FEAT_GNSS: u32 = 1 << 3;
    pub const FEAT_BLE_SERIAL: u32 = 1 << 4;
    pub const FEAT_RGB_BACKLIGHT: u32 = 1 << 5;
    pub const FEAT_USB_CDC: u32 = 1 << 6;
    pub const FEAT_DMA_AUDIO: u32 = 1 << 7;

    /// Reference Quansheng UV-K1 / UV-K5 v3 (PY32F071xB, single BK4829, 128×64 mono).
    pub const UV_K1: Self = Self {
        schema_ver: 1,
        isa_id: Self::ISA_ARMV6M,
        rf_chains: 1,
        display_format: 0,
        board_id: 0x0001,
        display_width: 128,
        display_height: 64,
        input_flags: 0x0003,
        rf_mode_mask: 0x007F,
        tx_safety_flags: Self::TX_SAFE_PA_DEFAULT_OFF
            | Self::TX_SAFE_BOOT_PTT_LOCKOUT
            | Self::TX_SAFE_PVD_QUENCH,
        declared_features: Self::FEAT_RADIO_BK4829 | Self::FEAT_FM_BK1080 | Self::FEAT_USB_CDC,
        internal_flash_kb: 128,
        sram_kb: 16,
        ext_flash_kb: 2048,
        _reserved: 0,
    };

    /// Reference Quansheng UV-K10 Pro (PY32F071xB, BK4829 + Si4732 + GNSS + BLE + RGB).
    pub const UV_K10_PRO: Self = Self {
        schema_ver: 1,
        isa_id: Self::ISA_ARMV6M,
        rf_chains: 2,
        display_format: 0,
        board_id: 0x0002,
        display_width: 128,
        display_height: 64,
        input_flags: 0x0007,
        rf_mode_mask: 0x00FF,
        tx_safety_flags: Self::TX_SAFE_PA_DEFAULT_OFF
            | Self::TX_SAFE_BOOT_PTT_LOCKOUT
            | Self::TX_SAFE_PVD_QUENCH,
        declared_features: Self::FEAT_RADIO_BK4829
            | Self::FEAT_HF_SI4732
            | Self::FEAT_GNSS
            | Self::FEAT_BLE_SERIAL
            | Self::FEAT_RGB_BACKLIGHT
            | Self::FEAT_USB_CDC
            | Self::FEAT_DMA_AUDIO,
        internal_flash_kb: 128,
        sram_kb: 16,
        ext_flash_kb: 2048,
        _reserved: 0,
    };

    /// Verify `compiled_features ⊆ board_declared_features` at compile time or boot.
    #[inline(always)]
    pub const fn admits_compiled_features(&self, compiled_mask: u32) -> bool {
        (compiled_mask & !self.declared_features) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_packs_generation_slot_and_kind() {
        let h = Handle::new(HandleKind::File, 42, 0x0B);
        assert!(h.is_valid());
        assert_eq!(h.kind(), HandleKind::File);
        assert_eq!(h.slot(), 42);
        assert_eq!(h.generation(), 0x0B);
        assert!(!Handle::INVALID.is_valid());
    }

    #[test]
    fn target_geometries_match_board_flash_maps() {
        let k1 = TargetGeometry::uv_k1();
        let k10 = TargetGeometry::uv_k10pro();
        assert_eq!(k1.app_flash_base, 0x0800_2800);
        assert_eq!(k10.app_flash_base, 0x0800_2000);
        assert_ne!(k1.io_caps & TargetGeometry::IO_TORCH_LED, 0);
        assert_eq!(k10.io_caps & TargetGeometry::IO_TORCH_LED, 0);
        assert_ne!(k10.io_caps & TargetGeometry::IO_RGB_BACKLIGHT, 0);
        assert_ne!(k10.rf_caps & TargetGeometry::RF_SI4732_HF, 0);
    }

    #[test]
    fn board_capabilities_validates_compiled_feature_subset() {
        assert!(BoardCapabilities::UV_K1.admits_compiled_features(
            BoardCapabilities::FEAT_RADIO_BK4829 | BoardCapabilities::FEAT_USB_CDC
        ));
        assert!(!BoardCapabilities::UV_K1.admits_compiled_features(
            BoardCapabilities::FEAT_RADIO_BK4829 | BoardCapabilities::FEAT_BLE_SERIAL
        ));
        assert!(BoardCapabilities::UV_K10_PRO.admits_compiled_features(
            BoardCapabilities::FEAT_RADIO_BK4829
                | BoardCapabilities::FEAT_HF_SI4732
                | BoardCapabilities::FEAT_BLE_SERIAL
                | BoardCapabilities::FEAT_DMA_AUDIO
        ));
    }
}
