/*
 * RigWire (v2.2) — Minimal Universal Radio Wire Protocol (ANSI C89 Header)
 *
 * Firmware-agnostic, naturally aligned 8-byte WireHeader (0x52 ident),
 * terminator-only COBS framing (or raw datagram framing on packet bearers),
 * streaming trailing CRC-16/CCITT-FALSE, implicit-nonce Ascon-128 AEAD,
 * 16-byte SemanticCap, 16-byte power-of-two RwTableDesc, LZ4 delta table sync,
 * and CH_DEBUG for live BBOX flight-recorder dumps and BHOP slot handoffs.
 *
 * Byte-exact parity with src/kernel/src/wire/header.rs & ops_core.rs.
 */
#ifndef OPEN_RADIO_RIGWIRE_MIN_H
#define OPEN_RADIO_RIGWIRE_MIN_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define RW_IDENT_V2               0x52u /* High nibble 'R'=0x5, version=0x2 */
#define RW_HEADER_SIZE            8u
#define RW_CRC_SIZE               2u
#define RW_AUTH_TAG_SIZE          16u
#define RW_MAX_PAYLOAD_LEN        264u  /* 8 B subheader + 256 B full flash page */

/* Frame flags (matches src/kernel/src/wire/header.rs byte-for-byte) */
#define RW_FLAG_QOS_MASK          0x03u /* 0=Crit, 1=High, 2=Norm, 3=Bulk */
#define RW_FLAG_ENC               (1u << 2) /* Payload encrypted in-place (Ascon-128) */
#define RW_FLAG_AUTH              (1u << 3) /* 16 B Ascon-128 MAC tag appended */
#define RW_FLAG_NO_SEQ            (1u << 4) /* Pipelined / isochronous stream */
#define RW_FLAG_ACK_REQ           (1u << 5) /* Expect matching RW_FLAG_RESP */
#define RW_FLAG_ERR               (1u << 6) /* Error response: payload[0] = status */
#define RW_FLAG_RESP              (1u << 7) /* Reply frame matching request seq */

/* Core Channels (0x00..0x0F reserved; 0x10..0xEF dynamic nodes; 0xFF debug) */
#define RW_CH_CORE                0x00u
#define RW_CH_CONTROL             0x01u
#define RW_CH_EVENTS              0x02u
#define RW_CH_DATA                0x03u
#define RW_CH_DEBUG               0x04u /* BBOX crash fetch, BHOP handoff, mem peek */

/* CH_CORE opcodes (matches src/kernel/src/wire/ops_core.rs byte-for-byte) */
#define RW_OP_CORE_HELLO          0x01u
#define RW_OP_CORE_PING           0x02u
#define RW_OP_CORE_TIME_SYNC      0x03u
#define RW_OP_CORE_AUTH           0x04u
#define RW_OP_CORE_LEASE          0x05u
#define RW_OP_CORE_PORT_CTRL      0x06u
#define RW_OP_CORE_RUNLEVEL       0x07u
#define RW_OP_CORE_GET_TIME       0x08u
#define RW_OP_CORE_CAPS           0x09u
#define RW_OP_CORE_TABLES         0x0Au
#define RW_OP_CORE_BAUD           0x0Bu /* Atomic baud switch + 250ms auto-rollback */

/* CH_CONTROL opcodes */
#define RW_OP_HANDLE_GET          0x01u
#define RW_OP_HANDLE_SET          0x02u
#define RW_OP_HANDLE_INVOKE       0x03u
#define RW_OP_HANDLE_STREAM       0x04u

/* CH_CONTROL domains */
#define RW_DOMAIN_SYSTEM          0x00u
#define RW_DOMAIN_RADIO           0x01u
#define RW_DOMAIN_UI              0x02u
#define RW_DOMAIN_INPUT           0x03u
#define RW_DOMAIN_CONFIG          0x04u
#define RW_DOMAIN_APP             0x05u
#define RW_DOMAIN_STORAGE         0x06u

/* CH_DATA opcodes (File transfers + Tier-2 CPX sparse/LZ4 delta sync) */
#define RW_OP_TRANSFER_OPEN       0x01u
#define RW_OP_TRANSFER_CHUNK      0x02u
#define RW_OP_TRANSFER_CLOSE      0x03u
#define RW_OP_TRANSFER_ABORT      0x04u
#define RW_OP_TRANSFER_STAT       0x05u
#define RW_OP_TRANSFER_LIST       0x06u
#define RW_OP_TRANSFER_REMOVE     0x07u
#define RW_OP_TRANSFER_SECTOR_HASH 0x08u
#define RW_OP_TABLE_USED          0x09u /* Occupancy bitmap (skip empty slots) */
#define RW_OP_TABLE_SUMS          0x0Au /* Per-page IEEE CRC-32 + blank-page mask */
#define RW_OP_TABLE_BATCH_RD      0x0Bu /* Batched multi-record read (optional LZ4) */
#define RW_OP_TABLE_BATCH_WR      0x0Cu /* Batched multi-record write (optional LZ4) */

/* CH_DEBUG opcodes */
#define RW_OP_DBG_CRASH_GET       0x01u /* Fetch 256 B BboxRecord / .bbox */
#define RW_OP_DBG_CRASH_CLEAR     0x02u
#define RW_OP_DBG_MEM_PEEK        0x03u
#define RW_OP_DBG_BHOP_HANDOFF    0x04u /* Trigger BHOP slot / DFU / Recovery reboot */

