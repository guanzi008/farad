//! PY32F071 Native USB 2.0 Full-Speed Device Driver.
//!
//! Provides hardware-accelerated connection detection, bus lifecycle monitoring
//! (Reset, SOF, Resume, Suspend), EP0 Control request handling, and granularly
//! feature-gated CDC ACM Virtual COM Port and Mass Storage Class (MSC) support.

pub mod descriptors;
pub mod regs;

#[cfg(feature = "usb_msc_fat")]
pub mod fat;

#[cfg(feature = "usb_msc")]
pub mod msc;

#[cfg(feature = "usb_cdc")]
pub mod cdc;

use self::descriptors::*;
use self::regs::*;
use kern_platform_traits::usb::UsbBus;
pub use kernel::event::UsbEvent;

#[cfg(feature = "usb_msc")]
use self::msc::MscEngine;

#[cfg(feature = "usb_cdc")]
use self::cdc::CdcEngine;

/// Maximum packet size for Full-Speed Control Endpoint (EP0)
pub const USB_EP0_MAX_PACKET_SIZE: usize = 64;

const IRQ_FLAG_ACTIVITY: u8 = 1 << 0;
const IRQ_FLAG_SUSPEND: u8 = 1 << 1;

/// Runaway bus-reset storm threshold: 6 resets within 500 ms indicates severe RF port flapping
/// that can trigger Linux `xhci_hcd` / `cdc_acm` teardown races. Normal TX never hits this.
const RESET_STORM_WINDOW_MS: u32 = 500;
const RESET_STORM_THRESHOLD: u8 = 6;
const RESET_STORM_BACKOFF_MS: u32 = 180;

/// SOF silence disconnect timeouts (ms). During active RF TX we hold the link open longer
/// (1500 ms) and ignore transient suspend glitches so attached docks never drop on brief RF bursts.
const SOF_DISCONNECT_SUSPEND_MS: u32 = 150;
const SOF_DISCONNECT_IDLE_MS: u32 = 300;
const SOF_DISCONNECT_TX_GRACE_MS: u32 = 1_500;

/// Bounded wall-clock wait (ms) for an IN FIFO slot in `cdc_write()` before aborting cleanly.
const CDC_WRITE_TIMEOUT_MS: u32 = 12;

#[inline(always)]
fn usb_critical<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        cortex_m::interrupt::free(|_| f())
    }
    #[cfg(not(all(not(test), target_arch = "arm")))]
    {
        f()
    }
}

/// Pure reset-storm detector: tracks bus resets inside a rolling window and returns `true`
/// only when rapid RF-induced port flapping crosses `RESET_STORM_THRESHOLD`.
#[inline(always)]
pub(crate) fn record_bus_reset(window_start_ms: &mut u32, count: &mut u8, now_ms: u32) -> bool {
    if *count == 0 || now_ms.wrapping_sub(*window_start_ms) >= RESET_STORM_WINDOW_MS {
        *window_start_ms = now_ms;
        *count = 1;
        false
    } else {
        *count = count.saturating_add(1);
        *count >= RESET_STORM_THRESHOLD
    }
}

/// Pure SOF-timeout disconnect policy with extended grace during active RF transmission.
#[inline(always)]
pub(crate) const fn should_disconnect(
    elapsed_since_sof_ms: u32,
    has_suspend: bool,
    rf_tx_active: bool,
) -> bool {
    if rf_tx_active {
        elapsed_since_sof_ms >= SOF_DISCONNECT_TX_GRACE_MS
    } else {
        (has_suspend && elapsed_since_sof_ms >= SOF_DISCONNECT_SUSPEND_MS)
            || elapsed_since_sof_ms >= SOF_DISCONNECT_IDLE_MS
    }
}

/// Returns `true` when an EP0 IN response needs a trailing Zero-Length Packet per USB 2.0 §8.5.3.2
/// (transfer length is a non-zero multiple of 64 bytes and strictly shorter than host `wLength`).
#[inline(always)]
pub(crate) const fn needs_ep0_zlp(total_len: usize, host_max_len: u16) -> bool {
    total_len > 0
        && (total_len & (USB_EP0_MAX_PACKET_SIZE - 1)) == 0
        && total_len < host_max_len as usize
}

