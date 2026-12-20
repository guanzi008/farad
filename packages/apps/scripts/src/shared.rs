//! Shared State, Bytecode ISA, Permissions & Helpers for `scripts.pkg` (`P1 v2`).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge_right, fill_bytes, push_u16_dec, set_byte,
    set_status_title as set_title, subslice, subslice_mut,
};
use kern_sdk::{KrxApiTable, Op, sub};

pub const PAGE_SCAN: u8 = 0;
pub const PAGE_COMPILE: u8 = 1;
pub const PAGE_VM: u8 = 2;
pub const PAGE_UI: u8 = 3;
pub const PAGE_EDIT: u8 = 4;
pub const PAGE_EXPR: u8 = 5;
pub const PAGE_CON_UI: u8 = 6;
pub const PAGE_BI: u8 = 7;
pub const PAGE_T9: u8 = 8;
pub const PAGE_DBG: u8 = 9;
pub const PAGE_GFX: u8 = 10;
pub const PAGE_BLOCK: u8 = 11;
pub const PAGE_BI2: u8 = 12;
pub const PAGE_TOOLBOX: u8 = 13;
pub const PAGE_BI3: u8 = 14;
pub const PAGE_ERR: u8 = 15;
pub const PAGE_CTRL: u8 = 16;

/// Tail-chain return encoding from `PAGE_CTRL` to `main.rs` (zero nested `call_paged`).
pub const CTRL_START: u32 = 2;
pub const CTRL_STEP_VM: u32 = 3;
pub const CTRL_CHAIN_BIT: u32 = 1 << 12;
pub const CTRL_ALSO_START: u32 = 1 << 13;
pub const CTRL_ALSO_SYNC: u32 = 1 << 14;

#[inline(always)]
pub const fn ctrl_chain(pg: u8, cmd: u8, flags: u32) -> u32 {
    CTRL_CHAIN_BIT | flags | ((pg as u32) << 4) | ((cmd as u32) & 0x0F)
}

pub const VIEW_LIST: u8 = 0;
pub const VIEW_RUN: u8 = 1;
pub const VIEW_EDIT: u8 = 2;
pub const VIEW_PERMS: u8 = 3;

pub const MODAL_OPTS: u8 = 70;
pub const MODAL_DEL: u8 = 71;
pub const MODAL_EDIT_LINE: u8 = 72;
pub const MODAL_NEW_NAME: u8 = 73;

/// Sliding viewport window of cached script metadata (unbounded total count up to 255).
pub const WIN_SCRIPTS: usize = 4;
pub const MAX_SRC: usize = 352;
pub const MAX_CODE: usize = 224;
pub const MAX_STRS: usize = 64;
pub const MAX_VARS: usize = 16;
pub const MAX_FUNCS: usize = 6;
pub const MAX_CALL_DEPTH: usize = 6;
pub const MAX_STACK: usize = 16;
pub const MAX_CON_LINES: usize = 5;
pub const CON_COLS: usize = 22;
pub const MAX_ARR: usize = 8;

// Sandbox permission bits
pub const PERM_CONSOLE: u8 = 1 << 0;
pub const PERM_GFX: u8 = 1 << 1;
pub const PERM_INPUT: u8 = 1 << 2;
pub const PERM_AUDIO: u8 = 1 << 3;
pub const PERM_SYS: u8 = 1 << 4;
/// Sandboxed file access under `/user/scripts/data/`.
pub const PERM_FS: u8 = 1 << 5;
pub const PERM_COUNT: u8 = 6;
pub const PERM_MASK: u8 = (1 << PERM_COUNT) - 1;
pub const PERM_DEFAULT: u8 = PERM_CONSOLE | PERM_GFX | PERM_INPUT | PERM_SYS;

// VM run states
pub const VM_IDLE: u8 = 0;
pub const VM_RUNNING: u8 = 1;
pub const VM_DONE: u8 = 2;
pub const VM_ERR: u8 = 3;

