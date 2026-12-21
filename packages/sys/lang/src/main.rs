//! Farad Language Picker (`/apps/lang.mod`).
//!
//! Hooks into Settings -> Language via `settings.language`.
//! - Zero resident MCU Flash and zero SRAM overhead when closed.
//! - Non-blocking incremental scan of `/user/lang/*.lng` on `KRX_EV_TICK` with progress bar.
//! - Resolves `__LANG_ASCII__` display names from both raw and `FLAG_BPE` compressed `LNG1` packs.
//! - Materializes `/pref/lang.active` as flat `LNG1` so lean firmware needs 0 BPE code.
//! - Writes `/pref/system.cfg` at canonical `SystemConfig` offsets (`lang_active @ 5`,
//!   `lang_path @ 44`, `crc32 @ 76`) with hardware CRC-32 and reloads live (zero reboot).
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_CENTER, COLOR_FILL, FONT_MUMATRIX, KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK,
    KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START, KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxDirEntry,
    KrxEvent, KrxWidget, Op, icon, key, krx_entry, sub,
    util::{byte_at, copy_bytes, set_byte, set_status_title, subslice, subslice_mut},
};

const MAX_LANGS: usize = 16;
const VISIBLE_ROWS: u8 = 4;
const ROW_H: i16 = 12;
const LIST_Y: i16 = 11;

const LNG1_IDENT: u32 = 0x4C4E_4731; // "LNG1"
const LANG_FLAG_BPE: u8 = 1 << 2;
const BPE_DICT_BYTES: usize = 96;
const LANG_ASCII_HASH: u32 = 0xA0F4_EFCD; // fnv1a_32("__LANG_ASCII__")

// Canonical `SystemConfig` (`80 B`, `src/firmware/src/config/system.rs`) byte offsets.
const SYS_CFG_LEN: usize = 80;
const OFF_ACTIVE: usize = 5;
const OFF_PATH: usize = 44;
const OFF_CRC: usize = 76;

#[derive(Clone, Copy)]
#[repr(C)]
struct LangEntry {
    file: [u8; 16],
    label: [u8; 14],
    file_len: u8,
    label_len: u8,
}

impl LangEntry {
    const EMPTY: Self = Self {
        file: [0; 16],
        label: [0; 14],
        file_len: 0,
        label_len: 0,
    };
}

#[repr(C)]
struct State {
    count: u8,
    sel: u8,
    top: u8,
    active_idx: u8,
    cur_active: u8,
    scan_done: u8,
    cur_path_len: u8,
    _pad: u8,
    scan_off: u16,
    cur_path: [u8; 32],
    scratch: [u8; 128],
    out_buf: [u8; 128],
    items: [LangEntry; MAX_LANGS],
}

static mut STATE: State = State {
    count: 0,
    sel: 0,
    top: 0,
    active_idx: 0,
    cur_active: 0,
    scan_done: 0,
    cur_path_len: 0,
    _pad: 0,
    scan_off: 0,
    cur_path: [0; 32],
    scratch: [0; 128],
    out_buf: [0; 128],
    items: [LangEntry::EMPTY; MAX_LANGS],
};

#[inline(always)]
fn state_mut() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

#[inline(always)]
fn r16(p: &[u8], off: usize) -> u16 {
    (byte_at(p, off) as u16) | ((byte_at(p, off + 1) as u16) << 8)
}

#[inline(always)]
fn r32_le(p: &[u8], off: usize) -> u32 {
    (byte_at(p, off) as u32)
        | ((byte_at(p, off + 1) as u32) << 8)
        | ((byte_at(p, off + 2) as u32) << 16)
        | ((byte_at(p, off + 3) as u32) << 24)
}

#[inline(always)]
fn r32_be(p: &[u8], off: usize) -> u32 {
    ((byte_at(p, off) as u32) << 24)
        | ((byte_at(p, off + 1) as u32) << 16)
        | ((byte_at(p, off + 2) as u32) << 8)
        | (byte_at(p, off + 3) as u32)
}

