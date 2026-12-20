/*
 * Farad DFU Hardware Quiescing & GPIO Lock Hardening
 *
 * Prepares the PY32F071xB silicon for deterministic entry into any primary
 * bootloader at 0x0800_0000 (Stock Quansheng 7.0x, Moto UF2, or custom):
 *   - PB10 (PTT): locked open-drain LOW -> triggers Stock BL & Moto DFU entry.
 *   - PB14/PB15 (Side keys): locked input pull-up HIGH -> required by Moto
 *     (`!PB10 && PB14 && PB15`) and cleanly releases chord keys.
 *   - PC13 (Flashlight): locked pull-down LOW -> prevents strobe latch-on.
 *   - PA13/PA14 (SWDIO/SWCLK): NEVER modified or locked (permanent SWD safety).
 *   - Restores HSI clock, stops PLL, asserts USB SE0 detach pulse on PA12,
 *     resets APB/DMA peripherals, and clears NVIC/SysTick pending state.
 */
#pragma once
#include "dfu_abi.h"

__attribute__((noinline))
static void dfu_gpio_lock(volatile u32* port, u32 clear_2b, u32 pupdr_set, u32 lock_pins) {
    if (clear_2b) {
        port[0x0C / 4] = (port[0x0C / 4] & ~clear_2b) | pupdr_set;
        port[0] &= ~clear_2b;
    }
    volatile u32* lckr = &port[0x1C / 4];
    u32 lckk = (1u << 16) | lock_pins;
    *lckr = lckk;
    *lckr = lock_pins;
    *lckr = lckk;
    (void)*lckr;
}

static void dfu_quiesce_hw(u32 apb2_keep, u8 k10pro) {
    volatile u32* rcc = (volatile u32*)0x40021000u;
    rcc[0x34 / 4] |= 0x27u; /* GPIOA, GPIOB, GPIOC, GPIOF */

    volatile u32* gpioa = (volatile u32*)0x50000000u;
    volatile u32* gpiob = gpioa + 0x100u;
    volatile u32* gpioc = gpioa + 0x200u;
    u32 pc13 = 1u << 13;
    gpioc[0x28 / 4] = pc13;
    if (k10pro) {
        /* UV-K10 Pro 8.0x BL gate: PB12..15=1, PA8=1, PC13=0 (never touch PB7 or PA13/14). */
        gpiob[0x18 / 4] = 0x18u;             /* PB3/PB4 HIGH */
        *(gpioa + 0x506u) = 1u << 8;         /* GPIOF->BSRR = PF8 HIGH */
        dfu_gpio_lock(gpiob, 0xFFu << 24, 0x55u << 24, 0xFu << 12);
        dfu_gpio_lock(gpioa, 3u << 16, 1u << 16, 1u << 8);
        gpioc[0x04 / 4] |= pc13;
        gpioc[0x0C / 4] &= ~(3u << 26);
        gpioc[0] = (gpioc[0] & ~(3u << 26)) | (1u << 26);
        dfu_gpio_lock(gpioc, 0u, 0u, pc13);
    } else {
        u32 ptt = 1u << 10;
        gpiob[0x28 / 4] = ptt;
        gpiob[0x04 / 4] |= ptt;
        gpiob[0x0C / 4] &= ~(3u << 20);
        gpiob[0] = (gpiob[0] & ~(3u << 20)) | (1u << 20);
        dfu_gpio_lock(gpiob, 0xF0003FC0u, 0x50001540u, 0xC430u);
        dfu_gpio_lock(gpioc, 3u << 26, 2u << 26, pc13);
    }

    /* 3. Ensure HSI is ON & ready before switching SYSCLK back to HSI and stopping PLL. */
    rcc[0] |= (1u << 8);
    while ((rcc[0] & (1u << 10)) == 0u) {}
    rcc[0x08 / 4] = 0u;
    while ((rcc[0x08 / 4] & 0x38u) != 0u) {}
    rcc[0] &= ~(1u << 24);

    /* 4. Soft-disconnect USB peripheral if clocked */
    if ((rcc[0x3C / 4] & (1u << 23)) != 0u) {
        *(volatile u8*)0x40005C01u = 0u;
    }

    /* 5. Reset DMA + APB1 + APB2 (keeping SPI1 when SysTick LCD hook attaches) */
    rcc[0x28 / 4] = 1u;
    rcc[0x28 / 4] = 0u;
    rcc[0x2C / 4] = 0xFFFFFFFFu;
    rcc[0x2C / 4] = 0u;
    rcc[0x30 / 4] = ~apb2_keep;
    rcc[0x30 / 4] = 0u;
    rcc[0x3C / 4] = 0u;
    rcc[0x40 / 4] = apb2_keep;

    /* 6. Pull PA12 (USB D+) LOW briefly (SE0 detach) without touching PA13/PA14 (SWD) */
    gpioa[0x28 / 4] = 1u << 12;
    gpioa[0x0C / 4] &= ~(0b11u << 24);
    u32 pa_moder = gpioa[0];
    gpioa[0] = (pa_moder & ~(0b11u << 24)) | (0b01u << 24);
    for (volatile u32 d = 0; d < 600000u; d++) { __asm__ volatile("nop"); }
    gpioa[0] = pa_moder & ~(0b11u << 24);

    /* 7. Quiesce SysTick and clear all NVIC enables & pending bits */
    volatile u32* scs = (volatile u32*)0xE000E000u;
    scs[0x010 / 4] = 0u;
    scs[0xD04 / 4] = 1u << 25;
    scs[0x180 / 4] = 0xFFFFFFFFu;
    scs[0x280 / 4] = 0xFFFFFFFFu;

    /* 8. Latch LCD backlight solidly HIGH after TIM/SysTick PWM is stopped so
     *    sub-100% brightness settings can never freeze the DFU screen dark.
     *    On UV-K10 Pro, PB5 is AF1 (TIM3_CH2) in OS mode -> switch MODER to Output (01) first! */
    if (k10pro) {
        gpiob[0] = (gpiob[0] & ~(0b11u << 10)) | (0b01u << 10); /* PB5 = GP Output */
        gpiob[0x18 / 4] = 1u << 5;                              /* PB5 HIGH */
    } else {
        *(gpioa + 0x506u) = 1u << 8;                            /* PF8 HIGH */
    }
}

__attribute__((noinline))
static u8 dfu_vectors_sane(u32 msp, u32 entry, u32 bl_limit) {
    if ((msp & 3u) != 0u || (msp - 0x20000400u) > 0x3C00u || (entry & 1u) == 0u) return 0u;
    u32 addr = entry & ~1u;
    return (addr >= (DFU_BL_FLASH_BASE + 8u) && addr < bl_limit) ? 1u : 0u;
}
