//! P1 v2 Block 2 (`PAGE_VM`): Pure Lua Stack Bytecode Interpreter (`0 B` Resident Flash).
//!
//! Yields `2` back to `main.rs` on `OP_CALL` so `PAGE_BI` executes the full Lua stdlib
//! without nested `call_paged`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry, sub,
};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;

#[inline(always)]
fn read_u16(st: &mut ScriptState) -> u16 {
    let p = st.pc as usize;
    st.pc = (p + 2) as u16;
    (byte_at(&st.code, p) as u16) | ((byte_at(&st.code, p + 1) as u16) << 8)
}

#[inline(never)]
fn vm_err(st: &mut ScriptState, code: u8) {
    st.cmp_err = code;
    st.err_line = 0;
    st.gfx_mode = 0;
    st.vm_state = VM_ERR;
}

#[inline(always)]
fn push(st: &mut ScriptState, v: i32) {
    let sp = st.sp as usize;
    if sp < MAX_STACK {
        unsafe { *st.stack.get_unchecked_mut(sp) = v };
        st.sp = (sp + 1) as u8;
    } else {
        vm_err(st, ERR_STACK);
    }
}

#[inline(always)]
fn pop(st: &mut ScriptState) -> i32 {
    if st.sp > 0 {
        st.sp -= 1;
        unsafe { *st.stack.get_unchecked(st.sp as usize) }
    } else {
        0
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

fn step_vm(api: &KrxApiTable, st: &mut ScriptState) -> u32 {
    if st.vm_state != VM_RUNNING || st.wait_ms > 0 {
        return 0;
    }
    let mut budget = 640u16;
    let clen = st.code_len as usize;
    while budget > 0 && st.vm_state == VM_RUNNING && st.wait_ms == 0 {
        budget -= 1;
        let pc = st.pc as usize;
        if pc >= clen {
            st.vm_state = VM_DONE;
            break;
        }
        let op = byte_at(&st.code, pc);
        st.pc = (pc + 1) as u16;
        match op {
            OP_HALT => st.vm_state = VM_DONE,
            OP_PUSH_I16 => {
                let v = read_u16(st);
                push(st, v as i16 as i32);
            }
            OP_PUSH_I32 => {
                let lo = read_u16(st) as u32;
                let hi = read_u16(st) as u32;
                push(st, (lo | (hi << 16)) as i32);
            }
            OP_PUSH_STR => {
                let w = read_u16(st);
                push(st, STR_TAG | (((w & 0xFF) as i32) << 8) | ((w >> 8) as i32));
            }
            OP_LOAD | OP_STORE => {
                let slot = byte_at(&st.code, st.pc as usize) as usize;
                st.pc += 1;
                if op == OP_LOAD {
                    push(st, unsafe { *st.vars.get_unchecked(slot) });
                } else {
                    let v = pop(st);
                    unsafe { *st.vars.get_unchecked_mut(slot) = v };
                }
            }
            OP_POP => {
                let _ = pop(st);
            }
            OP_NEG | OP_NOT => {
                let a = pop(st);
                push(st, if op == OP_NEG { a.wrapping_neg() } else { i32::from(a == 0) });
            }
            OP_ADD | OP_SUB | OP_MUL | OP_DIV | OP_MOD | OP_AND | OP_OR | OP_EQ | OP_NE | OP_LT
            | OP_GT | OP_LE | OP_GE => {
                let b = pop(st);
                let a = pop(st);
                let r = match op {
                    OP_ADD => a.wrapping_add(b),
                    OP_SUB => a.wrapping_sub(b),
                    OP_MUL => a.wrapping_mul(b),
                    OP_DIV | OP_MOD => {
                        if b == 0 {
                            vm_err(st, ERR_DIV0);
                            return 1;
                        }
                        let (q, r) = udiv_mod(api, a.unsigned_abs(), b.unsigned_abs());
                        let v = if op == OP_DIV { q as i32 } else { r as i32 };
                        if (op == OP_DIV && ((a < 0) ^ (b < 0))) || (op == OP_MOD && a < 0) {
                            v.wrapping_neg()
                        } else {
                            v
                        }
                    }
                    OP_AND => i32::from(a != 0 && b != 0),
                    OP_OR => i32::from(a != 0 || b != 0),
                    OP_EQ => i32::from(a == b),
                    OP_NE => i32::from(a != b),
                    OP_LT => i32::from(a < b),
                    OP_GT => i32::from(a > b),
                    OP_LE => i32::from(a <= b),
                    _ => i32::from(a >= b),
                };
                push(st, r);
            }
            OP_JMP | OP_JZ => {
                let tgt = read_u16(st);
                if op == OP_JMP || pop(st) == 0 {
                    st.pc = tgt;
                }
            }
            OP_CALL => {
                let w = read_u16(st);
                let bi = (w & 0xFF) as u8;
                let argc = (w >> 8) as u8;
                let n = (argc as usize).min(5);
                let mut k = 0usize;
                while k < 5 {
                    unsafe { *st.bi_args.get_unchecked_mut(k) = 0 };
                    k += 1;
                }
                let mut j = n;
                while j > 0 {
                    j -= 1;
                    let v = pop(st);
                    unsafe { *st.bi_args.get_unchecked_mut(j) = v };
                }
                st.bi_id = bi;
                st.bi_argc = n as u8;
                // Hot-path GFX / timing / math builtins execute directly in PAGE_VM (0 flash faults/frame!)
                match bi {
                    BI_CLEAR => {
                        if (st.active_perms & PERM_GFX) == 0 {
                            vm_err(st, ERR_PERM);
                            return 1;
                        }
                        st.gfx_mode = 1;
                        st.gfx_cnt = 0;
                        push(st, 0);
                    }
                    BI_PIXEL | BI_RECT | BI_FILL | BI_LINE | BI_TEXT => {
                        if (st.active_perms & PERM_GFX) == 0 {
                            vm_err(st, ERR_PERM);
                            return 1;
                        }
                        st.gfx_mode = 1;
                        let idx = st.gfx_cnt as usize;
                        if idx < MAX_GFX_CMDS {
                            let (a0, a1, a2, a3, a4) = (
                                st.bi_args[0],
                                st.bi_args[1],
                                st.bi_args[2],
                                st.bi_args[3],
                                st.bi_args[4],
                            );
                            let (p2, p3, col) = if bi == BI_PIXEL {
                                (1i16, 1i32, (a2 & 1) as u8)
                            } else if bi == BI_TEXT {
                                (0i16, a2, COLOR_FILL)
                            } else {
                                (a2 as i16, a3, (a4 & 1) as u8)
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
                        push(st, 0);
                    }
                    BI_WAIT => {
                        st.wait_ms = (st.bi_args[0] as u16).min(5000);
                        push(st, 0);
                        return 1;
                    }
                    BI_KEY => {
                        let k = st.last_key as i32;
                        st.last_key = 0;
                        push(st, k);
                    }
                    BI_WAITKEY => {
                        if st.last_key != 0 {
                            let k = st.last_key as i32;
                            st.last_key = 0;
                            push(st, k);
                        } else {
                            st.wait_key = 1;
                            return 1;
                        }
                    }
                    BI_KEYS => push(st, api.call_op(Op::IoKey, sub::io_key::MATRIX as usize, 0, 0) as i32),
                    BI_TICK => push(st, st.tick_ctr as i32),
                    BI_ABS => push(st, st.bi_args[0].abs()),
                    _ => return 2,
                }
            }
            OP_UCALL => {
                let w = read_u16(st);
                let fi = (w & 0xFF) as usize;
                let argc = (w >> 8) as usize;
                let base = unsafe { *st.func_param_base.get_unchecked(fi) } as usize;
                let pcnt = unsafe { *st.func_param_cnt.get_unchecked(fi) } as usize;
                let mut k = argc;
                while k > 0 {
                    k -= 1;
                    let v = pop(st);
                    if k < pcnt && base + k < MAX_VARS {
                        unsafe { *st.vars.get_unchecked_mut(base + k) = v };
                    }
                }
                let d = st.call_depth as usize;
                if d < MAX_CALL_DEPTH {
                    unsafe { *st.ret_pcs.get_unchecked_mut(d) = st.pc };
                    st.call_depth = (d + 1) as u8;
                    st.pc = unsafe { *st.func_pcs.get_unchecked(fi) };
                } else {
                    vm_err(st, ERR_DEPTH);
                }
            }
            OP_RET => {
                if st.call_depth > 0 {
                    st.call_depth -= 1;
                    st.pc = unsafe { *st.ret_pcs.get_unchecked(st.call_depth as usize) };
                } else {
                    st.vm_state = VM_DONE;
                }
            }
            _ => vm_err(st, ERR_SYNTAX),
        }
    }
    1
}

#[inline(never)]
fn replay_gfx(api: &KrxApiTable, st: &ScriptState) {
    const DRAW_OPS: [u8; 4] = [
        sub::gfx_draw::FILL_RECT,
        sub::gfx_draw::RECT,
        sub::gfx_draw::FILL_RECT,
        sub::gfx_draw::LINE,
    ];
    let cnt = (st.gfx_cnt as usize).min(MAX_GFX_CMDS);
    let mut i = 0usize;
    while i < cnt {
        let cmd = unsafe { *st.gfx_cmds.get_unchecked(i) };
        if cmd.op == BI_TEXT {
            let v = cmd.p3;
            let mut tmp = [0u8; 12];
            let slice = if (v & STR_TAG) != 0 {
                let off = ((v >> 8) & 0xFF) as usize;
                let end = (off + ((v & 0xFF) as usize)).min(MAX_STRS);
                subslice(&st.str_pool, off, end)
            } else {
                let mut p = 12usize;
                let mut u = v.unsigned_abs();
                loop {
                    p -= 1;
                    let (q, r) = udiv_mod(api, u, 10);
                    set_byte(&mut tmp, p, b'0' + (r as u8));
                    u = q;
                    if u == 0 || p <= 1 {
                        break;
                    }
                }
                if v < 0 {
                    p -= 1;
                    set_byte(&mut tmp, p, b'-');
                }
                subslice(&tmp, p, 12)
            };
            api.draw_text(cmd.x, cmd.y, slice, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        } else if cmd.op >= BI_PIXEL && cmd.op <= BI_LINE {
            let s_op = unsafe { *DRAW_OPS.get_unchecked((cmd.op - BI_PIXEL) as usize) };
            let _ = api.call_op(
                Op::GfxDraw,
                (s_op as usize) | ((cmd.col as usize) << 8),
                (cmd.x as u16 as usize) | ((cmd.y as u16 as usize) << 16),
                (cmd.p2 as u16 as usize) | ((cmd.p3 as u16 as usize) << 16),
            );
        }
        i += 1;
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    if cmd == 1 {
        replay_gfx(api, st);
        1
    } else {
        step_vm(api, st)
    }
}

krx_entry!(page_entry);
