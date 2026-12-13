/* Conformance tests for CAIRN geometry, alignment and corruption handling. */
#include "tbl.h"
#include <stdio.h>
#include <string.h>

static int fails;
#define CK(c, m) do { if (c) printf("  PASS  %s\n", m); else { printf("  FAIL  %s\n", m); fails++; } } while (0)

/* The decoded struct carries the format header *and* two fields derived from the buffer, so
 * it is not the file's header: that is 14 + 1..4 + 26. And it is 63 bytes, not 64 -- the
 * first draft padded it to a round number "for alignment" on a struct that is never written
 * to flash and never cast onto a buffer (`tbl_header_parse` decodes field by field). Rounding
 * a RAM structure up to 64 to make it look like the old on-disk header is exactly the
 * cargo-cult the refactor removed. */
_Static_assert(sizeof(TblHeader) == 63, "the decoded header is 63 bytes");
_Static_assert(TBL_HDR_SIZE == 40, "14 + 26, plus a one-byte length");

typedef struct {
    uint32_t rx_hz, tx_hz;
    uint16_t tone_tx, tone_rx;
    uint8_t  mode, bw, power, profile;
    uint16_t zone_slot, contact_slot;
    uint16_t flags, ext_ref;
    uint8_t  name_len, name_enc;
    uint8_t  icon, color;
    uint16_t label_ref;
    uint8_t  name[24];
    uint16_t crc16;
} TblChannel;

_Static_assert(sizeof(TblChannel) == 56, "channel payload");
_Static_assert(offsetof(TblChannel, rx_hz) % 4 == 0, "rx unaligned");
_Static_assert(offsetof(TblChannel, tone_tx) % 2 == 0, "tone unaligned");
_Static_assert(offsetof(TblChannel, crc16) % 2 == 0, "crc unaligned");

static void put32(uint8_t *p, uint32_t v) { p[0]=(uint8_t)v; p[1]=(uint8_t)(v>>8); p[2]=(uint8_t)(v>>16); p[3]=(uint8_t)(v>>24); }
static void put16(uint8_t *p, uint16_t v) { p[0]=(uint8_t)v; p[1]=(uint8_t)(v>>8); }
/* seal the envelope and the format header, the way a writer does: one CRC over two ranges,
 * with the length field between them skipped because it says where the second one starts */
static void fixcrc(uint8_t *h) { put16(h + 12, tbl_header_crc(h, 4096)); }

/* Build a table: header at 0, record area aligned to the stride. */
/* Build a table: the 14-byte envelope, a one-byte length, CAIRN's 26, then the records --
 * the record area is the first stride-aligned offset at or after the header. */
static size_t build(uint8_t *buf, size_t cap, uint8_t log2s, uint32_t n, uint16_t maxr) {
    uint8_t *h = buf;
    uint32_t stride = 1u << log2s;
    uint8_t  sh;
    uint32_t plen, area;
    size_t   total, lb;

    /* The header length depends on the width of the length field, and the width depends on
     * the payload -- which includes the record area, whose offset depends on the header. Two
     * passes, exactly as a writer does it: assume the narrowest, then widen if the payload
     * does not fit, and only then lay out the records. */
    sh = tbl_body_shift(0);
    for (;;) {
        lb    = (size_t)1u << sh;
        area  = TBL_HDR_SIZE + (uint32_t)lb - 1u;
        while (area % stride) area++;
        total = (size_t)area + (size_t)maxr * stride;
        plen  = (uint32_t)(total - TBL_ENV_SIZE - lb);
        if (tbl_body_shift(plen) <= sh) break;
        sh = tbl_body_shift(plen);
        if (sh > 2u) return 0;
    }

    memset(buf, 0, cap);
    put16(h + 0, TBL_KIND_TABLE);
    h[2] = 1; h[3] = TBL_MIN_READER; h[4] = 0; h[5] = sh;
    put32(h + 6, 0);                        /* ext_off      */
    put16(h + 10, 0);                       /* ext_count    */
    tbl_encode_len(h + TBL_ENV_SIZE, plen, sh);
    h[TBL_ENV_SIZE + lb + 0] = log2s;
    h[TBL_ENV_SIZE + lb + 1] = 0;           /* rec_flags    */
    put32(h + TBL_ENV_SIZE + lb + 2, n & 0xFFFFFFu);
    put16(h + TBL_ENV_SIZE + lb + 6, maxr);
    put32(h + TBL_ENV_SIZE + lb + 8, 0);    /* index_off    */
    put32(h + TBL_ENV_SIZE + lb + 12, area);
    put32(h + TBL_ENV_SIZE + lb + 16, 0);   /* table_crc32  */
    put32(h + TBL_ENV_SIZE + lb + 20, 0);   /* generation   */
    fixcrc(h);                                        /* the seal is last */
    return total;
}

