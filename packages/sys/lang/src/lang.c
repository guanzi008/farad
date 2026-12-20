/* Farad Language Picker (/apps/lang.mod).
 *
 * Hooks into Settings -> Language via `settings.language`.
 * - Zero resident MCU Flash and zero SRAM overhead when closed.
 * - Non-blocking incremental scan on KRX_EV_TICK with a live progress bar
 *   ("Loading languages...") so opening the picker never lags or freezes UI.
 * - Resolves `__LANG_ASCII__` display names (e.g. "Italian (IT)", "Portuguese (PT)")
 *   from both raw and FLAG_BPE compressed LNG1 packs, with clean fallback for custom packs.
 * - Writes /pref/system.cfg with hardware CRC-32 and reloads live (no reboot).
 */
#include <krx.h>

#define MAX_LANGS     24u
#define VISIBLE_ROWS  4u
#define ROW_H         12
#define LIST_Y        11

#define LNG1_IDENT      0x4C4E4731u /* "LNG1" */
#define LANG_FLAG_BPE   (1u << 2)
#define BPE_DICT_BYTES  96u
#define LANG_ASCII_HASH 0xA0F4EFCDu /* fnv1a_32("__LANG_ASCII__") */

#define SYS_CFG_LEN   80u
#define OFF_ACTIVE    40u
#define OFF_PATH      44u
#define OFF_CRC       76u

typedef struct {
    u8 name[24];
    u32 size;
    u8 is_dir;
    u8 reserved[3];
} KrxDirEntry;

typedef struct {
    u8 file[20];
    u8 label[18];
} LangEntry;

typedef struct {
    LangEntry items[MAX_LANGS];
    u8 count;
    u8 sel;
    u8 top;
    u8 active_idx;
    u8 cur_active;
    u8 scan_done;
    u16 scan_off;
    u8 cur_path[32];
    u8 scratch[128];
    u8 out_pool[128];
} State;

static State g;

static u16 r16(const u8* p) { return (u16)p[0] | ((u16)p[1] << 8); }
static u32 r32_le(const u8* p) {
    return (u32)p[0] | ((u32)p[1] << 8) | ((u32)p[2] << 16) | ((u32)p[3] << 24);
}
static u32 r32_be(const u8* p) {
    return ((u32)p[0] << 24) | ((u32)p[1] << 16) | ((u32)p[2] << 8) | p[3];
}
static u32 slen(const u8* s, u32 max) {
    u32 i = 0; while (i < max && s[i]) i++; return i;
}
static void cpy(u8* d, const u8* s, u32 n) {
    for (u32 i = 0; i < n; i++) d[i] = s[i];
}
static u8 eq_bytes(const u8* a, const u8* b, u32 n) {
    for (u32 i = 0; i < n; i++) if (a[i] != b[i]) return 0;
    return 1;
}
static u8 is_lng(const u8* s, u32 n) {
    return n >= 5 && s[n - 4] == '.' && s[n - 3] == 'l' && s[n - 2] == 'n' && s[n - 1] == 'g';
}

static void build_lang_path(u8* dst, const u8* name, u32 nlen) {
    cpy(dst, (const u8*)"/user/lang/", 11u);
    u32 take = nlen < 20u ? nlen : 20u;
    cpy(dst + 11u, name, take);
    dst[11u + take] = 0;
}

/* Exact BPE-42 token map matching src/util/src/codec.rs::bpe_token_index. */
static i32 bpe_token_index(u8 b) {
    if (b >= 0x01u && b <= 0x09u) return (i32)(b - 0x01u);
    if (b >= 0x0Bu && b <= 0x1Fu) return (i32)(9u + (b - 0x0Bu));
    if (b == 0x7Fu) return 30;
    if (b == 0xC0u || b == 0xC1u) return (i32)(31u + (b - 0xC0u));
    if (b >= 0xF5u && b <= 0xFDu) return (i32)(33u + (b - 0xF5u));
    return -1;
}

