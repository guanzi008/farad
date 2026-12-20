//! Canonical KRX C-ABI types, request descriptors, and constants shared across
//! the microkernel, firmware syscall dispatcher, and the Rust/C package SDKs.

use crate::Op;

/// `KrxApiTable::abi_version`: `abi::VERSION` in the major half-word.
pub const KRX_ABI_VERSION: u32 = (crate::VERSION as u32) << 16;

// Standard Service Package Interface IDs (0x0100+ for package services).
pub const INTERFACE_SVC_AX25: u16 = 0x0100;
pub const INTERFACE_SVC_CW: u16 = 0x0101;
pub const INTERFACE_SVC_DTMF: u16 = 0x0102;
pub const INTERFACE_SVC_SPECTRUM: u16 = 0x0103;
pub const INTERFACE_SVC_DATA: u16 = 0x0104;
pub const INTERFACE_SVC_TRIGGER: u16 = 0x0105;

// ── Lifecycle, Display & Event Descriptors ───────────────────────────────────

/// 32-bit Virtual Function Pointer (`P1 v2`) supporting callbacks across evicted pages up to `384 KiB`:
/// `0x8000_0000 | ((page_id as u32) << 10) | ((offset as u32) | 1)`.
/// When bit 31 is `0`, `raw` is a direct resident Thumb-1 address (`N0`/`N1`/`.text.pinned`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Vfp32(pub u32);

impl Vfp32 {
    pub const VIRTUAL_BIT: u32 = 0x8000_0000;

    #[inline(always)]
    pub const fn encode_paged(page_id: u16, offset: u16) -> Self {
        Self(
            Self::VIRTUAL_BIT
                | (((page_id as u32) & 0x1F_FFFF) << 10)
                | (((offset as u32) & 0x03FE) | 1),
        )
    }

    #[inline(always)]
    pub const fn from_resident(thumb_addr: u32) -> Self {
        Self((thumb_addr & !Self::VIRTUAL_BIT) | 1)
    }

    #[inline(always)]
    pub const fn is_virtual(self) -> bool {
        (self.0 & Self::VIRTUAL_BIT) != 0
    }

    #[inline(always)]
    pub const fn page_id(self) -> u16 {
        ((self.0 & !Self::VIRTUAL_BIT) >> 10) as u16
    }

    #[inline(always)]
    pub const fn offset(self) -> u16 {
        (self.0 & 0x03FE) as u16
    }
}

pub const KRX_OP_START: u32 = 0;
pub const KRX_OP_EVENT: u32 = 1;
pub const KRX_OP_RENDER: u32 = 2;
pub const KRX_OP_EXIT: u32 = 3;

pub const COLOR_CLEAR: u8 = 0;
pub const COLOR_FILL: u8 = 1;
pub const COLOR_INVERT: u8 = 2;
pub const COLOR_DARK_GRAY: u8 = 3;
pub const COLOR_LIGHT_GRAY: u8 = 4;

pub const FONT_TOMTHUMB: u8 = 0;
pub const FONT_MUMATRIX: u8 = 1;

pub const ALIGN_LEFT: i16 = 0;
pub const ALIGN_CENTER: i16 = 1;
pub const ALIGN_RIGHT: i16 = 2;

pub const KRX_EV_NONE: u8 = 0;
pub const KRX_EV_KEY: u8 = 1;
pub const KRX_EV_ENCODER: u8 = 2;
pub const KRX_EV_TICK: u8 = 3;
pub const KRX_EV_BUS: u8 = 4;
pub const KRX_EV_USB: u8 = 5;
pub const KRX_EV_POWER: u8 = 6;
pub const KRX_EV_MODAL: u8 = 7;
pub const KRX_EV_IPC: u8 = 8;
pub const KRX_EV_CHAR: u8 = 9;
pub const KRX_IPC_ACTION_FLAG: u8 = 0xAC;

/// Low byte of `Topic::RADIO` (`1 << 1`).
pub const KRX_BUS_TOPIC_RADIO: u8 = 1 << 1;

pub const MODAL_RESULT_DISMISSED: u8 = 0;
pub const MODAL_RESULT_CONFIRMED: u8 = 1;
pub const MODAL_RESULT_TEXT_DONE: u8 = 2;
pub const MODAL_RESULT_SHEET_SELECTED: u8 = 3;
pub const MODAL_RESULT_CANCELED: u8 = 4;
pub const MODAL_RESULT_NUMBER_DONE: u8 = 5;

