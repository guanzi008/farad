/*
 * BHOP — Boot Handoff Protocol (v1.0) — Standalone ANSI C89 Reference Header
 *
 * Silicon-agnostic cross-reset retention word, 64-byte SRAM measured-boot envelope
 * ("BHOP"), 32-byte FS-agnostic boot slot, and 256-byte ping-pong Anchor ("BANC")
 * with zero-erase NOR flash trial-boot confirmation and automatic rollback.
 *
 * Works identically on ARM Cortex-M0+/M4/M33, RISC-V RV32, and Xtensa MCUs, with
 * either raw SPI NOR partitions or KernFS L1 extent streaming.
 */
#ifndef OPEN_RADIO_BHOP_H
#define OPEN_RADIO_BHOP_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define BHOP_RETENTION_IDENT      0xA5u
#define BHOP_ENVELOPE_FOURCC      0x504F4842u /* "BHOP" LE */
#define BHOP_ANCHOR_FOURCC        0x434E4142u /* "BANC" LE */
#define BHOP_VERSION_1_0          0x0100u

/* CPU Architecture Identifiers (shared with BBOX and KFW) */
#define BHOP_ARCH_ARMV6M          0u /* Cortex-M0 / M0+ (PY32F071, DP32G030, RP2040) */
#define BHOP_ARCH_ARMV7EM         1u /* Cortex-M4 / M7 / M33 (STM32F4, nRF52, RP2350) */
#define BHOP_ARCH_RV32            2u /* RISC-V RV32IMC (ESP32-C3, CH32V, GD32VF) */
#define BHOP_ARCH_XTENSA          3u /* Xtensa LX6 / LX7 (ESP32 / ESP32-S3) */

/* Retention Word Boot State (4-bit field [19:16]) */
#define BHOP_STATE_NORMAL         0u
#define BHOP_STATE_TRIAL          1u
#define BHOP_STATE_CONFIRMED      2u
#define BHOP_STATE_ROLLBACK       3u
#define BHOP_STATE_SAFE_MODE      4u
#define BHOP_STATE_DFU_HOLD       5u
#define BHOP_STATE_RECOVERY       6u
#define BHOP_STATE_EXT_HANDOFF    7u

/* Retention Word Flags (8-bit field [15:8]) */
#define BHOP_FLAG_CLEAN_REBOOT    (1u << 0)
#define BHOP_FLAG_DIRTY_CRASH     (1u << 1)
#define BHOP_FLAG_FB_PRESERVED    (1u << 2) /* Bootloader left valid splash FB */
#define BHOP_FLAG_DRY_TX          (1u << 3) /* Bench safety: PA locked 0 mW */
#define BHOP_FLAG_SPI_LOCKED      (1u << 4) /* External SPI flash volatile WP */
#define BHOP_FLAG_SIG_VERIFIED    (1u << 5) /* Cryptographic signature verified */

/* Pack/Unpack 32-bit Silicon Retention Word (RTC_ALR / BKP0R / GPREGRET / SCRATCH0 / .noinit):
 * [31:24]=0xA5 | [23:20]=strikes(0..15) | [19:16]=state(0..15) | [15:8]=flags | [7:0]=slot */
#define BHOP_RET_PACK(strikes, state, flags, slot) \
    (((uint32_t)BHOP_RETENTION_IDENT << 24) | \
     (((uint32_t)(strikes) & 0x0Fu) << 20) | \
     (((uint32_t)(state)   & 0x0Fu) << 16) | \
     (((uint32_t)(flags)   & 0xFFu) << 8)  | \
     ((uint32_t)(slot)     & 0xFFu))

#define BHOP_RET_VALID(w)         ((((uint32_t)(w) >> 24) & 0xFFu) == BHOP_RETENTION_IDENT)
#define BHOP_RET_STRIKES(w)       ((uint8_t)(((uint32_t)(w) >> 20) & 0x0Fu))
#define BHOP_RET_STATE(w)         ((uint8_t)(((uint32_t)(w) >> 16) & 0x0Fu))
#define BHOP_RET_FLAGS(w)         ((uint8_t)(((uint32_t)(w) >> 8)  & 0xFFu))
#define BHOP_RET_SLOT(w)          ((uint8_t)((uint32_t)(w) & 0xFFu))