static u32 bpe_expand(const u8* dict, const u8* src, u32 n, u8* out, u32 cap) {
    u8 stk[16];
    u32 w = 0;
    for (u32 i = 0; i < n; i++) {
        u32 sp = 1;
        stk[0] = src[i];
        while (sp > 0) {
            u8 c = stk[--sp];
            i32 tidx = bpe_token_index(c);
            if (tidx >= 0) {
                u32 p = ((u32)tidx) << 1;
                if (p + 1u < BPE_DICT_BYTES && sp + 2u <= 16u) {
                    stk[sp++] = dict[p + 1u];
                    stk[sp++] = dict[p];
                    continue;
                }
            }
            if (w >= cap) return w;
            out[w++] = c;
        }
    }
    return w;
}

/* Look up `__LANG_ASCII__` inside a validated LNG1 pack (`0` if absent). */
static u32 read_pack_label(const KrxApiTable* api, const u8* path, u8 plen,
                           const u8* hdr, u8* out, u32 cap) {
    u32 cnt = r16(hdr + 6);
    if (!cnt) return 0;
    u8 is_bpe = (hdr[13] & LANG_FLAG_BPE) != 0;
    u32 idx_base = is_bpe ? (16u + BPE_DICT_BYTES) : 16u;
    u32 lo = 0, hi = cnt;
    u8 ent[8];
    u8 found = 0;
    while (lo < hi) {
        u32 mid = (lo + hi) >> 1;
        if (krx_fs_read_at(api, path, plen, idx_base + (mid << 3), ent, 8) != 8) return 0;
        u32 h = r32_le(ent);
        if (h == LANG_ASCII_HASH) { found = 1; break; }
        if (h < LANG_ASCII_HASH) lo = mid + 1u; else hi = mid;
    }
    if (!found || !ent[7]) return 0;
    u32 n = ent[7];
    u32 soff = (u32)r16(ent + 4) | ((u32)ent[6] << 16);
    u32 off = idx_base + (cnt << 3) + soff;
    if (is_bpe) {
        if (n > 32u) return 0;
        u8* dict = g.scratch;
        u8* raw = g.scratch + BPE_DICT_BYTES;
        if (krx_fs_read_at(api, path, plen, 16u, dict, BPE_DICT_BYTES) != BPE_DICT_BYTES) return 0;
        if (krx_fs_read_at(api, path, plen, off, raw, (u16)n) != n) return 0;
        return bpe_expand(dict, raw, n, out, cap);
    }
    if (n > cap) n = cap;
    return (krx_fs_read_at(api, path, plen, off, out, (u16)n) == n) ? n : 0;
}

static void set_title(const KrxApiTable* api) {
    KrxStatusBar sb;
    u8* p = (u8*)&sb;
    for (u32 i = 0; i < sizeof(sb); i++) p[i] = 0;
    sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_DIVIDER | KRX_STATUS_CUSTOM_TITLE;
    cpy((u8*)sb.title, (const u8*)"Language", 8);
    krx_call(api, OP_UI_MODAL, SUB_UI_MODAL_SET_BAR, (u32)&sb, 0);
}

static void init_scan(const KrxApiTable* api) {
    g.count = 0;
    g.sel = 0;
    g.top = 0;
    g.active_idx = 0;
    g.cur_active = 0;
    g.scan_done = 0;
    g.scan_off = 0;
    g.cur_path[0] = 0;

    u8* cfg = g.scratch;
    if (krx_fs_read(api, (const u8*)"/pref/system.cfg", 16, cfg, SYS_CFG_LEN) >= SYS_CFG_LEN) {
        g.cur_active = cfg[OFF_ACTIVE];
        cpy(g.cur_path, cfg + OFF_PATH, 31);
        g.cur_path[31] = 0;
    }

    LangEntry* en = &g.items[g.count++];
    en->file[0] = 0;
    cpy(en->label, (const u8*)"English", 8);
    set_title(api);
}