pub const KRX_LEAF_KIND_DONE: u8 = 0;
pub const KRX_LEAF_KIND_CALL_LEAF: u8 = 1;
pub const KRX_LEAF_KIND_YIELD: u8 = 2;
pub const KRX_LEAF_KIND_ERROR: u8 = 3;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxLeafContinuation {
    pub kind: u8,
    pub target_or_code: u8,
    pub reserved: u16,
    pub payload: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxLeafContext {
    pub leaf_id: u8,
    pub flags: u8,
    pub reserved: u16,
    pub arg: u32,
    pub continuation: KrxLeafContinuation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxEvent {
    pub kind: u8,
    pub key: u8,
    pub flags: u8,
    pub reserved: u8,
    pub payload: u32,
}

impl KrxEvent {
    #[inline(always)]
    pub const fn is_key(&self) -> bool {
        self.kind == KRX_EV_KEY
    }

    #[inline(always)]
    pub const fn is_encoder(&self) -> bool {
        self.kind == KRX_EV_ENCODER
    }

    #[inline(always)]
    pub const fn is_tick(&self) -> bool {
        self.kind == KRX_EV_TICK
    }

    #[inline(always)]
    pub const fn is_bus(&self) -> bool {
        self.kind == KRX_EV_BUS
    }

    #[inline(always)]
    pub const fn is_radio_bus(&self) -> bool {
        self.kind == KRX_EV_BUS && self.flags == KRX_BUS_TOPIC_RADIO
    }

    #[inline(always)]
    pub const fn is_usb(&self) -> bool {
        self.kind == KRX_EV_USB
    }

    #[inline(always)]
    pub const fn is_power(&self) -> bool {
        self.kind == KRX_EV_POWER
    }

    #[inline(always)]
    pub const fn is_modal(&self) -> bool {
        self.kind == KRX_EV_MODAL
    }

    #[inline(always)]
    pub const fn is_ipc(&self) -> bool {
        self.kind == KRX_EV_IPC
    }

    #[inline(always)]
    pub const fn is_char(&self) -> bool {
        self.kind == KRX_EV_CHAR
    }

    #[inline(always)]
    pub const fn char_value(&self) -> Option<char> {
        if self.kind == KRX_EV_CHAR {
            char::from_u32(self.payload)
        } else {
            None
        }
    }
}

// ── Single-Entry System Call Table ───────────────────────────────────────────

/// Unified AAPCS-Thumb system call entry point (`r0..r3 -> r0` on Cortex-M0+).
pub type KernCallFn = unsafe extern "C" fn(op: u32, a0: usize, a1: usize, a2: usize) -> usize;

/// Standard native KRX application entry point signature.
pub type KrxNativeEntryFn =
    unsafe extern "C" fn(op: u32, api: *const KrxApiTable, arg: *const ()) -> u32;

/// Compact 16-byte ($2^4$ on ARM32) KRX API handle passed in `r1` to `KrxNativeEntryFn`.
#[repr(C)]
pub struct KrxApiTable {
    pub abi_version: u32,
    pub table_size: u16,
    pub _pad0: u16,
    pub granted_caps: u32,
    pub call: KernCallFn,
}

unsafe impl Sync for KrxApiTable {}
unsafe impl Send for KrxApiTable {}

/// Bitflags in `KrxModalReq::o_len` for `kind == 2` (text / passcode prompt).
pub const TEXT_FLAG_DIGITS_ONLY: u8 = 1 << 0;
pub const TEXT_FLAG_PASSCODE: u8 = 1 << 1;
pub const TEXT_FLAG_EXPOSE_LEN: u8 = 1 << 2;

/// Bitflags packed into `Op::SysSec` (`STATUS` return value and `SET_OPTS` / `SET` options byte).
pub const SEC_FLAG_IS_SET: u32 = 1 << 0;
pub const SEC_FLAG_EXPOSE_LEN: u32 = 1 << 1;
pub const SEC_FLAG_STEALTH: u32 = 1 << 2;
pub const SEC_FLAG_DIGITS_ONLY: u32 = 1 << 3;
pub const SEC_FLAG_AVAILABLE: u32 = 1 << 4;

impl KrxApiTable {
    /// Constructs a live `KrxApiTable` bound to `call` with the specified `granted_caps`.
    #[inline(always)]
    pub const fn with_call(granted_caps: u32, call: KernCallFn) -> Self {
        Self {
            abi_version: KRX_ABI_VERSION,
            table_size: core::mem::size_of::<Self>() as u16,
            _pad0: 0,
            granted_caps,
            call,
        }
    }

    /// Constructs a safe no-op stub table for host unit tests and dry runs.
    pub const fn safe_stub(granted_caps: u32) -> Self {
        Self::with_call(granted_caps, stub_kern_call)
    }

    /// Invokes a typed `Op` through this table's single `kern_call` entry point.
    #[inline(always)]
    pub unsafe fn invoke(&self, op: Op, a0: usize, a1: usize, a2: usize) -> usize {
        unsafe { (self.call)(op.u32_id(), a0, a1, a2) }
    }

    #[inline(always)]
    pub fn call_op(&self, op: Op, a0: usize, a1: usize, a2: usize) -> usize {
        unsafe { (self.call)(op.u32_id(), a0, a1, a2) }
    }

    /// Invokes `op` and decodes the canonical ABI v5 `Status` return (`>= 0` Ok, `< 0` Err).
    #[inline(always)]
    pub fn call_result(
        &self,
        op: Op,
        a0: usize,
        a1: usize,
        a2: usize,
    ) -> Result<usize, crate::Status> {
        crate::Status::from_raw(self.call_op(op, a0, a1, a2))
    }

    #[inline(always)]
    pub fn prop_get32(&self, id: u8) -> u32 {
        self.call_op(
            Op::SysProp,
            (id as usize) | ((crate::sub::sys_prop::GET as usize) << 8),
            0,
            0,
        ) as u32
    }

    #[inline(always)]
    pub fn prop_get(&self, id: u8) -> u8 {
        self.prop_get32(id) as u8
    }

    #[inline(always)]
    pub fn prop_set32(&self, id: u8, val: u32) -> usize {
        self.call_op(
            Op::SysProp,
            (id as usize) | ((crate::sub::sys_prop::SET as usize) << 8),
            val as usize,
            0,
        )
    }

    #[inline(always)]
    pub fn prop_set(&self, id: u8, val: u8) -> bool {
        self.prop_set32(id, val as u32) == 0
    }

    #[inline(always)]
    pub fn pref_set(&self, id: u8, val: u8) -> bool {
        self.call_op(
            Op::SysProp,
            (id as usize) | ((crate::sub::sys_prop::PREF as usize) << 8),
            val as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn flush(&self) -> bool {
        self.call_op(Op::SysQuery, crate::sub::sys_query::FLUSH as usize, 0, 0) == 0
    }

    #[inline(always)]
    pub fn reset_all_prefs(&self) -> bool {
        self.call_op(Op::SysQuery, crate::sub::sys_query::RESET as usize, 0, 0) == 0
    }

    #[inline(always)]
    pub fn sec_status(&self) -> u32 {
        self.call_op(Op::SysSec, crate::sub::sys_sec::STATUS as usize, 0, 0) as u32
    }

    #[inline(always)]
    pub fn sec_set_opts(&self, flags: u8, max_tries: u8) -> bool {
        let arg = (flags as usize) | ((max_tries as usize) << 8);
        self.call_op(Op::SysSec, crate::sub::sys_sec::SET_OPTS as usize, arg, 0) == 0
    }

    #[inline(always)]
    pub fn sec_verify(&self, pin: &[u8]) -> u8 {
        self.call_op(
            Op::SysSec,
            crate::sub::sys_sec::VERIFY as usize,
            pin.as_ptr() as usize,
            pin.len(),
        ) as u8
    }

    #[inline(always)]
    pub fn sec_set_passcode(&self, pin: &[u8], flags: u8, max_tries: u8) -> bool {
        let meta = (pin.len() & 0xFF) | ((flags as usize) << 16) | ((max_tries as usize) << 24);
        self.call_op(
            Op::SysSec,
            crate::sub::sys_sec::SET as usize,
            pin.as_ptr() as usize,
            meta,
        ) == 0
    }

    #[inline(always)]
    pub fn clear(&self) {
        let _ = self.call_op(Op::GfxDraw, crate::sub::gfx_draw::CLEAR as usize, 0, 0);
    }

    #[inline(always)]
    pub fn framebuffer_ptr(&self) -> *mut u8 {
        self.call_op(Op::GfxDraw, crate::sub::gfx_draw::FB as usize, 0, 0) as *mut u8
    }

    #[inline(always)]
    pub fn commit(&self) {
        let _ = self.call_op(Op::GfxDraw, crate::sub::gfx_draw::COMMIT as usize, 0, 0);
    }

    /// Userland dotted horizontal rule (one pixel every `step` columns) written straight into
    /// the framebuffer. 0 B resident kernel cost.
    pub fn draw_dotted_h(&self, x0: i16, x1: i16, y: i16, step: u8, color: u8) {
        let fb = self.framebuffer_ptr();
        if fb.is_null() || !(0..64).contains(&y) {
            return;
        }
        let bit = 1u8 << (y & 7);
        let (set, clr) = if color == COLOR_CLEAR { (0, bit) } else { (bit, 0) };
        // SAFETY: page row base for `0 <= y < 64`; columns clamped to `0..128` below.
        let row = unsafe { fb.add(((y >> 3) as usize) << 7) };
        let mut x = x0.max(0) as usize;
        let end = x1.min(127);
        while x as i16 <= end {
            unsafe { *row.add(x) = (*row.add(x) & !clr) | set };
            x += step.max(1) as usize;
        }
    }

    /// Userland Bayer 4x4 ordered-dither fill (`progress` 0..=16) rendered directly into the
    /// page-major `128x64` framebuffer. Lives in the SDK (inlined into the calling package)
    /// so the resident kernel carries 0 B for it.
    #[inline(never)]
    pub fn fill_rect_dither(&self, x: i16, y: i16, w: i16, h: i16, progress: u8) {
        const BAYER: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + w).min(128), (y + h).min(64));
        if progress == 0 || x0 >= x1 || y0 >= y1 {
            return;
        }
        let mut masks = [0u8; 4];
        for (c, m) in masks.iter_mut().enumerate() {
            let mut nib = 0u8;
            for r in 0..4 {
                nib |= ((BAYER[(r << 2) + c] < progress) as u8) << r;
            }
            *m = nib | (nib << 4);
        }
        let fb = self.framebuffer_ptr();
        if fb.is_null() {
            return;
        }
        for page in (y0 >> 3)..=((y1 - 1) >> 3) {
            let top = (y0 - (page << 3)).max(0);
            let bot = (y1 - (page << 3)).min(8);
            let y_mask = (0xFFu8 >> (8 - bot)) & (0xFFu8 << top);
            for col in x0..x1 {
                // SAFETY: `page < 8`, `col < 128`; `fb` is the live 1 KiB kernel framebuffer.
                unsafe { *fb.add(((page as usize) << 7) + col as usize) |= masks[(col & 3) as usize] & y_mask };
            }
        }
    }

    /// Userland horizontal framebuffer shift (slide transitions). Positive `dx` moves content
    /// right; vacated columns are filled with `fill`. 0 B resident kernel cost.
    pub fn scroll_x(&self, dx: i8, fill: u8) {
        let shift = (dx.unsigned_abs() as usize).min(128);
        let fb = self.framebuffer_ptr();
        if shift == 0 || fb.is_null() {
            return;
        }
        // Plain volatile byte loops: no `memmove`/`memset` pulled into the package image.
        for page in 0..8usize {
            // SAFETY: indices stay within one 128 B page row of the live kernel framebuffer.
            unsafe {
                let row = fb.add(page << 7);
                for i in 0..128usize {
                    let (dst, src) = if dx > 0 { (127 - i, (127 - i).wrapping_sub(shift)) } else { (i, i + shift) };
                    let v = if src < 128 { row.add(src).read_volatile() } else { fill };
                    row.add(dst).write_volatile(v);
                }
            }
        }
    }

    #[inline(always)]
    pub fn fill_rect(&self, x: i16, y: i16, w: u8, h: u8, color: u8) {
        let sub_color = (crate::sub::gfx_draw::FILL_RECT as usize) | ((color as usize) << 8);
        let wh = (w as usize) | ((h as usize) << 16);
        let _ = self.call_op(Op::GfxDraw, sub_color, pack_xy(x, y), wh);
    }

    #[inline(always)]
    pub fn draw_rect(&self, x: i16, y: i16, w: u8, h: u8, color: u8) {
        let sub_color = (crate::sub::gfx_draw::RECT as usize) | ((color as usize) << 8);
        let wh = (w as usize) | ((h as usize) << 16);
        let _ = self.call_op(Op::GfxDraw, sub_color, pack_xy(x, y), wh);
    }

    #[inline(always)]
    pub fn draw_icon(&self, x: i16, y: i16, icon_id: u8, color: u8) {
        let sub_color = (crate::sub::gfx_draw::ICON as usize) | ((color as usize) << 8);
        let _ = self.call_op(Op::GfxDraw, sub_color, pack_xy(x, y), icon_id as usize);
    }

    #[inline(always)]
    pub fn draw_text(&self, x: i16, y: i16, text: &[u8], font: u8, color: u8, align: i16) {
        let req = KrxTextReq {
            text: text.as_ptr(),
            x,
            y,
            len: text.len() as u16,
            arg: align,
            font,
            color,
            flags: 0,
            _pad: 0,
        };
        let _ = self.call_op(Op::GfxText, &raw const req as usize, 0, 0);
    }

    #[inline(always)]
    pub fn ticks_ms(&self) -> u32 {
        self.prop_get32(crate::prop::TICKS_MS)
    }

    #[inline(always)]
    pub fn serial_write(&self, bytes: &[u8]) -> usize {
        self.call_op(
            Op::IoSerial,
            crate::sub::io_serial::WRITE as usize,
            bytes.as_ptr() as usize,
            bytes.len(),
        )
    }

    #[inline(always)]
    pub fn draw_menu_item(&self, y: i16, title: &[u8], value: &[u8], icon_id: u8, flags: u8) {
        let desc = KrxWidget {
            p0: title.as_ptr(),
            p1: value.as_ptr(),
            x: 2,
            y,
            len0: title.len() as u16,
            len1: value.len() as u16,
            extra: 0,
            w: 120,
            h: 13,
            a: flags,
            b: icon_id,
            _pad: [0; 2],
        };
        let _ = self.call_op(
            Op::UiWidget,
            KRX_WIDGET_MENU_ITEM as usize,
            &raw const desc as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn clear_corners(&self, x: i16, y: i16, w: u8, h: u8) {
        let wh = (w as usize) | ((h as usize) << 16);
        let _ = self.call_op(
            Op::GfxDraw,
            crate::sub::gfx_draw::CLR_CORNER as usize,
            pack_xy(x, y),
            wh,
        );
    }

    #[inline(always)]
    pub fn measure_text(&self, text: &[u8], font: u8) -> i16 {
        let req = KrxTextReq {
            text: text.as_ptr(),
            x: 0,
            y: 0,
            len: text.len() as u16,
            arg: 0,
            font,
            color: COLOR_FILL,
            flags: KRX_TEXT_MEASURE,
            _pad: 0,
        };
        self.call_op(Op::GfxText, &raw const req as usize, 0, 0) as u16 as i16
    }

    #[inline(always)]
    pub fn udivmod(&self, n: u32, d: u32) -> u32 {
        self.call_op(Op::SysDiv, n as usize, d as usize, 0) as u32
    }

    #[inline(always)]
    pub fn udivmod_rem(&self, n: u32, d: u32, rem: &mut u32) -> u32 {
        self.call_op(Op::SysDiv, n as usize, d as usize, rem as *mut u32 as usize) as u32
    }

    pub fn draw_scrollbar(&self, x: i16, y: i16, h: u8, scroll: u16, total: u16, visible: u16) {
        if total == 0 || visible == 0 || total <= visible || h < 4 {
            return;
        }
        self.fill_rect(x + 1, y, 1, h, COLOR_FILL);
        let raw_th = self.udivmod(
            (h as u32) * (visible as u32) + ((total as u32) >> 1),
            total as u32,
        );
        let th = if raw_th < 4 {
            4u8
        } else if raw_th > h as u32 {
            h
        } else {
            raw_th as u8
        };
        let max_off = (total - visible) as u32;
        let travel = (h - th) as u32;
        let pos = (scroll as u32).min(max_off);
        let ty = if pos >= max_off {
            travel
        } else {
            self.udivmod(pos * travel + (max_off >> 1), max_off)
        };
        self.fill_rect(x, y + ty as i16, 3, th, COLOR_FILL);
    }

    #[inline(always)]
    pub fn show_toast(&self, msg: &[u8], duration_ms: u16) {
        let len_dur = (msg.len() & 0xFF) | ((duration_ms as usize) << 16);
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::TOAST as usize,
            msg.as_ptr() as usize,
            len_dur,
        );
    }

    #[inline(always)]
    pub fn show_confirm(
        &self,
        tag: u8,
        title: &[u8],
        msg: &[u8],
        ok: &[u8],
        cancel: &[u8],
        hold_ms: u16,
    ) {
        let req = KrxModalReq {
            title: title.as_ptr(),
            msg: msg.as_ptr(),
            ok: ok.as_ptr(),
            cancel: cancel.as_ptr(),
            kind: 1,
            tag,
            max_len: 0,
            t_len: title.len() as u8,
            m_len: msg.len() as u8,
            o_len: ok.len() as u8,
            c_len: cancel.len() as u8,
            _pad: 0,
        };
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::SHOW as usize,
            &raw const req as usize,
            0,
        );
        if hold_ms > 0 {
            let _ = self.prop_set32(crate::prop::MODAL_HOLD_MS, hold_ms as u32);
        }
    }

    #[inline(always)]
    pub fn show_sheet(
        &self,
        tag: u8,
        title: &[u8],
        packed_opts: &[u8],
        selected: u8,
        show_radio: bool,
    ) {
        let len = packed_opts.len();
        let req = KrxModalReq {
            title: title.as_ptr(),
            msg: packed_opts.as_ptr(),
            ok: core::ptr::null(),
            cancel: core::ptr::null(),
            tag,
            kind: 3,
            t_len: title.len().min(255) as u8,
            m_len: (len & 0xFF) as u8,
            o_len: ((len >> 8) & 0xFF) as u8,
            c_len: u8::from(show_radio),
            max_len: selected,
            _pad: 0,
        };
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::SHOW as usize,
            &raw const req as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn prompt_text(&self, tag: u8, title: &[u8], initial: &[u8], max_len: u8) {
        self.prompt_text_flags(tag, title, initial, max_len, 0);
    }

    #[inline(always)]
    pub fn prompt_text_flags(&self, tag: u8, title: &[u8], initial: &[u8], max_len: u8, flags: u8) {
        let req = KrxModalReq {
            title: title.as_ptr(),
            msg: initial.as_ptr(),
            ok: core::ptr::null(),
            cancel: core::ptr::null(),
            tag,
            kind: 2,
            t_len: title.len().min(255) as u8,
            m_len: initial.len().min(255) as u8,
            o_len: flags,
            c_len: 0,
            max_len,
            _pad: 0,
        };
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::SHOW as usize,
            &raw const req as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn prompt_number(
        &self,
        tag: u8,
        title: &[u8],
        unit: &[u8],
        value: i32,
        min: i32,
        max: i32,
        step: i32,
        decimals: u8,
    ) {
        let req = KrxNumReq {
            title: title.as_ptr(),
            unit: unit.as_ptr(),
            value,
            min,
            max,
            step,
            tag,
            decimals,
            title_len: title.len().min(255) as u8,
            unit_len: unit.len().min(255) as u8,
            _pad: [0; 4],
        };
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::PROMPT_NUM as usize,
            &raw const req as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn get_modal_text(&self, out: &mut [u8]) -> usize {
        self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::GET_TEXT as usize,
            out.as_mut_ptr() as usize,
            out.len().min(255),
        )
    }

    #[inline(always)]
    pub fn draw_bitmap(&self, x: i16, y: i16, w: u8, h: u8, bits: &[u8]) {
        self.draw_bitmap_color(x, y, w, h, bits, COLOR_FILL);
    }

    /// 1-bit MSB-first row bitmap drawn in an explicit color (`COLOR_CLEAR` for inverted rows).
    pub fn draw_bitmap_color(&self, x: i16, y: i16, w: u8, h: u8, bits: &[u8], color: u8) {
        let req_bytes = (((w as usize) + 7) >> 3) * (h as usize);
        if bits.len() < req_bytes || req_bytes == 0 {
            return;
        }
        let a0 = (crate::sub::gfx_draw::BITMAP as usize)
            | ((color as usize) << 8)
            | ((w as usize) << 16)
            | ((h as usize) << 24);
        let _ = self.call_op(Op::GfxDraw, a0, pack_xy(x, y), bits.as_ptr() as usize);
    }

    pub fn draw_tag_badge(&self, x: i16, y: i16, text: &[u8], filled: bool) {
        if text.is_empty() {
            return;
        }
        let tw = (self.measure_text(text, FONT_TOMTHUMB) + 4).max(6) as u8;
        if filled {
            self.fill_rect(x, y, tw, 7, COLOR_FILL);
            self.draw_text(x + 2, y + 6, text, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        } else {
            self.draw_rect(x, y, tw, 7, COLOR_FILL);
            self.draw_text(x + 2, y + 6, text, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
    }

    pub fn draw_key_badge(&self, x: i16, y: i16, key_s: &[u8], lbl: &[u8]) {
        if key_s.is_empty() {
            return;
        }
        let kw = (self.measure_text(key_s, FONT_TOMTHUMB) + 4).max(5) as u8;
        self.fill_rect(x, y, kw, 7, COLOR_FILL);
        self.draw_text(x + 2, y + 5, key_s, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
        if !lbl.is_empty() {
            self.draw_text(
                x + kw as i16 + 2,
                y + 5,
                lbl,
                FONT_TOMTHUMB,
                COLOR_FILL,
                ALIGN_LEFT,
            );
        }
    }

    pub fn draw_progress_bar(&self, x: i16, y: i16, w: u8, h: u8, pct: u8, border: bool) {
        if w < 4 || h < 2 {
            return;
        }
        let p = pct.min(100) as u32;
        self.fill_rect(x, y, w, h, COLOR_CLEAR);
        if border {
            self.draw_rect(x, y, w, h, COLOR_FILL);
            if h >= 5 {
                self.clear_corners(x, y, w, h);
            }
        }
        let inset = if border { 2u8 } else { 0u8 };
        let max_fw = w.saturating_sub(inset * 2);
        let fh = h.saturating_sub(inset * 2).max(1);
        let fw = self.udivmod((max_fw as u32) * p, 100) as u8;
        if fw > 0 {
            self.fill_rect(x + inset as i16, y + inset as i16, fw, fh, COLOR_FILL);
        }
    }

    pub fn draw_capsule_button(&self, x: i16, y: i16, w: u8, h: u8, text: &[u8], filled: bool) {
        if w < 4 || h < 5 {
            return;
        }
        if filled {
            self.fill_rect(x, y, w, h, COLOR_FILL);
        } else {
            self.fill_rect(x, y, w, h, COLOR_CLEAR);
            self.draw_rect(x, y, w, h, COLOR_FILL);
        }
        self.clear_corners(x, y, w, h);
        if !text.is_empty() {
            let col = if filled { COLOR_CLEAR } else { COLOR_FILL };
            self.draw_text(
                x + (w >> 1) as i16,
                y + h as i16 - 2,
                text,
                FONT_TOMTHUMB,
                col,
                ALIGN_CENTER,
            );
        }
    }

    /// Line primitive: axis-aligned spans use one `FILL_RECT` syscall (inlined); diagonals run
    /// a single out-of-line userland Bresenham into the framebuffer (0 B resident kernel cost).
    #[inline(always)]
    pub fn draw_line(&self, x0: i16, y0: i16, x1: i16, y1: i16, color: u8) {
        if y0 == y1 || x0 == x1 {
            let (sx, sy) = (x0.min(x1), y0.min(y1));
            let w = (x0.max(x1) - sx + 1) as u8;
            let h = (y0.max(y1) - sy + 1) as u8;
            self.fill_rect(sx, sy, w, h, color);
        } else {
            self.draw_line_diag(x0, y0, x1, y1, color);
        }
    }

    #[inline(never)]
    fn draw_line_diag(&self, mut x0: i16, mut y0: i16, x1: i16, y1: i16, color: u8) {
        let fb = self.framebuffer_ptr();
        if fb.is_null() {
            return;
        }
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            if (0..128).contains(&x0) && (0..64).contains(&y0) {
                // SAFETY: bounds-checked page-major offset into the live 1 KiB framebuffer.
                let cell = unsafe { &mut *fb.add((((y0 >> 3) as usize) << 7) + x0 as usize) };
                let bit = 1u8 << (y0 & 7);
                *cell = match color {
                    COLOR_CLEAR => *cell & !bit,
                    COLOR_INVERT => *cell ^ bit,
                    _ => *cell | bit,
                };
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = err << 1;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    #[inline(always)]
    pub fn play_beep(&self, beep_type: u8) {
        let _ = self.call_op(
            Op::Aud,
            (crate::sub::aud::TONE as usize) | ((beep_type as usize) << 8),
            0xFFFF,
            0,
        );
    }

    #[inline(always)]
    pub fn battery_mv(&self) -> u16 {
        self.prop_get32(crate::prop::BATT_MV) as u16
    }

    #[inline(always)]
    pub fn battery_pct(&self) -> u8 {
        self.prop_get(crate::prop::BATT_PCT)
    }

    #[inline(always)]
    pub fn mcu_temp_deci_c(&self) -> i16 {
        self.prop_get32(crate::prop::MCU_TEMP) as u16 as i16
    }

    #[inline(always)]
    pub fn reboot(&self, mode: u8) {
        let _ = self.call_op(
            Op::SysCtl,
            crate::sub::sys_ctl::REBOOT as usize,
            mode as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn stack_free(&self) -> u32 {
        self.prop_get32(crate::prop::STACK_FREE)
    }

    #[inline(always)]
    pub fn cpu_hz(&self) -> u32 {
        self.prop_get32(crate::prop::CPU_HZ)
    }

    #[inline(always)]
    pub fn sys_info(&self, out: &mut KrxSysInfo) -> bool {
        self.call_op(
            Op::SysQuery,
            crate::sub::sys_query::INFO as usize,
            out as *mut KrxSysInfo as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn usb_attach(&self, ext: &KrxUsbExt) -> bool {
        self.call_op(
            Op::IoSerial,
            crate::sub::io_serial::USB_ATTACH as usize,
            ext as *const KrxUsbExt as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn usb_detach(&self) {
        let _ = self.call_op(
            Op::IoSerial,
            crate::sub::io_serial::USB_ATTACH as usize,
            0,
            0,
        );
    }

    #[inline(always)]
    pub fn usb_poll_setup(&self, out: &mut [u8; 8]) -> bool {
        self.call_op(
            Op::IoSerial,
            crate::sub::io_serial::USB_SETUP as usize,
            out.as_mut_ptr() as usize,
            8,
        ) != 0
    }

    #[inline(always)]
    pub fn usb_ep0_reply(&self, data: *const u8, len: usize) {
        let _ = self.call_op(
            Op::IoSerial,
            crate::sub::io_serial::USB_EP0_TX as usize,
            data as usize,
            len,
        );
    }

    #[inline(always)]
    pub fn usb_ep_io(&self, ep: u8, is_tx: bool, buf: *mut u8, len: usize) -> usize {
        let a0 = (crate::sub::io_serial::USB_EP_IO as usize)
            | (((ep & 7) as usize) << 8)
            | ((is_tx as usize) << 12);
        self.call_op(Op::IoSerial, a0, buf as usize, len)
    }

    #[inline(always)]
    pub fn set_status_bar(&self, sb: &KrxStatusBar) {
        let _ = self.call_op(
            Op::UiModal,
            crate::sub::ui_modal::SET_BAR as usize,
            sb as *const KrxStatusBar as usize,
            0,
        );
    }

    #[inline(always)]
    pub fn set_status_title(&self, title: &[u8]) {
        let mut sb = KrxStatusBar::empty();
        sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
        let n = title.len().min(sb.title.len());
        let mut i = 0usize;
        while i < n {
            unsafe { *sb.title.get_unchecked_mut(i) = *title.get_unchecked(i) };
            i += 1;
        }
        self.set_status_bar(&sb);
    }

    #[inline(always)]
    pub fn list_dir(&self, path: &[u8], out: &mut [KrxDirEntry]) -> usize {
        self.list_dir_page(path, 0, out)
    }

    /// Paginated directory listing starting at `offset` (returns number of entries written).
    #[inline(always)]
    pub fn list_dir_page(&self, path: &[u8], offset: u32, out: &mut [KrxDirEntry]) -> usize {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: out.as_mut_ptr() as *mut u8,
            offset,
            len: out.len() as u16,
            path_len: path.len() as u8,
            extra: 0,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::LIST_DIR as usize,
            &req as *const KrxFsReq as usize,
            0,
        )
    }

    /// Resumable directory listing in inode order: fills `out` with children whose inode number
    /// is `>= first_ino`. Resume with `out[n - 1].ino + 1`; a full walk is a single metadata pass.
    #[inline(always)]
    pub fn list_dir_from(&self, path: &[u8], first_ino: u16, out: &mut [KrxDirEntry]) -> usize {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: out.as_mut_ptr() as *mut u8,
            offset: first_ino as u32,
            len: out.len() as u16,
            path_len: path.len() as u8,
            extra: 2,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::LIST_DIR as usize,
            &req as *const KrxFsReq as usize,
            0,
        )
    }

    /// Return total entry count in `path` without allocating a full directory array.
    #[inline(always)]
    pub fn count_dir(&self, path: &[u8]) -> usize {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: core::ptr::null_mut(),
            offset: 0,
            len: 0,
            path_len: path.len() as u8,
            extra: 1,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::LIST_DIR as usize,
            &req as *const KrxFsReq as usize,
            0,
        )
    }

    #[inline(always)]
    pub fn read_file(&self, path: &[u8], out: &mut [u8]) -> usize {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: out.as_mut_ptr(),
            offset: 0,
            len: out.len() as u16,
            path_len: path.len() as u8,
            extra: 0,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::FILE_AT as usize,
            &req as *const KrxFsReq as usize,
            0,
        )
    }

    #[inline(always)]
    pub fn remove_file(&self, path: &[u8]) -> bool {
        self.call_op(
            Op::FsMeta,
            crate::sub::fs_meta::REMOVE as usize,
            path.as_ptr() as usize,
            path.len(),
        ) == 0
    }

    #[inline(always)]
    pub fn battery_ma(&self) -> u16 {
        self.prop_get32(crate::prop::BATT_MA) as u16
    }

    #[inline(always)]
    pub fn is_charging(&self) -> bool {
        self.prop_get32(crate::prop::CHARGING) != 0
    }

    #[inline(always)]
    pub fn crc32(&self, data: &[u8]) -> u32 {
        self.call_op(
            Op::SysQuery,
            crate::sub::sys_query::CRC32 as usize,
            data.as_ptr() as usize,
            data.len(),
        ) as u32
    }

    #[inline(always)]
    pub fn reload_config(&self) -> bool {
        self.call_op(Op::SysQuery, crate::sub::sys_query::RELOAD as usize, 0, 0) == 0
    }

    #[inline(always)]
    pub fn write_file(&self, path: &[u8], data: &[u8]) -> bool {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: data.as_ptr() as *mut u8,
            offset: 0,
            len: data.len() as u16,
            path_len: path.len() as u8,
            extra: 0,
        };
        self.call_op(
            Op::FsWrite,
            crate::sub::fs_write::FILE as usize,
            &req as *const KrxFsReq as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn append_file(&self, path: &[u8], data: &[u8]) -> bool {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: data.as_ptr() as *mut u8,
            offset: 0,
            len: data.len() as u16,
            path_len: path.len() as u8,
            extra: 0,
        };
        self.call_op(
            Op::FsWrite,
            crate::sub::fs_write::APPEND as usize,
            &req as *const KrxFsReq as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn read_file_at(&self, path: &[u8], offset: u32, out: &mut [u8]) -> usize {
        let req = KrxFsReq {
            path: path.as_ptr(),
            buf: out.as_mut_ptr(),
            offset,
            len: out.len() as u16,
            path_len: path.len() as u8,
            extra: 0,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::FILE_AT as usize,
            &req as *const KrxFsReq as usize,
            0,
        )
    }

    /// Read a file by the inode number reported in [`KrxDirEntry::ino`] (no path resolution).
    #[inline(always)]
    pub fn read_ino_at(&self, ino: u16, offset: u32, out: &mut [u8]) -> usize {
        let req = KrxFsReq {
            path: core::ptr::null(),
            buf: out.as_mut_ptr(),
            offset,
            len: out.len() as u16,
            path_len: 0,
            extra: 0,
        };
        self.call_op(
            Op::FsRead,
            crate::sub::fs_read::FILE_INO_AT as usize,
            &req as *const KrxFsReq as usize,
            ino as usize,
        )
    }

    #[inline(always)]
    pub fn call_leaf(&self, leaf_id: u8, arg: u32) -> u32 {
        self.call_op(
            Op::ProcExec,
            (crate::sub::proc_exec::LEAF as usize) | ((leaf_id as usize) << 8),
            arg as usize,
            0,
        ) as u32
    }

    #[inline(always)]
    pub fn launch_pkg(&self, path: &[u8]) -> bool {
        self.launch_pkg_arg(path, 0)
    }

    #[inline(always)]
    pub fn launch_pkg_arg(&self, path: &[u8], start_arg: usize) -> bool {
        let a0 = (crate::sub::proc_ctl::LAUNCH_PKG as usize) | ((path.len().min(31)) << 8);
        self.call_op(Op::ProcCtl, a0, path.as_ptr() as usize, start_arg) == 0
    }

    #[inline(always)]
    pub fn self_pid(&self) -> u8 {
        self.prop_get(crate::prop::SELF_PID)
    }

    #[inline(always)]
    pub fn proc_count(&self) -> u8 {
        self.prop_get(crate::prop::PROC_COUNT)
    }

    #[inline(always)]
    pub fn proc_info(&self, index: u8, out: &mut KrxProcInfo) -> bool {
        let a0 = (crate::sub::proc_ctl::INFO as usize) | ((index as usize) << 8);
        self.call_op(Op::ProcCtl, a0, out as *mut KrxProcInfo as usize, 0) == 0
    }

    /// Register a Thumb-1 handler for a canonical Farad kernel hook (`abi::hook::*`) or
    /// inter-module service interface on the unified `ServiceRegistry`.
    #[inline(always)]
    pub fn register_hook(&self, hook_id: u16, version: u16, handler: KrxNativeEntryFn) -> bool {
        let a0 = (crate::sub::proc_ctl::SVC_REG as usize) | ((hook_id as usize) << 8);
        self.call_op(Op::ProcCtl, a0, version as usize, handler as usize) == 0
    }

    /// Call service `iface` (`ServiceRegistry` provider) with `(op, param)`.
    ///
    /// Runs the provider's registered handler synchronously under its own GOT and caps.
    /// Returns `None` when no provider is installed, so calls into optional services
    /// (e.g. `notifyd.dmn`) degrade to a no-op without any resident kernel code.
    #[inline(always)]
    pub fn call_service(&self, iface: u16, op: u32, param: *const ()) -> Option<u32> {
        let a0 = (crate::sub::proc_ctl::SVC_RES as usize) | ((iface as usize) << 8);
        let r = self.call_op(Op::ProcCtl, a0, op as usize, param as usize);
        if r == usize::MAX { None } else { Some(r as u32) }
    }

    /// Unregister a kernel hook / service interface previously published with [`Self::register_hook`].
    #[inline(always)]
    pub fn release_hook(&self, hook_id: u16) -> bool {
        let a0 = (crate::sub::proc_ctl::SVC_REL as usize) | ((hook_id as usize) << 8);
        self.call_op(Op::ProcCtl, a0, 0, 0) == 0
    }

    /// Checkpoint compact app/daemon state into two-tier zero-wear swap (`Op::ProcCtl(SWAP_PUT)`).
    /// Keyed by `slot_key` (`0..=127`). Uses Tier-1 RAM first (0 flash wear), spilling to
    /// CRC-32 deduplicated Tier-2 `/sys/swap/` only when needed.
    #[inline(always)]
    pub fn swap_put(&self, slot_key: u8, data: &[u8]) -> bool {
        let a0 = (crate::sub::proc_ctl::SWAP_PUT as usize) | (((slot_key & 0x7F) as usize) << 8);
        self.call_op(Op::ProcCtl, a0, data.as_ptr() as usize, data.len()) == 0
    }

    /// Restore a previously checkpointed state from two-tier swap (`Op::ProcCtl(SWAP_GET)`).
    /// Returns restored byte length (`0` if no live checkpoint exists).
    #[inline(always)]
    pub fn swap_get(&self, slot_key: u8, out: &mut [u8]) -> usize {
        let a0 = (crate::sub::proc_ctl::SWAP_GET as usize) | (((slot_key & 0x7F) as usize) << 8);
        let r = self.call_op(Op::ProcCtl, a0, out.as_mut_ptr() as usize, out.len());
        if r == usize::MAX || (r as isize) < 0 { 0 } else { r }
    }

    #[inline(always)]
    pub fn ipc_send(&self, msg: &KrxIpcMessage) -> bool {
        self.call_op(
            Op::Ipc,
            crate::sub::ipc::SEND as usize,
            msg as *const KrxIpcMessage as usize,
            0,
        ) == 0
    }

    #[inline(always)]
    pub fn ipc_recv(&self, out: &mut KrxIpcMessage) -> bool {
        self.call_op(
            Op::Ipc,
            crate::sub::ipc::RECV as usize,
            out as *mut KrxIpcMessage as usize,
            0,
        ) == 0
    }

    /// Stage up to `192 B` in the volatile SRAM inter-app handoff mailbox (0 flash wear).
    #[inline(always)]
    pub fn ipc_handoff_put(&self, kind: u8, data: &[u8]) -> bool {
        let a0 = (crate::sub::ipc::HANDOFF_PUT as usize) | ((kind as usize) << 8);
        self.call_op(Op::Ipc, a0, data.as_ptr() as usize, data.len()) == 0
    }

    /// Atomically consume a staged volatile SRAM handoff payload matching `expected_kind` (`0` = any).
    #[inline(always)]
    pub fn ipc_handoff_take(&self, expected_kind: u8, dst: &mut [u8]) -> usize {
        let a0 = (crate::sub::ipc::HANDOFF_TAKE as usize) | ((expected_kind as usize) << 8);
        self.call_op(Op::Ipc, a0, dst.as_mut_ptr() as usize, dst.len())
    }

    pub fn ipc_reply(&self, req_msg: &KrxIpcMessage, payload: &[u8]) -> bool {
        let rep = req_msg.reply_to(payload, false);
        self.ipc_send(&rep)
    }

    pub fn ipc_poll(&self, dst: &mut [u8]) -> usize {
        let mut msg = KrxIpcMessage::empty();
        if self.ipc_recv(&mut msg) {
            let n = (msg.payload_len as usize).min(dst.len());
            dst[..n].copy_from_slice(&msg.payload[..n]);
            n
        } else {
            0xFF
        }
    }

    pub fn ipc_send_str(&self, req: &KrxIpcSendReq) -> bool {
        let target_pid = if !req.target.is_null() && req.target_len > 0 {
            let slice = unsafe { core::slice::from_raw_parts(req.target, req.target_len as usize) };
            if slice == b"*" || slice == b"ALL" {
                ipc_target::BROADCAST
            } else {
                let pid = self.call_op(
                    Op::ProcCtl,
                    (crate::sub::proc_ctl::FIND as usize) | ((req.target_len as usize) << 8),
                    req.target as usize,
                    0,
                ) as u8;
                if pid == 0 {
                    return false;
                }
                pid
            }
        } else {
            ipc_target::FOREGROUND_APP
        };
        let payload = if !req.msg.is_null() && req.msg_len > 0 {
            unsafe { core::slice::from_raw_parts(req.msg, (req.msg_len as usize).min(24)) }
        } else {
            &[]
        };
        let msg = KrxIpcMessage::new(0, target_pid, ipc_msg_type::APP_DATA_TRANSFER, payload);
        self.ipc_send(&msg)
    }
}

#[inline(always)]
pub const fn pack_xy(x: i16, y: i16) -> usize {
    ((x as u16 as u32) | ((y as u16 as u32) << 16)) as usize
}

unsafe extern "C" fn stub_kern_call(op: u32, a0: usize, _a1: usize, _a2: usize) -> usize {
    match op as u8 {
        x if x == Op::SysProp.id() => {
            if ((a0 >> 8) & 0xFF) == 0 {
                match (a0 & 0xFF) as u8 {
                    crate::prop::OS_VERSION => KRX_ABI_VERSION as usize,
                    crate::prop::STACK_FREE => 1024,
                    crate::prop::CPU_HZ => 48_000_000,
                    crate::prop::BATT_MV => 4000,
                    crate::prop::MCU_TEMP => 250,
                    crate::prop::RF_RSSI => (-140i16 as i32 as u32) as usize,
                    _ => 0,
                }
            } else {
                0
            }
        }
        x if x == Op::ProcExec.id() => {
            if (a0 & 0xFF) == crate::sub::proc_exec::LEAF as usize {
                0xFFFF_FFFF
            } else {
                0
            }
        }
        x if x == Op::FsMeta.id() => usize::from(matches!(a0, 2 | 3 | 4 | 5)),
        x if x == Op::GfxDraw.id() => {
            if (a0 & 0xFF) == 5 {
                6
            } else {
                0
            }
        }
        x if x == Op::IoBus.id() => usize::from(matches!(a0, 0 | 1 | 6)),
        x if x == Op::SysQuery.id()
            || x == Op::ProcCtl.id()
            || x == Op::Ipc.id()
            || x == Op::FsWrite.id()
            || x == Op::RfTune.id()
            || x == Op::RfVfo.id()
            || x == Op::UiWidget.id() =>
        {
            1
        }
        _ => 0,
    }
}

// ── Compact Request Descriptors (Pointers-First, Zero Hidden Padding) ────────

/// `KrxTextReq::flags` bitmask constants.
pub const KRX_TEXT_MEASURE: u8 = 1 << 0;
pub const KRX_TEXT_CLIP: u8 = 1 << 1;
/// Translate `text` through the active app/OS `.lng` pack (falling back to the literal).
pub const KRX_TEXT_LOCALIZE: u8 = 1 << 2;
/// When combined with [`KRX_TEXT_LOCALIZE`], prefer the natural compact/short translation variant.
pub const KRX_TEXT_SHORT: u8 = 1 << 3;

/// Text draw / measure request (`Op::GfxText`).
/// `flags`: bit 0 = measure only, bit 1 = clip to `arg` (`max_w`), bit 2 = localize, bit 3 = short.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxTextReq {
    pub text: *const u8,
    pub x: i16,
    pub y: i16,
    pub len: u16,
    pub arg: i16,
    pub font: u8,
    pub color: u8,
    pub flags: u8,
    pub _pad: u8,
}

/// Filesystem read/write/rename/list request (`Op::FsRead`, `Op::FsWrite`, `Op::FsRename`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxFsReq {
    pub path: *const u8,
    pub buf: *mut u8,
    pub offset: u32,
    pub len: u16,
    pub path_len: u8,
    pub extra: u8,
}

/// Modal popup/confirm/text-prompt request (`Op::UiModal`, sub = 5).
/// `kind`: 0 = popup, 1 = confirm, 2 = text prompt.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxModalReq {
    pub title: *const u8,
    pub msg: *const u8,
    pub ok: *const u8,
    pub cancel: *const u8,
    pub tag: u8,
    pub kind: u8,
    pub t_len: u8,
    pub m_len: u8,
    pub o_len: u8,
    pub c_len: u8,
    pub max_len: u8,
    pub _pad: u8,
}

/// Numeric / frequency prompt request (`Op::UiModal`, sub = `PROMPT_NUM`, `32 B` aligned).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxNumReq {
    pub title: *const u8,
    pub unit: *const u8,
    pub value: i32,
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub tag: u8,
    pub decimals: u8,
    pub title_len: u8,
    pub unit_len: u8,
    pub _pad: [u8; 4],
}

/// Raw peripheral bus request (`Op::IoBus`, sub = 0 I2C / 1 SPI / 6 flash_read).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxBusReq {
    pub tx: *const u8,
    pub rx: *mut u8,
    pub addr: u32,
    pub tx_len: u16,
    pub rx_len: u16,
}

/// Name-addressed IPC send request (`Op::IpcSendStr`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxIpcSendReq {
    pub target: *const u8,
    pub msg: *const u8,
    pub target_len: u8,
    pub msg_len: u8,
    pub _pad: [u8; 2],
}

/// Frequency sweep request (`Op::RfBulk`, sub = 0).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxSweepReq {
    pub out_rssi: *mut i16,
    pub start_hz: u32,
    pub step_hz: u32,
    pub count: u16,
    pub _pad: u16,
}

// ── UI Widget & Status Bar Descriptors ───────────────────────────────────────

pub const KRX_STATUS_VISIBLE: u8 = 1 << 0;
pub const KRX_STATUS_DIVIDER: u8 = 1 << 1;
pub const KRX_STATUS_HAS_SIGNAL: u8 = 1 << 2;
pub const KRX_STATUS_CUSTOM_TITLE: u8 = 1 << 3;
pub const KRX_STATUS_PARTIAL: u8 = 1 << 4;

pub const KRX_ICON_CUSTOM_0: u8 = 0x80;
pub const KRX_ICON_CUSTOM_1: u8 = 0x81;
pub const KRX_ICON_NONE: u8 = 0xFF;

pub const KRX_CUSTOM_TRAY_PERSIST: u8 = 1 << 0;
pub const KRX_CUSTOM_TRAY_ACTIVE: u8 = 1 << 1;

/// 64-byte ($2^6$) Power-of-Two Aligned C-ABI Status Bar Descriptor.
#[repr(C, align(4))]
#[derive(Debug, Clone, Copy)]
pub struct KrxStatusBar {
    pub flags: u8,
    pub signal_level: u8,
    pub left_icon_count: u8,
    pub center_icon_count: u8,
    pub left_icons: [u8; 4],
    pub center_icons: [u8; 4],
    pub title: [u8; 16],
    pub badge: [u8; 8],
    pub center: [u8; 16],
    pub custom_icon_0: [u8; 5],
    pub custom_icon_1: [u8; 5],
    pub tray_icon_id: u8,
    pub custom_flags: u8,
}

const _: () = assert!(core::mem::size_of::<KrxStatusBar>() == 64);

impl Default for KrxStatusBar {
    fn default() -> Self {
        Self::empty()
    }
}

impl KrxStatusBar {
    pub const EMPTY: Self = Self::empty();

    pub const fn empty() -> Self {
        Self {
            flags: KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER,
            signal_level: 0,
            left_icon_count: 0,
            center_icon_count: 0,
            left_icons: [0; 4],
            center_icons: [0; 4],
            title: [0; 16],
            badge: [0; 8],
            center: [0; 16],
            custom_icon_0: [0; 5],
            custom_icon_1: [0; 5],
            tray_icon_id: 0,
            custom_flags: 0,
        }
    }
}

pub const KRX_WIDGET_ROUNDED_BOX: u8 = 2;
pub const KRX_WIDGET_NEGATED_HEADER: u8 = 3;
pub const KRX_WIDGET_SHEET_FRAME: u8 = 4;
pub const KRX_WIDGET_PROGRESS_BAR: u8 = 5;
pub const KRX_WIDGET_S_METER: u8 = 6;
pub const KRX_WIDGET_TAG_BADGE: u8 = 7;
pub const KRX_WIDGET_KEY_BADGE: u8 = 8;
pub const KRX_WIDGET_CAPSULE_BUTTON: u8 = 9;
pub const KRX_WIDGET_SCROLLBAR: u8 = 10;
pub const KRX_WIDGET_MENU_ITEM: u8 = 11;
pub const KRX_WIDGET_BIG_DIGIT: u8 = 12;
pub const KRX_WIDGET_SMALL_DIGIT: u8 = 13;
pub const KRX_WIDGET_BATTERY: u8 = 14;
pub const KRX_WIDGET_SIGNAL: u8 = 15;
pub const KRX_WIDGET_MODAL_BOX: u8 = 16;
pub const KRX_WIDGET_DETAIL_ROW: u8 = 17;

/// Unified widget / bitmap draw descriptor (`Op::UiWidget`, `Op::GfxCtl` bitmap).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxWidget {
    pub p0: *const u8,
    pub p1: *const u8,
    pub x: i16,
    pub y: i16,
    pub len0: u16,
    pub len1: u16,
    pub extra: u16,
    pub w: u8,
    pub h: u8,
    pub a: u8,
    pub b: u8,
    pub _pad: [u8; 2],
}

unsafe impl Sync for KrxWidget {}
unsafe impl Send for KrxWidget {}

// ── Domain Data Structures (Power-of-Two Record Layouts) ─────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxSymbol {
    pub freq_word: u16,
    pub duration_us: u16,
}

/// Directory listing entry record with $O(1)$ power-of-two geometry (32 bytes).
///
/// `ino` is the entry's KernFS inode number: pass it to [`KrxApiTable::read_ino_at`] to read the
/// child without re-resolving its path (no per-segment metadata scan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxDirEntry {
    pub name: [u8; 24],
    pub size: u32,
    pub is_dir: u8,
    pub _pad: u8,
    pub ino: u16,
}

const _: () = assert!(core::mem::size_of::<KrxDirEntry>() == 32);

/// `KrxProcInfo::flags` bitmasks.
pub const KRX_PROC_FLAG_PERSISTENT: u8 = 1 << 0;
pub const KRX_PROC_FLAG_SUSPENDED: u8 = 1 << 1;
pub const KRX_PROC_FLAG_FOREGROUND: u8 = 1 << 2;
pub const KRX_PROC_FLAG_HAS_LEASE: u8 = 1 << 3;
pub const KRX_PROC_FLAG_KILLABLE: u8 = 1 << 4;

/// Process state descriptor record with $O(1)$ power-of-two geometry (32 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxProcInfo {
    pub pid: u8,
    pub app_id: u8,
    pub state: u8,
    pub priority: u8,
    pub runtime_ticks: u32,
    pub memory_bytes: u16,
    pub name: [u8; 12],
    pub exec_type: u8,
    pub flags: u8,
    pub stack_watermark: u16,
    pub ipc_events: u16,
    pub page_faults: u8,
    pub slice_overruns: u8,
    pub hibernations: u8,
    pub fault_count: u8,
}

const _: () = assert!(core::mem::size_of::<KrxProcInfo>() == 32);

#[derive(Clone, Copy)]
#[repr(C)]
pub struct KrxWireHookArgs {
    pub domain: u8,
    pub instance: u8,
    pub facet: u16,
    pub op: u8,
    pub channel: u8,
    pub out_cap: u16,
    pub inp_ptr: *const u8,
    pub inp_len: u16,
    pub out_len: u16,
    pub out_ptr: *mut u8,
}

const _: () = assert!(core::mem::size_of::<KrxWireHookArgs>() <= 32);

pub mod ipc_flags {
    pub const NONE: u8 = 0;
    pub const REPLY: u8 = 1 << 0;
    pub const URGENT: u8 = 1 << 1;
    pub const NEED_ACK: u8 = 1 << 2;
    pub const ERROR: u8 = 1 << 3;
}

pub mod ipc_target {
    pub const FOREGROUND_APP: u8 = 0x00;
    pub const KERNEL: u8 = 0x01;
    pub const BROADCAST: u8 = 0xFF;
}

pub mod ipc_msg_type {
    pub const RAW_DATA: u16 = 0x0000;
    pub const PING: u16 = 0x0001;
    pub const PONG: u16 = 0x0002;
    pub const DAEMON_START: u16 = 0x0010;
    pub const DAEMON_STOP: u16 = 0x0011;
    pub const DAEMON_STATUS: u16 = 0x0012;
    pub const SERVICE_REQUEST: u16 = 0x0020;
    pub const SERVICE_RESPONSE: u16 = 0x0021;
    pub const APP_SWITCH: u16 = 0x0030;
    pub const APP_DATA_TRANSFER: u16 = 0x0031;
    pub const TELEMETRY_FRAME: u16 = 0x0040;
}

/// 32-byte zero-heap inter-process communication message (power-of-two $2^5$ layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct KrxIpcMessage {
    pub sender_pid: u8,
    pub target_pid: u8,
    pub msg_type: u16,
    pub payload_len: u8,
    pub flags: u8,
    pub seq: u16,
    pub payload: [u8; 24],
}

const _: () = assert!(core::mem::size_of::<KrxIpcMessage>() == 32);

impl KrxIpcMessage {
    pub const fn empty() -> Self {
        Self {
            sender_pid: 0,
            target_pid: 0,
            msg_type: 0,
            payload_len: 0,
            flags: 0,
            seq: 0,
            payload: [0u8; 24],
        }
    }

    pub fn new(sender_pid: u8, target_pid: u8, msg_type: u16, payload_data: &[u8]) -> Self {
        let mut msg = Self::empty();
        msg.sender_pid = sender_pid;
        msg.target_pid = target_pid;
        msg.msg_type = msg_type;
        let len = payload_data.len().min(24);
        msg.payload_len = len as u8;
        let mut i = 0;
        while i < len {
            msg.payload[i] = payload_data[i];
            i += 1;
        }
        msg
    }

    pub fn make_reply_in_place(&mut self, payload_data: &[u8], is_error: bool) {
        core::mem::swap(&mut self.sender_pid, &mut self.target_pid);
        let len = payload_data.len().min(24);
        self.payload_len = len as u8;
        self.payload[..len].copy_from_slice(&payload_data[..len]);
        self.payload[len..].fill(0);
        self.flags = ipc_flags::REPLY | if is_error { ipc_flags::ERROR } else { 0 };
    }

    pub fn reply_to(&self, payload_data: &[u8], is_error: bool) -> Self {
        let mut rep = *self;
        rep.make_reply_in_place(payload_data, is_error);
        rep
    }

    #[inline(always)]
    pub const fn is_reply(&self) -> bool {
        (self.flags & ipc_flags::REPLY) != 0
    }

    #[inline(always)]
    pub const fn is_error(&self) -> bool {
        (self.flags & ipc_flags::ERROR) != 0
    }

    #[inline(always)]
    pub const fn is_broadcast(&self) -> bool {
        self.target_pid == ipc_target::BROADCAST
    }
}

/// C-ABI live coordinator telemetry snapshot.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxRadioState {
    pub active_vfo: u8,
    pub listening_vfo: u8,
    pub dual_watch: u8,
    pub cross_band: u8,
    pub bclo_policy: u8,
    pub ptt_active: u8,
    pub squelch_open: u8,
    pub subaudible_matched: u8,
    pub tot_locked_out: u8,
    pub lock_active: u8,
    pub tx_perm: u8,
    pub _reserved: u8,
    pub tot_remaining_s: u16,
    pub rssi_dbm: i16,
}

pub const RF_MODE_FM: u8 = 0;
pub const RF_MODE_AM: u8 = 1;
pub const RF_MODE_AM_B: u8 = 2;
pub const RF_MODE_USB: u8 = 3;
pub const RF_MODE_DSB: u8 = 4;
pub const RF_MODE_CW: u8 = 5;
pub const RF_MODE_WFM: u8 = 6;
pub const RF_MODE_PKT_FM: u8 = 7;
pub const RF_MODE_DIG: u8 = 8;
pub const RF_MODE_RAW: u8 = 9;
pub const RF_MODE_BYP: u8 = 10;
pub const RF_MODE_KEEP: u8 = 0xFF;

pub const RF_BW_DEFAULT: u8 = 0;
pub const RF_BW_WIDE_25K: u8 = 1;
pub const RF_BW_NARROW_12K5: u8 = 2;
pub const RF_BW_NARROW_6K25: u8 = 3;
pub const RF_BW_WIDE_OPEN: u8 = 4;

pub const RF_AGC_DEFAULT: u8 = 0;
pub const RF_AGC_AUTO_FM: u8 = 1;
pub const RF_AGC_AUTO_AM: u8 = 2;
pub const RF_AGC_AUTO_SSB: u8 = 3;
pub const RF_AGC_DISABLED: u8 = 4;
pub const RF_AGC_MANUAL_0: u8 = 5;
pub const RF_AGC_MANUAL_4: u8 = 9;

pub const RF_AF_FILT_DEFAULT: u8 = 0;
pub const RF_AF_FILT_VOICE: u8 = 1;
pub const RF_AF_FILT_FLAT_DATA: u8 = 2;
pub const RF_AF_FILT_BYPASS_ALL: u8 = 3;
pub const RF_AF_FILT_DEEMPH_50US: u8 = 4;
pub const RF_AF_FILT_DEEMPH_75US: u8 = 5;

pub const RF_ROUTE_DEFAULT: u8 = 0;
pub const RF_ROUTE_SPEAKER: u8 = 1;
pub const RF_ROUTE_BASEBAND: u8 = 2;
pub const RF_ROUTE_DISCRIMINATOR: u8 = 3;
pub const RF_ROUTE_MUTED: u8 = 4;

pub const RF_PROF_AFC_OFF: u8 = 1 << 0;
pub const RF_PROF_AFC_ON: u8 = 1 << 1;
pub const RF_PROF_SQUELCH_OPEN: u8 = 1 << 2;
pub const RF_PROF_ZERO_IF: u8 = 1 << 3;
pub const RF_PROF_MONO: u8 = 1 << 4;
pub const RF_PROF_SOFT_MUTE_LOW: u8 = 1 << 5;

/// Declarative, chip-agnostic physical RF frontend profile (`16 B`, $2^4$ aligned).
///
/// Composes orthogonal physical axes (demodulator, IF bandwidth, AGC, AF filter, audio routing,
/// dynamics, AFC/Zero-IF/BFO) without inventing ad-hoc app-specific modes.
/// Applied via `Op::RfTune(rf_tune::PROFILE, &profile, 0)` (or `0` to restore channel defaults).
/// Persists across `tune()` / `reconcile()` calls until cleared or the owning app exits.
/// Zero-initialized fields keep the active mode/channel defaults.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxRfProfile {
    /// Physical demod/mod scheme (`RF_MODE_*`, or `RF_MODE_KEEP = 0xFF`).
    pub mode: u8,
    /// IF channel filter bandwidth (`RF_BW_*`).
    pub bandwidth: u8,
    /// AGC policy (`RF_AGC_*`: Auto / Disabled / Manual gain index 0..=4).
    pub agc: u8,
    /// AF filter shaping (`RF_AF_FILT_*`: Voice / FlatData / BypassAll / DeEmph).
    pub af_filter: u8,
    /// Audio baseband routing (`RF_ROUTE_*`: Speaker / Baseband / Discriminator / Muted).
    pub audio_route: u8,
    /// Compander (`0=Default, 1=Tx, 2=Rx, 3=Both`).
    pub compander: u8,
    /// Voice frequency-inversion scrambler (`0=Off, 1..=8=Preset`).
    pub scrambler: u8,
    /// Behavioral bitflags (`RF_PROF_*`).
    pub flags: u8,
    /// TX FM deviation limit in Hz (`0=Default`, e.g. 1050, 2500, 4500, 5000).
    pub deviation_hz: u16,
    /// BFO / sub-Hz XTAL pitch offset in Hz (`0=None`, e.g. +700 CW, ±1500 SSB).
    pub bfo_offset_hz: i16,
    /// Explicit demodulator output tap override (`0=Auto`, `1..=10 = AfType + 1`).
    pub demod_tap: u8,
    /// Squelch override (`0=Default, 1=ForceOpen, 2=Carrier, 3=RssiOnly`).
    pub squelch_mode: u8,
    /// Reserved for future physical extensions (must be 0).
    pub reserved: u16,
}

