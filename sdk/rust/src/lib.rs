//! Farad OS Public Rust Package SDK (`kern-sdk`).
//!
//! Provides zero-heap `#![no_std]` types, position-independent string table helpers,
//! entry-point macros, and inline syscall wrappers over [`abi`] for authoring
//! relocatable `.pkg` applications, services, drivers, and system modules.
#![no_std]

pub mod hooks;
pub mod notify;
pub mod svc;
pub mod swap;
pub mod textinput;
pub mod util;
pub use abi::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_DARK_GRAY, COLOR_FILL, COLOR_INVERT,
    COLOR_LIGHT_GRAY, Cap, CapabilitySet, FONT_MUMATRIX, FONT_TOMTHUMB, INTERFACE_SVC_AX25,
    INTERFACE_SVC_CW, INTERFACE_SVC_DATA, INTERFACE_SVC_DTMF, INTERFACE_SVC_SPECTRUM,
    INTERFACE_SVC_TRIGGER, KRX_ABI_VERSION, KRX_CUSTOM_TRAY_ACTIVE, KRX_CUSTOM_TRAY_PERSIST,
    KRX_EV_BUS, KRX_EV_CHAR, KRX_EV_ENCODER, KRX_EV_IPC, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_NONE,
    KRX_EV_POWER, KRX_EV_TICK, KRX_EV_USB, KRX_ICON_CUSTOM_0, KRX_ICON_CUSTOM_1, KRX_ICON_NONE,
    KRX_IPC_ACTION_FLAG, KRX_LEAF_KIND_CALL_LEAF, KRX_LEAF_KIND_DONE, KRX_LEAF_KIND_ERROR,
    KRX_LEAF_KIND_YIELD, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START,
    KRX_PROC_FLAG_FOREGROUND, KRX_PROC_FLAG_HAS_LEASE, KRX_PROC_FLAG_KILLABLE,
    KRX_PROC_FLAG_PERSISTENT, KRX_PROC_FLAG_SUSPENDED, KRX_QS1_EMPTY, KRX_QS1_INVALID,
    KRX_QS1_NONE, KRX_QS1_UNVERIFIED, KRX_QS1_VERIFIED, KRX_STATUS_CUSTOM_TITLE,
    KRX_STATUS_DIVIDER, KRX_STATUS_HAS_SIGNAL, KRX_STATUS_PARTIAL, KRX_STATUS_VISIBLE,
    KRX_SYS_INFO_FLAG_CALIB_VALID, KRX_SYS_INFO_FLAG_HAS_CERT, KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT,
    KRX_SYS_INFO_FLAG_HAS_BLUETOOTH, KRX_SYS_INFO_FLAG_HAS_GNSS, KRX_SYS_INFO_FLAG_HAS_RGB_BL,
    KRX_SYS_INFO_FLAG_HAS_SI4732,
    KRX_SYS_INFO_FLAG_HAS_SOFT_PWR, KRX_SYS_INFO_FLAG_RDP_PROTECTED,
    KRX_WIDGET_BATTERY, KRX_WIDGET_BIG_DIGIT, KRX_WIDGET_CAPSULE_BUTTON, KRX_WIDGET_DETAIL_ROW,
    KRX_WIDGET_KEY_BADGE, KRX_WIDGET_MENU_ITEM, KRX_WIDGET_MODAL_BOX, KRX_WIDGET_NEGATED_HEADER,
    KRX_WIDGET_PROGRESS_BAR, KRX_WIDGET_ROUNDED_BOX, KRX_WIDGET_S_METER, KRX_WIDGET_SCROLLBAR,
    KRX_WIDGET_SHEET_FRAME, KRX_WIDGET_SIGNAL, KRX_WIDGET_SMALL_DIGIT, KRX_WIDGET_TAG_BADGE,
    KernCallFn, KrxApiTable, KrxBusReq, KrxDirEntry, KrxEvent, KrxFsReq, KrxIpcMessage,
    KrxIpcSendReq, KrxLeafContext, KrxLeafContinuation, KrxModalReq, KrxNativeEntryFn, KrxNumReq,
    I2C_FLAG_NO_RESTART, KrxProcInfo, KrxRadioState, KrxRfProfile, KrxStatusBar, KrxSweepReq,
    KrxSymbol, KrxSysInfo, KrxTextReq, KrxTunerCfg, KrxTunerStatus, SVC_RF_TUNER, TUNER_BAND_FULL,
    TUNER_BAND_JP, TUNER_BAND_OIRT, TUNER_BAND_US_EU, TUNER_BAND_WIDE, TUNER_CFG_BASS_BOOST,
    TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO, TUNER_CFG_SOFT_MUTE_LOW, TUNER_OP_CLOSE,
    TUNER_OP_GET_STATUS, TUNER_OP_OPEN, TUNER_OP_SCAN_STEP, TUNER_OP_SEEK, TUNER_OP_SET_CFG,
    TUNER_OP_TUNE, TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_READY, TUNER_ST_SEEK_FAIL,
    TUNER_ST_STEREO,
    KrxWidget, KrxWireHookArgs, MODAL_RESULT_CANCELED, MODAL_RESULT_CONFIRMED,
    MODAL_RESULT_DISMISSED, MODAL_RESULT_NUMBER_DONE, MODAL_RESULT_SHEET_SELECTED,
    MODAL_RESULT_TEXT_DONE, Op, SEC_FLAG_AVAILABLE, SEC_FLAG_DIGITS_ONLY, SEC_FLAG_EXPOSE_LEN,
    SEC_FLAG_IS_SET, SEC_FLAG_STEALTH, Status, TEXT_FLAG_DIGITS_ONLY, TEXT_FLAG_EXPOSE_LEN,
    TEXT_FLAG_PASSCODE, VERSION, domain, hash_app_action, hook, hook_id, icon, idx, ipc_flags,
    ipc_msg_type, ipc_target, pack_xy, prop, scope, sub, types,
};
pub use hooks::{KrxHookEntry, scan_hook_first, scan_hooks, scan_hooks_buf, scan_hooks_step, scan_hooks_window};

