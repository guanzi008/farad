/*
 * KERN DFU Hook Bare-Metal Drivers & Rendering Primitives
 *
 * Position-independent Thumb-1 routines executed from upper SRAM (0x2000_3700+):
 *   - dfu_reboot_tools:  Writes backup-domain RTC_ALR tag (0xA500_4900) and falls into dfu_reboot
 *   - dfu_reboot:        Quiesces LED/SysTick/NVIC/USB/backlight and triggers AIRCR SYSRESETREQ
 *   - bk4829_set_led:    Bitbangs BK4829 REG_33 status LED (Off/Red/Green/Orange)
 *   - udiv32:            Restoring 32-bit unsigned division (Cortex-M0+ has no UDIV)
 *   - stamp_dec / glyph: 3x5 proportional digit & unit stamper
 *   - st7565_*:          Direct SPI1 strip streaming to ST7565 LCD
 */

dfu_reboot_tools:
    cpsid i
    // Enable PWR (1<<28) + RTCAPB (1<<10) clocks in RCC_APB1ENR (0x4002_103C)
    ldr r0, =RCC_APB1ENR
    ldr r1, [r0, #0]
    ldr r2, =0x10000400
    orrs r1, r1, r2
    str r1, [r0, #0]
    // Unlock backup domain: PWR_CR1.DBP (1<<8)
    ldr r3, =PWR_CR1
    ldr r1, [r3, #0]
    movs r2, #1
    lsls r2, r2, #8
    orrs r1, r1, r2
    str r1, [r3, #0]
    // Ensure LSI oscillator is running: RCC_CSR (+0x24 from APB1ENR)
    ldr r1, [r0, #0x24]
    movs r2, #1
    orrs r1, r1, r2
    str r1, [r0, #0x24]
    lsls r3, r2, #16            // 65536 timeout
1001:
    ldr r1, [r0, #0x24]
    lsrs r1, r1, #2             // bit 1 = LSIRDY
    bcs 1002f
    subs r3, r3, #1
    bne 1001b
1002:
    // Ensure RTC clocked by LSI and enabled: RCC_BDCR (+0x20 from APB1ENR) |= 0x8200
    ldr r1, [r0, #0x20]
    movs r2, #0x82
    lsls r2, r2, #8
    orrs r1, r1, r2
    str r1, [r0, #0x20]
    // Write 0xA500_4900 to RTC_ALRH/ALRL with RTOFF/CNF handshake
    ldr r0, =RTC_BASE
    bl rtc_wait_rtoff
    ldr r1, [r0, #0x04]
    movs r2, #0x10              // CRL_CNF
    orrs r1, r1, r2
    str r1, [r0, #0x04]
    movs r2, #0xA5
    lsls r2, r2, #8
    str r2, [r0, #0x20]         // RTC_ALRH = 0xA500
    movs r2, #0x49
    lsls r2, r2, #8
    str r2, [r0, #0x24]         // RTC_ALRL = 0x4900
    movs r2, #0x10
    bics r1, r1, r2
    str r1, [r0, #0x04]         // clear CNF to commit write
    bl rtc_wait_rtoff
    movs r4, #1                 // instant warm EXC_RETURN jump into Kern Recovery
    b dfu_reboot_common

rtc_wait_rtoff:
    movs r3, #1
    lsls r3, r3, #16
1005:
    ldr r1, [r0, #0x04]
    lsrs r1, r1, #6             // bit 5 = RTOFF
    bcs 1006f
    subs r3, r3, #1
    bne 1005b
1006:
    bx lr

dfu_reboot:
    movs r4, #0                 // normal EXIT reboot: full SYSRESETREQ with PF8 OFF
dfu_reboot_common:
    movs r0, #0
    bl bk4829_set_led
    cpsid i
    ldr r3, =SCS_SYSTICK_CSR
    movs r1, #0
    str r1, [r3]                // stop SysTick
    movs r2, #0x17
    lsls r2, r2, #4             // +0x170 -> NVIC->ICER[0]
    mvns r1, r1
    str r1, [r3, r2]
    adds r2, #0x80
    adds r2, #0x80              // +0x270 -> NVIC->ICPR[0]
    str r1, [r3, r2]
    ldr r0, =RCC_APB1ENR
    subs r0, #0x10              // 0x4002_102C (RCC->APBRSTR1)
    movs r1, #1
    lsls r1, r1, #23            // USBRST
    str r1, [r0]
    movs r2, #0
    str r2, [r0]
    ldr r3, =0xE000ED08         // SCB->VTOR (+0), SCB->AIRCR (+4)
    cmp r4, #0
    bne 1007f
    ldr r0, =GPIOB_BASE
    ldr r2, =DFU_SRAM_STATE
    ldr r2, [r2, #ST_FLAGS]
    lsrs r2, r2, #10            // bit 9 = FLAG_K10PRO
    movs r1, #(1 << 5)          // K10Pro: PB5 backlight OFF
    bcs 1009f
    movs r1, #16
    lsls r1, r1, #8             // +0x1000 -> GPIOF_BASE
    adds r0, r0, r1
    lsrs r1, r1, #4             // 1 << 8 -> UV-K1 PF8 backlight OFF
1009:
    str r1, [r0, #0x28]         // BRR
    dsb
    ldr r1, =AIRCR_SYSRESETREQ
    str r1, [r3, #4]            // SCB->AIRCR
    dsb
0:  b 0b

1007:
    // Instant zero-flash DFU -> Recovery handoff: reset DMA1 + USART1, feed IWDG,
    // keep PF8 backlight & ST7565 live, and exit Handler mode directly into Kern (0x0800_2800)
    // via Cortex-M0+ EXC_RETURN (0xFFFF_FFF9), bypassing stock BL (0x0800_0000) completely.
    subs r0, #4                 // 0x4002_1028 (RCC->AHBRSTR)
    movs r1, #1                 // DMARST
    str r1, [r0, #0]
    str r2, [r0, #0]
    lsls r1, r1, #14            // USART1RST (APBRSTR2 = [r0, #8])
    str r1, [r0, #8]
    str r2, [r0, #8]
    ldr r0, =KBHP_SRAM_ADDR
    ldr r0, [r0, #0x28]         // app_flash_base (0x0800_2800 K1 / 0x0800_2000 K10Pro)
    str r0, [r3, #0]            // SCB->VTOR = app_flash_base
    ldr r1, [r0, #0]            // app MSP
    ldr r2, [r0, #4]            // app Reset handler (Thumb, bit 0 set)
    subs r2, r2, #1             // ARMv6-M: stacked return PC must have bit 0 clear
    subs r1, #32                // synthetic 8-word Cortex-M0+ exception frame
    str r2, [r1, #24]           // frame.pc = app_reset
    movs r2, #1
    lsls r2, r2, #24            // frame.xpsr = 0x0100_0000 (Thumb=1, IPSR=0 Thread mode)
    str r2, [r1, #28]
    msr msp, r1
    dsb
    isb
    movs r0, #6
    mvns r0, r0                 // 0xFFFF_FFF9 (EXC_RETURN: Thread mode, MSP)
    bx r0
    .ltorg

// Bitbang BK4829 REG_33 status LED: r0 = led (0=Off, 1=Red, 2=Green, 3=Orange); clobbers r0..r3
bk4829_set_led:
    ldr r2, =DFU_SRAM_STATE
    ldr r2, [r2, #ST_FLAGS]
    lsrs r2, r2, #10            // bit 9 = FLAG_K10PRO: skip PB8/PB9 bitbang (I2C1 on K10Pro)
    bcc 200f
    bx lr
200:
    push {r4, r5, r6, lr}
    ldr r2, =GPIOB_BASE
    movs r1, #16
    lsls r1, r1, #8             // +0x1000
    adds r1, r2, r1             // GPIOF_BASE = 0x5000_1400
    // Ensure PB8 (SCL) & PB9 (SDA) and PF9 (CSN) are push-pull outputs
    movs r3, #0xF
    lsls r3, r3, #16
    ldr r4, [r2, #0]
    bics r4, r3
    movs r5, #5
    lsls r5, r5, #16
    orrs r4, r5
    str r4, [r2, #0]
    movs r3, #3
    lsls r3, r3, #18
    ldr r4, [r1, #0]
    bics r4, r3
    movs r5, #1
    lsls r5, r5, #18
    orrs r4, r5
    str r4, [r1, #0]

    movs r4, #1
    lsls r4, r4, #8             // PB8 = BK_SCL
    str r4, [r2, #0x28]         // SCL = 0
    lsls r5, r4, #1             // PB9 = BK_SDA / PF9 = BK_CSN
    str r5, [r1, #0x28]         // CSN = 0
    movs r3, #8
201: subs r3, r3, #1
    bne 201b

    ldr r3, =0x33900000         // (REG 0x33 << 24) | (0x9000 << 8)
    lsls r0, r0, #8
    orrs r0, r0, r3
    movs r6, #24
202:
    lsls r0, r0, #1
    bcs 203f
    str r5, [r2, #0x28]         // SDA = 0
    b 204f
203:
    str r5, [r2, #0x18]         // SDA = 1
204:
    movs r3, #4
205: subs r3, r3, #1
    bne 205b
    str r4, [r2, #0x18]         // SCL = 1
    movs r3, #8
206: subs r3, r3, #1
    bne 206b
    str r4, [r2, #0x28]         // SCL = 0
    subs r6, r6, #1
    bne 202b
    str r5, [r1, #0x18]         // CSN = 1
    pop {r4, r5, r6, pc}

// Unsigned 32-bit restoring division: r0 = r0 / r1 (requires 0 < r1 < 0x8000_0000); clobbers r1..r3
udiv32:
    movs r2, #0
    movs r3, #0
    push {r4}
    movs r4, #32
210:
    lsls r0, r0, #1
    adcs r3, r3, r3
    lsls r2, r2, #1
    cmp r3, r1
    blo 211f
    subs r3, r3, r1
    adds r2, r2, #1
211:
    subs r4, r4, #1
    bne 210b
    movs r0, r2
    pop {r4}
    bx lr

// Stamp unsigned integer r0 (0..=999_999) into cursor r4 (advancing r4 += 4 per digit)
stamp_dec:
    push {r5, r6, r7, lr}
    movs r6, r0
    movs r7, #0
    adr r5, stamp_divs
    movs r2, #0
85: ldr r3, [r5, r2]
    movs r0, #0
86: cmp r6, r3
    blo 87f
    subs r6, r6, r3
    adds r0, r0, #1
    b 86b
87: cmp r0, #9
    bls 84f
    movs r0, #9
84: movs r1, r0
    orrs r1, r7
    bne 88f
    cmp r3, #1
    bne 89f
88: movs r7, #1
    bl stamp_glyph_3x5
89: adds r2, r2, #4
    cmp r2, #24
    blo 85b
    pop {r5, r6, r7, pc}

// Leaf stamper: glyph index r0 (0..=14) at cursor r4, advancing r4 += 4; preserves r2, clobbers r0/r1/r3
stamp_glyph_3x5:
    adr r1, stamp_glyphs
    lsls r3, r0, #1
    adds r0, r0, r3
    adds r1, r1, r0
    ldrb r3, [r1, #0]
    strb r3, [r4, #0]
    ldrb r3, [r1, #1]
    strb r3, [r4, #1]
    ldrb r3, [r1, #2]
    strb r3, [r4, #2]
    adds r4, r4, #4
    bx lr

// r0=page_cmd, r1=hw_col, r2=ptr(or 0 for zeros), r3=len
st7565_write_strip:
    push {r4, r5, lr}
    movs r4, r2
    movs r5, r3
    bl st7565_begin_page
    movs r2, #0
90:
    movs r0, #0
    cmp r4, #0
    beq 95f
    ldrb r0, [r4, r2]
95:
    bl spi_tx
    adds r2, r2, #1
    cmp r2, r5
    blo 90b
    bl st7565_end
    pop {r4, r5, pc}

// r0=page_cmd, r1=hw_col; sets r3=SPI1_BASE, CS=0, A0=1 (spi_tx preserves r2, r4..r7)
st7565_begin_page:
    push {r4, r5, r6, r7, lr}
    movs r4, r0
    lsrs r5, r1, #4
    movs r0, #0x10
    orrs r5, r5, r0             // col_hi
    movs r0, #0x0F
    ands r1, r1, r0
    movs r6, r1                 // col_lo
    ldr r3, =SPI1_BASE
    ldr r1, =GPIOB_BASE
    movs r0, #4
    str r0, [r1, #0x28]         // CS = 0 (PB2)
    ldr r2, =DFU_SRAM_STATE
    ldr r2, [r2, #ST_FLAGS]
    lsrs r2, r2, #10            // bit 9 = FLAG_K10PRO
    bcc 801f
    movs r2, #16
    lsls r2, r2, #8
    adds r2, r1, r2             // K10Pro: GPIOF_BASE (PB + 0x1000), A0 = PF2 (mask 4)
    movs r7, #4
    b 802f
801:
    lsls r2, r0, #8             // 0x400
    subs r2, r1, r2             // UV-K1: GPIOA_BASE (PB - 0x400), A0 = PA6 (mask 64)
    movs r7, #64
802:
    str r7, [r2, #0x28]         // A0 = 0
    movs r0, r4
    bl spi_tx
    movs r0, r5
    bl spi_tx
    movs r0, r6
    bl spi_tx
80: ldr r0, [r3, #0x08]
    lsls r0, r0, #24
    bmi 80b
    str r7, [r2, #0x18]         // A0 = 1 (r7 preserved across spi_tx)
    pop {r4, r5, r6, r7, pc}

// PackBits-RLE full-screen restorer for UV-K10 Pro (streams 1,024 B = 8 x 128 B to ST7565)
k10_restore_screen:
    push {r4, r5, r6, r7, lr}
    ldr r4, =DFU_SRAM_SPLASH
    ldr r5, =DFU_SRAM_BANNERS   // upper bound = DFU_SRAM_SPLASH + 512 (0x2000_3000)
    movs r6, #0                 // byte index 0..1023
    movs r7, #0                 // rem=0
300:
    lsls r0, r6, #25
    bne 302f
    lsrs r0, r6, #7             // page = idx >> 7
    cmp r0, #0
    beq 301f
    bl st7565_end
    lsrs r0, r6, #7
    cmp r0, #8
    bhs 309f
301:
    adds r0, #0xB0
    movs r1, #4
    bl st7565_begin_page
302:
    uxtb r0, r7
    cmp r0, #0
    bne 304f
    cmp r4, r5
    bhs 309f                    // bounded SRAM guard: never overrun DFU_SRAM_SPLASH
    ldrb r0, [r4]
    adds r4, #1
    cmp r0, #128
    bhs 303f
    adds r7, r0, #1
    b 304f
303:
    rsbs r7, r0, #0
    uxtb r7, r7
    adds r7, #1
    ldrb r0, [r4]
    adds r4, #1
    lsls r0, r0, #8
    orrs r7, r7, r0
    movs r0, #1
    lsls r0, r0, #16
    orrs r7, r7, r0
304:
    subs r7, r7, #1
    lsrs r0, r7, #16
    bne 305f
    ldrb r0, [r4]
    adds r4, #1
    b 306f
305:
    lsrs r0, r7, #8
    uxtb r0, r0
306:
    bl spi_tx
    adds r6, #1
    b 300b
309:
    pop {r4, r5, r6, r7, pc}

st7565_end:
    ldr r0, [r3, #0x08]
    lsls r0, r0, #24
    bmi st7565_end
    ldr r0, =GPIOB_BASE
    movs r1, #4
    str r1, [r0, #0x18]         // CS = 1
    bx lr

// Sends byte r0 on SPI1 (r3=SPI1_BASE); preserves r2..r7
spi_tx:
    ldr r1, [r3, #0x08]
    lsrs r1, r1, #2
    bcc spi_tx
    strb r0, [r3, #0x0C]
    bx lr

    .balign 4
stamp_divs:
    .word 100000, 10000, 1000, 100, 10, 1
    .balign 4
stamp_glyphs:
    .byte 0x78, 0x44, 0x3C      // 0
    .byte 0x08, 0x7C, 0x00      // 1
    .byte 0x64, 0x54, 0x48      // 2
    .byte 0x44, 0x54, 0x28      // 3
    .byte 0x1C, 0x10, 0x7C      // 4
    .byte 0x5C, 0x54, 0x24      // 5
    .byte 0x78, 0x54, 0x74      // 6
    .byte 0x64, 0x14, 0x0C      // 7
    .byte 0x7C, 0x54, 0x7C      // 8
    .byte 0x5C, 0x54, 0x3C      // 9
    .byte 0x60, 0x10, 0x0C      // /
    .byte 0x24, 0x10, 0x48      // %
    .byte 0x7C, 0x48, 0x30      // b
    .byte 0xF8, 0x48, 0x30      // p
    .byte 0x50, 0x78, 0x28      // s

    .ltorg