/* Scan up to 2 directory entries per tick so the progress bar animates smoothly with 0 lag. */
static void scan_step(const KrxApiTable* api) {
    KrxDirEntry de;
    u8 full[32];
    u8 hdr[16];

    for (u32 step = 0; step < 2u && !g.scan_done; step++) {
        if (g.count >= MAX_LANGS) {
            g.scan_done = 1;
            break;
        }
        KrxFsReq r;
        r.path = (const u8*)"/user/lang"; r.buf = (u8*)&de; r.offset = g.scan_off;
        r.len = 1; r.path_len = 10; r.extra = 0;
        if (krx_call(api, OP_FS_READ, SUB_FS_READ_LIST_DIR, (u32)&r, 0) == 0) {
            g.scan_done = 1;
            break;
        }
        g.scan_off++;
        if (de.is_dir) continue;
        u32 nlen = slen(de.name, 19);
        if (!is_lng(de.name, nlen)) continue;

        build_lang_path(full, de.name, nlen);
        u32 flen = slen(full, 31);
        if (krx_fs_read_at(api, full, (u8)flen, 0, hdr, 16) != 16) continue;
        if (r32_be(hdr) != LNG1_IDENT || r16(hdr + 4) < 0x0100u) continue;

        LangEntry* e = &g.items[g.count];
        cpy(e->file, de.name, nlen);
        e->file[nlen] = 0;

        u32 ln = read_pack_label(api, full, (u8)flen, hdr, e->label, 17u);
        if (ln > 0) {
            e->label[ln] = 0;
        } else {
            u32 stem = nlen - 4u;
            if (stem > 17u) stem = 17u;
            cpy(e->label, de.name, stem);
            e->label[stem] = 0;
            if (e->label[0] >= 'a' && e->label[0] <= 'z') e->label[0] -= 32u;
        }

        if (g.cur_active && slen(g.cur_path, 31) == flen && eq_bytes(g.cur_path, full, flen)) {
            g.active_idx = g.count;
            g.sel = g.count;
        }
        g.count++;
    }
    if (g.scan_done && g.sel >= VISIBLE_ROWS) {
        g.top = g.sel - (VISIBLE_ROWS - 1u);
    }
}

static void step_sel(i8 dir) {
    if (g.count <= 1u) return;
    if (dir < 0) {
        g.sel = (g.sel == 0) ? (g.count - 1u) : (g.sel - 1u);
    } else {
        g.sel = (g.sel + 1u >= g.count) ? 0u : (g.sel + 1u);
    }
    if (g.sel < g.top) g.top = g.sel;
    if (g.sel >= g.top + VISIBLE_ROWS) g.top = g.sel - (VISIBLE_ROWS - 1u);
}

/* Materialize selected .lng pack as an uncompressed flat LNG1 table at /sys/lang.active
 * so resident firmware needs 0 BPE code (~500 B Flash, 4 B .bss, 0 B Zone A SRAM). */