fn cstr_len(s: &[u8], max: usize) -> usize {
    let lim = s.len().min(max);
    let mut i = 0usize;
    while i < lim && byte_at(s, i) != 0 {
        i += 1;
    }
    i
}

fn eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0usize;
    while i < a.len() {
        if byte_at(a, i) != byte_at(b, i) {
            return false;
        }
        i += 1;
    }
    true
}

fn is_lng(name: &[u8]) -> bool {
    let n = name.len();
    n >= 5
        && byte_at(name, n - 4) == b'.'
        && byte_at(name, n - 3) == b'l'
        && byte_at(name, n - 2) == b'n'
        && byte_at(name, n - 1) == b'g'
}

fn build_lang_path(dst: &mut [u8; 32], name: &[u8]) -> usize {
    let p = copy_bytes(dst, 0, b"/user/lang/");
    let take = name.len().min(20);
    let end = copy_bytes(dst, p, subslice(name, 0, take));
    if end < dst.len() {
        set_byte(dst, end, 0);
    }
    end
}

#[inline(always)]
fn bpe_token_index(b: u8) -> i8 {
    if (0x01..=0x09).contains(&b) {
        (b - 0x01) as i8
    } else if (0x0B..=0x1F).contains(&b) {
        (9 + (b - 0x0B)) as i8
    } else if b == 0x7F {
        30
    } else if b == 0xC0 || b == 0xC1 {
        (31 + (b - 0xC0)) as i8
    } else if (0xF5..=0xFD).contains(&b) {
        (33 + (b - 0xF5)) as i8
    } else {
        -1
    }
}

#[inline(never)]
fn bpe_expand(dict: &[u8], src: &[u8], out: &mut [u8]) -> usize {
    let mut stk = [0u8; 16];
    let mut w = 0usize;
    let mut i = 0usize;
    while i < src.len() {
        let mut sp = 1usize;
        set_byte(&mut stk, 0, byte_at(src, i));
        while sp > 0 {
            sp -= 1;
            let c = byte_at(&stk, sp);
            let tidx = bpe_token_index(c);
            if tidx >= 0 {
                let p = (tidx as usize) << 1;
                if p + 1 < BPE_DICT_BYTES && sp + 2 <= stk.len() {
                    set_byte(&mut stk, sp, byte_at(dict, p + 1));
                    set_byte(&mut stk, sp + 1, byte_at(dict, p));
                    sp += 2;
                    continue;
                }
            }
            if w >= out.len() {
                return w;
            }
            set_byte(out, w, c);
            w += 1;
        }
        i += 1;
    }
    w
}

