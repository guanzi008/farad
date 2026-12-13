/*
 * CPX — Codeplug Exchange (v1.0) — Standalone ANSI C89 Reference Header
 *
 * License: CC0-1.0 / MIT-0 (Public Domain Dedication — zero license friction for
 *          GPL, MIT, BSD, Apache, PolyForm, and commercial radio firmwares).
 *
 * The "GPX of Radio": a protocol-agnostic, zero-malloc, zero-float, 32-bit-clean,
 * power-of-two radio configuration and runtime exchange format (.cpx / "CPX1").
 *
 * Core Architecture (OSI Layer-1 / Layer-2 Separation):
 *   1. CpxChannel (64 B, "CHAN"): Pure Layer-1 RF carrier + open 4-byte phy_tag
 *      FourCC + reusable profile_ref -> CpxProfile + tx_target ("CONT") +
 *      rx_filter ("LIST") + 8 B inline CpxAccess (standalone analog = 0 extra reads).
 *   2. CpxProfile (64 B, "PROF"): Reusable 48 B Layer-2 Modem & Protocol Profile
 *      (first-class structs for Analog DSP, DMR T2/T3/SFR, M17, P25 P1/P2, NXDN,
 *       D-STAR, AX.25/APRS/FX.25/IL2P, LoRa/RNode/Meshtastic, FreeDV/FT8/WSPR,
 *       plus any future FourCC without schema bumps).
 *   3. CpxSectionEntry (16 B): O(1) random-access bundle directory in .cpx files
 *      with Critical/Optional bits, per-section LZ4, and unknown-section preservation.
 *   4. CpxIdentity (64 B, "IDEN"): Strictly separated operator identity (callsign,
 *      DMR/P25/NXDN IDs, grid) so shared community codeplugs never clobber own ID.
 *
 * O(1) Bit-Shift Seek Invariant:
 *   byte_offset(i) = 16u + ((uint32_t)(i) << stride_shift)
 */
#ifndef OPEN_RADIO_CPX_H
#define OPEN_RADIO_CPX_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Canonical Big-Endian FourCC Table & Section Identifiers */
#define CPX_ID_MANIFEST    0x43505831u /* "CPX1" (64 B manifest / .cpx bundle header) */
#define CPX_ID_CHANNELS    0x4348414Eu /* "CHAN" (stride = 64 B, shift = 6) */
#define CPX_ID_PROFILES    0x50524F46u /* "PROF" (stride = 64 B, shift = 6) */
#define CPX_ID_CONTACTS    0x434F4E54u /* "CONT" (stride = 32 B, shift = 5) */
#define CPX_ID_ZONES       0x5A4F4E45u /* "ZONE" (stride = 32 B, shift = 5) */
#define CPX_ID_LISTS       0x4C495354u /* "LIST" (stride = 64 B, shift = 6) */
#define CPX_ID_BANDPLAN    0x424E4450u /* "BNDP" (stride = 32 B, shift = 5) */
#define CPX_ID_RANGES      0x52465343u /* "RFSC" (stride = 32 B, shift = 5) */
#define CPX_ID_HITS        0x48495453u /* "HITS" (stride = 32 B, shift = 5) */
#define CPX_ID_FM_STATION  0x464D4243u /* "FMBC" (stride = 16 B, shift = 4) */
#define CPX_ID_GEO         0x47454F20u /* "GEO " (stride = 16 B, shift = 4) */
#define CPX_ID_IDENTITY    0x4944454Eu /* "IDEN" (stride = 64 B, shift = 6) */
#define CPX_ID_KEYS        0x4B455953u /* "KEYS" (stride = 64 B, shift = 6) */
#define CPX_ID_EXT         0x58524543u /* "XREC" (stride = 64 B, shift = 6) */
#define CPX_ID_META        0x4D455441u /* "META" (Optional UTF-8 JSON provenance blob) */
#define CPX_ID_VFO         0x56464F20u /* "VFO " (32 B header + N * 64 B slots) */

#define CPX_VERSION_1_0    0x0100u
#define CPX_NONE_U16       0xFFFFu
#define CPX_NONE_U8        0xFFu