// Compact Stack Bytecode ISA (1-byte opcodes + little-endian immediates)
pub const OP_HALT: u8 = 0x00;
pub const OP_PUSH_I16: u8 = 0x01; // i16 literal
pub const OP_PUSH_STR: u8 = 0x02; // u8 offset, u8 len into str_pool
pub const OP_LOAD: u8 = 0x03;     // u8 var_slot (0..15)
pub const OP_STORE: u8 = 0x04;    // u8 var_slot (0..15)
pub const OP_POP: u8 = 0x05;
pub const OP_PUSH_I32: u8 = 0x06; // i32 literal (full 32-bit for frequencies, bitmasks, etc.)
pub const OP_PUSH_0: u8 = 0x07; // push 0 (false / nil / default)
pub const OP_PUSH_1: u8 = 0x08; // push 1 (true / step)
pub const OP_PUSH_U8: u8 = 0x09; // u8 literal 2..=255
pub const OP_ADD: u8 = 0x10;
pub const OP_SUB: u8 = 0x11;
pub const OP_MUL: u8 = 0x12;
pub const OP_DIV: u8 = 0x13;
pub const OP_MOD: u8 = 0x14;
pub const OP_NEG: u8 = 0x15;
pub const OP_NOT: u8 = 0x16;
pub const OP_AND: u8 = 0x17;
pub const OP_EQ: u8 = 0x18;
pub const OP_NE: u8 = 0x19;
pub const OP_LT: u8 = 0x1A;
pub const OP_GT: u8 = 0x1B;
pub const OP_LE: u8 = 0x1C;
pub const OP_GE: u8 = 0x1D;
pub const OP_OR: u8 = 0x1E;
pub const OP_JMP: u8 = 0x20;      // u16 target PC
pub const OP_JZ: u8 = 0x21;       // u16 target PC (jumps if top == 0)
pub const OP_CALL: u8 = 0x30;     // u8 builtin_id, u8 argc
pub const OP_UCALL: u8 = 0x31;    // u8 func_id, u8 argc (user Lua function)
pub const OP_RET: u8 = 0x32;      // return top-of-stack from user Lua function

// Sandboxed Built-in Function IDs
pub const BI_PRINT: u8 = 0;
pub const BI_CLS: u8 = 1;
pub const BI_CLEAR: u8 = 2;
pub const BI_PIXEL: u8 = 3;
pub const BI_RECT: u8 = 4;
pub const BI_FILL: u8 = 5;
pub const BI_LINE: u8 = 6;
pub const BI_TEXT: u8 = 7;
pub const BI_KEY: u8 = 8;
pub const BI_WAIT: u8 = 9;
pub const BI_BEEP: u8 = 10;
pub const BI_TORCH: u8 = 11;
pub const BI_PROP: u8 = 12;
pub const BI_BATT: u8 = 13;
pub const BI_TICK: u8 = 14;
pub const BI_RAND: u8 = 15;
pub const BI_PROP_SET: u8 = 16;
pub const BI_LAUNCH: u8 = 17;
pub const BI_HANDOFF: u8 = 18;
pub const BI_MV: u8 = 19;
pub const BI_RSSI: u8 = 20;
pub const BI_TUNE: u8 = 21;
pub const BI_ABS: u8 = 22;
pub const BI_WAITKEY: u8 = 23;
pub const BI_KEYS: u8 = 24;
pub const BI_PIN_R: u8 = 25;
pub const BI_PIN_W: u8 = 26;
pub const BI_MIN: u8 = 27;
pub const BI_MAX: u8 = 28;
pub const BI_CLAMP: u8 = 29;
pub const BI_FREQ: u8 = 30;
pub const BI_SQL: u8 = 31;
pub const BI_TONE: u8 = 32;
pub const BI_DTMF: u8 = 33;
pub const BI_FS_READ: u8 = 34;
pub const BI_FS_WRITE: u8 = 35;
pub const BI_BAR: u8 = 36;
pub const BI_CIRCLE: u8 = 37;
pub const BI_ICON: u8 = 38;
pub const BI_INVERT: u8 = 39;
pub const BI_SWEEP: u8 = 40;
pub const BI_BIN: u8 = 41;
pub const BI_PTT: u8 = 42;
pub const BI_TOAST: u8 = 43;
pub const BI_TITLE: u8 = 44;
pub const BI_TIME: u8 = 45;
pub const BI_WAKE: u8 = 46;
pub const BI_FS_APPEND: u8 = 47;
pub const BI_FS_EXISTS: u8 = 48;
pub const BI_FS_DEL: u8 = 49;
pub const BI_BAND: u8 = 50;
pub const BI_BOR: u8 = 51;
pub const BI_BXOR: u8 = 52;
pub const BI_SHL: u8 = 53;
pub const BI_SHR: u8 = 54;
pub const BI_BT_TX: u8 = 55;
pub const BI_BT_RX: u8 = 56;
pub const BI_SQRT: u8 = 57;
pub const BI_SIN: u8 = 58;
pub const BI_COS: u8 = 59;
pub const BI_MAP: u8 = 60;
pub const BI_POW: u8 = 61;
pub const BI_SIGN: u8 = 62;
pub const BI_BNOT: u8 = 63;
pub const BI_BTEST: u8 = 64;
pub const BI_BSET: u8 = 65;
pub const BI_BCLR: u8 = 66;
pub const BI_STRLEN: u8 = 67;
pub const BI_STRBYTE: u8 = 68;
pub const BI_STRCMP: u8 = 69;
pub const BI_VFO: u8 = 70;
pub const BI_TEMP: u8 = 71;
pub const BI_SNR: u8 = 72;
pub const BI_NOISE: u8 = 73;
pub const BI_GLITCH: u8 = 74;
pub const BI_MODE: u8 = 75;
pub const BI_BW: u8 = 76;
pub const BI_SQUELCH: u8 = 77;
pub const BI_MON: u8 = 78;
pub const BI_CTCSS: u8 = 79;
pub const BI_AF_HZ: u8 = 80;
pub const BI_AF_AMP: u8 = 81;
pub const BI_CHARGING: u8 = 82;
pub const BI_USB: u8 = 83;
pub const BI_LOCKED: u8 = 84;
pub const BI_BL_COLOR: u8 = 85;
pub const BI_BL_MAX: u8 = 86;
pub const BI_VOL: u8 = 87;
pub const BI_MIC: u8 = 88;
pub const BI_CAPS: u8 = 89;
pub const BI_TGET: u8 = 90;
pub const BI_TSET: u8 = 91;
pub const BI_TPUSH: u8 = 92;
pub const BI_TPOP: u8 = 93;
pub const BI_TLEN: u8 = 94;
pub const BI_TCLR: u8 = 95;
pub const BI_COUNT: u8 = 96;
pub const MAX_LINE_MAP: usize = 16;
pub const MAX_UNDO: usize = 48;