impl KrxRfProfile {
    pub const EMPTY: Self = Self {
        mode: RF_MODE_KEEP,
        bandwidth: RF_BW_DEFAULT,
        agc: RF_AGC_DEFAULT,
        af_filter: RF_AF_FILT_DEFAULT,
        audio_route: RF_ROUTE_DEFAULT,
        compander: 0,
        scrambler: 0,
        flags: 0,
        deviation_hz: 0,
        bfo_offset_hz: 0,
        demod_tap: 0,
        squelch_mode: 0,
        reserved: 0,
    };

    /// Zero-cost preset: 433 MHz OOK/ASK envelope capture (AM + WideOpen IF + AGC off + AF bypass + AFC off).
    pub const OOK_ENVELOPE: Self = Self {
        mode: RF_MODE_AM,
        bandwidth: RF_BW_WIDE_OPEN,
        agc: RF_AGC_DISABLED,
        af_filter: RF_AF_FILT_BYPASS_ALL,
        audio_route: RF_ROUTE_BASEBAND,
        flags: RF_PROF_AFC_OFF | RF_PROF_SQUELCH_OPEN,
        ..Self::EMPTY
    };

    /// Zero-cost preset: APRS / Direwolf / SSTV flat-response packet FM.
    pub const APRS_PACKET: Self = Self {
        mode: RF_MODE_PKT_FM,
        bandwidth: RF_BW_NARROW_12K5,
        agc: RF_AGC_AUTO_FM,
        af_filter: RF_AF_FILT_FLAT_DATA,
        audio_route: RF_ROUTE_BASEBAND,
        flags: RF_PROF_AFC_OFF,
        deviation_hz: 3000,
        ..Self::EMPTY
    };

