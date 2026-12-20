//! P1 v2 Block 9 (`PAGE_DBG`): Script Console Renderer (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
    nth_packed_slice,
};
use shared::*;

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &*(arg as *const ScriptState) };
    const VM_STATES: &[u8] = b"Ready\0Running\0Done\0Error\0";
    if st.con_count == 0 {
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
                subslice(line, 0, len.min(CON_COLS)),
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
    1
}

krx_entry!(page_entry);
