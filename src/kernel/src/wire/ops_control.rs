//! RigWire v2 Universal Resource Handle & Facet RPC (`CH_CONTROL = 0x01`).

use abi::Status;

pub const OP_HANDLE_GET: u8 = 0x01;
pub const OP_HANDLE_SET: u8 = 0x02;
pub const OP_HANDLE_INVOKE: u8 = 0x03;
pub const OP_HANDLE_STREAM: u8 = 0x04;

pub const DOMAIN_SYSTEM: u8 = 0x00;
pub const DOMAIN_RADIO: u8 = 0x01;
pub const DOMAIN_UI: u8 = 0x02;
pub const DOMAIN_INPUT: u8 = 0x03;
pub const DOMAIN_CONFIG: u8 = 0x04;
pub const DOMAIN_APP: u8 = 0x05;
pub const DOMAIN_STORAGE: u8 = 0x06;

// ── DOMAIN_SYSTEM (0x00) ──────────────────────────────────────────────────────
pub const FACET_SYS_IDENTITY: u16 = 0x0001;
pub const FACET_SYS_METRICS: u16 = 0x0002;
pub const FACET_SYS_CALIBRATION: u16 = 0x0003;
pub const FACET_SYS_AUDIO: u16 = 0x0004;
/// Authenticated universal hardware/memory/flash/RF debug read facet (`instance`: 0=MCU/MMIO, 1=SPI Flash, 2=BK4829).
pub const FACET_SYS_DEBUG: u16 = 0x0005;
/// Optional push-notification bridge (`64 B` `KrxNotify` post or `2 B` `tag_id` dismiss -> `SVC_NOTIFY` / `notifyd.dmn`).
pub const FACET_SYS_NOTIFY: u16 = 0x0006;

pub const ACTION_SYS_REBOOT: u16 = 0x0001;
pub const ACTION_SYS_FLASHLIGHT: u16 = 0x0002;
pub const ACTION_SYS_HEADLESS: u16 = 0x0004;

// ── DOMAIN_RADIO (0x01) ───────────────────────────────────────────────────────
pub const RADIO_INSTANCE_ACTIVE: u8 = 0x00;
pub const RADIO_INSTANCE_VFO_A: u8 = 0x01;
pub const RADIO_INSTANCE_VFO_B: u8 = 0x02;
pub const RADIO_INSTANCE_TUNER_SEC: u8 = 0x03;

pub const FACET_RADIO_TUNING: u16 = 0x0001;
pub const FACET_RADIO_MODULATION: u16 = 0x0002;
pub const FACET_RADIO_SQUELCH: u16 = 0x0003;
pub const FACET_RADIO_TRANSMIT: u16 = 0x0004;
pub const FACET_RADIO_DIGITAL: u16 = 0x0005;

pub const ACTION_RADIO_VFO_TOGGLE: u16 = 0x0001;

// ── DOMAIN_UI (0x02) ──────────────────────────────────────────────────────────
pub const UI_INSTANCE_PRIMARY: u8 = 0x00;

pub const FACET_UI_SURFACE: u16 = 0x0001;
pub const FACET_UI_MODAL: u16 = 0x0002;
pub const FACET_UI_VIEW: u16 = 0x0003;

pub const ACTION_MODAL_DISMISS: u16 = 0x0001;
pub const ACTION_MODAL_CONFIRM: u16 = 0x0002;
pub const ACTION_MODAL_CANCEL: u16 = 0x0003;
pub const ACTION_VIEW_LAUNCHER: u16 = 0x0004;

// ── DOMAIN_INPUT (0x03) ───────────────────────────────────────────────────────
pub const INPUT_INSTANCE_KEYPAD: u8 = 0x00;

pub const FACET_INPUT_KEY: u16 = 0x0001;
pub const FACET_INPUT_LOCK: u16 = 0x0002;
pub const FACET_INPUT_TEXT: u16 = 0x0003;
pub const FACET_INPUT_ENCODER: u16 = 0x0004;

pub const ACTION_INPUT_LOCK_TOGGLE: u16 = 0x0001;

// ── DOMAIN_CONFIG (0x04) ──────────────────────────────────────────────────────
pub const CONFIG_DOMAIN_DISPLAY: u8 = 0x00;
pub const CONFIG_DOMAIN_AUDIO: u8 = 0x01;
pub const CONFIG_DOMAIN_KEYS: u8 = 0x02;
pub const CONFIG_DOMAIN_SYSTEM: u8 = 0x03;
pub const CONFIG_DOMAIN_BATTERY: u8 = 0x04;
pub const CONFIG_DOMAIN_APPS: u8 = 0x05;

// ── DOMAIN_APP (0x05) ─────────────────────────────────────────────────────────
pub const FACET_APP_REGISTRY: u16 = 0x0001;
pub const FACET_APP_LIFECYCLE: u16 = 0x0002;

pub const ACTION_APP_LAUNCH: u16 = 0x0001;
pub const ACTION_APP_KILL: u16 = 0x0002;

/// Universal 4-byte resource handle `(domain, instance, facet)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ResourceHandle {
    pub domain: u8,
    pub instance: u8,
    pub facet: u16,
}