/* TableDesc flags */
#define RW_TBL_WRITABLE           (1u << 0)
#define RW_TBL_HASHABLE           (1u << 1)
#define RW_TBL_LZ4_CAPABLE        (1u << 2)
#define RW_TBL_SORTED             (1u << 3)

/* Canonical abi::Status codes */
#define RW_STATUS_OK              0x00u
#define RW_STATUS_INVALID_ARG     0x01u
#define RW_STATUS_BAD_LENGTH      0x02u
#define RW_STATUS_UNSUPPORTED     0x03u
#define RW_STATUS_PERMISSION      0x04u
#define RW_STATUS_NOT_FOUND       0x05u
#define RW_STATUS_BUSY            0x06u
#define RW_STATUS_NO_SPACE        0x07u
#define RW_STATUS_IO_ERROR        0x08u
#define RW_STATUS_CORRUPT_DATA    0x09u
#define RW_STATUS_BAD_SESSION     0x0Au
#define RW_STATUS_SAFETY_BLOCKED  0x0Bu
#define RW_STATUS_INCOMPAT_ABI    0x0Cu
#define RW_STATUS_LOW_POWER       0x0Du

/* Naturally-aligned 8-Byte WireHeader (2^3 B; trailing [Tag16] + CRC16 follow payload) */
typedef struct {
    uint8_t  ident_ver; /* MUST be RW_IDENT_V2 (0x52) */
    uint8_t  flags;     /* RW_FLAG_* */
    uint8_t  channel;   /* RW_CH_* */
    uint8_t  op;        /* Channel-specific opcode */
    uint16_t seq;       /* LE 16-bit correlation / sliding-window sequence */
    uint16_t len;       /* LE payload byte length (0..rx_mtu) */
} RwWireHeader;

/* 4-Byte Universal ResourceHandle (2^2 B) */
typedef struct {
    uint8_t  domain;
    uint8_t  instance;
    uint16_t facet;
} RwResourceHandle;

/* 16-Byte Semantic Capability Descriptor (2^4 B, CORE::CAPS) */
typedef struct {
    uint8_t  domain[4];
    uint8_t  driver_tag[4];
    uint8_t  instance;
    uint8_t  cap_rev;
    uint16_t bound_object;
    uint32_t flags;
} RwSemanticCap;

/* 16-Byte Power-of-Two Table Discovery Descriptor (2^4 B, CORE::TABLES) */
typedef struct {
    uint8_t  table_fourcc[4]; /* "CHAN", "PROF", "CONT", "ZONE", "LIST", "GEO ", ... */
    uint16_t record_stride;   /* Exact 2^N: 16, 32, or 64 */
    uint16_t record_count;    /* Live populated records */
    uint16_t max_records;     /* Capacity */
    uint16_t schema_version;  /* 0x0100 (CPX v1.0) */
    uint8_t  flags;           /* RW_TBL_* */
    uint8_t  tier;            /* Conformance tier (0..3) */
    uint16_t summary_crc16;   /* Fast 1-packet change detection hint */
} RwTableDesc;

typedef char rw_chk_hdr[sizeof(RwWireHeader) == 8 ? 1 : -1];
typedef char rw_chk_handle[sizeof(RwResourceHandle) == 4 ? 1 : -1];
typedef char rw_chk_cap[sizeof(RwSemanticCap) == 16 ? 1 : -1];
typedef char rw_chk_table[sizeof(RwTableDesc) == 16 ? 1 : -1];

/* CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF, check("123456789") == 0x29B1) */
static uint16_t rw_crc16_ccitt(const uint8_t *data, size_t len) {
    uint16_t crc = 0xFFFFu;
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

/* Terminator-only COBS encode (appends trailing 0x00 delimiter). Returns encoded length or 0. */
static size_t rw_cobs_encode(const uint8_t *src, size_t len, uint8_t *dst, size_t dst_cap) {
    size_t read_idx = 0u;
    size_t write_idx = 1u;
    size_t code_idx = 0u;
    uint8_t code = 1u;
    if (dst_cap < 2u) return 0u;
    while (read_idx < len) {
        if (src[read_idx] == 0u) {
            dst[code_idx] = code;
            code = 1u;
            code_idx = write_idx++;
            if (write_idx >= dst_cap) return 0u;
        } else {
            if (write_idx >= dst_cap) return 0u;
            dst[write_idx++] = src[read_idx];
            code++;
            if (code == 0xFFu) {
                dst[code_idx] = code;
                code = 1u;
                code_idx = write_idx++;
                if (write_idx >= dst_cap) return 0u;
            }
        }
        read_idx++;
    }
    dst[code_idx] = code;
    if (write_idx >= dst_cap) return 0u;
    dst[write_idx++] = 0u;
    return write_idx;
}

/* COBS decode (excludes trailing 0x00). Returns decoded length or 0 on malformed frame. */
static size_t rw_cobs_decode(const uint8_t *src, size_t len, uint8_t *dst, size_t dst_cap) {
    size_t read_idx = 0u;
    size_t write_idx = 0u;
    while (read_idx < len) {
        uint8_t code = src[read_idx++];
        uint8_t i;
        if (code == 0u) return 0u;
        for (i = 1u; i < code; i++) {
            if (read_idx >= len || write_idx >= dst_cap) return 0u;
            dst[write_idx++] = src[read_idx++];
        }
        if (code < 0xFFu && read_idx < len) {
            if (write_idx >= dst_cap) return 0u;
            dst[write_idx++] = 0u;
        }
    }
    return write_idx;
}

#ifdef __cplusplus
}
#endif
#endif /* OPEN_RADIO_RIGWIRE_MIN_H */
