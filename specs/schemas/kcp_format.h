/* kcp_format.h — SPEC-0004 compiled codeplug (.kcp) binary layout, v1.0
 *
 * Deterministic, zero-copy, $2^N$-aligned. Every field is little-endian.
 * A .kcp file is a 64-byte header followed by fixed-size record tables.
 * Record i of a table lives at:  table_off + (i << table_log2)
 * — shift and mask only; no division appears anywhere in the format.
 *
 * License: CC0-1.0 (this file is normative spec content, not code).
 */
#ifndef KCP_FORMAT_H
#define KCP_FORMAT_H

#include <stdint.h>
#include <stddef.h>

#define KCP_MAGIC0 'K'
#define KCP_MAGIC1 'C'
#define KCP_MAGIC2 'P'
#define KCP_MAGIC3 '1'

#define KCP_HDR_SIZE      64u
#define KCP_CHAN_SIZE     64u   /* 1 << 6  */
#define KCP_CHAN_LOG2      6u
#define KCP_ZONE_SIZE     32u   /* 1 << 5  */
#define KCP_ZONE_LOG2      5u
#define KCP_CONTACT_SIZE  32u   /* 1 << 5  */
#define KCP_CONTACT_LOG2   5u

/* band = rx10 (100 kHz units) lower 32; tx10 upper 32 is stored as uint32
 * dekahertz so 0..4294967295 * 100 Hz covers 0..429 GHz without floats.
 * Frequencies are integers on the wire: NO float ever reaches the radio. */

#pragma pack(push, 1)

typedef struct {
    uint8_t  magic[4];        /* "KCP1"                            */
    uint16_t hdr_version;     /* 1                                 */
    uint16_t flags;           /* bit0 = signed                     */
    uint32_t source_version;  /* 0x00010000 = source format 1.0    */
    uint32_t abi_min;         /* minimum kern_call ABI major       */
    uint32_t chan_count;
    uint32_t chan_off;        /* byte offset of channel table      */
    uint32_t zone_count;
    uint32_t zone_off;
    uint32_t contact_count;
    uint32_t contact_off;
    uint32_t payload_crc32c;  /* over everything after this field  */
    uint8_t  signer_id[16];   /* truncated SHA-256 of signer key   */
    uint8_t  reserved[4];
} kcp_header_t;

typedef struct {
    uint8_t  name[16];        /* UTF-8, NUL-padded, never NUL-terminated
                               * beyond 16 — readers must bound-check. */
    uint32_t rx_dhz;          /* dekahertz (10 Hz units)           */
    uint32_t tx_dhz;
    uint8_t  mode;            /* kcp_mode_t                        */
    uint8_t  bandwidth;       /* 0 = narrow, 1 = wide              */
    uint8_t  power_idx;       /* index into radio's power table    */
    uint8_t  flags;           /* bit0 scan, bit1 is_satellite      */
    uint16_t tx_ctcss_dhz;    /* 670 = 67.0 Hz, 0 = none           */
    uint16_t rx_ctcss_dhz;
    uint16_t tx_dcs;          /* 0 = none; bit8 = inverted (N)     */
    uint16_t rx_dcs;
    uint16_t zone_idx;        /* 0xFFFF = unzoned                  */
    uint16_t contact_idx;     /* 0xFFFF = none                     */
    uint8_t  timeslot;        /* 1..2 (DMR)                        */
    uint8_t  colorcode;       /* 0..15 (DMR)                       */
    uint32_t reserved0;       /* MUST be 0                         */
    uint32_t reserved1;       /* MUST be 0                         */
    uint8_t  reserved2[14];   /* MUST be 0 - pads record to exactly 64 B */
} kcp_channel_t;

typedef enum {
    KCP_MODE_FM = 0, KCP_MODE_AM = 1, KCP_MODE_SSB = 2, KCP_MODE_CW = 3,
    KCP_MODE_DMR = 4, KCP_MODE_M17 = 5, KCP_MODE_FREEDV = 6
} kcp_mode_t;

typedef struct {
    uint8_t  name[24];
    uint16_t first_chan;      /* channel table index range          */
    uint16_t chan_count;
    uint32_t reserved0;
} kcp_zone_t;

typedef struct {
    uint8_t  name[24];
    uint32_t dmr_id;          /* 1..16776415                       */
    uint8_t  type;            /* 0 group, 1 private, 2 all         */
    uint8_t  reserved0[3];
} kcp_contact_t;

#pragma pack(pop)

/* --- Compile-time guarantees (the format's real contract) --------------- */
_Static_assert(sizeof(kcp_header_t)  == KCP_HDR_SIZE,     "header must be 64 B");
_Static_assert(sizeof(kcp_channel_t) == KCP_CHAN_SIZE,    "channel must be 64 B");
_Static_assert(sizeof(kcp_zone_t)    == KCP_ZONE_SIZE,    "zone must be 32 B");
_Static_assert(sizeof(kcp_contact_t) == KCP_CONTACT_SIZE, "contact must be 32 B");
/* Powers of two are what make the lookup divisionless. */
_Static_assert((KCP_CHAN_SIZE    & (KCP_CHAN_SIZE - 1))    == 0, "chan table not 2^N");
_Static_assert((KCP_ZONE_SIZE    & (KCP_ZONE_SIZE - 1))    == 0, "zone table not 2^N");
_Static_assert((KCP_CONTACT_SIZE & (KCP_CONTACT_SIZE - 1)) == 0, "contact table not 2^N");

/* Record address — the single expression the whole format rests on. */
static inline uint32_t kcp_record_off(uint32_t table_off, uint32_t log2_rec, uint32_t index) {
    return table_off + (index << log2_rec);
}

#endif /* KCP_FORMAT_H */