/* Open PHY / Protocol FourCCs (non-exhaustive — any 4-byte ASCII FourCC is valid!) */
#define CPX_PHY_FM         0x464D2020u /* "FM  " */
#define CPX_PHY_AM         0x414D2020u /* "AM  " */
#define CPX_PHY_USB        0x55534220u /* "USB " */
#define CPX_PHY_LSB        0x4C534220u /* "LSB " */
#define CPX_PHY_CW         0x43572020u /* "CW  " */
#define CPX_PHY_WFM        0x57464D20u /* "WFM " */
#define CPX_PHY_AX25       0x41583235u /* "AX25" (AFSK1200 / FSK9600 / APRS) */
#define CPX_PHY_FX25       0x46583235u /* "FX25" (AX.25 + Reed-Solomon FEC) */
#define CPX_PHY_IL2P       0x494C3250u /* "IL2P" (Improved Layer 2 Protocol) */
#define CPX_PHY_LORA       0x4C4F5241u /* "LORA" (CSS / Meshtastic / RNode / MeshCore) */
#define CPX_PHY_DMR        0x444D5220u /* "DMR " (Tier II / III / SFR) */
#define CPX_PHY_M17        0x4D313720u /* "M17 " (4FSK Voice / Packet) */
#define CPX_PHY_P25        0x50323520u /* "P25 " (Phase 1 / 2 Conv & Trunked) */
#define CPX_PHY_NXDN       0x4E58444Eu /* "NXDN" (4800 / 9600 Conv & Trunked) */
#define CPX_PHY_DSTAR      0x44535452u /* "DSTR" (GMSK D-STAR) */
#define CPX_PHY_YSF        0x59534620u /* "YSF " (C4FM System Fusion) */
#define CPX_PHY_TETRA      0x54455441u /* "TETA" (TETRA DMO/TMO) */
#define CPX_PHY_FREEDV     0x46445620u /* "FDV " (FreeDV 700D/1600/RADE) */
#define CPX_PHY_FT8        0x46543820u /* "FT8 " (FT8 / FT4 / JS8Call) */
#define CPX_PHY_WSPR       0x57535052u /* "WSPR" */
#define CPX_PHY_POCSAG     0x504F4353u /* "POCS" */
#define CPX_PHY_ACARS      0x41434152u /* "ACAR" */
#define CPX_PHY_RAW        0x52415720u /* "RAW " (Discriminator / Raw IQ) */

/* Table header flags */
#define CPX_HDR_SORTED     (1u << 0)
#define CPX_HDR_READ_ONLY  (1u << 1)
#define CPX_HDR_HAS_EXT    (1u << 2)
#define CPX_HDR_DIRTY      (1u << 3)
#define CPX_HDR_FREQ_X10   (1u << 4) /* Frequency fields scaled x10 Hz (up to 42.9 GHz) */
#define CPX_HDR_LZ4_WIRE   (1u << 5) /* Payload LZ4-compressed */

/* Bundle section directory flags (CpxSectionEntry.flags) */
#define CPX_SEC_CRITICAL   (1u << 0) /* Abort if reader does not understand FourCC */
#define CPX_SEC_LZ4        (1u << 1) /* Section body is LZ4-compressed */
#define CPX_SEC_SENSITIVE  (1u << 2) /* Contains private keys/identity (strip on public share) */
#define CPX_SEC_BLOB       (1u << 3) /* Variable-length non-table blob (e.g. "META" JSON) */

/* Channel flags */
#define CPX_CH_RX_ONLY     (1u << 0)
#define CPX_CH_SCAN_SKIP   (1u << 1)
#define CPX_CH_REVERSE     (1u << 2)
#define CPX_CH_DIRECT      (1u << 3) /* Analog talkaround / DMR DMO / TETRA DMO */
#define CPX_CH_PRIORITY_1  (1u << 4)
#define CPX_CH_PRIORITY_2  (1u << 5)
#define CPX_CH_VOX         (1u << 6)
#define CPX_CH_HIDDEN      (1u << 7)
#define CPX_CH_HAS_GEO     (1u << 8)
#define CPX_CH_HAS_EXT     (1u << 9)
#define CPX_CH_FREQ_X10    (1u << 10)
#define CPX_CH_NO_BEEP     (1u << 11)
#define CPX_CH_NO_ECO      (1u << 12)
#define CPX_CH_ROAM        (1u << 13)
#define CPX_CH_SPLIT       (1u << 14)
#define CPX_CH_LOCKED      (1u << 15)

/* Power encoding: 0 = Global Default, 1..32767 = mW, 0x8000|W = Watts (1..32767 W) */
#define CPX_PWR_GLOBAL     0x0000u
#define CPX_PWR_WATTS_FLAG 0x8000u
#define CPX_PWR_MW(mw)     ((uint16_t)((mw) & 0x7FFFu))
#define CPX_PWR_W(w)       ((uint16_t)(CPX_PWR_WATTS_FLAG | ((w) & 0x7FFFu)))

