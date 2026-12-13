#!/usr/bin/env python3
import sys
import struct
import time
import serial
import math
import argparse
import os
import glob
import hashlib
import select
import socket
import zlib
from pathlib import Path
from serial.tools import list_ports

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402

cli_ui.init_console()
_C = cli_ui.ansi_map()
RESET = _C["RESET"]
BOLD = _C["BOLD"]
INVERT = _C["INVERT"]
RED = _C["RED"]
GREEN = _C["GREEN"]
YELLOW = _C["YELLOW"]
BLUE = _C["BLUE"]
CYAN = _C["CYAN"]
WHITE = _C["WHITE"]
GRAY = _C["GRAY"]

# ========== CONFIG ==========
BAUDRATE = 38400
VID_PID_TARGET = "36b7:0001" 

# ========== PROTOCOL VALUES ==========
# UV-K1 / UV-K5v3 (7.0x bootloader)
MSG_NOTIFY_DEV_INFO = 0x0518
MSG_NOTIFY_BL_VER   = 0x0530
MSG_PROG_FW         = 0x0519
MSG_PROG_FW_RESP    = 0x051A
MSG_REBOOT          = 0x05DD

# UV-K10 Pro (8.01.xx / 8.02.xx bootloader & K8 CPS, verified against radio-dump.bin)
MSG_K10_HELLO        = 0x02BC
MSG_K10_HELLO_RESP   = 0x02BD
MSG_K10_PROV_WRITE   = 0x02BE
MSG_K10_PROV_RESP    = 0x02BF
MSG_K10_DEV_INFO     = 0x02C0
MSG_K10_BL_VER       = 0x02D8
MSG_K10_PROG_FW      = 0x02C1
MSG_K10_PROG_FW_RESP = 0x02C2
MSG_K10_FLASH_READ   = 0x02C3
MSG_K10_FLASH_RRESP  = 0x02C4
MSG_K10_FLASH_WRITE  = 0x02C5
MSG_K10_FLASH_WRESP  = 0x02C6

OBFUS_TBL = [
  0x16, 0x6c, 0x14, 0xe6, 0x2e, 0x91, 0x0d, 0x40,
  0x21, 0x35, 0xd5, 0x40, 0x13, 0x03, 0xe9, 0x80
]

# ========== TUI HELPERS ==========

def print_header():
    cli_ui.header("Kern Firmware Flasher", "Cross-platform serial bootloader utility")

def log_info(msg):    cli_ui.info(msg)
def log_ok(msg):      cli_ui.ok(msg)
def log_warn(msg):    cli_ui.warn(msg)
def log_err(msg):     cli_ui.err(msg); sys.exit(cli_ui.EXIT_ERR)
def log_debug(msg):   print(f"{GRAY}[DEBUG] {msg}{RESET}", file=sys.stderr)

def draw_progress(current, total, width=25, status_override=None, color_override=None, stats=None):
    uni = cli_ui.supports_unicode()
    if status_override:
        bar = ("█" if uni else "#") * width
        return f"{color_override or ''}[{bar}]{RESET} {BOLD}{status_override}{RESET}"
    return cli_ui.progress_bar(current, total, width=width, stats=stats)




# ========== PORT SELECTION ==========

def find_port(custom_port=None):
    if custom_port:
        return custom_port, "Custom"

    ports = list(list_ports.comports())

    # Priority 1: Match VID:PID
    for p in ports:
        if p.vid is not None and p.pid is not None:
            vid_pid = f"{p.vid:04x}:{p.pid:04x}".lower()
            if vid_pid == VID_PID_TARGET:
                return p.device, f"Auto-Detected ({vid_pid})"

    # Priority 2: Cross-platform USB serial candidates (Linux ttyACM/ttyUSB, macOS cu.usb*, Windows COM*)
    candidates = [p for p in ports if cli_ui.is_usb_serial_device(p.device)]
    if len(candidates) == 1:
        return candidates[0].device, "Auto-Detected (Candidate)"

    return None, None

