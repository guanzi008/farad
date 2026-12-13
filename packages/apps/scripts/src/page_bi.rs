//! P1 v2 Block 7 (`PAGE_BI`): Full Sandboxed Lua Standard Library (`gfx.*`, `sys.*`, `rf.*`, `math.*`, `print`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, KrxRadioState,
    Op, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;

const BI_PERM: [u8; 27] = [
    PERM_CONSOLE, PERM_CONSOLE,
    PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX, PERM_GFX,
    PERM_INPUT, 0,
    PERM_AUDIO, PERM_AUDIO,
    PERM_SYS, PERM_SYS, PERM_SYS, 0,
    PERM_SYS, PERM_SYS, PERM_SYS,
    PERM_SYS, PERM_SYS, PERM_SYS, 0,
    PERM_INPUT, PERM_INPUT, PERM_SYS, PERM_SYS,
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

fn exec_bi(api: &KrxApiTable, st: &mut ScriptState) {
    let bi = st.bi_id;
    let n = (st.bi_argc as usize).min(5);
    if bi >= 27 {
        return;
    }
    let req = unsafe { *BI_PERM.get_unchecked(bi as usize) };
    if req != 0 && (st.active_perms & req) == 0 {
        st.vm_state = VM_ERR;
        return;
    }
    if req == PERM_GFX {
        st.gfx_mode = 1;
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
        BI_RSSI => {
            let mut rs_u = core::mem::MaybeUninit::<KrxRadioState>::uninit();
            let rs = unsafe { rs_u.assume_init_mut() };
            let _ = api.call_op(
                Op::RfVfo,
                sub::rf_vfo::STATE as usize,
                (rs as *mut KrxRadioState) as usize,
                0,
            );
            ret = rs.rssi_dbm as i32;
        }
        BI_TUNE => {
            let _ = api.call_op(Op::RfTune, (a0 as u32).saturating_mul(1000) as usize, 0, 12_500);
        }
        BI_ABS => ret = a0.abs(),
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

#[inline(never)]
fn render_console(api: &KrxApiTable, st: &ScriptState) {
    const VM_STATES: &[u8] = b"Ready\0Running\0Done\0Error\0";
    if st.vm_state == VM_ERR && st.con_count == 0 {
        api.draw_text(64, 32, b"Script Error", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    } else if st.con_count == 0 {
        api.draw_text(
            64,
            32,
            if st.vm_state == VM_RUNNING { b"Running..." } else { b"(no output)" },
            FONT_TOMTHUMB,
            COLOR_FILL,
            ALIGN_CENTER,
        );
    } else {
        let top = (st.con_top as usize).min(st.con_count.saturating_sub(1) as usize);
        let vis = (st.con_count as usize).saturating_sub(top).min(6);
        let mut r = 0usize;
        while r < vis {
            let line = unsafe { st.con_lines.get_unchecked(top + r) };
            let len = cstr_len(line);
            api.draw_text(
                3,
                16 + (r as i16) * 7,
                subslice(line, 0, len.min(26)),
                FONT_TOMTHUMB,
                COLOR_FILL,
                ALIGN_LEFT,
            );
            r += 1;
        }
        if st.con_count > 6 {
            api.draw_scrollbar(125, 10, 42, (top as u16) * 7, (st.con_count as u16) * 7, 42);
        }
    }
    api.fill_rect(0, 54, 128, 10, COLOR_CLEAR);
    api.draw_line(0, 54, 127, 54, COLOR_FILL);
    api.draw_text(
        3,
        61,
        nth_packed_slice(VM_STATES, st.vm_state.min(3)),
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_LEFT,
    );
    draw_key_badge_right(
        api,
        126,
        56,
        b"EXIT",
        if st.vm_state == VM_RUNNING { b"Stop" } else { b"Back" },
    );
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    if cmd == 1 {
        render_console(api, st);
    } else {
        exec_bi(api, st);
    }
    1
}

krx_entry!(page_entry);
