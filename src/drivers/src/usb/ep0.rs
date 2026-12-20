//! USB 2.0 Full-Speed Control Endpoint (EP0) State Machine & Descriptor Dispatch.

#[cfg(feature = "usb_cdc")]
use super::cdc;
use super::descriptors::{self, *};
#[cfg(feature = "usb_msc")]
use super::msc;
use super::regs::*;
use super::{
    EXT_EP_IN, EXT_EP_OUT, IRQ_FLAG_ACTIVITY, USB_EP0_MAX_PACKET_SIZE, UsbDriver, needs_ep0_zlp,
};
use kern_platform_traits::usb::UsbBus;

impl<B: UsbBus> UsbDriver<B> {
    fn ep0_tx_next(&mut self) -> bool {
        if self.ep0_rem > 0 {
            let chunk = (self.ep0_rem as usize).min(USB_EP0_MAX_PACKET_SIZE);
            let slice = unsafe { core::slice::from_raw_parts(self.ep0_ptr, chunk) };
            self.write_fifo(0, slice);
            self.ep0_ptr = unsafe { self.ep0_ptr.add(chunk) };
            self.ep0_rem -= chunk as u16;
            self.wr(
                0x10,
                if self.ep0_rem == 0 && !self.ep0_need_zlp {
                    EP0_TXPKTRDY | EP0_DATAEND
                } else {
                    EP0_TXPKTRDY
                },
            );
            true
        } else if self.ep0_need_zlp {
            self.ep0_need_zlp = false;
            self.wr(0x10, EP0_TXPKTRDY | EP0_DATAEND);
            true
        } else {
            false
        }
    }

    #[inline(never)]
    pub(super) fn poll_ep0(&mut self) {
        self.wr(0x0E, 0);
        let csr = self.rd(0x10);

        if (csr & EP0_SENTSTALL) != 0 {
            self.wr(0x10, 0);
            self.ep0_rem = 0;
            self.ep0_need_zlp = false;
            return;
        }

        if (csr & EP0_SETUPEND) != 0 {
            self.wr(0x10, EP0_SVSETUPEND);
            self.ep0_rem = 0;
            self.ep0_need_zlp = false;
            #[cfg(feature = "usb_cdc")]
            {
                self.pending_set_line_coding = false;
            }
        }

        // Apply pending device address immediately on Status Stage completion (< 2 ms USB spec)
        if self.pending_addr > 0 && (csr & (EP0_TXPKTRDY | EP0_RXPKTRDY)) == 0 {
            self.wr(0x00, self.pending_addr);
            self.dev_addr = self.pending_addr;
            self.pending_addr = 0;
        }

        if (csr & EP0_TXPKTRDY) == 0 && self.ep0_tx_next() {
            return;
        }

        #[cfg(feature = "usb_cdc")]
        if self.pending_set_line_coding {
            if (csr & EP0_RXPKTRDY) != 0 {
                let count = (self.rd(0x11) as usize).min(7);
                let mut coding = [0u8; 7];
                if count > 0 {
                    self.read_fifo(0, &mut coding[..count]);
                }
                if count == 7 {
                    self.cdc.set_line_coding(&coding);
                }
                self.wr(0x10, EP0_SVRXPKTRDY | EP0_DATAEND);
                self.pending_set_line_coding = false;
            }
            return;
        }

        if (csr & EP0_RXPKTRDY) != 0 {
            self.last_sof_ms = self.bus.millis();
            self.irq_flags |= IRQ_FLAG_ACTIVITY;
            let count = self.rd(0x11) as usize;
            if count == 8 {
                let mut setup = [0u8; 8];
                self.read_fifo(0, &mut setup);
                self.handle_setup_packet(&setup);
            } else {
                for _ in 0..count.min(64) {
                    let _ = self.bus.fifo_read_byte(0);
                }
                self.wr(0x10, EP0_SVRXPKTRDY);
            }
        }
    }

