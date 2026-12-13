#include "flashcore.h"

static uint32_t fc_rd32_le(const uint8_t *p) {
    return (uint32_t)p[0]
         | ((uint32_t)p[1] << 8)
         | ((uint32_t)p[2] << 16)
         | ((uint32_t)p[3] << 24);
}

FcImageFormat fc_detect_format(const uint8_t *head, size_t len) {
    if (!head || len < 8u) {
        return FC_FMT_UNKNOWN;
    }
    /* 1. BACKPLANE (.xfw "XFW2") or KFW container (\x89KFW\r\n\x1a\n or "KFW1") */
    if (fc_rd32_le(head) == 0x32574658u || fc_rd32_le(head) == 0x3157464Bu ||
        (head[0] == 0x89u && head[1] == 0x4Bu && head[2] == 0x46u && head[3] == 0x57u)) {
        return FC_FMT_KFW;
    }
    /* 2. UF2 (0x0A324655, 0x9E5D5157) */
    if (len >= 8u && fc_rd32_le(head) == 0x0A324655u && fc_rd32_le(head + 4) == 0x9E5D5157u) {
        return FC_FMT_UF2;
    }
    /* 3. Intel HEX (starts with ':' followed by hex digits) */
    if (head[0] == ':' && len >= 11u) {
        return FC_FMT_IHEX;
    }
    /* 4. Motorola S-Record ("S0".."S3") */
    if (head[0] == 'S' && head[1] >= '0' && head[1] <= '3') {
        return FC_FMT_SREC;
    }
    /* 5. Raw ARM Cortex-M vector table (MSP in SRAM 0x2000_xxxx, odd Thumb reset in Flash) */
    {
        uint32_t sp = fc_rd32_le(head);
        uint32_t rst = fc_rd32_le(head + 4);
        if ((sp & 3u) == 0u && sp >= 0x20000400u && sp <= 0x20040000u &&
            (rst & 1u) == 1u && rst >= 0x08001001u && rst < 0x08100000u) {
            return FC_FMT_RAW_BIN;
        }
    }
    /* 6. Positive Quansheng XOR-obfuscated updater image probe (NO silent default fallthrough!).
     *    Accept FC_FMT_QS_PACK only if XOR-deobfuscating the first 8 bytes yields a valid
     *    Cortex-M vector table; truncated/corrupted downloads return FC_FMT_UNKNOWN. */
    {
        static const uint8_t qs_xor8[8] = {
            0x16u, 0x6Cu, 0x14u, 0xE6u, 0x2Eu, 0x91u, 0x0Du, 0x40u
        };
        uint8_t dec[8];
        size_t i;
        uint32_t sp, rst;
        for (i = 0u; i < 8u; ++i) {
            dec[i] = (uint8_t)(head[i] ^ qs_xor8[i]);
        }
        sp = fc_rd32_le(dec);
        rst = fc_rd32_le(dec + 4);
        if ((sp & 3u) == 0u && sp >= 0x20000400u && sp <= 0x20040000u &&
            (rst & 1u) == 1u && rst >= 0x08001001u && rst < 0x08100000u) {
            return FC_FMT_QS_PACK;
        }
    }
    return FC_FMT_UNKNOWN;
}

int fc_has_optbyte_hazard(const uint8_t *data, size_t len) {
    size_t i;
    if (!data || len < 4u) {
        return 0;
    }
    for (i = 0u; i + 4u <= len; i += 4u) {
        uint32_t w = fc_rd32_le(data + i);
        /* PY32F071 FLASH_OPTKEY1 (0x08192A3B) or FLASH_OPTKEY2 (0x4C5D6E7F) */
        if (w == 0x08192A3Bu || w == 0x4C5D6E7Fu) {
            return 1;
        }
    }
    return 0;
}