/// Hardware USB Device Controller driver for PY32F071
#[repr(C)]
pub struct UsbDriver<B: UsbBus> {
    bus: B,
    // Pack ALL 1-byte state flags at offset 0..16 so every Thumb-1 ldrb/strb uses 2-byte imm5.
    is_connected: bool,
    was_connected: bool,
    consecutive_sof: u8,
    is_initialized: bool,
    dev_addr: u8,
    pending_addr: u8,
    configured: bool,
    is_charging: bool,

    #[cfg(feature = "usb_cdc")]
    pending_set_line_coding: bool,
    ep0_need_zlp: bool,
    irq_flags: u8,
    reset_burst_count: u8,
    rf_tx_active: bool,
    product_len: u8,
    battery_pct: u8,
    ext_setup_pending: bool,

    // 2-byte fields within ldrh/strh imm5*2 (<= 62 B)
    last_frame: u16,
    battery_voltage_mv: u16,
    ep0_rem: u16,

    // 4-byte fields within ldr/str imm5*4 (<= 124 B)
    last_sof_ms: u32,
    last_transition_ms: u32,
    reset_window_start_ms: u32,
    backoff_until_ms: u32,
    ep0_ptr: *const u8,
    ext: *const abi::KrxUsbExt,

    #[cfg(feature = "usb_cdc")]
    cdc: CdcEngine,

    product_name: [u8; 32],
    serial_id: [u8; 14],
    mac_addr: [u8; 6],
    ext_setup: [u8; 8],

    #[cfg(feature = "usb_msc")]
    msc: MscEngine,
}

impl<B: UsbBus> UsbDriver<B> {
    #[inline(always)]
    fn rd(&self, off: usize) -> u8 {
        self.bus.reg_read(off)
    }

    #[inline(always)]
    fn wr(&self, off: usize, val: u8) {
        self.bus.reg_write(off, val)
    }

    #[inline(always)]
    fn rd16(&self, off: usize) -> u16 {
        self.bus.reg_read16(off)
    }

    #[inline(never)]
    fn write_fifo(&self, ep: u8, data: &[u8]) {
        for &b in data {
            self.bus.fifo_write_byte(ep, b);
        }
    }

    #[inline(never)]
    fn read_fifo(&self, ep: u8, dst: &mut [u8]) {
        for b in dst.iter_mut() {
            *b = self.bus.fifo_read_byte(ep);
        }
    }

    /// Create a new, uninitialized USB driver instance (const constructible).
    pub const fn new(bus: B) -> Self {
        Self {
            bus,
            last_sof_ms: 0,
            last_transition_ms: 0,
            reset_window_start_ms: 0,
            backoff_until_ms: 0,
            ep0_ptr: core::ptr::null(),
            ep0_rem: 0,
            battery_voltage_mv: 0,
            last_frame: 0,
            product_len: 15,
            battery_pct: 0,
            product_name: if cfg!(feature = "target_k10pro") {
                *b"Quansheng UV-K10 Pro            "
            } else {
                *b"Quansheng UV-K1                 "
            },
            serial_id: [0; 14],
            mac_addr: [0; 6],
            ext: core::ptr::null(),
            ext_setup_pending: false,
            ext_setup: [0; 8],
            is_connected: false,
            was_connected: false,
            consecutive_sof: 0,
            is_initialized: false,
            dev_addr: 0,
            pending_addr: 0,
            configured: false,
            is_charging: false,

            #[cfg(feature = "usb_cdc")]
            pending_set_line_coding: false,
            ep0_need_zlp: false,
            irq_flags: 0,
            reset_burst_count: 0,
            rf_tx_active: false,

            #[cfg(feature = "usb_cdc")]
            cdc: CdcEngine::new(),

            #[cfg(feature = "usb_msc")]
            msc: MscEngine::new(),
        }
    }

    /// Initialize non-zero fields on an already-zeroed `UsbDriver` instance (avoids stack temporary).
    pub fn init_zeroed(&mut self) {
        let def = self.bus.default_product_name().as_bytes();
        self.product_len = def.len() as u8;
        self.product_name.fill(b' ');
        self.product_name[..def.len()].copy_from_slice(def);
    }

