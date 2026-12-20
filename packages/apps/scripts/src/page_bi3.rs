//! P1 v2 Block 14 (`PAGE_BI3`): Complete Lua Stdlib Math/Trig/Bits/Strings/Hardware (`<= 2,048 B`).
//!
//! Builtins `57..72`: `math.sqrt`, `math.sin`, `math.cos`, `math.map`, `math.pow`, `math.sign`,
//! `bit.bnot`, `bit.btest`, `bit.bset`, `bit.bclr`, `str.len`, `str.byte`, `str.cmp`,
//! `rf.vfo`, `sys.temp`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxRadioState, KrxSysInfo, Op, krx_entry, prop, sub};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;

/// 19-point quarter-wave sine LUT (`0°..=90°` in `5°` steps, scaled `×1000`, linear interp).
const SIN_LUT: [u16; 19] = [
    0, 87, 174, 259, 342, 423, 500, 574, 643, 707, 766, 819, 866, 906, 940, 966, 985, 996, 1000,
];

#[inline(never)]
fn str_arg<'a>(pool: &'a [u8], v: i32) -> &'a [u8] {
    if (v & STR_TAG) != 0 {
        let off = ((v >> 8) & 0xFF) as usize;
        let end = (off + ((v & 0xFF) as usize)).min(MAX_STRS);
        subslice(pool, off, end)
    } else {
        b""
    }
}

#[inline(never)]
fn sdiv(api: &KrxApiTable, num: i32, den: i32) -> i32 {
    if den == 0 {
        return 0;
    }
    let neg = (num < 0) ^ (den < 0);
    let q = api.call_op(Op::SysDiv, num.unsigned_abs() as usize, den.unsigned_abs() as usize, 0) as i32;
    if neg { q.wrapping_neg() } else { q }
}

#[inline(never)]
fn sin_deg_1000(api: &KrxApiTable, mut deg: i32) -> i32 {
    let q = sdiv(api, deg, 360);
    deg -= q * 360;
    if deg < 0 {
        deg += 360;
    }
    let neg = deg >= 180;
    if neg {
        deg -= 180;
    }
    if deg > 90 {
        deg = 180 - deg;
    }
    let idx = sdiv(api, deg, 5).clamp(0, 18) as usize;
    let rem = deg - (idx as i32) * 5;
    let v0 = unsafe { *SIN_LUT.get_unchecked(idx) } as i32;
    let v = if idx < 18 && rem > 0 {
        let v1 = unsafe { *SIN_LUT.get_unchecked(idx + 1) } as i32;
        v0 + sdiv(api, (v1 - v0) * rem, 5)
    } else {
        v0
    };
    if neg { -v } else { v }
}

#[inline(never)]
fn isqrt(n: i32) -> i32 {
    if n <= 0 {
        return 0;
    }
    let mut x = n as u32;
    let mut r = 0u32;
    let mut bit = 1u32 << 30;
    while bit > x {
        bit >>= 2;
    }
    while bit != 0 {
        if x >= r + bit {
            x -= r + bit;
            r = (r >> 1) + bit;
        } else {
            r >>= 1;
        }
        bit >>= 2;
    }
    r as i32
}

