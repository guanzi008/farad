/*
 * Kern OS Boot Splash & Startup Jingle Module (`/apps/splash.mod`)
 *
 * Canonical ABI v5 zero-resident-ROM boot splash & polyphonic startup jingle engine:
 *   - Uses `krx_fs_size` + `krx_fs_read_at` (single-syscall per ANIM frame), `krx_sys_info`,
 *     `krx_prop_get/set`, `krx_get_framebuffer`, `krx_commit_fb`, `krx_play_tone`, `krx_key_matrix`
 *   - Raw 1024/1032 B ST7565 VRAM, PackBits RLE, and `ANIM` v1 (raw, PackBits, XOR-delta)
 *   - Branded procedural fallback displaying KERN OS, owner callsign, resolved model, and battery %
 *   - Transitions: Instant (0), Bayer 4x4 Dither (1), Invert Dissolve (2), Curtain Wipe (3),
 *     Center Reveal (4), Slide Up (5) — played over <= 500 ms, then the finished image is held
 *   - Settings integration is purely declarative (`krx.toml`): `settings.splash` shows the Boot
 *     Splash / Startup Chime rows only while this module is installed; `settings.display`
 *     adds a "Test Splash" row that launches this module as a live preview.
 *   - Non-blocking boot jingle sequencer: custom KT v1 files (`/pref/audio.cfg`) + 4 built-in presets
 *   - Edge-triggered key-skip that cleanly silences audio without false-skipping held boot keys
 */
#include "krx.h"

u32 krx_main(u32 op, const KrxApiTable* api, const void* arg);

__attribute__((visibility("default"), naked, section(".text.entry")))
void _start(void) {
    __asm__ volatile("push {lr}\n bl krx_main\n pop {pc}\n");
}

/* Boot launch argument (firmware `boot::orchestration`): bit 31 = cold boot, bit 0 = visual.
 * Anything else is a Settings hook launch (`(arg << 16) | hook_id`) -> live preview. */
#define SPLASH_ARG_BOOT   0x80000000u
#define SPLASH_ARG_VISUAL 1u

typedef struct {
    u16 freq_hz;
    u16 dur_ms;
} SplashNote;

static u8 g_base_vram[1024];
static u8 g_work[1032];
static SplashNote g_notes[24];

static void copy_bytes(u8* dst, const u8* src, u32 n) {
    for (u32 i = 0u; i < n; i++) {
        dst[i] = src[i];
        __asm__ volatile("" ::: "memory");
    }
}

