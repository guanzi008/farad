//! RigWire v2 Streaming COBS Frame Engine (`WireEngine<S>`).
//!
//! Provides zero-allocation streaming reception, terminator-only COBS framing
//! (never drops the first packet when no leading `0x00` precedes it), in-place
//! decoding, and zero-copy sealing/transmission of verified 8-byte `WireHeader` records.

use crate::service::SerialPort;
use crate::wire::*;
use crypto::cobs::Cobs;

/// Maximum decoded RigWire v2 record (`8 B header + 264 B payload + 16 B Ascon tag + 2 B CRC-16 = 290 B`).
pub const MAX_RAW_BUF_LEN: usize = HEADER_LEN + MAX_PAYLOAD_LEN + AUTH_TAG_LEN + CRC_LEN;
/// Maximum COBS-encoded frame including overhead bytes and trailing `0x00` (`296 B`, 4-byte aligned).
pub const MAX_WIRE_BUF_LEN: usize = 296;

#[repr(C)]
pub struct WireEngine<S: SerialPort> {
    // Hot RX collector state in first 16 B for Cortex-M0+ Thumb-1 imm5 addressing.
    rx_overflow: bool,
    stage_pos: u8,
    pub transport_profile: u16,
    rx_len: u16,
    stage_len: u8,
    _pad1: u8,
    pub session: WireSession,
    pub port: S,
    rx_stage: [u8; 64],
    rx_buf: [u8; MAX_WIRE_BUF_LEN],
}

