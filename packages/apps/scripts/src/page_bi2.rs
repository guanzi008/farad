//! P1 v2 Block 12 (`PAGE_BI2`): Extended Lua Standard Library (`rf.sweep`/`bin`/`ptt`,
//! `ui.toast`/`title`, `sys.wake`/`bt_tx`/`bt_rx`, flat `/data/` `fs.append`/`exists`/`del`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxRadioState, KrxSweepReq, Op, krx_entry, prop, sub};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;
const COPROC_PORT: usize = 2 << 8;

/// Permission table for builtins `36..57` (`bi - 36`).
const BI2_PERM: [u8; 21] = [
    PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX, // 36..39: bar, circle, icon, invert
    PERM_SYS, 0, PERM_SYS,                  // 40..42: sweep, bin, ptt
    PERM_GFX, PERM_GFX,                     // 43..44: toast, title
    0, PERM_SYS,                            // 45..46: time, wake
    PERM_FS, PERM_FS, PERM_FS,              // 47..49: append, exists, del
    0, 0, 0, 0, 0,                          // 50..54: band, bor, bxor, shl, shr
    PERM_SYS, PERM_SYS,                     // 55..56: bt_tx, bt_rx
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

fn exec_bi2(api: &KrxApiTable, st: &mut ScriptState) {
    let bi = st.bi_id;
    if bi < 36 || bi >= 57 {
        return;
    }
    let req = unsafe { *BI2_PERM.get_unchecked((bi - 36) as usize) };
    if req != 0 && (st.active_perms & req) == 0 {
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
    let mut ret: i32 = 0;
    match bi {
        BI_BAR | BI_CIRCLE | BI_ICON | BI_INVERT => {
            st.gfx_mode = 1;
            let idx = st.gfx_cnt as usize;
            if idx < MAX_GFX_CMDS {
                let (p2, p3, col) = if bi == BI_BAR {
                    (a2 as i16, (a3 & 0xFF) | (a4.clamp(0, 100) << 8), kern_sdk::COLOR_FILL)
                } else if bi == BI_INVERT {
                    (a2 as i16, a3, kern_sdk::COLOR_INVERT)
                } else {
                    (a2 as i16, 0, if st.bi_argc >= 4 { (a3 & 7) as u8 } else { kern_sdk::COLOR_FILL })
                };
                unsafe {
                    *st.gfx_cmds.get_unchecked_mut(idx) = GfxCmd {
                        op: bi,
                        col,
                        x: a0 as i16,
                        y: a1 as i16,
                        p2,
                        p3,
                    };
                }
                st.gfx_cnt = (idx + 1) as u8;
            }
        }
        BI_TIME => ret = api.ticks_ms() as i32,
        BI_BAND => ret = a0 & a1,
        BI_BOR => ret = a0 | a1,
        BI_BXOR => ret = a0 ^ a1,
        BI_SHL => ret = a0.wrapping_shl((a1 & 31) as u32),
        BI_SHR => ret = ((a0 as u32).wrapping_shr((a1 & 31) as u32)) as i32,
        BI_SWEEP => {
            // rf.sweep(start_khz, step_hz, count) -> sweeps up to 11 bins into st.con_lines[last], returns peak dBm
            let cnt = (a2 as u16).clamp(1, 11);
            let mut bins = [-130i16; 11];
            let req_s = KrxSweepReq {
                out_rssi: bins.as_mut_ptr(),
                start_hz: (a0 as u32).saturating_mul(1000),
                step_hz: (a1 as u32).max(1250),
                count: cnt,
                _pad: 0,
            };
            let _ = api.call_op(
                Op::RfBulk,
                sub::rf_bulk::SWEEP as usize,
                (&req_s as *const KrxSweepReq) as usize,
                0,
            );
            let mut peak = -130i16;
            let dst = unsafe { st.con_lines.get_unchecked_mut(MAX_CON_LINES - 1) };
            let mut i = 0usize;
            while i < 11 {
                let v = unsafe { *bins.get_unchecked(i) };
                if i < (cnt as usize) && v > peak {
                    peak = v;
                }
                let le = v.to_le_bytes();
                set_byte(dst, i * 2, le[0]);
                set_byte(dst, i * 2 + 1, le[1]);
                i += 1;
            }
            ret = peak as i32;
        }
        BI_BIN => {
            let idx = (a0 as usize).min(10);
            let src = unsafe { st.con_lines.get_unchecked(MAX_CON_LINES - 1) };
            let v = i16::from_le_bytes([byte_at(src, idx * 2), byte_at(src, idx * 2 + 1)]);
            ret = v as i32;
        }
        BI_PTT => {
            let mut rs_u = core::mem::MaybeUninit::<KrxRadioState>::uninit();
            let rs = unsafe { rs_u.assume_init_mut() };
            let _ = api.call_op(
                Op::RfVfo,
                sub::rf_vfo::STATE as usize,
                (rs as *mut KrxRadioState) as usize,
                0,
            );
            ret = i32::from(rs.ptt_active != 0);
        }
        BI_TOAST => {
            let mut tmp = [0u8; 12];
            let msg = val_slice(api, &st.str_pool, a0, &mut tmp);
            let ms = if st.bi_argc >= 2 { (a1 as u16).clamp(200, 3000) } else { 900 };
            api.show_toast(msg, ms);
        }
        BI_TITLE => {
            let mut tmp = [0u8; 12];
            let s = val_slice(api, &st.str_pool, a0, &mut tmp);
            set_title(api, subslice(s, 0, s.len().min(16)));
        }
        BI_WAKE => {
            let _ = api.prop_set(prop::BL_WAKE, 1);
        }
        BI_FS_APPEND => {
            let name = str_arg(&st.str_pool, a0);
            let plen = build_flat_data_path(&mut st.path_buf, name);
            if plen > 0 {
                let mut buf = [0u8; 128];
                let cur = api.read_file(subslice(&st.path_buf, 0, plen), &mut buf).min(114);
                let mut tmp = [0u8; 12];
                let line = val_slice(api, &st.str_pool, a1, &mut tmp);
                let mut pos = copy_bytes(&mut buf, cur, subslice(line, 0, line.len().min(126 - cur)));
                if pos < 128 {
                    set_byte(&mut buf, pos, b'\n');
                    pos += 1;
                }
                ret = i32::from(api.write_file(subslice(&st.path_buf, 0, plen), subslice(&buf, 0, pos)));
            }
        }
        BI_FS_EXISTS => {
            let name = str_arg(&st.str_pool, a0);
            let plen = build_flat_data_path(&mut st.path_buf, name);
            if plen > 0 {
                let mut b = [0u8; 1];
                ret = i32::from(api.read_file(subslice(&st.path_buf, 0, plen), &mut b) > 0);
            }
        }
        BI_FS_DEL => {
            let name = str_arg(&st.str_pool, a0);
            let plen = build_flat_data_path(&mut st.path_buf, name);
            if plen > 0 {
                ret = i32::from(api.remove_file(subslice(&st.path_buf, 0, plen)));
            }
        }
        BI_BT_TX => {
            let s = str_arg(&st.str_pool, a0);
            ret = api.call_op(
                Op::IoSerial,
                (sub::io_serial::WRITE as usize) | COPROC_PORT,
                s.as_ptr() as usize,
                s.len(),
            ) as i32;
        }
        BI_BT_RX => {
            let mut b = [0u8; 1];
            let got = api.call_op(
                Op::IoSerial,
                (sub::io_serial::READ as usize) | COPROC_PORT,
                b.as_mut_ptr() as usize,
                1,
            );
            ret = if got > 0 { b[0] as i32 } else { -1 };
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
    exec_bi2(api, unsafe { &mut *(arg as *mut ScriptState) });
    1
}

krx_entry!(page_entry);