class _TcpSerial:
    """Minimal pyserial-compatible non-blocking TCP adapter for `kern-emu` bootloader ports."""

    def __init__(self, host: str, port: int, timeout: float = 0.0001):
        self._sock = socket.create_connection((host or "127.0.0.1", int(port)), timeout=2.0)
        try:
            self._sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        except OSError:
            pass
        self._sock.setblocking(False)
        self._rx = bytearray()

    def _pump(self) -> None:
        while True:
            try:
                r, _, _ = select.select([self._sock], [], [], 0.0)
                if not r:
                    break
                chunk = self._sock.recv(4096)
                if not chunk:
                    break
                self._rx.extend(chunk)
            except (BlockingIOError, OSError):
                break

    @property
    def in_waiting(self) -> int:
        self._pump()
        return len(self._rx)

    def read(self, size: int = 1) -> bytes:
        self._pump()
        n = min(max(int(size), 0), len(self._rx))
        if n <= 0:
            return b""
        out = bytes(self._rx[:n])
        del self._rx[:n]
        return out

    def write(self, data: bytes | bytearray) -> int:
        self._sock.sendall(data)
        return len(data)

    def reset_input_buffer(self) -> None:
        self._pump()
        self._rx.clear()

    def close(self) -> None:
        try:
            self._sock.close()
        except OSError:
            pass


def open_port(port: str, baudrate: int = BAUDRATE, timeout: float = 0.0001, write_timeout=None):
    """Opens either a physical serial port or a `kern-emu` `tcp://host:port` / `socket://host:port` endpoint."""
    if isinstance(port, str) and port.startswith(("tcp://", "socket://")):
        hp = port.removeprefix("tcp://").removeprefix("socket://")
        host, pstr = hp.rsplit(":", 1)
        return _TcpSerial(host, int(pstr), timeout=timeout)
    return serial.Serial(port, baudrate=baudrate, timeout=timeout, write_timeout=write_timeout)


# ========== PROTOCOL CLASS ==========

class Protocol:
    def __init__(self, port):
        self.port = port
        self.ser = None
        self.rx_buffer = bytearray()
        self.verbose = False
        self.total_rx = 0
        self.use_x25 = False  # True for UV-K10 Pro (8.0x) / K8 CPS (CRC-16/X25: poly 0x8408, init 0xFFFF, xorout 0xFFFF)

    def connect(self):
        try:
            # SerialTool parity settings: 0.0001s timeout, no DTR/RTS touch
            self.ser = open_port(self.port, baudrate=BAUDRATE, timeout=0.0001, write_timeout=None)
            self.ser.reset_input_buffer()
        except Exception as e:
            log_err(f"Connection failed: {e}")

    def close(self):
        if self.ser: self.ser.close()

    def crc16(self, data):
        if self.use_x25:
            return self.crc16_x25(data)
        crc = 0
        for b in data:
            crc ^= b << 8
            for _ in range(8):
                if crc & 0x8000:
                    crc = ((crc << 1) ^ 0x1021) & 0xFFFF
                else:
                    crc = (crc << 1) & 0xFFFF
        return crc & 0xFFFF

    @staticmethod
    def crc16_x25(data):
        """CRC-16/X25 (IBM-SDLC): reflected poly 0x8408, init 0xFFFF, xorout 0xFFFF (check b'123456789' -> 0x906E)."""
        crc = 0xFFFF
        for b in data:
            crc ^= b
            for _ in range(8):
                if crc & 1:
                    crc = (crc >> 1) ^ 0x8408
                else:
                    crc >>= 1
        return (~crc) & 0xFFFF

    def obfuscate(self, data):
        for i in range(len(data)):
            data[i] ^= OBFUS_TBL[i % 16]

    def make_packet(self, msg_type, payload=b'', declared_len=None, use_xor=True):
        # Body Construction
        inner_len = len(payload) if declared_len is None else int(declared_len)
        msg_body = bytearray(struct.pack('<HH', msg_type, inner_len) + payload)
        
        # Padding (Even Length)
        if len(msg_body) % 2 != 0:
            msg_body.append(0x00)
            
        # CRC (CRC-16/X25 for UV-K10 Pro 8.0x / K8 CPS, CRC-16/XMODEM for UV-K1/K5 7.0x)
        crc = self.crc16(msg_body)
        
        # Encrypt Body+CRC
        to_obfus = bytearray(msg_body) + struct.pack('<H', crc)
        if use_xor:
            self.obfuscate(to_obfus)
        
        # Packet Wrap
        pkt = bytearray()
        pkt += struct.pack('<H', 0xCDAB)
        pkt += struct.pack('<H', len(msg_body))
        pkt += to_obfus
        pkt += struct.pack('<H', 0xBADC)
        return pkt

    def send(self, msg_type, payload=b'', declared_len=None, use_xor=True):
        pkt = self.make_packet(msg_type, payload, declared_len=declared_len, use_xor=use_xor)
        if self.verbose: log_debug(f"TX: {pkt.hex()}")
        self.ser.write(pkt)

    def fetch_message(self):
        if self.ser.in_waiting:
            try:
                c = self.ser.read(self.ser.in_waiting)
                if c:
                    self.total_rx += len(c)
                    if self.verbose: log_debug(f"RX: {c.hex()}")
                    self.rx_buffer.extend(c)
            except OSError: pass

        buf = self.rx_buffer
        if len(buf) < 8: return None

        # Find Header
        idx = buf.find(b'\xAB\xCD')
        if idx == -1:
            if buf[-1] == 0xAB: del buf[:-1]
            else: del buf[:]
            return None
        
        if idx > 0:
            del buf[:idx]
            idx = 0

        if len(buf) < 4: return None
        
        msg_len = struct.unpack('<H', buf[2:4])[0]
        if msg_len > 1024:
            del buf[:2]
            return None

        full_size = msg_len + 8
        if len(buf) < full_size: return None
        
        tail = struct.unpack('<H', buf[full_size-2:full_size])[0]
        if tail != 0xBADC:
            del buf[:2]
            return None
            
        encrypted = buf[4 : full_size-2]
        self.obfuscate(encrypted)
        
        if len(encrypted) < 4:
            del buf[:full_size]
            return None

        m_type = struct.unpack('<H', encrypted[0:2])[0]
        payload = encrypted[4:-2]
        
        del buf[:full_size]
        return (m_type, payload)


