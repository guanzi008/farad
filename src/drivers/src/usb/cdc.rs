//! USB CDC ACM (Communication Device Class / Abstract Control Model) Engine.
//!
//! Provides hardware-accelerated Virtual COM Port (VCP) serial streaming,
//! DTR/RTS line state management, line coding, and ring buffer I/O.

use super::regs::*;
use kern_platform_traits::usb::UsbBus;

pub const CDC_REQ_SET_LINE_CODING: u8 = 0x20;
pub const CDC_REQ_GET_LINE_CODING: u8 = 0x21;
pub const CDC_REQ_SET_CONTROL_LINE_STATE: u8 = 0x22;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct LineCoding {
    pub baudrate: u32,
    pub stop_bits: u8,
    pub parity: u8,
    pub data_bits: u8,
}

impl LineCoding {
    pub const fn default() -> Self {
        Self {
            baudrate: 115200,
            stop_bits: 0, // 1 stop bit
            parity: 0,    // None
            data_bits: 8, // 8 data bits
        }
    }
}

pub const CDC_RX_BUF_SIZE: usize = 128;

#[repr(C)]
pub struct CdcEngine {
    // Keep hot 1-byte fields first so UsbDriver places them within Thumb-1 imm5 (< 32 B).
    rx_head: u8,
    rx_tail: u8,
    rx_count: u8,
    tx_ready: bool,
    dtr: bool,
    rts: bool,
    line_coding: LineCoding,
    rx_buf: [u8; CDC_RX_BUF_SIZE],
}

impl CdcEngine {
    pub const fn new() -> Self {
        Self {
            line_coding: LineCoding::default(),
            dtr: false,
            rts: false,
            tx_ready: true,
            rx_buf: [0u8; CDC_RX_BUF_SIZE],
            rx_head: 0,
            rx_tail: 0,
            rx_count: 0,
        }
    }

    pub fn reset(&mut self) {
        self.dtr = false;
        self.rts = false;
        self.tx_ready = true;
        self.rx_head = 0;
        self.rx_tail = 0;
        self.rx_count = 0;
    }

    pub fn push_rx(&mut self, data: &[u8]) {
        for &b in data {
            if (self.rx_count as usize) < CDC_RX_BUF_SIZE {
                self.rx_buf[self.rx_head as usize] = b;
                self.rx_head = self.rx_head.wrapping_add(1) & ((CDC_RX_BUF_SIZE - 1) as u8);
                self.rx_count += 1;
            }
        }
    }

    /// Zero-copy drain directly from hardware USBD endpoint FIFO into the RX ring buffer.
    pub fn push_rx_from_fifo<B: UsbBus>(&mut self, bus: &B, ep: u8, count: usize) {
        let mut head = self.rx_head;
        let mut len = self.rx_count;
        for _ in 0..count {
            let b = bus.fifo_read_byte(ep);
            if (len as usize) < CDC_RX_BUF_SIZE {
                self.rx_buf[head as usize] = b;
                head = head.wrapping_add(1) & ((CDC_RX_BUF_SIZE - 1) as u8);
                len += 1;
            }
        }
        self.rx_head = head;
        self.rx_count = len;
    }

    pub fn pop_rx(&mut self, buf: &mut [u8]) -> usize {
        let total = (self.rx_count as usize).min(buf.len());
        if total == 0 {
            return 0;
        }
        let mut tail = self.rx_tail as usize;
        let src = self.rx_buf.as_ptr();
        let dst = buf.as_mut_ptr();
        let mut i = 0usize;
        while i < total {
            unsafe {
                *dst.add(i) = *src.add(tail);
            }
            tail = (tail + 1) & (CDC_RX_BUF_SIZE - 1);
            i += 1;
        }
        self.rx_tail = tail as u8;
        self.rx_count -= total as u8;
        total
    }

    pub fn rx_available(&self) -> usize {
        self.rx_count as usize
    }

    #[inline(always)]
    pub fn rx_free(&self) -> usize {
        CDC_RX_BUF_SIZE - (self.rx_count as usize)
    }

    #[inline(always)]
    pub fn is_dtr(&self) -> bool {
        self.dtr
    }

    #[inline(always)]
    pub fn is_rts(&self) -> bool {
        self.rts
    }

    pub fn set_control_line_state(&mut self, value: u16) {
        self.dtr = (value & 0x01) != 0;
        self.rts = (value & 0x02) != 0;
    }

