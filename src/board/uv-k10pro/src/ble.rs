//! `PHY6235SC` BLE 5.4 transparent serial bridge handshake for Quansheng UV-K10 Pro.
//!
//! Verified against `K10Pro Bluetooth module & MCU interface.docx` and `K10PRO_ENG_v8.02.16`:
//! - Transport: `USART3` (`PB10` TX / `PB11` RX, `115200 8N1`, plaintext — no XOR).
//! - GATT profile on peer phone/PC: Service `0xFF12`, Write `0xFFF2`, Notify `0xFFF3`.
//! - Control frame: `AB CD | body_len:u16 | msg_type:u16 | msg_len:u16 | body | crc16_x25:u16 | DC BA`.
//!   - `800` (`0x0320`, BLE -> MCU): `O_BTMS_STARTUP_IND` (`version[16] + mac[6]`)
//!   - `801` (`0x0321`, MCU -> BLE): `O_MSBT_CONN_REQ` (`device_name[20]`)
//!   - `802` (`0x0322`, BLE -> MCU): `O_BTMS_CONN_RSP` (`status:u8`, `0 = ok`)
//!   - `803` (`0x0323`, BLE -> MCU): `O_BTMS_BLE_CONN_IND` (`conn_flag:u8`, `1 = connected`, `0 = disconnected`)
//! - Once `conn_flag == 1`, `PHY6235SC` forwards raw bytes transparently between `USART3` and
//!   GATT `0xFFF2`/`0xFFF3`, carrying COBS-framed `RigWire v2` natively without custom BLE firmware.

use kern_platform_traits::coproc::{
    CoprocBusKind, CoprocClass, CoprocDescriptor, CoprocIsa, CoprocProtocol,
};

pub const MSG_STARTUP_IND: u16 = 0x0320; // 800
pub const MSG_CONN_REQ: u16 = 0x0321; // 801
pub const MSG_CONN_RSP: u16 = 0x0322; // 802
pub const MSG_BLE_CONN_IND: u16 = 0x0323; // 803

pub const GATT_SERVICE_UUID16: u16 = 0xFF12;
pub const GATT_WRITE_UUID16: u16 = 0xFFF2;
pub const GATT_NOTIFY_UUID16: u16 = 0xFFF3;
/// PhyPlus built-in BLE OTA DFU service UUID (`5833ff01-9b8b-5191-6142-22a4536ef123`).
pub const GATT_PHYPLUS_OTA_PREFIX: u32 = 0x5833_FF01;

/// Declarative hardware descriptor matching `src/board/uv-k10pro/board.toml` `[[coproc]]`.
///
/// Explicitly distinguishes `hw_classes` (silicon + PCB capability unlocked by modded `Farad-BT`)
/// from `stock_classes` (what unmodified factory `PHY6235SC` firmware exposes out-of-the-box).
pub const PHY6235SC_DESC: CoprocDescriptor = CoprocDescriptor {
    chip_id: *b"P623",
    hw_classes: CoprocClass::TRANSPORT.0
        | CoprocClass::RADIO_2G4.0
        | CoprocClass::PERIPH_HUB.0
        | CoprocClass::HID_GADGET.0
        | CoprocClass::CRYPTO.0
        | CoprocClass::COMPUTE.0
        | CoprocClass::SPOOL.0
        | CoprocClass::SECURITY_PAIR.0
        | CoprocClass::DFU.0
        | CoprocClass::BRIDGE_LEGACY.0,
    stock_classes: CoprocClass::TRANSPORT.0 | CoprocClass::DFU.0 | CoprocClass::BRIDGE_LEGACY.0,
    baud_boot: 115_200,
    baud_fast: 921_600,
    flash_kb: 256,
    sram_kb: 8,
    isa: CoprocIsa::Rv32Imacb as u8,
    bus: CoprocBusKind::Uart as u8,
    slot: 0,
    hw_flags: CoprocDescriptor::HW_FLAG_POWER_GATE
        | CoprocDescriptor::HW_FLAG_HIZ_ON_OFF
        | CoprocDescriptor::HW_FLAG_STOCK_WIRELESS_OTA,
    protocol: CoprocProtocol::RigWire as u8,
    reserved: [0; 3],
};

