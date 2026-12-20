/*
 * Farad Shared Userland Flash Core (sdk/flashcore) — 0 B Resident Kernel ROM
 *
 * Linked independently into dfu.mod, multiboot.mod, recovery.mod, and buddy.pkg.
 * Strictly parameterized by runtime TargetGeometry (app_flash_base, kboot_base,
 * sram_base, sram_size) — zero hardcoded UV-K1 addresses.
 */
#ifndef KERN_FLASHCORE_H
#define KERN_FLASHCORE_H

#include <stdint.h>
#include <stddef.h>
#include "../open/kfw.h"

#ifdef __cplusplus
extern "C" {
#endif

typedef enum {
    FC_FMT_UNKNOWN = 0,
    FC_FMT_KFW     = 1, /* Farad signed multi-board container ("KFW1") */
    FC_FMT_RAW_BIN = 2, /* Raw ARM Cortex-M vector binary             */
    FC_FMT_QS_PACK = 3, /* Quansheng XOR-obfuscated updater .bin      */
    FC_FMT_UF2     = 4, /* Microsoft UF2 (family_ID verified)         */
    FC_FMT_IHEX    = 5, /* Intel HEX (:LLAAAATT..CC)                  */
    FC_FMT_SREC    = 6  /* Motorola S-Record (S0/S1/S2/S3)            */
} FcImageFormat;

typedef enum {
    FC_OK                  = 0,
    FC_ERR_BAD_FORMAT      = 1,
    FC_ERR_SIZE_OVERFLOW   = 2,
    FC_ERR_BAD_MSP         = 3,
    FC_ERR_BAD_RESET_VEC   = 4,
    FC_ERR_WRONG_BOARD     = 5,
    FC_ERR_OPTBYTE_HAZARD  = 6,
    FC_ERR_LOW_BATTERY     = 7,
    FC_ERR_CRC_MISMATCH    = 8
} FcStatus;

typedef struct {
    uint32_t app_flash_base;
    uint32_t app_flash_limit;
    uint32_t kboot_base;
    uint32_t sram_base;
    uint32_t sram_size;
    uint16_t board_id;
    uint16_t min_vbat_mv;
} FcTargetBounds;

/* Content-based format auto-detection (never trusts file extensions). */
FcImageFormat fc_detect_format(const uint8_t *head, size_t len);

/* 6-point ARMv6-M vector table, bounds, and Option-Byte hazard pre-flight check. */
FcStatus fc_validate_arm_image(
    const uint8_t *page0,
    size_t page0_len,
    uint32_t total_image_bytes,
    int is_guest_slot,
    const FcTargetBounds *bounds
);

/* Scan image words for dangerous FLASH_OPTKEYR (0x08192A3B) / FLASH_OPTR writes. */
int fc_has_optbyte_hazard(const uint8_t *data, size_t len);

/* Battery brownout gate: passes if USB VBUS is present or vbat_mv >= min_vbat_mv. */
FcStatus fc_check_power_gate(uint16_t vbat_mv, int usb_vbus_present, const FcTargetBounds *bounds);

/* CRC-16/XMODEM (poly 0x1021, init 0x0000) used by stock Quansheng bootloader packets. */
uint16_t fc_crc16_xmodem(const uint8_t *data, size_t len);

/* IEEE 802.3 CRC-32 (reflected poly 0xEDB88320). */
uint32_t fc_crc32_ieee(const uint8_t *data, size_t len);

/* Apply Quansheng stock firmware XOR obfuscation stream at `file_offset`. */
void fc_qs_xor_apply(uint8_t *buf, size_t len, uint32_t file_offset);

/* Parse a 512-byte UF2 block; validates flags & optional family_id (0 = wildcard).
 * Writes target address, payload length (<= 476), and copies payload into `out_data`. */
FcStatus fc_uf2_parse_block(
    const uint8_t *block512,
    uint32_t expected_family_id,
    uint32_t *out_addr,
    uint16_t *out_len,
    uint8_t *out_data
);

/* Parse one Intel HEX record line (":LLAAAATT...CC"), verifying its 8-bit checksum. */
FcStatus fc_ihex_parse_line(
    const char *line,
    size_t line_len,
    uint8_t *out_type,
    uint16_t *out_addr,
    uint8_t *out_len,
    uint8_t *out_data
);

#ifdef __cplusplus
}
#endif
#endif /* KERN_FLASHCORE_H */
