//! RigWire v2 Naturally Aligned 8-Byte Frame Header & Channel Identifiers.

/// Wire format identifier: high nibble `0x5` (`'R'`), low nibble `0x2` (RigWire v2).
pub const WIRE_IDENT_V2: u8 = 0x52;

/// QoS bits (`flags & 0x03`): 0=Critical, 1=High, 2=Normal, 3=Bulk.
pub const FLAG_QOS_MASK: u8 = 0x03;
/// Payload encrypted in-place with Ascon-128 AEAD (implies `FLAG_AUTH`).
pub const FLAG_ENC: u8 = 1 << 2;
/// 16-byte Ascon-128 MAC tag covers `WireHeader` + payload.
pub const FLAG_AUTH: u8 = 1 << 3;
/// Bypass strict monotonic sequence check (pipelined / isochronous streams).
pub const FLAG_NO_SEQ: u8 = 1 << 4;
/// Reliable request expecting a matching `FLAG_RESP` reply.
pub const FLAG_ACK_REQ: u8 = 1 << 5;
/// Error response: payload carries `[abi::Status as u8]`.
pub const FLAG_ERR: u8 = 1 << 6;
/// Reply frame matching a request `seq`.
pub const FLAG_RESP: u8 = 1 << 7;

pub const HEADER_LEN: usize = 8;
pub const CRC_LEN: usize = 2;
pub const AUTH_TAG_LEN: usize = 16;
/// Maximum payload bytes (`8 B` transfer/stream subheader + `256 B` full KernFS flash page).
pub const MAX_PAYLOAD_LEN: usize = 264;
pub const MIN_RECORD_LEN: usize = HEADER_LEN + CRC_LEN; // 10 bytes

/// RigWire v2 Core Channels (`0x00..=0x0F` reserved, `0x10..=0xEF` dynamic nodes).
pub const CH_CORE: u8 = 0x00;
pub const CH_CONTROL: u8 = 0x01;
pub const CH_EVENTS: u8 = 0x02;
pub const CH_DATA: u8 = 0x03;
pub const CH_DEBUG: u8 = 0x04;
/// Multiplexed Coprocessor (`CPRC`) class RPC channel — reuses RigWire's 8 B `WireHeader`
/// & COBS/CRC-32 parser for 0 B extra MCU framer overhead.
pub const CH_COPROC: u8 = 0x05;

/// Naturally aligned 8-byte RigWire v2 frame envelope (zero padding, Cortex-M0+ `ldrh`-friendly).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct WireHeader {
    pub ident_ver: u8,
    pub flags: u8,
    pub channel: u8,
    pub op: u8,
    pub seq: u16,
    pub len: u16,
}

const _: () = assert!(core::mem::size_of::<WireHeader>() == HEADER_LEN);

impl WireHeader {
    #[inline(always)]
    pub const fn is_response(&self) -> bool {
        (self.flags & FLAG_RESP) != 0
    }

    #[inline(always)]
    pub const fn is_error(&self) -> bool {
        (self.flags & FLAG_ERR) != 0
    }

    #[inline(always)]
    pub const fn is_no_seq(&self) -> bool {
        (self.flags & FLAG_NO_SEQ) != 0
    }

    #[inline(always)]
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        if b.len() < HEADER_LEN {
            return None;
        }
        Some(Self {
            ident_ver: b[0],
            flags: b[1],
            channel: b[2],
            op: b[3],
            seq: u16::from_le_bytes([b[4], b[5]]),
            len: u16::from_le_bytes([b[6], b[7]]),
        })
    }

    #[inline(always)]
    pub fn write_to(&self, dst: &mut [u8]) {
        dst[0] = self.ident_ver;
        dst[1] = self.flags;
        dst[2] = self.channel;
        dst[3] = self.op;
        let [q0, q1] = self.seq.to_le_bytes();
        let [l0, l1] = self.len.to_le_bytes();
        dst[4] = q0;
        dst[5] = q1;
        dst[6] = l0;
        dst[7] = l1;
    }
}

#[cfg(test)]
mod fuzz_tests {
    extern crate std;
    use super::*;
    use crypto::cobs::Cobs;

    #[test]
    fn fuzz_rigwire_header_and_cobs_framing() {
        let scale: usize = std::env::var("KERN_FUZZ_SCALE")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1)
            .clamp(1, 200);
        let iters = 2_000 * scale;
        let mut rng: u64 = 0x5257_0002_CAFE_BABE;
        let mut next_u64 = || {
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };

        let mut raw = [0u8; MAX_PAYLOAD_LEN + HEADER_LEN + CRC_LEN];
        let mut enc = [0u8; MAX_PAYLOAD_LEN + HEADER_LEN + CRC_LEN + 8];
        let mut dec = [0u8; MAX_PAYLOAD_LEN + HEADER_LEN + CRC_LEN + 8];

        for _ in 0..iters {
            let len = (next_u64() as usize) % (raw.len() + 1);
            for b in raw[..len].iter_mut() {
                // Bias toward 0x00 delimiters to stress COBS overhead/run boundaries
                let v = next_u64();
                *b = if (v & 7) == 0 { 0 } else { (v & 0xFF) as u8 };
            }

            // 1. WireHeader roundtrip & malformed-length safety
            if let Some(hdr) = WireHeader::from_bytes(&raw[..len]) {
                let mut hbuf = [0u8; HEADER_LEN];
                hdr.write_to(&mut hbuf);
                assert_eq!(WireHeader::from_bytes(&hbuf), Some(hdr));
            } else {
                assert!(len < HEADER_LEN);
            }

            // 2. COBS encode -> decode exact bijectivity (zero panics, exact byte equality)
            if let Ok(enc_len) = Cobs::encode(&raw[..len], &mut enc) {
                assert!(!enc[..enc_len].contains(&0));
                let dec_len = Cobs::decode(&enc[..enc_len], &mut dec).expect("valid COBS decode");
                assert_eq!(dec_len, len);
                assert_eq!(&dec[..dec_len], &raw[..len]);
            }

            // 3. Adversarial arbitrary-byte COBS decode (must never panic on any corrupted frame)
            let _ = Cobs::decode(&raw[..len], &mut dec);
        }
    }
}
