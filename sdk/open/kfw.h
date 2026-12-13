/*
 * KFW — Kern Firmware Container (v1.0) — Standalone ANSI C89 Reference Header
 *
 * Unified 3-structure signed multi-board firmware container (.kfw):
 *   1. KfwHeader (64 B): Ascon-Hash256 root_digest, sec_cnt anti-rollback, flags
 *   2. KfwPart   (32 B): O(1) indexed parts at 64 + (i << 5), 128-bit Ascon digest
 *   3. KfwTlv    ( 4 B): Protected metadata TLVs + Unprotected Auth TLVs (LMS-Ascon / MAC)
 *
 * Supports Solid ARMTHUMB+LZMA2 universal bundles (~41% size), MCU-streamable
 * LZ4 (~300 B ROM, 0 B static RAM), and page-level binary delta OTA (PART_DELTA).
 */
#ifndef OPEN_RADIO_KFW_H
#define OPEN_RADIO_KFW_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 8-byte PNG-style binary identifier: \x89KFW\r\n\x1a\n */
#define KFW_IDENT_BYTES     { 0x89u, 0x4Bu, 0x46u, 0x57u, 0x0Du, 0x0Au, 0x1Au, 0x0Au }
#define KFW_VERSION_1_0     0x10u /* (major << 4) | minor */

/* Container kinds (KfwHeader.kind) */
#define KFW_KIND_FIRMWARE   1u
#define KFW_KIND_BUNDLE     2u
#define KFW_KIND_MODPACK    3u
#define KFW_KIND_BACKUP     4u
#define KFW_KIND_RECOVERY   5u

/* Header advisory flags (low 16 bits) */
#define KFW_FLAG_REQ_CALIB_BAK  (1u << 0)
#define KFW_FLAG_PRESERVE_BL    (1u << 1)
#define KFW_FLAG_VERIFY_READBK  (1u << 2)
#define KFW_FLAG_REPRODUCIBLE   (1u << 3)
#define KFW_FLAG_PRERELEASE     (1u << 4)
#define KFW_FLAG_ALLOW_DOWNGR   (1u << 5)
#define KFW_FLAG_SOLID          (1u << 6)
#define KFW_FLAG_MCU_OTA        (1u << 7) /* Part[0] directly streamable without TLV parser */

/* Header critical flags (high 16 bits — reject on unknown bit) */
#define KFW_CRIT_AUTH_REQUIRED  (1u << 16)
#define KFW_CRIT_ENCRYPTED      (1u << 17)
#define KFW_CRIT_DELTA          (1u << 18)
#define KFW_CRIT_IRREVERSIBLE   (1u << 19)

/* Part kinds (bit 7 = 0: Critical, bit 7 = 1: Optional) */
#define KFW_PART_SOLID_ARENA    0x01u
#define KFW_PART_FIRMWARE       0x10u
#define KFW_PART_BOOTLOADER     0x11u
#define KFW_PART_DELTA          0x13u /* Prefixed by 16 B KfwDeltaHeader */
#define KFW_PART_KRX_MODULE     0x20u
#define KFW_PART_FS_FILE        0x21u
#define KFW_PART_OPT_SYMBOLS    0x80u
#define KFW_PART_OPT_NOTES      0x81u

/* Part compression enum (KfwPart.flags bits 2..0) */
#define KFW_COMP_NONE           0u
#define KFW_COMP_PACKBITS       1u
#define KFW_COMP_HEATSHRINK     2u
#define KFW_COMP_LZMA2          3u
#define KFW_COMP_LZ4_STREAM     4u /* ~300 B ROM, 0 B static RAM MCU-streamable */

/* Part flag bits */
#define KFW_PFLAG_COMP_MASK     0x07u
#define KFW_PFLAG_ENCRYPTED     (1u << 3)
#define KFW_PFLAG_IN_SOLID      (1u << 4)
#define KFW_PFLAG_POST_FLASH    (1u << 5)
#define KFW_PFLAG_PAGE_ALIGNED  (1u << 6)
#define KFW_PFLAG_MCU_STREAM    (1u << 7)

