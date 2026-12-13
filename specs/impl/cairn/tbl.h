/* tbl.h — TBL-1 reference reader.
 *
 * A vendor-neutral, brand-free table format for embedded radio data.
 * One file = one table. Designed for Cortex-M0+ first, everything else second.
 *
 * Design rules, all of them load-bearing:
 *   R1  No division. No modulo. No floating point. No malloc. No recursion.
 *   R2  Records are aligned to their own stride. A 64 B record starts on a
 *       64-byte boundary, always, in every bank. (FAR-1 got this wrong.)
 *   R3  Every record starts on a 32-byte boundary, so a record occupies an
 *       integer number of SPI bursts and no burst is ever shared by two
 *       records. A 64 B record is exactly two bursts, never "one and a half".
 *       An earlier draft of this rule claimed a record "never straddles a
 *       burst", which is impossible for any record wider than the burst --
 *       the useful guarantee is about *boundaries*, not about fitting.
 *   R4  Nothing is trusted before it is checked: CRC before geometry.
 *   R5  Every count is wide enough to outlive the flash it lives on.
 *
 * Licence: CC0-1.0
 */
#ifndef TBL_H
#define TBL_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/* **The envelope is 14 bytes, shared with every format in the set** (CAIRN.md §2.2). It used
 * to be 24: a FourCC magic, a kind, and `header_len`/`total_len` as four bytes each. The set
 * had a second envelope in LANG with a four-byte kind, which made two answers to "what is
 * this" -- so the FourCC, the stored `header_len` and the stored `total_len` are all gone.
 * What is left is 14 bytes, then the length, then CAIRN's own 26. */
#define TBL_ENV_SIZE     14u     /* kind, version, min_reader, flags, body_shift,
                                    ext_off, ext_count, crc16                   */
#define TBL_SUB_SIZE     26u     /* CAIRN's own header, from log2_stride to uuid */
#define TBL_HDR_SIZE     (TBL_ENV_SIZE + TBL_SUB_SIZE)   /* 40, and the length field
                                                            sits between them at 14..15 */
#define TBL_HDR_SIZE_MAX (TBL_ENV_SIZE + 4u + TBL_SUB_SIZE)
#define TBL_MAX_STRIDE  256u
#define TBL_MIN_LOG2      4u     /* 16 B  */
#define TBL_MAX_LOG2      8u     /* 256 B */
#define TBL_REC_CRC_OFF   0u     /* per-record CRC is the LAST 2 bytes, see §5 */

/* Envelope. One magic for the set, a kind byte to say which format it is. */
/* **There is no magic.** `kind` is the identity and it is two bytes, not a FourCC: a set
 * whose header carries a name AND a number for the same thing has two answers, and nothing
 * in a file says which wins when they disagree. */
#define TBL_KIND_TABLE    0x01u
#define TBL_KIND_INDEX    0x02u
#define TBL_KIND_PACKAGE  0x03u
#define TBL_MIN_READER    1u
#define TBL_F_CRC32       0x02u  /* the payload is sealed by a CRC-32 in its own header */

/* Table kind, carried in the TLV area as id 0x0001 (specs/CAIRN.md 2.2), not in
 * the header. These FourCCs name what a table holds; "TBL1" is not one of them. */
#define TBL_ID_CHANNELS  0x314E4843u  /* "CHN1" */
#define TBL_ID_CONTACTS  0x314E4F43u  /* "CON1" */
#define TBL_ID_ZONES     0x314E4F5Au  /* "ZON1" */
#define TBL_ID_BANDPLAN  0x31444E42u  /* "BND1" */
#define TBL_ID_HITS      0x31544948u  /* "HIT1" */
#define TBL_ID_FM        0x31524D46u  /* "FMR1" */
#define TBL_ID_MEMORIES  0x314D454Du  /* "MEM1" */
#define TBL_ID_VFO       0x314F4656u  /* "VFO1" */
#define TBL_ID_PRESETS   0x31535250u  /* "PRS1" */
#define TBL_ID_GENERATION 0x314E4547u /* "GEN1" */
#define TBL_ID_EXTENSION 0x31545845u  /* "EXT1" */
#define TBL_ID_SIDECAR   0x31444353u  /* "SCD1" per-channel rare settings */

/* flags */
#define TBL_FLAG_ACTIVE_B   0x0001u  /* dual-bank: live records are in bank B   */
#define TBL_FLAG_GENERATION 0x0002u  /* this is a commit record                 */
#define TBL_FLAG_HAS_INDEX  0x0004u  /* entries_off valid, sorted index present */
#define TBL_FLAG_SORTED     0x0008u  /* records are stored in key order         */
#define TBL_FLAG_HASHED     0x0010u  /* hash buckets present, see §7            */
#define TBL_FLAG_DELTA      0x0020u  /* record i is a delta against i-1 (§8)    */
#define TBL_FLAG_BE         0x0040u  /* big-endian records; refused by the reader */
#define TBL_FLAG_SEALED     0x0080u  /* all per-record CRCs are valid          */

enum {
    TBL_OK = 0,
    TBL_E_SHORT    = -1,
    TBL_E_IDENT    = -2,
    TBL_E_VERSION  = -3,
    TBL_E_GEOM     = -4,
    TBL_E_COUNT    = -5,
    TBL_E_CRC      = -6,
    TBL_E_BE       = -7,
    TBL_E_RANGE    = -8,
    TBL_E_ABSENT   = -9,
    TBL_E_RECCRC   = -10,
    TBL_E_UNSEALED = -11,
    TBL_E_ALIGN    = -12,
    TBL_E_INDEX    = -13
};