/// Empirical stock-firmware pacing guardrails (verified on hardware by Olafi `k10_ble.c`):
/// - Stock PHY6235SC drops MCU->BLE bytes while servicing a phone write -> require >=30 ms RX quiet.
/// - Stock PHY6235SC disconnects above ~31 fps -> enforce >=60 ms inter-frame gap, <=148 B batches.
pub const STOCK_RX_QUIET_MS: u16 = 30;
pub const STOCK_TX_GAP_MS: u16 = 60;
pub const STOCK_MAX_FRAME_PAYLOAD: usize = 148;

/// Maximum control frame size (`AB CD` + `len(2)` + `type(2)` + `mlen(2)` + `22 B` + `crc(2)` + `DC BA` = `34 B`).
const CTRL_BUF_CAP: usize = 40;

/// Link lifecycle state for the `PHY6235SC` BLE coprocessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BleLinkState {
    /// Powered off or awaiting `800` (`O_BTMS_STARTUP_IND`).
    Booting,
    /// Received `800`; waiting for host to send `801` (`O_MSBT_CONN_REQ`) and receive `802`.
    Configuring,
    /// Advertising under the configured BLE name, ready for GATT connection.
    Advertising,
    /// GATT peer connected (`803`, `conn_flag = 1`); transparent `RigWire v2` passthrough active.
    Connected,
    /// Host holds `USART3` silent while peer flashes `PHY6235SC` via `5833FF01` BLE OTA.
    DfuOtaHold,
}

/// Event yielded when feeding a byte from `USART3` into [`Phy6235Link`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BleRxEvent {
    /// Byte consumed as part of a `PHY6235SC` control frame; no action yet.
    Consumed,
    /// `800` startup indication parsed; caller should transmit `encode_conn_req(...)`.
    StartupReady,
    /// `802` configuration response (`true` if `status == 0`).
    Configured(bool),
    /// `803` BLE connection state changed (`true` = connected, `false` = disconnected).
    ConnectionChanged(bool),
    /// Transparent passthrough payload byte for `SerialRouter` / `RigWire v2`.
    Passthrough(u8),
    /// False `0xAB` header byte followed by a non-`0xCD` byte; caller must emit both in order.
    PassthroughPair(u8, u8),
}

/// CRC-16/X25 (`poly = 0x8408`, `init = 0xFFFF`, `xorout = 0xFFFF`), matching `K10PRO_ENG_v8.02.16`.
pub fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0x8408;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// Encode `801` (`O_MSBT_CONN_REQ`) to set the BLE advertising name (up to 20 ASCII bytes).
///
/// Returns the exact 32-byte frame to write over `USART3` at `115200 8N1`.
pub fn encode_conn_req(name: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[0] = 0xAB;
    out[1] = 0xCD;
    // body_len = 24 (msg_type:2 + msg_len:2 + device_name:20)
    out[2] = 24;
    out[3] = 0;
    let t = MSG_CONN_REQ.to_le_bytes();
    out[4] = t[0];
    out[5] = t[1];
    out[6] = 20;
    out[7] = 0;
    let copy_len = name.len().min(20);
    out[8..8 + copy_len].copy_from_slice(&name[..copy_len]);
    let crc = crc16_x25(&out[4..28]).to_le_bytes();
    out[28] = crc[0];
    out[29] = crc[1];
    out[30] = 0xDC;
    out[31] = 0xBA;
    out
}

/// Zero-heap `PHY6235SC` control/passthrough demuxer & empirical stock pacer for `USART3`.
pub struct Phy6235Link {
    state: BleLinkState,
    buf: [u8; CTRL_BUF_CAP],
    len: usize,
    expected: usize,
    /// Milliseconds elapsed since the last RX byte arrived from `USART3` (saturates at `u16::MAX`).
    rx_quiet_ms: u16,
    /// Milliseconds elapsed since the last outbound frame was sent to `USART3`.
    tx_gap_ms: u16,
    /// True when the startup banner matched `"FARAD-BT*"` (disables stock pacing limits).
    pub enhanced_coproc: bool,
    pub version: [u8; 16],
    pub mac: [u8; 6],
}