pub const MODAL_EDIT_ACT: u8 = 74;
pub const MODAL_EDIT_SNIP: u8 = 75;

pub const T9_LOWER: &[u8] = b" 0\0._-()1\0abc2\0def3\0ghi4\0jkl5\0mno6\0pqrs7\0tuv8\0wxyz9\0";
pub const T9_SYM: &[u8] = b" \0.,=()\"\0+-*/%\0<>~:\0[]{}#\0!@&|^\0;'$?\\\00123\04567\089\0";

// Compiler trampoline phases & resume actions (zero nested call_paged!)
pub const CMP_DONE: u8 = 0;
pub const CMP_STMT: u8 = 1;
pub const CMP_EXPR: u8 = 2;
/// Block-closing keyword (`end`/`else`/`elseif`/`until`/`break`) pending in `PAGE_BLOCK`.
pub const CMP_BLOCK: u8 = 3;

pub const RES_NONE: u8 = 0;
pub const RES_STORE: u8 = 1;
pub const RES_RET: u8 = 2;
pub const RES_POP: u8 = 3;
pub const RES_IF: u8 = 4;
pub const RES_WHILE: u8 = 5;
pub const RES_UNTIL: u8 = 6;
pub const RES_FOR_START: u8 = 7;
pub const RES_FOR_LIM: u8 = 8;

// Structured compiler & VM error codes (stored in `st.cmp_err`; 0 = none)
pub const ERR_CODE_FULL: u8 = 1;
pub const ERR_TOO_MANY_VARS: u8 = 2;
pub const ERR_UNKNOWN_FN: u8 = 3;
pub const ERR_SYNTAX: u8 = 4;
pub const ERR_UNCLOSED: u8 = 5;
pub const ERR_EXPECT_RPAREN: u8 = 6;
pub const ERR_TOO_MANY_FN: u8 = 7;
pub const ERR_NESTING: u8 = 8;
pub const ERR_STACK: u8 = 9;
pub const ERR_DIV0: u8 = 10;
pub const ERR_PERM: u8 = 11;
pub const ERR_DEPTH: u8 = 12;
pub const ERR_UNCLOSED_STR: u8 = 13;

