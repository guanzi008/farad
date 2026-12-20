//! Farad Zone A Resident Broadcast FM Driver (`/apps/bk1080.drv`).
//!
//! Zero MCU Flash overhead! Loaded into Zone A SRAM only when FM Radio is used,
//! publishing the chip-agnostic `SVC_RF_TUNER` (`0x5246`) service.
#![no_std]
#![no_main]

use kern_sdk::{
    I2C_FLAG_NO_RESTART, KRX_OP_EXIT, KRX_OP_START, KrxApiTable, KrxBusReq, KrxTunerCfg,
    KrxTunerStatus, Op, SVC_RF_TUNER, TUNER_BAND_FULL, TUNER_BAND_US_EU,
    TUNER_CFG_DEEMPH_BYPASS, TUNER_CFG_MONO, TUNER_CFG_SOFT_MUTE_LOW, TUNER_OP_CLOSE,
    TUNER_OP_GET_STATUS, TUNER_OP_OPEN, TUNER_OP_SCAN_STEP, TUNER_OP_SEEK, TUNER_OP_SET_CFG,
    TUNER_OP_TUNE, krx_entry, prop, sub, svc, types, util::udiv32,
};

const BK1080_ADDR: u32 = 0x40;
const REG_CHIP_ID: u8 = 0x00;
const REG_POWER_CFG: u8 = 0x02;
const REG_CHANNEL: u8 = 0x03;
const REG_STATUS1: u8 = 0x07;
const REG_STATUS2: u8 = 0x0A;
const REG_READCHAN: u8 = 0x0B;
const REG_INTERNAL25: u8 = 0x19;
const BK4829_REG_GPIO: usize = 0x33;

/// Sparse non-zero BK1080 init table `(reg, val_lo, val_hi)` — exact stock Quansheng/Beken values.
/// Includes `REG_04..06` before the 250 ms PLL settle + `REG_25` internal calibration.
static INIT_SPARSE: [u8; 60] = [
    0x02, 0x01, 0x02, 0x04, 0xC0, 0x40, 0x05, 0x1F, 0x0A, 0x06, 0x2E, 0x00,
    0x07, 0xFF, 0x02, 0x08, 0x11, 0x5B, 0x0F, 0x00, 0x10, 0x10, 0x97, 0x31,
    0x12, 0xFF, 0x13, 0x13, 0x52, 0x98, 0x16, 0x08, 0x00, 0x18, 0xE1, 0x51,
    0x19, 0xBC, 0xA8, 0x1A, 0x45, 0x26, 0x1B, 0xE4, 0x00, 0x1C, 0xD8, 0x1C,
    0x1D, 0x50, 0x3A, 0x1E, 0xE0, 0xEA, 0x1F, 0x00, 0x30, 0x20, 0x00, 0x02,
];

static BAND_MIN: [u8; 5] = [175, 152, 152, 128, 128]; // x 500 kHz -> * 50 = 10 kHz
static BAND_MAX: [u8; 5] = [216, 216, 180, 152, 216];

#[inline(never)]
fn lim(band: u8) -> (u16, u16) {
    let bi = (band as usize).min(4);
    (BAND_MIN[bi] as u16 * 50, BAND_MAX[bi] as u16 * 50)
}

#[repr(C)]
struct Bk1080State {
    open: u8,
    scanning: u8,
    saved_gpio: u16,
    freq_10khz: u16,
    chip_id: u16,
    last_scan_freq: u16,
    last_scan_dev: u16,
    shadow: [u16; 4], // [REG_02, REG_04, REG_05, REG_06] (0 = uncached)
    cfg: KrxTunerCfg,
}

static mut STATE: Bk1080State = Bk1080State {
    open: 0,
    scanning: 0,
    saved_gpio: 0,
    freq_10khz: 9800,
    chip_id: 0,
    last_scan_freq: 0,
    last_scan_dev: 0,
    shadow: [0; 4],
    cfg: KrxTunerCfg {
        volume: 15,
        mute: 0,
        band: TUNER_BAND_US_EU,
        step_10khz: 10,
        deemph_us: 50,
        flags: 0, // DSMUTE=0 (soft mute enabled) for clean noise floor
        soft_mute_rate: 1,
        soft_mute_atten: 1, // 14 dB clean soft-mute attenuation
        seek_rssi_th: 14,
        seek_snr_th: 3,
        reserved: [0; 6],
    },
};