impl Phy6235Link {
    pub const fn new() -> Self {
        Self {
            state: BleLinkState::Booting,
            buf: [0u8; CTRL_BUF_CAP],
            len: 0,
            expected: 0,
            rx_quiet_ms: STOCK_RX_QUIET_MS,
            tx_gap_ms: STOCK_TX_GAP_MS,
            enhanced_coproc: false,
            version: [0u8; 16],
            mac: [0u8; 6],
        }
    }

    #[inline]
    pub const fn state(&self) -> BleLinkState {
        self.state
    }

    #[inline]
    pub const fn is_connected(&self) -> bool {
        matches!(self.state, BleLinkState::Connected)
    }

    /// Enter `5833FF01` BLE OTA hold mode (host silences `USART3` TX and inhibits sleep).
    #[inline]
    pub fn enter_dfu_ota_hold(&mut self) {
        self.state = BleLinkState::DfuOtaHold;
        self.len = 0;
        self.expected = 0;
    }

    /// Advance the stock-module pacing timers by `delta_ms`.
    #[inline]
    pub fn tick_ms(&mut self, delta_ms: u16) {
        self.rx_quiet_ms = self.rx_quiet_ms.saturating_add(delta_ms);
        self.tx_gap_ms = self.tx_gap_ms.saturating_add(delta_ms);
    }

    /// Returns `true` when it is safe to transmit the next outbound frame on `USART3`.
    ///
    /// In `StockBridge` mode, enforces the empirical `30 ms` RX-quiet guard and `60 ms` TX gap;
    /// in `FaradEnhanced` mode, returns `true` immediately; in `DfuOtaHold`, always returns `false`.
    #[inline]
    pub const fn can_tx(&self) -> bool {
        if matches!(self.state, BleLinkState::DfuOtaHold) {
            return false;
        }
        if self.enhanced_coproc {
            return true;
        }
        self.rx_quiet_ms >= STOCK_RX_QUIET_MS && self.tx_gap_ms >= STOCK_TX_GAP_MS
    }

    /// Record that an outbound frame was just written to `USART3`.
    #[inline]
    pub fn note_tx_sent(&mut self) {
        self.tx_gap_ms = 0;
    }

    pub fn reset(&mut self) {
        self.state = BleLinkState::Booting;
        self.len = 0;
        self.expected = 0;
        self.rx_quiet_ms = STOCK_RX_QUIET_MS;
        self.tx_gap_ms = STOCK_TX_GAP_MS;
        self.enhanced_coproc = false;
    }

    /// Feed one byte received from `USART3`.
    pub fn push_byte(&mut self, b: u8) -> BleRxEvent {
        self.rx_quiet_ms = 0;
        if matches!(self.state, BleLinkState::DfuOtaHold) {
            return BleRxEvent::Consumed;
        }
        // Check for control frame start `AB CD` even while connected so `803` disconnect
        // (`conn_flag = 0`) is intercepted cleanly.
        if self.len == 0 {
            if b == 0xAB {
                self.buf[0] = b;
                self.len = 1;
                self.expected = 0;
                return BleRxEvent::Consumed;
            }
            return if self.is_connected() {
                BleRxEvent::Passthrough(b)
            } else {
                BleRxEvent::Consumed
            };
        }

        if self.len == 1 {
            if b == 0xCD {
                self.buf[1] = b;
                self.len = 2;
                return BleRxEvent::Consumed;
            }
            if b == 0xAB {
                // Consecutive 0xAB: emit the first 0xAB if connected and keep the second buffered.
                return if self.is_connected() {
                    BleRxEvent::Passthrough(0xAB)
                } else {
                    BleRxEvent::Consumed
                };
            }
            // False `0xAB` inside transparent stream: flush both bytes in order if connected.
            self.len = 0;
            return if self.is_connected() {
                BleRxEvent::PassthroughPair(0xAB, b)
            } else {
                BleRxEvent::Consumed
            };
        }

        if self.len < CTRL_BUF_CAP {
            self.buf[self.len] = b;
            self.len += 1;
        } else {
            self.len = 0;
            self.expected = 0;
            return BleRxEvent::Consumed;
        }

        if self.len == 4 {
            let body_len = u16::from_le_bytes([self.buf[2], self.buf[3]]) as usize;
            let total = body_len + 8; // AB CD (2) + len (2) + body + crc (2) + DC BA (2)
            if body_len < 4 || total > CTRL_BUF_CAP {
                self.len = 0;
                self.expected = 0;
                return BleRxEvent::Consumed;
            }
            self.expected = total;
            return BleRxEvent::Consumed;
        }

        if self.expected > 0 && self.len == self.expected {
            let total = self.expected;
            self.len = 0;
            self.expected = 0;
            return self.parse_frame(total);
        }

        BleRxEvent::Consumed
    }