/// Compute 1-based source line number for byte offset `pos` in `st.src`.
#[inline(never)]
pub fn line_at_pos(st: &ScriptState, pos: u16) -> u8 {
    let end = (pos as usize).min(st.src_len as usize);
    let mut line = 1u8;
    let mut i = 0usize;
    while i < end {
        if byte_at(&st.src, i) == b'\n' {
            line = line.saturating_add(1);
        }
        i += 1;
    }
    line
}

/// Resolve 1-based source line for a bytecode PC using the compiler's statement PC map.
#[inline(never)]
pub fn line_for_pc(st: &ScriptState, pc: u16) -> u8 {
    let n = (st.line_map_len as usize).min(MAX_LINE_MAP);
    let mut i = n;
    while i > 0 {
        i -= 1;
        if (unsafe { *st.line_pcs.get_unchecked(i) } as u16) <= pc {
            return unsafe { *st.line_nums.get_unchecked(i) };
        }
    }
    0
}
pub const RES_FOR_STEP: u8 = 9;
pub const RES_COMPOUND: u8 = 10;

pub const MAX_CF: usize = 6;
pub const MAX_GFX_CMDS: usize = 8;

#[derive(Clone, Copy)]
#[repr(C)]
pub struct GfxCmd {
    pub op: u8,
    pub col: u8,
    pub x: i16,
    pub y: i16,
    pub p2: i16,
    pub p3: i32,
}
pub const CF_IF: u8 = 1;
pub const CF_ELSE: u8 = 2;
pub const CF_WHILE: u8 = 3;
pub const CF_REPEAT: u8 = 4;
pub const CF_FOR: u8 = 5;
pub const CF_FUNC: u8 = 6;

#[inline(always)]
pub fn cstr_len(buf: &[u8]) -> usize {
    let mut n = 0usize;
    while n < buf.len() && byte_at(buf, n) != 0 {
        n += 1;
    }
    n
}

#[inline(always)]
pub fn dither_rect(api: &KrxApiTable, x: i16, y: i16, w: i16, h: i16, progress: u8) {
    api.fill_rect_dither(x, y, w, h, progress);
}

#[inline(always)]
pub fn win_slot(st: &ScriptState, idx: u8) -> usize {
    (idx.wrapping_sub(st.win_base) as usize) & (WIN_SCRIPTS - 1)
}

/// First visible item index for the current List (4 rows) or Grid (2x2 = 4 cards) viewport.
#[inline(always)]
pub fn visible_top_idx(st: &ScriptState) -> u8 {
    if st.layout_mode != 0 {
        let rows = (st.count + 1) >> 1;
        let row = st.sel >> 1;
        row.saturating_sub(1).min(rows.saturating_sub(2)) << 1
    } else {
        st.sel.saturating_sub(1).min(st.count.saturating_sub(4))
    }
}

/// Build a flat sandboxed data path `/user/<name>.dat` using existing `/user/` (zero new folders,
/// max 10-char name, no path traversal, isolated from `.ch`/`.vfo`/`.ct`/`.zn`).
#[inline(never)]
pub fn build_flat_data_path(path_buf: &mut [u8], name: &[u8]) -> usize {
    if name.is_empty() || name.len() > 10 {
        return 0;
    }
    let mut i = 0usize;
    while i < name.len() {
        let b = byte_at(name, i);
        if b == b'/' || b == b'\\' || b == b'.' {
            return 0;
        }
        i += 1;
    }
    let p = copy_bytes(path_buf, 0, b"/user/");
    let p = copy_bytes(path_buf, p, name);
    copy_bytes(path_buf, p, b".dat")
}

#[inline(never)]
pub fn build_script_path(st: &mut ScriptState, slot: usize) -> usize {
    let mut p = copy_bytes(&mut st.path_buf, 0, b"/user/scripts/");
    let name = unsafe { st.names.get_unchecked(slot.min(WIN_SCRIPTS - 1)) };
    let mut k = 0usize;
    while k < 16 && p < st.path_buf.len() {
        let b = byte_at(name, k);
        if b == 0 {
            break;
        }
        set_byte(&mut st.path_buf, p, b);
        p += 1;
        k += 1;
    }
    p
}