/* **Two address spaces, and conflating them is how a test passes for the wrong reason.**
 * `TblHeader` is a *decoded* struct: `payload_len` is a uint32 the parser assembled from 1..4
 * bytes, and `total_len` is derived from the buffer. So a CAIRN field's offset in the file is
 * the envelope plus the *width the file used*, not its offset in the struct. This function
 * takes the field's offset **within CAIRN's own 26 bytes** and adds the real width. */
static size_t cairn_at(const TblHeader *h, size_t within) {
    return (size_t)TBL_ENV_SIZE + ((size_t)1u << h->body_shift) + within;
}

int main(void) {
    uint8_t buf[4096], rec[256];
    TblHeader h;
    size_t len;

    printf("header integrity\n");
    CK(tbl_crc16((const uint8_t *)"123456789", 9) == 0x29B1, "CRC-16/CCITT known answer");
    len = build(buf, sizeof buf, 6, 2, 4);
    CK(tbl_header_parse(buf, len, &h) == TBL_OK, "valid header parses");
    CK(sizeof(TblChannel) <= tbl_stride(&h), "channel record fits its stride");

    printf("\nR2: records are stride-aligned\n");
    CK((h.record_area_off % tbl_stride(&h)) == 0, "record area is stride-aligned");
    CK((tbl_record_offset(&h, 0) % 64) == 0, "record 0 is 64-byte aligned");
    CK((tbl_record_offset(&h, 1) % 64) == 0, "record 1 is 64-byte aligned");
    CK((tbl_record_offset(&h, 3) % 64) == 0, "record 3 is 64-byte aligned");

    printf("\nR3: records occupy whole 32-byte bursts, no burst is shared\n");
    {
        uint32_t i, unaligned = 0;
        for (i = 0; i < h.max_records; i++) {
            if ((tbl_record_offset(&h, i) % 32) != 0) unaligned++;
        }
        CK(unaligned == 0, "every record starts on a 32-byte boundary");
        CK((tbl_stride(&h) % 32) == 0,
           "stride is a whole number of 32-byte bursts (no partial transfer)");
        CK((tbl_record_offset(&h, 1) - tbl_record_offset(&h, 0)) % 32 == 0,
           "adjacent records differ by whole bursts, so none is shared");
    }

    printf("\naddressing is one shift\n");
    CK(tbl_record_offset(&h, 1000) == h.record_area_off + (1000u << 6), "offset(i) = base + i<<log2");

    printf("\nR5: counts outlive the flash\n");
    CK(sizeof(h.record_count) == 4, "record_count is 32-bit");
    CK(h.max_records == 4, "max_records read from 16 bits");

    printf("\nR4: corruption rejected, never trusted\n");
    CK(tbl_header_parse(buf, len, &h) == TBL_OK, "the rebuilt table parses");
    {   /* the field the CRC exists to protect: a corrupt stride must never reach arithmetic */
        size_t so = cairn_at(&h, offsetof(TblHeader, log2_stride) - 18u);
        uint8_t keep = buf[so];
        buf[so] = 9;
        CK(tbl_header_parse(buf, len, &h) == TBL_E_CRC, "corrupt stride caught by CRC first");
        buf[so] = keep; fixcrc(buf);
    }
    put32(buf + cairn_at(&h, offsetof(TblHeader, record_area_off) - 18u), 41); fixcrc(buf);
    CK(tbl_header_parse(buf, len, &h) == TBL_E_ALIGN, "unaligned record area rejected");
    put32(buf + cairn_at(&h, offsetof(TblHeader, record_area_off) - 18u), 64); fixcrc(buf);
    put32(buf + cairn_at(&h, offsetof(TblHeader, record_count) - 18u), 99); fixcrc(buf);
    CK(tbl_header_parse(buf, len, &h) == TBL_E_COUNT, "count > max rejected");
    put32(buf + cairn_at(&h, offsetof(TblHeader, record_count) - 18u), 2); fixcrc(buf);
    {   /* a length that lies by one: the length field is the envelope's, so this is E_SHORT */
        size_t lb = (size_t)1u << h.body_shift;
        uint32_t plen = (uint32_t)(len - TBL_ENV_SIZE - lb);
        tbl_encode_len(buf + TBL_ENV_SIZE, plen + 1u, h.body_shift); fixcrc(buf);
        CK(tbl_header_parse(buf, len, &h) == TBL_E_SHORT, "a length that lies is refused");
        tbl_encode_len(buf + TBL_ENV_SIZE, plen, h.body_shift); fixcrc(buf);
    }
    /* an extension offset with no entries is refused, and one *with* entries is fine.
     * The seal is recomputed: a header edited without sealing it is a *corrupt* header, and
     * R4 says the CRC speaks before the geometry does -- which is what the test above this one
     * checks. Forgetting that `fixcrc` here made this case pass for the wrong reason twice. */
    put32(buf + 6, 8); fixcrc(buf);
    CK(tbl_header_parse(buf, len, &h) == TBL_E_GEOM, "an offset with no matching count is refused");
    put16(buf + 10, 1); fixcrc(buf);
    CK(tbl_header_parse(buf, len, &h) == TBL_OK, "an offset with one entry is accepted");
    put32(buf + 6, 0); put16(buf + 10, 0); fixcrc(buf);     /* and clear the extension */
    put16(buf + cairn_at(&h, offsetof(TblHeader, max_records) - 18u), 4); fixcrc(buf);
    put32(buf + cairn_at(&h, offsetof(TblHeader, record_count) - 18u), 2); fixcrc(buf);
    CK(tbl_header_parse(buf, 20, &h) == TBL_E_SHORT, "truncated header rejected");
    CK(tbl_header_parse(buf, len, &h) == TBL_OK, "and the table is still good");
    /* **the one a 14-byte envelope makes possible and a 24-byte one did not**: the payload
     * starts after a length field whose width is a field, so a body of 300 bytes needs two of
     * them and CAIRN's own header moves by one. A reader that assumed a constant offset would
     * read `log2_stride` out of the length -- and would parse a small table without complaint. */
    {
        uint8_t big[1024];
        size_t blen = 512, lb = 2, base = TBL_ENV_SIZE + lb;
        memset(big, 0, sizeof big);
        put16(big + 0, TBL_KIND_TABLE);
        big[2] = 1; big[3] = TBL_MIN_READER; big[4] = 0; big[5] = 1;   /* body_shift = 1 */
        tbl_encode_len(big + TBL_ENV_SIZE, (uint32_t)(blen - TBL_ENV_SIZE - lb), 1);
        big[base + 0] = 6;                              /* log2_stride, at 16 now */
        put32(big + base + 12, 64);                     /* record_area_off */
        fixcrc(big);
        CK(tbl_header_parse(big, blen, &h) == TBL_OK, "a two-byte length moves the header");
        CK(h.log2_stride == 6 && h.header_size == TBL_ENV_SIZE + 2 + TBL_SUB_SIZE,
           "and the reader followed it");
    }

    printf("\nper-record CRC\n");
    len = build(buf, sizeof buf, 6, 2, 4);
    CK(tbl_header_parse(buf, len, &h) == TBL_OK, "rebuilt table");
    memset(rec, 0, 64);
    put32(rec, 145750000u);
    put16(rec + 62, tbl_crc16(rec, 62));
    memcpy(buf + tbl_record_offset(&h, 0), rec, 64);
    CK(tbl_record_verify(&h, buf, len, 0) == TBL_OK, "sealed record verifies");
    memset(buf + tbl_record_offset(&h, 1), 0xFF, 64);
    CK(tbl_record_verify(&h, buf, len, 1) == TBL_E_UNSEALED, "erased slot is UNSEALED, not corrupt");
    {
        uint8_t bad[64]; memset(bad, 0, 64); memcpy(bad, rec, 64);
        bad[2] ^= 0x40;
        memcpy(buf + tbl_record_offset(&h, 1), bad, 64);
        CK(tbl_record_verify(&h, buf, len, 1) == TBL_E_RECCRC, "flipped bit detected");
        CK(tbl_read_record(&h, buf, len, 2, bad) == TBL_E_ABSENT, "slot past count is ABSENT");
        CK(tbl_read_record(&h, buf, len, 9, bad) == TBL_E_RANGE, "index past capacity is RANGE");
    }

    printf("\n%s: %d failure(s)\n", fails ? "FAIL" : "PASS", fails);
    return fails ? 1 : 0;
}
