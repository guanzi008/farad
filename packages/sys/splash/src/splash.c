/*
 * Kern OS Boot Splash Module (`/apps/splash.mod`) — Zero-Resident-ROM Boot Splash Engine.
 *
 * Supports:
 *   - 1024 B / 1032 B raw ST7565 VRAM splashes (`/user/splash/*.raw`, `*.img`)
 *   - PackBits RLE static splashes (`/user/splash/*.rle`)
 *   - Animated `ANIM` v1 containers (codec 0 raw, codec 1 PackBits, codec 2 XOR-delta)
 *   - Procedural transitions (1 = Bayer dither reveal, 2 = invert dissolve, 3 = curtain wipe)
 *   - Instant key-skip and watchdog feeding via `krx_delay_ms`.
 */
#include "krx.h"

u32 krx_main(u32 op, const KrxApiTable* api, const void* arg);

__attribute__((visibility("default"), naked, section(".text.entry")))
void _start(void) {
    __asm__ volatile("push {lr}\n bl krx_main\n pop {pc}\n");
}

static u32 packbits_decode(const u8* src, u32 slen, u8* dst, u32 dlen) {
    u32 r = 0u, w = 0u;
    while (r < slen && w < dlen) {
        u8 h = src[r++];
        if (h < 128u) {
            u32 n = (u32)h + 1u;
            while (n-- > 0u && r < slen && w < dlen) dst[w++] = src[r++];
        } else if (h > 128u) {
            u32 n = 257u - (u32)h;
            if (r >= slen) break;
            u8 b = src[r++];
            while (n-- > 0u && w < dlen) dst[w++] = b;
        }
    }
    return w;
}

static u32 cstr_len(const u8* s, u32 max_len) {
    u32 n = 0u;
    while (n < max_len && s[n] != 0u) n++;
    return n;
}

static void draw_default_banner(const KrxApiTable* api) {
    krx_clear(api);
    krx_draw_rect(api, 4, 12, 120, 40, COLOR_FILL);
    krx_clear_corners(api, 4, 12, 120, 40);
    krx_draw_str_align(api, 64, 35, (const u8*)"KERN OS", 7u, KRX_FONT_MUMATRIX, COLOR_FILL, KRX_ALIGN_CENTER);
}

static void apply_effect(u8* fb, const u8* base, u8 anim_type, u8 step) {
    static const u8 bayer4[4] = { 0x0u, 0x8u, 0x2u, 0xAu };
    u32 i;
    if (anim_type == 0u || step >= 16u) {
        for (i = 0u; i < 1024u; i++) fb[i] = base[i];
        return;
    }
    if (anim_type == 3u) {
        u32 sweep = (u32)step * 8u;
        for (u32 p = 0u; p < 8u; p++) {
            u32 row = p * 128u;
            for (u32 x = 0u; x < 128u; x++) {
                fb[row + x] = (x < sweep) ? base[row + x] : 0u;
            }
        }
        return;
    }
    if (anim_type == 2u) {
        u8 inv = (step < 8u) ? 0xFFu : 0x00u;
        for (i = 0u; i < 1024u; i++) fb[i] = base[i] ^ inv;
        return;
    }
    /* anim_type == 1: 4x4 ordered Bayer dither reveal */
    for (u32 p = 0u; p < 8u; p++) {
        u32 row = p * 128u;
        for (u32 x = 0u; x < 128u; x++) {
            u8 v = base[row + x];
            u8 m = 0u;
            u8 bx = (u8)(x & 3u);
            for (u8 b = 0u; b < 8u; b++) {
                u8 thr = (u8)(bayer4[(b + bx) & 3u] + ((bx ^ b) & 3u));
                if (step > thr) m |= (u8)(1u << b);
            }
            fb[row + x] = (u8)(v & m);
        }
    }
}