/* Standard TLV tags (bit 15 = 1: Critical, bit 15 = 0: Optional) */
#define KFW_TLV_TARGET          0x8001u /* 32 B KfwTargetTlv */
#define KFW_TLV_BOOT_POLICY     0x8002u
#define KFW_TLV_FENCE           0x8003u /* Protected flash address range */
#define KFW_TLV_PART_PATH       0x8004u
#define KFW_TLV_AUTH_ASCON_MAC  0x0101u /* Unprotected trailer: 28 B */
#define KFW_TLV_AUTH_LMS_ASCON  0x0102u /* Unprotected trailer: 772 B PQ signature */

/* 1. 64-Byte Fixed Header (2^6 B, offset 0x0000) */
typedef struct {
    uint8_t  ident[8];       /* \x89KFW\r\n\x1a\n */
    uint8_t  version;        /* 0x10 */
    uint8_t  kind;           /* KFW_KIND_* */
    uint16_t part_count;     /* Number of 32 B KfwPart entries at 0x0040 */
    uint32_t flags;          /* Advisory (lo16) | Critical (hi16) */
    uint32_t body_size;      /* Exact byte length [0x0000..body_size]; auth TLVs follow */
    uint32_t fw_version;     /* (major<<24)|(minor<<16)|(patch<<8)|stage */
    uint32_t sec_cnt;        /* Monotonic anti-rollback security counter */
    uint16_t krx_abi_ver;    /* Exported KRX ABI (major<<8)|minor */
    uint16_t tlv_size;       /* Protected TLV region byte length (multiple of 4) */
    uint8_t  root_digest[32];/* Ascon-Hash256("KFW-ROOT-V1\0" || [0..32) || [64..body_size)) */
} KfwHeader;

/* 2. 32-Byte Part Table Entry (2^5 B, offset 64 + (i << 5)) */
typedef struct {
    uint8_t  kind;           /* KFW_PART_* (bit 7 = optional) */
    uint8_t  flags;          /* [comp:3 | enc:1 | in_solid:1 | post:1 | page:1 | stream:1] */
    uint8_t  target_idx;     /* 0xFF=universal, else index into KFW_TLV_TARGET */
    uint8_t  slot_or_policy; /* Slot ID or FS install policy */
    uint32_t offset;         /* 16 B aligned file offset (or virtual offset in SOLID_ARENA) */
    uint32_t stored_size;    /* Stored byte length (0 when in_solid=1) */
    uint32_t raw_size;       /* Uncompressed plaintext byte length */
    uint8_t  digest[16];     /* Ascon-Hash256(plaintext)[0..16] */
} KfwPart;

/* 3. 4-Byte Aligned TLV Header (Protected & Unprotected Auth Trailer) */
typedef struct {
    uint16_t tag;            /* Bit 15: 1=Critical, 0=Optional */
    uint16_t len;            /* Payload byte length (padded with 0..3 zero bytes to 4 B) */
} KfwTlv;

/* 32-Byte Multi-Arch Target Descriptor (payload of KFW_TLV_TARGET) */
typedef struct {
    uint16_t board_id;
    uint8_t  mcu_id;
    uint8_t  arch_id;        /* 0=ARMv6-M, 1=ARMv7E-M, 2=RV32, 3=Xtensa */
    uint32_t app_flash_base;
    uint16_t flash_kb;
    uint16_t sram_kb;
    uint32_t calib_fence_addr;
    uint32_t calib_fence_len;
    uint16_t min_battery_mv;
    uint16_t flags;
    uint8_t  board_tag[8];   /* e.g. "UVK1\0\0\0\0", "UVK10PRO" */
} KfwTargetTlv;

/* 16-Byte Binary Delta Prefix (start of KFW_PART_DELTA payload) */
typedef struct {
    uint8_t  base_digest[16];/* Must match active BHOP boot_digest[16] before patching */
} KfwDeltaHeader;

typedef char kfw_chk_hdr[sizeof(KfwHeader) == 64 ? 1 : -1];
typedef char kfw_chk_part[sizeof(KfwPart) == 32 ? 1 : -1];
typedef char kfw_chk_tlv[sizeof(KfwTlv) == 4 ? 1 : -1];
typedef char kfw_chk_tgt[sizeof(KfwTargetTlv) == 32 ? 1 : -1];
typedef char kfw_chk_dlt[sizeof(KfwDeltaHeader) == 16 ? 1 : -1];

#ifdef __cplusplus
}
#endif
#endif /* OPEN_RADIO_KFW_H */