FcStatus fc_validate_arm_image(
    const uint8_t *page0,
    size_t page0_len,
    uint32_t total_image_bytes,
    int is_guest_slot,
    const FcTargetBounds *bounds
) {
    uint32_t sp, rst, max_end;
    if (!page0 || !bounds || page0_len < 16u || total_image_bytes < 256u) {
        return FC_ERR_BAD_FORMAT;
    }
    max_end = (is_guest_slot && bounds->kboot_base > bounds->app_flash_base)
        ? bounds->kboot_base
        : bounds->app_flash_limit;
    if (bounds->app_flash_base + total_image_bytes > max_end) {
        return FC_ERR_SIZE_OVERFLOW;
    }
    sp = fc_rd32_le(page0);
    if ((sp & 3u) != 0u ||
        sp <= bounds->sram_base ||
        sp > bounds->sram_base + bounds->sram_size) {
        return FC_ERR_BAD_MSP;
    }
    rst = fc_rd32_le(page0 + 4);
    if ((rst & 1u) == 0u) {
        return FC_ERR_BAD_RESET_VEC;
    }
    rst &= ~1u;
    if (rst < bounds->app_flash_base + 8u || rst >= max_end) {
        return FC_ERR_BAD_RESET_VEC;
    }
    if (fc_has_optbyte_hazard(page0, page0_len)) {
        return FC_ERR_OPTBYTE_HAZARD;
    }
    return FC_OK;
}

FcStatus fc_check_power_gate(uint16_t vbat_mv, int usb_vbus_present, const FcTargetBounds *bounds) {
    uint16_t min_mv = (bounds && bounds->min_vbat_mv > 0u) ? bounds->min_vbat_mv : 6800u;
    if (usb_vbus_present || vbat_mv >= min_mv) {
        return FC_OK;
    }
    return FC_ERR_LOW_BATTERY;
}

uint16_t fc_crc16_xmodem(const uint8_t *data, size_t len) {
    uint16_t crc = 0x0000u;
    size_t i;
    for (i = 0u; i < len; i++) {
        uint8_t bit;
        crc ^= (uint16_t)((uint16_t)data[i] << 8);
        for (bit = 0u; bit < 8u; bit++) {
            crc = (crc & 0x8000u) ? (uint16_t)((crc << 1) ^ 0x1021u) : (uint16_t)(crc << 1);
        }
    }
    return crc;
}

uint32_t fc_crc32_ieee(const uint8_t *data, size_t len) {
    uint32_t crc = 0xFFFFFFFFu;
    size_t i;
    for (i = 0u; i < len; i++) {
        uint8_t bit;
        crc ^= (uint32_t)data[i];
        for (bit = 0u; bit < 8u; bit++) {
            crc = (crc & 1u) ? ((crc >> 1) ^ 0xEDB88320u) : (crc >> 1);
        }
    }
    return ~crc;
}

static const uint8_t FC_QS_FW_XOR[128] = {
    0x47,0x22,0xC0,0x52,0x5D,0x57,0x48,0x94,0xB1,0x60,0x60,0xDB,0x6F,0xE3,0x4C,0x7C,
    0xD8,0x4A,0xD6,0x8B,0x30,0xEC,0x25,0xE0,0x4C,0xD9,0x00,0x7F,0xBF,0xE3,0x54,0x05,
    0xE9,0x3A,0x97,0x6B,0xB0,0x6E,0x0C,0xFB,0xB1,0x1A,0xE2,0xC9,0xC1,0x56,0x47,0xE9,
    0xBA,0xF1,0x42,0xB6,0x67,0x5F,0x0F,0x96,0xF7,0xC9,0x3C,0x84,0x1B,0x26,0xE1,0x4E,
    0x3B,0x6F,0x66,0xE6,0xA0,0x6A,0xB0,0xBF,0xC6,0xA5,0x70,0x3A,0xBA,0x18,0x9E,0x27,
    0x1A,0x53,0x5B,0x71,0xB1,0x94,0x1E,0x18,0xF2,0xD6,0x81,0x02,0x22,0xFD,0x5A,0x28,
    0x91,0xDB,0xBA,0x5D,0x64,0xC6,0xFE,0x86,0x83,0x9C,0x50,0x1C,0x73,0x03,0x11,0xD6,
    0xAF,0x30,0xF4,0x2C,0x77,0xB2,0x7D,0xBB,0x3F,0x29,0x28,0x57,0x22,0xD6,0x92,0x8B
};

