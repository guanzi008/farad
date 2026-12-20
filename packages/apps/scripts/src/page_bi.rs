//! P1 v2 Block 7 (`PAGE_BI`): Full Sandboxed Lua Standard Library (`gfx.*`, `sys.*`, `rf.*`, `math.*`, `print`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxRadioState, Op, krx_entry, prop, sub};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;

const BI_PERM: [u8; BI_COUNT as usize] = [
    PERM_CONSOLE, PERM_CONSOLE,
    PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX,
    PERM_INPUT, 0,
    PERM_AUDIO, PERM_AUDIO,
    PERM_SYS, PERM_SYS, PERM_SYS, 0,
    PERM_SYS, PERM_SYS, PERM_SYS,
    PERM_SYS, PERM_SYS, PERM_SYS, 0,
    PERM_INPUT, PERM_INPUT, PERM_SYS, PERM_SYS,
    0, 0, 0,
    PERM_SYS, PERM_SYS,
    PERM_AUDIO, PERM_AUDIO,
    PERM_FS, PERM_FS,
];

#[inline(never)]
fn build_data_path(path_buf: &mut [u8], name: &[u8]) -> usize {
    if name.is_empty() || name.len() > 12 {
        return 0;
    }
    let mut i = 0usize;
    while i < name.len() {
        let b = byte_at(name, i);
        if b == b'/' || b == b'\\' || b == b'.' && i + 1 < name.len() && byte_at(name, i + 1) == b'.' {
            return 0;
        }
        i += 1;
    }
    let p = copy_bytes(path_buf, 0, b"/user/scripts/data/");
    copy_bytes(path_buf, p, name)
}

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
fn udiv_mod(api: &KrxApiTable, num: u32, den: u32) -> (u32, u32) {
    if den == 0 {
        return (0, 0);
    }
    let q = api.call_op(Op::SysDiv, num as usize, den as usize, 0) as u32;
    (q, num.wrapping_sub(q.wrapping_mul(den)))
}

#[inline(never)]
fn val_slice<'a>(api: &KrxApiTable, pool: &'a [u8], v: i32, tmp: &'a mut [u8; 12]) -> &'a [u8] {
    if (v & STR_TAG) != 0 {
        str_arg(pool, v)
    } else {
        let mut p = 12usize;
        let mut u = v.unsigned_abs();
        loop {
            p -= 1;
            let (q, r) = udiv_mod(api, u, 10);
            set_byte(tmp, p, b'0' + (r as u8));
            u = q;
            if u == 0 || p <= 1 {
                break;
            }
        }
        if v < 0 {
            p -= 1;
            set_byte(tmp, p, b'-');
        }
        subslice(tmp, p, 12)
    }
}