/* Subaudible tone encoding: 0=None, 1..3000=CTCSS 0.1Hz, 0x8000|oct=DCS-N, 0xC000|oct=DCS-I */
#define CPX_TONE_NONE      0x0000u
#define CPX_TONE_DCS_FLAG  0x8000u
#define CPX_TONE_DCS_INV   0x4000u

/* List block kinds (CpxListBlock.kind) */
#define CPX_LIST_ZONE_CH   0u
#define CPX_LIST_SCAN      1u
#define CPX_LIST_RX_FILTER 2u /* DMR/P25 RX Group, POCSAG Capcodes, Mesh Topics */
#define CPX_LIST_ROAM_ZONE 3u
#define CPX_LIST_ZONE_CH_B 4u
#define CPX_LIST_SKIP_REF  5u

/* 1. 16-Byte Table File Header (2^4 B) */
typedef struct {
    uint32_t ident;
    uint16_t version;
    uint16_t record_count;
    uint16_t max_records;
    uint16_t record_stride;
    uint8_t  active_bank;
    uint8_t  flags;
    uint16_t crc16;
} CpxHeader;

/* 2. 64-Byte Codeplug Manifest & Single-File .cpx Bundle Header (2^6 B) */
typedef struct {
    uint32_t ident;          /* CPX_ID_MANIFEST ("CPX1") */
    uint16_t version;        /* CPX_VERSION_1_0 (0x0100) */
    uint16_t flags;          /* b0:HasDirectory (always 1 in .cpx bundles) */
    uint16_t channel_count;
    uint16_t profile_count;
    uint16_t contact_count;
    uint16_t zone_count;
    uint16_t list_count;
    uint16_t schema_caps;    /* Bitmask of present tables */
    uint32_t channels_crc32;
    uint32_t profiles_crc32;
    uint32_t contacts_crc32;
    uint32_t zones_crc32;
    uint32_t modified_utc;
    uint8_t  label[16];      /* UTF-8 NUL-padded codeplug label */
    uint8_t  region_tag[4];  /* e.g. "IARU", "FCC ", "CE  " */
    uint16_t section_count;  /* Number of 16 B CpxSectionEntry items at offset 0x40 */
    uint16_t header_crc16;   /* CRC-16/CCITT-FALSE over [0..62) */
} CpxManifest;

/* 3. 16-Byte O(1) Bundle Section Directory Entry (2^4 B, offset 64 + (i << 4)) */
typedef struct {
    uint32_t fourcc;         /* Table or blob FourCC ("CHAN","PROF","META",...) */
    uint32_t offset;         /* 16-byte aligned byte offset from start of .cpx file */
    uint32_t stored_len;     /* Exact stored byte length (enables O(1) skip of unknown sections) */
    uint16_t flags;          /* CPX_SEC_* */
    uint16_t crc16;          /* CRC-16/CCITT-FALSE over stored section bytes */
} CpxSectionEntry;

/* 4. 8-Byte Inline Per-Channel Signaling/Access Overlay (inside CpxChannel) */
typedef struct {
    uint16_t rx_code;        /* Analog: rx_subaudible | DMR/P25/NXDN/M17/YSF: rx CC/NAC/RAN/CAN/DG | Packet: net_id */
    uint16_t tx_code;        /* Analog: tx_subaudible | Digital: tx CC/NAC/RAN/CAN/DG | Packet: port/ssid */
    uint8_t  p0;             /* Analog: squelch (0=Global,1=Open,2..11=1..10) | DMR: TS(1/2) | Packet: snr_gate */
    uint8_t  p1;             /* Admit/BCLO/flags */
    uint8_t  p2;             /* Analog: audio_ctl (compand/ste/end_tone) | Digital: crypto_key_ref (0=clear) */
    uint8_t  p3;             /* Analog: bfo_25hz (int8) | Digital/Packet: tot_15s (0=global,255=off) */
} CpxAccess;