u32 krx_main(u32 op, const KrxApiTable* api, const void* arg) {
    static const u16 dur_ms_lut[5] = { 0u, 500u, 1000u, 2000u, 3000u };
    static u8 base_vram[1024];
    static u8 work_buf[1032];

    if (op != KRX_OP_START) return 0u;

    u8 disp_cfg[64];
    u8 splash_path[32];
    u32 path_len = 0u;
    u8 anim_type = (u8)krx_prop_get(api, KRX_PROP_BOOT_SPLASH_ANIM);
    u8 dur_idx = (u8)krx_prop_get(api, KRX_PROP_BOOT_SPLASH_DURATION);
    u32 target_ms = (dur_idx < 5u) ? (u32)dur_ms_lut[dur_idx] : 1000u;
    if (target_ms == 0u) return 0u;

    if (krx_fs_read_at(api, (const u8*)"/pref/display.cfg", 17u, 0u, disp_cfg, 64u) >= 48u) {
        path_len = cstr_len(&disp_cfg[16], 32u);
        for (u32 i = 0u; i < path_len; i++) splash_path[i] = disp_cfg[16u + i];
    }

    u8* fb = krx_get_framebuffer(api);
    if (!fb) return 0u;

    u8 is_anim = 0u;
    u8 anim_codec = 0u;
    u16 anim_frames = 1u;
    u32 anim_ms = 60u;
    if (path_len > 0u) {
        u8 hdr[16];
        if (krx_fs_read_at(api, splash_path, path_len, 0u, hdr, 16u) == 16u
            && hdr[0] == 'A' && hdr[1] == 'N' && hdr[2] == 'I' && hdr[3] == 'M'
            && hdr[4] == 1u && hdr[5] <= 2u) {
            is_anim = 1u;
            anim_codec = hdr[5];
            anim_frames = (u16)((u16)hdr[6] | ((u16)hdr[7] << 8));
            if (anim_frames == 0u) anim_frames = 1u;
            anim_ms = (u32)((u16)hdr[8] | ((u16)hdr[9] << 8));
            if (anim_ms < 30u) anim_ms = 30u;
            if (anim_ms > 1000u) anim_ms = 1000u;
        }
    }

    if (!is_anim) {
        u8 loaded = 0u;
        if (path_len > 0u) {
            u32 n = krx_fs_read_at(api, splash_path, path_len, 0u, work_buf, 1032u);
            if (n == 1024u || n == 1032u) {
                u32 off = n - 1024u;
                for (u32 i = 0u; i < 1024u; i++) base_vram[i] = work_buf[off + i];
                loaded = 1u;
            } else if (n > 0u && packbits_decode(work_buf, n, base_vram, 1024u) >= 1024u) {
                loaded = 1u;
            }
        }
        if (!loaded) {
            draw_default_banner(api);
            for (u32 i = 0u; i < 1024u; i++) base_vram[i] = fb[i];
        }
    }

    u32 start_ms = krx_ticks_ms(api);
    u32 cur_frame = (anim_type != 0u) ? 0u : 15u;
    u16 anim_idx = 0u;
    u32 anim_off = 16u;
    u32 next_ms = 0u;
    u8 lit = 0u;
    (void)arg;

    for (;;) {
        u32 elapsed = krx_ticks_ms(api) - start_ms;
        u8 drew = 0u;
        if (is_anim) {
            if (elapsed >= next_ms) {
                if (anim_codec == 0u) {
                    if (krx_fs_read_at(api, splash_path, path_len, anim_off, fb, 1024u) == 1024u) {
                        anim_off += 1024u;
                        drew = 1u;
                    }
                } else {
                    u8 lb[2];
                    if (krx_fs_read_at(api, splash_path, path_len, anim_off, lb, 2u) == 2u) {
                        u32 flen = (u32)((u16)lb[0] | ((u16)lb[1] << 8));
                        if (flen > 1024u) flen = 1024u;
                        anim_off += 2u;
                        if (krx_fs_read_at(api, splash_path, path_len, anim_off, work_buf, flen) == flen) {
                            anim_off += flen;
                            if (anim_codec == 2u && anim_idx > 0u) {
                                u32 n = packbits_decode(work_buf, flen, base_vram, 1024u);
                                for (u32 i = 0u; i < n; i++) fb[i] ^= base_vram[i];
                                drew = (n > 0u);
                            } else {
                                drew = (packbits_decode(work_buf, flen, fb, 1024u) > 0u);
                            }
                        }
                    }
                }
                anim_idx++;
                if (anim_idx >= anim_frames) {
                    anim_idx = 0u;
                    anim_off = 16u;
                }
                next_ms = elapsed + anim_ms;
            }
        } else if (cur_frame < 16u) {
            u32 nf_ms = lit ? ((target_ms * cur_frame) >> 4) : 0u;
            if (elapsed >= nf_ms) {
                cur_frame++;
                apply_effect(fb, base_vram, anim_type, (u8)cur_frame);
                drew = 1u;
            }
        }

        if (drew) {
            krx_commit_frame(api);
            if (!lit) {
                lit = 1u;
                krx_prop_set(api, KRX_PROP_BL_WAKE, 1u);
            }
        }
        if (elapsed >= target_ms) break;
        if (krx_key_matrix(api) != 0u) break;
        krx_delay_ms(api, 8u);
    }
    return 1u;
}
