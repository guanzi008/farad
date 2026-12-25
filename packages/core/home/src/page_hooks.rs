//! Block 7: `/user/home.cfg` Persistence & `home.quick` Extension Hook Scanner.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, prop, scan_hooks_step};
use shared::*;

fn init_defaults(api: &KrxApiTable, st: &mut State) {
    let style = api.prop_get(prop::LAUNCHER_STYLE);
    st.cfg = HomeConfig {
        fourcc: CFG_FOURCC,
        version: 1,
        view_mode: u8::from(style != 0),
        grid_density: GRID_3X2,
        anim_style: 0,
        page_trans: 0,
        live_badges: 1,
        icon_bob: 1,
        _pad: 0,
        crc32: 0,
    };
}

fn save_cfg(api: &KrxApiTable, st: &mut State) {
    st.cfg.fourcc = CFG_FOURCC;
    st.cfg.version = 1;
    let sz = core::mem::size_of::<HomeConfig>();
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(&mut st.cfg as *mut HomeConfig as *mut u8, sz) };
    st.cfg.crc32 = api.crc32(&bytes[..sz - 4]);
    let _ = api.write_file(CFG_PATH, bytes);
}

fn load_and_scan(api: &KrxApiTable, st: &mut State) {
    init_defaults(api, st);
    let mut raw = [0u8; core::mem::size_of::<HomeConfig>()];
    if api.read_file(CFG_PATH, &mut raw) == raw.len() {
        let cfg = unsafe { &*(raw.as_ptr() as *const HomeConfig) };
        if cfg.fourcc == CFG_FOURCC
            && cfg.version == 1
            && cfg.crc32 == api.crc32(&raw[..raw.len() - 4])
        {
            st.cfg = *cfg;
        }
    }
    // Always honor OS Settings -> Apps -> Home Style (`prop::LAUNCHER_STYLE`) as authoritative
    st.cfg.view_mode = api.prop_get(prop::LAUNCHER_STYLE).min(VIEW_CARDS);
    let mut hbuf = [0u8; 160];
    let (found, _, _, _) = scan_hooks_step(
        api,
        hook_id(b"home.quick"),
        0,
        &mut st.quick_hooks,
        &mut hbuf,
        true,
        0,
        64,
    );
    st.quick_hook_cnt = found.min(MAX_QUICK_HOOKS) as u8;
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SET_LOAD => load_and_scan(api, st),
        CMD_SET_SAVE => save_cfg(api, st),
        CMD_SET_RESET => {
            init_defaults(api, st);
            save_cfg(api, st);
        }
        _ => {}
    }
    0
}

krx_entry!(block_entry);
