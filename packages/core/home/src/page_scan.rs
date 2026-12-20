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
fn read_cached(
    api: &KrxApiTable,
    path: &[u8],
    hdr: &[u8],
    n: usize,
    off: usize,
    out: &mut [u8],
) -> usize {
    let want = out.len();
    if off + want <= n {
        copy_bytes(out, 0, subslice(hdr, off, want))
    } else {
        api.read_file_at(path, off as u32, out)
    }
}

#[inline(never)]
fn parse_krx_meta(api: &KrxApiTable, path: &[u8], item: &mut HomeItem) -> bool {
    let mut hdr = [0u8; 160];
    let n = api.read_file_at(path, 0, &mut hdr);
    if n < 24 {
        return false;
    }
    // Verify KRX2 format identifier: [0xC0, 0xDE, 0x01, 0xFE]
    if hdr[0] != 0xC0 || hdr[1] != 0xDE || hdr[2] != 0x01 || hdr[3] != 0xFE {
        return false;
    }
    let ver = hdr[5];
    if ver == 0 || ver > 5 {
        return false;
    }
    let sec_cnt = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
    let hdr_len = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;

    let mut off = 24usize;
    let mut s = 0usize;
    let mut exec_type = 0u8;
    let mut name_off = 0usize;
    let mut assets_off = 0usize;
    let mut assets_len = 0usize;

    while s < sec_cnt && off + 4 <= hdr_len {
        let mut sh = [0u8; 4];
        if read_cached(api, path, &hdr, n, off, &mut sh) < 4 {
            break;
        }
        let sid = u16::from_le_bytes([sh[0], sh[1]]);
        let slen = u16::from_le_bytes([sh[2], sh[3]]) as usize;
        if slen < 4 || off + slen > hdr_len {
            break;
        }
        let boff = off + 4;
        let blen = slen - 4;

        if sid == 0x0001 && blen >= 25 {
            // SEC_IDENTITY: name_str_off u16 @ 0, icon_asset u16 @ 23
            let mut ib = [0u8; 2];
            let _ = read_cached(api, path, &hdr, n, boff, &mut ib);
            name_off = u16::from_le_bytes(ib) as usize;
            let _ = read_cached(api, path, &hdr, n, boff + 23, &mut ib);
            let ic = u16::from_le_bytes(ib);
            if ic != 0 {
                item.icon_id = ic as u8;
            }
        } else if sid == 0x0009 && blen >= 1 {
            // SEC_TYPE_LIFECYCLE: exec_type u8 @ 0
            let mut b = [0u8; 1];
            if read_cached(api, path, &hdr, n, boff, &mut b) == 1 {
                exec_type = b[0];
            }
        } else if sid == 0x0004 && blen >= 4 {
            // SEC_ASSETS: [kind, w, h, len, data[len]] (4-byte aligned)
            assets_off = boff;
            assets_len = blen;
        }

        off += (slen + 3) & !3;
        s += 1;
    }

    // KrxExecType::App == 1 (2=Service, 3=Daemon, 4=Driver, 5=Module)
    if exec_type != 1 {
        return false;
    }

    // Load null-terminated title from string pool (works for any header size)
    if name_off >= 24 && name_off < hdr_len {
        let mut tbuf = [0u8; 12];
        let tn = read_cached(api, path, &hdr, n, name_off, &mut tbuf);
        let mut tlen = 0usize;
        while tlen < tn && tlen < 11 && tbuf[tlen] != 0 {
            tlen += 1;
        }
        if tlen > 0 {
            let mut k = 0;
            while k < item.title.len() {
                item.title[k] = 0;
                k += 1;
            }
            copy_bytes(&mut item.title, 0, subslice(&tbuf, 0, tlen));
        }
    }

    // Load embedded 8x8 and 16x16 icons from SEC_ASSETS (works past byte 256)
    if assets_len >= 4 {
        let mut a = assets_off;
        let aend = assets_off + assets_len;
        while a + 4 <= aend {
            let mut ah = [0u8; 4];
            if read_cached(api, path, &hdr, n, a, &mut ah) < 4 {
                break;
            }
            let kind = ah[0];
            let alen = ah[3] as usize;
            let data_off = a + 4;
            if data_off + alen > aend {
                break;
            }
            if kind == 1 && alen >= 8 {
                let _ = read_cached(api, path, &hdr, n, data_off, &mut item.icon_8);
                item.has_i8 = 1;
            } else if kind == 2 && alen >= 32 {
                let _ = read_cached(api, path, &hdr, n, data_off, &mut item.icon_16);
                item.has_i16 = 1;
            }
            a = data_off + ((alen + 3) & !3);
        }
    }

    true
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

    let mut dir_off = 0u16;
    let mut seen = 0u16;
    st.win_len = 0;
    st.vfo_dir_off = u16::MAX;
    st.settings_dir_off = u16::MAX;

    loop {
        let got = api.list_dir_page(b"/apps", dir_off as u32, &mut entries);
        if got == 0 {
            break;
        }
        let mut i = 0;
        while i < got {
            let e = &entries[i];
            let cur_off = dir_off;
            dir_off = dir_off.saturating_add(1);
            let name = cstr(&e.name);
            if e.is_dir == 0 && e.size > 0 {
                if eq_ci(name, b"vfo.pkg") {
                    st.vfo_dir_off = cur_off;
                } else if eq_ci(name, b"settings.pkg") {
                    st.settings_dir_off = cur_off;
                } else if is_pkg_file(name) {
                    if seen >= st.win_start && (st.win_len as usize) < MAX_WIN {
                        let slot = &mut st.items[st.win_len as usize];
                        unsafe {
                            core::ptr::write_bytes(
                                slot as *mut HomeItem as *mut u8,
                                0,
                                core::mem::size_of::<HomeItem>(),
                            );
                        }
                        slot.dir_off = cur_off;
                        copy_bytes(&mut slot.file, 0, name);
                        let stem = subslice(name, 0, name.len().saturating_sub(4).min(11));
                        copy_bytes(&mut slot.title, 0, stem);
                        slot.icon_id = icon::APPS;

                        let mut pbuf = [0u8; 32];
                        let p = copy_bytes(&mut pbuf, 0, b"/apps/");
                        let end = copy_bytes(&mut pbuf, p, name);
                        let _ = parse_krx_meta(api, subslice(&pbuf, 0, end), slot);
                        st.win_len += 1;
                    }
                    seen = seen.saturating_add(1);
                }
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
