//! Block 8: Status Bar, `/user/spectrum.cfg` Persistence & `spectrum.plugin` Hook Scanner.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, scan_hooks_step};
use shared::*;

const DEFAULT_CFG: SpecConfig = SpecConfig {
    fourcc: CFG_FOURCC,
    version: 2,
    view_mode: VIEW_SPLIT,
    span_idx: 3, // 1.28 MHz
    dither_mode: DITHER_BAYER4,
    trace_style: STYLE_FILL,
    cursor_style: CUR_CROSSHAIR,
    split_ratio: 2, // 50% / 50%
    smooth_lvl: 2,  // STN Balanced
    peak_mode: PEAK_SLOW,
    wf_div: 0,      // Every Sweep
    auto_listen: 0,
    mod_mode: 0,
    floor_mode: 0,  // Auto Track
    range_idx: 2,   // 56 dB
    show_grid: 1,
    show_scale: 1,
    scope_fft: 0,
    scope_tbase: 0,
    scope_trig: 0,
    sql_dbm: -102,
    crc32: 0,
};

fn init_defaults(st: &mut State) {
    let sz = core::mem::size_of::<SpecConfig>();
    let src = unsafe { core::slice::from_raw_parts(&DEFAULT_CFG as *const SpecConfig as *const u8, sz) };
    let dst = unsafe { core::slice::from_raw_parts_mut(&mut st.cfg as *mut SpecConfig as *mut u8, sz) };
    let _ = copy_bytes(dst, 0, src);
}

fn load_and_scan(api: &KrxApiTable, st: &mut State) {
    init_defaults(st);
    let mut raw = [0u8; core::mem::size_of::<SpecConfig>()];
    if api.read_file(CFG_PATH, &mut raw) == raw.len() {
        let cfg = unsafe { &*(raw.as_ptr() as *const SpecConfig) };
        if cfg.fourcc == CFG_FOURCC
            && cfg.version == 2
            && cfg.crc32 == api.crc32(&raw[..raw.len() - 4])
        {
            st.cfg = *cfg;
        }
    }
    let mut hbuf = [0u8; 160];
    let (found, _, _, _) = scan_hooks_step(
        api,
        hook_id(b"spectrum.plugin"),
        0,
        &mut st.plugins,
        &mut hbuf,
        true,
        0,
        64,
    );
    st.plugin_cnt = found.min(MAX_PLUGINS) as u8;
}

fn save_cfg(api: &KrxApiTable, st: &mut State) {
    st.cfg.fourcc = CFG_FOURCC;
    st.cfg.version = 2;
    let sz = core::mem::size_of::<SpecConfig>();
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(&mut st.cfg as *mut SpecConfig as *mut u8, sz) };
    st.cfg.crc32 = api.crc32(&bytes[..sz - 4]);
    let _ = api.write_file(CFG_PATH, bytes);
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_MENU_LOAD => load_and_scan(api, st),
        CMD_MENU_SAVE => save_cfg(api, st),
        CMD_SET_RESET => {
            init_defaults(st);
            save_cfg(api, st);
        }
        _ => {}
    }
    0
}

krx_entry!(block_entry);
