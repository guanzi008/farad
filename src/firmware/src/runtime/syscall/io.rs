//! I/O & Hardware Peripheral System Call Handlers (`Op::IoKey`, `Op::IoSerial`, `Op::IoBus`, domain `0x8`).

use super::{ptr_ref, ptr_slice, ptr_slice_mut, slice_or_empty};
use kernel::proc::abi::KrxBusReq;
use kernel::service::PowerService;

const HW_GPIO_PINS: [py32_hal::gpio::Pin; 6] = [
    bsp::pins::FLASHLIGHT,
    bsp::pins::PTT,
    bsp::pins::AUDIO_PA,
    py32_hal::gpio::Pin::none(), // Backlight is owned by BacklightController PWM
    py32_hal::gpio::Pin::new(py32_pac::gpio::GPIOA_BASE, 11), // PA11 (USB_DM)
    py32_hal::gpio::Pin::new(py32_pac::gpio::GPIOA_BASE, 12), // PA12 (USB_DP)
];

#[inline(never)]
fn hw_spi_transfer(cs_pin: u8, tx: &[u8], rx: &mut [u8]) -> Result<(), ()> {
    let is_flash = cs_pin == 0;
    let (cs, xfer, wait): (
        py32_hal::gpio::Pin,
        fn(u8) -> Result<u8, py32_hal::spi::SpiError>,
        fn() -> Result<(), py32_hal::spi::SpiError>,
    ) = if is_flash {
        (
            bsp::pins::FLASH_CS,
            py32_hal::spi::spi2_transfer,
            py32_hal::spi::spi2_wait_idle,
        )
    } else {
        (
            bsp::pins::LCD_CS,
            py32_hal::spi::transfer_byte,
            py32_hal::spi::wait_idle,
        )
    };
    cs.set_low();
    let count = tx.len().max(rx.len());
    let mut ok = true;
    for i in 0..count {
        match xfer(tx.get(i).copied().unwrap_or(0)) {
            Ok(in_b) => {
                if let Some(slot) = rx.get_mut(i) {
                    *slot = in_b;
                }
            }
            Err(_) => {
                ok = false;
                break;
            }
        }
    }
    let _ = wait();
    cs.set_high();
    if ok { Ok(()) } else { Err(()) }
}

#[inline(always)]
fn hw_gpio_pin(pin: u8) -> Option<py32_hal::gpio::Pin> {
    let idx = if pin >= 5 { (pin - 1) as usize } else { pin as usize };
    HW_GPIO_PINS.get(idx).copied()
}

fn hw_gpio_read(pin: u8) -> bool {
    if pin == 4 {
        return crate::services::power().is_charging();
    }
    if let Some(p) = hw_gpio_pin(pin) {
        if pin >= 5 {
            p.set_mode(0);
            p.set_pull(1);
        }
        p.is_high() ^ (pin == 1)
    } else {
        false
    }
}

fn hw_gpio_write(pin: u8, high: bool) {
    if !matches!(pin, 0 | 2 | 3 | 5 | 6) {
        return;
    }
    if let Some(p) = hw_gpio_pin(pin) {
        if pin >= 5 {
            p.set_mode(1);
        }
        if high {
            p.set_high();
        } else {
            p.set_low();
        }
    }
}

pub unsafe fn op_io_key(a0: usize, a1: usize, _a2: usize) -> usize {
    use ::abi::sub::io_key;
    if !crate::system::admits_physical_input() {
        return 0;
    }
    match a0 as u8 {
        io_key::POLL => {
            bsp::Board::wdt_feed();
            drivers::keyboard::matrix::poll_matrix(&bsp::BspKeyMatrix)
                .map(|k| k as usize)
                .unwrap_or(0)
        }
        io_key::MATRIX => bsp::BspKeyMatrix::scan_raw_mask() as usize,
        io_key::IS_PRESSED => {
            let mask = bsp::BspKeyMatrix::scan_raw_mask();
            kernel::event::KeyCode::from_u8(a1 as u8)
                .is_some_and(|kc| (mask & drivers::keyboard::key_to_bit(kc)) != 0)
                as usize
        }
        _ => 0,
    }
}

fn can_raw_serial(port_idx: usize) -> bool {
    let pid = super::service::active_caller_pid();
    #[cfg(any(feature = "uart", feature = "usb_cdc"))]
    let wire_active = crate::kern_hw().wire.session.is_active();
    #[cfg(not(any(feature = "uart", feature = "usb_cdc")))]
    let wire_active = false;
    crate::hardware::serial_router_mut().can_raw_io(port_idx, pid, wire_active)
}

unsafe fn serial_xfer(is_write: bool, ptr: usize, len: usize) -> usize {
    if !super::guest_range_valid(ptr, len, !is_write) {
        return 0;
    }
    let hw = crate::kern_hw();
    #[cfg(feature = "usb")]
    let use_usb = hw.usb.is_connected();
    #[cfg(not(feature = "usb"))]
    let use_usb = false;
    let port_idx = if use_usb {
        kernel::service::PortId::UsbCdc as usize
    } else {
        kernel::service::PortId::Uart0 as usize
    };
    if !can_raw_serial(port_idx) {
        return 0;
    }
    if is_write {
        let src = unsafe { core::slice::from_raw_parts(ptr as *const u8, len) };
        #[cfg(feature = "usb")]
        if use_usb {
            let _ = hw.usb.cdc_write(src);
            return len;
        }
        #[cfg(feature = "uart")]
        {
            let _ = py32_hal::uart::write_bytes(src);
            return len;
        }
        #[cfg(not(feature = "uart"))]
        return 0;
    }
    let dst = unsafe { core::slice::from_raw_parts_mut(ptr as *mut u8, len) };
    #[cfg(feature = "usb")]
    if use_usb {
        return hw.usb.cdc_read(dst);
    }
    #[cfg(feature = "uart")]
    {
        bsp::Board::uart_read_bytes(dst)
    }
    #[cfg(not(feature = "uart"))]
    0
}