    fn parse_frame(&mut self, total: usize) -> BleRxEvent {
        if self.buf[total - 2] != 0xDC || self.buf[total - 1] != 0xBA {
            return BleRxEvent::Consumed;
        }
        let body_end = total - 4;
        let rx_crc = u16::from_le_bytes([self.buf[body_end], self.buf[body_end + 1]]);
        if rx_crc != 0xFFFF && rx_crc != crc16_x25(&self.buf[4..body_end]) {
            return BleRxEvent::Consumed;
        }
        let msg_type = u16::from_le_bytes([self.buf[4], self.buf[5]]);
        let payload = &self.buf[8..body_end];
        match msg_type {
            MSG_STARTUP_IND if payload.len() >= 22 => {
                self.version.copy_from_slice(&payload[..16]);
                self.mac.copy_from_slice(&payload[16..22]);
                self.enhanced_coproc =
                    self.version.starts_with(b"FARAD-CP") || self.version.starts_with(b"FARAD-BT");
                self.state = BleLinkState::Configuring;
                BleRxEvent::StartupReady
            }
            MSG_CONN_RSP if !payload.is_empty() => {
                let ok = payload[0] == 0;
                if ok {
                    self.state = BleLinkState::Advertising;
                }
                BleRxEvent::Configured(ok)
            }
            MSG_BLE_CONN_IND if !payload.is_empty() => {
                let connected = payload[0] != 0;
                self.state = if connected {
                    BleLinkState::Connected
                } else {
                    BleLinkState::Advertising
                };
                BleRxEvent::ConnectionChanged(connected)
            }
            _ => BleRxEvent::Consumed,
        }
    }
}

impl Default for Phy6235Link {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_ctrl_frame(msg_type: u16, payload: &[u8]) -> [u8; CTRL_BUF_CAP] {
        let mut f = [0u8; CTRL_BUF_CAP];
        let body_len = (4 + payload.len()) as u16;
        f[0] = 0xAB;
        f[1] = 0xCD;
        f[2..4].copy_from_slice(&body_len.to_le_bytes());
        f[4..6].copy_from_slice(&msg_type.to_le_bytes());
        f[6..8].copy_from_slice(&(payload.len() as u16).to_le_bytes());
        f[8..8 + payload.len()].copy_from_slice(payload);
        let crc = crc16_x25(&f[4..8 + payload.len()]);
        f[8 + payload.len()..10 + payload.len()].copy_from_slice(&crc.to_le_bytes());
        f[10 + payload.len()] = 0xDC;
        f[11 + payload.len()] = 0xBA;
        f
    }

