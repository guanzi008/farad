//! P1 Block 2 (`page_scan.rs`): Progressive Background Scanner + Single-Item Detail Reader.
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{KrxApiTable, KrxDirEntry, icon, krx_entry};
use shared::*;

#[inline(always)]
fn rd16(b: &[u8], off: usize) -> u16 {
    (byte_at(b, off) as u16) | ((byte_at(b, off + 1) as u16) << 8)
}

#[inline(always)]
fn rd32(b: &[u8], off: usize) -> u32 {
    (byte_at(b, off) as u32)
        | ((byte_at(b, off + 1) as u32) << 8)
        | ((byte_at(b, off + 2) as u32) << 16)
        | ((byte_at(b, off + 3) as u32) << 24)
}

#[inline(never)]
fn read_at(api: &KrxApiTable, path: &[u8], off: u32, dst: &mut [u8], n: usize) -> usize {
    api.read_file_at(path, off, subslice_mut(dst, 0, n))
}

fn short_name<'a>(raw: &'a [u8]) -> &'a [u8] {
    if raw.len() > 6 && byte_at(raw, 0) == b'/' {
        subslice(raw, 6, raw.len())
    } else {
        raw
    }
}

#[inline(never)]
fn scan_detail(api: &KrxApiTable, st: &mut State, dir_off: u16) {
    fill_bytes(
        unsafe {
            core::slice::from_raw_parts_mut(
                &mut st.detail as *mut PkgDetail as *mut u8,
                core::mem::size_of::<PkgDetail>(),
            )
        },
        0,
    );
    let mut ent_u = MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    if api.list_dir_page(b"/apps", dir_off as u32, core::slice::from_mut(ent)) == 0 {
        return;
    }
    let short = short_name(cstr(&ent.name));
    let mut path = [0u8; 32];
    let _ = copy_bytes(&mut path, 0, b"/apps/");
    let plen = copy_bytes(&mut path, 6, short);
    let full = subslice(&path, 0, plen);

    st.detail.size = ent.size;
    st.detail.ver = [1, 0, 0];
    st.detail.exec_type = 1;
    st.detail.profile = 0x12;
    st.detail.abi = 5;
    st.detail.icon_id = icon::APPS;
    let _ = copy_bytes(&mut st.detail.file, 0, short);
    let _ = copy_bytes(&mut st.detail.name, 0, short);

    let mut hdr = [0u8; 36];
    if read_at(api, full, 0, &mut hdr, 24) >= 16 && rd16(&hdr, 0) == 0xDEC0 {
        let mut secs = rd16(&hdr, 6);
        st.detail.crc32 = rd32(&hdr, 12);
        if byte_at(&hdr, 4) == 1 {
            st.detail.profile = 0x13;
        }
        let mut soff = 24u32;
        let mut name_off = 0u32;
        let mut icon16_off = 0u32;
        while secs > 0 && soff < 768 {
            secs -= 1;
            if read_at(api, full, soff, &mut hdr, 4) < 4 {
                break;
            }
            let sid = rd16(&hdr, 0);
            let slen = rd16(&hdr, 2) as usize;
            if slen < 4 {
                break;
            }
            let n = read_at(api, full, soff + 4, &mut hdr, (slen - 4).min(36));
            if sid == 9 && n >= 1 {
                st.detail.exec_type = byte_at(&hdr, 0);
                if n >= 12 {
                    let c = rd32(&hdr, 8);
                    st.detail.caps = c;
                    st.detail.req_caps = c;
                }
            } else if sid == 1 && n >= 25 {
                name_off = rd16(&hdr, 0) as u32;
                st.detail.ver = [byte_at(&hdr, 2), byte_at(&hdr, 3), byte_at(&hdr, 4)];
                st.detail.abi = byte_at(&hdr, 5);
                let _ = copy_bytes(&mut st.detail.author, 0, cstr(subslice(&hdr, 7, 23)));
                let ic = rd16(&hdr, 23);
                if ic < 255 {
                    st.detail.icon_id = ic as u8;
                }
            } else if sid == 2 && n >= 27 {
                let pcode = byte_at(&hdr, 26);
                if pcode >= 0x10 && pcode <= 0x13 {
                    st.detail.profile = pcode;
                }
            } else if sid == 8 {
                st.detail.signed = 1;
            } else if sid == 4 && n >= 4 {
                let mut aoff = 0usize;
                let body_len = slen - 4;
                while aoff + 4 <= body_len {
                    let mut ah = [0u8; 4];
                    if read_at(api, full, soff + 4 + aoff as u32, &mut ah, 4) < 4 {
                        break;
                    }
                    let kind = byte_at(&ah, 0);
                    let sz = byte_at(&ah, 3) as usize;
                    if kind == 2 && sz == 32 && aoff + 4 + 32 <= body_len {
                        icon16_off = soff + 8 + aoff as u32;
                        break;
                    }
                    if sz == 0 {
                        break;
                    }
                    aoff += (4 + sz + 3) & !3;
                }
            }
            soff += ((slen + 3) & !3) as u32;
        }
        if name_off >= 24 {
            let nn = read_at(api, full, name_off, &mut hdr, 15);
            let nm = cstr(subslice(&hdr, 0, nn));
            if !nm.is_empty() {
                fill_bytes(&mut st.detail.name, 0);
                let _ = copy_bytes(&mut st.detail.name, 0, nm);
            }
        }
        if icon16_off >= 24 && api.read_file_at(full, icon16_off, &mut st.detail.icon16) == 32 {
            st.detail.has_icon16 = 1;
        }
    }
}