#[inline(always)]
fn st_mut() -> &'static mut Bk1080State {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

#[inline(never)]
fn wr_reg(api: &KrxApiTable, reg: u8, val: u16) {
    let tx = [(val >> 8) as u8, val as u8];
    let req = KrxBusReq {
        addr: BK1080_ADDR | (((reg as u32) << 1) << 8),
        tx: tx.as_ptr(),
        rx: core::ptr::null_mut(),
        tx_len: 2,
        rx_len: 0,
    };
    let _ = api.call_op(Op::IoBus, sub::io_bus::I2C as usize, &req as *const _ as usize, 0);
}

#[inline(never)]
fn rd_reg_ok(api: &KrxApiTable, reg: u8, out: &mut u16) -> bool {
    let mut rx = [0u8; 2];
    let req = KrxBusReq {
        addr: BK1080_ADDR | ((((reg as u32) << 1) | 1) << 8) | I2C_FLAG_NO_RESTART,
        tx: core::ptr::null(),
        rx: rx.as_mut_ptr(),
        tx_len: 0,
        rx_len: 2,
    };
    if api.call_op(Op::IoBus, sub::io_bus::I2C as usize, &req as *const _ as usize, 0) == 0 {
        *out = ((rx[0] as u16) << 8) | (rx[1] as u16);
        true
    } else {
        *out = 0;
        false
    }
}

#[inline(never)]
fn rd_reg(api: &KrxApiTable, reg: u8) -> u16 {
    let mut v = 0u16;
    let _ = rd_reg_ok(api, reg, &mut v);
    v
}

#[inline(always)]
fn delay_ms(api: &KrxApiTable, ms: usize) {
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_MS as usize, ms, 0);
}

#[inline(never)]
fn band_base(band: u8, freq_10k: u16) -> u16 {
    if band == TUNER_BAND_FULL {
        if freq_10k < 7600 { 6400 } else { 7600 }
    } else {
        lim(band).0
    }
}

#[inline(always)]
fn step_info(step_10khz: u8) -> (u16, u16) {
    let sp = u16::from(step_10khz < 20) + u16::from(step_10khz < 10);
    (sp, 20u16 >> sp)
}

fn wr_sparse(api: &KrxApiTable) {
    let mut i = 0usize;
    while i + 2 < INIT_SPARSE.len() {
        wr_reg(api, INIT_SPARSE[i], (INIT_SPARSE[i + 1] as u16) | ((INIT_SPARSE[i + 2] as u16) << 8));
        i += 3;
    }
}

#[inline(never)]
fn apply_cfg_hw(api: &KrxApiTable, st: &mut Bk1080State, force_mute: bool) {
    let fl = st.cfg.flags;
    let r2: u16 = 0x0201
        | (u16::from((fl & TUNER_CFG_SOFT_MUTE_LOW) != 0) << 15) // DSMUTE=1 disables soft mute
        | (u16::from(force_mute || st.cfg.mute != 0) << 14)      // MUTE=1 mutes audio
        | (u16::from((fl & TUNER_CFG_MONO) != 0) << 13);         // MONO=1 forces mono (bit 12 is CKSEL!)
    let r4: u16 = 0x4040                                         // STCIEN=1, BLNDADJ=01 (+6 dB: 37-55 dBuV clean mono->stereo)
        | if (fl & TUNER_CFG_DEEMPH_BYPASS) != 0 || st.cfg.deemph_us == 0 {
            1 << 13
        } else if st.cfg.deemph_us <= 50 {
            1 << 11
        } else {
            0
        };
    let chip_band: u16 = if st.cfg.band == TUNER_BAND_FULL {
        1 + (u16::from(st.freq_10khz < 7600) << 1)
    } else {
        (st.cfg.band & 3) as u16
    };
    let (sp_bits, _) = step_info(st.cfg.step_10khz);
    let rssi_th = st.cfg.seek_rssi_th.max(1);
    let r5 = ((rssi_th as u16) << 8)
        | (chip_band << 6)
        | (sp_bits << 4)
        | ((st.cfg.volume & 0x0F) as u16);
    let snr_th = st.cfg.seek_snr_th.max(1) & 0x0F;
    let r6 = (((st.cfg.soft_mute_rate & 3) as u16) << 14)
        | (((st.cfg.soft_mute_atten & 3) as u16) << 12)
        | 0x000E                                                 // SKCNT=14 impulse noise rejection
        | ((snr_th as u16) << 4);
    let vals = [r2, r4, r5, r6];
    let mut i = 0usize;
    while i < 4 {
        if st.shadow[i] != vals[i] {
            wr_reg(api, REG_POWER_CFG + i as u8 + u8::from(i > 0), vals[i]);
            st.shadow[i] = vals[i];
        }
        i += 1;
    }
}

