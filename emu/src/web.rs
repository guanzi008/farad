//! In-process K10 Pro application emulator for the browser worker.
#![cfg(target_arch = "wasm32")]
// The native application also uses these models for diagnostics and fault injection.
#![allow(dead_code)]

mod board;
mod cpu;
mod soc;

use std::cell::RefCell;

use board::{FlashInitMode, key_name_to_bit};
use cpu::CortexM0Plus;
use soc::{FLASH_BASE, FLASH_LEN, K10PRO_APP_FLASH_OFFSET, Py32Soc, SRAM_BASE, SRAM_LEN};

const NOR_SIZE: usize = 4 * 1024 * 1024;
const LCD_SIZE: usize = 128 * 8;
const KEYS: [&str; 23] = [
    "side1", "side2", "menu", "1", "4", "7", "up", "2", "5", "8", "down", "3", "6", "9", "exit",
    "*", "0", "#", "ptt", "side3", "ab", "vm", "band",
];

struct Machine {
    soc: Py32Soc,
    cpu: CortexM0Plus,
}

struct Browser {
    firmware: Vec<u8>,
    nor: Vec<u8>,
    machine: Option<Machine>,
    lcd: [u8; LCD_SIZE],
}

thread_local! {
    static BROWSER: RefCell<Browser> = const { RefCell::new(Browser {
        firmware: Vec::new(), nor: Vec::new(), machine: None, lcd: [0; LCD_SIZE],
    }) };
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_reserve(firmware_len: usize, nor_len: usize) -> bool {
    if !(8..=FLASH_LEN - K10PRO_APP_FLASH_OFFSET).contains(&firmware_len)
        || (nor_len != 0 && nor_len != NOR_SIZE)
    {
        return false;
    }
    BROWSER.with_borrow_mut(|browser| {
        browser.firmware.resize(firmware_len, 0);
        browser.nor.resize(nor_len, 0xFF);
    });
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_firmware_ptr() -> *mut u8 {
    BROWSER.with_borrow_mut(|browser| browser.firmware.as_mut_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_nor_ptr() -> *mut u8 {
    BROWSER.with_borrow_mut(|browser| browser.nor.as_mut_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_boot() -> bool {
    BROWSER.with_borrow_mut(|browser| {
        let Some(vectors) = browser.firmware.get(..8) else {
            return false;
        };
        let sp = u32::from_le_bytes(vectors[..4].try_into().unwrap());
        let reset = u32::from_le_bytes(vectors[4..].try_into().unwrap());
        let app = FLASH_BASE + K10PRO_APP_FLASH_OFFSET as u32;
        if !(SRAM_BASE..=SRAM_BASE + SRAM_LEN as u32).contains(&sp)
            || !(app..app + 0x800).contains(&reset)
            || reset & 1 == 0
        {
            return false;
        }
        let Ok(mut soc) = Py32Soc::new_with_bootloader(
            &browser.firmware,
            None,
            None,
            true,
            FlashInitMode::BlankNoCalib,
        ) else {
            return false;
        };
        if !browser.nor.is_empty() {
            soc.spiflash.data.copy_from_slice(&browser.nor);
        }
        let cpu = CortexM0Plus::new(&mut soc);
        browser.machine = Some(Machine { soc, cpu });
        browser.lcd.fill(0);
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_step(us: u32) -> u32 {
    BROWSER.with_borrow_mut(|browser| {
        let Some(Machine { soc, cpu }) = &mut browser.machine else {
            return 0;
        };
        let end = soc.virtual_us + u64::from(us.min(20_000));
        for _ in 0..100_000 {
            if !soc.powered || soc.virtual_us >= end {
                break;
            }
            cpu.step(soc, true);
        }
        soc.keypad.tick_ms(soc.virtual_us / 1000);
        soc.lcd.frame_seq as u32
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_lcd_ptr() -> *const u8 {
    BROWSER.with_borrow_mut(|browser| {
        if let Some(machine) = &browser.machine {
            browser.lcd = machine.soc.lcd.visible_framebuffer();
        }
        browser.lcd.as_ptr()
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_key(key: usize, down: bool) {
    let Some(bit) = KEYS.get(key).and_then(|name| key_name_to_bit(name)) else {
        return;
    };
    BROWSER.with_borrow_mut(|browser| {
        if let Some(Machine { soc, cpu }) = &mut browser.machine {
            soc.keypad.set_held(bit, down);
            cpu.halted_wfi = false;
        }
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_status() -> u32 {
    BROWSER.with_borrow(|browser| {
        let Some(Machine { soc, cpu }) = &browser.machine else {
            return 0;
        };
        (u32::from(cpu.hardfault_count != 0) << 2)
            | (u32::from(soc.powered) << 1)
            | u32::from(soc.lcd.display_on)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn sim_time_ms() -> u32 {
    BROWSER.with_borrow(|browser| {
        browser
            .machine
            .as_ref()
            .map_or(0, |machine| (machine.soc.virtual_us / 1000) as u32)
    })
}
