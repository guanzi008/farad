//! P1 v2 Block 0 (`PAGE_FAT`): Full KernFS v2.1 Hierarchical FAT16 Sector Synthesizer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, prop};
use shared::*;

const DIR_PATHS: &[u8] = b"/user/\0/pref/\0/apps/\0/sys/\0/user/media/\0/user/scripts/\0";
const DIR_FAT_NAMES: &[u8] =
    b"USER       PREF       APPS       SYS        MEDIA      SCRIPTS    ";

#[inline(never)]
fn nth_dir_path(idx: usize) -> &'static [u8] {
    let mut p = 0usize;
    let mut cur = 0usize;
    while p < DIR_PATHS.len() {
        let mut q = p;
        while q < DIR_PATHS.len() && byte_at(DIR_PATHS, q) != 0 {
            q += 1;
        }
        if cur == idx {
            return subslice(DIR_PATHS, p, q);
        }
        p = q + 1;
        cur += 1;
    }
    b"/user/"
}

#[inline(never)]
fn wr16(buf: &mut [u8], off: usize, v: u16) {
    set_byte(buf, off, (v & 0xFF) as u8);
    set_byte(buf, off + 1, (v >> 8) as u8);
}

#[inline(never)]
fn wr32(buf: &mut [u8], off: usize, v: u32) {
    wr16(buf, off, v as u16);
    wr16(buf, off + 2, (v >> 16) as u16);
}

#[inline(never)]
fn format_83(src: &[u8], dst: &mut [u8], off: usize) {
    let mut i = 0usize;
    while i < 11 {
        set_byte(dst, off + i, b' ');
        i += 1;
    }
    let mut dot = 13usize;
    let mut len = 0usize;
    while len < 13 && byte_at(src, len) != 0 {
        if byte_at(src, len) == b'.' {
            dot = len;
        }
        len += 1;
    }
    let mut k = 0usize;
    while k < dot.min(len).min(8) {
        let c = byte_at(src, k);
        set_byte(dst, off + k, if c >= b'a' && c <= b'z' { c - 32 } else { c });
        k += 1;
    }
    if dot < len {
        let mut e = 0usize;
        while e < 3 && dot + 1 + e < len {
            let c = byte_at(src, dot + 1 + e);
            set_byte(dst, off + 8 + e, if c >= b'a' && c <= b'z' { c - 32 } else { c });
            e += 1;
        }
    }
}

#[inline(never)]
fn emit_dir_ent(buf: &mut [u8], slot: usize, name11: &[u8], attr: u8, clust: u16, sz: u32) {
    let off = slot << 5;
    let _ = copy_bytes(buf, off, subslice(name11, 0, 11));
    set_byte(buf, off + 11, attr);
    wr16(buf, off + 26, clust);
    wr32(buf, off + 28, sz);
}