/// Divisionless `/ 10` and `% 10` for `0..=255` on ARM Cortex-M0+ (`__aeabi_uidiv`-free).
#[inline(always)]
pub const fn div_rem_10(val: u8) -> (u8, u8) {
    let q = ((val as u16 * 205) >> 11) as u8;
    let r = val - q * 10;
    (q, r)
}

/// Divisionless `/ 10` and `% 10` for `0..=65535` on ARM Cortex-M0+ (`__aeabi_uidiv`-free).
#[inline(always)]
pub const fn div_rem_10_u16(val: u16) -> (u16, u8) {
    let q = (((val as u32) * 52_429) >> 19) as u16;
    let r = (val - q * 10) as u8;
    (q, r)
}

/// Format an unsigned 16-bit integer with optional fixed decimal point and unit suffix
/// into a stack buffer without pulling in `core::fmt` or hardware division.
pub fn format_u16_into<'a>(
    mut val: u16,
    decimals: u8,
    suffix: &[u8],
    buf: &'a mut [u8; 16],
) -> &'a [u8] {
    let mut tmp = [0u8; 6];
    let mut n = 0usize;
    let dec = (decimals as usize).min(4);
    while n < 6 {
        let (q, r) = div_rem_10_u16(val);
        unsafe { *tmp.get_unchecked_mut(n) = b'0' + r };
        n += 1;
        val = q;
        if val == 0 && n > dec {
            break;
        }
    }
    let mut pos = 0usize;
    while n > 0 && pos < 14 {
        if dec > 0 && n == dec {
            unsafe { *buf.get_unchecked_mut(pos) = b'.' };
            pos += 1;
        }
        n -= 1;
        unsafe { *buf.get_unchecked_mut(pos) = *tmp.get_unchecked(n) };
        pos += 1;
    }
    let copy_len = suffix.len().min(16usize.saturating_sub(pos));
    let mut i = 0;
    while i < copy_len {
        unsafe { *buf.get_unchecked_mut(pos + i) = *suffix.get_unchecked(i) };
        i += 1;
    }
    unsafe { core::slice::from_raw_parts(buf.as_ptr(), pos + copy_len) }
}

/// Extract the `idx`-th NUL-terminated entry from a packed NUL-separated byte slice.
pub fn nth_packed_slice(packed: &[u8], idx: u8) -> &[u8] {
    let mut cur = 0u8;
    let mut start = 0usize;
    let mut i = 0usize;
    let len = packed.len();
    let ptr = packed.as_ptr();
    while i < len {
        if unsafe { *ptr.add(i) } == 0 {
            if cur == idx {
                return unsafe { core::slice::from_raw_parts(ptr.add(start), i - start) };
            }
            cur = cur.saturating_add(1);
            start = i + 1;
        }
        i += 1;
    }
    &[]
}