/* 5. 64-Byte Protocol-Agnostic Layer-1 RF Channel Record ("CHAN", 2^6 B) */
typedef struct {
    uint32_t  rx_freq;       /* Hz (or 10 Hz if CPX_CH_FREQ_X10); 0=empty */
    uint32_t  tx_freq;       /* Hz (or 10 Hz); 0=simplex */
    uint32_t  phy_tag;       /* Open FourCC: "FM  ","AX25","LORA","DMR ","M17 ","FT8 ",... */
    uint16_t  step_x10;      /* 10 Hz units; 0=default, 833=8.333 kHz */
    uint16_t  bw_50hz;       /* 50 Hz units; 0=profile default, 250=12.5 kHz, 500=25 kHz */
    uint16_t  power_spec;    /* 0=Global, 1..32767=mW, 0x8000|W=Watts */
    uint16_t  primary_zone;  /* 0..65534, 0xFFFF=unzoned */
    uint16_t  uid;           /* Stable UID (1..65534) for GEO/LIST/XREC foreign keys */
    uint16_t  flags;         /* CPX_CH_* */
    uint16_t  profile_ref;   /* Reusable CpxProfile index (0xFFFF=standalone analog/default) */
    uint16_t  tx_target;     /* Default TX contact/talkgroup/path in CONT (0xFFFF=none) */
    uint16_t  rx_filter;     /* RX group/topic/capcode list in LIST (0xFFFF=none) */
    uint16_t  ext_ref;       /* Optional XREC index (0xFFFF=none) */
    CpxAccess access;        /* 8 B inline per-channel access/tone/slot/crypto overlay */
    uint8_t   name[22];      /* UTF-8 NUL-padded channel label */
    uint16_t  record_crc;    /* CRC-16/CCITT-FALSE over [0..62) */
} CpxChannel;

/* 6. First-Class 48-Byte Layer-2 Modem & Protocol Profile Payloads (inside CpxProfile) */

/* 6a. "FM  " / "AM  " / "SSB " / "CW  " — Analog Audio DSP & Signaling Profile (48 B) */
typedef struct {
    uint16_t aprs_profile;   /* Linked AX25/FX25 profile for FM APRS (0xFFFF=none) */
    uint16_t dtmf_ptt_id;    /* Linked CONT ToneSeq for PTT ID (0xFFFF=none) */
    uint8_t  compand;        /* 0=Global, 1=Off, 2=TX, 3=RX, 4=Both */
    uint8_t  scram_mode;     /* 0=Off, 1..10=Fixed Inv, 11=XTEA-HOP */
    uint8_t  scram_param;
    uint8_t  ste_mode;       /* 0=Global, 1=Off, 2=55Hz, 3=120deg, 4=180deg */
    uint8_t  end_tone;       /* 0=Global, 1=Off, 2=Beep, 3=Quindar, 4=MDC1200, 5=Chirp */
    uint8_t  mic_gain;       /* 0=Global, 1..10 */
    uint8_t  agc_mode;       /* 0=Auto, 1=AM-Fix, 2=Fast, 3=Slow, 4=Manual */
    uint8_t  tot_15s;        /* 0=Global, 1..254=15s units, 255=Off */
    uint16_t if_bw_hz;       /* Exact SSB/CW IF filter width in Hz (e.g. 500, 2400, 2700) */
    uint16_t cw_pitch_hz;    /* CW sidetone/BFO pitch (e.g. 600, 700 Hz) */
    uint8_t  flags;          /* b0:ToneBurst1750, b1:PreEmphOff, b2:DeEmphOff, b3:NoSquelchTail */
    uint8_t  reserved[31];
} CpxProfAnalog;

/* 6b. "DMR " — DMR Tier II / Tier III / SFR Profile (48 B) */
typedef struct {
    uint32_t own_dmr_id;     /* Per-profile own Radio ID (0=use IDEN global DMR ID) */
    uint16_t roam_list;      /* LIST block for Roaming Zone (0xFFFF=none) */
    uint16_t aprs_profile;   /* DMR GPS/APRS profile (0xFFFF=none) */
    uint16_t trunk_sites;    /* LIST block for Tier III control/site channels (0xFFFF=Conv) */
    uint16_t t3_net_id;      /* Tier III Network ID */
    uint8_t  dmr_flags;      /* b0..1:Admit(Always/Free/CC), b2..3:AliasTx(Off/Txt/GPS), b4:BadCrc, b5:Tier3, b6:SFR */
    uint8_t  sfr_ctl;        /* SFR role / hang time / outbound CC */
    uint8_t  crypto_key;     /* Default KEYS index (0=clear) */
    uint8_t  tot_15s;
    uint8_t  alias_text[16]; /* Talker Alias text override */
    uint8_t  reserved[16];
} CpxProfDmr;

/* 6c. "M17 " — M17 Digital Voice & Packet Profile (48 B) */
typedef struct {
    uint8_t  m17_mode;       /* 1=Voice, 2=Data, 3=Voice+Data */
    uint8_t  encr_mode;      /* 0=None, 1=Scrambler, 2=AES-256 */
    uint8_t  flags;          /* b0:GpsMeta, b1:CanRxFilter, b2:SignedLich */
    uint8_t  crypto_key;     /* KEYS index (0=clear) */
    uint8_t  tot_15s;
    uint8_t  rsvd;
    uint8_t  reflector[10];  /* Default destination / reflector e.g. "M17-M17 C" */
    uint8_t  meta_text[32];  /* M17 LSF meta text (up to 32 B; 52 B via XREC) */
} CpxProfM17;