# ========== FLASHER LOGIC ==========

def flash_process(proto, fw_data):
    # 1. Handshake
    log_info("Waiting for bootloader (Hold PTT + Turn ON)...")
    
    start = time.time()
    last_ts = 0
    acc = 0
    dev_info = None
    
    spinner = "|/-\\"
    spin_idx = 0
    
    while time.time() - start < 15:
        msg = proto.fetch_message()
        if not msg:
            # Spinner
            elapsed = time.time() - start
            if elapsed > 1.0:
                 sys.stdout.write(f"\r {spinner[spin_idx]} ")
                 sys.stdout.flush()
                 spin_idx = (spin_idx + 1) % 4
            time.sleep(0.01)
            continue
            
        m_type, data = msg
        sys.stdout.write("\r   \r") # Clear spinner
        
        if m_type in (MSG_NOTIFY_DEV_INFO, MSG_K10_DEV_INFO):
            now = time.time()
            dt = (now - last_ts) * 1000
            last_ts = now
            
            # JS Timing Logic
            if 5 <= dt <= 1000:
                acc += 1
                if acc >= 5:
                    uid = data[:16]
                    ver_raw = data[16:].split(b'\x00')[0]
                    dev_info = (uid, ver_raw.decode('utf-8', errors='ignore'), m_type == MSG_K10_DEV_INFO)
                    break
            else:
                acc = 0
                
    if not dev_info:
        log_err("Timeout. Bootloader not found.")
        
    uid, ver, is_k10 = dev_info
    bl_tag = "UV-K10 Pro 8.0x" if is_k10 else "UV-K1 7.0x"
    log_ok(f"Bootloader Found ({bl_tag}): {BOLD}{ver}{RESET} (UID: {uid.hex()[:8]}...)")
    
    # 2. Handshake Reply
    proto.use_x25 = is_k10
    beacon_cmd = MSG_K10_DEV_INFO if is_k10 else MSG_NOTIFY_DEV_INFO
    ver_cmd = MSG_K10_BL_VER if is_k10 else MSG_NOTIFY_BL_VER
    prog_cmd = MSG_K10_PROG_FW if is_k10 else MSG_PROG_FW
    resp_cmd = MSG_K10_PROG_FW_RESP if is_k10 else MSG_PROG_FW_RESP

    acc = 0
    retries = 0
    while acc < 3 and retries < 20:
        time.sleep(0.05)
        msg = proto.fetch_message()
        if msg and msg[0] == beacon_cmd:
            if acc == 0:
                if is_k10:
                    # K10 Pro 8.0x BL checks first 4 chars (e.g. "8.02" / "8.01") in a 24 B payload
                    ver_str = (ver[:4] + ".99").encode('ascii', errors='ignore')[:15]
                    payload = ver_str.ljust(24, b'\x00')
                else:
                    payload = ver[:4].encode('utf-8')
                proto.send(ver_cmd, payload)
            acc += 1
        retries += 1
    
    time.sleep(0.2)
    while proto.fetch_message(): pass
    
    # 3. Flash
    log_info("Flashing...")
    
    PAGE_SIZE = 256
    total_pages = math.ceil(len(fw_data) / PAGE_SIZE)
    ts = int(time.time()) & 0xFFFFFFFF
    
    start_flash = time.time()
    
    for page in range(total_pages):
        offset = page * PAGE_SIZE
        chunk = fw_data[offset : offset + PAGE_SIZE]
        
        # Payload
        if is_k10:
            payload = bytearray(272)
            struct.pack_into('<IHHHH', payload, 0, ts, page, total_pages, len(chunk), 0)
            payload[16 : 16 + len(chunk)] = chunk
        else:
            payload = bytearray(268)
            struct.pack_into('<IHH', payload, 0, ts, page, total_pages)
            payload[12 : 12 + len(chunk)] = chunk
        
        # Write Loop
        success = False
        attempts = 0
        while not success and attempts < 3:
            proto.send(prog_cmd, payload)
            
            # Wait ACK (page 0 on K10 Pro erases 120 KiB of internal flash first)
            ack_timeout = 6.0 if (is_k10 and page == 0) else 3.0
            ack_wait = time.time()
            while time.time() - ack_wait < ack_timeout:
                resp = proto.fetch_message()
                if not resp: 
                    time.sleep(0.005)
                    continue
                rt, rd = resp
                if rt == resp_cmd:
                   if is_k10 and len(rd) >= 7:
                       r_page, r_err = struct.unpack_from('<HB', rd, 4)
                       if r_page == page and r_err == 0:
                           success = True
                           break
                   elif not is_k10 and len(rd) >= 8:
                       r_page, r_err = struct.unpack_from('<HH', rd, 4)
                       if r_page == page and r_err == 0:
                           success = True
                           break
            
            if not success:
               attempts += 1
        
        if not success:
            print()
            log_err(f"Write failed at page {page}")
        
        # UI
        elapsed = time.time() - start_flash
        rate = (offset + len(chunk)) / elapsed / 1024 if elapsed > 0 else 0
        stats_str = f"{elapsed:.1f}s @ {rate:.1f} KB/s"
        
        if page + 1 == total_pages:
            line = draw_progress(page+1, total_pages, status_override=f"Complete ({stats_str})", color_override=GREEN)
        else:
            line = draw_progress(page+1, total_pages, stats=stats_str)
            
        sys.stdout.write(f"\r\033[K{line}")
        sys.stdout.flush()
        
    print() # Newline
    
    # Reboot (K10 Pro 8.0x auto-finalizes & reboots on final page)
    if not is_k10:
        proto.send(MSG_REBOOT)