    /// Zero-cost preset: calibrated spectrum / bandscope sweep (fixed manual gain, muted audio, AFC off).
    pub const SPECTRUM_SWEEP: Self = Self {
        mode: RF_MODE_FM,
        bandwidth: RF_BW_NARROW_12K5,
        agc: RF_AGC_MANUAL_0 + 2,
        audio_route: RF_ROUTE_MUTED,
        flags: RF_PROF_AFC_OFF,
        ..Self::EMPTY
    };

    /// Zero-cost preset: CW reception (Zero-IF 6.25 kHz, SSB AGC, +700 Hz BFO).
    pub const CW: Self = Self {
        mode: RF_MODE_CW,
        bandwidth: RF_BW_NARROW_6K25,
        agc: RF_AGC_AUTO_SSB,
        flags: RF_PROF_AFC_OFF | RF_PROF_ZERO_IF,
        bfo_offset_hz: 700,
        ..Self::EMPTY
    };

    /// Zero-cost preset: USB SSB reception (Zero-IF 6.25 kHz, SSB AGC, +1500 Hz BFO).
    pub const SSB_USB: Self = Self {
        mode: RF_MODE_USB,
        bandwidth: RF_BW_NARROW_6K25,
        agc: RF_AGC_AUTO_SSB,
        flags: RF_PROF_AFC_OFF | RF_PROF_ZERO_IF,
        bfo_offset_hz: 1500,
        ..Self::EMPTY
    };