    /// Update configured device identity (e.g. "Quansheng UV-K1 1D9E") for USB product descriptor.
    /// Uses custom `tag` when configured, otherwise appends the last 2 bytes of `self.mac_addr` in hex.
    pub fn update_device_identity(&mut self, model: &str, tag: &str) {
        let m_bytes = utils::format::trim_ascii_bytes(model.as_bytes());
        let t_bytes = utils::format::trim_ascii_bytes(tag.as_bytes());
        let m_len = m_bytes.len().min(12);
        let has_tag = !t_bytes.is_empty() && t_bytes.iter().any(|&b| b != b'0');

        const PREFIX: &[u8] = b"Quansheng ";
        let dst = self.product_name.as_mut_ptr();
        unsafe {
            core::ptr::copy_nonoverlapping(PREFIX.as_ptr(), dst, PREFIX.len());
            let mut pos = PREFIX.len();
            core::ptr::copy_nonoverlapping(m_bytes.as_ptr(), dst.add(pos), m_len);
            pos += m_len;
            *dst.add(pos) = b' ';
            pos += 1;
            if has_tag {
                let t_len = t_bytes.len().min(8);
                core::ptr::copy_nonoverlapping(t_bytes.as_ptr(), dst.add(pos), t_len);
                pos += t_len;
            } else {
                for &b in &self.mac_addr[4..6] {
                    for sh in [4u8, 0] {
                        let n = (b >> sh) & 0xF;
                        *dst.add(pos) = if n < 10 { b'0' + n } else { b'A' + n - 10 };
                        pos += 1;
                    }
                }
            }
            self.product_len = pos as u8;
        }
    }

    /// Inform the USB driver whether the RF PA is actively transmitting so transient RF-induced
    /// SOF dropouts extend disconnect grace instead of prematurely dropping attached docks.
    #[inline(always)]
    pub fn set_rf_tx_active(&mut self, active: bool) {
        self.rf_tx_active = active;
    }

    #[inline(always)]
    fn set_usb_nvic(&self, enable: bool) {
        self.bus.set_nvic(enable);
    }

    /// Truly detach the PY32F071 USB PHY and reset link state before deep STOP sleep.
    pub fn disconnect_for_sleep(&mut self) {
        self.set_usb_nvic(false);
        self.bus.disable_usbd();
        self.is_connected = false;
        self.configured = false;
        self.consecutive_sof = 0;
        self.ep0_rem = 0;
        self.ep0_need_zlp = false;
        self.backoff_until_ms = 0;
        self.reset_burst_count = 0;
        self.irq_flags = 0;
        self.last_frame = 0;
    }

    /// Update live power and battery telemetry for standard USB descriptors and CAT queries.
    pub fn update_power_telemetry(&mut self, voltage_mv: u16, pct: u8, charging: bool) {
        self.battery_voltage_mv = voltage_mv;
        self.battery_pct = pct;
        self.is_charging = charging;
    }

    /// Initialize the USBD peripheral clock, CTC SOF auto-trim, and arm interrupt-driven USB.
    pub fn init(&mut self) {
        self.set_usb_nvic(false);

        self.bus.ensure_48mhz();
        self.bus.enable_usbd();

        // Pre-compute immutable MCU UID serial & MAC once in thread mode so EP0 ISR
        // never runs 64-bit MurmurHash3 / ___muldi3 on the USB interrupt stack.
        let mut crock = [0u8; 15];
        self.bus
            .fill_device_identity(&mut self.mac_addr, &mut crock);
        self.serial_id.copy_from_slice(&crock[..14]);

        self.wr(0x0E, 0);
        self.reset_bus_state();
        self.wr(0x08, USB_INTR_RESET | USB_INTR_RESUME | USB_INTR_SUSPEND);
        let _ = (self.rd(0x04), self.rd(0x05), self.rd(0x06));

        self.last_sof_ms = 0;
        self.last_frame = self.rd16(0x0C) & 0x07FF;
        self.irq_flags = 0;
        self.backoff_until_ms = 0;
        self.reset_burst_count = 0;
        self.is_initialized = true;
        self.set_usb_nvic(true);
    }

    fn reset_bus_state(&mut self) {
        self.dev_addr = 0;
        self.pending_addr = 0;
        self.ep0_rem = 0;
        self.ep0_need_zlp = false;
        self.configured = false;
        self.wr(0x00, 0);
        self.wr(0x01, USB_POWER_SUSPENDENB);
        self.wr(0x0A, 1); // INT_IN1E: EP0 only
        self.wr(0x09, 0); // INT_OUT1E: none
    }