    #[test]
    fn crc16_x25_matches_standard_vector() {
        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn phy6235_full_bootstrap_and_transparent_passthrough() {
        let mut link = Phy6235Link::new();
        assert_eq!(link.state(), BleLinkState::Booting);

        // 1. BLE -> MCU: 800 Startup Ind (16B version + 6B MAC)
        let mut startup = [0u8; 22];
        startup[..7].copy_from_slice(b"PHY6235");
        startup[16..22].copy_from_slice(&[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);
        let f800 = build_ctrl_frame(MSG_STARTUP_IND, &startup);
        let mut last = BleRxEvent::Consumed;
        for &b in &f800[..34] {
            last = link.push_byte(b);
        }
        assert_eq!(last, BleRxEvent::StartupReady);
        assert_eq!(link.state(), BleLinkState::Configuring);
        assert_eq!(link.mac, [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]);

        // 2. MCU -> BLE: 801 Conn Req ("FARAD-K10P")
        let req = encode_conn_req(b"FARAD-K10P");
        assert_eq!(&req[0..2], &[0xAB, 0xCD]);
        assert_eq!(&req[30..32], &[0xDC, 0xBA]);
        assert_eq!(u16::from_le_bytes([req[4], req[5]]), MSG_CONN_REQ);
        assert_eq!(&req[8..18], b"FARAD-K10P");

        // 3. BLE -> MCU: 802 Conn Rsp (status = 0)
        let f802 = build_ctrl_frame(MSG_CONN_RSP, &[0]);
        for &b in &f802[..13] {
            last = link.push_byte(b);
        }
        assert_eq!(last, BleRxEvent::Configured(true));
        assert_eq!(link.state(), BleLinkState::Advertising);

        // 4. BLE -> MCU: 803 Connected (conn_flag = 1)
        let f803_on = build_ctrl_frame(MSG_BLE_CONN_IND, &[1]);
        for &b in &f803_on[..13] {
            last = link.push_byte(b);
        }
        assert_eq!(last, BleRxEvent::ConnectionChanged(true));
        assert!(link.is_connected());

        // 5. Transparent RigWire COBS byte passes straight through
        assert_eq!(link.push_byte(0x00), BleRxEvent::Passthrough(0x00));
        assert_eq!(link.push_byte(0x42), BleRxEvent::Passthrough(0x42));

        // 6. BLE -> MCU: 803 Disconnected (conn_flag = 0)
        let f803_off = build_ctrl_frame(MSG_BLE_CONN_IND, &[0]);
        for &b in &f803_off[..13] {
            last = link.push_byte(b);
        }
        assert_eq!(last, BleRxEvent::ConnectionChanged(false));
        assert_eq!(link.state(), BleLinkState::Advertising);
    }

    #[test]
    fn false_0xab_in_passthrough_preserves_both_bytes() {
        let mut link = Phy6235Link::new();
        let f803_on = build_ctrl_frame(MSG_BLE_CONN_IND, &[1]);
        for &b in &f803_on[..13] {
            let _ = link.push_byte(b);
        }
        assert_eq!(link.push_byte(0xAB), BleRxEvent::Consumed);
        assert_eq!(
            link.push_byte(0x55),
            BleRxEvent::PassthroughPair(0xAB, 0x55)
        );
        assert_eq!(link.push_byte(0xAB), BleRxEvent::Consumed);
        assert_eq!(link.push_byte(0xAB), BleRxEvent::Passthrough(0xAB));
        assert_eq!(
            link.push_byte(0x11),
            BleRxEvent::PassthroughPair(0xAB, 0x11)
        );
    }

    #[test]
    fn stock_pacer_enforces_quiet_and_gap_while_farad_bt_bypasses() {
        let mut link = Phy6235Link::new();
        assert!(link.can_tx());
        let _ = link.push_byte(0x00);
        assert!(!link.can_tx(), "RX activity must hold stock TX for 30 ms");
        link.tick_ms(29);
        assert!(!link.can_tx());
        link.tick_ms(1);
        assert!(link.can_tx());
        link.note_tx_sent();
        assert!(
            !link.can_tx(),
            "TX must wait 60 ms inter-frame gap on stock"
        );
        link.tick_ms(60);
        assert!(link.can_tx());

        // Switching to Farad-BT banner unlocks immediate TX; DFU OTA hold silences TX.
        let mut startup = [0u8; 22];
        startup[..8].copy_from_slice(b"FARAD-BT");
        let f800 = build_ctrl_frame(MSG_STARTUP_IND, &startup);
        for &b in &f800[..34] {
            let _ = link.push_byte(b);
        }
        assert!(link.enhanced_coproc);
        link.note_tx_sent();
        assert!(link.can_tx());

        link.enter_dfu_ota_hold();
        assert!(!link.can_tx());
    }
}
