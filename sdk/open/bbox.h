/*
 * BBOX — BlackBox Flight Recorder & Post-Mortem Dump (v1.0) — ANSI C89 Header
 *
 * Aviation-style 256-byte multi-architecture silicon fault record ("BBRC") with
 * build-ID ELF matching, PC instruction window, 8-entry lock-free flight recorder,
 * and stack snapshot, plus a multi-section .bbox container ("BBOX") directly
 * replayable in emulators (farad-emu) and convertible to GDB ELF core files.
 */
#ifndef OPEN_RADIO_BBOX_H
#define OPEN_RADIO_BBOX_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BBOX_FILE_FOURCC      0x584F4242u /* "BBOX" LE */
#define BBOX_RECORD_FOURCC    0x43524242u /* "BBRC" LE */
#define BBOX_VERSION_1_0      0x0100u

/* Standard BBOX Section FourCCs */
#define BBOX_SEC_CRASH        0x43524242u /* "BBRC" 256 B BboxRecord */
#define BBOX_SEC_SRAM         0x4D415253u /* "SRAM" RAM dump */
#define BBOX_SEC_CODE         0x45444F43u /* "CODE" Faulted code page(s) */
#define BBOX_SEC_RF_SHADOW    0x48534652u /* "RFSH" RF transceiver shadow registers */
#define BBOX_SEC_MMIO         0x4F494D4Du /* "MMIO" Peripheral register snapshot */
#define BBOX_SEC_FS_JOURNAL   0x4A53464Bu /* "KFSJ" Filesystem journal tail */

/* Container & record flags */
#define BBOX_FILE_FLAG_LZ4    (1u << 0)   /* Section bodies LZ4-compressed */
#define BBOX_REC_PC_VALID     (1u << 0)
#define BBOX_REC_FLIGHT_VAL   (1u << 1)
#define BBOX_REC_STACK_VAL    (1u << 2)
#define BBOX_REC_IN_IRQ       (1u << 3)

/* Pack one 32-bit flight-recorder entry: [31:24]=op_or_irq | [23:16]=tag | [15:0]=arg16 */
#define BBOX_FLIGHT_PACK(op_irq, tag, arg16) \
    ((((uint32_t)(op_irq) & 0xFFu) << 24) | (((uint32_t)(tag) & 0xFFu) << 16) | \
     ((uint32_t)(arg16) & 0xFFFFu))

/* 1. 32-Byte Multi-Section .bbox Container Header (2^5 B) */
typedef struct {
    uint32_t fourcc;          /* BBOX_FILE_FOURCC ("BBOX") */
    uint16_t version;         /* BBOX_VERSION_1_0 */
    uint16_t board_id;
    uint32_t fw_build_id;     /* KfwHeader.root_digest[0..4] for exact ELF/DWARF match */
    uint32_t app_flash_base;
    uint32_t sram_base;
    uint8_t  arch_id;         /* 0=ARMv6-M, 1=ARMv7E-M, 2=RV32, 3=Xtensa */
    uint8_t  section_count;   /* Number of trailing 16 B BboxSection entries */
    uint16_t flags;           /* BBOX_FILE_FLAG_* */
    uint32_t total_size;      /* Exact total .bbox file byte length */
    uint32_t header_crc32;    /* IEEE CRC-32 over [0..28) */
} BboxFileHeader;

/* 2. 16-Byte Section Descriptor (2^4 B, immediately follows BboxFileHeader) */
typedef struct {
    uint32_t fourcc;          /* BBOX_SEC_* */
    uint32_t base_addr;       /* Target virtual/physical address (0 if N/A) */
    uint32_t raw_len;         /* Uncompressed byte length */
    uint32_t stored_len;      /* Stored byte length in file (== raw_len if uncompressed) */
} BboxSection;

/* 3. 256-Byte Forensic BlackBox Record ("BBRC", 2^8 B — fits 1 flash page & 1 RigWire frame) */
typedef struct {
    uint32_t ident;           /* BBOX_RECORD_FOURCC ("BBRC") */
    uint16_t version;         /* BBOX_VERSION_1_0 */
    uint8_t  arch_id;         /* 0=ARMv6-M, 1=ARMv7E-M, 2=RV32, 3=Xtensa */
    uint8_t  severity;        /* 0=Info, 1=AppKill, 2=KernelPanic, 3=HardFault */
    uint8_t  cause;           /* 1=HardFault, 2=StackGuard, 3=CapDenied, 4=BadPtr, 5=PageFault, 6=AbiSig, 7=Panic, 8=Wdg */
    uint8_t  pid;
    uint8_t  app_id;
    uint8_t  active_op;
    uint32_t fw_build_id;     /* KfwHeader.root_digest[0..4] */
    uint32_t pkg_crc32;       /* Active .pkg package CRC-32 (0 if kernel) */
    uint32_t uptime_ms;
    uint32_t rcc_csr;         /* Silicon reset/fault status register */
    uint16_t stack_peak;
    uint8_t  strikes;
    uint8_t  flags;           /* BBOX_REC_* */
    /* 48 B architecture-tagged register frame:
     *   ARMv6-M:  [r0, r1, r2, r3, r12, lr, pc, xpsr, msp, psp, exc_return, 0]
     *   ARMv7E-M: [r0, r1, r2, r3, r12, lr, pc, xpsr, msp, psp, cfsr, bfar_or_mmfar]
     *   RV32:     [mepc, mcause, mtval, ra, sp, a0, a1, a2, a3, t0, t1, t2] */
    uint32_t regs[12];
    uint32_t callers[4];      /* 16 B fast on-device LR unwind */
    uint8_t  pc_window[16];   /* 16 B instruction bytes centered at PC (PC-8..PC+8) */
    uint32_t flight_ring[8];  /* 32 B last 8 black-box events before fault */
    uint8_t  stack_snap[108]; /* 108 B (27 words) top-of-stack for host DWARF unwind */
    uint32_t record_crc32;    /* IEEE CRC-32 over [0..252) */
} BboxRecord;

typedef char bbox_chk_file[sizeof(BboxFileHeader) == 32 ? 1 : -1];
typedef char bbox_chk_sec[sizeof(BboxSection) == 16 ? 1 : -1];
typedef char bbox_chk_rec[sizeof(BboxRecord) == 256 ? 1 : -1];

#ifdef __cplusplus
}
#endif
#endif /* OPEN_RADIO_BBOX_H */