void fc_qs_xor_apply(uint8_t *buf, size_t len, uint32_t file_offset) {
    size_t i;
    if (!buf) {
        return;
    }
    for (i = 0u; i < len; i++) {
        buf[i] ^= FC_QS_FW_XOR[(file_offset + (uint32_t)i) & 127u];
    }
}

FcStatus fc_uf2_parse_block(
    const uint8_t *block512,
    uint32_t expected_family_id,
    uint32_t *out_addr,
    uint16_t *out_len,
    uint8_t *out_data
) {
    uint32_t flags, addr, nbytes, fam;
    size_t i;
    if (!block512 || !out_addr || !out_len || !out_data) {
        return FC_ERR_BAD_FORMAT;
    }
    if (fc_rd32_le(block512) != 0x0A324655u ||
        fc_rd32_le(block512 + 4) != 0x9E5D5157u ||
        fc_rd32_le(block512 + 508) != 0x0AB16F30u) {
        return FC_ERR_BAD_FORMAT;
    }
    flags  = fc_rd32_le(block512 + 8);
    addr   = fc_rd32_le(block512 + 12);
    nbytes = fc_rd32_le(block512 + 16);
    fam    = fc_rd32_le(block512 + 28);
    if (nbytes > 476u) {
        return FC_ERR_BAD_FORMAT;
    }
    if (expected_family_id != 0u && (flags & 0x00002000u) != 0u && fam != expected_family_id) {
        return FC_ERR_WRONG_BOARD;
    }
    *out_addr = addr;
    *out_len = (uint16_t)nbytes;
    for (i = 0u; i < (size_t)nbytes; i++) {
        out_data[i] = block512[32u + i];
    }
    return FC_OK;
}

static int fc_hex_nib(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    return -1;
}

static int fc_hex_byte(const char *p) {
    int hi = fc_hex_nib(p[0]);
    int lo = fc_hex_nib(p[1]);
    if (hi < 0 || lo < 0) return -1;
    return (hi << 4) | lo;
}

FcStatus fc_ihex_parse_line(
    const char *line,
    size_t line_len,
    uint8_t *out_type,
    uint16_t *out_addr,
    uint8_t *out_len,
    uint8_t *out_data
) {
    int bc, ah, al, rt, cks, b;
    uint8_t sum;
    size_t i;
    if (!line || line_len < 11u || line[0] != ':' || !out_type || !out_addr || !out_len) {
        return FC_ERR_BAD_FORMAT;
    }
    bc = fc_hex_byte(line + 1);
    ah = fc_hex_byte(line + 3);
    al = fc_hex_byte(line + 5);
    rt = fc_hex_byte(line + 7);
    if (bc < 0 || ah < 0 || al < 0 || rt < 0) {
        return FC_ERR_BAD_FORMAT;
    }
    if (line_len < (size_t)(11 + bc * 2)) {
        return FC_ERR_BAD_FORMAT;
    }
    sum = (uint8_t)(bc + ah + al + rt);
    for (i = 0u; i < (size_t)bc; i++) {
        b = fc_hex_byte(line + 9u + i * 2u);
        if (b < 0) {
            return FC_ERR_BAD_FORMAT;
        }
        sum = (uint8_t)(sum + (uint8_t)b);
        if (out_data) {
            out_data[i] = (uint8_t)b;
        }
    }
    cks = fc_hex_byte(line + 9u + (size_t)bc * 2u);
    if (cks < 0 || (uint8_t)(sum + (uint8_t)cks) != 0u) {
        return FC_ERR_CRC_MISMATCH;
    }
    *out_len = (uint8_t)bc;
    *out_addr = (uint16_t)(((uint16_t)ah << 8) | (uint16_t)al);
    *out_type = (uint8_t)rt;
    return FC_OK;
}