    /// Zero-cost preset: raw discriminator tap (POCSAG, DMR/M17/TPMS baseband decoders).
    pub const RAW_DISCRIMINATOR: Self = Self {
        mode: RF_MODE_RAW,
        bandwidth: RF_BW_WIDE_25K,
        af_filter: RF_AF_FILT_BYPASS_ALL,
        audio_route: RF_ROUTE_DISCRIMINATOR,
        flags: RF_PROF_AFC_OFF,
        ..Self::EMPTY
    };
}

const _: () = assert!(core::mem::size_of::<KrxRfProfile>() == 16);

pub const KRX_SYS_INFO_FLAG_HAS_CERT: u16 = 1 << 0;
pub const KRX_SYS_INFO_FLAG_RDP_PROTECTED: u16 = 1 << 1;
pub const KRX_SYS_INFO_FLAG_CALIB_VALID: u16 = 1 << 2;
/// Hardware capability flags advertised by the running BSP/board.
pub const KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT: u16 = 1 << 3;
pub const KRX_SYS_INFO_FLAG_HAS_RGB_BL: u16 = 1 << 4;
pub const KRX_SYS_INFO_FLAG_HAS_SOFT_PWR: u16 = 1 << 5;
pub const KRX_SYS_INFO_FLAG_HAS_GNSS: u16 = 1 << 6;
pub const KRX_SYS_INFO_FLAG_HAS_SI4732: u16 = 1 << 7;
pub const KRX_SYS_INFO_FLAG_HAS_BLUETOOTH: u16 = 1 << 8;

