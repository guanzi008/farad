//! Farad OS Freestanding Zig `.pkg` SDK (`abi::VERSION = 5`).
//!
//! Zero-overhead, `#![no_std]`-equivalent Zig bindings over the single-entry
//! `KrxApiTable` (`kern_call`). Compiles directly with:
//!   `zig build-obj -target thumb-freestanding-eabi -mcpu cortex_m0plus -OReleaseSmall`

pub const ABI_VERSION: u32 = 5;

pub const OpLifecycle = enum(u32) {
    start  = 0,
    event  = 1,
    render = 2,
    exit   = 3,
};

pub const Color = enum(u8) {
    clear      = 0,
    fill       = 1,
    invert     = 2,
    dark_gray  = 3,
    light_gray = 4,
};

pub const EventKind = enum(u8) {
    none    = 0,
    key     = 1,
    encoder = 2,
    tick    = 3,
    bus     = 4,
    usb     = 5,
    power   = 6,
    modal   = 7,
    ipc     = 8,
};

pub const Key = enum(u8) {
    ptt   = 0,
    side1 = 1,
    side2 = 2,
    up    = 3,
    down  = 4,
    menu  = 5,
    exit  = 6,
    f     = 7,
    d0    = 8,
    d1    = 9,
    d2    = 10,
    d3    = 11,
    d4    = 12,
    d5    = 13,
    d6    = 14,
    d7    = 15,
    d8    = 16,
    d9    = 17,
    star  = 18,
    hash  = 19,
};

/// ABI v5 operation identifiers (`src/abi/src/ops.rs`, mirrored by `sdk/c/krx_ops.h`).
pub const Op = struct {
    pub const SYS_PROP: u32  = 0x00;
    pub const SYS_QUERY: u32 = 0x01;
    pub const SYS_CTL: u32   = 0x02;
    pub const SYS_DIV: u32   = 0x03;
    pub const SYS_SEC: u32   = 0x04;
    pub const PROC_CTL: u32  = 0x10;
    pub const PROC_EXEC: u32 = 0x11;
    pub const IPC: u32       = 0x20;
    pub const FS_READ: u32   = 0x30;
    pub const FS_WRITE: u32  = 0x31;
    pub const FS_META: u32   = 0x32;
    pub const RF_TUNE: u32   = 0x40;
    pub const RF_VFO: u32    = 0x41;
    pub const RF_BULK: u32   = 0x42;
    pub const AUD: u32       = 0x50;
    pub const GFX_DRAW: u32  = 0x60;
    pub const GFX_TEXT: u32  = 0x61;
    pub const UI_MODAL: u32  = 0x70;
    pub const UI_WIDGET: u32 = 0x71;
    pub const IO_KEY: u32    = 0x80;
    pub const IO_SERIAL: u32 = 0x81;
    pub const IO_BUS: u32    = 0x82;
};

pub const SubSysProp = struct {
    pub const GET: u32 = 0;
    pub const SET: u32 = 1;
};

pub const Prop = struct {
    pub const TICKS_MS: u32 = 193;
};

pub const SubAud = struct {
    pub const TONE: u32      = 0;
    pub const CAP_START: u32 = 1;
    pub const CAP_READ: u32  = 2;
    pub const CAP_STOP: u32  = 3;
    pub const DAC_TONE: u32  = 4;
    pub const BEEP: u32      = 5;
};

pub const SubGfxDraw = struct {
    pub const RECT: u32      = 1;
    pub const FILL_RECT: u32 = 2;
    pub const CLEAR: u32     = 9;
    pub const COMMIT: u32    = 12;
};

pub const SubProcCtl = struct {
    pub const SVC_REG: u32 = 6;
    pub const SVC_RES: u32 = 7;
    pub const SVC_REL: u32 = 8;
};

/// Canonical 16-bit FNV-1a Farad kernel hook ID (matches `abi::hook_id`).
pub fn hookId(point: []const u8) u16 {
    var h: u32 = 2_166_136_261;
    for (point) |b| {
        h ^= b;
        h *%= 16_777_619;
    }
    const folded: u16 = @truncate(h ^ (h >> 16));
    return if (folded == 0) 1 else folded;
}

/// Canonical system kernel hook points (`abi::hook::*`, `hook_id("sys.*")`).
pub const Hook = struct {
    pub const WIRE_STREAM: u16  = hookId("sys.wire.stream");
    pub const WIRE_CONTROL: u16 = hookId("sys.wire.control");
    pub const WIRE_CHANNEL: u16 = hookId("sys.wire.channel");
    pub const AUDIO_CODEC: u16  = hookId("sys.audio.codec");
    pub const RF_EXT_TUNER: u16 = hookId("sys.rf.tuner");
    pub const POWER_POLICY: u16 = hookId("sys.power.policy");
    pub const INPUT_FILTER: u16 = hookId("sys.input.filter");
    pub const BOOT_SPLASH: u16  = hookId("sys.boot.splash");
    pub const USB_CLASS: u16    = hookId("sys.usb.class");
};

pub const WireHookArgs = extern struct {
    domain: u8,
    instance: u8,
    facet: u16,
    op: u8,
    channel: u8,
    out_cap: u16,
    inp_ptr: [*]const u8,
    inp_len: u16,
    out_len: u16,
    out_ptr: [*]u8,
};