# ========== KFW CONTAINER LOADER ==========

def load_kfw(file_path, target=None, mac_key=None, lms_pubkey=None, decrypt_key=None):
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    import kfw
    try:
        fw_bytes, tgt, parsed = kfw.select_firmware_for_target(
            file_path,
            target_slug=target,
            mac_key=kfw._parse_hex_key(mac_key, 16),
            lms_pubkey=kfw._parse_hex_key(lms_pubkey, 32),
            decrypt_key=kfw._parse_hex_key(decrypt_key, 16),
        )
    except kfw.KfwError as e:
        log_err(f"KFW Verification Failed: {e}")
    log_ok(
        f"Verified .kfw v{kfw.format_semver(parsed.fw_version)} "
        f"(target={tgt.slug}, sec_cnt={parsed.sec_cnt}, ascon={parsed.root_digest.hex()[:12]}..)"
    )
    return fw_bytes

def main():
    parser = argparse.ArgumentParser("flasher")
    parser.add_argument("--port", "-p", help="Serial port")
    parser.add_argument("--target", "-t", help="Target slug when flashing multi-target .kfw (e.g. uv-k1, uv-k10pro)")
    parser.add_argument("--mac-key", help="16-byte hex key (or file) to verify Ascon-128-MAC auth")
    parser.add_argument("--lms-pubkey", help="32-byte hex public key (or file) to verify PQ LMS-Ascon signature")
    parser.add_argument("--decrypt-key", help="16-byte hex key (or file) for encrypted .kfw payloads")
    parser.add_argument("file", nargs="?", help="Firmware file (.kfw or .bin)")
    parser.add_argument("--verbose", "-v", action="store_true")
    args = parser.parse_args()
    
    print_header()
    
    # Resolve File
    fw_file = args.file
    if not fw_file:
        # Priority: target/dist/*.kfw -> target/*.kfw -> dist/*.kfw -> target/dist/*.qs.bin -> target/firmware_packed.bin -> target/firmware.bin
        kfws = sorted(
            glob.glob("target/dist/*.kfw") + glob.glob("target/*.kfw") + glob.glob("dist/*.kfw"),
            key=os.path.getmtime,
            reverse=True,
        )
        if kfws:
            fw_file = kfws[0]
        else:
            qs_bins = sorted(glob.glob("target/dist/*.qs.bin"), key=os.path.getmtime, reverse=True)
            candidates = qs_bins + [
                "target/firmware_packed.bin",
                "target/firmware.bin",
                "firmware_packed.bin",
                "firmware.bin",
            ]
            for c in candidates:
                if os.path.exists(c):
                    fw_file = c
                    break

        if not fw_file:
            bins = sorted(glob.glob("build/*.bin") + glob.glob("target/*.bin"), key=os.path.getmtime, reverse=True)
            valid = [b for b in bins if not b.endswith("packed.bin")]
            if valid:
                fw_file = valid[0]
            
    if not fw_file or not os.path.exists(fw_file):
        log_err("No firmware file found.")

    # File Info
    size = os.path.getsize(fw_file)
    
    # Try .kfw Container Loader first
    fw_data = None
    if fw_file.endswith(".kfw"):
        fw_data = load_kfw(
            fw_file,
            target=args.target,
            mac_key=args.mac_key,
            lms_pubkey=args.lms_pubkey,
            decrypt_key=args.decrypt_key,
        )
        
    if fw_data:
        log_ok(f"Validated Container ({len(fw_data)/1024:.1f} KB plaintext payload)")
    else:
        log_info(f"Firmware: {BOLD}{os.path.basename(fw_file)}{RESET} ({size/1024:.1f} KB)")
        with open(fw_file, 'rb') as f:
            raw_data = bytearray(f.read())
        
        # If user passed a packed binary (*packed.bin), un-obfuscate it first!
        # flasher.py obfuscates packet payloads in transit, so pre-packed binaries
        # will get double-XOR'd into raw garbage in Flash memory if not converted here.
        if fw_file.endswith("packed.bin"):
            log_warn("Packed binary input detected! Converting to raw binary for transport...")
            for i in range(len(raw_data)):
                raw_data[i] ^= OBFUS_TBL[i % 16]
        fw_data = bytes(raw_data)

    # Resolve Port
    port, desc = find_port(args.port)
    if not port: 
        log_err("No suitable port found.")
        
    log_info(f"Port: {BOLD}{port}{RESET}")
    
    # Connect
    proto = Protocol(port)
    proto.verbose = args.verbose
    proto.connect()
    
    try:
        flash_process(proto, fw_data)
    except KeyboardInterrupt:
        print()
        log_warn("Cancelled.")
    finally:
        proto.close()

if __name__ == "__main__":
    main()
