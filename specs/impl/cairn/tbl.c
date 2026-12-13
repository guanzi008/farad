/* tbl.c — TBL-1 reference implementation. Licence: CC0-1.0 */
#include "tbl.h"
#include <string.h>

uint16_t tbl_crc16_update(uint16_t crc, const uint8_t *p, size_t n) {
    size_t i;
    for (i = 0; i < n; i++) {
        int b;
        crc ^= (uint16_t)((uint16_t)p[i] << 8);
        for (b = 0; b < 8; b++)
            crc = (crc & 0x8000u) ? (uint16_t)((crc << 1) ^ 0x1021u) : (uint16_t)(crc << 1);
    }
    return crc;
}

uint16_t tbl_crc16(const uint8_t *p, size_t n) { return tbl_crc16_update(0xFFFFu, p, n); }

static uint32_t le32(const uint8_t *p) {
    return (uint32_t)p[0] | ((uint32_t)p[1] << 8) | ((uint32_t)p[2] << 16) | ((uint32_t)p[3] << 24);
}
static uint16_t le16(const uint8_t *p) { return (uint16_t)(p[0] | ((uint16_t)p[1] << 8)); }


uint8_t tbl_body_shift(uint32_t payload_len) {
    if (payload_len < 0x100uL)    return 0u;   /* one byte   */
    if (payload_len < 0x10000uL)  return 1u;   /* two bytes  */
    return 2u;                                 /* four bytes */
}

size_t tbl_encode_len(uint8_t *dst, uint32_t payload_len, uint8_t shift) {
    size_t n = (size_t)1u << shift, i;
    if (dst == NULL || shift > 2u) return 0;
    for (i = 0; i < n; i++) dst[i] = (uint8_t)(payload_len >> (8u * i));
    return n;
}

/* **What the two CRC bytes seal: the envelope and the format header, with the length field
 * between them skipped.** Not one range and not three -- two, because the length's *width* is
 * a field, so the second range starts at an offset that only the first range can be trusted to
 * have given. This is the one place that decision is written; the writer and the reader both
 * call it, because a seal computed in two places is a seal that will disagree with itself. */
uint16_t tbl_header_crc(const uint8_t *buf, size_t len) {
    size_t lb;
    if (buf == NULL || len < TBL_HDR_SIZE) return 0u;
    if (buf[5] > 3u) return 0u;                       /* body_shift names no width */
    lb = (size_t)1u << buf[5];
    if (len < TBL_ENV_SIZE + lb + TBL_SUB_SIZE) return 0u;
    return tbl_crc16_update(tbl_crc16(buf, TBL_ENV_SIZE - 2u),
                            buf + TBL_ENV_SIZE + lb, TBL_SUB_SIZE);
}

