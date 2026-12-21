//! PY32F071 Native USB 2.0 Full-Speed Device Driver.
//!
//! Provides hardware-accelerated connection detection, bus lifecycle monitoring
//! (Reset, SOF, Resume, Suspend), EP0 Control request handling, and granularly
//! feature-gated CDC ACM Virtual COM Port and Mass Storage Class (MSC) support.

pub mod descriptors;
mod ep0;
pub mod regs;

#[cfg(feature = "usb_msc_fat")]
pub mod fat;

#[cfg(feature = "usb_msc")]
pub mod msc;

#[cfg(feature = "usb_cdc")]
pub mod cdc;

use self::regs::*;
use kern_platform_traits::usb::UsbBus;
pub use kernel::event::UsbEvent;

#[cfg(feature = "usb_msc")]
use self::msc::MscEngine;

#[cfg(feature = "usb_cdc")]
use self::cdc::CdcEngine;

/// Maximum packet size for Full-Speed Control Endpoint (EP0)
pub const USB_EP0_MAX_PACKET_SIZE: usize = 64;

/// PY32F071 USBD exposes EP0..=EP5. CDC owns EP1..=EP3; attached class modules own the two
/// remaining indices as dedicated single-direction bulk pipes (descriptor `0x84` / `0x05`).
const EXT_EP_IN: u8 = 4;
const EXT_EP_OUT: u8 = 5;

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
                // USB_EP_IO: module FIFO I/O; bit 12 selects IN (EP4 tx) vs OUT (EP5 rx).
                let tx = ((a0 >> 12) & 1) != 0;
                let ep = if tx { EXT_EP_IN } else { EXT_EP_OUT };
                let max_n = a2.min(64);
                if !self.configured || self.ext.is_null() || a1 == 0 || max_n == 0 {
                    return 0;
                }
                self.wr(0x0E, ep);
                if tx {
                    if (self.rd(0x15) & INCSR1_INPKTRDY) != 0 {
                        return 0;
                    }
                    self.write_fifo(ep, unsafe {
                        core::slice::from_raw_parts(a1 as *const u8, max_n)
                    });
                    self.wr(0x15, INCSR1_INPKTRDY);
                    max_n
                } else {
                    if (self.rd(0x19) & OUTCSR1_OUTPKTRDY) == 0 {
                        return 0;
                    }
                    let cnt = (self.rd16(0x1C) as usize).min(max_n);
                    self.read_fifo(ep, unsafe {
                        core::slice::from_raw_parts_mut(a1 as *mut u8, cnt)
                    });
                    self.wr(0x19, 0);
                    cnt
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
