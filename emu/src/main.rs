//! `farad-emu`: In-house high-speed hardware emulator for Farad.
//!
//! Exposes:
//! - `--serial-port 4446`: Native RigWire TCP endpoint (100% compatible with Farad Dock & `rigwire.py`)
//! - `--ctl-port 4445`: Line-delimited JSON-RPC hardware control endpoint (instant GRAM read,
//!   physical keypad matrix injection, battery/RF telemetry overrides, warm/cold reset, turbo mode)

mod board;
mod cpu;
mod soc;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use board::{FlashInitMode, key_name_to_bit};
use cpu::CortexM0Plus;
use soc::Py32Soc;

enum CtlReq {
    Status,
    Framebuffer,
    PressKey { key: String, hold_ms: u64 },
    PressChord { keys: String, hold_ms: u64 },
    SetKey { key: String, down: bool },
    ReleaseAll,
    Reset { warm: bool, chord: Option<String>, chord_ms: u64 },
    SetBootMode { mode: String },
    SetBlProfile { profile: String },
    LoadFirmware { path: String },
    Halt,
    Resume,
    Step { count: u32 },
    Regs,
    BpAdd { addr: u32 },
    BpDel { addr: u32 },
    BpClear,
    BpList,
    WpAdd { addr: u32, len: u32, mode: u8 },
    WpDel { addr: u32 },
    WpClear,
    WpList,
    Peripherals,
    StudioState,
    Trace,
    SnapshotSave { name: String },
    SnapshotRestore { name: String },
    SnapshotDel { name: String },
    SnapshotList,
    SetBatteryMv { mv: u16 },
    SetTemp { deci_c: i16 },
    SetBrownout { active: bool },
    SetPowerCut { writes: i32 },
    SetFlashlight { on: bool },
    SetPowerKnob { powered: bool, volume_pct: u8 },
    SetUsb { connected: bool, charging: bool },
    SetRf { rssi_dbm: i16, carrier: bool, ctcss: bool, dcs: bool },
    SetQsb { enabled: bool },
    Bk4829Reg { reg: u8, val: Option<u16> },
    RfStationAdd { freq_hz: u32, rssi_dbm: i16, ctcss_deci_hz: u16, dcs: bool, label: String },
    RfStationDel { freq_hz: u32 },
    RfStationClear,
    RfStationList,
    InjectDtmf { code: String },
    InjectFsk { data: Vec<u8> },
    FskTxDrain,
    SetTurbo { turbo: bool },
    Peek { addr: u32, len: usize },
    Poke { addr: u32, data: Vec<u8> },
    ResetFaults,
    SerialLog,
    Quit,
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(LUT[(b >> 4) as usize] as char);
        s.push(LUT[(b & 0xF) as usize] as char);
    }
    s
}

fn hex_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16);
        let lo = (bytes[i + 1] as char).to_digit(16);
        if let (Some(h), Some(l)) = (hi, lo) {
            out.push(((h << 4) | l) as u8);
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn json_addr(line: &str, key: &str) -> Option<u32> {
    if let Some(s) = json_str(line, key) {
        let trimmed = s.trim();
        if let Some(h) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
            return u32::from_str_radix(h, 16).ok();
        }
        return trimmed.parse::<u32>().ok();
    }
    json_i64(line, key).map(|v| v as u32)
}

/// Minimal zero-dependency extractor for flat JSON string/int/bool fields.
/// Returns the text after `"key":`, skipping occurrences of `"key"` used as a value
/// (e.g. `{"cmd":"key","key":"exit"}`).
fn json_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(off) = line[from..].find(&pat) {
        let end = from + off + pat.len();
        if let Some(rest) = line[end..].trim_start().strip_prefix(':') {
            return Some(rest.trim_start());
        }
        from = end;
    }
    None
}

fn json_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = json_field(line, key)?;
    let inner = rest.strip_prefix('"')?;
    let end = inner.find('"')?;
    Some(&inner[..end])
}