int tbl_header_parse(const uint8_t *buf, size_t len, TblHeader *out) {
    uint32_t flags, lb;
    int k;

    if (buf == NULL || out == NULL || len < TBL_HDR_SIZE) return TBL_E_SHORT;

    /* R4: **integrity before geometry.** Nothing below this line is believed until the seal
     * passes -- not the stride, not the lengths, not the record count. The only thing read
     * before it is `body_shift`, which is inside the sealed range and is checked against its
     * own domain (0..3) so it cannot name a width wider than this file. */
    if (buf[5] > 3u) return TBL_E_GEOM;
    lb = 1u << buf[5];
    if (len < TBL_ENV_SIZE + lb + TBL_SUB_SIZE) return TBL_E_SHORT;
    if (tbl_header_crc(buf, len) != le16(buf + TBL_ENV_SIZE - 2u)) return TBL_E_CRC;

    out->kind        = le16(buf + 0);
    out->version     = buf[2];
    out->min_reader  = buf[3];
    out->flags       = buf[4];
    out->body_shift  = buf[5];
    out->ext_off     = le32(buf + 6);
    out->ext_count   = le16(buf + 10);
    out->crc16       = le16(buf + 12);

    /* **The payload offset is computed, never stored.** The length follows the envelope and is
     * 1, 2, 4 or 8 bytes wide, so CAIRN's own header starts at 15, 16, 18 or 22 -- never at a
     * constant. A parser that assumed "just after the envelope" would read the first byte of
     * the length as `log2_stride`, and it would work right up until the file grew. */
    {
        uint8_t i;
        out->payload_len = 0;
        for (i = 0; i < (uint8_t)lb; i++)
            out->payload_len |= (uint32_t)buf[TBL_ENV_SIZE + i] << (8u * i);
    }
    out->header_size = (uint8_t)(TBL_ENV_SIZE + lb + TBL_SUB_SIZE);
    out->total_len   = (uint32_t)len;

    out->log2_stride     = buf[TBL_ENV_SIZE + lb + 0];
    out->rec_flags       = buf[TBL_ENV_SIZE + lb + 1];
    out->record_count    = le32(buf + TBL_ENV_SIZE + lb + 2) & 0x00FFFFFFu;
    out->max_records     = le16(buf + TBL_ENV_SIZE + lb + 6);
    out->index_off       = le32(buf + TBL_ENV_SIZE + lb + 8);
    out->record_area_off = le32(buf + TBL_ENV_SIZE + lb + 12);
    out->table_crc32     = le32(buf + TBL_ENV_SIZE + lb + 16);
    out->generation      = le32(buf + TBL_ENV_SIZE + lb + 20);
    memcpy(out->uuid, buf + TBL_ENV_SIZE + lb + 24, 16);

    /* There is no magic. The kind is the identity, and what the table HOLDS is a TLV (0x0001,
     * the layout descriptor), not a FourCC: a firmware can invent a table kind without a
     * registry in this file. */
    if (out->kind < TBL_KIND_TABLE || out->kind > TBL_KIND_PACKAGE) return TBL_E_IDENT;
    if (out->version == 0) return TBL_E_VERSION;
    if (out->min_reader > TBL_MIN_READER) return TBL_E_VERSION;

    /* the payload is the file after the envelope and the length field */
    if (out->payload_len != (uint32_t)(len - TBL_ENV_SIZE - lb)) return TBL_E_SHORT;
    if ((out->ext_off != 0u) && (out->ext_off > out->total_len)) return TBL_E_GEOM;
    if ((out->ext_off == 0u) != (out->ext_count == 0u)) return TBL_E_GEOM;
    if (out->log2_stride < TBL_MIN_LOG2 || out->log2_stride > TBL_MAX_LOG2) return TBL_E_GEOM;

    flags = TBL_FLAGS(out);
    if (flags & TBL_FLAG_BE) return TBL_E_BE;

    /* R2: the record area must be stride-aligned. This is checked, not assumed, because a
     * writer that got it wrong produces a table that is legal-looking and quietly slow on
     * every single access. */
    if ((out->record_area_off & ((1u << out->log2_stride) - 1u)) != 0) return TBL_E_ALIGN;
    if (out->record_area_off < out->header_size) return TBL_E_ALIGN;
    if (out->record_count > (uint32_t)out->max_records) return TBL_E_COUNT;

    /* Table extent must fit in the buffer, without 64-bit arithmetic. A u64 multiply here
     * compiles to a call to __aeabi_llsl on Cortex-M0, which is a libgcc dependency inside a
     * parser that must run before libgcc is necessarily available. 32 bits is provably
     * enough: max_records <= 65535 and stride <= 256, so the product <= 16,776,960 and cannot
     * overflow; the addition is guarded by comparing against the remaining length instead of
     * computing the sum. */
    {
        uint32_t stride = 1u << out->log2_stride;
        uint32_t span   = (uint32_t)out->max_records * stride;
        if (out->record_area_off > (uint32_t)len) return TBL_E_SHORT;
        if (span > (uint32_t)len - out->record_area_off) return TBL_E_SHORT;
    }

    /* Not read, not interpreted, but accounted for. */
    if (out->record_area_off >= out->total_len) return TBL_E_GEOM;
    if (out->index_off != 0u) {
        if (out->index_off < out->header_size) return TBL_E_INDEX;
        if ((out->index_off & 3u) != 0u) return TBL_E_INDEX;   /* 4-byte entries */
    }

    (void)k;
    return TBL_OK;
}

int tbl_read_record(const TblHeader *h, const uint8_t *buf, size_t len,
                    uint32_t i, uint8_t *dst) {
    size_t off, stride;
    if (h == NULL || buf == NULL || dst == NULL) return TBL_E_RANGE;
    if (i >= (uint32_t)h->max_records) return TBL_E_RANGE;
    if (i >= h->record_count) return TBL_E_ABSENT;
    stride = tbl_stride(h);
    off = tbl_record_offset(h, i);
    if (off + stride > len) return TBL_E_SHORT;
    memcpy(dst, buf + off, stride);
    return TBL_OK;
}

int tbl_record_verify(const TblHeader *h, const uint8_t *buf, size_t len, uint32_t i) {
    uint8_t rec[TBL_MAX_STRIDE];
    uint32_t stride;
    uint16_t stored, calc;
    int rc = tbl_read_record(h, buf, len, i, rec);
    if (rc != TBL_OK) return rc;
    stride = tbl_stride(h);
    if (stride < 4) return TBL_E_GEOM;

    /* Per-record CRC is the last 2 bytes of the record, so it costs nothing to
     * locate and survives any future field additions before it. */
    stored = le16(rec + stride - 2);
    if (stored == 0x0000u || stored == 0xFFFFu) return TBL_E_UNSEALED;
    calc = tbl_crc16(rec, stride - 2);
    return (calc == stored) ? TBL_OK : TBL_E_RECCRC;
}
