//! Block 0: Unbounded `/apps/` sliding-window catalog scanner & KRX asset icon hydrator.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, icon, krx_entry};
use shared::*;

fn eq_ci(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        let mut x = unsafe { *a.as_ptr().add(i) };
        let mut y = unsafe { *b.as_ptr().add(i) };
        if x.is_ascii_uppercase() {
            x += 32;
        }
        if y.is_ascii_uppercase() {
            y += 32;
        }
        if x != y {
            return false;
        }
        i += 1;
    }
    true
}

fn is_pkg_file(name: &[u8]) -> bool {
    if name.len() <= 4 {
        return false;
    }
    let ext = subslice(name, name.len() - 4, 4);
    if !eq_ci(ext, b".pkg") && !eq_ci(ext, b".app") {
        return false;
    }
    !eq_ci(name, b"home.pkg") && !eq_ci(name, b"vfo.pkg") && !eq_ci(name, b"settings.pkg")
}

#[inline(never)]
fn parse_krx_meta(api: &KrxApiTable, path: &[u8], item: &mut HomeItem) -> bool {
    let mut hdr = [0u8; 192];
    let n = api.read_file_at(path, 0, &mut hdr);
    if n < 32 {
        return false;
    }
    // Check "KRX1" / "KRX2" FourCC
    if hdr[0] != b'K' || hdr[1] != b'R' || hdr[2] != b'X' {
        return false;
    }
    let hdr_len = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;
    let sec_cnt = hdr[10] as usize;
    let lim = hdr_len.min(n);
    let mut off = 32usize;
    let mut s = 0usize;
    let mut exec_type = 0u8;
    while s < sec_cnt && off + 8 <= lim {
        let sid = u16::from_le_bytes([hdr[off], hdr[off + 1]]);
        let slen = u16::from_le_bytes([hdr[off + 2], hdr[off + 3]]) as usize;
        let soff = u32::from_le_bytes([hdr[off + 4], hdr[off + 5], hdr[off + 6], hdr[off + 7]])
            as usize;
        off += 8;
        if soff + slen > lim {
            continue;
        }
        if sid == 0x0001 && slen >= 4 {
            // SECTION_IDENTITY: [name_len, name..., ...] — exec_type is in preamble byte 11
            exec_type = hdr[11];
            let tlen = (hdr[soff] as usize).min(11).min(slen.saturating_sub(1));
            if tlen > 0 {
                let mut k = 0;
                while k < item.title.len() {
                    item.title[k] = 0;
                    k += 1;
                }
                copy_bytes(&mut item.title, 0, subslice(&hdr, soff + 1, tlen));
            }
            if slen >= 3 + tlen {
                item.icon_id = hdr[soff + 1 + tlen];
            }
        } else if sid == 0x0009 {
            // SECTION_ASSETS: [kind: u8, flags: u8, len: u16, data...]
            let mut a = soff;
            let aend = soff + slen;
            while a + 4 <= aend {
                let kind = hdr[a];
                let alen = u16::from_le_bytes([hdr[a + 2], hdr[a + 3]]) as usize;
                a += 4;
                if a + alen > aend {
                    break;
                }
                if kind == 1 && alen >= 8 {
                    copy_bytes(&mut item.icon_8, 0, subslice(&hdr, a, 8));
                    item.has_i8 = 1;
                } else if kind == 2 && alen >= 32 {
                    copy_bytes(&mut item.icon_16, 0, subslice(&hdr, a, 32));
                    item.has_i16 = 1;
                }
                a += alen;
            }
        }
        s += 1;
    }
    exec_type == 0
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut State) };
    let mut entries = [KrxDirEntry {
        name: [0; 24],
        size: 0,
        is_dir: 0,
        _pad: 0,
        ino: 0,
    }; 4];

    let mut first_ino = 0u16;
    let mut seen = 0u16;
    st.win_len = 0;

    loop {
        let got = api.list_dir_from(b"/apps", first_ino, &mut entries);
        if got == 0 {
            break;
        }
        let mut i = 0;
        while i < got {
            let e = &entries[i];
            if e.ino >= first_ino {
                first_ino = e.ino.saturating_add(1);
            }
            let name = cstr(&e.name);
            if e.is_dir == 0 && e.size > 0 && is_pkg_file(name) {
                if seen >= st.win_start && (st.win_len as usize) < MAX_WIN {
                    let slot = &mut st.items[st.win_len as usize];
                    unsafe {
                        core::ptr::write_bytes(
                            slot as *mut HomeItem as *mut u8,
                            0,
                            core::mem::size_of::<HomeItem>(),
                        );
                    }
                    copy_bytes(&mut slot.file, 0, name);
                    let stem = subslice(name, 0, name.len().saturating_sub(4).min(11));
                    copy_bytes(&mut slot.title, 0, stem);
                    slot.icon_id = icon::APPS;

                    let mut pbuf = [0u8; 28];
                    let p = copy_bytes(&mut pbuf, 0, b"/apps/");
                    let end = copy_bytes(&mut pbuf, p, name);
                    let _ = parse_krx_meta(api, subslice(&pbuf, 0, end), slot);
                    st.win_len += 1;
                }
                seen = seen.saturating_add(1);
            }
            i += 1;
        }
        if got < entries.len() {
            break;
        }
    }
    st.total_apps = seen;
    st.dirty_scan = 0;
    0
}

krx_entry!(block_entry);
