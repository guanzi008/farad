//! P1 v2 Block 11 (`PAGE_BLOCK`): Block-closing statements for the Lua compiler.
//!
//! `PAGE_COMPILE` yields here with `CMP_BLOCK` for `end` / `else` / `elseif` / `until` / `break`
//! (keyword hash in `cmp_aux`) and for the post-`until` condition (`cmp_resume == RES_UNTIL`).
//! Loops keep a per-frame `cf_brk` patch chain so `break` emits a single forward `JMP`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn step_block(st: &mut ScriptState) -> u32 {
    st.cmp_phase = CMP_STMT;
    if st.cmp_resume == RES_UNTIL {
        st.cmp_resume = RES_NONE;
        emit_op16(st, OP_JZ, st.cmp_aux);
        let sp = cf_pop(st);
        if sp < MAX_CF {
            patch_chain(st, unsafe { *st.cf_brk.get_unchecked(sp) });
        }
        return 1;
    }
    let h = st.cmp_aux;
    match h {
        0x6F1C => {
            // end
            let sp = cf_pop(st);
            if sp >= MAX_CF {
                return 0;
            }
            let k = unsafe { *st.cf_kind.get_unchecked(sp) };
            let a = unsafe { *st.cf_a.get_unchecked(sp) };
            let b = unsafe { *st.cf_b.get_unchecked(sp) };
            let c = unsafe { *st.cf_c.get_unchecked(sp) };
            if k == CF_IF {
                if a != 0 {
                    patch_here(st, a);
                }
                patch_chain(st, b);
            } else if k == CF_WHILE || k == CF_FOR {
                if k == CF_FOR {
                    let ivar = c & 0x0F;
                    let step_v = c >> 4;
                    emit2(st, OP_LOAD, ivar);
                    if step_v != 0 {
                        emit2(st, OP_LOAD, step_v);
                    } else {
                        emit(st, OP_PUSH_1);
                    }
                    emit(st, OP_ADD);
                    emit2(st, OP_STORE, ivar);
                }
                emit_op16(st, OP_JMP, a);
                patch_here(st, b);
                patch_chain(st, unsafe { *st.cf_brk.get_unchecked(sp) });
            } else if k == CF_FUNC {
                emit(st, OP_PUSH_0);
                emit(st, OP_RET);
                patch_here(st, a);
            }
        }
        0x4C6E | 0x2DDD => {
            // else / elseif
            let sp = cf_pop(st);
            if sp >= MAX_CF {
                return 0;
            }
            let jz_at = unsafe { *st.cf_a.get_unchecked(sp) };
            let old_ch = unsafe { *st.cf_b.get_unchecked(sp) };
            let at = st.code_len + 1;
            emit_op16(st, OP_JMP, old_ch);
            patch_here(st, jz_at);
            if h == 0x4C6E {
                cf_push(st, CF_IF, 0, at, 0);
            } else {
                st.cmp_aux = at;
                return need_expr(st, RES_IF);
            }
        }
        0x8031 => {
            // until: the REPEAT frame stays open until RES_UNTIL patches its breaks
            let sp = st.cf_sp as usize;
            if sp == 0 {
                fail(st, 4);
                return 0;
            }
            st.cmp_aux = unsafe { *st.cf_a.get_unchecked(sp - 1) };
            return need_expr(st, RES_UNTIL);
        }
        0x9F4A => {
            // break: link a forward JMP into the innermost loop's patch chain
            let mut i = st.cf_sp as usize;
            loop {
                if i == 0 {
                    fail(st, ERR_SYNTAX);
                    return 0;
                }
                i -= 1;
                let k = unsafe { *st.cf_kind.get_unchecked(i) };
                if k == CF_FUNC {
                    i = 0;
                } else if k >= CF_WHILE {
                    break;
                }
            }
            let at = st.code_len + 1;
            emit_op16(st, OP_JMP, unsafe { *st.cf_brk.get_unchecked(i) });
            unsafe { *st.cf_brk.get_unchecked_mut(i) = at };
        }
        _ => {}
    }
    1
}

fn page_entry(_cmd: u32, _api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut ScriptState) };
    step_block(st)
}

krx_entry!(page_entry);
