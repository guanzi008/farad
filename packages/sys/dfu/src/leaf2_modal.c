/*
 * DFU Block 1 (`leaf2_modal`): Pre-Flight DFU Status View & Hold-Confirm Handoff
 */
#include "dfu_shared.h"

__attribute__((noinline))
static void put_txt(const KrxApiTable* api, i16 x, i16 y, const char* s, u8 align) {
    KrxTextReq tr;
    tr.text = (const u8*)s; tr.x = x; tr.y = y; tr.len = krx_strlen(s);
    tr.arg = (i16)align; tr.font = KRX_FONT_TOMTHUMB; tr.color = 1u; tr.flags = 0u; tr._pad = 0u;
    krx_call(api, OP_GFX_TEXT, (u32)&tr, 0u, 0u);
}

__attribute__((noinline))
static void draw_kv(const KrxApiTable* api, i16 y, const char* k, const char* v) {
    put_txt(api, 4, y, k, KRX_ALIGN_LEFT);
    put_txt(api, 123, y, v, KRX_ALIGN_RIGHT);
}

static const char DFU_TITLE[] = "DFU Update";

__attribute__((noinline))
static void open_confirm(const KrxApiTable* api) {
    static const char msg_ok[]   = "Hold for DFU mode.";
    static const char msg_low[]  = "Low batt! Plug USB.";
    static const char lbl_hold[] = "Hold";
    static const char lbl_exit[] = "Cancel";

    u32 is_low = krx_prop_get32(api, KRX_PROP_BATT_LOW) | krx_prop_get32(api, KRX_PROP_BATT_CRIT);
    const char* msg = (is_low && !krx_prop_get32(api, KRX_PROP_CHARGING)) ? msg_low : msg_ok;

    krx_ui_show_confirm_labels(
        api, TAG_CONFIRM_DFU,
        (const u8*)DFU_TITLE, sizeof(DFU_TITLE) - 1u,
        (const u8*)msg, (u8)krx_strlen(msg),
        (const u8*)lbl_hold, sizeof(lbl_hold) - 1u,
        (const u8*)lbl_exit, sizeof(lbl_exit) - 1u
    );
    krx_ui_set_modal_hold(api, 1000u);
}

__attribute__((visibility("default"), section(".text.entry")))
u32 leaf2_entry(u32 op, const KrxApiTable* api, void* param) {
    (void)op;
    KrxLeafContext* ctx = (KrxLeafContext*)param;
    if (!ctx || !ctx->arg) return 0u;
    DfuSharedState* st = (DfuSharedState*)ctx->arg;

    if (st->op == KRX_OP_START) {
        static const char REC_PATH[] = "/apps/recovery.mod";
        st->has_recovery = krx_fs_exists(api, (const u8*)REC_PATH, sizeof(REC_PATH) - 1u) ? 1u : 0u;
        KrxStatusBar sb;
        dfu_zero_bytes((u8*)&sb, sizeof(sb));
        sb.flags = 7u;
        dfu_copy_bytes(sb.title, (const u8*)DFU_TITLE, sizeof(DFU_TITLE) - 1u);
        krx_call(api, OP_UI_MODAL, SUB_UI_MODAL_SET_BAR, (u32)&sb, 0u);
        return 1u;
    }

    if (st->op == KRX_OP_RENDER) {
        krx_clear(api);

        u32 pct = krx_prop_get32(api, KRX_PROP_BATT_PCT);
        u32 chg = krx_prop_get32(api, KRX_PROP_CHARGING);
        u32 usb = krx_prop_get32(api, KRX_PROP_USB_CONNECTED);
        u8 fac_ok = (*(const volatile u32*)(dfu_app_flash_base() - 0x100u) != 0xFFFFFFFFu);

        char bbuf[8];
        u32 bp = 0u;
        u32 q = (pct * 205u) >> 11;
        if (pct >= 100u) { bbuf[bp++] = '1'; bbuf[bp++] = '0'; bbuf[bp++] = '0'; }
        else { if (q) bbuf[bp++] = (char)('0' + q); bbuf[bp++] = (char)('0' + (pct - q * 10u)); }
        bbuf[bp++] = '%';
        if (chg) bbuf[bp++] = '+';
        bbuf[bp] = '\0';

        draw_kv(api, 16, "Guard", fac_ok ? "BL+Vault" : "Vault");
        draw_kv(api, 25, "Batt", bbuf);
        draw_kv(api, 34, "USB-C", usb ? "On" : "Off");
        draw_kv(api, 43, "Tools", st->has_recovery ? "OK" : "Off");

        st->ui.softbar(api, "E", "Back", "M", "DFU");
        return 1u;
    }

    if (st->op == KRX_OP_EVENT) {
        const KrxEvent* ev = (const KrxEvent*)st->param;
        if (!ev) return 0u;
        if (ev->kind == KRX_EV_MODAL && ev->key == TAG_CONFIRM_DFU) {
            if (ev->flags == MODAL_RESULT_CONFIRMED) {
                krx_sys_flush_config(api);
                krx_sys_reboot(api, 1u);
            }
            return 1u;
        }
        if (ev->kind == KRX_EV_KEY) {
            if (ev->key == KEY_EXIT) return (ev->payload == 0u) ? 1u : 0u;
            if (ev->payload == 0u && (ev->key == KEY_MENU || ev->key == KEY_5)) {
                open_confirm(api);
                return 1u;
            }
        }
    }

    return 0u;
}