    /// Interrupt handler (`IRQ 31`): services USB bus resets, EP0 control stages (meeting the
    /// 2 ms `SET_ADDRESS` window even during LCD blits or PA ramps), and CDC Bulk endpoints
    /// with RF packet-error flushing and hardware NAK flow control.
    #[inline(never)]
    pub fn handle_irq(&mut self) {
        if !self.is_initialized {
            return;
        }

        let int_usb = self.rd(0x04);
        let int_out = self.rd(0x05);
        let int_in = self.rd(0x06);
        let saved_ep = self.rd(0x0E) & 0x07;

        if (int_usb & USB_INTR_RESET) != 0 {
            self.consecutive_sof = 0;
            self.reset_bus_state();
            let now = self.bus.millis();
            let _ = record_bus_reset(
                &mut self.reset_window_start_ms,
                &mut self.reset_burst_count,
                now,
            );
            self.irq_flags |= IRQ_FLAG_ACTIVITY;

            #[cfg(feature = "usb_cdc")]
            {
                self.pending_set_line_coding = false;
                self.cdc.reset();
                self.wr(0x0E, descriptors::CDC_EP_IN & 0x07);
                self.wr(0x15, INCSR1_FLUSHFIFO | INCSR1_CLRDT);
                self.wr(0x0E, descriptors::CDC_EP_OUT & 0x07);
                self.wr(0x19, OUTCSR1_FLUSHFIFO | OUTCSR1_CLRDT);
            }
        }

        if (int_usb & USB_INTR_RESUME) != 0 {
            self.last_sof_ms = self.bus.millis();
            self.irq_flags |= IRQ_FLAG_ACTIVITY;
        }
        if (int_usb & USB_INTR_SUSPEND) != 0 {
            self.irq_flags |= IRQ_FLAG_SUSPEND;
        }

        if (int_in & 0x01) != 0 {
            self.poll_ep0();
        }

        #[cfg(feature = "usb_cdc")]
        if self.configured {
            let in_ep = descriptors::CDC_EP_IN & 0x07;
            if (int_in & (1 << in_ep)) != 0 {
                self.last_sof_ms = self.bus.millis();
                self.irq_flags |= IRQ_FLAG_ACTIVITY;
                self.wr(0x0E, in_ep);
                let csr = self.rd(0x15);
                if (csr & (INCSR1_UNDERRUN | INCSR1_SENTSTALL)) != 0 {
                    self.wr(0x15, csr & !(INCSR1_UNDERRUN | INCSR1_SENTSTALL));
                }
                if (csr & INCSR1_INPKTRDY) == 0 {
                    self.cdc.handle_in_complete();
                }
            }

            let out_ep = descriptors::CDC_EP_OUT & 0x07;
            if (int_out & (1 << out_ep)) != 0 {
                self.last_sof_ms = self.bus.millis();
                self.irq_flags |= IRQ_FLAG_ACTIVITY;
                self.drain_cdc_out_ep(out_ep);
            }
        }

        #[cfg(not(feature = "usb_cdc"))]
        let _ = int_out;

        self.wr(0x0E, saved_ep);
    }

    #[cfg(feature = "usb_cdc")]
    fn drain_cdc_out_ep(&mut self, out_ep: u8) {
        self.wr(0x0E, out_ep);
        let out_csr = self.rd(0x19);
        if (out_csr & (OUTCSR1_DATAPACKETERROR | OUTCSR1_OVERRUN)) != 0 {
            self.wr(0x19, OUTCSR1_FLUSHFIFO);
            return;
        }
        if (out_csr & OUTCSR1_OUTPKTRDY) != 0 {
            let count = (self.rd16(0x1C) as usize).min(64);
            if count > self.cdc.rx_free() {
                self.wr(0x09, self.rd(0x09) & !(1 << out_ep));
                return;
            }
            if count > 0 {
                self.cdc.push_rx_from_fifo(&self.bus, out_ep, count);
                self.bus.mark_serial_activity();
            }
            self.wr(0x19, 0);
        }
    }