    fn handle_setup_packet(&mut self, setup: &[u8; 8]) {
        let bm_req_type = setup[0];
        let b_request = setup[1];
        let w_value = u16::from_le_bytes([setup[2], setup[3]]);
        let w_index = u16::from_le_bytes([setup[4], setup[5]]);
        let w_length = u16::from_le_bytes([setup[6], setup[7]]);

        let req_type = (bm_req_type >> 5) & 0x03;

        if req_type == 0 {
            // Standard USB Request
            match b_request {
                0x06 => self.handle_get_descriptor(w_value, w_length),
                0x05 => {
                    // SET_ADDRESS: do NOT write USBD_ADDR immediately;
                    // wait until status handshake is transmitted.
                    self.pending_addr = (w_value & 0x7F) as u8;
                    self.ep0_send_zlp();
                }
                0x09 => {
                    // SET_CONFIGURATION
                    self.configured = true;
                    self.configure_endpoints();
                    self.ep0_send_zlp();
                }
                0x00 | 0x0A => {
                    // GET_STATUS (2 zero bytes) / GET_INTERFACE (1 zero byte)
                    let len = if b_request == 0x00 { 2 } else { 1 };
                    self.ep0_start_transfer(&[0, 0][..len], w_length);
                }
                0x01 | 0x03 | 0x0B => {
                    // CLEAR_FEATURE / SET_FEATURE / SET_INTERFACE
                    self.ep0_send_zlp();
                }
                _ => self.ep0_stall(),
            }
        } else if req_type == 1 {
            // Class Request: route Interface 2+ to attached USB class module while keeping CDC (0/1) alive!
            if !self.ext.is_null() && (w_index & 0xFF) >= 2 {
                if b_request == 0xFE {
                    // Mass Storage GET_MAX_LUN: answer in the ISR (single LUN) so enumeration
                    // never waits on the module's 50 ms UI tick.
                    self.ep0_start_transfer(&[0], w_length);
                } else {
                    self.ext_setup = *setup;
                    self.ext_setup_pending = true;
                }
            } else {
                self.handle_class_request(bm_req_type, b_request, w_value, w_index, w_length);
            }
        } else {
            self.ep0_stall();
        }
    }

    /// Stream an ASCII string directly into the EP0 FIFO as a UTF-16LE USB String Descriptor
    /// without allocating a 64 B buffer on the USB IRQ stack.
    #[inline(never)]
    fn ep0_start_string_transfer(&mut self, ascii: &[u8], max_len: u16) {
        let len = ascii.len().min(31);
        let total_bytes = 2 + len * 2;
        let total = total_bytes.min(max_len as usize);
        self.ep0_rem = 0;
        self.ep0_need_zlp = needs_ep0_zlp(total, max_len);
        if total == 0 {
            self.ep0_send_zlp();
            return;
        }
        self.ep0_write_csr(EP0_SVRXPKTRDY);
        for i in 0..total {
            let b = match i {
                0 => total_bytes as u8,
                1 => DESC_TYPE_STRING,
                _ if (i & 1) == 0 => ascii[(i - 2) >> 1],
                _ => 0,
            };
            self.bus.fifo_write_byte(0, b);
        }
        self.wr(
            0x10,
            if self.ep0_need_zlp {
                EP0_TXPKTRDY
            } else {
                EP0_TXPKTRDY | EP0_DATAEND
            },
        );
    }

    fn ep0_start_product_transfer(&mut self, max_len: u16) {
        let len = (self.product_len as usize).min(31);
        // SAFETY: `ep0_start_string_transfer` streams bytes directly into the EP0 FIFO
        // without mutating `self.product_name`.
        let s = unsafe { core::slice::from_raw_parts(self.product_name.as_ptr(), len) };
        self.ep0_start_string_transfer(s, max_len);
    }