#[inline(never)]
fn read_pack_label(
    api: &KrxApiTable,
    st: &mut State,
    path: &[u8],
    hdr: &[u8; 16],
    out: &mut [u8; 14],
) -> usize {
    let cnt = r16(hdr, 6) as u32;
    if cnt == 0 {
        return 0;
    }
    let is_bpe = (byte_at(hdr, 13) & LANG_FLAG_BPE) != 0;
    let idx_base: u32 = if is_bpe { 16 + BPE_DICT_BYTES as u32 } else { 16 };
    let mut lo = 0u32;
    let mut hi = cnt;
    let mut ent = [0u8; 8];
    let mut found = false;
    while lo < hi {
        let mid = (lo + hi) >> 1;
        if api.read_file_at(path, idx_base + (mid << 3), &mut ent) != 8 {
            return 0;
        }
        let h = r32_le(&ent, 0);
        if h == LANG_ASCII_HASH {
            found = true;
            break;
        }
        if h < LANG_ASCII_HASH {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    let n = byte_at(&ent, 7) as usize;
    if !found || n == 0 {
        return 0;
    }
    let soff = (r16(&ent, 4) as u32) | ((byte_at(&ent, 6) as u32) << 16);
    let off = idx_base + (cnt << 3) + soff;
    if is_bpe {
        if n > 32 {
            return 0;
        }
        if api.read_file_at(path, 16, subslice_mut(&mut st.scratch, 0, BPE_DICT_BYTES))
            != BPE_DICT_BYTES
        {
            return 0;
        }
        if api.read_file_at(
            path,
            off,
            subslice_mut(&mut st.scratch, BPE_DICT_BYTES, BPE_DICT_BYTES + n),
        ) != n
        {
            return 0;
        }
        let dict = subslice(&st.scratch, 0, BPE_DICT_BYTES);
        let raw = subslice(&st.scratch, BPE_DICT_BYTES, BPE_DICT_BYTES + n);
        return bpe_expand(dict, raw, out);
    }
    let take = n.min(out.len());
    if api.read_file_at(path, off, subslice_mut(out, 0, take)) == take {
        take
    } else {
        0
    }
}

fn init_scan(api: &KrxApiTable, st: &mut State) {
    st.count = 0;
    st.sel = 0;
    st.top = 0;
    st.active_idx = 0;
    st.cur_active = 0;
    st.scan_done = 0;
    st.scan_off = 0;
    st.cur_path_len = 0;

    if api.read_file_at(b"/pref/system.cfg", 0, subslice_mut(&mut st.scratch, 0, SYS_CFG_LEN))
        >= SYS_CFG_LEN
    {
        st.cur_active = byte_at(&st.scratch, OFF_ACTIVE);
        let path_slice = subslice(&st.scratch, OFF_PATH, OFF_PATH + 32);
        let plen = cstr_len(path_slice, 31);
        let _ = copy_bytes(&mut st.cur_path, 0, subslice(path_slice, 0, plen));
        st.cur_path_len = plen as u8;
    }

    let en = &mut st.items[0];
    en.file_len = 0;
    en.label_len = copy_bytes(&mut en.label, 0, b"English") as u8;
    st.count = 1;
    set_status_title(api, b"Language");
}

#[inline(never)]
fn scan_step(api: &KrxApiTable, st: &mut State) {
    let mut de = [KrxDirEntry {
        name: [0; 24],
        size: 0,
        is_dir: 0,
        _pad: 0,
        ino: 0,
    }; 1];
    let mut full = [0u8; 32];
    let mut hdr = [0u8; 16];

    let mut step = 0u8;
    while step < 2 && st.scan_done == 0 {
        if (st.count as usize) >= MAX_LANGS {
            st.scan_done = 1;
            break;
        }
        if api.list_dir_page(b"/user/lang", st.scan_off as u32, &mut de) == 0 {
            st.scan_done = 1;
            break;
        }
        st.scan_off = st.scan_off.wrapping_add(1);
        step += 1;
        if de[0].is_dir != 0 {
            continue;
        }
        let nlen = cstr_len(&de[0].name, 16);
        let name = subslice(&de[0].name, 0, nlen);
        if !is_lng(name) {
            continue;
        }
        let flen = build_lang_path(&mut full, name);
        let fpath = subslice(&full, 0, flen);
        if api.read_file_at(fpath, 0, &mut hdr) != 16 {
            continue;
        }
        if r32_be(&hdr, 0) != LNG1_IDENT || r16(&hdr, 4) < 0x0100 {
            continue;
        }

        let mut lbl = [0u8; 14];
        let mut ln = read_pack_label(api, st, fpath, &hdr, &mut lbl);
        if ln == 0 {
            let stem = (nlen - 4).min(14);
            ln = copy_bytes(&mut lbl, 0, subslice(name, 0, stem));
            if ln > 0 {
                let c0 = byte_at(&lbl, 0);
                if (b'a'..=b'z').contains(&c0) {
                    set_byte(&mut lbl, 0, c0 - 32);
                }
            }
        }

        let idx = st.count as usize;
        let e = &mut st.items[idx];
        e.file_len = copy_bytes(&mut e.file, 0, name) as u8;
        e.label_len = copy_bytes(&mut e.label, 0, subslice(&lbl, 0, ln)) as u8;

        if st.cur_active != 0
            && eq_bytes(subslice(&st.cur_path, 0, st.cur_path_len as usize), fpath)
        {
            st.active_idx = st.count;
            st.sel = st.count;
        }
        st.count += 1;
    }

    if st.scan_done != 0 && st.sel >= VISIBLE_ROWS {
        st.top = st.sel - (VISIBLE_ROWS - 1);
    }
}

fn step_sel(st: &mut State, dir: i8) {
    if st.count <= 1 {
        return;
    }
    if dir < 0 {
        st.sel = if st.sel == 0 { st.count - 1 } else { st.sel - 1 };
    } else {
        st.sel = if st.sel + 1 >= st.count { 0 } else { st.sel + 1 };
    }
    if st.sel < st.top {
        st.top = st.sel;
    }
    if st.sel >= st.top + VISIBLE_ROWS {
        st.top = st.sel - (VISIBLE_ROWS - 1);
    }
}

const ACTIVE_LANG_PATH: &[u8] = b"/pref/lang.active";

/// Flush buffered bytes to `/pref/lang.active` when full or finishing a pass.
#[inline(never)]
fn flush_active_buf(api: &KrxApiTable, buf: &[u8; 128], len: &mut usize) -> bool {
    if *len == 0 {
        return true;
    }
    let ok = api.append_file(ACTIVE_LANG_PATH, subslice(buf, 0, *len));
    *len = 0;
    ok
}

#[inline(never)]
fn push_active_bytes(api: &KrxApiTable, buf: &mut [u8; 128], len: &mut usize, data: &[u8]) -> bool {
    let mut off = 0usize;
    while off < data.len() {
        let room = buf.len() - *len;
        let take = (data.len() - off).min(room);
        let _ = copy_bytes(buf, *len, subslice(data, off, off + take));
        *len += take;
        off += take;
        if *len == buf.len() && !flush_active_buf(api, buf, len) {
            return false;
        }
    }
    true
}

/// Materialize selected `.lng` pack as an uncompressed flat `LNG1` table at `/pref/lang.active`
/// so lean firmware needs 0 BPE code. Uses 128 B batched writes to avoid per-entry Flash wear/lag.
#[inline(never)]
fn materialize_active_pack(api: &KrxApiTable, st: &mut State, src_path: &[u8]) -> bool {
    let mut hdr = [0u8; 16];
    if api.read_file_at(src_path, 0, &mut hdr) != 16 {
        return false;
    }
    let cnt = r16(&hdr, 6) as u32;
    if cnt == 0 {
        return false;
    }
    let is_bpe = (byte_at(&hdr, 13) & LANG_FLAG_BPE) != 0;
    if !is_bpe {
        let total = api.call_op(
            Op::FsMeta,
            sub::fs_meta::SIZE as usize,
            src_path.as_ptr() as usize,
            src_path.len(),
        ) as u32;
        if !api.write_file(ACTIVE_LANG_PATH, &hdr) {
            return false;
        }
        let mut off = 16u32;
        while off < total {
            let n = (total - off).min(128) as usize;
            if api.read_file_at(src_path, off, subslice_mut(&mut st.scratch, 0, n)) != n {
                return false;
            }
            if !api.append_file(ACTIVE_LANG_PATH, subslice(&st.scratch, 0, n)) {
                return false;
            }
            off += n as u32;
        }
        return true;
    }

    if api.read_file_at(src_path, 16, subslice_mut(&mut st.scratch, 0, BPE_DICT_BYTES))
        != BPE_DICT_BYTES
    {
        return false;
    }
    let src_idx_base: u32 = 16 + BPE_DICT_BYTES as u32;
    let src_pool_base: u32 = src_idx_base + (cnt << 3);

    let f13 = byte_at(&hdr, 13) & !LANG_FLAG_BPE;
    set_byte(&mut hdr, 13, f13);
    if !api.write_file(ACTIVE_LANG_PATH, &hdr) {
        return false;
    }

    let mut ent = [0u8; 8];
    let mut raw = [0u8; 64];
    let mut out_pool = [0u8; 64];
    let mut out_len = 0usize;
    let mut dst_soff = 0u32;
    let mut i = 0u32;
    while i < cnt {
        if api.read_file_at(src_path, src_idx_base + (i << 3), &mut ent) != 8 {
            return false;
        }
        let n = byte_at(&ent, 7) as usize;
        let soff = (r16(&ent, 4) as u32) | ((byte_at(&ent, 6) as u32) << 16);
        let mut dec_len = 0usize;
        if n > 0
            && n <= 64
            && api.read_file_at(src_path, src_pool_base + soff, subslice_mut(&mut raw, 0, n)) == n
        {
            let dict = subslice(&st.scratch, 0, BPE_DICT_BYTES);
            dec_len = bpe_expand(dict, subslice(&raw, 0, n), &mut out_pool);
        }
        set_byte(&mut ent, 4, dst_soff as u8);
        set_byte(&mut ent, 5, (dst_soff >> 8) as u8);
        set_byte(&mut ent, 6, (dst_soff >> 16) as u8);
        set_byte(&mut ent, 7, dec_len as u8);
        if !push_active_bytes(api, &mut st.out_buf, &mut out_len, &ent) {
            return false;
        }
        dst_soff += dec_len as u32;
        i += 1;
    }
    if !flush_active_buf(api, &st.out_buf, &mut out_len) {
        return false;
    }

    i = 0;
    while i < cnt {
        if api.read_file_at(src_path, src_idx_base + (i << 3), &mut ent) != 8 {
            return false;
        }
        let n = byte_at(&ent, 7) as usize;
        let soff = (r16(&ent, 4) as u32) | ((byte_at(&ent, 6) as u32) << 16);
        if n > 0
            && n <= 64
            && api.read_file_at(src_path, src_pool_base + soff, subslice_mut(&mut raw, 0, n)) == n
        {
            let dict = subslice(&st.scratch, 0, BPE_DICT_BYTES);
            let dec_len = bpe_expand(dict, subslice(&raw, 0, n), &mut out_pool);
            if dec_len > 0
                && !push_active_bytes(
                    api,
                    &mut st.out_buf,
                    &mut out_len,
                    subslice(&out_pool, 0, dec_len),
                )
            {
                return false;
            }
        }
        i += 1;
    }
    flush_active_buf(api, &st.out_buf, &mut out_len)
}

#[inline(never)]
fn apply_selection(api: &KrxApiTable, st: &mut State) {
    if st.scan_done == 0 || st.sel >= st.count {
        return;
    }
    let mut full = [0u8; 32];
    let flen = if st.sel == 0 {
        let _ = api.remove_file(ACTIVE_LANG_PATH);
        0
    } else {
        let e = st.items[st.sel as usize];
        let flen = build_lang_path(&mut full, subslice(&e.file, 0, e.file_len as usize));
        if !materialize_active_pack(api, st, subslice(&full, 0, flen)) {
            api.show_toast(b"Save failed", 1000);
            return;
        }
        flen
    };

    if api.read_file_at(b"/pref/system.cfg", 0, subslice_mut(&mut st.scratch, 0, SYS_CFG_LEN))
        < SYS_CFG_LEN
    {
        api.show_toast(b"Config error", 1000);
        return;
    }
    if st.sel == 0 {
        set_byte(&mut st.scratch, OFF_ACTIVE, 0);
    } else {
        set_byte(&mut st.scratch, OFF_ACTIVE, 1);
        let mut k = 0usize;
        while k < 32 {
            set_byte(&mut st.scratch, OFF_PATH + k, 0);
            k += 1;
        }
        let _ = copy_bytes(&mut st.scratch, OFF_PATH, subslice(&full, 0, flen));
    }
    // Repair byte 40 (`custom_model[8]`) if an older C `lang.mod` previously clobbered it with 0x01.
    if byte_at(&st.scratch, 40) == 1 {
        set_byte(&mut st.scratch, 40, b' ');
    }

    let crc = api.crc32(subslice(&st.scratch, 0, OFF_CRC));
    set_byte(&mut st.scratch, OFF_CRC, crc as u8);
    set_byte(&mut st.scratch, OFF_CRC + 1, (crc >> 8) as u8);
    set_byte(&mut st.scratch, OFF_CRC + 2, (crc >> 16) as u8);
    set_byte(&mut st.scratch, OFF_CRC + 3, (crc >> 24) as u8);

    if api.write_file(b"/pref/system.cfg", subslice(&st.scratch, 0, SYS_CFG_LEN)) {
        let _ = api.call_op(Op::SysQuery, sub::sys_query::RELOAD as usize, 0, 0);
        st.active_idx = st.sel;
        let e = st.items[st.sel as usize];
        api.show_toast(subslice(&e.label, 0, e.label_len as usize), 900);
    } else {
        api.show_toast(b"Save failed", 1000);
    }
}

fn render(api: &KrxApiTable, st: &State) {
    api.clear();
    if st.scan_done == 0 {
        let pct = (10u16 + st.scan_off.saturating_mul(8)).min(92) as u8;
        api.draw_text(
            64,
            28,
            b"Loading languages...",
            FONT_MUMATRIX,
            COLOR_FILL,
            ALIGN_CENTER,
        );
        api.draw_progress_bar(24, 36, 80, 7, pct, true);
        return;
    }

    let mut i = 0u8;
    while i < VISIBLE_ROWS && st.top + i < st.count {
        let idx = st.top + i;
        let e = &st.items[idx as usize];
        let w = KrxWidget {
            x: 0,
            y: LIST_Y + (i as i16) * ROW_H,
            w: 0,
            h: ROW_H as u8,
            a: u8::from(idx == st.sel),
            b: icon::FONT,
            extra: 0,
            _pad: [0; 2],
            p0: e.label.as_ptr(),
            p1: if idx == st.active_idx {
                b"Active".as_ptr()
            } else {
                core::ptr::null()
            },
            len0: e.label_len as u16,
            len1: if idx == st.active_idx { 6 } else { 0 },
        };
        let _ = api.call_op(
            Op::UiWidget,
            KRX_WIDGET_MENU_ITEM as usize,
            &w as *const KrxWidget as usize,
            0,
        );
        i += 1;
    }
    if st.count > VISIBLE_ROWS {
        api.draw_scrollbar(
            125,
            LIST_Y,
            (VISIBLE_ROWS as u8) * (ROW_H as u8),
            st.top as u16,
            st.count as u16,
            VISIBLE_ROWS as u16,
        );
    }
}

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = state_mut();
    match op {
        KRX_OP_START => {
            init_scan(api, st);
            1
        }
        KRX_OP_RENDER => {
            render(api, st);
            1
        }
        KRX_OP_EVENT if !param.is_null() => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                if st.scan_done == 0 {
                    scan_step(api, st);
                    return 1;
                }
                return 0;
            }
            if ev.kind == KRX_EV_ENCODER {
                step_sel(st, if (ev.payload as i32) < 0 { -1 } else { 1 });
                return 1;
            }
            if ev.kind == KRX_EV_KEY && (ev.payload == 0 || ev.payload == 2) {
                if ev.key == key::EXIT || st.scan_done == 0 {
                    return 0;
                }
                if ev.key == key::UP || ev.key == key::KEY2 {
                    step_sel(st, -1);
                    return 1;
                }
                if ev.key == key::DOWN || ev.key == key::KEY8 {
                    step_sel(st, 1);
                    return 1;
                }
                if ev.payload == 0 && (ev.key == key::MENU || ev.key == key::KEY5) {
                    apply_selection(api, st);
                    return 1;
                }
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