pub const HookFn = *const fn (op: u32, api: *const ApiTable, param: ?*const anyopaque) callconv(.c) u32;

pub const KernCallFn = *const fn (op: u32, a0: u32, a1: u32, a2: u32) callconv(.c) u32;

pub const ApiTable = extern struct {
    abi_version: u32,
    table_size: u16,
    _pad0: u16,
    granted_caps: u32,
    call_fn: KernCallFn,

    pub inline fn call(self: *const ApiTable, op: u32, a0: u32, a1: u32, a2: u32) u32 {
        return self.call_fn(op, a0, a1, a2);
    }

    pub inline fn clear(self: *const ApiTable) void {
        _ = self.call(Op.GFX_DRAW, SubGfxDraw.CLEAR, 0, 0);
    }

    pub inline fn commitFrame(self: *const ApiTable) void {
        _ = self.call(Op.GFX_DRAW, SubGfxDraw.COMMIT, 0, 0);
    }

    pub inline fn drawRect(self: *const ApiTable, x: i16, y: i16, w: i16, h: i16, color: Color) void {
        _ = self.call(
            Op.GFX_DRAW,
            SubGfxDraw.RECT | (@as(u32, @intFromEnum(color)) << 8),
            packXy(x, y),
            packXy(w, h),
        );
    }

    pub inline fn fillRect(self: *const ApiTable, x: i16, y: i16, w: i16, h: i16, color: Color) void {
        _ = self.call(
            Op.GFX_DRAW,
            SubGfxDraw.FILL_RECT | (@as(u32, @intFromEnum(color)) << 8),
            packXy(x, y),
            packXy(w, h),
        );
    }

    pub inline fn drawStrAlign(
        self: *const ApiTable,
        x: i16,
        y: i16,
        text: []const u8,
        font: u8,
        color: Color,
        @"align": u8,
    ) void {
        var req = TextReq{
            .text = text.ptr,
            .x = x,
            .y = y,
            .len = @intCast(text.len),
            .arg = @"align",
            .font = font,
            .color = @intFromEnum(color),
            .flags = 0,
            ._pad = 0,
        };
        _ = self.call(Op.GFX_TEXT, @intFromPtr(&req), 0, 0);
    }

    pub inline fn ticksMs(self: *const ApiTable) u32 {
        return self.call(Op.SYS_PROP, Prop.TICKS_MS | (SubSysProp.GET << 8), 0, 0);
    }

    pub inline fn tuneHz(self: *const ApiTable, freq_hz: u32) u32 {
        return self.call(Op.RF_TUNE, freq_hz, 0, 12_500);
    }

    pub inline fn playTone(self: *const ApiTable, freq_hz: u16, duration_ms: u16) void {
        _ = self.call(Op.AUD, SubAud.TONE | (@as(u32, freq_hz) << 8), duration_ms, 0);
    }

    pub inline fn playDacTone(self: *const ApiTable, freq_hz: u16, duration_ms: u16) void {
        _ = self.call(Op.AUD, SubAud.DAC_TONE | (@as(u32, freq_hz) << 8), duration_ms, 0);
    }

    pub inline fn registerHook(self: *const ApiTable, hook_id: u16, version: u16, handler: HookFn) bool {
        const a0 = SubProcCtl.SVC_REG | (@as(u32, hook_id) << 8);
        return self.call(Op.PROC_CTL, a0, version, @intFromPtr(handler)) == 0;
    }

    /// Call service `iface` with `(op, param)`; `null` when no provider is installed.
    pub inline fn callService(self: *const ApiTable, iface: u16, op: u32, param: ?*const anyopaque) ?u32 {
        const a0 = SubProcCtl.SVC_RES | (@as(u32, iface) << 8);
        const r = self.call(Op.PROC_CTL, a0, op, @intFromPtr(param));
        return if (r == 0xFFFF_FFFF) null else r;
    }

    pub inline fn releaseHook(self: *const ApiTable, hook_id: u16) bool {
        const a0 = SubProcCtl.SVC_REL | (@as(u32, hook_id) << 8);
        return self.call(Op.PROC_CTL, a0, 0, 0) == 0;
    }
};

pub const Event = extern struct {
    kind: u8,
    key: u8,
    flags: u8,
    reserved: u8,
    payload: u32,
};

pub const TextReq = extern struct {
    text: [*]const u8,
    x: i16,
    y: i16,
    len: u16,
    arg: i16,
    font: u8,
    color: u8,
    flags: u8,
    _pad: u8,
};

pub inline fn packXy(x: i16, y: i16) u32 {
    const ux: u32 = @as(u16, @bitCast(x));
    const uy: u32 = @as(u16, @bitCast(y));
    return ux | (uy << 16);
}

/// Divisionless `/ 10` and `% 10` for `0..=65535` on Cortex-M0+ (zero `__aeabi_uidiv`).
pub inline fn divRem10U16(val: u16) struct { q: u16, r: u8 } {
    const q: u16 = @intCast((@as(u32, val) * 52_429) >> 19);
    const r: u8 = @intCast(val - q * 10);
    return .{ .q = q, .r = r };
}