    /// Send SERIAL_STATE notification (PSTN 1.20 Section 6.5.4) over interrupt endpoint
    pub fn send_serial_state<B: UsbBus>(&mut self, bus: &B, ep: u8, dcd: bool, dsr: bool) {
        bus.reg_write(0x0E, ep);
        let csr = bus.reg_read(0x15);
        if (csr & INCSR1_INPKTRDY) != 0 {
            return;
        }
        let state = (if dcd { 0x01 } else { 0x00 }) | (if dsr { 0x02 } else { 0x00 });
        let notif: [u8; 10] = [0xA1, 0x20, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, state, 0x00];
        for &b in &notif {
            bus.fifo_write_byte(ep, b);
        }
        bus.reg_write(0x15, csr | INCSR1_INPKTRDY);
    }

    pub fn set_line_coding(&mut self, bytes: &[u8; 7]) {
        self.line_coding.baudrate = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        self.line_coding.stop_bits = bytes[4];
        self.line_coding.parity = bytes[5];
        self.line_coding.data_bits = bytes[6];
    }

    pub fn get_line_coding(&self, out: &mut [u8; 7]) {
        out[0..4].copy_from_slice(&self.line_coding.baudrate.to_le_bytes());
        out[4] = self.line_coding.stop_bits;
        out[5] = self.line_coding.parity;
        out[6] = self.line_coding.data_bits;
    }

    /// Transmit serial data chunk via EP4 IN
    pub fn write<B: UsbBus>(&mut self, bus: &B, ep: u8, data: &[u8]) -> usize {
        let chunk = data.len().min(64);
        if chunk > 0 {
            for &b in &data[..chunk] {
                bus.fifo_write_byte(ep, b);
            }
            bus.reg_write(0x0E, ep);
            let csr = bus.reg_read(0x15);
            bus.reg_write(0x15, csr | INCSR1_INPKTRDY);
            self.tx_ready = false;
        }
        chunk
    }

    /// Read incoming serial data chunk from EP4 OUT
    pub fn read<B: UsbBus>(&mut self, bus: &B, ep: u8, buf: &mut [u8], count: usize) -> usize {
        let to_read = buf.len().min(count);
        for b in &mut buf[..to_read] {
            *b = bus.fifo_read_byte(ep);
        }
        to_read
    }

    pub fn handle_in_complete(&mut self) {
        self.tx_ready = true;
    }
}

impl Default for CdcEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzz_cdc_ring_buffer_and_line_coding() {
        let mut cdc = CdcEngine::new();
        let mut model = [0u8; CDC_RX_BUF_SIZE];
        let mut m_head = 0usize;
        let mut m_tail = 0usize;
        let mut m_count = 0usize;
        let mut rng = 0xC0DE_1234u32;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let mut tmp_in = [0u8; 32];
        let mut tmp_out = [0u8; 32];

        for _ in 0..2000 {
            assert_eq!(cdc.rx_available(), m_count);
            assert_eq!(cdc.rx_free(), CDC_RX_BUF_SIZE - m_count);

            if (next() & 1) == 0 {
                let n = (next() as usize) % 29;
                for b in &mut tmp_in[..n] {
                    *b = next() as u8;
                }
                cdc.push_rx(&tmp_in[..n]);
                for &b in &tmp_in[..n] {
                    if m_count < CDC_RX_BUF_SIZE {
                        model[m_head] = b;
                        m_head = (m_head + 1) & (CDC_RX_BUF_SIZE - 1);
                        m_count += 1;
                    }
                }
            } else {
                let n = (next() as usize) % 29;
                let got = cdc.pop_rx(&mut tmp_out[..n]);
                let mut exp = 0usize;
                while m_count > 0 && exp < n {
                    assert_eq!(tmp_out[exp], model[m_tail]);
                    m_tail = (m_tail + 1) & (CDC_RX_BUF_SIZE - 1);
                    m_count -= 1;
                    exp += 1;
                }
                assert_eq!(got, exp);
            }
        }

        // LineCoding serialization/deserialization roundtrip across arbitrary byte patterns.
        for _ in 0..256 {
            let raw = [
                next() as u8,
                next() as u8,
                next() as u8,
                next() as u8,
                next() as u8,
                next() as u8,
                next() as u8,
            ];
            cdc.set_line_coding(&raw);
            let mut out = [0u8; 7];
            cdc.get_line_coding(&mut out);
            assert_eq!(out, raw);
        }
    }
}