/* Slot Flags (BhopSlot.flags) */
#define BHOP_SLOT_VALID           (1u << 0)
#define BHOP_SLOT_RAW_FLASH       (1u << 1) /* 1=raw SPI NOR offset, 0=KernFS L1 pages */
#define BHOP_SLOT_SPI_LOCK        (1u << 2)
#define BHOP_SLOT_SIGNED          (1u << 3)
#define BHOP_SLOT_RAM_EXEC        (1u << 4)

/* Zero-erase NOR flash trial-boot confirmation mask values */
#define BHOP_CONFIRM_PENDING      0xFFFFFFFFu
#define BHOP_CONFIRM_COMMITTED    0xFFFFFFFEu /* Clear bit 0 in-place: 0 sector erases! */

/* 1. 64-Byte SRAM Cross-Reset Measured-Boot Envelope (2^6 B) */
typedef struct {
    uint32_t fourcc;            /* BHOP_ENVELOPE_FOURCC ("BHOP") */
    uint16_t version;           /* BHOP_VERSION_1_0 (0x0100) */
    uint16_t board_id;
    uint32_t app_flash_base;
    uint32_t loader_base;
    uint8_t  arch_id;           /* BHOP_ARCH_* */
    uint8_t  command;           /* BHOP_STATE_* */
    uint8_t  target_slot;
    uint8_t  flags;             /* BHOP_FLAG_* */
    uint8_t  strikes;
    uint8_t  reset_reason;      /* 0=POR, 1=Pin, 2=Wdg, 3=Soft, 4=Brownout, 5=Fault */
    uint16_t vbat_mv;           /* Measured once in loader (skips cold ADC wait) */
    uint32_t fb_preserved_addr; /* Non-zero if splash FB preserved for flicker-free boot */
    uint32_t arg0;              /* Command-specific argument */
    uint32_t sec_cnt;           /* Active anti-rollback security counter */
    uint8_t  boot_digest[16];   /* Ascon-Hash256[0..16] measured-boot attestation */
    uint8_t  challenge[8];      /* Ephemeral CSPRNG handoff nonce */
    uint32_t crc32;             /* IEEE CRC-32 over [0..60) */
} BhopEnvelope;

/* 2. 32-Byte FS-Agnostic Boot Slot Descriptor (2^5 B) */
typedef struct {
    uint16_t flags;             /* BHOP_SLOT_* */
    uint16_t board_id;
    uint32_t image_size;
    uint32_t image_crc32;
    uint32_t reset_handler;
    union {
        uint16_t l1_pages[4];   /* KernFS L1 extent page indices */
        struct {
            uint32_t flash_off; /* Raw SPI NOR byte offset */
            uint32_t aux_off;   /* Optional companion EEPROM/calib bank offset */
        } raw;
    } loc;
    uint8_t  name[8];
} BhopSlot;

/* 3. 256-Byte Ping-Pong Boot Anchor Manifest ("BANC", 2^8 B, 0 wasted bytes) */
typedef struct {
    uint32_t fourcc;            /* BHOP_ANCHOR_FOURCC ("BANC") */
    uint32_t seq;               /* Monotonic ping-pong generation */
    uint32_t app_flash_base;
    uint32_t min_sec_cnt;       /* Anti-rollback security floor */
    uint8_t  active_slot;       /* 0..6 */
    uint8_t  golden_slot;       /* Known-good rollback target (0..6) */
    uint8_t  trial_slot;        /* 0xFF=none, else slot under trial */
    uint8_t  boot_limit;        /* Max crash strikes before auto-rollback */
    uint8_t  flags;
    uint8_t  arch_id;           /* BHOP_ARCH_* */
    uint16_t board_id;
    BhopSlot slots[7];          /* 7 * 32 B = 224 B (0=Primary, 1..5=Guests, 6=Recovery) */
    uint32_t crc32;             /* IEEE CRC-32 over [0..248) */
    uint32_t confirm_mask;      /* Outside CRC! 0xFFFFFFFF=Trial -> 0xFFFFFFFE=Confirmed */
} BhopAnchor;

typedef char bhop_chk_env[sizeof(BhopEnvelope) == 64 ? 1 : -1];
typedef char bhop_chk_slot[sizeof(BhopSlot) == 32 ? 1 : -1];
typedef char bhop_chk_anc[sizeof(BhopAnchor) == 256 ? 1 : -1];

#ifdef __cplusplus
}
#endif
#endif /* OPEN_RADIO_BHOP_H */