#[inline(never)]
fn scan_step(api: &KrxApiTable, st: &mut State, budget: u8) {
    let mut ent_u = MaybeUninit::<KrxDirEntry>::uninit();
    let ent = unsafe { ent_u.assume_init_mut() };
    let mut path = [0u8; 32];
    let _ = copy_bytes(&mut path, 0, b"/apps/");
    let mut hdr = [0u8; 28];

    let mut done = 0u8;
    while done < budget && (st.dir_total as usize) < CACHE_CAP {
        let cur_off = st.scan_off;
        if api.list_dir_page(b"/apps", cur_off as u32, core::slice::from_mut(ent)) == 0 {
            st.scan_done = 1;
            return;
        }
        st.scan_off = cur_off.saturating_add(1);
        if ent.is_dir != 0 {
            continue;
        }
        let short = short_name(cstr(&ent.name));
        let plen = copy_bytes(&mut path, 6, short);
        let full = subslice(&path, 0, plen);

        let slot = unsafe { st.items.get_unchecked_mut(st.dir_total as usize) };
        fill_bytes(&mut slot.name, 0);
        let _ = copy_bytes(&mut slot.name, 0, short);
        slot.size = ent.size;
        slot.dir_off = cur_off;
        slot.exec_type = 1;
        slot.icon_id = icon::APPS;

        if read_at(api, full, 0, &mut hdr, 24) >= 16 && rd16(&hdr, 0) == 0xDEC0 {
            let mut secs = rd16(&hdr, 6);
            let mut soff = 24u32;
            let mut name_off = 0u32;
            while secs > 0 && soff < 512 {
                secs -= 1;
                if read_at(api, full, soff, &mut hdr, 4) < 4 {
                    break;
                }
                let sid = rd16(&hdr, 0);
                let slen = rd16(&hdr, 2) as usize;
                if slen < 4 {
                    break;
                }
                let n = read_at(api, full, soff + 4, &mut hdr, (slen - 4).min(26));
                if sid == 9 && n >= 1 {
                    slot.exec_type = byte_at(&hdr, 0);
                } else if sid == 1 && n >= 25 {
                    name_off = rd16(&hdr, 0) as u32;
                    let ic = rd16(&hdr, 23);
                    if ic < 255 {
                        slot.icon_id = ic as u8;
                    }
                }
                soff += ((slen + 3) & !3) as u32;
            }
            if name_off >= 24 {
                let nn = read_at(api, full, name_off, &mut hdr, 15);
                let nm = cstr(subslice(&hdr, 0, nn));
                if !nm.is_empty() {
                    fill_bytes(&mut slot.name, 0);
                    let _ = copy_bytes(&mut slot.name, 0, nm);
                }
            }
        }
        st.dir_total += 1;
        done += 1;
    }
    if (st.dir_total as usize) >= CACHE_CAP {
        st.scan_done = 1;
    }
}

fn page_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (op & 0xFF) == CMD_SCAN_DETAIL {
        scan_detail(api, st, (op >> 8) as u16);
    } else {
        scan_step(api, st, if st.dir_total == 0 { 4 } else { 6 });
    }
    0
}

krx_entry!(page_entry);