/* 6d. "P25 " — P25 Phase 1 / Phase 2 Conv & Trunked Profile (48 B) */
typedef struct {
    uint32_t own_unit_id;    /* 24-bit P25 Unit ID (0=use IDEN global) */
    uint32_t wacn;           /* 20-bit WACN (0=Conv) */
    uint16_t sys_id;         /* 12-bit SysID */
    uint16_t site_list;      /* LIST block of control/site channels (0xFFFF=Conv) */
    uint16_t plan_ext_ref;   /* XREC chain of Channel Identifier Plan rows (0xFFFF=none) */
    uint8_t  rfss;
    uint8_t  site;
    uint8_t  p25_flags;      /* b0..1:Sql(Norm/Sel/NAC), b2:TDMA_P2, b3:Trunk, b4:SkipEncr, b5:NoReg */
    uint8_t  crypto_key;
    uint8_t  tot_15s;
    uint8_t  roam_dbm_neg;   /* Roaming threshold magnitude (-dBm) */
    uint8_t  reserved[28];
} CpxProfP25;

/* 6e. "NXDN" — NXDN 4800 / 9600 Conv & Trunked Profile (48 B) */
typedef struct {
    uint16_t own_unit_id;    /* 16-bit NXDN Unit ID (0=use IDEN global) */
    uint16_t site_list;      /* Trunked site list (0xFFFF=Conv) */
    uint8_t  nxdn_flags;     /* b0:Rate9600, b1..2:Sql(RAN/Sel), b3..4:Cipher(Clear/Scram/DES/AES), b5:Trunk */
    uint8_t  crypto_key;
    uint8_t  tot_15s;
    uint8_t  reserved[41];
} CpxProfNxdn;

/* 6f. "DSTR" — D-STAR Digital Voice & GPS-A Profile (48 B) */
typedef struct {
    uint8_t  ur_call[8];     /* Default UR callsign e.g. "CQCQCQ  " */
    uint8_t  rpt1_call[8];   /* Repeater 1 callsign */
    uint8_t  rpt2_call[8];   /* Repeater 2 gateway callsign */
    uint8_t  my_call[8];     /* Optional MyCall override (empty=use IDEN) */
    uint8_t  dv_code;        /* 0..99 */
    uint8_t  dstar_flags;    /* b0:GpsA, b1:AutoReply, b2:Emr */
    uint8_t  tot_15s;
    uint8_t  reserved[13];
} CpxProfDstar;

/* 6g. "AX25" / "FX25" / "IL2P" — Packet, APRS & KISS Modem Profile (48 B) */
typedef struct {
    uint16_t baud_rate;      /* 300, 1200, 2400, 4800, 9600, 19200 */
    uint16_t mark_hz;        /* AFSK mark tone (1200 Hz; 0 for baseband FSK) */
    uint16_t space_hz;       /* AFSK space tone (2200 Hz) */
    uint16_t beacon_sec;     /* Auto-beacon interval (0=manual) */
    uint8_t  txdelay_10ms;
    uint8_t  txtail_10ms;
    uint8_t  persistence;    /* CSMA p-persistence (0..255) */
    uint8_t  slottime_10ms;
    uint8_t  fec_mode;       /* 0=AX25, 1=FX25-16, 2=FX25-32, 3=FX25-64, 4=IL2P */
    uint8_t  flags;          /* b0:FullDuplex, b1:DigiEn, b2:SmartBeacon, b3:MicE, b4:KissBridge */
    uint8_t  src_ssid;       /* 0..15 */
    uint8_t  symbol[2];      /* APRS symbol table + code (e.g. "/[") */
    uint8_t  ambiguity;      /* 0..4 position ambiguity digits */
    uint8_t  path[18];       /* Compact digi path e.g. "WIDE1-1,WIDE2-1" */
    uint8_t  comment[12];
} CpxProfPacket;