/// Well-known `ServiceRegistry` ID for the Zone A push-notification daemon (`notifyd.dmn`).
pub const SVC_NOTIFY: u16 = 0x4E54; // "NT"
/// Well-known `ServiceRegistry` ID for the modular zero-wear swap daemon (`swap.dmn`).
pub const SVC_SWAP: u16 = 0x5357; // "SW"
pub const SWAP_OP_PUT: u32 = 1;
pub const SWAP_OP_GET: u32 = 2;
pub const SWAP_OP_CLEAR: u32 = 3;
pub const SWAP_OP_STATS: u32 = 4;
/// Configure swap policy (`param` = `SWAP_MODE_* | (1 << 8)` to persist `/pref/swap.cfg`, or `usize::MAX` to read).
pub const SWAP_OP_CFG: u32 = 5;
/// Permanently remove Tier-1 RAM + Tier-2 `/sys/swap/aXX.swp` checkpoint for `key = param as u16`.
pub const SWAP_OP_PURGE: u32 = 6;

pub const SWAP_MODE_AUTO: u8 = 0;     // Tier-1 RAM + CRC-32 deduplicated Tier-2 Flash spill
pub const SWAP_MODE_RAM_ONLY: u8 = 1; // Volatile Tier-1 RAM only (0 Flash wear guaranteed)
pub const SWAP_MODE_DISABLED: u8 = 2; // Passthrough disabled (instant no-op)