fn json_i64(line: &str, key: &str) -> Option<i64> {
    let rest = json_field(line, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn json_bool(line: &str, key: &str) -> Option<bool> {
    let rest = json_field(line, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn handle_ctl_client(stream: TcpStream, tx: Sender<(CtlReq, Sender<String>)>) {
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(raw) = line else { break };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd = json_str(trimmed, "cmd").unwrap_or("status");
        let req = match cmd {
            "status" => CtlReq::Status,
            "framebuffer" | "fb" => CtlReq::Framebuffer,
            "press_key" | "key" => CtlReq::PressKey {
                key: json_str(trimmed, "key").unwrap_or("menu").to_string(),
                hold_ms: json_i64(trimmed, "hold_ms").unwrap_or(120).max(20) as u64,
            },
            "press_chord" | "chord" => CtlReq::PressChord {
                keys: json_str(trimmed, "keys").unwrap_or("ptt+side2").to_string(),
                hold_ms: json_i64(trimmed, "hold_ms").unwrap_or(1200).max(45) as u64,
            },
            "set_key" => CtlReq::SetKey {
                key: json_str(trimmed, "key").unwrap_or("menu").to_string(),
                down: json_bool(trimmed, "down").unwrap_or(false),
            },
            "release_all" => CtlReq::ReleaseAll,
            "reset" => CtlReq::Reset {
                warm: json_bool(trimmed, "warm").unwrap_or(false),
                chord: json_str(trimmed, "chord").map(|s| s.to_string()),
                chord_ms: json_i64(trimmed, "hold_ms").unwrap_or(1500).max(100) as u64,
            },
            "set_boot_mode" | "boot_mode" => CtlReq::SetBootMode {
                mode: json_str(trimmed, "mode").unwrap_or("firmware").to_string(),
            },
            "set_bl_profile" | "bl_profile" => CtlReq::SetBlProfile {
                profile: json_str(trimmed, "profile").unwrap_or("uv-k1-7.02").to_string(),
            },
            "load_firmware" => CtlReq::LoadFirmware {
                path: json_str(trimmed, "path").unwrap_or("").to_string(),
            },
            "halt" | "pause" => CtlReq::Halt,
            "resume" | "continue" => CtlReq::Resume,
            "step" => CtlReq::Step {
                count: json_i64(trimmed, "count").unwrap_or(1).clamp(1, 1000) as u32,
            },
            "regs" | "registers" => CtlReq::Regs,
            "bp_add" => CtlReq::BpAdd {
                addr: json_addr(trimmed, "addr").unwrap_or(0) & !1,
            },
            "bp_del" => CtlReq::BpDel {
                addr: json_addr(trimmed, "addr").unwrap_or(0) & !1,
            },
            "bp_clear" => CtlReq::BpClear,
            "bp_list" => CtlReq::BpList,
            "wp_add" => {
                let m = match json_str(trimmed, "mode").unwrap_or("w") {
                    "r" | "read" => 1,
                    "rw" => 3,
                    _ => 2,
                };
                CtlReq::WpAdd {
                    addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                    len: json_i64(trimmed, "len").unwrap_or(4).clamp(1, 256) as u32,
                    mode: m,
                }
            }
            "wp_del" => CtlReq::WpDel {
                addr: json_addr(trimmed, "addr").unwrap_or(0),
            },
            "wp_clear" => CtlReq::WpClear,
            "wp_list" => CtlReq::WpList,
            "peripherals" | "periph" => CtlReq::Peripherals,
            "studio_state" | "studio" => CtlReq::StudioState,
            "trace" => CtlReq::Trace,
            "snapshot_save" | "snap_save" => CtlReq::SnapshotSave {
                name: json_str(trimmed, "name").unwrap_or("quick").to_string(),
            },
            "snapshot_restore" | "snap_restore" => CtlReq::SnapshotRestore {
                name: json_str(trimmed, "name").unwrap_or("quick").to_string(),
            },
            "snapshot_del" | "snap_del" => CtlReq::SnapshotDel {
                name: json_str(trimmed, "name").unwrap_or("").to_string(),
            },
            "snapshot_list" | "snap_list" => CtlReq::SnapshotList,
            "set_battery_mv" => CtlReq::SetBatteryMv {
                mv: json_i64(trimmed, "mv").unwrap_or(7600).clamp(5800, 8500) as u16,
            },
            "set_temp" => CtlReq::SetTemp {
                deci_c: json_i64(trimmed, "deci_c").unwrap_or(250).clamp(-400, 1300) as i16,
            },
            "set_brownout" => CtlReq::SetBrownout {
                active: json_bool(trimmed, "active").unwrap_or(false),
            },
            "set_power_cut" => CtlReq::SetPowerCut {
                writes: json_i64(trimmed, "writes").unwrap_or(-1) as i32,
            },
            "set_flashlight" => CtlReq::SetFlashlight {
                on: json_bool(trimmed, "on").unwrap_or(true),
            },
            "set_power_knob" => CtlReq::SetPowerKnob {
                powered: json_bool(trimmed, "powered").unwrap_or(true),
                volume_pct: json_i64(trimmed, "volume_pct").unwrap_or(35).clamp(0, 100) as u8,
            },
            "set_usb" => CtlReq::SetUsb {
                connected: json_bool(trimmed, "connected").unwrap_or(true),
                charging: json_bool(trimmed, "charging").unwrap_or(false),
            },
            "set_rf" => CtlReq::SetRf {
                rssi_dbm: json_i64(trimmed, "rssi_dbm").unwrap_or(-120) as i16,
                carrier: json_bool(trimmed, "carrier").unwrap_or(false),
                ctcss: json_bool(trimmed, "ctcss").unwrap_or(false),
                dcs: json_bool(trimmed, "dcs").unwrap_or(false),
            },
            "set_qsb" => CtlReq::SetQsb {
                enabled: json_bool(trimmed, "enabled").unwrap_or(false),
            },
            "bk4829_reg" => CtlReq::Bk4829Reg {
                reg: (json_addr(trimmed, "reg").unwrap_or(0) & 0x7F) as u8,
                val: json_addr(trimmed, "val").map(|v| (v & 0xFFFF) as u16),
            },
            "rf_station_add" => {
                let ctcss_deci = json_i64(trimmed, "ctcss_deci_hz")
                    .map(|v| v.clamp(0, 3000) as u16)
                    .unwrap_or_else(|| if json_bool(trimmed, "ctcss").unwrap_or(false) { 885 } else { 0 });
                CtlReq::RfStationAdd {
                    freq_hz: json_i64(trimmed, "freq_hz").unwrap_or(145_500_000).max(18_000_000) as u32,
                    rssi_dbm: json_i64(trimmed, "rssi_dbm").unwrap_or(-70) as i16,
                    ctcss_deci_hz: ctcss_deci,
                    dcs: json_bool(trimmed, "dcs").unwrap_or(false),
                    label: json_str(trimmed, "label").unwrap_or("Station").to_string(),
                }
            }
            "rf_station_del" => CtlReq::RfStationDel {
                freq_hz: json_i64(trimmed, "freq_hz").unwrap_or(0).max(0) as u32,
            },
            "rf_station_clear" => CtlReq::RfStationClear,
            "rf_station_list" => CtlReq::RfStationList,
            "inject_dtmf" => CtlReq::InjectDtmf {
                code: json_str(trimmed, "code").unwrap_or("5").to_string(),
            },
            "inject_fsk" => CtlReq::InjectFsk {
                data: hex_decode(json_str(trimmed, "hex").unwrap_or("")),
            },
            "fsk_tx_drain" => CtlReq::FskTxDrain,
            "set_turbo" => CtlReq::SetTurbo {
                turbo: json_bool(trimmed, "turbo").unwrap_or(false),
            },
            "peek" | "read_mem" => CtlReq::Peek {
                addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                len: json_i64(trimmed, "len").unwrap_or(64).clamp(1, 4096) as usize,
            },
            "poke" => CtlReq::Poke {
                addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                data: hex_decode(json_str(trimmed, "hex").unwrap_or("")),
            },
            "reset_faults" => CtlReq::ResetFaults,
            "serial_log" | "logs" => CtlReq::SerialLog,
            "quit" | "stop" => CtlReq::Quit,
            other => {
                let _ = writeln!(writer, "{{\"ok\":false,\"error\":\"unknown cmd {other}\"}}");
                continue;
            }
        };

        let (rtx, rrx) = mpsc::channel();
        if tx.send((req, rtx)).is_err() {
            break;
        }
        if let Ok(resp) = rrx.recv_timeout(Duration::from_secs(3))
            && writeln!(writer, "{resp}").is_err()
        {
            break;
        }
    }
}

struct Config {
    firmware: PathBuf,
    bootloader: Option<PathBuf>,
    flash: Option<PathBuf>,
    ephemeral: bool,
    flash_mode: FlashInitMode,
    serial_port: u16,
    ctl_port: u16,
    boot_key: Option<String>,
    boot_key_ms: u64,
    turbo: bool,
}

fn parse_args() -> Result<Config, String> {
    let mut firmware: Option<PathBuf> = None;
    let mut bootloader: Option<PathBuf> = None;
    let mut flash: Option<PathBuf> = None;
    let mut ephemeral = false;
    let mut flash_mode = FlashInitMode::Normal;
    let mut serial_port: u16 = 4446;
    let mut ctl_port: u16 = 4445;
    let mut boot_key: Option<String> = None;
    let mut boot_key_ms: u64 = 1500;
    let mut turbo = false;

    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--firmware" | "--elf" | "--bin" => {
                firmware = Some(PathBuf::from(args.next().ok_or("missing path after --firmware")?));
            }
            "--bootloader" | "--bl" => {
                bootloader = Some(PathBuf::from(args.next().ok_or("missing path after --bootloader")?));
            }
            "--flash" => {
                flash = Some(PathBuf::from(args.next().ok_or("missing path after --flash")?));
            }
            "--ephemeral" => ephemeral = true,
            "--flash-mode" => {
                let m = args.next().ok_or("missing mode after --flash-mode")?;
                flash_mode = match m.as_str() {
                    "normal" => FlashInitMode::Normal,
                    "blank" | "blank-calib" => FlashInitMode::BlankWithCalib,
                    "blank-no-calib" | "uncalibrated" => FlashInitMode::BlankNoCalib,
                    "corrupt" => FlashInitMode::Corrupt,
                    other => return Err(format!("unknown --flash-mode '{other}'")),
                };
            }
            "--serial-port" | "--port" => {
                serial_port = args
                    .next()
                    .ok_or("missing port")?
                    .parse()
                    .map_err(|_| "invalid --serial-port")?;
            }
            "--ctl-port" => {
                ctl_port = args
                    .next()
                    .ok_or("missing port")?
                    .parse()
                    .map_err(|_| "invalid --ctl-port")?;
            }
            "--boot-key" => {
                boot_key = Some(args.next().ok_or("missing key after --boot-key")?);
            }
            "--boot-key-ms" => {
                boot_key_ms = args
                    .next()
                    .ok_or("missing ms")?
                    .parse()
                    .map_err(|_| "invalid --boot-key-ms")?;
            }
            "--turbo" => turbo = true,
            "-h" | "--help" => {
                println!(
                    "farad-emu [options]\n  --firmware <elf|bin>\n  --flash <flash.img>\n  --ephemeral\n  --flash-mode <normal|blank|blank-no-calib|corrupt>\n  --serial-port <port> (default 4446)\n  --ctl-port <port>    (default 4445)\n  --boot-key <key> [--boot-key-ms <ms>]\n  --turbo"
                );
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument '{other}'")),
        }
    }

    let fw = firmware.ok_or("missing --firmware <elf|bin>")?;
    Ok(Config {
        firmware: fw,
        bootloader,
        flash,
        ephemeral,
        flash_mode,
        serial_port,
        ctl_port,
        boot_key,
        boot_key_ms,
        turbo,
    })
}

fn apply_key_chord(soc: &mut Py32Soc, chord: &str, hold_ms: u64, now_ms: u64) -> usize {
    let mut pressed = 0usize;
    for part in chord.split(|c| c == '+' || c == ',') {
        let name = part.trim();
        if !name.is_empty()
            && let Some(bit) = key_name_to_bit(name)
        {
            soc.keypad.press_for_ms(bit, hold_ms, now_ms);
            pressed += 1;
        }
    }
    pressed
}

struct EmuSnapshot {
    cpu: CortexM0Plus,
    sram: [u8; soc::SRAM_LEN],
    lcd: board::St7565Panel,
    bk4829: board::Bk4829Chip,
    bk1080: board::Bk1080Chip,
    gpio: [soc::GpioPort; 6],
    rtc_bkp: [u32; 32],
    virtual_us: u64,
    scb_vtor: u32,
    nvic_iser: u32,
    nvic_ispr: u32,
    stock_dfu_active: bool,
}

fn main() {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("farad-emu error: {e}");
            std::process::exit(2);
        }
    };

    let fw_bytes = match fs::read(&cfg.firmware) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("farad-emu: failed to read firmware {}: {e}", cfg.firmware.display());
            std::process::exit(1);
        }
    };

    let bl_bytes = match cfg.bootloader {
        Some(ref p) => match fs::read(p) {
            Ok(b) => Some(b),
            Err(e) => {
                eprintln!("farad-emu: failed to read bootloader {}: {e}", p.display());
                std::process::exit(1);
            }
        },
        None => None,
    };

    let mut soc = match Py32Soc::new_with_bootloader(
        &fw_bytes,
        bl_bytes.as_deref(),
        cfg.flash.as_deref(),
        cfg.ephemeral,
        cfg.flash_mode,
    ) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("farad-emu: failed to initialize SoC: {e}");
            std::process::exit(1);
        }
    };
    let mut cpu = CortexM0Plus::new(&mut soc);

    if let Some(ref k) = cfg.boot_key {
        apply_key_chord(&mut soc, k, cfg.boot_key_ms, 0);
        soc.evaluate_boot_mode();
    }

    let serial_listener = match TcpListener::bind(("127.0.0.1", cfg.serial_port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("farad-emu: failed to bind RigWire port {}: {e}", cfg.serial_port);
            std::process::exit(1);
        }
    };
    let _ = serial_listener.set_nonblocking(true);

    let ctl_listener = match TcpListener::bind(("127.0.0.1", cfg.ctl_port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("farad-emu: failed to bind control port {}: {e}", cfg.ctl_port);
            std::process::exit(1);
        }
    };

    let (ctl_tx, ctl_rx): (Sender<(CtlReq, Sender<String>)>, Receiver<(CtlReq, Sender<String>)>) =
        mpsc::channel();
    thread::spawn(move || {
        for incoming in ctl_listener.incoming().flatten() {
            let tx = ctl_tx.clone();
            thread::spawn(move || handle_ctl_client(incoming, tx));
        }
    });

    let mut serial_client: Option<TcpStream> = None;
    let mut rx_buf = [0u8; 512];
    let mut turbo = cfg.turbo;
    let mut running = true;
    let mut dbg_halted = false;
    let mut dbg_halt_reason: &'static str = "";
    let mut breakpoints: Vec<u32> = Vec::new();
    let mut snapshots: BTreeMap<String, EmuSnapshot> = BTreeMap::new();
    let started_wall = Instant::now();
    let mut last_pace_wall = Instant::now();
    let mut last_flush_wall = Instant::now();

    while running {
        // 1. Accept / service RigWire TCP connection (non-blocking)
        if let Ok((sock, _)) = serial_listener.accept() {
            let _ = sock.set_nodelay(true);
            let _ = sock.set_nonblocking(true);
            // Discard any stale unread boot banner bytes before fresh RigWire client starts
            soc.uart_tx_fifo.clear();
            serial_client = Some(sock);
        }

        if let Some(ref mut sock) = serial_client {
            let mut drop_sock = false;
            match sock.read(&mut rx_buf) {
                Ok(0) => drop_sock = true,
                Ok(n) => {
                    soc.uart_rx_fifo.extend(&rx_buf[..n]);
                    cpu.halted_wfi = false;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => drop_sock = true,
            }
            if !drop_sock && !soc.uart_tx_fifo.is_empty() {
                let out: Vec<u8> = soc.uart_tx_fifo.drain(..).collect();
                if sock.write_all(&out).is_err() {
                    drop_sock = true;
                }
            }
            if drop_sock {
                serial_client = None;
            }
        } else if soc.uart_tx_fifo.len() > 8192 {
            soc.uart_tx_fifo.clear();
        }

        // 2. Service JSON-RPC hardware control requests
        while let Ok((req, reply)) = ctl_rx.try_recv() {
            let resp = match req {
                CtlReq::Status => {
                    let wall_s = started_wall.elapsed().as_secs_f64().max(0.001);
                    let mips = (cpu.total_insns as f64 / 1_000_000.0) / wall_s;
                    format!(
                        "{{\"ok\":true,\"powered\":{},\"running\":{},\"halted\":{},\"halt_reason\":\"{}\",\"breakpoints\":{},\"volume_pct\":{},\"boot_mode\":\"{}\",\"turbo\":{},\"pc\":{},\"lr\":{},\"ipsr\":{},\"primask\":{},\"sysclk_hz\":{},\"virtual_ms\":{},\"mips\":{:.1},\"battery_mv\":{},\"mcu_temp_deci_c\":{},\"usb_vbus\":{},\"charging\":{},\"rssi_dbm\":{},\"carrier\":{},\"tx_active\":{},\"tx_audio_muted\":{},\"tone1_hz\":{},\"backlight\":{},\"flashlight\":{},\"audio_pa\":{},\"led\":\"{}\",\"tuned_hz\":{},\"stack_peak_used\":{},\"hardfault_count\":{},\"flash_erases\":{},\"flash_program_bytes\":{},\"power_cut_triggered\":{},\"panel\":{{\"display\":{},\"contrast\":{},\"invert\":{},\"frame_seq\":{}}}}}",
                        soc.powered,
                        soc.powered && !dbg_halted,
                        dbg_halted,
                        dbg_halt_reason,
                        breakpoints.len(),
                        soc.volume_pct,
                        if soc.powered { soc.boot_mode_str() } else { "powered_off" },
                        turbo,
                        cpu.pc,
                        cpu.lr,
                        cpu.xpsr & 0x3F,
                        cpu.primask,
                        soc.sysclk_hz,
                        soc.virtual_us / 1000,
                        mips,
                        soc.battery_mv,
                        soc.mcu_temp_deci_c,
                        soc.usb_vbus,
                        soc.charging,
                        soc.rssi_dbm,
                        soc.carrier,
                        soc.bk4829.is_tx_active(),
                        soc.bk4829.is_tx_audio_muted(),
                        soc.bk4829.tone1_hz(),
                        soc.backlight_on(),
                        soc.flashlight_on(),
                        soc.audio_pa_on(),
                        soc.bk4829.status_led(),
                        soc.bk4829.tuned_freq_hz(),
                        cpu.stack_peak_used(),
                        cpu.hardfault_count,
                        soc.spiflash.erases,
                        soc.spiflash.program_bytes,
                        soc.spiflash.power_cut_triggered,
                        soc.lcd.display_on,
                        soc.lcd.contrast,
                        soc.lcd.inverted,
                        soc.lcd.frame_seq
                    )
                }
                CtlReq::Framebuffer => {
                    let fb = soc.lcd.visible_framebuffer();
                    let lit: u32 = fb.iter().map(|b| b.count_ones()).sum();
                    let (r, g, b) = soc.rgb_backlight();
                    format!(
                        "{{\"ok\":true,\"display\":{},\"contrast\":{},\"invert\":{},\"backlight\":{},\"rgb_backlight\":[{},{},{}],\"lit_pixels\":{},\"hex\":\"{}\"}}",
                        soc.lcd.display_on,
                        soc.lcd.contrast,
                        soc.lcd.inverted,
                        soc.backlight_on(),
                        r, g, b,
                        lit,
                        hex_encode(&fb)
                    )
                }
                CtlReq::PressKey { key, hold_ms } => match key_name_to_bit(&key) {
                    Some(bit) => {
                        soc.keypad.press_for_ms(bit, hold_ms, soc.virtual_us / 1000);
                        cpu.halted_wfi = false;
                        "{\"ok\":true}".to_string()
                    }
                    None => format!("{{\"ok\":false,\"error\":\"unknown key {}\"}}", json_escape(&key)),
                },
                CtlReq::PressChord { keys, hold_ms } => {
                    let now_ms = soc.virtual_us / 1000;
                    let n = apply_key_chord(&mut soc, &keys, hold_ms, now_ms);
                    if n > 0 {
                        cpu.halted_wfi = false;
                        "{\"ok\":true}".to_string()
                    } else {
                        format!("{{\"ok\":false,\"error\":\"unknown chord {}\"}}", json_escape(&keys))
                    }
                }
                CtlReq::SetKey { key, down } => match key_name_to_bit(&key) {
                    Some(bit) => {
                        soc.keypad.set_held(bit, down);
                        cpu.halted_wfi = false;
                        "{\"ok\":true}".to_string()
                    }
                    None => format!("{{\"ok\":false,\"error\":\"unknown key {}\"}}", json_escape(&key)),
                },
                CtlReq::ReleaseAll => {
                    soc.keypad.release_all();
                    "{\"ok\":true}".to_string()
                }
                CtlReq::Reset { warm, chord, chord_ms } => {
                    // Always release stale held keys (such as PTT) before evaluating boot mode!
                    soc.keypad.release_all();
                    if let Some(ref c) = chord {
                        let now_ms = soc.virtual_us / 1000;
                        apply_key_chord(&mut soc, c, chord_ms, now_ms);
                    }
                    if warm {
                        soc.warm_reset_peripherals();
                    } else {
                        soc.sram.fill(0);
                        soc.rtc_bkp = [0; 32];
                        soc.rtc_bkp[1] = 1 << 5;
                        soc.rcc_csr = 1 << 27;
                        soc.uart_tx_fifo.clear();
                        soc.uart_rx_fifo.clear();
                        soc.stock_dfu_rx.clear();
                        soc.lcd.reset();
                        soc.evaluate_boot_mode();
                    }
                    dbg_halted = false;
                    dbg_halt_reason = "";
                    cpu.reset(&mut soc);
                    format!("{{\"ok\":true,\"boot_mode\":\"{}\"}}", soc.boot_mode_str())
                }
                CtlReq::SetBootMode { mode } => {
                    soc.powered = true;
                    soc.force_boot_mode(&mode);
                    dbg_halted = false;
                    dbg_halt_reason = "";
                    cpu.reset(&mut soc);
                    format!("{{\"ok\":true,\"boot_mode\":\"{}\",\"bl_profile\":\"{}\"}}", soc.boot_mode_str(), soc.bl_profile.as_str())
                }
                CtlReq::SetBlProfile { profile } => {
                    if let Some(prof) = soc::BootloaderProfile::parse(&profile) {
                        soc.set_bl_profile(prof);
                        format!("{{\"ok\":true,\"bl_profile\":\"{}\",\"is_k10pro\":{}}}", soc.bl_profile.as_str(), soc.is_k10pro)
                    } else {
                        format!("{{\"ok\":false,\"error\":\"unknown bootloader profile '{}'\"}}", json_escape(&profile))
                    }
                }
                CtlReq::LoadFirmware { path } => {
                    if path.is_empty() {
                        "{\"ok\":false,\"error\":\"missing firmware path\"}".to_string()
                    } else {
                        match fs::read(&path) {
                            Ok(bytes) => match soc.load_firmware_bytes(&bytes) {
                                Ok(vtor) => {
                                    soc.powered = true;
                                    dbg_halted = false;
                                    dbg_halt_reason = "";
                                    cpu.reset(&mut soc);
                                    format!(
                                        "{{\"ok\":true,\"boot_mode\":\"{}\",\"vtor\":{},\"size\":{}}}",
                                        soc.boot_mode_str(),
                                        vtor,
                                        bytes.len()
                                    )
                                }
                                Err(e) => format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e.to_string())),
                            },
                            Err(e) => format!("{{\"ok\":false,\"error\":\"{}\"}}", json_escape(&e.to_string())),
                        }
                    }
                }
                CtlReq::Halt => {
                    dbg_halted = true;
                    dbg_halt_reason = "user";
                    format!("{{\"ok\":true,\"halted\":true,\"pc\":{}}}", cpu.pc)
                }
                CtlReq::Resume => {
                    dbg_halted = false;
                    dbg_halt_reason = "";
                    soc.watchpoint_hit = None;
                    format!("{{\"ok\":true,\"halted\":false,\"pc\":{}}}", cpu.pc)
                }
                CtlReq::Step { count } => {
                    dbg_halted = true;
                    dbg_halt_reason = "step";
                    if soc.powered && !soc.stock_dfu_active {
                        for _ in 0..count {
                            cpu.step(&mut soc, false);
                        }
                    }
                    format!(
                        "{{\"ok\":true,\"halted\":true,\"pc\":{},\"lr\":{},\"msp\":{},\"total_insns\":{}}}",
                        cpu.pc, cpu.lr, cpu.msp, cpu.total_insns
                    )
                }
                CtlReq::Regs => {
                    let r_arr: Vec<String> = cpu.r.iter().map(|v| v.to_string()).collect();
                    let bp_arr: Vec<String> = breakpoints.iter().map(|v| v.to_string()).collect();
                    format!(
                        "{{\"ok\":true,\"r\":[{}],\"msp\":{},\"psp\":{},\"lr\":{},\"pc\":{},\"xpsr\":{},\"primask\":{},\"control\":{},\"vtor\":{},\"halted\":{},\"halt_reason\":\"{}\",\"total_insns\":{},\"stack_peak_used\":{},\"hardfault_count\":{},\"breakpoints\":[{}]}}",
                        r_arr.join(","),
                        cpu.msp,
                        cpu.psp,
                        cpu.lr,
                        cpu.pc,
                        cpu.xpsr,
                        cpu.primask,
                        cpu.control,
                        soc.scb_vtor,
                        dbg_halted,
                        dbg_halt_reason,
                        cpu.total_insns,
                        cpu.stack_peak_used(),
                        cpu.hardfault_count,
                        bp_arr.join(",")
                    )
                }
                CtlReq::BpAdd { addr } => {
                    if !breakpoints.contains(&addr) && breakpoints.len() < 16 {
                        breakpoints.push(addr);
                    }
                    let bp_arr: Vec<String> = breakpoints.iter().map(|v| v.to_string()).collect();
                    format!("{{\"ok\":true,\"breakpoints\":[{}]}}", bp_arr.join(","))
                }
                CtlReq::BpDel { addr } => {
                    breakpoints.retain(|&b| b != addr);
                    let bp_arr: Vec<String> = breakpoints.iter().map(|v| v.to_string()).collect();
                    format!("{{\"ok\":true,\"breakpoints\":[{}]}}", bp_arr.join(","))
                }
                CtlReq::BpClear => {
                    breakpoints.clear();
                    "{\"ok\":true,\"breakpoints\":[]}".to_string()
                }
                CtlReq::BpList => {
                    let bp_arr: Vec<String> = breakpoints.iter().map(|v| v.to_string()).collect();
                    format!("{{\"ok\":true,\"breakpoints\":[{}]}}", bp_arr.join(","))
                }
                CtlReq::WpAdd { addr, len, mode } => {
                    soc.watchpoints.retain(|w| w.0 != addr);
                    soc.watchpoints.push((addr, len, mode));
                    format!("{{\"ok\":true,\"addr\":{addr},\"count\":{}}}", soc.watchpoints.len())
                }
                CtlReq::WpDel { addr } => {
                    soc.watchpoints.retain(|w| w.0 != addr);
                    format!("{{\"ok\":true,\"count\":{}}}", soc.watchpoints.len())
                }
                CtlReq::WpClear => {
                    soc.watchpoints.clear();
                    soc.watchpoint_hit = None;
                    "{\"ok\":true,\"count\":0}".to_string()
                }
                CtlReq::WpList => {
                    let items: Vec<String> = soc
                        .watchpoints
                        .iter()
                        .map(|&(a, l, m)| {
                            let ms = match m { 1 => "r", 3 => "rw", _ => "w" };
                            format!("{{\"addr\":{a},\"len\":{l},\"mode\":\"{ms}\"}}")
                        })
                        .collect();
                    format!("{{\"ok\":true,\"watchpoints\":[{}]}}", items.join(","))
                }
                CtlReq::StudioState => {
                    let wall_s = started_wall.elapsed().as_secs_f64().max(0.001);
                    let mips = (cpu.total_insns as f64 / 1_000_000.0) / wall_s;
                    let tot_cyc = (soc.active_cycles + soc.sleep_cycles).max(1);
                    let cpu_load_pct = ((soc.active_cycles * 100) / tot_cyc).min(100);
                    let r_list: Vec<String> = cpu.r.iter().map(|v| v.to_string()).collect();
                    let bp_list: Vec<String> = breakpoints.iter().map(|a| a.to_string()).collect();
                    let wp_list: Vec<String> = soc
                        .watchpoints
                        .iter()
                        .map(|&(a, l, m)| {
                            let ms = match m { 1 => "r", 3 => "rw", _ => "w" };
                            format!("{{\"addr\":{a},\"len\":{l},\"mode\":\"{ms}\"}}")
                        })
                        .collect();
                    let st_list: Vec<String> = soc
                        .bk4829
                        .stations
                        .iter()
                        .map(|s| {
                            format!(
                                "{{\"freq_hz\":{},\"rssi_dbm\":{},\"ctcss\":{},\"ctcss_deci_hz\":{},\"dcs\":{},\"label\":\"{}\"}}",
                                s.freq_hz, s.rssi_dbm, s.ctcss, s.ctcss_deci_hz, s.dcs, json_escape(&s.label)
                            )
                        })
                        .collect();
                    let sn_list: Vec<String> = snapshots.keys().map(|k| format!("\"{}\"", json_escape(k))).collect();
                    let tr_list: Vec<String> = cpu.recent_trace().iter().rev().take(24).map(|v| v.to_string()).collect();
                    let ff = match cpu.last_fault_frame {
                        Some(f) => format!("[{}]", f.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")),
                        None => "null".to_string(),
                    };
                    let wp_hit = match soc.watchpoint_hit {
                        Some((a, v, w)) => format!("{{\"addr\":{a},\"val\":{v},\"write\":{w}}}"),
                        None => "null".to_string(),
                    };
                    let log_list: Vec<String> = soc
                        .serial_lines
                        .iter()
                        .rev()
                        .take(40)
                        .rev()
                        .map(|l| format!("\"{}\"", json_escape(l)))
                        .collect();
                    format!(
                        "{{\"ok\":true,\"target\":\"{}\",\"is_k10pro\":{},\"powered\":{},\"halted\":{},\"halt_reason\":\"{}\",\"boot_mode\":\"{}\",\"dfu\":{},\"turbo\":{},\"virtual_ms\":{},\"mips\":{:.1},\"cpu_load_pct\":{},\"stack_peak_used\":{},\"hardfault_count\":{},\"wp_hit\":{},\"regs\":{{\"r\":[{}],\"sp\":{},\"lr\":{},\"pc\":{},\"xpsr\":{},\"primask\":{},\"ipsr\":{},\"wfi\":{}}},\"bk4829\":{{\"tuned_hz\":{},\"rssi_dbm\":{},\"noise\":{},\"glitch\":{},\"af_amp\":{},\"pa_bias\":{},\"tx_power_mw\":{},\"mod\":\"{}\",\"bw_khz\":{},\"qsb_fading\":{},\"spi_ops\":{},\"dtmf_nibble\":{},\"fsk_rx_words\":{},\"fsk_tx_words\":{},\"carrier\":{},\"tx_active\":{},\"tx_audio_muted\":{},\"tone1_hz\":{},\"led\":\"{}\"}},\"bk1080\":{{\"tuned_khz\":{},\"rssi\":{},\"stereo\":{}}},\"st7565\":{{\"display\":{},\"contrast\":{},\"invert\":{},\"frame_seq\":{}}},\"spiflash\":{{\"erases\":{},\"program_bytes\":{},\"power_cut_triggered\":{}}},\"nvic\":{{\"iser\":{},\"ispr\":{},\"syst_csr\":{},\"syst_rvr\":{},\"sysclk_hz\":{}}},\"iwdg\":{{\"enabled\":{},\"feeds\":{}}},\"gpio\":{{\"backlight\":{},\"backlight_pwm_pct\":{},\"flashlight\":{},\"audio_pa\":{},\"keypad_mask\":{}}},\"power\":{{\"battery_mv\":{},\"effective_battery_mv\":{},\"tx_sag_mv\":{},\"mcu_temp_deci_c\":{},\"usb_vbus\":{},\"charging\":{},\"brownout\":{}}},\"breakpoints\":[{}],\"watchpoints\":[{}],\"stations\":[{}],\"snapshots\":[{}],\"trace\":[{}],\"fault_frame\":{},\"logs\":[{}]}}",
                        if soc.is_k10pro { "UV-K10Pro" } else { "UV-K1" },
                        soc.is_k10pro,
                        soc.powered,
                        dbg_halted,
                        dbg_halt_reason,
                        if soc.powered { soc.boot_mode_str() } else { "powered_off" },
                        soc.dfu_telemetry_json(),
                        turbo,
                        soc.virtual_us / 1000,
                        mips,
                        cpu_load_pct,
                        cpu.stack_peak_used(),
                        cpu.hardfault_count,
                        wp_hit,
                        r_list.join(","),
                        cpu.msp,
                        cpu.lr,
                        cpu.pc,
                        cpu.xpsr,
                        cpu.primask,
                        cpu.xpsr & 0x3F,
                        cpu.halted_wfi,
                        soc.bk4829.tuned_freq_hz(),
                        soc.bk4829.rssi_dbm_live(),
                        soc.bk4829.noise_level(),
                        soc.bk4829.glitch_level(),
                        soc.bk4829.af_amplitude(),
                        soc.bk4829.pa_bias(),
                        soc.bk4829.tx_power_mw(),
                        soc.bk4829.modulation_name(),
                        soc.bk4829.bandwidth_khz(),
                        soc.bk4829.qsb_fading,
                        soc.bk4829.spi_ops,
                        soc.bk4829.last_dtmf_nibble(),
                        soc.bk4829.fsk_rx_fifo.len(),
                        soc.bk4829.fsk_tx_fifo.len(),
                        (soc.bk4829.regs[0x0C] & (1 << 1)) != 0,
                        soc.bk4829.is_tx_active(),
                        soc.bk4829.is_tx_audio_muted(),
                        soc.bk4829.tone1_hz(),
                        soc.bk4829.status_led(),
                        soc.bk1080.tuned_khz(),
                        soc.bk1080.rssi(),
                        soc.bk1080.stereo(),
                        soc.lcd.display_on,
                        soc.lcd.contrast,
                        soc.lcd.inverted,
                        soc.lcd.frame_seq,
                        soc.spiflash.erases,
                        soc.spiflash.program_bytes,
                        soc.spiflash.power_cut_triggered,
                        soc.nvic_iser,
                        soc.nvic_ispr,
                        soc.syst_csr,
                        soc.syst_rvr,
                        soc.sysclk_hz,
                        soc.iwdg_enabled,
                        soc.iwdg_feeds,
                        soc.backlight_on(),
                        soc.backlight_pwm_pct(),
                        soc.flashlight_on(),
                        soc.audio_pa_on(),
                        soc.keypad.held_mask,
                        soc.battery_mv,
                        soc.effective_battery_mv(),
                        soc.tx_sag_mv(),
                        soc.mcu_temp_deci_c,
                        soc.usb_vbus,
                        soc.charging,
                        (soc.pwr_csr & (1 << 2)) != 0,
                        bp_list.join(","),
                        wp_list.join(","),
                        st_list.join(","),
                        sn_list.join(","),
                        tr_list.join(","),
                        ff,
                        log_list.join(","),
                    )
                }
                CtlReq::Peripherals => {
                    let dma_items: Vec<String> = soc
                        .dma
                        .iter()
                        .enumerate()
                        .map(|(i, ch)| {
                            format!(
                                "{{\"ch\":{},\"en\":{},\"ccr\":{},\"cndtr\":{},\"cpar\":{},\"cmar\":{}}}",
                                i + 1,
                                (ch.ccr & 1) != 0,
                                ch.ccr,
                                ch.cndtr,
                                ch.cpar,
                                ch.cmar
                            )
                        })
                        .collect();
                    format!(
                        "{{\"ok\":true,\"gpio\":{{\"pa_odr\":{},\"pb_odr\":{},\"pc_odr\":{},\"pf_odr\":{},\"keypad_mask\":{},\"backlight\":{},\"backlight_pwm_pct\":{},\"flashlight\":{},\"audio_pa\":{}}},\"bk4829\":{{\"tuned_hz\":{},\"rssi_dbm\":{},\"noise\":{},\"glitch\":{},\"af_amp\":{},\"pa_bias\":{},\"bw_reg\":{},\"dtmf_nibble\":{},\"fsk_rx_words\":{},\"fsk_tx_words\":{},\"stations\":{},\"carrier\":{},\"tx_active\":{},\"tx_audio_muted\":{},\"tone1_hz\":{},\"led\":\"{}\"}},\"bk1080\":{{\"tuned_khz\":{},\"rssi\":{},\"stereo\":{}}},\"st7565\":{{\"display\":{},\"contrast\":{},\"invert\":{},\"frame_seq\":{}}},\"spiflash\":{{\"erases\":{},\"program_bytes\":{},\"power_cut_triggered\":{}}},\"nvic\":{{\"iser\":{},\"ispr\":{},\"syst_csr\":{},\"syst_rvr\":{},\"sysclk_hz\":{}}},\"iwdg\":{{\"enabled\":{},\"feeds\":{}}},\"power\":{{\"battery_mv\":{},\"effective_battery_mv\":{},\"tx_sag_mv\":{},\"mcu_temp_deci_c\":{},\"usb_vbus\":{},\"charging\":{},\"brownout\":{}}},\"dma\":[{}]}}",
                        soc.gpio[0].odr,
                        soc.gpio[1].odr,
                        soc.gpio[2].odr,
                        soc.gpio[5].odr,
                        soc.keypad.held_mask,
                        soc.backlight_on(),
                        soc.backlight_pwm_pct(),
                        soc.flashlight_on(),
                        soc.audio_pa_on(),
                        soc.bk4829.tuned_freq_hz(),
                        soc.bk4829.rssi_dbm_live(),
                        soc.bk4829.noise_level(),
                        soc.bk4829.glitch_level(),
                        soc.bk4829.af_amplitude(),
                        soc.bk4829.pa_bias(),
                        soc.bk4829.regs[0x43],
                        soc.bk4829.last_dtmf_nibble(),
                        soc.bk4829.fsk_rx_fifo.len(),
                        soc.bk4829.fsk_tx_fifo.len(),
                        soc.bk4829.stations.len(),
                        (soc.bk4829.regs[0x0C] & (1 << 1)) != 0,
                        soc.bk4829.is_tx_active(),
                        soc.bk4829.is_tx_audio_muted(),
                        soc.bk4829.tone1_hz(),
                        soc.bk4829.status_led(),
                        soc.bk1080.tuned_khz(),
                        soc.bk1080.rssi(),
                        soc.bk1080.stereo(),
                        soc.lcd.display_on,
                        soc.lcd.contrast,
                        soc.lcd.inverted,
                        soc.lcd.frame_seq,
                        soc.spiflash.erases,
                        soc.spiflash.program_bytes,
                        soc.spiflash.power_cut_triggered,
                        soc.nvic_iser,
                        soc.nvic_ispr,
                        soc.syst_csr,
                        soc.syst_rvr,
                        soc.sysclk_hz,
                        soc.iwdg_enabled,
                        soc.iwdg_feeds,
                        soc.battery_mv,
                        soc.effective_battery_mv(),
                        soc.tx_sag_mv(),
                        soc.mcu_temp_deci_c,
                        soc.usb_vbus,
                        soc.charging,
                        (soc.pwr_csr & (1 << 2)) != 0,
                        dma_items.join(",")
                    )
                }
                CtlReq::Trace => {
                    let tr: Vec<String> = cpu.recent_trace().iter().map(|v| v.to_string()).collect();
                    let ff = match cpu.last_fault_frame {
                        Some(f) => format!(
                            "[{}]",
                            f.iter().map(|v| v.to_string()).collect::<Vec<_>>().join(",")
                        ),
                        None => "null".to_string(),
                    };
                    format!(
                        "{{\"ok\":true,\"pc\":{},\"lr\":{},\"hardfault_count\":{},\"fault_frame\":{},\"trace\":[{}]}}",
                        cpu.pc,
                        cpu.lr,
                        cpu.hardfault_count,
                        ff,
                        tr.join(",")
                    )
                }
                CtlReq::SnapshotSave { name } => {
                    let key = if name.is_empty() { "quick".to_string() } else { name };
                    snapshots.insert(
                        key.clone(),
                        EmuSnapshot {
                            cpu: cpu.clone(),
                            sram: soc.sram,
                            lcd: soc.lcd.clone(),
                            bk4829: soc.bk4829.clone(),
                            bk1080: soc.bk1080.clone(),
                            gpio: soc.gpio,
                            rtc_bkp: soc.rtc_bkp,
                            virtual_us: soc.virtual_us,
                            scb_vtor: soc.scb_vtor,
                            nvic_iser: soc.nvic_iser,
                            nvic_ispr: soc.nvic_ispr,
                            stock_dfu_active: soc.stock_dfu_active,
                        },
                    );
                    format!("{{\"ok\":true,\"name\":\"{}\",\"count\":{}}}", json_escape(&key), snapshots.len())
                }
                CtlReq::SnapshotRestore { name } => {
                    let key = if name.is_empty() { "quick".to_string() } else { name };
                    if let Some(snap) = snapshots.get(&key) {
                        cpu = snap.cpu.clone();
                        soc.sram = snap.sram;
                        soc.lcd = snap.lcd.clone();
                        soc.bk4829 = snap.bk4829.clone();
                        soc.bk1080 = snap.bk1080.clone();
                        soc.gpio = snap.gpio;
                        soc.rtc_bkp = snap.rtc_bkp;
                        soc.virtual_us = snap.virtual_us;
                        soc.scb_vtor = snap.scb_vtor;
                        soc.nvic_iser = snap.nvic_iser;
                        soc.nvic_ispr = snap.nvic_ispr;
                        soc.stock_dfu_active = snap.stock_dfu_active;
                        dbg_halted = false;
                        dbg_halt_reason = "";
                        format!("{{\"ok\":true,\"name\":\"{}\",\"pc\":{},\"virtual_ms\":{}}}", json_escape(&key), cpu.pc, soc.virtual_us / 1000)
                    } else {
                        format!("{{\"ok\":false,\"error\":\"snapshot '{}' not found\"}}", json_escape(&key))
                    }
                }
                CtlReq::SnapshotDel { name } => {
                    let removed = snapshots.remove(&name).is_some();
                    format!("{{\"ok\":true,\"removed\":{removed},\"count\":{}}}", snapshots.len())
                }
                CtlReq::SnapshotList => {
                    let names: Vec<String> = snapshots.keys().map(|k| format!("\"{}\"", json_escape(k))).collect();
                    format!("{{\"ok\":true,\"snapshots\":[{}]}}", names.join(","))
                }
                CtlReq::SetBatteryMv { mv } => {
                    soc.set_battery_mv(mv);
                    "{\"ok\":true}".to_string()
                }
                CtlReq::SetTemp { deci_c } => {
                    soc.set_temp_deci_c(deci_c);
                    format!("{{\"ok\":true,\"mcu_temp_deci_c\":{}}}", soc.mcu_temp_deci_c)
                }
                CtlReq::SetBrownout { active } => {
                    soc.inject_vdd_brownout(active);
                    format!("{{\"ok\":true,\"brownout\":{active}}}")
                }
                CtlReq::SetPowerCut { writes } => {
                    if writes < 0 {
                        soc.spiflash.clear_power_cut();
                    } else {
                        soc.spiflash.arm_power_cut(writes as u32);
                    }
                    format!("{{\"ok\":true,\"armed\":{}}}", writes >= 0)
                }
                CtlReq::SetFlashlight { on } => {
                    soc.set_flashlight_pin(on);
                    format!("{{\"ok\":true,\"flashlight\":{}}}", soc.flashlight_on())
                }
                CtlReq::SetPowerKnob { powered, volume_pct } => {
                    let cold_boot = soc.set_power_knob(powered, volume_pct);
                    if !powered {
                        serial_client = None;
                    } else if cold_boot {
                        soc.sram.fill(0);
                        soc.rtc_bkp = [0; 32];
                        soc.rtc_bkp[1] = 1 << 5;
                        soc.rcc_csr = 1 << 27;
                        soc.lcd.reset();
                        soc.evaluate_boot_mode();
                        cpu.reset(&mut soc);
                    }
                    format!(
                        "{{\"ok\":true,\"powered\":{},\"volume_pct\":{},\"boot_mode\":\"{}\"}}",
                        soc.powered,
                        soc.volume_pct,
                        if soc.powered { soc.boot_mode_str() } else { "powered_off" }
                    )
                }
                CtlReq::SetUsb { connected, charging } => {
                    soc.set_usb_state(connected, charging);
                    "{\"ok\":true}".to_string()
                }
                CtlReq::SetRf { rssi_dbm, carrier, ctcss, dcs } => {
                    soc.rssi_dbm = rssi_dbm;
                    soc.carrier = carrier;
                    soc.bk4829.set_rf_signal_full(rssi_dbm, carrier, ctcss, dcs);
                    "{\"ok\":true}".to_string()
                }
                CtlReq::SetQsb { enabled } => {
                    soc.bk4829.qsb_fading = enabled;
                    soc.bk4829.tick_fading(soc.virtual_us / 1000);
                    format!("{{\"ok\":true,\"qsb_fading\":{enabled}}}")
                }
                CtlReq::Bk4829Reg { reg, val } => {
                    if let Some(v) = val {
                        soc.bk4829.write_reg_direct(reg, v);
                    }
                    let cur = soc.bk4829.regs[(reg & 0x7F) as usize];
                    format!("{{\"ok\":true,\"reg\":{},\"val\":{}}}", reg & 0x7F, cur)
                }
                CtlReq::RfStationAdd { freq_hz, rssi_dbm, ctcss_deci_hz, dcs, label } => {
                    soc.bk4829.add_station_full(freq_hz, rssi_dbm, ctcss_deci_hz, dcs, label);
                    format!("{{\"ok\":true,\"stations\":{}}}", soc.bk4829.stations.len())
                }
                CtlReq::RfStationDel { freq_hz } => {
                    let removed = soc.bk4829.remove_station(freq_hz);
                    format!("{{\"ok\":true,\"removed\":{removed},\"stations\":{}}}", soc.bk4829.stations.len())
                }
                CtlReq::RfStationClear => {
                    soc.bk4829.clear_stations();
                    "{\"ok\":true,\"stations\":0}".to_string()
                }
                CtlReq::RfStationList => {
                    let items: Vec<String> = soc
                        .bk4829
                        .stations
                        .iter()
                        .map(|s| {
                            format!(
                                "{{\"freq_hz\":{},\"rssi_dbm\":{},\"ctcss\":{},\"dcs\":{},\"label\":\"{}\"}}",
                                s.freq_hz,
                                s.rssi_dbm,
                                s.ctcss,
                                s.dcs,
                                json_escape(&s.label)
                            )
                        })
                        .collect();
                    format!("{{\"ok\":true,\"stations\":[{}]}}", items.join(","))
                }
                CtlReq::InjectDtmf { code } => {
                    let mut sent = 0usize;
                    for ch in code.chars() {
                        if soc.bk4829.inject_dtmf(ch) {
                            sent += 1;
                        }
                    }
                    format!("{{\"ok\":true,\"sent\":{sent}}}")
                }
                CtlReq::InjectFsk { data } => {
                    let words = soc.bk4829.inject_fsk_bytes(&data);
                    format!("{{\"ok\":true,\"words\":{words}}}")
                }
                CtlReq::FskTxDrain => {
                    let bytes = soc.bk4829.drain_fsk_tx_bytes();
                    format!("{{\"ok\":true,\"hex\":\"{}\"}}", hex_encode(&bytes))
                }
                CtlReq::SetTurbo { turbo: t } => {
                    turbo = t;
                    last_pace_wall = Instant::now();
                    "{\"ok\":true}".to_string()
                }
                CtlReq::Peek { addr, len } => {
                    let mut buf = Vec::with_capacity(len);
                    for i in 0..len {
                        buf.push(soc.read_u8(addr.wrapping_add(i as u32)));
                    }
                    format!("{{\"ok\":true,\"hex\":\"{}\"}}", hex_encode(&buf))
                }
                CtlReq::Poke { addr, data } => {
                    let mut written = 0usize;
                    for (i, &b) in data.iter().enumerate() {
                        if soc.poke_sram_u8(addr.wrapping_add(i as u32), b) {
                            written += 1;
                        }
                    }
                    format!("{{\"ok\":true,\"written\":{written}}}")
                }
                CtlReq::SerialLog => {
                    let items: Vec<String> = soc
                        .serial_lines
                        .iter()
                        .map(|s| format!("\"{}\"", json_escape(s)))
                        .collect();
                    format!("{{\"ok\":true,\"lines\":[{}]}}", items.join(","))
                }
                CtlReq::ResetFaults => {
                    cpu.hardfault_count = 0;
                    cpu.last_fault_frame = None;
                    "{\"ok\":true}".to_string()
                }
                CtlReq::Quit => {
                    running = false;
                    "{\"ok\":true}".to_string()
                }
            };
            let _ = reply.send(resp);
        }

        if !running {
            break;
        }

        if !soc.powered || dbg_halted {
            thread::sleep(Duration::from_millis(4));
            last_pace_wall = Instant::now();
            continue;
        }

        // 3. Execute CPU slice (~0.25 ms bursts when RigWire client connected so UART frame timers stay real-time)
        let client_connected = serial_client.is_some();
        let effective_turbo = turbo && !client_connected;
        let has_wire_traffic = !soc.uart_rx_fifo.is_empty() || soc.usart1_rx_dr.is_some();
        let slice_us: u64 = if effective_turbo {
            5_000
        } else if has_wire_traffic {
            250
        } else {
            1_000
        };
        let target_us = soc.virtual_us.wrapping_add(slice_us);
        if soc.stock_dfu_active {
            if soc.step_stock_bootloader(slice_us) {
                cpu.reset(&mut soc);
            }
        } else {
            // If `dfu.mod` handed off into our stub bootloader ROM (0x0800_0000..app_base),
            // drive the behavioral Quansheng DFU protocol concurrently while Armv6mCpu executes
            // the real 30 Hz `dfu_hook.bin` SysTick ISR in Upper SRAM!
            let in_stub_bl = !soc.has_external_bootloader
                && cpu.pc >= soc::FLASH_BASE
                && cpu.pc < soc::FLASH_BASE + soc.bl_profile.app_flash_offset() as u32;
            if in_stub_bl {
                if soc.sram[0x20] == 0 {
                    soc.sram[0x20] = 1; // enter standby once __main starts
                }
                if soc.step_stock_bootloader(0) {
                    cpu.reset(&mut soc);
                }
            }
            let mut guard = 0u32;
            let has_bps = !breakpoints.is_empty();
            while soc.virtual_us < target_us && guard < 300_000 {
                let was_wfi = cpu.halted_wfi;
                let cyc_before = soc.virtual_cycles;
                cpu.step(&mut soc, effective_turbo);
                let dc = soc.virtual_cycles.wrapping_sub(cyc_before);
                if was_wfi {
                    soc.sleep_cycles = soc.sleep_cycles.wrapping_add(dc);
                } else {
                    soc.active_cycles = soc.active_cycles.wrapping_add(dc);
                }
                guard += 1;
                if soc.watchpoint_hit.is_some() {
                    dbg_halted = true;
                    dbg_halt_reason = "watchpoint";
                    break;
                }
                if has_bps && breakpoints.contains(&(cpu.pc & !1)) {
                    dbg_halted = true;
                    dbg_halt_reason = "breakpoint";
                    break;
                }
                if has_wire_traffic && !soc.uart_tx_fifo.is_empty() && (guard & 0x3F) == 0 {
                    // Flush response bytes out to TCP socket immediately!
                    break;
                }
            }
        }
        soc.keypad.tick_ms(soc.virtual_us / 1000);

        // 4. Periodic SPI Flash flush (every 500 ms if dirty)
        if last_flush_wall.elapsed() >= Duration::from_millis(500) {
            soc.spiflash.flush();
            last_flush_wall = Instant::now();
        }

        // 5. Real-time pacing when not in effective turbo mode (keeps idle host CPU < 1.5%)
        if !effective_turbo && !has_wire_traffic {
            let elapsed_wall = last_pace_wall.elapsed();
            let slice_dur = Duration::from_micros(slice_us);
            if elapsed_wall < slice_dur {
                thread::sleep(slice_dur - elapsed_wall);
            }
            last_pace_wall = Instant::now();
        } else {
            last_pace_wall = Instant::now();
        }
    }

    soc.spiflash.flush();
}