pub unsafe fn op_io_serial(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::io_serial;
    let sub = a0 as u8;
    #[cfg(feature = "target_k10pro")]
    if ((a0 >> 8) as u8) == 2 {
        // Coprocessor UART slot 0 (K10 Pro PHY6235SC over USART3 + BK4829 GPIO5 power gate).
        // Lean direct SR/DR byte pipe (~60 B on K10Pro, 0 B on UV-K1/K5v3).
        const USART3_SR: *const u32 = 0x4000_4800 as *const u32;
        const USART3_DR: *mut u32 = 0x4000_4804 as *mut u32;
        match sub {
            io_serial::WRITE | io_serial::READ => {
                let len = (a2 as u16) as usize;
                let is_write = sub == io_serial::WRITE;
                if !super::guest_range_valid(a1, len, !is_write) {
                    return 0;
                }
                if is_write {
                    let src = unsafe { core::slice::from_raw_parts(a1 as *const u8, len) };
                    for &b in src {
                        unsafe {
                            while (USART3_SR.read_volatile() & (1 << 7)) == 0 {}
                            USART3_DR.write_volatile(b as u32);
                        }
                    }
                    return len;
                }
                let dst = unsafe { core::slice::from_raw_parts_mut(a1 as *mut u8, len) };
                let mut n = 0usize;
                while n < len && (unsafe { USART3_SR.read_volatile() } & (1 << 5)) != 0 {
                    dst[n] = unsafe { USART3_DR.read_volatile() as u8 };
                    n += 1;
                }
                return n;
            }
            io_serial::FLUSH => {
                if a1 <= 1 {
                    bsp::Board::set_bk_gpio(
                        &mut bsp::RadioBus,
                        bsp::pins::BK_GPIO_BT_EN,
                        a1 != 0,
                    );
                } else {
                    unsafe {
                        while (USART3_SR.read_volatile() & (1 << 6)) == 0 {}
                    }
                }
                return 0;
            }
            _ => return 0,
        }
    }
    match sub {
        io_serial::WRITE | io_serial::READ => unsafe {
            serial_xfer(sub == io_serial::WRITE, a1, (a2 as u16) as usize)
        },
        io_serial::FLUSH => {
            py32_hal::uart::wait_tx_complete();
            0
        }
        #[cfg(feature = "usb")]
        io_serial::USB_ATTACH..=io_serial::USB_EP_IO => {
            if let Some(usb) = crate::hardware::active_usb_driver_mut() {
                usb.ext_ctl(a0, a1, a2)
            } else {
                0
            }
        }
        _ => 0,
    }
}

pub unsafe fn op_io_bus(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::io_bus;
    let sub = a0 as u8;
    match sub {
        io_bus::GPIO_SET => {
            hw_gpio_write(a1 as u8, a2 != 0);
            return 0;
        }
        io_bus::GPIO_GET => return hw_gpio_read(a1 as u8) as usize,
        io_bus::RF_RD => {
            return crate::services::radio_mut().read_diag_reg(a1 as u8) as usize;
        }
        io_bus::RF_WR => {
            return usize::from(
                !crate::services::radio_mut().write_diag_reg(a1 as u8, a2 as u16),
            );
        }
        _ => {}
    }
    let Some(r) = (unsafe { ptr_ref(a1 as *const KrxBusReq) }) else {
        return 1;
    };
    match sub {
        io_bus::I2C => {
            let mut i2c = py32_hal::i2c::BitbangI2c::new(bsp::pins::FM_SCL, bsp::pins::FM_SDA);
            let tx_opt = unsafe { ptr_slice(r.tx, r.tx_len as usize) };
            let rx_opt = unsafe { ptr_slice_mut(r.rx, r.rx_len as usize) };
            usize::from(
                i2c.xfer_reg(r.addr as u8, (r.addr >> 8) as u8, tx_opt, rx_opt)
                    .is_err(),
            )
        }
        io_bus::SPI => {
            let len = r.rx_len.max(r.tx_len) as usize;
            if len == 0 {
                return 1;
            }
            let tx_slice = unsafe { slice_or_empty(r.tx, len) };
            let rx_slice = unsafe { ptr_slice_mut(r.rx, len) }.unwrap_or(&mut []);
            usize::from(hw_spi_transfer(r.addr as u8, tx_slice, rx_slice).is_err())
        }
        io_bus::FLASH_RD => {
            if !super::has_cap(::abi::Cap::RawPeripheral) {
                return 1;
            }
            if let Some(dst) = unsafe { ptr_slice_mut(r.rx, r.rx_len as usize) } {
                return usize::from(
                    crate::services::storage_mut()
                        .dev
                        .read_data(r.addr, dst)
                        .is_err(),
                );
            }
            1
        }
        _ => 0,
    }
}