#[inline(never)]
pub fn con_push_line(st: &mut ScriptState, line: &[u8]) {
    // Scroll lines up if full
    if (st.con_count as usize) >= MAX_CON_LINES {
        let mut r = 0usize;
        while r + 1 < MAX_CON_LINES {
            let mut c = 0usize;
            while c < CON_COLS {
                let b = unsafe { *st.con_lines.get_unchecked(r + 1).get_unchecked(c) };
                unsafe { *st.con_lines.get_unchecked_mut(r).get_unchecked_mut(c) = b };
                c += 1;
            }
            r += 1;
        }
        st.con_count = (MAX_CON_LINES - 1) as u8;
    }
    let row = st.con_count as usize;
    let dst = unsafe { st.con_lines.get_unchecked_mut(row) };
    fill_bytes(dst, 0);
    let n = line.len().min(CON_COLS - 1);
    let mut i = 0usize;
    while i < n {
        set_byte(dst, i, byte_at(line, i));
        i += 1;
    }
    st.con_count += 1;
}

#[inline(never)]
pub fn set_err(st: &mut ScriptState, msg: &[u8]) {
    st.vm_state = VM_ERR;
    st.gfx_mode = 0;
    con_push_line(st, subslice(msg, 0, msg.len().min(CON_COLS - 1)));
}

#[repr(C, align(4))]
pub struct ScriptState {
    pub names: [[u8; 16]; WIN_SCRIPTS],
    pub perms: [u8; WIN_SCRIPTS],
    pub count: u8,
    pub win_base: u8,
    pub sel: u8,
    pub view: u8,
    pub scanned: u8,
    pub gfx_cnt: u8,
    pub edit_line: u8,
    pub edit_lines_total: u8,
    pub perm_sel: u8,
    pub vm_state: u8,
    pub gfx_mode: u8,
    pub last_key: u8,
    pub con_count: u8,
    pub con_top: u8,
    pub wait_key: u8,
    pub layout_mode: u8,
    pub sel_mask: u8,
    pub m_down: u8,
    /// 1 = a held EXIT already left line-edit mode; swallow its trailing release.
    pub exit_eaten: u8,
    pub edit_col: u8,
    pub edit_sub: u8,
    pub edit_t9_mode: u8,
    pub tap_key: u8,
    pub tap_idx: u8,
    pub hud_y: i8,
    pub hud_target: i8,
    pub hud_timer: u8,
    pub tap_ms: u16,
    pub edit_key: u8,
    pub src_dirty: u8,
    pub active_perms: u8,
    pub sp: u8,
    pub var_count: u8,
    pub func_count: u8,
    pub call_depth: u8,
    pub cur_y: i16,
    pub target_y: i16,
    pub pc: u16,
    pub code_len: u16,
    pub str_len: u16,
    pub src_len: u16,
    pub cmp_pos: u16,
    pub cmp_err: u8,
    pub cmp_phase: u8,
    pub cmp_resume: u8,
    pub cmp_slot: u8,
    pub cmp_aux: u16,
    pub cf_sp: u8,
    pub cf_kind: [u8; MAX_CF],
    pub cf_a: [u16; MAX_CF],
    pub cf_b: [u16; MAX_CF],
    pub cf_c: [u8; MAX_CF],
    /// Optional `for` step variable slot per control-flow frame (`0` = default step `+1`).
    pub cf_step: [u8; MAX_CF],
    /// Per-loop `break` patch chain (operand addresses linked through JMP operands; 0 = empty).
    pub cf_brk: [u16; MAX_CF],
    pub wait_ms: u16,
    pub tick_ctr: u16,
    pub held_dir: i8,
    pub repeat_ms: u8,
    pub bi_id: u8,
    pub bi_argc: u8,
    pub bi_args: [i32; 5],
    pub rng_state: u32,
    pub var_hashes: [u16; MAX_VARS],
    pub vars: [i32; MAX_VARS],
    pub func_hashes: [u16; MAX_FUNCS],
    pub func_pcs: [u16; MAX_FUNCS],
    pub func_param_base: [u8; MAX_FUNCS],
    pub func_param_cnt: [u8; MAX_FUNCS],
    pub ret_pcs: [u16; MAX_CALL_DEPTH],
    pub stack: [i32; MAX_STACK],
    pub path_buf: [u8; 32],
    pub scratch: [u8; 8],
    pub str_pool: [u8; MAX_STRS],
    pub code: [u8; MAX_CODE],
    pub src: [u8; MAX_SRC],
    pub con_lines: [[u8; CON_COLS]; MAX_CON_LINES],
    pub gfx_cmds: [GfxCmd; MAX_GFX_CMDS],
    pub sizes: [u16; WIN_SCRIPTS],
    pub icons: [u8; WIN_SCRIPTS],
    pub previews: [[u8; 8]; WIN_SCRIPTS],
    pub err_line: u8,
    pub undo_len: u8,
    pub undo_dirty: u8,
    pub line_map_len: u8,
    pub line_pcs: [u8; MAX_LINE_MAP],
    pub line_nums: [u8; MAX_LINE_MAP],
    /// Dynamic 12-element Lua array/table (`tbl.tget`/`tset`/`tpush`/`tpop`/`tlen`/`tclr`).
    pub arr_len: u8,
    pub ev_kind: u8,
    pub ev_key: u8,
    pub ev_flags: u8,
    pub ev_payload: u32,
    pub arr: [i32; MAX_ARR],
}

