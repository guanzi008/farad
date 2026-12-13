#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "flashcore.h"

static void wr32(uint8_t *p, uint32_t v) {
    p[0] = (uint8_t)(v & 0xFFu);
    p[1] = (uint8_t)((v >> 8) & 0xFFu);
    p[2] = (uint8_t)((v >> 16) & 0xFFu);
    p[3] = (uint8_t)((v >> 24) & 0xFFu);
}

int main(void) {
    /* 1. Format detection across all 6 formats */
    uint8_t kfw[16] = { 'K','F','W','1', 1, 1, 0, 0 };
    uint8_t uf2[16] = { 0x55,0x46,0x32,0x0A, 0x57,0x51,0x5D,0x9E };
    uint8_t ihex[20] = ":1028000000400020";
    uint8_t srec[20] = "S315080028000040";
    uint8_t raw[32];
    uint8_t qs[16];
    uint8_t garbage[16] = { 0x47,0x22,0xC0,0x52, 0x5D,0x57,0x48,0x94 };
    static const uint8_t qs_xor8[8] = { 0x16u,0x6Cu,0x14u,0xE6u,0x2Eu,0x91u,0x0Du,0x40u };
    size_t qi;

    memset(raw, 0, sizeof(raw));
    wr32(raw + 0, 0x20004000u);
    wr32(raw + 4, 0x08002841u);
    memset(qs, 0, sizeof(qs));
    for (qi = 0u; qi < 8u; ++qi) {
        qs[qi] = (uint8_t)(raw[qi] ^ qs_xor8[qi]);
    }

    assert(fc_detect_format(kfw, sizeof(kfw)) == FC_FMT_KFW);
    assert(fc_detect_format(uf2, sizeof(uf2)) == FC_FMT_UF2);
    assert(fc_detect_format(ihex, sizeof(ihex)) == FC_FMT_IHEX);
    assert(fc_detect_format(srec, sizeof(srec)) == FC_FMT_SREC);
    assert(fc_detect_format(raw, sizeof(raw)) == FC_FMT_RAW_BIN);
    assert(fc_detect_format(qs, sizeof(qs)) == FC_FMT_QS_PACK);
    assert(fc_detect_format(garbage, sizeof(garbage)) == FC_FMT_UNKNOWN);

    /* 2. Target-parameterized bounds: UV-K1 (0x2800, 112KB guest) vs UV-K10Pro (0x2000, 114KB guest) */
    {
        FcTargetBounds k1 = { 0x08002800u, 0x08020000u, 0x0801E800u, 0x20000000u, 16384u, 0x0101u, 6800u };
        FcTargetBounds k10 = { 0x08002000u, 0x08020000u, 0x0801E800u, 0x20000000u, 16384u, 0x0110u, 6800u };
        uint8_t k10_raw[32];
        memset(k10_raw, 0, sizeof(k10_raw));
        wr32(k10_raw + 0, 0x20003E20u);
        wr32(k10_raw + 4, 0x080020D5u);

        assert(fc_validate_arm_image(raw, sizeof(raw), 114688u, 1, &k1) == FC_OK);
        assert(fc_validate_arm_image(raw, sizeof(raw), 114689u, 1, &k1) == FC_ERR_SIZE_OVERFLOW);
        /* K10Pro image (reset=0x080020D5) rejected on K1, accepted on K10Pro up to 114 KB! */
        assert(fc_validate_arm_image(k10_raw, sizeof(k10_raw), 116736u, 1, &k1) == FC_ERR_SIZE_OVERFLOW);
        assert(fc_validate_arm_image(k10_raw, sizeof(k10_raw), 116736u, 1, &k10) == FC_OK);

        /* Option-byte write hazard detection */
        wr32(raw + 16, 0x08192A3Bu);
        assert(fc_validate_arm_image(raw, sizeof(raw), 4096u, 0, &k1) == FC_ERR_OPTBYTE_HAZARD);

        /* Power brownout gate */
        assert(fc_check_power_gate(6500u, 0, &k1) == FC_ERR_LOW_BATTERY);
        assert(fc_check_power_gate(6500u, 1, &k1) == FC_OK);
        assert(fc_check_power_gate(7400u, 0, &k1) == FC_OK);
    }

    /* 3. Standard CRC vectors */
    assert(fc_crc32_ieee((const uint8_t *)"123456789", 9u) == 0xCBF43926u);
    assert(fc_crc16_xmodem((const uint8_t *)"123456789", 9u) == 0x31C3u);

    /* 4. Quansheng XOR stream roundtrip */
    {
        uint8_t buf[16];
        size_t i;
        for (i = 0u; i < 16u; i++) buf[i] = (uint8_t)(0xA0u + i);
        fc_qs_xor_apply(buf, 16u, 120u);
        assert(buf[0] != 0xA0u);
        fc_qs_xor_apply(buf, 16u, 120u);
        assert(buf[0] == 0xA0u && buf[15] == 0xAFu);
    }

    /* 5. UF2 block decode + family_id enforcement */
    {
        uint8_t blk[512];
        uint8_t out[476];
        uint32_t addr = 0u;
        uint16_t len = 0u;
        memset(blk, 0, sizeof(blk));
        /* Magic0, Magic1, Flags (familyID present), Addr, NumBytes=4, FamilyID, MagicEnd */
        blk[0]=0x55; blk[1]=0x46; blk[2]=0x32; blk[3]=0x0A;
        blk[4]=0x57; blk[5]=0x51; blk[6]=0x5D; blk[7]=0x9E;
        blk[8]=0x00; blk[9]=0x20; blk[10]=0x00; blk[11]=0x00;
        blk[12]=0x00; blk[13]=0x28; blk[14]=0x00; blk[15]=0x08;
        blk[16]=0x04; blk[17]=0x00; blk[18]=0x00; blk[19]=0x00;
        blk[28]=0x71; blk[29]=0xF0; blk[30]=0x32; blk[31]=0x50;
        blk[32]=0xDE; blk[33]=0xAD; blk[34]=0xBE; blk[35]=0xEF;
        blk[508]=0x30; blk[509]=0x6F; blk[510]=0xB1; blk[511]=0x0A;
        assert(fc_uf2_parse_block(blk, 0x5032F071u, &addr, &len, out) == FC_OK);
        assert(addr == 0x08002800u && len == 4u && out[0] == 0xDEu && out[3] == 0xEFu);
        assert(fc_uf2_parse_block(blk, 0x11111111u, &addr, &len, out) == FC_ERR_WRONG_BOARD);
    }

    /* 6. Intel HEX line decode + checksum check */
    {
        const char *line = ":020000040800F2";
        const char *bad  = ":020000040800F3";
        uint8_t rtype = 0u, rlen = 0u, rdata[16];
        uint16_t raddr = 0u;
        assert(fc_ihex_parse_line(line, 15u, &rtype, &raddr, &rlen, rdata) == FC_OK);
        assert(rtype == 0x04u && raddr == 0u && rlen == 2u && rdata[0] == 0x08u && rdata[1] == 0x00u);
        assert(fc_ihex_parse_line(bad, 15u, &rtype, &raddr, &rlen, rdata) == FC_ERR_CRC_MISMATCH);
    }

    puts("flashcore tests: PASS");
    return 0;
}