fn exec_bi(api: &KrxApiTable, st: &mut ScriptState) {
    let bi = st.bi_id;
    let n = (st.bi_argc as usize).min(5);
    if bi >= BI_COUNT {
        return;
    }
    let req = unsafe { *BI_PERM.get_unchecked(bi as usize) };
    if req != 0 && (st.active_perms & req) == 0 {
        st.cmp_err = ERR_PERM;
        st.err_line = line_for_pc(st, st.pc.saturating_sub(1));
        st.gfx_mode = 0;
        st.vm_state = VM_ERR;
        return;
    }
    if req == PERM_GFX {
        st.gfx_mode = 1;
    }
    let (a0, a1, a2) = (st.bi_args[0], st.bi_args[1], st.bi_args[2]);
    let mut ret: i32 = 0;
    match bi {
        BI_PRINT => {
            if (st.con_count as usize) >= MAX_CON_LINES {
                let mut r = 1usize;
                while r < MAX_CON_LINES {
                    let mut c = 0usize;
                    while c < CON_COLS {
                        unsafe {
                            *st.con_lines.get_unchecked_mut(r - 1).get_unchecked_mut(c) =
                                *st.con_lines.get_unchecked(r).get_unchecked(c);
                        }
                        c += 1;
                    }
                    r += 1;
                }
                st.con_count = (MAX_CON_LINES - 1) as u8;
            }
            let row = st.con_count as usize;
            st.con_count += 1;
            if st.con_count > 6 {
                st.con_top = st.con_count - 6;
            }
            let dst = unsafe { st.con_lines.get_unchecked_mut(row) };
            let mut p = 0usize;
            let mut i = 0usize;
            while i < n && p + 1 < CON_COLS {
                if i > 0 {
                    set_byte(dst, p, b' ');
                    p += 1;
                }
                let mut tmp = [0u8; 12];
                let s = val_slice(api, &st.str_pool, unsafe { *st.bi_args.get_unchecked(i) }, &mut tmp);
                p = copy_bytes(dst, p, subslice(s, 0, s.len().min(CON_COLS - 1 - p)));
                i += 1;
            }
            set_byte(dst, p, 0);
        }
        BI_CLS => {
            st.con_count = 0;
            st.con_top = 0;
            st.gfx_mode = 0;
        }
        BI_BEEP => api.play_beep(a0 as u8),
        BI_TORCH | BI_PROP_SET => {
            let (pid, val) = if bi == BI_TORCH {
                (prop::FLASHLIGHT, u8::from(a0 != 0))
            } else {
                (a0 as u8, a1 as u8)
            };
            ret = i32::from(api.prop_set(pid, val));
        }
        BI_PROP | BI_BATT | BI_MV => {
            let pid = if bi == BI_BATT {
                prop::BATT_PCT
            } else if bi == BI_MV {
                prop::BATT_MV
            } else {
                a0 as u8
            };
            ret = api.prop_get(pid) as i32;
        }
        BI_TICK => ret = st.tick_ctr as i32,
        BI_RAND => {
            st.rng_state = st.rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
            ret = udiv_mod(api, st.rng_state, a0 as u32).1 as i32;
        }
        BI_LAUNCH => ret = i32::from(api.launch_pkg(str_arg(&st.str_pool, a0))),
        BI_HANDOFF => ret = i32::from(api.ipc_handoff_put(a0 as u8, str_arg(&st.str_pool, a1))),
        BI_FREQ => {
            let hz = api.call_op(Op::SysProp, prop::RF_FREQ as usize, 0, 0) as u32;
            ret = udiv_mod(api, hz, 1000).0 as i32;
        }
        BI_RSSI | BI_SQL => {
            let mut rs_u = core::mem::MaybeUninit::<KrxRadioState>::uninit();
            let rs = unsafe { rs_u.assume_init_mut() };
            let _ = api.call_op(
                Op::RfVfo,
                sub::rf_vfo::STATE as usize,
                (rs as *mut KrxRadioState) as usize,
                0,
            );
            ret = if bi == BI_RSSI {
                rs.rssi_dbm as i32
            } else {
                i32::from(rs.squelch_open != 0)
            };
        }
        BI_TUNE => {
            let _ = api.call_op(Op::RfTune, (a0 as u32).saturating_mul(1000) as usize, 0, 12_500);
        }
        BI_ABS => ret = a0.abs(),
        BI_MIN => ret = a0.min(a1),
        BI_MAX => ret = a0.max(a1),
        BI_CLAMP => ret = a0.clamp(a1, a2),
        BI_TONE => {
            let hz = (a0 as usize).clamp(100, 4000);
            let ms = (a1 as usize).clamp(10, 2000);
            let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | (hz << 8), ms, 0);
        }
        BI_DTMF => {
            let code = (a0 as usize) & 0x0F;
            let ms = (a1 as usize).clamp(20, 500);
            let _ = api.call_op(Op::RfTune, (sub::rf_tune::DTMF as usize) | (code << 8), ms, 0);
        }
        BI_FS_READ => {
            let name = str_arg(&st.str_pool, a0);
            let plen = build_data_path(&mut st.path_buf, name);
            if plen > 0 {
                let mut buf = [0u8; 16];
                let got = api.read_file(subslice(&st.path_buf, 0, plen), &mut buf);
                if got > 0 {
                    // Parse signed decimal integer from sandboxed data file
                    let mut p = 0usize;
                    let neg = byte_at(&buf, 0) == b'-';
                    if neg {
                        p = 1;
                    }
                    let mut v: i32 = 0;
                    while p < got {
                        let c = byte_at(&buf, p);
                        if c < b'0' || c > b'9' {
                            break;
                        }
                        v = v.wrapping_mul(10).wrapping_add((c - b'0') as i32);
                        p += 1;
                    }
                    ret = if neg { v.wrapping_neg() } else { v };
                }
            }
        }
        BI_FS_WRITE => {
            let name = str_arg(&st.str_pool, a0);
            let plen = build_data_path(&mut st.path_buf, name);
            if plen > 0 {
                let mut tmp = [0u8; 12];
                let data = val_slice(api, &st.str_pool, a1, &mut tmp);
                ret = i32::from(api.write_file(subslice(&st.path_buf, 0, plen), data));
            }
        }
        BI_PIN_R => ret = api.call_op(Op::IoBus, sub::io_bus::GPIO_GET as usize, a0 as usize, 0) as i32,
        BI_PIN_W => {
            let _ = api.call_op(
                Op::IoBus,
                sub::io_bus::GPIO_SET as usize,
                a0 as usize,
                usize::from(a1 != 0),
            );
        }
        _ => {}
    }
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
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    exec_bi(api, st);
    1
}

krx_entry!(page_entry);
