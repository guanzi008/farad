/*
 * KERN DFU System Module (`/apps/dfu.mod`, P0 Structured Paged — 4 Leaves)
 *
 * Pure, lean USB-C / UART DFU bootloader handoff module:
 *   - Leaf 1 (`leaf1_splash`): Minimalist UV-K1 PackBits RLE splash & BL header
 *   - Leaf 2 (`leaf2_modal`):  Settings hold-confirm bottom sheet + battery guard
 *   - Leaf 3 (`leaf3_stage`):  Presence-aware soft bar & SRAM UI strip pre-renderer
 *   - Leaf 4 (`leaf4_probe`):  Multi-BL ROM fingerprint, QS-1 check & KBHP v1.0 prep
 *
 * Cooperates seamlessly with `/apps/recovery.mod`: shows [MENU] Tools and enables
 * the zero-flash EXC_RETURN bridge only when `/apps/recovery.mod` is installed.
 */
#include "dfu_shared.h"
#include "dfu_quiesce.h"

int krx_main(u32 op, const KrxApiTable* api, const void* param);

__attribute__((visibility("default"), naked, section(".text.entry")))
void _start(void) {
    __asm__ volatile(
        ".hidden dfu_root_base\n"
        "dfu_root_base:\n"
        "push {lr}\n bl krx_main\n pop {pc}\n"
    );
}

__attribute__((visibility("hidden"))) extern const u8 dfu_root_base[];

__asm__(
    ".section .rodata.dfu_hook,\"a\",%progbits\n"
    ".balign 4\n"
    ".hidden dfu_hook_start\n"
    "dfu_hook_start:\n"
    ".incbin \"dfu_hook.bin\"\n"
    ".hidden dfu_hook_end\n"
    "dfu_hook_end:\n"
    ".text\n"
);

__attribute__((visibility("hidden"))) extern const u8 dfu_hook_start[];
__attribute__((visibility("hidden"))) extern const u8 dfu_hook_end[];

static DfuSharedState g_state;

__attribute__((noinline))
static u32 dfu_strlen(const char* s) {
    u32 n = 0u;
    while (s[n]) n++;
    return n;
}

static void root_emit_badge(const KrxApiTable* api, i16 x, const char* key, const char* lbl) {
    krx_ui_draw_key_badge(api, x, 54, (const u8*)key, (u8)dfu_strlen(key), (const u8*)lbl, (u8)dfu_strlen(lbl));
}

__attribute__((noinline))
static i16 root_measure(const KrxApiTable* api, const char* s) {
    KrxTextReq tr = { (const u8*)s, 0, 0, (u16)dfu_strlen(s), 0u, KRX_FONT_TOMTHUMB, 1u, 1u, 0u };
    return (i16)krx_call(api, OP_GFX_TEXT, (u32)&tr, 0u, 0u);
}

static void root_draw_softbar(
    const KrxApiTable* api, const char* lk, const char* ll, const char* rk, const char* rl
) {
    if (lk && lk[0]) root_emit_badge(api, 2, lk, ll);
    if (rk && rk[0]) {
        i16 tw = root_measure(api, rk) + 4;
        if (rl && rl[0]) tw += 3 + root_measure(api, rl);
        root_emit_badge(api, 126 - tw, rk, rl);
    }
}

__attribute__((noinline))
static void dfu_move_bytes(u8* dst, const u8* src, u32 len) {
    if ((u32)dst > (u32)src) {
        while (len > 0u) { len--; dst[len] = src[len]; }
    } else {
        dfu_copy_bytes(dst, src, len);
    }
}

__attribute__((noinline))
static void dfu_packbits_rle(u8* dst, const u8* src, u32 len, u32 cap) {
    u32 si = 0u, di = 0u;
    while (si < len && di + 2u <= cap) {
        u32 run = 1u;
        while (si + run < len && run < 128u && src[si + run] == src[si]) run++;
        if (run >= 3u) {
            dst[di++] = (u8)(257u - run);
            dst[di++] = src[si];
            si += run;
        } else {
            u32 start = si;
            while (si < len && (si - start) < 128u) {
                if (si + 2u < len && src[si] == src[si + 1u] && src[si] == src[si + 2u]) break;
                si++;
            }
            u32 n = si - start;
            if (di + 1u + n > cap) break;
            dst[di++] = (u8)(n - 1u);
            while (start < si) dst[di++] = src[start++];
        }
    }
}