#[inline(never)]
fn poll_stc(api: &KrxApiTable, mut tries: u8, step_ms: usize) -> u16 {
    let mut s2 = 0u16;
    while tries > 0 {
        delay_ms(api, step_ms);
        s2 = rd_reg(api, REG_STATUS2);
        if (s2 & (1 << 14)) != 0 {
            break;
        }
        tries -= 1;
    }
    s2
}

#[inline(never)]
fn write_channel(api: &KrxApiTable, st: &mut Bk1080State, freq_10khz: u16, force_mute: bool) {
    wr_gpio(api, (st.saved_gpio & !0x000C) | 0x0004);
    let (bmin, bmax) = lim(st.cfg.band);
    let f = freq_10khz.clamp(bmin, bmax);
    st.freq_10khz = f;
    apply_cfg_hw(api, st, force_mute);
    let (_, step_10k) = step_info(st.cfg.step_10khz);
    let chan = udiv32(api, f.saturating_sub(band_base(st.cfg.band, f)) as u32, step_10k as u32) as u16 & 0x03FF;
    wr_reg(api, REG_CHANNEL, chan);
    delay_ms(api, 10);
    wr_reg(api, REG_CHANNEL, chan | 0x8000);
    let _ = poll_stc(api, 10, 6);
    wr_reg(api, REG_CHANNEL, chan); // clear TUNE to release STC latch (datasheet v2.7 p.15)
}

#[inline(never)]
fn wr_gpio(api: &KrxApiTable, val: u16) {
    let _ = api.call_op(Op::IoBus, sub::io_bus::RF_WR as usize, BK4829_REG_GPIO, val as usize);
}

#[inline(never)]
fn rd_status(api: &KrxApiTable) -> (u16, u16) {
    (rd_reg(api, REG_STATUS1), rd_reg(api, REG_STATUS2))
}

#[inline(never)]
fn hw_close(api: &KrxApiTable, st: &mut Bk1080State) {
    if st.open == 0 {
        return;
    }
    wr_reg(api, REG_POWER_CFG, 0x0041);
    let _ = api.prop_set(prop::AUD_PATH, 0);
    wr_gpio(api, st.saved_gpio);
    st.open = 0;
    st.scanning = 0;
    let mut i = 0usize;
    while i < 4 { st.shadow[i] = 0; i += 1; }
}

