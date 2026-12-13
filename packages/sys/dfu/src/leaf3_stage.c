/*
 * DFU Leaf 3: Key-Release Guard, Square Soft Bar & Double-Line Strip Pre-Renderer
 *
 * Renders and stages into TRANSIENT_ARENA[4160..5120) (`st->stage_buf`):
 *   - Page 4 primary titles (5 x 64 B = 320 B, baseline y=39, cols 32..95)
 *     shown when progress bar is hidden (states 0, 1, 2, 3, 6)
 *   - Page 5 status subtitles (8 x 80 B = 640 B, baseline y=47, cols 24..103)
 *     zero-descender agnostic wording -> 100% inside Page 5 (zero Page 6 bleed)
 *   - Pages 2-3 connection arrow (2 x 19 B = 38 B, cols 49..67)
 *   - Page 1 USB VID:PID link badge (40 B, cols 76..115, centered at x=96)
 */
#include "dfu_shared.h"

/* 8 agnostic, zero-descender Page-5 subtitles (baseline y=47, strictly inside X=24..103) */
#define DFU_BANNERS_DATA \
    "\x12" "Connect USB/serial" \
    "\x10" "Wait for host..." \
    "\x0e" "Ready to flash" \
    "\x12" "Data in transit..." \
    "\x0c" "Write block " \
    "\x0d" "Transfer done" \
    "\x0b" "Serial link" \
    "\x10" "Halted-reconnect"

/* 5 agnostic, zero-descender Page-4 titles (baseline y=39, strictly inside X=32..95) */
#define DFU_TITLES_DATA \
    "\x08" "DFU Mode" \
    "\x0d" "USB connected" \
    "\x0b" "Host linked" \
    "\x0b" "Link active" \
    "\x0d" "Serial linked"

static const u8 DFU_STRIPS_PACKED[] = DFU_BANNERS_DATA DFU_TITLES_DATA;

__attribute__((noinline))
static void copy_s(u8* d, const u8* s, u32 n) {
    while (n--) *d++ = *s++;
}

__attribute__((noinline))
static void zero_s(u8* d, u32 n) {
    while (n--) *d++ = 0u;
}

__attribute__((noinline))
static void draw_page_line(const KrxApiTable* api, u8* fb, u8 page, i16 x, u8 align, const char* s, u16 len) {
    zero_s(fb + ((u32)page << 7), 128u);
    krx_draw_str_align(api, x, (i16)((page << 3) + 7u), (const u8*)s, len, KRX_FONT_TOMTHUMB, 1u, align);
}

__attribute__((visibility("default"), section(".text.entry")))
u32 leaf3_entry(u32 op, const KrxApiTable* api, void* param) {
    (void)op;
    KrxLeafContext* ctx = (KrxLeafContext*)param;
    if (!ctx || !ctx->arg) return 1u;
    DfuSharedState* st = (DfuSharedState*)ctx->arg;
    u8* fb = krx_get_framebuffer(api);
    st->fb_ptr = fb;

    u8 bk = st->kbhp.bl_kind;
    u8 k10 = (bk == KBHP_BL_STOCK_K10PRO);
    u8 tools = (!k10 && st->has_recovery);
    st->ui.softbar(api, tools ? "MENU" : "", tools ? "Tools" : "", k10 ? "PWR" : "EXIT", "Reboot");
    draw_page_line(api, fb, 4u, 64, KRX_ALIGN_CENTER, (const char*)(DFU_STRIPS_PACKED + sizeof(DFU_BANNERS_DATA)), 8u);

    if (st->keys_held) {
        static const char rel[] = "Release keys...";
        draw_page_line(api, fb, 5u, 64, KRX_ALIGN_CENTER, rel, sizeof(rel) - 1u);
        krx_commit_frame(api);
        for (u32 t = 0u; t < 300u && krx_poll_key(api) != 0u; t++) {
            krx_delay_ms(api, 10u);
        }
        krx_delay_ms(api, 20u);
    }

    draw_page_line(api, fb, 5u, 64, KRX_ALIGN_CENTER, (const char*)(DFU_STRIPS_PACKED + 1), 18u);
    krx_commit_frame(api);

    if (bk == KBHP_BL_STOCK_K1 || k10) {
        for (u32 page = 0u; page < 2u; page++) {
            copy_s(st->sram_arrow + page * 19u, fb + ((2u + page) << 7) + 49u, 19u);
        }
        st->ui.pack_rle(st->stage_buf, fb, 1024u, DFU_SRAM_SPLASH_MAX);
        char vp[9];
        u32 tv = st->kbhp.bl_vid_pid;
        for (u32 j = 0u; j < 9u; j++) {
            if (j == 4u) {
                vp[j] = ':';
            } else {
                u8 nib = (u8)(tv >> 28);
                tv <<= 4;
                vp[j] = (char)(nib + (nib < 10u ? '0' : ('A' - 10)));
            }
        }
        u8* vp_dst = fb + 204u;
        zero_s(vp_dst, 40u);
        krx_draw_str_align(api, 96, 13, (const u8*)vp, 9u, KRX_FONT_TOMTHUMB, 1u, KRX_ALIGN_CENTER);
        copy_s(st->sram_vidpid, vp_dst, 40u);

        const u8* p = DFU_STRIPS_PACKED;
        u8* dst = fb;
        for (u8 idx = 0u; idx < 13u; idx++) {
            u32 len = *p++;
            u8 l = (idx == 4u);
            u32 w = (idx < 8u) ? 80u : 64u;
            u32 col = (idx < 8u) ? 24u : 32u;
            draw_page_line(api, fb, 7u, l ? (i16)DFU_FLASH_PREFIX_X : 64, l ? KRX_ALIGN_LEFT : KRX_ALIGN_CENTER, (const char*)p, (u16)len);
            p += len;
            copy_s(dst, fb + (7u << 7) + col, w);
            dst += w;
        }
        st->has_stage = 1u;
        st->kbhp.flags |= KBHP_FLAG_STAGE_ASSETS_OK;
        st->kbhp.header_checksum = kbhp_checksum(&st->kbhp);
    }
    return 0u;
}