#[inline(never)]
fn synth_sector(api: &KrxApiTable, st: &mut MscState, lba: u32) {
    fill_bytes(&mut st.sec_buf, 0);
    if lba == 0 {
        let _ = copy_bytes(&mut st.sec_buf, 0, &[0xEB, 0x3C, 0x90]);
        let _ = copy_bytes(&mut st.sec_buf, 3, b"FARAD   ");
        wr16(&mut st.sec_buf, 11, 512);
        set_byte(&mut st.sec_buf, 13, SECTORS_PER_CLUSTER as u8);
        wr16(&mut st.sec_buf, 14, 1);
        set_byte(&mut st.sec_buf, 16, 1);
        wr16(&mut st.sec_buf, 17, 32);
        wr16(&mut st.sec_buf, 19, TOTAL_SECTORS as u16);
        set_byte(&mut st.sec_buf, 21, 0xF8);
        wr16(&mut st.sec_buf, 22, FAT_SECTORS as u16);
        wr16(&mut st.sec_buf, 24, 32);
        wr16(&mut st.sec_buf, 26, 2);
        set_byte(&mut st.sec_buf, 38, 0x29);
        wr32(&mut st.sec_buf, 39, 0x4B45_524E);
        let _ = copy_bytes(&mut st.sec_buf, 43, b"FARAD      ");
        let _ = copy_bytes(&mut st.sec_buf, 54, b"FAT16   ");
        set_byte(&mut st.sec_buf, 510, 0x55);
        set_byte(&mut st.sec_buf, 511, 0xAA);
        return;
    }
    if lba >= FAT_START_LBA && lba < ROOT_START_LBA {
        let fat_sec = (lba - FAT_START_LBA) as usize;
        let base = fat_sec << 8;
        if fat_sec == 0 {
            wr16(&mut st.sec_buf, 0, 0xFFF8);
            wr16(&mut st.sec_buf, 2, 0xFFFF);
            let mut c = FIRST_DIR_CLUST as usize;
            while c <= STATUS_CLUST as usize {
                wr16(&mut st.sec_buf, c << 1, 0xFFFF);
                c += 1;
            }
        }
        let mut f = 0usize;
        while f < st.file_count as usize {
            let sc = unsafe { *st.start_clust.get_unchecked(f) } as usize;
            let ncl = ((unsafe { *st.sizes.get_unchecked(f) } + 2047) >> 11).max(1) as usize;
            let mut c = 0usize;
            while c < ncl {
                let cl = sc + c;
                if cl >= base && cl < base + 256 {
                    wr16(&mut st.sec_buf, (cl - base) << 1, if c + 1 < ncl { (cl + 1) as u16 } else { 0xFFFF });
                }
                c += 1;
            }
            f += 1;
        }
        return;
    }
    if lba == ROOT_START_LBA {
        emit_dir_ent(&mut st.sec_buf, 0, b"FARAD      ", 0x08, 0, 0);
        let mut d = 0usize;
        while d < NUM_DIRS {
            emit_dir_ent(
                &mut st.sec_buf,
                1 + d,
                subslice(DIR_FAT_NAMES, d * 11, d * 11 + 11),
                0x10,
                FIRST_DIR_CLUST + d as u16,
                0,
            );
            d += 1;
        }
        emit_dir_ent(&mut st.sec_buf, 1 + NUM_DIRS, b"STATUS  TXT", 0x20, STATUS_CLUST, 64);
        return;
    }
    if lba >= DATA_START_LBA {
        let rel = lba - DATA_START_LBA;
        let clust = (rel >> 2) as u16 + 2;
        if clust == STATUS_CLUST && (rel & 3) == 0 {
            fill_bytes(&mut st.sec_buf, b' ');
            let p = copy_bytes(&mut st.sec_buf, 0, b"FARAD STORAGE\nBattery: ");
            let p = push_u16_dec(&mut st.sec_buf, p, api.prop_get(prop::BATT_PCT) as u16, 1);
            let p = copy_bytes(&mut st.sec_buf, p, b"% (");
            let p = push_u16_dec(&mut st.sec_buf, p, api.prop_get(prop::BATT_MV) as u16, 1);
            let p = copy_bytes(&mut st.sec_buf, p, b" mV)\nFiles: ");
            let p = push_u16_dec(&mut st.sec_buf, p, st.file_count as u16, 1);
            let _ = copy_bytes(&mut st.sec_buf, p, b"\n");
            return;
        }
        let sub_sec = (rel & 3) as usize;
        if clust >= FIRST_DIR_CLUST && clust < STATUS_CLUST {
            let dir_id = (clust - FIRST_DIR_CLUST) as u8;
            let mut slot = 0usize;
            let mut skip = sub_sec * 16;
            if sub_sec == 0 {
                emit_dir_ent(&mut st.sec_buf, 0, b".          ", 0x10, clust, 0);
                emit_dir_ent(&mut st.sec_buf, 1, b"..         ", 0x10, 0, 0);
                slot = 2;
            } else {
                skip = skip.saturating_sub(2);
            }
            let mut f = 0usize;
            while f < st.file_count as usize && slot < 16 {
                if unsafe { *st.dirs.get_unchecked(f) } == dir_id {
                    if skip > 0 {
                        skip -= 1;
                    } else {
                        let off = slot << 5;
                        format_83(unsafe { st.names.get_unchecked(f) }, &mut st.sec_buf, off);
                        set_byte(&mut st.sec_buf, off + 11, 0x20);
                        wr16(&mut st.sec_buf, off + 26, unsafe { *st.start_clust.get_unchecked(f) });
                        wr32(&mut st.sec_buf, off + 28, unsafe { *st.sizes.get_unchecked(f) });
                        slot += 1;
                    }
                }
                f += 1;
            }
            return;
        }
        let mut f = 0usize;
        while f < st.file_count as usize {
            let sc = unsafe { *st.start_clust.get_unchecked(f) };
            let sz = unsafe { *st.sizes.get_unchecked(f) };
            let ncl = ((sz + 2047) >> 11).max(1) as u16;
            if clust >= sc && clust < sc + ncl {
                let file_off = ((clust - sc) as u32 * 2048) + ((rel & 3) * 512);
                let dir_id = unsafe { *st.dirs.get_unchecked(f) } as usize;
                let mut p = copy_bytes(&mut st.path_buf, 0, nth_dir_path(dir_id));
                let nm = unsafe { st.names.get_unchecked(f) };
                let mut k = 0usize;
                while k < 13 && byte_at(nm, k) != 0 && p < st.path_buf.len() {
                    set_byte(&mut st.path_buf, p, byte_at(nm, k));
                    p += 1;
                    k += 1;
                }
                let _ = api.read_file_at(subslice(&st.path_buf, 0, p), file_off, &mut st.sec_buf);
                return;
            }
            f += 1;
        }
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut MscState) };
    synth_sector(api, st, st.cur_lba);
    1
}

krx_entry!(page_entry);