/// Fixed 16-byte (`2^4`) request descriptor passed to `SVC_SWAP` (`swap.dmn`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KrxSwapReq {
    /// Caller/actor key (`0..=127` foreground apps, `128..=255` Zone A daemons).
    pub key: u16,
    /// Payload length in bytes (`1..=480`).
    pub len: u16,
    /// Guest buffer pointer (`*const u8` for `PUT`, `*mut u8` for `GET`).
    pub ptr: u32,
    pub reserved: [u32; 2],
}

const _: () = assert!(core::mem::size_of::<KrxSwapReq>() == 16);

/// Well-known `ServiceRegistry` ID for external RF tuner / coprocessor drivers
/// (`bk1080.drv`, `si4732.drv`, `rda5807.drv`, `sx1278.drv`).
pub const SVC_RF_TUNER: u16 = 0x5246; // "RF"
/// `KrxBusReq.addr` bit 7 flag: suppress I2C repeated-START + read-address byte (BK1080 single-START framing).
pub const I2C_FLAG_NO_RESTART: u32 = 1 << 7;

pub const TUNER_OP_OPEN: u32 = 1;
pub const TUNER_OP_CLOSE: u32 = 2;
pub const TUNER_OP_TUNE: u32 = 3;
pub const TUNER_OP_SEEK: u32 = 4;
pub const TUNER_OP_SET_CFG: u32 = 5;
pub const TUNER_OP_GET_STATUS: u32 = 6;
/// Silent-muted scan probe: tunes `param as u16` (10 kHz) with audio muted and returns `1` if a
/// valid broadcast station is locked (`AFCRL=0`, SNR/RSSI above threshold, S-curve centered).
pub const TUNER_OP_SCAN_STEP: u32 = 7;