/* 6h. "LORA" — CSS / Meshtastic / Reticulum RNode / MeshCore Profile (48 B) */
typedef struct {
    uint32_t bw_hz;          /* Exact bandwidth in Hz (62500, 125000, 250000, 500000) */
    uint16_t preamble_syms;
    uint16_t sync_word;      /* 0x12 private, 0x34 LoRaWAN, 0x2B Meshtastic */
    uint8_t  sf;             /* Spreading factor 5..12 */
    uint8_t  cr_denom;       /* Coding rate denominator 5..8 (4/5 .. 4/8) */
    uint8_t  flags;          /* b0:ImplicitHdr, b1:CrcOn, b2:InvertIQ, b3:LDRO, b4:CadCsma */
    uint8_t  hop_limit;      /* Mesh max hops (0..7) */
    uint8_t  net_stack;      /* 0=Raw, 1=Reticulum/RNode, 2=Meshtastic, 3=MeshCore, 4=APRS-LoRa */
    uint8_t  key_ref;        /* 0=Clear, 1..255=KEYS index */
    uint8_t  channel_slot;
    uint8_t  rsvd;
    uint8_t  net_name[16];
    uint8_t  extra[16];
} CpxProfLora;

/* 6i. "FDV " / "FT8 " / "WSPR" — HF Digital & Weak-Signal Profile (48 B) */
typedef struct {
    uint16_t audio_off_hz;   /* Baseband audio offset (e.g. 1500 Hz) */
    uint16_t frame_ms;       /* Slot period ms (FT8=15000, FT4=7500, WSPR=120000) */
    uint16_t tone_hz_x100;   /* Tone spacing in 0.01 Hz (FT8=625, WSPR=146) */
    uint8_t  submode;        /* FreeDV 700D/700E/1600/RADE; JS8 Normal/Fast/Turbo */
    uint8_t  flags;          /* b0:EvenSlot, b1:OddSlot, b2:AutoSeq, b3:SyncGpsPps */
    uint8_t  grid[8];        /* Maidenhead locator e.g. "JN45nm" */
    uint8_t  callsign[12];
    uint8_t  extra[20];
} CpxProfHfDig;

/* 7. 64-Byte Reusable Layer-2 Modem / Protocol Profile Record ("PROF", 2^6 B) */
typedef struct {
    uint32_t phy_tag;        /* Matches CpxChannel.phy_tag */
    uint16_t profile_id;     /* Referenced by CpxChannel.profile_ref */
    uint16_t flags;          /* b0:Valid, b1:ReadOnly, b2:SystemDefault */
    union {
        CpxProfAnalog analog;
        CpxProfDmr    dmr;
        CpxProfM17    m17;
        CpxProfP25    p25;
        CpxProfNxdn   nxdn;
        CpxProfDstar  dstar;
        CpxProfPacket packet;
        CpxProfLora   lora;
        CpxProfHfDig  hf_dig;
        uint8_t       raw[48];
    } cfg;                   /* 48 B naturally 4-byte aligned at offset 0x08 */
    uint8_t  name[6];        /* Short profile tag (e.g. "APRS12", "LORA-L", "BM-DMR") */
    uint16_t record_crc;     /* CRC-16/CCITT-FALSE over [0..62) */
} CpxProfile;

/* 8. 64-Byte Separated Operator Identity Record ("IDEN", 2^6 B)
 *
 * Omitted from shared community codeplugs so loading a club/RepeaterBook .cpx
 * NEVER overwrites the operator's personal callsign, DMR/P25/NXDN ID, or grid! */
typedef struct {
    uint32_t dmr_id;         /* 24-bit DMR Radio ID (0=unset) */
    uint32_t p25_id;         /* 24-bit P25 Unit ID (0=unset) */
    uint16_t nxdn_id;        /* 16-bit NXDN Unit ID (0=unset) */
    uint8_t  aprs_ssid;      /* 0..15 */
    uint8_t  m17_can;        /* Default M17 CAN (0..15) */
    uint8_t  callsign[12];   /* Primary callsign (UTF-8 NUL-padded) */
    uint8_t  grid[8];        /* Home Maidenhead locator e.g. "JN45nm" */
    uint8_t  owner_name[24]; /* Display / intro banner name */
    uint8_t  country_iso[2]; /* ISO-3166-1 alpha-2 e.g. "IT", "US", "DE" */
    uint8_t  itu_region;     /* 1, 2, or 3 */
    uint8_t  flags;          /* b0:Valid, b1:ActiveProfile */
    uint16_t reserved;
    uint16_t record_crc;     /* CRC-16/CCITT-FALSE over [0..62) */
} CpxIdentity;

/* 9. 32-Byte Universal Contact / Talkgroup / Capcode / Topic Record ("CONT", 2^5 B) */
typedef struct {
    uint8_t  id[8];          /* Numeric/ASCII/MAC48/EUI64/Base40/TopicHash/ToneSeq/POCSAG21 */
    uint16_t parent_group;
    uint16_t flags;
    uint8_t  kind;           /* 0=Endpoint, 1=Group, 2=Topic, 3=Relay, 4=Service, 5=AllCall */
    uint8_t  scheme;         /* 0=None,1=Num,2=Ascii,3=Mac48,4=Eui64,5=Base40,6=Hash,7=Tone,8=Pocsag */
    uint8_t  transport;
    uint8_t  routing_policy;
    int8_t   last_rssi_dbm;
    uint8_t  link_metric;
    uint8_t  name[12];
    uint16_t record_crc;
} CpxContact;