impl<S: SerialPort> WireEngine<S> {
    /// Initialize in-place on already-zeroed memory (avoids redundant memset during boot).
    pub unsafe fn init_zeroed(dst: *mut Self, port: S) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*dst).port), port);
            (*dst).session.negotiated_max_payload = MAX_PAYLOAD_LEN as u16;
            (*dst).transport_profile = 0x0101;
        }
    }

    /// Initialize a `WireEngine` directly in uninitialized memory without a stack temporary.
    pub unsafe fn init_in_place(dst: *mut Self, port: S) {
        unsafe {
            core::ptr::write_bytes(dst as *mut u8, 0, core::mem::size_of::<Self>());
            Self::init_zeroed(dst, port);
        }
    }

    pub const fn new(port: S) -> Self {
        Self::new_with_transport(port, 0x0101)
    }

    pub const fn new_with_transport(port: S, transport_profile: u16) -> Self {
        Self {
            rx_overflow: false,
            stage_pos: 0,
            transport_profile,
            rx_len: 0,
            stage_len: 0,
            _pad1: 0,
            session: WireSession::new(),
            port,
            rx_stage: [0; 64],
            rx_buf: [0; MAX_WIRE_BUF_LEN],
        }
    }

    /// Reset the streaming frame collector, clearing partial frames and line noise.
    pub fn reset_collector(&mut self) {
        self.rx_len = 0;
        self.rx_overflow = false;
        self.stage_pos = 0;
        self.stage_len = 0;
    }

    /// Poll the serial byte stream with terminator-only COBS framing.
    ///
    /// Bulk-drains 64 B USB FS / DMA chunks into `rx_stage` (64× fewer `usb_critical()` /
    /// `CNDTR` calls per frame than single-byte reads) while preserving back-to-back frames.
    #[inline(never)]
    pub fn poll(&mut self) -> Option<WireHeader> {
        for _ in 0..512usize {
            let mut pos = self.stage_pos as usize;
            if pos >= self.stage_len as usize {
                let n = self.port.read(&mut self.rx_stage).min(64);
                if n == 0 {
                    return None;
                }
                pos = 0;
                self.stage_len = n as u8;
            }
            let b = unsafe { *self.rx_stage.as_ptr().add(pos) };
            self.stage_pos = (pos + 1) as u8;
            if b == crypto::cobs::COBS_DELIMITER {
                let len = self.rx_len as usize;
                let overflowed = self.rx_overflow;
                self.rx_len = 0;
                self.rx_overflow = false;
                if overflowed || len == 0 {
                    continue;
                }
                let mut hdr_uninit = core::mem::MaybeUninit::<WireHeader>::uninit();
                if let Ok(raw_len) = Cobs::decode_inplace(&mut self.rx_buf, len)
                    && self
                        .session
                        .validate_record(&mut self.rx_buf[..raw_len], unsafe {
                            &mut *hdr_uninit.as_mut_ptr()
                        })
                        == Status::Ok
                {
                    return Some(unsafe { hdr_uninit.assume_init() });
                }
            } else if !self.rx_overflow {
                let len = self.rx_len as usize;
                if len < MAX_WIRE_BUF_LEN {
                    unsafe { *self.rx_buf.as_mut_ptr().add(len) = b };
                    self.rx_len = (len + 1) as u16;
                } else {
                    self.rx_overflow = true;
                }
            }
        }

        None
    }

    #[inline(always)]
    pub fn current_payload<'a>(&'a self, header: &WireHeader) -> &'a [u8] {
        let covered = HEADER_LEN + header.len as usize;
        &self.rx_buf[HEADER_LEN..covered]
    }

    /// Mutable pointer to the in-place wire response payload window (`rx_buf[WIRE_PAYLOAD_OFFSET..]`),
    /// allowing request dispatchers to reuse `rx_buf` without allocating a 296 B stack buffer.
    #[inline(always)]
    pub fn rx_payload_out_ptr(&mut self) -> *mut u8 {
        unsafe { self.rx_buf.as_mut_ptr().add(WIRE_PAYLOAD_OFFSET) }
    }

    fn send_response_buf(
        session: &mut WireSession,
        port: &mut S,
        header: &WireHeader,
        status: Status,
        plen: usize,
        wire_buf: &mut [u8; MAX_WIRE_BUF_LEN],
    ) -> Result<usize, Status> {
        let sec_flags = if session.is_authenticated {
            header.flags & (FLAG_AUTH | FLAG_ENC)
        } else {
            0
        };
        let (flags, body_len) = if status.is_ok() {
            (FLAG_RESP | sec_flags, plen)
        } else {
            wire_buf[WIRE_PAYLOAD_OFFSET] = status.code();
            (FLAG_RESP | FLAG_ERR | (sec_flags & FLAG_AUTH), 1)
        };
        let frame_len = session.seal_wire_buf_in_place(
            header.channel,
            header.op,
            flags,
            header.seq,
            body_len,
            wire_buf,
        )?;
        port.write(&wire_buf[..frame_len]);
        Ok(frame_len)
    }

    /// Seal and transmit a response whose payload was written directly into `self.rx_buf[12..12+plen]`.
    pub fn send_response_from_rx(
        &mut self,
        header: &WireHeader,
        status: Status,
        plen: usize,
    ) -> Result<usize, Status> {
        Self::send_response_buf(
            &mut self.session,
            &mut self.port,
            header,
            status,
            plen,
            &mut self.rx_buf,
        )
    }

    /// Seal and transmit a response whose payload was written directly into `wire_buf[12..12+plen]`.
    pub fn send_response_in_place(
        &mut self,
        header: &WireHeader,
        status: Status,
        plen: usize,
        wire_buf: &mut [u8; MAX_WIRE_BUF_LEN],
    ) -> Result<usize, Status> {
        Self::send_response_buf(
            &mut self.session,
            &mut self.port,
            header,
            status,
            plen,
            wire_buf,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockPort {
        rx: [u8; 256],
        rx_len: usize,
        rx_pos: usize,
        tx_len: usize,
        flushes: usize,
    }

    impl MockPort {
        fn new() -> Self {
            Self {
                rx: [0; 256],
                rx_len: 0,
                rx_pos: 0,
                tx_len: 0,
                flushes: 0,
            }
        }
    }

    impl SerialPort for MockPort {
        fn write(&mut self, data: &[u8]) {
            self.tx_len += data.len();
        }

        fn read(&mut self, buf: &mut [u8]) -> usize {
            let avail = self.rx_len.saturating_sub(self.rx_pos);
            let n = avail.min(buf.len());
            if n > 0 {
                buf[..n].copy_from_slice(&self.rx[self.rx_pos..self.rx_pos + n]);
                self.rx_pos += n;
            }
            n
        }

        fn flush(&mut self) {
            self.flushes += 1;
        }
    }

    #[test]
    fn test_terminator_only_first_frame_coalesced_and_max_128b_response() {
        let mut session = WireSession::new();
        session.begin_session(0x1122_3344, 128);

        let mut raw = [0u8; MAX_RAW_BUF_LEN];
        let mut wire1 = [0u8; MAX_WIRE_BUF_LEN];
        let mut wire2 = [0u8; MAX_WIRE_BUF_LEN];
        let n1 = session
            .frame_record_raw(
                CH_CONTROL,
                0x01,
                FLAG_ACK_REQ,
                1,
                b"ONE!",
                &mut raw,
                &mut wire1,
            )
            .unwrap();
        let n2 = session
            .frame_record_raw(
                CH_CONTROL,
                0x02,
                FLAG_ACK_REQ,
                2,
                b"TWO!!",
                &mut raw,
                &mut wire2,
            )
            .unwrap();

        let mut port = MockPort::new();
        port.rx[..n1].copy_from_slice(&wire1[..n1]);
        port.rx[n1..n1 + n2].copy_from_slice(&wire2[..n2]);
        port.rx_len = n1 + n2;

        let mut drv = WireEngine::new(port);
        drv.session.begin_session(0x1122_3344, 128);

        let next_frame = |drv: &mut WireEngine<MockPort>| {
            for _ in 0..8 {
                if let Some(f) = drv.poll() {
                    return Some(f);
                }
            }
            None
        };

        let hdr1 = next_frame(&mut drv).expect("first frame without leading 0x00 must decode");
        assert_eq!(hdr1.seq, 1);
        assert_eq!(drv.current_payload(&hdr1), b"ONE!");

        let hdr2 = next_frame(&mut drv).expect("second coalesced frame must decode");
        assert_eq!(hdr2.seq, 2);
        assert_eq!(drv.current_payload(&hdr2), b"TWO!!");

        let mut resp_buf = [0u8; MAX_WIRE_BUF_LEN];
        resp_buf[WIRE_PAYLOAD_OFFSET..WIRE_PAYLOAD_OFFSET + 128].fill(0xA5);
        assert!(
            drv.send_response_in_place(&hdr2, Status::Ok, 128, &mut resp_buf)
                .is_ok()
        );
        assert!(drv.port.tx_len > 128);
    }

    struct ChunkedMockPort {
        stream: [u8; 4096],
        len: usize,
        pos: usize,
        rng: u32,
    }

    impl ChunkedMockPort {
        fn new(seed: u32) -> Self {
            Self {
                stream: [0; 4096],
                len: 0,
                pos: 0,
                rng: seed,
            }
        }

        fn push(&mut self, bytes: &[u8]) {
            self.stream[self.len..self.len + bytes.len()].copy_from_slice(bytes);
            self.len += bytes.len();
        }

        fn next_chunk_cap(&mut self) -> usize {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 17;
            self.rng ^= self.rng << 5;
            // Exercise 1-byte UART bursts, odd splits, and full 64-byte USB FS packets.
            const CAPS: [usize; 8] = [1, 2, 3, 7, 13, 31, 63, 64];
            CAPS[(self.rng as usize) % CAPS.len()]
        }
    }

    impl SerialPort for ChunkedMockPort {
        fn write(&mut self, _data: &[u8]) {}

        fn read(&mut self, buf: &mut [u8]) -> usize {
            let avail = self.len.saturating_sub(self.pos);
            if avail == 0 {
                return 0;
            }
            let cap = self.next_chunk_cap().min(buf.len()).min(avail);
            buf[..cap].copy_from_slice(&self.stream[self.pos..self.pos + cap]);
            self.pos += cap;
            cap
        }

        fn flush(&mut self) {}
    }

    #[test]
    fn fuzz_wire_engine_64b_bulk_drain_adversarial() {
        let mut enc_session = WireSession::new();
        enc_session.begin_session(0xCAFE_BABE, 256);

        let mut raw = [0u8; MAX_RAW_BUF_LEN];
        let mut wire = [0u8; MAX_WIRE_BUF_LEN];
        let mut payload = [0u8; 256];

        let mut drv = WireEngine::new(ChunkedMockPort::new(0xFA4A_D003));
        drv.session.begin_session(0xCAFE_BABE, 256);

        let mut rng: u32 = 0xFA4A_D004;
        let mut next_u32 = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        // Run 60 batches: each batch mixes back-to-back valid frames, zero-burst noise,
        // corrupted/truncated COBS frames, and >MAX_WIRE_BUF_LEN overflow frames.
        let mut seq: u16 = 1;
        let mut decoded_total: usize = 0;
        for batch in 0..60u16 {
            drv.port.len = 0;
            drv.port.pos = 0;

            let mut expected_seqs = [0u16; 6];
            let mut expected_lens = [0usize; 6];
            let mut expected_seeds = [0u8; 6];
            let mut expected_count = 0usize;

            // Optional leading zero-burst line noise.
            if (batch & 1) == 0 {
                drv.port.push(&[0u8; 11]);
            }
            // Optional >MAX_WIRE_BUF_LEN overflow garbage followed by 0x00 terminator.
            if (batch % 3) == 0 {
                let garbage = [0x5Au8; 340];
                drv.port.push(&garbage);
                drv.port.push(&[0x00]);
            }
            // Optional truncated / invalid-COBS noise frame.
            if (batch % 4) == 0 {
                drv.port.push(&[0xFF, 0x11, 0x22, 0x00, 0x02, 0x00]);
            }

            // Pack 3..6 back-to-back valid frames (including 0-byte and 256-byte MTU payloads).
            let count = 3 + ((next_u32() as usize) % 4);
            for k in 0..count {
                let plen = match (batch as usize + k) % 5 {
                    0 => 0,
                    1 => 1,
                    2 => 256,
                    _ => ((next_u32() as usize) % 90) + 2,
                };
                let seed = (next_u32() & 0xFF) as u8;
                for (i, b) in payload[..plen].iter_mut().enumerate() {
                    *b = seed.wrapping_add(i as u8);
                }
                let n = enc_session
                    .frame_record_raw(
                        CH_CONTROL,
                        0x10 + (k as u8),
                        FLAG_ACK_REQ,
                        seq,
                        &payload[..plen],
                        &mut raw,
                        &mut wire,
                    )
                    .unwrap();
                drv.port.push(&wire[..n]);
                expected_seqs[expected_count] = seq;
                expected_lens[expected_count] = plen;
                expected_seeds[expected_count] = seed;
                expected_count += 1;
                seq = seq.wrapping_add(1);

                // Occasionally inject zero-burst between back-to-back frames.
                if (next_u32() % 5) == 0 {
                    drv.port.push(&[0, 0, 0]);
                }
            }

            // Drain all frames from the engine and verify exact 1:1 recovery.
            let mut got = 0usize;
            for _ in 0..2048 {
                if let Some(hdr) = drv.poll() {
                    assert!(got < expected_count, "decoded unexpected spurious frame");
                    assert_eq!(hdr.seq, expected_seqs[got]);
                    let body = drv.current_payload(&hdr);
                    assert_eq!(body.len(), expected_lens[got]);
                    let seed = expected_seeds[got];
                    for (i, &b) in body.iter().enumerate() {
                        assert_eq!(b, seed.wrapping_add(i as u8));
                    }
                    got += 1;
                    decoded_total += 1;
                } else if drv.port.pos >= drv.port.len && drv.stage_pos >= drv.stage_len {
                    break;
                }
            }
            assert_eq!(
                got, expected_count,
                "batch {batch}: missed valid frames after adversarial stream"
            );
        }
        assert!(decoded_total >= 180);
    }
}
