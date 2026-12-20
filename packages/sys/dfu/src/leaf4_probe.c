/*
 * DFU Leaf 4: Multi-Bootloader ROM Fingerprint & KBHP v1.0 Pre-Flight Probe
 *
 * Inspects 0x0800_0000..0x0800_27FF non-destructively (read-only) to classify
 * the installed primary bootloader family:
 *   - KBHP_BL_STOCK_K1:   Verified Quansheng PY32F071 7.00..7.03 (RVCT trampoline +
 *                         VID:PID 36B7:0001 + 16 B XOR key) -> full 30 Hz hook.
 *   - KBHP_BL_STOCK_SAFE: Stock RVCT trampoline with unrecognized rev -> safe guard hook.
 *   - KBHP_BL_MOTO:       muzkr/moto UF2 MSC bootloader (36B7:FFFF / "Moto") -> raw handoff.
 *   - KBHP_BL_UNKNOWN:    Custom/unknown bootloader -> validated raw handoff.
 *
 * Verifies factory provisioning page integrity (0x0800_2750 == "1-sq"),
 * captures battery voltage & Farad version, and signs KbhpEnvelope.
 */
#include "dfu_shared.h"

__attribute__((noinline))
static void copy_b(u8* d, const u8* s, u32 n) {
    while (n--) *d++ = *s++;
}

__attribute__((noinline))
static u8 scan_tag8(const u8* hay, u32 hay_len, u32 w0, u32 w1) {
    for (u32 i = 0; i + 8u <= hay_len; i += 4u) {
        const u32* p = (const u32*)(hay + i);
        if (p[0] == w0 && (!w1 || p[1] == w1)) return 1u;
    }
    return 0u;
}

__attribute__((noinline))
static u32 pget(const KrxApiTable* api, u8 prop) {
    return krx_prop_get32(api, prop);
}

__attribute__((noinline))
static u8 probe_rvct_trampoline(u32 out[3], u32 rom_len) {
    const u8* base = (const u8*)DFU_BL_FLASH_BASE;
    u32 reset = *(const volatile u32*)(base + 4);
    u32 pc_off = (reset - DFU_BL_FLASH_BASE) & ~1u;
    if (!(reset & 1u) || pc_off < 8u || pc_off + 8u > rom_len) return 0u;
    out[0] = *(const volatile u32*)base;
    for (u32 step = 0u; step < 2u; step++) {
        u32 off = pc_off + (step << 2);
        if (base[off + 1] != 0x48u ||
            *(const volatile u16*)(base + off + 2) != (step ? 0x4700u : 0x4780u)) {
            return 0u;
        }
        u32 lit = ((off + 4u) & ~3u) + ((u32)base[off] << 2);
        if (lit + 4u > rom_len) return 0u;
        out[step + 1] = *(const volatile u32*)(base + lit);
    }
    return 1u;
}

__attribute__((visibility("default"), section(".text.entry")))
u32 leaf4_entry(u32 op, const KrxApiTable* api, void* param) {
    (void)op;
    KrxLeafContext* ctx = (KrxLeafContext*)param;
    if (!ctx || !ctx->arg) return 1u;
    DfuSharedState* st = (DfuSharedState*)ctx->arg;

    dfu_zero_bytes((u8*)st, offsetof(DfuSharedState, ui));

    u32 app_base   = dfu_app_flash_base();
    u8  is_k10pro  = (app_base == 0x08002000u);
    u32 bl_rom_len = app_base - 0x08000100u;

    KbhpEnvelope* env = &st->kbhp;
    env->ident           = KBHP_IDENT;
    env->version         = KBHP_VERSION;
    env->cmd             = KBHP_CMD_ENTER_DFU;
    env->target_id       = DFU_TARGET_UV_K1 + is_k10pro;
    env->origin_tag      = KBHP_ORIGIN_KERN;
    env->fw_version      = krx_sys_os_version(api);
    env->battery_mv      = (u16)pget(api, KRX_PROP_BATT_MV);
    env->app_max_pages   = (u16)((DFU_SECVAULT_BASE - app_base) >> 8);
    env->app_flash_base  = app_base;
    env->hook_ver        = KBHP_HOOK_VERSION;
    env->elapsed_sec     = 0xFFFFu;
    env->hook_state_addr = DFU_SRAM_STATE;

    u32 flags = KBHP_FLAG_ANTIBRICK_GUARD | KBHP_FLAG_FLASHLIGHT_LOCKED | KBHP_FLAG_SECVAULT_GUARD;
    if ((pget(api, KRX_PROP_BATT_LOW) | pget(api, KRX_PROP_BATT_CRIT)) &&
        !pget(api, KRX_PROP_CHARGING)) {
        flags |= KBHP_FLAG_LOW_BATTERY;
    }

    u32 fac_word = *(const volatile u32*)(app_base - (is_k10pro ? 0x100u : 0xB0u));
    if (is_k10pro ? (~fac_word != 0u) : (fac_word == 0x71732D31u)) {
        flags |= KBHP_FLAG_FACTORY_PAGE_OK;
    }

    const u8* rom = (const u8*)DFU_BL_FLASH_BASE;
    u32 vid_pid = 0u;
    u8  has_ver = 0u;
    u32 ver_start = app_base - 0x08000900u;
    for (u32 i = 0u; i + 8u <= bl_rom_len; i++) {
        const u8* w = rom + i;
        if (!vid_pid && i + 18u <= bl_rom_len &&
            w[0] == 0x12u && w[1] == 0x01u && !w[2] && w[3] == 0x02u && w[7] == 0x40u) {
            vid_pid = ((u32)w[9] << 24) | ((u32)w[8] << 16) | ((u32)w[11] << 8) | w[10];
        }
        if (!has_ver && i >= ver_start && w[1] == '.' && w[4] == '.' && !w[7] &&
            (u8)(w[0] - '0') <= 9u && (u8)(w[2] - '0') <= 9u && (u8)(w[3] - '0') <= 9u) {
            copy_b((u8*)env->bl_ver, w, 8u);
            has_ver = 1u;
        }
    }
    env->bl_vid_pid = vid_pid;

    const char* fb_ver = 0;
    if (probe_rvct_trampoline(st->tramp, bl_rom_len)) {
        st->use_hook = 1u;
        flags |= KBHP_FLAG_HOOK_ACTIVE;
        if (is_k10pro && has_ver && env->bl_ver[0] == '8') {
            env->bl_kind = KBHP_BL_STOCK_K10PRO;
        } else if (!is_k10pro && vid_pid == DFU_STOCK_VID_PID &&
                   scan_tag8((const u8*)0x08001F00u, 0x0800u, 0xE6146C16u, 0x400D912Eu) &&
                   has_ver && env->bl_ver[0] == '7' && env->bl_ver[2] == '0' &&
                   (u8)(env->bl_ver[3] - '0') <= 3u) {
            env->bl_kind = KBHP_BL_STOCK_K1;
        } else {
            env->bl_kind = KBHP_BL_STOCK_SAFE;
            if (!has_ver) fb_ver = "Stock";
        }
    } else if (vid_pid == DFU_MOTO_VID_PID ||
               scan_tag8(rom, bl_rom_len, 0x6F746F4Du, 0u)) {
        env->bl_kind = KBHP_BL_MOTO;
        fb_ver = "Moto BL";
    } else {
        env->bl_kind = KBHP_BL_UNKNOWN;
        if (!has_ver) fb_ver = "Custom";
    }
    if (fb_ver) copy_b((u8*)env->bl_ver, (const u8*)fb_ver, 8u);

    env->flags = flags;
    env->header_checksum = kbhp_checksum(env);
    return 0u;
}