    #[inline(never)]
    fn ep0_start_identity_transfer(&mut self, is_mac: bool, max_len: u16) {
        if !is_mac {
            // SAFETY: `ep0_start_string_transfer` streams bytes directly into the EP0 FIFO
            // without mutating `self.serial_id`.
            let s = unsafe {
                core::slice::from_raw_parts(self.serial_id.as_ptr(), self.serial_id.len())
            };
            self.ep0_start_string_transfer(s, max_len);
            return;
        }
        let mut uninit = core::mem::MaybeUninit::<[u8; 22]>::uninit();
        let buf = unsafe { &mut *uninit.as_mut_ptr() };
        for (d, &s) in buf[..5].iter_mut().zip(b"MAC: ") {
            *d = s;
        }
        let mac_dst = unsafe { &mut *(buf.as_mut_ptr().add(5) as *mut [u8; 17]) };
        let _ = utils::format::format_mac_address(&self.mac_addr, mac_dst);
        self.ep0_start_string_transfer(buf, max_len);
    }

    fn handle_get_descriptor(&mut self, w_value: u16, w_length: u16) {
        let desc_type = (w_value >> 8) as u8;
        let desc_index = (w_value & 0xFF) as u8;

        let static_desc: Option<&[u8]> = match desc_type {
            DESC_TYPE_DEVICE => Some(&DEVICE_DESCRIPTOR),
            DESC_TYPE_CONFIGURATION => Some(if !self.ext.is_null() {
                unsafe {
                    let e = &*self.ext;
                    core::slice::from_raw_parts(e.cfg_ptr, e.cfg_len as usize)
                }
            } else {
                &CONFIG_DESCRIPTOR
            }),
            0x22 if !self.ext.is_null() => unsafe {
                let e = &*self.ext;
                (!e.rep_ptr.is_null())
                    .then(|| core::slice::from_raw_parts(e.rep_ptr, e.rep_len as usize))
            },
            DESC_TYPE_STRING => match desc_index {
                0 => Some(&STRING_LANGID),
                1 | 4 | 5 => {
                    let s: &[u8] = if desc_index == 1 {
                        b"Quansheng"
                    } else if desc_index == 4 {
                        b"Serial"
                    } else {
                        b"Farad USB"
                    };
                    self.ep0_start_string_transfer(s, w_length);
                    return;
                }
                2 => {
                    self.ep0_start_product_transfer(w_length);
                    return;
                }
                3 | 6 => {
                    self.ep0_start_identity_transfer(desc_index == 6, w_length);
                    return;
                }
                #[cfg(feature = "usb_msc")]
                7 => Some(&STRING_INTERFACE_STORAGE),
                _ => None,
            },
            _ => None,
        };
        if let Some(d) = static_desc {
            self.ep0_start_transfer(d, w_length);
        } else {
            self.ep0_stall();
        }
    }

    #[allow(unused_variables)]
    fn handle_class_request(
        &mut self,
        req_type: u8,
        request: u8,
        value: u16,
        index: u16,
        length: u16,
    ) {
        #[cfg(feature = "usb_msc")]
        if request == 0xFE {
            // GET_MAX_LUN
            let max_lun: [u8; 1] = [0];
            self.ep0_start_transfer(&max_lun, length);
            return;
        } else if request == 0xFF {
            // MSC_RESET
            self.ep0_send_zlp();
            return;
        }

        #[cfg(feature = "usb_cdc")]
        if request == cdc::CDC_REQ_SET_CONTROL_LINE_STATE {
            self.cdc.set_control_line_state(value);
            self.ep0_send_zlp();
            return;
        } else if request == cdc::CDC_REQ_GET_LINE_CODING {
            let mut coding = [0u8; 7];
            self.cdc.get_line_coding(&mut coding);
            self.ep0_start_transfer(&coding, length);
            return;
        } else if request == cdc::CDC_REQ_SET_LINE_CODING {
            // Acknowledge SETUP packet reception only (do NOT assert DATAEND yet);
            // wait for the 7-byte line coding data packet in the OUT data stage.
            self.ep0_write_csr(EP0_SVRXPKTRDY);
            self.pending_set_line_coding = true;
            return;
        }

        self.ep0_stall();
    }