static u32 trimmed_len(const u8* s, u32 max_len) {
    u32 n = 0u;
    while (n < max_len && s[n] != 0u) n++;
    while (n > 0u && s[n - 1u] == ' ') n--;
    return n;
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

static u32 pct_to_dec(u32 v, u8* out) {
    u32 n = 0u;
    if (v >= 100u) { out[n++] = '1'; v -= 100u; }
    if (n > 0u || v >= 10u) {
        u8 d = 0u;
        while (v >= 10u) { v -= 10u; d++; }
        out[n++] = (u8)('0' + d);
    }
    out[n++] = (u8)('0' + v);
    return n;
}

static void draw_default_banner(const KrxApiTable* api) {
    krx_clear(api);
    krx_draw_rect(api, 4, 8, 120, 48, COLOR_FILL);
    krx_clear_corners(api, 4, 8, 120, 48);
    krx_draw_str_align(
        api, 64, 28, (const u8*)"KERN OS", 7u, KRX_FONT_MUMATRIX, COLOR_FILL, KRX_ALIGN_CENTER
    );
    krx_fill_rect(api, 18, 34, 92, 1, COLOR_FILL);

    /* Subtitle: owner callsign (/pref/system.cfg) + resolved model via canonical krx_sys_info() */
    u8 sub[28];
    u32 slen = 0u;
    if (krx_fs_read_at(api, (const u8*)"/pref/system.cfg", 16u, 12u, g_work, 12u) == 12u) {
        u32 olen = trimmed_len(g_work, 12u);
        copy_bytes(sub, g_work, olen);
        slen = olen;
    }
    KrxSysInfo* si = (KrxSysInfo*)g_work;
    if (krx_sys_info(api, si) == 0u) {
        u32 mlen = trimmed_len(si->model, 16u);
        if (slen > 0u && mlen > 0u && slen + 3u < 28u) {
            sub[slen++] = ' ';
            sub[slen++] = '-';
            sub[slen++] = ' ';
        }
        u32 avail = 28u - slen;
        if (mlen > avail) mlen = avail;
        copy_bytes(&sub[slen], si->model, mlen);
        slen += mlen;
    }
    if (slen > 0u) {
        krx_draw_str_align(api, 64, 46, sub, slen, KRX_FONT_TOMTHUMB, COLOR_FILL, KRX_ALIGN_CENTER);
    }

    /* Live battery percentage micro-badge */
    u32 pct = krx_prop_get(api, KRX_PROP_BATT_PCT);
    if (pct > 100u) pct = 100u;
    u8 bstr[5];
    u32 bl = pct_to_dec(pct, bstr);
    bstr[bl++] = '%';
    krx_draw_str_align(api, 119, 17, bstr, bl, KRX_FONT_TOMTHUMB, COLOR_FILL, KRX_ALIGN_RIGHT);
}

static void apply_effect(u8* fb, const u8* base, u8 anim_type, u8 step) {
    static const u8 bayer4[16] = { 0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5 };
    if (anim_type == 0u || step >= 16u) {
        copy_bytes(fb, base, 1024u);
        return;
    }
    if (anim_type == 5u) { /* Slide Up: image rises from below the panel */
        u32 off = (u32)(16u - step) * 4u;
        u32 pg = off >> 3;
        u32 sh = off & 7u;
        for (u32 p = 0u; p < 8u; p++) {
            for (u32 x = 0u; x < 128u; x++) {
                u32 v = 0u;
                if (p >= pg) v = (u32)base[(p - pg) * 128u + x] << sh;
                if (sh != 0u && p > pg) v |= (u32)base[(p - pg - 1u) * 128u + x] >> (8u - sh);
                fb[p * 128u + x] = (u8)v;
            }
        }
        return;
    }
    if (anim_type == 4u) { /* Center Reveal: opens outward from the vertical centre line */
        u32 lo = 64u - (u32)step * 4u;
        u32 hi = 64u + (u32)step * 4u;
        for (u32 p = 0u; p < 8u; p++) {
            u32 row = p * 128u;
            for (u32 x = 0u; x < 128u; x++) fb[row + x] = (x >= lo && x < hi) ? base[row + x] : 0u;
        }
        return;
    }
    if (anim_type == 3u) {
        u32 sweep = (u32)step * 8u;
        for (u32 p = 0u; p < 8u; p++) {
            u32 row = p * 128u;
            for (u32 x = 0u; x < 128u; x++) fb[row + x] = (x < sweep) ? base[row + x] : 0u;
        }
        return;
    }
    if (anim_type == 2u) {
        u8 inv = (step < 8u) ? 0xFFu : 0x00u;
        for (u32 i = 0u; i < 1024u; i++) fb[i] = base[i] ^ inv;
        return;
    }
    /* Ordered dither: pixel (x, y) lights once `step` exceeds bayer4[(y & 3) * 4 + (x & 3)]. */
    u8 col_mask[4];
    for (u32 c = 0u; c < 4u; c++) {
        u8 m = 0u;
        for (u32 r = 0u; r < 4u; r++) {
            if (step > bayer4[r * 4u + c]) m |= (u8)(1u << r);
        }
        col_mask[c] = (u8)(m | (m << 4));
    }
    for (u32 i = 0u; i < 1024u; i++) fb[i] = (u8)(base[i] & col_mask[i & 3u]);
}

static u32 load_jingle(const KrxApiTable* api, u8 mode, SplashNote* out, u32 max_notes) {
    static const SplashNote preset_chime[4] = {
        { 523u, 70u }, { 659u, 70u }, { 784u, 70u }, { 1047u, 140u }
    };
    static const SplashNote preset_nokia[5] = {
        { 1319u, 80u }, { 1175u, 80u }, { 740u, 130u }, { 831u, 130u }, { 1109u, 160u }
    };
    static const SplashNote preset_chirp[3] = {
        { 880u, 45u }, { 1320u, 45u }, { 1760u, 90u }
    };
    static const SplashNote preset_gb[2] = {
        { 1047u, 75u }, { 2093u, 220u }
    };

    if (mode == 0u || krx_prop_get(api, KRX_PROP_VOLUME) == 0u) return 0u;

    /* Read only jingle_path (offset 44..76) from /pref/audio.cfg via ABI offset read */
    if (krx_fs_read_at(api, (const u8*)"/pref/audio.cfg", 15u, 44u, g_work, 32u) == 32u) {
        u8 plen = (u8)trimmed_len(g_work, 32u);
        if (plen > 0u && krx_fs_size(api, g_work, plen) >= 8u) {
            u8* kt = &g_work[64];
            u32 kn = krx_fs_read_at(api, g_work, plen, 0u, kt, 100u);
            if (kn >= 8u && kt[0] == 'K' && kt[1] == 'T' && kt[2] == 1u) {
                u32 cnt = kt[3];
                if (cnt > max_notes) cnt = max_notes;
                if (4u + cnt * 4u <= kn) {
                    for (u32 i = 0u; i < cnt; i++) {
                        u32 o = 4u + i * 4u;
                        out[i].freq_hz = (u16)(((u16)kt[o] << 8) | kt[o + 1u]);
                        out[i].dur_ms  = (u16)(((u16)kt[o + 2u] << 8) | kt[o + 3u]);
                    }
                    return cnt;
                }
            }
        }
    }

    const SplashNote* src = preset_chime;
    u32 cnt = 4u;
    if (mode == 2u) { src = preset_nokia; cnt = 5u; }
    else if (mode == 3u) { src = preset_chirp; cnt = 3u; }
    else if (mode == 4u) { src = preset_gb; cnt = 2u; }
    if (cnt > max_notes) cnt = max_notes;
    for (u32 i = 0u; i < cnt; i++) {
        out[i].freq_hz = src[i].freq_hz;
        out[i].dur_ms = src[i].dur_ms;
        __asm__ volatile("" ::: "memory");
    }
    return cnt;
}

static u8 step_anim_frame(
    const KrxApiTable* api,
    const u8* path,
    u8 plen,
    u32 file_sz,
    u8 codec,
    u16 idx,
    u32* off_io,
    u8* fb
) {
    u32 off = *off_io;
    if (off >= file_sz) return 0u;
    if (codec == 0u) {
        if (krx_fs_read_at(api, path, plen, off, fb, 1024u) != 1024u) return 0u;
        *off_io = off + 1024u;
        return 1u;
    }
    /* Single-syscall read of [u16 len][payload] (up to 1026 B) avoids 2x KernFS path walks */
    u32 avail = file_sz - off;
    if (avail > 1026u) avail = 1026u;
    u32 got = krx_fs_read_at(api, path, plen, off, g_work, (u16)avail);
    if (got < 2u) return 0u;
    u32 flen = (u32)((u16)g_work[0] | ((u16)g_work[1] << 8));
    if (flen == 0u || flen > 1024u || 2u + flen > got) return 0u;
    *off_io = off + 2u + flen;
    if (codec == 2u && idx > 0u) {
        u32 n = packbits_decode(&g_work[2], flen, g_base_vram, 1024u);
        for (u32 i = 0u; i < n; i++) fb[i] ^= g_base_vram[i];
        return (n > 0u) ? 1u : 0u;
    }
    return (packbits_decode(&g_work[2], flen, fb, 1024u) > 0u) ? 1u : 0u;
}

static void load_static_splash(const KrxApiTable* api, const u8* path, u8 plen, u32 fsz, u8* fb) {
    if (plen > 0u && fsz > 0u && fsz <= 1032u) {
        u32 n = krx_fs_read_at(api, path, plen, 0u, g_work, (u16)fsz);
        if (n == 1024u || n == 1032u) {
            copy_bytes(g_base_vram, &g_work[n - 1024u], 1024u);
            return;
        }
        if (n > 0u && packbits_decode(g_work, n, g_base_vram, 1024u) >= 1024u) {
            return;
        }
    }
    draw_default_banner(api);
    copy_bytes(g_base_vram, fb, 1024u);
}

u32 krx_main(u32 op, const KrxApiTable* api, const void* arg) {
    static const u16 dur_ms_lut[5] = { 0u, 500u, 1000u, 2000u, 3000u };

    if (op != KRX_OP_START) return 0u;
    u32 start_arg = (u32)arg;
    u8 is_boot = ((start_arg & SPLASH_ARG_BOOT) != 0u) ? 1u : 0u;

    /* Cold boot honours the stored settings; a Settings preview always shows the splash. */
    u8 show_visual = is_boot
        ? (((start_arg & SPLASH_ARG_VISUAL) != 0u) ? (u8)krx_prop_get(api, KRX_PROP_BOOT_SPLASH_MODE) : 0u)
        : 1u;
    u8 anim_type = (u8)krx_prop_get(api, KRX_PROP_BOOT_SPLASH_ANIM);
    u8 dur_idx = (u8)krx_prop_get(api, KRX_PROP_BOOT_SPLASH_DURATION);
    if (!is_boot && dur_idx == 0u) dur_idx = 2u;
    u32 target_ms = (show_visual != 0u && dur_idx < 5u) ? (u32)dur_ms_lut[dur_idx] : 0u;
    /* The transition plays over at most half the duration (<= 500 ms); the rest holds the image. */
    u32 trans_ms = target_ms >> 1;
    if (trans_ms > 500u) trans_ms = 500u;

    u8 jingle_mode = (u8)krx_prop_get(api, KRX_PROP_BOOT_JINGLE);
    u32 note_cnt = load_jingle(api, jingle_mode, g_notes, 24u);
    if (target_ms == 0u && note_cnt == 0u) return 0u;

    u8 splash_path[32];
    u8 path_len = 0u;
    u32 file_sz = 0u;
    u8 is_anim = 0u;
    u8 anim_codec = 0u;
    u16 anim_frames = 1u;
    u32 anim_ms = 60u;
    u8* fb = (target_ms > 0u) ? krx_get_framebuffer(api) : (u8*)0;

    if (fb) {
        if (krx_fs_read_at(api, (const u8*)"/pref/display.cfg", 17u, 16u, g_work, 32u) == 32u) {
            path_len = (u8)trimmed_len(g_work, 32u);
            copy_bytes(splash_path, g_work, path_len);
            if (path_len > 0u) file_sz = krx_fs_size(api, splash_path, path_len);
        }
        if (file_sz >= 16u
            && krx_fs_read_at(api, splash_path, path_len, 0u, g_work, 16u) == 16u
            && g_work[0] == 'A' && g_work[1] == 'N' && g_work[2] == 'I' && g_work[3] == 'M'
            && g_work[4] == 1u && g_work[5] <= 2u) {
            is_anim = 1u;
            anim_codec = g_work[5];
            anim_frames = (u16)((u16)g_work[6] | ((u16)g_work[7] << 8));
            if (anim_frames == 0u) anim_frames = 1u;
            anim_ms = (u32)((u16)g_work[8] | ((u16)g_work[9] << 8));
            if (anim_ms < 30u) anim_ms = 30u;
            if (anim_ms > 1000u) anim_ms = 1000u;
        }
        if (!is_anim) {
            load_static_splash(api, splash_path, path_len, file_sz, fb);
        }
    }

    u32 start_ms = krx_ticks_ms(api);
    u32 cur_frame = (anim_type != 0u) ? 0u : 15u;
    u16 anim_idx = 0u;
    u32 anim_off = 16u;
    u32 next_anim_ms = 0u;
    u32 note_idx = 0u;
    u32 next_note_ms = 0u;
    u32 held_at_start = krx_key_matrix(api);
    u8 lit = 0u;

    for (;;) {
        u32 elapsed = krx_ticks_ms(api) - start_ms;

        if (note_idx < note_cnt && elapsed >= next_note_ms) {
            u16 f = g_notes[note_idx].freq_hz;
            u16 d = g_notes[note_idx].dur_ms;
            if (d < 15u) d = 15u;
            if (f > 0u) krx_play_tone(api, f, d);
            next_note_ms = elapsed + (u32)d + 12u;
            note_idx++;
        }

        if (fb) {
            u8 drew = 0u;
            if (is_anim) {
                if (elapsed >= next_anim_ms) {
                    drew = step_anim_frame(
                        api, splash_path, path_len, file_sz, anim_codec, anim_idx, &anim_off, fb
                    );
                    anim_idx++;
                    if (anim_idx >= anim_frames || anim_off >= file_sz) {
                        anim_idx = 0u;
                        anim_off = 16u;
                    }
                    next_anim_ms = elapsed + anim_ms;
                }
            } else if (cur_frame < 16u) {
                u32 nf_ms = lit ? ((trans_ms * cur_frame) >> 4) : 0u;
                if (elapsed >= nf_ms) {
                    cur_frame++;
                    apply_effect(fb, g_base_vram, anim_type, (u8)cur_frame);
                    drew = 1u;
                }
            }
            if (drew) {
                krx_commit_fb(api);
                if (!lit) {
                    lit = 1u;
                    krx_prop_set(api, KRX_PROP_BL_WAKE, 1u);
                }
            }
        }

        u8 visual_done = (target_ms == 0u) || (elapsed >= target_ms);
        u8 audio_done = (note_idx >= note_cnt) && (elapsed >= next_note_ms);
        if (visual_done && audio_done) break;

        u32 cur_keys = krx_key_matrix(api);
        held_at_start &= cur_keys;
        if ((cur_keys & ~held_at_start) != 0u) {
            if (note_cnt > 0u) krx_play_tone(api, 0u, 1u);
            break;
        }
        krx_delay_ms(api, 8u);
    }
    /* A preview returns 0 so the OS closes it and Settings resumes. */
    return is_boot;
}