static void materialize_active_pack(const KrxApiTable* api, const u8* src_path, u8 plen) {
    u8 hdr[16];
    if (krx_fs_read_at(api, src_path, plen, 0, hdr, 16) != 16) return;
    u32 cnt = r16(hdr + 6);
    u8 is_bpe = (hdr[13] & LANG_FLAG_BPE) != 0;
    if (!cnt) return;
    if (!is_bpe) {
        /* Already uncompressed: byte-copy so firmware only ever binds /sys/lang.active. */
        u32 total = krx_fs_size(api, src_path, plen);
        if (krx_fs_write(api, (const u8*)"/sys/lang.active", 16, hdr, 16) != 0u) return;
        for (u32 off = 16u; off < total;) {
            u32 n = total - off;
            if (n > 64u) n = 64u;
            if (krx_fs_read_at(api, src_path, plen, off, g.out_pool, (u16)n) != n) return;
            krx_fs_append(api, (const u8*)"/sys/lang.active", 16, g.out_pool, (u16)n);
            off += n;
        }
        return;
    }
    u8* dict = g.scratch;
    if (krx_fs_read_at(api, src_path, plen, 16u, dict, BPE_DICT_BYTES) != BPE_DICT_BYTES) return;
    u32 src_idx_base = 16u + BPE_DICT_BYTES;
    u32 src_pool_base = src_idx_base + (cnt << 3);

    /* Pass 1: write uncompressed 16 B header + rebuilt 8 B index entries. */
    hdr[13] &= (u8)~LANG_FLAG_BPE;
    if (krx_fs_write(api, (const u8*)"/sys/lang.active", 16, hdr, 16) != 0u) return;

    u32 dst_soff = 0;
    u8 ent[8];
    u8 raw[64];
    for (u32 i = 0; i < cnt; i++) {
        if (krx_fs_read_at(api, src_path, plen, src_idx_base + (i << 3), ent, 8) != 8) return;
        u32 n = ent[7];
        u32 soff = (u32)r16(ent + 4) | ((u32)ent[6] << 16);
        u32 dec_len = 0;
        if (n > 0 && n <= 64u &&
            krx_fs_read_at(api, src_path, plen, src_pool_base + soff, raw, (u16)n) == n) {
            dec_len = bpe_expand(dict, raw, n, g.out_pool, 64u);
        }
        ent[4] = (u8)dst_soff;
        ent[5] = (u8)(dst_soff >> 8);
        ent[6] = (u8)(dst_soff >> 16);
        ent[7] = (u8)dec_len;
        krx_fs_append(api, (const u8*)"/sys/lang.active", 16, ent, 8);
        dst_soff += dec_len;
    }
    /* Pass 2: append expanded UTF-8 strings into the flat string pool. */
    for (u32 i = 0; i < cnt; i++) {
        if (krx_fs_read_at(api, src_path, plen, src_idx_base + (i << 3), ent, 8) != 8) return;
        u32 n = ent[7];
        u32 soff = (u32)r16(ent + 4) | ((u32)ent[6] << 16);
        if (n > 0 && n <= 64u &&
            krx_fs_read_at(api, src_path, plen, src_pool_base + soff, raw, (u16)n) == n) {
            u32 dec_len = bpe_expand(dict, raw, n, g.out_pool, 64u);
            if (dec_len > 0) {
                krx_fs_append(api, (const u8*)"/sys/lang.active", 16, g.out_pool, (u16)dec_len);
            }
        }
    }
}

static void apply_selection(const KrxApiTable* api) {
    if (!g.scan_done || g.sel >= g.count) return;
    if (g.sel == 0) {
        krx_call(api, OP_FS_META, SUB_FS_META_REMOVE, (u32)"/sys/lang.active", 16u);
    } else {
        u8 full[32];
        const LangEntry* e = &g.items[g.sel];
        build_lang_path(full, e->file, slen(e->file, 19));
        materialize_active_pack(api, full, (u8)slen(full, 31));
    }
    u8* cfg = g.scratch;
    if (krx_fs_read(api, (const u8*)"/pref/system.cfg", 16, cfg, SYS_CFG_LEN) < SYS_CFG_LEN) {
        krx_ui_show_toast(api, (const u8*)"Config error", 12, 1000);
        return;
    }
    if (g.sel == 0) {
        cfg[OFF_ACTIVE] = 0;
    } else {
        cfg[OFF_ACTIVE] = 1;
        for (u32 i = 0; i < 32u; i++) cfg[OFF_PATH + i] = 0;
        const LangEntry* e = &g.items[g.sel];
        build_lang_path(cfg + OFF_PATH, e->file, slen(e->file, 19));
    }
    u32 crc = (u32)krx_call(api, OP_SYS_QUERY, SUB_SYS_QUERY_CRC32, (u32)cfg, OFF_CRC);
    cfg[OFF_CRC]     = (u8)crc;
    cfg[OFF_CRC + 1] = (u8)(crc >> 8);
    cfg[OFF_CRC + 2] = (u8)(crc >> 16);
    cfg[OFF_CRC + 3] = (u8)(crc >> 24);
    /* Op::FsWrite returns 0 (Status::Ok) on success. */
    if (krx_fs_write(api, (const u8*)"/pref/system.cfg", 16, cfg, SYS_CFG_LEN) == 0u) {
        krx_call(api, OP_SYS_QUERY, SUB_SYS_QUERY_RELOAD, 0u, 0u);
        g.active_idx = g.sel;
        krx_ui_show_toast(api, g.items[g.sel].label, (u8)slen(g.items[g.sel].label, 17), 900);
    } else {
        krx_ui_show_toast(api, (const u8*)"Save failed", 11, 1000);
    }
}