    /// Poll bus lifecycle state (SOF frame counter, connect/disconnect transitions, runaway
    /// reset-storm backoff, and optional MSC endpoints). Returns `Some(UsbEvent)` on transitions.
    pub fn poll(&mut self) -> Option<UsbEvent> {
        if !self.is_initialized {
            return None;
        }

        let now = self.bus.millis();

        if self.backoff_until_ms != 0 {
            if now.wrapping_sub(self.backoff_until_ms) < 0x8000_0000 {
                self.init();
            }
            return None;
        }

        let (flags, burst, frame) = usb_critical(|| {
            let f = self.irq_flags;
            self.irq_flags = 0;
            (f, self.reset_burst_count, self.rd16(0x0C) & 0x07FF)
        });

        if burst >= RESET_STORM_THRESHOLD {
            let was_conn = self.is_connected;
            self.disconnect_for_sleep();
            self.was_connected = was_conn;
            self.backoff_until_ms = now.wrapping_add(RESET_STORM_BACKOFF_MS).max(1);
            self.last_transition_ms = now;
            return was_conn.then_some(UsbEvent::Disconnected);
        }

        let sof_advanced = frame != self.last_frame;
        if (flags & IRQ_FLAG_ACTIVITY) != 0 || sof_advanced {
            self.bus.ensure_48mhz();
        }

        let mut event = None;

        if sof_advanced {
            self.last_frame = frame;
            self.last_sof_ms = now;
            self.consecutive_sof = self.consecutive_sof.saturating_add(1);

            if self.consecutive_sof >= 5
                && !self.is_connected
                && now.wrapping_sub(self.last_transition_ms) >= 50
            {
                self.was_connected = false;
                self.is_connected = true;
                self.last_transition_ms = now;
                event = Some(if self.configured {
                    UsbEvent::Resumed
                } else {
                    UsbEvent::Connected
                });
            }
        }

        if self.is_connected
            && should_disconnect(
                now.wrapping_sub(self.last_sof_ms),
                (flags & IRQ_FLAG_SUSPEND) != 0,
                self.rf_tx_active,
            )
        {
            self.was_connected = true;
            self.is_connected = false;
            self.configured = false;
            self.consecutive_sof = 0;
            self.last_transition_ms = now;
            if event.is_none() {
                event = Some(UsbEvent::Disconnected);
            }
        }

        #[cfg(feature = "usb_msc")]
        usb_critical(|| self.poll_msc_endpoints());

        event
    }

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
    fn poll_ep0(&mut self) {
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
            // Configure EP4 (64 B IN/OUT) for Composite USB class modules alongside CDC!
            self.wr(0x0E, 4);
            self.wr(0x15, INCSR1_CLRDT | INCSR1_FLUSHFIFO);
            let has_out = unsafe { ((*self.ext).out_ep_mask & (1 << 4)) != 0 };
            self.wr(0x14, if has_out { 0 } else { INCSR2_MODE });
            self.wr(0x16, 8);
            self.wr(0x19, OUTCSR1_CLRDT | OUTCSR1_FLUSHFIFO);
            self.wr(0x1A, 8);
            // Enable EP4 IN/OUT like the CDC endpoints (the core only services enabled EPs).
            self.wr(0x0A, self.rd(0x0A) | (1 << 4));
            self.wr(0x09, self.rd(0x09) | (1 << 4));
        }
    }

    #[cfg(feature = "usb_msc")]
    fn poll_msc_endpoints(&mut self) {
        if !self.configured {
            return;
        }

        let out_ep = descriptors::MSC_EP_OUT & 0x7F;
        let in_ep = descriptors::MSC_EP_IN & 0x7F;

        // Check OUT (Host -> Radio commands / data)
        set_active_ep(out_ep);
        let out_csr = unsafe { USBD_OUT_CSR1_U8.read_volatile() };
        if (out_csr & OUTCSR1_OUTPKTRDY) != 0 {
            let count = unsafe { USBD_OUT_COUNT_U16.read_volatile() } as usize;
            self.msc.handle_out_packet(out_ep, count);
            // Clear OutPktRdy
            unsafe {
                USBD_OUT_CSR1_U8.write_volatile(0);
            }
        }

        // Check IN (Radio -> Host data completed)
        set_active_ep(in_ep);
        let in_csr = unsafe { USBD_IN_CSR1_U8.read_volatile() };
        if (in_csr & INCSR1_INPKTRDY) == 0 && self.msc.state() == msc::MscState::DataIn {
            self.msc.handle_in_packet();
        }
    }

    #[inline(never)]
    fn ep0_start_transfer(&mut self, data: &[u8], max_len: u16) {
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
    fn ep0_send_zlp(&mut self) {
        self.ep0_write_csr(EP0_SVRXPKTRDY | EP0_DATAEND);
    }

    #[inline(always)]
    fn ep0_stall(&mut self) {
        self.ep0_rem = 0;
        self.ep0_need_zlp = false;
        self.ep0_write_csr(EP0_SENDSTALL | EP0_SVRXPKTRDY);
    }

    #[inline(always)]
    pub fn is_connected(&self) -> bool {
        self.is_connected
    }

    /// Unified zero-copy USB class extension control (`USB_ATTACH=3`, `USB_SETUP=4`, `USB_EP0_TX=5`, `USB_EP_IO=6`).
    #[inline(never)]
    pub fn ext_ctl(&mut self, a0: usize, a1: usize, a2: usize) -> usize {
        let sub = a0 as u8;
        usb_critical(|| match sub {
            3 => {
                // USB_ATTACH (ptr) / detach (0) / raw PHY release for C-to-C link (1)
                if a1 == 1 {
                    self.ext = core::ptr::null();
                    self.disconnect_for_sleep();
                    return 0;
                }
                let new_ext = a1 as *const abi::KrxUsbExt;
                if new_ext.is_null() && self.ext.is_null() {
                    if !self.is_initialized {
                        self.init();
                    }
                    return 0;
                }
                self.ext = new_ext;
                self.ext_setup_pending = false;
                self.configured = false;
                if self.is_initialized {
                    // Truly drop the PHY (SOFTCONN alone never released the pull-up), then let
                    // `poll()` re-init after 150 ms so the host re-enumerates the new descriptor
                    // (satisfies the 100 ms hub debounce on Linux/macOS/Windows).
                    self.disconnect_for_sleep();
                    self.backoff_until_ms = self.bus.millis().wrapping_add(150).max(1);
                } else {
                    self.init();
                }
                0
            }
            4 => {
                // USB_SETUP: pop pending 8-byte class SETUP packet
                if self.ext_setup_pending && a1 != 0 {
                    unsafe {
                        core::ptr::copy_nonoverlapping(self.ext_setup.as_ptr(), a1 as *mut u8, 8);
                    }
                    self.ext_setup_pending = false;
                    1
                } else {
                    0
                }
            }
            5 => {
                // USB_EP0_TX: a1 == 1 -> STALL, a1 == 0 or a2 == 0 -> ZLP, else transfer a1[..a2]
                if a1 == 1 {
                    self.ep0_stall();
                } else {
                    let s = if a1 == 0 {
                        &[]
                    } else {
                        unsafe { core::slice::from_raw_parts(a1 as *const u8, a2.min(64)) }
                    };
                    self.ep0_start_transfer(s, s.len() as u16);
                }
                0
            }
            6 => {
                // USB_EP_IO: direct hardware MUSB FIFO I/O on ep 1..=4
                let ep = ((a0 >> 8) & 7) as u8;
                let max_n = a2.min(64);
                if !self.configured || ep.wrapping_sub(1) > 3 || a1 == 0 || max_n == 0 {
                    return 0;
                }
                self.wr(0x0E, ep);
                if ((a0 >> 12) & 1) != 0 {
                    if (self.rd(0x19) & OUTCSR1_OUTPKTRDY) != 0 {
                        return 0;
                    }
                    if (self.rd(0x14) & INCSR2_MODE) == 0 {
                        self.wr(0x14, INCSR2_MODE);
                    }
                    if (self.rd(0x15) & INCSR1_INPKTRDY) == 0 {
                        self.write_fifo(ep, unsafe {
                            core::slice::from_raw_parts(a1 as *const u8, max_n)
                        });
                        self.wr(0x15, INCSR1_INPKTRDY);
                        max_n
                    } else {
                        0
                    }
                } else {
                    if (self.rd(0x15) & INCSR1_INPKTRDY) != 0 {
                        return 0;
                    }
                    if (self.rd(0x14) & INCSR2_MODE) != 0 {
                        self.wr(0x14, 0);
                    }
                    if (self.rd(0x19) & OUTCSR1_OUTPKTRDY) != 0 {
                        let cnt = (self.rd16(0x1C) as usize).min(max_n);
                        self.read_fifo(ep, unsafe {
                            core::slice::from_raw_parts_mut(a1 as *mut u8, cnt)
                        });
                        self.wr(0x19, 0);
                        cnt
                    } else {
                        0
                    }
                }
            }
            _ => 0,
        })
    }

    #[inline(always)]
    pub fn is_configured(&self) -> bool {
        self.configured
    }

    #[inline(always)]
    pub fn consecutive_sof(&self) -> u8 {
        self.consecutive_sof
    }

    #[inline(always)]
    pub fn was_connected(&self) -> bool {
        self.was_connected
    }

    #[inline(always)]
    pub fn has_pending_transfer(&self) -> bool {
        #[cfg(feature = "usb_cdc")]
        let cdc_rx = self.cdc.rx_available() > 0;
        #[cfg(not(feature = "usb_cdc"))]
        let cdc_rx = false;
        self.ep0_rem > 0 || self.ep0_need_zlp || self.pending_addr > 0 || cdc_rx
    }

    #[inline(always)]
    pub fn is_dtr(&self) -> bool {
        #[cfg(feature = "usb_cdc")]
        {
            self.cdc.is_dtr()
        }
        #[cfg(not(feature = "usb_cdc"))]
        {
            false
        }
    }

    #[inline(always)]
    pub fn set_dtr(&mut self, _dtr: bool) {
        #[cfg(feature = "usb_cdc")]
        {
            self.cdc
                .set_control_line_state(if _dtr { 0x01 } else { 0x00 });
        }
    }

    #[inline(always)]
    pub fn frame_number(&self) -> u16 {
        self.rd16(0x0C)
    }

    /// Whether the device is configured and active in USB Mass Storage Class mode.
    #[inline(always)]
    pub fn msc_active(&self) -> bool {
        #[cfg(feature = "usb_msc")]
        {
            self.configured
        }
        #[cfg(not(feature = "usb_msc"))]
        {
            false
        }
    }

    #[cfg(feature = "usb_cdc")]
    fn cdc_write_packet(&mut self, in_ep: u8, chunk: &[u8]) -> bool {
        let start = self.bus.millis();
        loop {
            let ready = usb_critical(|| {
                if !self.configured {
                    return 2u8;
                }
                let saved = self.rd(0x0E) & 0x07;
                self.wr(0x0E, in_ep);
                let csr = self.rd(0x15);
                if (csr & (INCSR1_UNDERRUN | INCSR1_SENTSTALL)) != 0 {
                    self.wr(0x15, csr & !(INCSR1_UNDERRUN | INCSR1_SENTSTALL));
                }
                let res = if (csr & INCSR1_INPKTRDY) == 0 {
                    if !chunk.is_empty() {
                        self.write_fifo(in_ep, chunk);
                    }
                    self.wr(0x15, INCSR1_INPKTRDY);
                    1u8
                } else {
                    0u8
                };
                self.wr(0x0E, saved);
                res
            });
            if ready == 1 {
                return true;
            }
            if ready == 2 || self.bus.millis().wrapping_sub(start) >= CDC_WRITE_TIMEOUT_MS {
                return false;
            }
            core::hint::spin_loop();
        }
    }

    /// Transmit serial data chunk via USB CDC ACM (interrupt-safe, bounded timeout, RF-resilient).
    pub fn cdc_write(&mut self, _data: &[u8]) -> usize {
        #[cfg(feature = "usb_cdc")]
        {
            if !self.configured || _data.is_empty() {
                return 0;
            }
            self.bus.mark_serial_activity();
            let in_ep = descriptors::CDC_EP_IN & 0x7F;
            let mut sent = 0;
            for chunk in _data.chunks(64) {
                if !self.cdc_write_packet(in_ep, chunk) {
                    return sent;
                }
                sent += chunk.len();
            }
            // USB Full-Speed Bulk IN requires a Zero-Length Packet when transfer length
            // is an exact multiple of 64 B so host CDC ACM flushes the frame immediately.
            if sent > 0 && (sent & 63) == 0 {
                let _ = self.cdc_write_packet(in_ep, &[]);
            }
            sent
        }
        #[cfg(not(feature = "usb_cdc"))]
        {
            let _ = _data;
            0
        }
    }

    /// Read incoming serial data chunk from USB CDC ACM and release NAK flow control if armed.
    pub fn cdc_read(&mut self, _buf: &mut [u8]) -> usize {
        #[cfg(feature = "usb_cdc")]
        {
            if !self.configured {
                return 0;
            }
            let read = usb_critical(|| {
                let n = self.cdc.pop_rx(_buf);
                let out_ep = descriptors::CDC_EP_OUT & 0x07;
                if self.cdc.rx_free() >= 64 {
                    let saved = self.rd(0x0E) & 0x07;
                    let mask = self.rd(0x09);
                    // Re-arm INTROUTE *before* clearing OUTPKTRDY (which releases hardware NAK)
                    // while USB IRQ is masked in `usb_critical`, so a back-to-back Bulk OUT
                    // packet can never land between `OUTCSR1=0` and `INTROUTE=1` and deadlock.
                    if (mask & (1 << out_ep)) == 0 {
                        self.wr(0x09, mask | (1 << out_ep));
                    }
                    self.drain_cdc_out_ep(out_ep);
                    self.wr(0x0E, saved);
                }
                n
            });
            if read > 0 {
                self.bus.mark_serial_activity();
            }
            read
        }
        #[cfg(not(feature = "usb_cdc"))]
        {
            let _ = _buf;
            0
        }
    }
}