/// Key code and state constants matching `kernel::event::KeyCode` and `KeyState`.
pub mod key {
    pub const PTT: u8 = 0;
    pub const SIDE1: u8 = 1;
    pub const SIDE2: u8 = 2;
    pub const UP: u8 = 3;
    pub const DOWN: u8 = 4;
    pub const MENU: u8 = 5;
    pub const EXIT: u8 = 6;
    pub const F: u8 = 7;
    pub const KEY0: u8 = 8;
    pub const KEY1: u8 = 9;
    pub const KEY2: u8 = 10;
    pub const KEY3: u8 = 11;
    pub const KEY4: u8 = 12;
    pub const KEY5: u8 = 13;
    pub const KEY6: u8 = 14;
    pub const KEY7: u8 = 15;
    pub const KEY8: u8 = 16;
    pub const KEY9: u8 = 17;
    pub const STAR: u8 = 18;
    pub const HASH: u8 = 19;
    pub const SIDE3: u8 = 20;
    pub const AB: u8 = 21;
    pub const VM: u8 = 22;
    pub const BAND: u8 = 23;

    pub const STATE_PRESSED: u32 = 0;
    pub const STATE_RELEASED: u32 = 1;
    pub const STATE_HELD: u32 = 2;
}

// ── Position-Independent Relative-Offset String Table ────────────────────────

/// Zero-relocation static string table for PIC `.pkg` packages.
/// Stores byte offsets and lengths instead of pointer slices so LLVM never emits
/// absolute data relocations in `.rodata`.
#[repr(C)]
pub struct RelStrTable<const N: usize, const BYTES: usize> {
    pub offsets: [u16; N],
    pub lens: [u8; N],
    pub blob: [u8; BYTES],
}

impl<const N: usize, const BYTES: usize> RelStrTable<N, BYTES> {
    #[inline(always)]
    pub fn get(&self, idx: usize) -> &[u8] {
        if idx >= N {
            return &[];
        }
        let off = unsafe { *self.offsets.get_unchecked(idx) } as usize;
        let len = unsafe { *self.lens.get_unchecked(idx) } as usize;
        if off + len <= BYTES {
            unsafe { core::slice::from_raw_parts(self.blob.as_ptr().add(off), len) }
        } else {
            &[]
        }
    }
}

/// Defines a compile-time `RelStrTable` from byte-string literals with zero pointer relocations.
/// Automatically computes both the entry count and total byte length at compile time.
#[macro_export]
macro_rules! rel_strings {
    ($vis:vis static $name:ident $(: [$ _count:expr; $ _total:expr])? = [ $($lit:expr),+ $(,)? ];) => {
        $vis static $name: $crate::RelStrTable<
            { [$($lit as &[u8]),+].len() },
            { 0usize $(+ ($lit as &[u8]).len())+ }
        > = {
            const COUNT: usize = [$($lit as &[u8]),+].len();
            const TOTAL: usize = 0usize $(+ ($lit as &[u8]).len())+;
            let parts: [&[u8]; COUNT] = [ $($lit as &[u8]),+ ];
            let mut offsets = [0u16; COUNT];
            let mut lens = [0u8; COUNT];
            let mut blob = [0u8; TOTAL];
            let mut cur = 0usize;
            let mut i = 0usize;
            while i < COUNT {
                let s = parts[i];
                offsets[i] = cur as u16;
                lens[i] = s.len() as u8;
                let mut j = 0usize;
                while j < s.len() {
                    blob[cur + j] = s[j];
                    j += 1;
                }
                cur += s.len();
                i += 1;
            }
            $crate::RelStrTable { offsets, lens, blob }
        };
    };
}

/// Declares the position-independent `.text.entry` trampoline at offset 0 for a Rust KRX unit.
#[macro_export]
macro_rules! krx_entry {
    ($handler:path) => {
        #[unsafe(link_section = ".text.entry")]
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn _krx_entry(
            op: u32,
            api: &$crate::KrxApiTable,
            arg: *const (),
        ) -> u32 {
            $handler(op, api, arg)
        }

        #[cfg(all(not(test), target_os = "none"))]
        #[panic_handler]
        fn _krx_panic(_info: &core::panic::PanicInfo) -> ! {
            // Trap synchronously into HardFault -> `try_contain_app_fault` so the OS
            // unwinds cleanly to the Exception Dialog instead of hanging until IWDG reset.
            unsafe {
                core::arch::asm!("udf #0", options(noreturn));
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    rel_strings!(static DEMO_LABELS: [3; 17] = [b"Display", b"Audio", b"System"];);

    #[test]
    fn rel_str_table_indexes_without_pointer_relocs() {
        assert_eq!(DEMO_LABELS.get(0), b"Display");
        assert_eq!(DEMO_LABELS.get(1), b"Audio");
        assert_eq!(DEMO_LABELS.get(2), b"System");
        assert_eq!(DEMO_LABELS.get(3), b"");
        assert_eq!(core::mem::size_of::<KrxStatusBar>(), 64);
    }
}