impl ResourceHandle {
    pub const fn new(domain: u8, instance: u8, facet: u16) -> Self {
        Self {
            domain,
            instance,
            facet,
        }
    }

    pub fn parse_from(r: &mut utils::bytes::ByteReader<'_>) -> Option<Self> {
        Some(Self {
            domain: r.read_u8()?,
            instance: r.read_u8()?,
            facet: r.read_u16_le()?,
        })
    }

    pub fn parse(bytes: &[u8]) -> Option<Self> {
        Self::parse_from(&mut utils::bytes::ByteReader::new(bytes))
    }

    pub fn write_bytes(&self, out: &mut [u8]) -> usize {
        if out.len() < 4 {
            return 0;
        }
        out[0] = self.domain;
        out[1] = self.instance;
        out[2..4].copy_from_slice(&self.facet.to_le_bytes());
        4
    }
}

/// Portable RigWire v2 `OP_HANDLE_STREAM` framebuffer transfer (16-strip CRC16 delta or linear).
#[inline(never)]
pub fn stream_framebuffer(
    flat: &[u8],
    c: &mut super::cursor::WireCursor<'_>,
) -> Result<(), Status> {
    let offset = c.rd_u32()?;
    let length = c.rd_u16()?;
    if (offset & 0x8000_0000) != 0 {
        let prev = c.inp;
        c.wr_u32(0x8000_0000);
        c.zeroes(4);
        let mut dirty_mask = 0u16;
        let mut sent_mask = 0u16;
        for s in 0..16usize {
            let strip = &flat[s * 64..(s + 1) * 64];
            let crc = crypto::crc::CrcEngine::crc16_ccitt(strip);
            let p_off = s * 2;
            let same = prev.len() >= p_off + 2
                && u16::from_le_bytes([prev[p_off], prev[p_off + 1]]) == crc;
            if !same {
                dirty_mask |= 1 << s;
                if c.pos + 65 <= c.max_out.saturating_sub(12) {
                    c.wr_u8(64);
                    c.put(strip);
                    sent_mask |= 1 << s;
                }
            }
        }
        let end_pos = c.pos;
        c.pos = 8;
        c.put_u16s(&[dirty_mask, sent_mask]);
        c.pos = end_pos;
        return Ok(());
    }
    let off = (offset as usize).min(flat.len());
    let len = (length as usize)
        .min(c.max_out.saturating_sub(10).min(248))
        .min(flat.len() - off);
    c.wr_u32(off as u32);
    c.wr_u16(len as u16);
    c.put(&flat[off..off + len]);
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleGetReq<'a> {
    pub handle: ResourceHandle,
    pub params: &'a [u8],
}

impl<'a> HandleGetReq<'a> {
    pub fn parse(payload: &'a [u8]) -> Result<Self, Status> {
        let handle = ResourceHandle::parse(payload).ok_or(Status::BadLength)?;
        Ok(Self {
            handle,
            params: &payload[4..],
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleSetReq<'a> {
    pub handle: ResourceHandle,
    pub value: &'a [u8],
}

impl<'a> HandleSetReq<'a> {
    pub fn parse(payload: &'a [u8]) -> Result<Self, Status> {
        let handle = ResourceHandle::parse(payload).ok_or(Status::BadLength)?;
        Ok(Self {
            handle,
            value: &payload[4..],
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandleInvokeReq<'a> {
    pub handle: ResourceHandle,
    pub action_id: u16,
    pub params: &'a [u8],
}

impl<'a> HandleInvokeReq<'a> {
    pub fn parse(payload: &'a [u8]) -> Result<Self, Status> {
        let mut r = utils::bytes::ByteReader::new(payload);
        let handle = ResourceHandle::parse_from(&mut r).ok_or(Status::BadLength)?;
        let action_id = r.read_u16_le().ok_or(Status::BadLength)?;
        Ok(Self {
            handle,
            action_id,
            params: r.remaining_slice(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_resource_handle_roundtrip() {
        let h = ResourceHandle::new(DOMAIN_RADIO, RADIO_INSTANCE_VFO_A, FACET_RADIO_TUNING);
        let mut buf = [0u8; 4];
        assert_eq!(h.write_bytes(&mut buf), 4);
        assert_eq!(buf, [DOMAIN_RADIO, RADIO_INSTANCE_VFO_A, 0x01, 0x00]);
        assert_eq!(ResourceHandle::parse(&buf).unwrap(), h);
    }

    #[test]
    fn test_handle_requests_parse() {
        let get_raw = [DOMAIN_UI, UI_INSTANCE_PRIMARY, 0x01, 0x00, 0xAA, 0xBB];
        let get_req = HandleGetReq::parse(&get_raw).unwrap();
        assert_eq!(get_req.handle.domain, DOMAIN_UI);
        assert_eq!(get_req.params, &[0xAA, 0xBB]);

        let inv_raw = [
            DOMAIN_INPUT,
            INPUT_INSTANCE_KEYPAD,
            0x01,
            0x00,
            0x05,
            0x00,
            0xFF,
        ];
        let inv_req = HandleInvokeReq::parse(&inv_raw).unwrap();
        assert_eq!(inv_req.action_id, 5);
        assert_eq!(inv_req.params, &[0xFF]);
    }
}