/* 10. 32-Byte Zone Record ("ZONE", 2^5 B — up to 65,535 zones) */
typedef struct {
    uint16_t zone_id;
    uint16_t flags;          /* b0:Occupied, b1:ScanInc, b2:Fav, b3:TxInh, b4:Lock, b5:DualWatch, b6:ByDist */
    uint16_t home_uid;
    uint16_t pri1_uid;
    uint16_t pri2_uid;
    uint16_t list_head;
    uint8_t  resume_mode;
    uint8_t  dwell_100ms;
    uint8_t  name[16];
    uint16_t record_crc;
} CpxZone;

/* 11. 64-Byte Unified Chained Membership List Block ("LIST", 2^6 B) */
typedef struct {
    uint16_t list_id;
    uint8_t  kind;           /* CPX_LIST_* */
    uint8_t  count;          /* 0..27 valid entries */
    uint16_t next_block;     /* Chained continuation block (0xFFFF=end) */
    uint16_t aux_ref;
    uint16_t items[27];
    uint16_t record_crc;
} CpxListBlock;

/* 12. 32-Byte Regulatory Bandplan & Band-Stacking Record ("BNDP", 2^5 B) */
typedef struct {
    uint32_t start_freq_hz;
    uint32_t end_freq_hz;
    uint32_t last_freq_hz;
    int16_t  repeater_offset_khz;
    uint16_t max_power_spec;
    uint16_t default_step_x10;
    uint16_t flags;
    uint8_t  default_modulation;
    uint8_t  default_bandwidth;
    uint8_t  calib_band_index;
    uint8_t  max_pa_bias;
    uint8_t  name[6];
    uint16_t record_crc;
} CpxBandPlan;

/* 13. 32-Byte Frequency Range Scan Preset ("RFSC", 2^5 B) */
typedef struct {
    uint32_t start_freq_hz;
    uint32_t end_freq_hz;
    uint16_t step_x10;
    uint16_t skip_list_head;
    uint8_t  modulation;
    uint8_t  bw_50hz_div2;
    uint8_t  resume_mode;
    uint8_t  flags;
    uint8_t  name[14];
    uint16_t record_crc;
} CpxRangePreset;

/* 14. 32-Byte Scanner Hit Record ("HITS", 2^5 B) */
typedef struct {
    uint32_t freq_hz;
    uint32_t last_seen_sec;
    uint16_t subaudible;
    uint16_t hit_count;
    uint16_t active_duration_sec;
    uint16_t flags;
    int8_t   peak_rssi_dbm;
    uint8_t  noise_floor;
    uint8_t  modulation;
    uint8_t  bandwidth;
    uint16_t matched_contact;
    uint8_t  label[8];
    uint16_t record_crc;
} CpxScanHit;

/* 15. 16-Byte Broadcast FM/AM/SW Preset ("FMBC", 2^4 B) */
typedef struct {
    uint32_t freq_khz;
    uint16_t rds_pi;
    uint8_t  flags;
    int8_t   last_rssi_dbm;
    uint8_t  name[6];
    uint16_t record_crc;
} CpxFmStation;

/* 16. 16-Byte Optional Geographic Coordinate Record ("GEO ", 2^4 B) */
typedef struct {
    int32_t  lat_e7;
    int32_t  lon_e7;
    int16_t  alt_m;
    uint16_t radius_km;
    uint16_t ch_uid;
    uint16_t flags;
} CpxGeo;

/* 17. 64-Byte Isolated Commercial Traffic Key Record ("KEYS", 2^6 B) */
typedef struct {
    uint16_t key_id;
    uint8_t  alg;            /* 0=Clear, 1=Basic, 2=ARC4-40, 3=AES-128, 4=AES-256, 5=XTEA-HOP, 6=NXDN */
    uint8_t  key_len;        /* 0..32 */
    uint16_t profile_id;
    uint16_t flags;
    uint8_t  key_bytes[32];
    uint8_t  label[22];
    uint16_t record_crc;
} CpxKey;