impl<B: UsbBus> kernel::service::UsbService for UsbDriver<B> {
    #[inline(always)]
    fn is_connected(&self) -> bool {
        self.is_connected()
    }

    #[inline(always)]
    fn is_dtr(&self) -> bool {
        self.is_dtr()
    }

    #[inline(always)]
    fn poll_event(&mut self) -> Option<kernel::event::UsbEvent> {
        self.poll()
    }
}

/// Lightweight adapter wrapping `UsbDriver` to expose the `SerialPort` interface.
pub struct UsbCdcSerial<'a, B: UsbBus>(pub &'a mut UsbDriver<B>);

impl<'a, B: UsbBus> kernel::service::SerialPort for UsbCdcSerial<'a, B> {
    fn write(&mut self, data: &[u8]) {
        let _ = self.0.cdc_write(data);
    }

    fn read(&mut self, buf: &mut [u8]) -> usize {
        self.0.cdc_read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rf_tx_extends_disconnect_grace_without_dropping_docks() {
        // Idle mode: suspend at 150 ms or silence at 300 ms disconnects.
        assert!(!should_disconnect(149, true, false));
        assert!(should_disconnect(150, true, false));
        assert!(!should_disconnect(299, false, false));
        assert!(should_disconnect(300, false, false));

        // Active RF TX: spurious suspend glitches and short SOF dropouts do NOT drop the dock.
        assert!(!should_disconnect(150, true, true));
        assert!(!should_disconnect(500, true, true));
        assert!(!should_disconnect(1499, true, true));
        assert!(should_disconnect(1500, false, true));
    }

    #[test]
    fn reset_storm_detector_ignores_normal_resets_and_catches_flapping() {
        let mut win = 0u32;
        let mut count = 0u8;

        // Normal enumeration (2 resets) + occasional RF glitch (3 more) stays below threshold.
        for t in [100u32, 150, 220, 310, 400] {
            assert!(!record_bus_reset(&mut win, &mut count, t));
        }
        assert_eq!(count, 5);

        // 6th reset within 500 ms triggers clean PHY quiet backoff.
        assert!(record_bus_reset(&mut win, &mut count, 599));

        // After the 500 ms window expires, counter resets cleanly (including u32 wraparound).
        win = u32::MAX - 100;
        count = 5;
        assert!(!record_bus_reset(&mut win, &mut count, 450));
        assert_eq!(count, 1);
    }

    #[test]
    fn ep0_zlp_required_only_on_exact_64b_short_transfer() {
        assert!(!needs_ep0_zlp(0, 64));
        assert!(!needs_ep0_zlp(18, 64));
        assert!(!needs_ep0_zlp(64, 64));
        assert!(needs_ep0_zlp(64, 255));
        assert!(!needs_ep0_zlp(67, 255));
        assert!(needs_ep0_zlp(128, 255));
    }
}