extern "C" fn svc_handler(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let st = st_mut();
    match op {
        types::SVC_OP_PROBE => 1,
        TUNER_OP_OPEN => {
            if st.open != 0 {
                apply_cfg_hw(api, st, false);
                return 0;
            }
            let gpio = api.call_op(Op::IoBus, sub::io_bus::RF_RD as usize, BK4829_REG_GPIO, 0) as u16;
            st.saved_gpio = gpio;
            let _ = api.prop_set(prop::RF_AF_MODE, 0);
            let _ = api.prop_set(prop::AUD_PATH, 1);
            st.open = 1;
            wr_sparse(api);
            delay_ms(api, 250);
            wr_reg(api, REG_INTERNAL25, 0xA83C);
            wr_reg(api, REG_INTERNAL25, 0xA8BC);
            delay_ms(api, 60);
            if !rd_reg_ok(api, REG_CHIP_ID, &mut st.chip_id) {
                hw_close(api, st);
                return 1;
            }
            write_channel(api, st, st.freq_10khz, false);
            0
        }
        TUNER_OP_CLOSE => {
            hw_close(api, st);
            0
        }
        TUNER_OP_TUNE => {
            st.scanning = 0;
            write_channel(api, st, param as usize as u16, false);
            0
        }
        TUNER_OP_SEEK => {
            let p = param as usize;
            let th = ((p >> 8) & 0x7F) as u8;
            if th != 0 {
                st.cfg.seek_rssi_th = th;
            }
            apply_cfg_hw(api, st, true);
            let r2 = (st.shadow[0] & !0x4700)
                | (u16::from((p & 2) != 0) << 10) // SKMODE: 0=wrap, 1=stop at band limit
                | (u16::from((p & 1) != 0) << 9); // SEEKUP: 0=down, 1=up
            wr_reg(api, REG_POWER_CFG, r2);
            wr_reg(api, REG_POWER_CFG, r2 | (1 << 8));
            let s2 = poll_stc(api, 80, 25);
            wr_reg(api, REG_POWER_CFG, r2);
            let mut found = 0u32;
            if (s2 & (1 << 14)) != 0 && (s2 & (1 << 13)) == 0 {
                let (_, step_10k) = step_info(st.cfg.step_10khz);
                let f = band_base(st.cfg.band, st.freq_10khz)
                    .saturating_add((rd_reg(api, REG_READCHAN) & 0x03FF).saturating_mul(step_10k));
                st.freq_10khz = f;
                found = f as u32;
            }
            st.shadow[0] = 0;
            apply_cfg_hw(api, st, false);
            found
        }
        TUNER_OP_SCAN_STEP => {
            let f = param as usize as u16;
            if st.scanning == 0 {
                st.scanning = 1;
                st.last_scan_freq = 0;
                st.last_scan_dev = 0;
                apply_cfg_hw(api, st, true);
            }
            let (bmin, bmax) = lim(st.cfg.band);
            let f = f.clamp(bmin, bmax);
            st.freq_10khz = f;
            let (_, step_10k) = step_info(st.cfg.step_10khz);
            let chan = udiv32(api, f.saturating_sub(band_base(st.cfg.band, f)) as u32, step_10k as u32) as u16 & 0x03FF;
            wr_reg(api, REG_CHANNEL, chan);
            wr_reg(api, REG_CHANNEL, chan | 0x8000);
            let _ = poll_stc(api, 8, 3);
            wr_reg(api, REG_CHANNEL, chan);
            let (s1, s2) = rd_status(api);
            let impc = (rd_reg(api, REG_READCHAN) >> 10) & 0x0F;
            let dev = (s1 >> 4) & 0x0FFF;
            let rssi = (s2 & 0xFF) as u8;
            let snr = (s1 & 0x0F) as u8;
            let prev_f = st.last_scan_freq;
            let prev_dev = st.last_scan_dev;
            st.last_scan_freq = f;
            st.last_scan_dev = dev;

            // Real deltafw/f4hwn FM_CheckFrequencyLock with zero-crossing edge rejection
            let mut lock = (s2 & (1 << 12)) == 0
                && snr > st.cfg.seek_snr_th.max(2)
                && rssi >= st.cfg.seek_rssi_th.max(12)
                && (impc < 11 || rssi >= 40)
                && (dev < 260 || dev > 3835);
            if lock && prev_f != 0 && f.wrapping_sub(prev_f) == step_10k {
                if (prev_dev & 0x0800) != 0 || prev_dev < 20 {
                    lock = false;
                }
            }
            u32::from(lock)
        }
        TUNER_OP_SET_CFG => {
            let mut i = 0usize;
            let dst = &mut st.cfg as *mut KrxTunerCfg as *mut u8;
            while i < 16 {
                unsafe { *dst.add(i) = *(param as *const u8).add(i) };
                i += 1;
            }
            if st.open != 0 {
                apply_cfg_hw(api, st, st.scanning != 0);
            }
            0
        }
        TUNER_OP_GET_STATUS => {
            let out = unsafe { &mut *(param as *mut KrxTunerStatus) };
            let (bmin, bmax) = lim(st.cfg.band);
            let (s1, s2) = rd_status(api);
            out.freq_10khz = st.freq_10khz;
            out.band_min_10khz = bmin;
            out.band_max_10khz = bmax;
            out.chip_id = st.chip_id;
            out.dev_raw = (s1 >> 4) & 0x0FFF;
            out.rssi = (s2 & 0xFF) as u8;
            out.snr = (s1 & 0x0F) as u8;
            out.flags = (st.open & 1)
                | (((s2 >> 7) as u8) & 0x06)
                | (((s2 >> 10) as u8) & 0x08)
                | (((s2 >> 8) as u8) & 0x10);
            0
        }
        _ => u32::MAX,
    }
}

fn entry(op: u32, api: &KrxApiTable, _param: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            let _ = svc::publish(api, SVC_RF_TUNER, 1, svc_handler);
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, sub::wake::IPC as usize, 0);
            1
        }
        KRX_OP_EXIT => {
            hw_close(api, st_mut());
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