/* 18. 64-Byte Future-Proof Typed Extension Record ("XREC", 2^6 B) */
typedef struct {
    uint32_t fourcc;         /* Extension schema FourCC ("SAT1", "P25P", "M17T", "VEND", ...) */
    uint16_t parent_uid;
    uint16_t parent_crc16;   /* Staleness guard: must match parent record_crc */
    uint16_t next_ext;       /* Chained XREC index (0xFFFF=end) */
    uint8_t  flags;          /* b0:PreserveOnEdit, b1:Sensitive */
    uint8_t  payload_len;    /* 0..50 */
    uint8_t  payload[50];
    uint16_t record_crc;
} CpxExt;

/* 19. 32-Byte Multi-Slot VFO Snapshot Header ("VFO ", followed by slot_count * 64 B CpxChannel) */
typedef struct {
    uint32_t ident;          /* CPX_ID_VFO ("VFO ") */
    uint16_t version;        /* CPX_VERSION_1_0 */
    uint8_t  slot_count;     /* 1..8 watch slots */
    uint8_t  active_slot;
    uint8_t  watch_mask;
    uint8_t  operating_mode;
    uint16_t memory_uid;
    uint16_t active_zone;
    int16_t  clarifier_hz;
    uint32_t scan_lower_hz;
    uint32_t scan_upper_hz;
    uint8_t  bandplan_index;
    uint8_t  flags;
    uint16_t reserved;
    uint32_t crc32;
} CpxVfoHeader;

/* Compile-time exact power-of-two geometry assertions */
typedef char cpx_chk_hdr[sizeof(CpxHeader) == 16 ? 1 : -1];
typedef char cpx_chk_mf[sizeof(CpxManifest) == 64 ? 1 : -1];
typedef char cpx_chk_sec[sizeof(CpxSectionEntry) == 16 ? 1 : -1];
typedef char cpx_chk_acc[sizeof(CpxAccess) == 8 ? 1 : -1];
typedef char cpx_chk_ch[sizeof(CpxChannel) == 64 ? 1 : -1];
typedef char cpx_chk_anl[sizeof(CpxProfAnalog) == 48 ? 1 : -1];
typedef char cpx_chk_dmr[sizeof(CpxProfDmr) == 48 ? 1 : -1];
typedef char cpx_chk_m17[sizeof(CpxProfM17) == 48 ? 1 : -1];
typedef char cpx_chk_p25[sizeof(CpxProfP25) == 48 ? 1 : -1];
typedef char cpx_chk_nxd[sizeof(CpxProfNxdn) == 48 ? 1 : -1];
typedef char cpx_chk_dst[sizeof(CpxProfDstar) == 48 ? 1 : -1];
typedef char cpx_chk_pkt[sizeof(CpxProfPacket) == 48 ? 1 : -1];
typedef char cpx_chk_lra[sizeof(CpxProfLora) == 48 ? 1 : -1];
typedef char cpx_chk_hfd[sizeof(CpxProfHfDig) == 48 ? 1 : -1];
typedef char cpx_chk_prf[sizeof(CpxProfile) == 64 ? 1 : -1];
typedef char cpx_chk_idn[sizeof(CpxIdentity) == 64 ? 1 : -1];
typedef char cpx_chk_ct[sizeof(CpxContact) == 32 ? 1 : -1];
typedef char cpx_chk_zn[sizeof(CpxZone) == 32 ? 1 : -1];
typedef char cpx_chk_ls[sizeof(CpxListBlock) == 64 ? 1 : -1];
typedef char cpx_chk_bp[sizeof(CpxBandPlan) == 32 ? 1 : -1];
typedef char cpx_chk_rf[sizeof(CpxRangePreset) == 32 ? 1 : -1];
typedef char cpx_chk_ht[sizeof(CpxScanHit) == 32 ? 1 : -1];
typedef char cpx_chk_fm[sizeof(CpxFmStation) == 16 ? 1 : -1];
typedef char cpx_chk_ge[sizeof(CpxGeo) == 16 ? 1 : -1];
typedef char cpx_chk_ky[sizeof(CpxKey) == 64 ? 1 : -1];
typedef char cpx_chk_ex[sizeof(CpxExt) == 64 ? 1 : -1];
typedef char cpx_chk_vf[sizeof(CpxVfoHeader) == 32 ? 1 : -1];

/* CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF, check("123456789") == 0x29B1) */
static uint16_t cpx_crc16_ccitt(const uint8_t *data, size_t len) {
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

/* O(1) bit-shift record offset: 16 + (index << N) */
static uint32_t cpx_record_offset(uint16_t stride, uint16_t index) {
    uint32_t shift = (stride == 64u) ? 6u : (stride == 32u) ? 5u : 4u;
    return 16u + ((uint32_t)index << shift);
}

#ifdef __cplusplus
}
#endif
#endif /* OPEN_RADIO_CPX_H */