// ── Shared bytecode emitters (PAGE_COMPILE / PAGE_BLOCK / PAGE_EXPR) ──

#[inline(never)]
pub fn fail(st: &mut ScriptState, code: u8) {
    if st.cmp_err == 0 {
        st.cmp_err = code;
        st.cmp_phase = CMP_DONE;
        st.vm_state = VM_ERR;
    }
}

#[inline(never)]
pub fn emit(st: &mut ScriptState, b: u8) {
    let cl = st.code_len as usize;
    if cl < MAX_CODE {
        set_byte(&mut st.code, cl, b);
        st.code_len = (cl + 1) as u16;
    } else {
        fail(st, 1);
    }
}

#[inline(never)]
pub fn emit2(st: &mut ScriptState, a: u8, b: u8) {
    emit(st, a);
    emit(st, b);
}

#[inline(never)]
pub fn emit_op16(st: &mut ScriptState, op: u8, v: u16) {
    emit(st, op);
    emit2(st, (v & 0xFF) as u8, (v >> 8) as u8);
}

#[inline(never)]
pub fn patch_here(st: &mut ScriptState, at: u16) {
    let a = at as usize;
    let v = st.code_len;
    if a + 1 < MAX_CODE {
        set_byte(&mut st.code, a, (v & 0xFF) as u8);
        set_byte(&mut st.code, a + 1, (v >> 8) as u8);
    }
}

#[inline(never)]
pub fn patch_chain(st: &mut ScriptState, mut ch: u16) {
    while ch != 0 {
        let a = ch as usize;
        let next = (byte_at(&st.code, a) as u16) | ((byte_at(&st.code, a + 1) as u16) << 8);
        patch_here(st, ch);
        ch = next;
    }
}

#[inline(never)]
pub fn cf_pop(st: &mut ScriptState) -> usize {
    if st.cf_sp == 0 {
        fail(st, 4);
        return MAX_CF;
    }
    st.cf_sp -= 1;
    st.cf_sp as usize
}

#[inline(never)]
pub fn need_expr(st: &mut ScriptState, resume: u8) -> u32 {
    st.cmp_resume = resume;
    st.cmp_phase = CMP_EXPR;
    1
}

#[inline(never)]
pub fn cf_push(st: &mut ScriptState, kind: u8, a: u16, b: u16, c: u8) {
    let sp = st.cf_sp as usize;
    if sp < MAX_CF {
        unsafe {
            *st.cf_kind.get_unchecked_mut(sp) = kind;
            *st.cf_a.get_unchecked_mut(sp) = a;
            *st.cf_b.get_unchecked_mut(sp) = b;
            *st.cf_c.get_unchecked_mut(sp) = c;
            *st.cf_step.get_unchecked_mut(sp) = 0;
            *st.cf_brk.get_unchecked_mut(sp) = 0;
        }
        st.cf_sp = (sp + 1) as u8;
    } else {
        fail(st, 8);
    }
}