static void render(const KrxApiTable* api) {
    krx_clear(api);
    if (!g.scan_done) {
        u8 pct = (u8)((g.scan_off * 8u) < 92u ? (10u + g.scan_off * 8u) : 92u);
        krx_draw_str_align(api, 64, 28, (const u8*)"Loading languages...", 20,
                           KRX_FONT_MUMATRIX, COLOR_FILL, KRX_ALIGN_CENTER);
        krx_ui_draw_progress_bar(api, 24, 36, 80, 7, pct, 1);
        return;
    }
    for (u8 i = 0; i < VISIBLE_ROWS && (g.top + i) < g.count; i++) {
        u8 idx = g.top + i;
        const LangEntry* e = &g.items[idx];
        KrxWidget w;
        u8* wp = (u8*)&w;
        for (u32 k = 0; k < sizeof(w); k++) wp[k] = 0;
        w.y = (i16)(LIST_Y + i * ROW_H);
        w.h = ROW_H;
        w.a = (idx == g.sel) ? 1u : 0u; /* ROW_SELECTED */
        w.b = KRX_ICON_FONT;
        w.p0 = e->label;
        w.len0 = (u16)slen(e->label, 17);
        if (idx == g.active_idx) {
            w.p1 = (const u8*)"Active";
            w.len1 = 6;
        }
        krx_call(api, OP_UI_WIDGET, KRX_WIDGET_MENU_ITEM, (u32)&w, 0);
    }
    if (g.count > VISIBLE_ROWS) {
        krx_ui_draw_scrollbar(api, 125, LIST_Y, VISIBLE_ROWS * ROW_H, g.top, g.count, VISIBLE_ROWS);
    }
}

__attribute__((section(".text.entry")))
u32 krx_entry(u32 op, const KrxApiTable* api, void* param) {
    if (!api) return 0;
    if (op == KRX_OP_START) {
        init_scan(api);
        return 1;
    }
    if (op == KRX_OP_RENDER) {
        render(api);
        return 1;
    }
    if (op == KRX_OP_EVENT && param) {
        const KrxEvent* ev = (const KrxEvent*)param;
        if (ev->kind == KRX_EV_TICK) {
            if (!g.scan_done) {
                scan_step(api);
                return 1;
            }
            return 0;
        }
        if (ev->kind == KRX_EV_ENCODER) {
            step_sel(((i32)ev->payload < 0) ? -1 : 1);
            return 1;
        }
        if (ev->kind == KRX_EV_KEY && (ev->payload == 0u || ev->payload == 2u)) {
            if (ev->key == KEY_EXIT) return 0;
            if (!g.scan_done) return 0;
            if (ev->key == KEY_UP || ev->key == KEY_2) { step_sel(-1); return 1; }
            if (ev->key == KEY_DOWN || ev->key == KEY_8) { step_sel(1); return 1; }
            if (ev->payload == 0u && (ev->key == KEY_MENU || ev->key == KEY_5)) { apply_selection(api); return 1; }
        }
    }
    return 0;
}