fn exec_bi3(api: &KrxApiTable, st: &mut ScriptState) {
    let bi = st.bi_id;
    if bi < 57 || bi >= BI_COUNT {
        return;
    }
    if bi >= BI_VFO && bi <= BI_CAPS && (st.active_perms & PERM_SYS) == 0 {
        st.cmp_err = ERR_PERM;
        st.err_line = line_for_pc(st, st.pc.saturating_sub(1));
        st.gfx_mode = 0;
        st.vm_state = VM_ERR;
        return;
    }
    let (a0, a1, a2, a3, a4) = (
        st.bi_args[0],
        st.bi_args[1],
        st.bi_args[2],
        st.bi_args[3],
        st.bi_args[4],
    );
    let ret: i32 = match bi {
        BI_SQRT => isqrt(a0),
        BI_SIN => sin_deg_1000(api, a0),
        BI_COS => sin_deg_1000(api, a0.wrapping_add(90)),
        BI_MAP => {
            let span = a2.wrapping_sub(a1);
            if span == 0 {
                a3
            } else {
                a3.wrapping_add(sdiv(api, a0.wrapping_sub(a1).wrapping_mul(a4.wrapping_sub(a3)), span))
            }
        }
        BI_POW => {
            if a1 < 0 {
                0
            } else {
                let mut acc = 1i32;
                let mut base = a0;
                let mut e = (a1 as u32).min(30);
                while e > 0 {
                    if (e & 1) != 0 {
                        acc = acc.wrapping_mul(base);
                    }
                    base = base.wrapping_mul(base);
                    e >>= 1;
                }
                acc
            }
        }
        BI_SIGN => if a0 > 0 { 1 } else if a0 < 0 { -1 } else { 0 },
        BI_BNOT => !a0,
        BI_BTEST => i32::from(((a0 as u32) >> ((a1 & 31) as u32)) & 1 != 0),
        BI_BSET => a0 | (1i32 << ((a1 & 31) as u32)),
        BI_BCLR => a0 & !(1i32 << ((a1 & 31) as u32)),
        BI_STRLEN => str_arg(&st.str_pool, a0).len() as i32,
        BI_STRBYTE => {
            let s = str_arg(&st.str_pool, a0);
            let idx = (a1 - 1) as usize; // Lua 1-based indexing
            if a1 >= 1 && idx < s.len() { byte_at(s, idx) as i32 } else { 0 }
        }
        BI_STRCMP => {
            let sa = str_arg(&st.str_pool, a0);
            let sb = str_arg(&st.str_pool, a1);
            let mut eq = sa.len() == sb.len();
            let mut i = 0usize;
            while eq && i < sa.len() {
                if byte_at(sa, i) != byte_at(sb, i) {
                    eq = false;
                }
                i += 1;
            }
            if eq { 0 } else { 1 }
        }
        BI_VFO => {
            let mut rs_u = core::mem::MaybeUninit::<KrxRadioState>::uninit();
            let rs = unsafe { rs_u.assume_init_mut() };
            let _ = api.call_op(
                Op::RfVfo,
                sub::rf_vfo::STATE as usize,
                (rs as *mut KrxRadioState) as usize,
                0,
            );
            rs.active_vfo as i32
        }
        BI_TEMP => api.prop_get(prop::MCU_TEMP) as i8 as i32,
        BI_SNR..=BI_MIC => {
            const PROP_MAP: [u8; 17] = [
                prop::RF_SNR,
                prop::RF_NOISE,
                prop::RF_GLITCH,
                prop::RF_MODULATION,
                prop::RF_BANDWIDTH,
                prop::RF_SQUELCH,
                prop::RF_MONITOR,
                prop::RF_CTCSS_SCAN,
                prop::RF_AF_FREQ,
                prop::RF_AF_AMP,
                prop::CHARGING,
                prop::USB_CONNECTED,
                prop::KEY_LOCKED,
                prop::BACKLIGHT_COLOR,
                prop::BACKLIGHT_MAX,
                prop::VOLUME,
                prop::AUD_MIC_LEVEL,
            ];
            let pid = unsafe { *PROP_MAP.get_unchecked((bi - BI_SNR) as usize) };
            if st.bi_argc >= 1 {
                i32::from(api.prop_set(pid, a0 as u8))
            } else {
                api.call_op(Op::SysProp, pid as usize, 0, 0) as i32
            }
        }
        BI_CAPS => {
            let mut si = core::mem::MaybeUninit::<KrxSysInfo>::zeroed();
            if api.sys_info(unsafe { si.assume_init_mut() }) {
                unsafe { si.assume_init_ref() }.flags as i32
            } else {
                0
            }
        }
        BI_TGET => {
            let i = a0 as usize;
            if a0 >= 0 && i < MAX_ARR {
                unsafe { *st.arr.get_unchecked(i) }
            } else {
                0
            }
        }
        BI_TSET => {
            let i = a0 as usize;
            if a0 >= 0 && i < MAX_ARR {
                unsafe { *st.arr.get_unchecked_mut(i) = a1 };
                if (i as u8) >= st.arr_len {
                    st.arr_len = (i + 1) as u8;
                }
                1
            } else {
                0
            }
        }
        BI_TPUSH => {
            let n = st.arr_len as usize;
            if n < MAX_ARR {
                unsafe { *st.arr.get_unchecked_mut(n) = a0 };
                st.arr_len = (n + 1) as u8;
                st.arr_len as i32
            } else {
                0
            }
        }
        BI_TPOP => {
            if st.arr_len > 0 {
                st.arr_len -= 1;
                unsafe { *st.arr.get_unchecked(st.arr_len as usize) }
            } else {
                0
            }
        }
        BI_TLEN => st.arr_len as i32,
        BI_TCLR => {
            st.arr_len = 0;
            0
        }
        _ => 0,
    };
    let sp = st.sp as usize;
    if sp < MAX_STACK {
        unsafe { *st.stack.get_unchecked_mut(sp) = ret };
        st.sp = (sp + 1) as u8;
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    exec_bi3(api, unsafe { &mut *(arg as *mut ScriptState) });
    1
}

krx_entry!(page_entry);