    fn configure_endpoints(&mut self) {
        #[cfg(feature = "usb_msc")]
        {
            let in_ep = descriptors::MSC_EP_IN & 0x07;
            let out_ep = descriptors::MSC_EP_OUT & 0x07;
            self.wr(0x0E, in_ep);
            self.wr(0x14, INCSR2_MODE);
            self.wr(0x16, 8);
            self.wr(0x0A, self.rd(0x0A) | (1 << in_ep));
            self.wr(0x0E, out_ep);
            self.wr(0x1A, 8);
            self.wr(0x09, self.rd(0x09) | (1 << out_ep));
        }

        #[cfg(feature = "usb_cdc")]
        {
            let notif_ep = descriptors::CDC_EP_NOTIF & 0x07;
            let in_ep = descriptors::CDC_EP_IN & 0x07;
            let out_ep = descriptors::CDC_EP_OUT & 0x07;

            // CDC Notification Interrupt EP
            self.wr(0x0E, notif_ep);
            self.wr(0x14, INCSR2_MODE);
            self.wr(0x16, 2); // 16 bytes

            // CDC Data IN Bulk
            self.wr(0x0E, in_ep);
            self.wr(0x15, INCSR1_CLRDT | INCSR1_FLUSHFIFO);
            self.wr(0x14, INCSR2_MODE);
            self.wr(0x16, 8); // 64 bytes
            self.wr(0x0A, self.rd(0x0A) | (1 << in_ep));

            // CDC Data OUT Bulk
            self.wr(0x0E, out_ep);
            if in_ep != out_ep {
                self.wr(0x14, 0);
            }
            self.wr(0x19, OUTCSR1_CLRDT | OUTCSR1_FLUSHFIFO);
            self.wr(0x1A, 8); // 64 bytes
            self.wr(0x09, self.rd(0x09) | (1 << out_ep));
        }

        if !self.ext.is_null() {
            // Class modules own two dedicated single-direction 64 B bulk endpoints (EP4 IN,
            // EP5 OUT). No interrupts are enabled: the module drains them from thread mode and
            // the PHY NAKs the host until it does.
            self.wr(0x0E, EXT_EP_IN);
            self.wr(0x14, INCSR2_MODE);
            self.wr(0x16, 8);
            self.wr(0x15, INCSR1_CLRDT | INCSR1_FLUSHFIFO);
            self.wr(0x0E, EXT_EP_OUT);
            self.wr(0x14, 0);
            self.wr(0x1A, 8);
            self.wr(0x19, OUTCSR1_CLRDT | OUTCSR1_FLUSHFIFO);
        }
    }

    #[inline(never)]
    pub(super) fn ep0_start_transfer(&mut self, data: &[u8], max_len: u16) {
        let total = data.len().min(max_len as usize);
        if total == 0 {
            self.ep0_rem = 0;
            self.ep0_need_zlp = false;
            self.ep0_send_zlp();
            return;
        }
        self.ep0_write_csr(EP0_SVRXPKTRDY);
        self.ep0_ptr = data.as_ptr();
        self.ep0_rem = total as u16;
        self.ep0_need_zlp = needs_ep0_zlp(total, max_len);
        self.ep0_tx_next();
    }

    fn ep0_write_csr(&self, csr: u8) {
        self.wr(0x0E, 0);
        self.wr(0x10, csr);
    }

    #[inline(always)]
    pub(super) fn ep0_send_zlp(&mut self) {
        self.ep0_write_csr(EP0_SVRXPKTRDY | EP0_DATAEND);
    }

    #[inline(always)]
    pub(super) fn ep0_stall(&mut self) {
        self.ep0_rem = 0;
        self.ep0_need_zlp = false;
        self.ep0_write_csr(EP0_SENDSTALL | EP0_SVRXPKTRDY);
    }

}