/* The header on disk: the shared 14-byte envelope, a 1..4-byte length, then CAIRN's own
 * 26 bytes. Little-endian normative.
 *
 * There is no reserved field and no padding hole, and there is no magic: the `kind` is the
 * identity. An earlier draft spent fourteen bytes on "future use" and then spent fourteen
 * more on a FourCC and two absolute lengths that the envelope now derives; see
 * specs/CAIRN.md 2.2 for what each of them cost and why none survived.
 *
 * PACKED, and the size is asserted in tbl_test.c. The on-disk layout is the
 * specification, so the C struct must not be allowed to acquire compiler padding
 * that the file does not have; a `uint32_t` after two `uint8_t` would otherwise
 * start at offset 28 and every field after it would shift. All access is through
 * the byte-level decoder in tbl.c regardless, which keeps this true on any ABI. */
#if defined(__GNUC__) || defined(__clang__)
#pragma pack(push, 1)
#endif
typedef struct {
    /* --- the shared envelope, identical in every format of this set --- */
    uint16_t kind;             /*  0  0x01 table, 0x02 index, 0x03 package  */
    uint8_t  version;          /*  2                                       */
    uint8_t  min_reader;       /*  3  older readers MUST refuse            */
    uint8_t  flags;            /*  4  bit0 big-endian, bit1 body CRC-32    */
    uint8_t  body_shift;       /*  5  payload length in 1 << this bytes    */
    uint32_t ext_off;          /*  6  TLV area, 0 = absent                 */
    uint16_t ext_count;        /* 10                                       */
    uint16_t crc16;            /* 12  CRC-16/CCITT-FALSE over bytes 0..11  */
    /* --- the length, between the envelope and CAIRN --- */
    uint32_t payload_len;      /* 14  decoded from 1..4 bytes at 14        */
    /* --- CAIRN --- */
    uint8_t  log2_stride;      /* 18  record size = 1 << this, 4..8        */
    uint8_t  rec_flags;        /* 19  bit 0 = records carry a trailing CRC */
    uint32_t record_count;     /* 20  24-bit on disk, widened              */
    uint16_t max_records;      /* 24  per-bank capacity, 0xFFFF = 65535    */
    uint32_t index_off;        /* 26  absolute offset of the index, 0 none */
    uint32_t record_area_off;  /* 30  MUST be >= header_size, stride-aligned */
    uint32_t table_crc32;      /* 34  CRC-32 over the record area          */
    uint32_t generation;       /* 38  commit counter, matched by journal   */
    uint8_t  uuid[16];         /* 42  format-lineage uuid                  */
    uint8_t  header_size;      /* 58  the envelope, the length, and CAIRN  */
    uint32_t total_len;        /* 59  derived from the buffer, never stored */
} TblHeader;                   /* 63 B decoded; the file's header is 40 + 1..4 */                   /* must be 64 B */
#if defined(__GNUC__) || defined(__clang__)
#pragma pack(pop)
#endif

/* Why `generation` is u32 and not u64: a u64 forces 8-byte alignment on every
 * target, which pushes the struct past 64 bytes and breaks the on-disk
 * contract, or forces memcpy access to the whole struct. 2^32 commits is one
 * commit per minute for eight thousand years; the width was never the problem,
 * the alignment was. If a u64 is genuinely needed it goes where it is naturally
 * aligned and the uuid moves.
 *
 * This struct is NOT written to flash with a cast. tbl_header_parse() decodes
 * field by field from the byte buffer, so the on-disk layout is the
 * specification rather than whatever the compiler chose for this target. */

#define TBL_FLAGS(h)  ((uint32_t)((h)->flags))

uint16_t tbl_crc16(const uint8_t *p, size_t n);
uint16_t tbl_crc16_update(uint16_t crc, const uint8_t *p, size_t n);

int tbl_header_parse(const uint8_t *buf, size_t len, TblHeader *out);

/* The whole addressing scheme. Base is stride-aligned by rule R2, so a record
 * write can go straight to DMA with no bounce buffer. */
static size_t tbl_record_offset(const TblHeader *h, uint32_t i) {
    return (size_t)h->record_area_off + ((size_t)i << h->log2_stride);
}

static uint32_t tbl_stride(const TblHeader *h) { return 1u << h->log2_stride; }

/* **A length has a width, and the width is a field.** `tbl_body_shift` picks the narrowest
 * of 1, 2, 4 or 8 bytes that holds a payload, and `tbl_encode_len` writes it. This exists
 * because the first conformance test built a header by hand, wrote a 305-byte length into one
 * byte, and the reader correctly refused the file -- the test was wrong, not the parser, and
 * a writer that has to remember to pick a width will get it wrong the same way. */
uint8_t tbl_body_shift(uint32_t payload_len);
size_t  tbl_encode_len(uint8_t *dst, uint32_t payload_len, uint8_t shift);
uint16_t tbl_header_crc(const uint8_t *buf, size_t len);

int tbl_read_record(const TblHeader *h, const uint8_t *buf, size_t len,
                    uint32_t i, uint8_t *dst);

int tbl_record_verify(const TblHeader *h, const uint8_t *buf, size_t len, uint32_t i);

#ifdef __cplusplus
}
#endif
#endif /* TBL_H */
