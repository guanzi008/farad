//! P1 v2 Block 10 (`PAGE_GFX`): Script framebuffer replay (rects, text, lines incl. userland
//! diagonal rasterizer) split out so `PAGE_VM` stays a pure interpreter block.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry, sub};
use shared::*;

const STR_TAG: i32 = 0x4000_0000;

#[inline(never)]
fn udiv_mod(api: &KrxApiTable, num: u32, den: u32) -> (u32, u32) {
    if den == 0 {
        return (0, 0);
    }
    let q = api.call_op(Op::SysDiv, num as usize, den as usize, 0) as u32;
    (q, num.wrapping_sub(q.wrapping_mul(den)))
}

#[inline(never)]
fn replay_gfx(api: &KrxApiTable, st: &ScriptState) {
    const DRAW_OPS: [u8; 3] = [
        sub::gfx_draw::FILL_RECT,
        sub::gfx_draw::RECT,
        sub::gfx_draw::FILL_RECT,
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
        } else if cmd.op == BI_LINE {
            api.draw_line(cmd.x, cmd.y, cmd.p2 as i16, cmd.p3 as i16, cmd.col);
        } else if cmd.op >= BI_PIXEL && cmd.op < BI_LINE {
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

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    replay_gfx(api, unsafe { &*(arg as *const ScriptState) });
    1
}

krx_entry!(page_entry);