pub const TUNER_BAND_US_EU: u8 = 0; // 87.5 - 108.0 MHz
pub const TUNER_BAND_WIDE: u8 = 1; // 76.0 - 108.0 MHz
pub const TUNER_BAND_JP: u8 = 2; // 76.0 - 90.0 MHz
pub const TUNER_BAND_OIRT: u8 = 3; // 64.0 - 76.0 MHz
pub const TUNER_BAND_FULL: u8 = 4; // 64.0 - 108.0 MHz (virtual seam at 76 MHz)

pub const TUNER_CFG_MONO: u8 = 1 << 0;
pub const TUNER_CFG_SOFT_MUTE_LOW: u8 = 1 << 1;
pub const TUNER_CFG_BASS_BOOST: u8 = 1 << 2;
pub const TUNER_CFG_DEEMPH_BYPASS: u8 = 1 << 3;

pub const TUNER_ST_READY: u8 = 1 << 0;
pub const TUNER_ST_PILOT: u8 = 1 << 1;
pub const TUNER_ST_STEREO: u8 = 1 << 2;
pub const TUNER_ST_SEEK_FAIL: u8 = 1 << 3;
pub const TUNER_ST_AFC_RAIL: u8 = 1 << 4;

/// Orthogonal `16 B` ($2^4$) external RF tuner configuration (`SVC_RF_TUNER` `TUNER_OP_SET_CFG`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxTunerCfg {
    pub volume: u8,          // 0..=15
    pub mute: u8,            // 0=unmuted, 1=muted
    pub band: u8,            // TUNER_BAND_*
    pub step_10khz: u8,      // 5 (50 kHz), 10 (100 kHz), 20 (200 kHz)
    pub deemph_us: u8,       // 50 (EU) or 75 (US)
    pub flags: u8,           // TUNER_CFG_*
    pub soft_mute_rate: u8,  // 0..=3 (Fastest..Slowest)
    pub soft_mute_atten: u8, // 0..=3 (16/14/12/10 dB)
    pub seek_rssi_th: u8,    // Seek RSSI threshold (0..=127, default 10)
    pub seek_snr_th: u8,     // Seek SNR threshold (0..=15, default 2)
    pub reserved: [u8; 6],
}

/// Orthogonal `16 B` ($2^4$) external RF tuner telemetry (`SVC_RF_TUNER` `TUNER_OP_GET_STATUS`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KrxTunerStatus {
    pub freq_10khz: u16,
    pub band_min_10khz: u16,
    pub band_max_10khz: u16,
    pub chip_id: u16,
    pub dev_raw: u16, // Instantaneous FM deviation (BK1080 REG_07<11:0>)
    pub rssi: u8,
    pub snr: u8,
    pub flags: u8, // TUNER_ST_*
    pub reserved: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<KrxTunerCfg>() == 16);
const _: () = assert!(core::mem::size_of::<KrxTunerStatus>() == 16);
/// Universal service-call convention (`Op::ProcCtl(SVC_RES)` / `KrxApiTable::call_service`):
/// op `0` is answered by every provider with its interface version (availability probe).
pub const SVC_OP_PROBE: u32 = 0;
/// `notifyd` op: post/update the `KrxNotify` at `param` (returns `0` on success).
pub const NOTIFY_OP_POST: u32 = 1;
/// `notifyd` op: dismiss the banner whose `tag_id` equals `param as u16` (`0` = any).
pub const NOTIFY_OP_DISMISS: u32 = 2;
/// Dedicated `IPC_HANDOFF` kind used when a notification launches an app with an action payload.
pub const HANDOFF_NOTIFY: u8 = 0x4F; // 'O'

pub const NOTIFY_FLAG_SILENT: u8 = 0;
pub const NOTIFY_FLAG_WAKE: u8 = 1 << 2;
pub const NOTIFY_FLAG_CHIME: u8 = 1 << 3;
pub const NOTIFY_FLAG_ACTION: u8 = 1 << 4;
pub const NOTIFY_FLAG_STICKY: u8 = 1 << 5;
/// Render a minimalist progress bar in `notifyd.dmn` using `action_arg[0]` (`0..=100`%).
pub const NOTIFY_FLAG_PROGRESS: u8 = 1 << 6;
/// Render a prominent 16×16 hero icon on the left side of the notification card (e.g. USB).
pub const NOTIFY_FLAG_BIG_ICON: u8 = 1 << 7;

/// Fixed-geometry `64 B` (`2^6`) zero-copy push notification packet sent via `Op::Ipc (SEND)`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KrxNotify {
    /// App-chosen coalescing key (same `(sender_pid, tag_id)` updates in place; `0` = always append).
    pub tag_id: u16,
    /// Priority (`bits 0..1`) + `NOTIFY_FLAG_*` bits (`2..5`).
    pub flags: u8,
    /// Built-in 8×8 `abi::icon::*` ID (`0` = text-only).
    pub icon_id: u8,
    /// Auto-dismiss duration in ms (`0` = default 3500 ms, `0xFFFF` = sticky).
    pub timeout_ms: u16,
    /// Short header (null-padded).
    pub title: [u8; 12],
    /// Compact 1–2 line summary (null-padded).
    pub body: [u8; 26],
    /// Target package stem to launch on action (e.g. `b"clock"`), or empty for sender IPC callback.
    pub action_pkg: [u8; 12],
    /// Opaque payload passed via `HANDOFF_NOTIFY` when user activates the notification.
    pub action_arg: [u8; 8],
}

const _: () = assert!(core::mem::size_of::<KrxNotify>() == 64);

pub const KRX_QS1_NONE: u8 = 0;
pub const KRX_QS1_EMPTY: u8 = 1;
pub const KRX_QS1_INVALID: u8 = 2;
pub const KRX_QS1_UNVERIFIED: u8 = 3;
pub const KRX_QS1_VERIFIED: u8 = 4;

/// Canonical hardware, firmware build, and provisioning identity (`2^7 = 128` bytes).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct KrxSysInfo {
    pub flash_kb: u16,
    pub sram_kb: u16,
    pub flags: u16,
    pub mac: [u8; 6],
    pub fw_major: u8,
    pub fw_minor: u8,
    pub fw_patch: u8,
    pub target_id: u8,
    pub model: [u8; 12],
    pub mcu: [u8; 12],
    pub boot_ver: [u8; 8],
    pub git_hash: [u8; 22],
    pub build_date: [u8; 12],
    pub serial: [u8; 15],
    pub qs1_len: u8,
    pub qs1: [u8; 17],
    pub mcu_uid: [u8; 12],
    pub qs1_status: u8,
}

const _: () = assert!(core::mem::size_of::<KrxSysInfo>() == 128);

/// USB class extension descriptor table (`16 B`, passed to `io_serial::USB_ATTACH`).
/// Descriptor buffers must remain pinned in module SRAM while attached.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KrxUsbExt {
    pub cfg_ptr: *const u8,
    pub rep_ptr: *const u8,
    pub cfg_len: u16,
    pub rep_len: u16,
    pub in_ep_mask: u8,
    pub out_ep_mask: u8,
    pub _pad: [u8; 2],
}

unsafe impl Sync for KrxSysInfo {}
unsafe impl Send for KrxSysInfo {}