__attribute__((noreturn, noinline))
static void handoff_to_bootloader(void) {
    u32 bl_limit = g_state.kbhp.app_flash_base - 0x100u;
    u8 k10pro = (u8)((g_state.kbhp.target_id >> 1) & 1u);
    u32 hook_len = (u32)(dfu_hook_end - dfu_hook_start);
    u32 tramp0 = g_state.tramp[0];
    u32 tramp1 = g_state.tramp[1];
    u32 tramp2 = g_state.tramp[2];
    const u8* stage_src = g_state.stage_buf;
    u8 has_recovery = g_state.has_recovery;
    u8 has_stage = g_state.has_stage;
    u8 use_hook = g_state.use_hook && (hook_len <= DFU_SRAM_CODE_MAX) &&
                  dfu_vectors_sane(tramp0, tramp1, bl_limit) &&
                  dfu_vectors_sane(tramp0, tramp2, bl_limit);
    u8 is_stock = (g_state.kbhp.bl_kind == KBHP_BL_STOCK_K1 ||
                   g_state.kbhp.bl_kind == KBHP_BL_STOCK_K10PRO) ? 1u : 0u;

    dfu_move_bytes((u8*)KBHP_SRAM_ADDR, (const u8*)&g_state.kbhp, sizeof(KbhpEnvelope));

    if (use_hook && is_stock && has_stage) {
        dfu_move_bytes((u8*)DFU_SRAM_VIDPID, g_state.sram_vidpid, sizeof(g_state.sram_vidpid));
        dfu_move_bytes((u8*)DFU_SRAM_ARROW, g_state.sram_arrow, sizeof(g_state.sram_arrow));
        /* Copy K10Pro RLE splash BEFORE DFU_SRAM_BANNERS (0x20003000) overwrites stage_buf tail,
         * and cache tramp[]/flags in stack locals first since 0x20002E00 may overlap root .bss. */
        if (k10pro) {
            dfu_move_bytes((u8*)DFU_SRAM_SPLASH, stage_src, DFU_SRAM_SPLASH_MAX);
        }
        dfu_move_bytes((u8*)DFU_SRAM_BANNERS, g_state.fb_ptr, DFU_BANNERS_BYTES + DFU_TITLES_BYTES);
    }

    dfu_quiesce_hw(use_hook ? (1u << 12) : 0u, k10pro);

    volatile u32* scs = (volatile u32*)0xE000E000u;
    u32 final_msp, final_entry;

    if (use_hook) {
        volatile u32* dst_vec = (volatile u32*)DFU_SRAM_VTOR;
        dfu_move_bytes((u8*)dst_vec, (const u8*)DFU_BL_FLASH_BASE, 192u);
        dst_vec[15] = DFU_SRAM_CODE | 1u;

        DfuHookState* hs = (DfuHookState*)DFU_SRAM_STATE;
        dfu_zero_bytes((u8*)hs, sizeof(DfuHookState));
        hs->flags = (u32)is_stock | HOOK_FLAG_ARROW_VIS | HOOK_FLAG_KBHP_VALID |
                    (has_recovery ? HOOK_FLAG_HAS_RECOVERY : 0u) |
                    (k10pro ? HOOK_FLAG_K10PRO : 0u);
        hs->last_capsule     = 0xFFFFFFFFu;
        hs->usb_miss_cnt     = 4u;
        hs->kbhp_addr        = KBHP_SRAM_ADDR;
        *(u32*)&hs->last_banner     = 0x00FFFFFFu;
        hs->last_serial_hash = 0x00000800u;
        *(u32*)&hs->flash_elapsed_s = 0xFFFFFFFFu;
        hs->prev_cndtr       = 2048u;

        dfu_move_bytes((u8*)DFU_SRAM_CODE, dfu_hook_start, hook_len);

        void (*sys_init_fn)(void) = (void (*)(void))(tramp1);
        sys_init_fn();

        scs[0xD08 / 4] = DFU_SRAM_VTOR;
        scs[0x014 / 4] = 1599999u;
        scs[0x018 / 4] = 0u;
        scs[0x010 / 4] = 0b111u;
        final_msp   = tramp0;
        final_entry = tramp2;
    } else {
        scs[0xD08 / 4] = DFU_BL_FLASH_BASE;
        final_msp   = *(const volatile u32*)(DFU_BL_FLASH_BASE + 0u);
        final_entry = *(const volatile u32*)(DFU_BL_FLASH_BASE + 4u);
        if (!dfu_vectors_sane(final_msp, final_entry, bl_limit)) {
            scs[0xD0C / 4] = 0x05FA0004u;
            for (;;) { __asm__ volatile("nop"); }
        }
    }

    __asm__ volatile(
        "dsb\n isb\n msr msp, %0\n cpsie i\n bx %1\n"
        : : "r"(final_msp), "r"(final_entry) : "memory"
    );
    __builtin_unreachable();
}

__attribute__((noreturn))
static void enter_dfu_session(const KrxApiTable* api) {
    u32 base_addr = (u32)dfu_root_base;
    g_state.ui.softbar  = root_draw_softbar;
    g_state.ui.pack_rle = dfu_packbits_rle;
    g_state.stage_buf   = (u8*)(base_addr + DFU_STAGE_OFFSET);

    static const u8 LEAVES[3] = { DFU_LEAF_PROBE, DFU_LEAF_SPLASH, DFU_LEAF_STAGE };
    for (u32 i = 0u; i < 3u; i++) krx_leaf_call(api, LEAVES[i], (u32)&g_state);

    u32 evac_sp = ((base_addr & ~7u) >= 0x20000400u) ? (base_addr & ~7u) : 0x20002FC0u;
    register u32 r1_sp __asm__("r1") = evac_sp;
    register u32 r2_fn __asm__("r2") = (u32)handoff_to_bootloader;
    __asm__ volatile(
        "cpsid i\n msr msp, %0\n isb\n bx %1\n"
        : : "r"(r1_sp), "r"(r2_fn) : "memory"
    );
    __builtin_unreachable();
}

int krx_main(u32 op, const KrxApiTable* api, const void* param) {
    if (!api) return 0;
    /* Only early-boot recovery invokes start with sentinel param == 1; GUI / Hook launches pass 0 or hook_id. */
    if (op == KRX_OP_START && (u32)param == 1u) {
        enter_dfu_session(api);
    }
    if (op <= KRX_OP_RENDER) {
        g_state.ui.softbar = root_draw_softbar;
        g_state.op = op;
        g_state.param = param;
        return (int)krx_leaf_call(api, DFU_LEAF_MODAL, (u32)&g_state);
    }
    return 0;
}
