# `assets/` — fonts, icons and localization

<sub><a href="../README.md">← Back to Farad</a></sub>

Source assets compiled by `./farad media` (`tools/pack_media.py`) into binary packs stored on the radio's external flash, outside MCU ROM.

| Path | Contents |
|---|---|
| [`fonts/`](fonts/) | Source pixel fonts (BDF and generated Tiny5 extended set) |
| [`icons/`](icons/) | ASCII icon catalogs compiled to 1-bit `.icn` packs |
| [`lang/`](lang/) | TOML string catalogs, one per language |
| [`media/`](media/) | Compiled `.fnt`, `.icn` and `.lng` packs embedded by firmware and tests (do not edit by hand; rebuild with `./farad media`) |

## Localization

Farad supports **13 languages** (built-in English plus 12 TOML string catalogs in [`lang/`](lang/)) compiled with pixel fonts and icon catalogs by `./farad media` (`tools/pack_media.py`):

| Script | Languages |
|---|---|
| Latin | English (`en`), German (`de`), Spanish (`es`), French (`fr`), Italian (`it`), Dutch (`nl`), Polish (`pl`), Portuguese (`pt`) |
| Cyrillic | Russian (`ru`), Ukrainian (`uk`) |
| Greek | Greek (`el`) |
| CJK | Japanese (`ja`), Chinese (`zh`) |

`./farad media` compiles:
- **`.fnt`** — Compact pixel font packs (`build-tiny5` for extended Latin/Cyrillic/Greek; `pack-bdf` for BDF 2.1 fonts including Fusion Pixel CJK, Ark Pixel, and Misaki).
- **`.icn`** — 1-bit pixel icon packs from ASCII catalogs (`icons/kern_apps_16.txt`).
- **`.lng`** — Binary localization packs validated against target `.fnt` glyph coverage (`check-lang`) with CRC verification (`inspect`).

To add a language: copy an existing file in `lang/`, translate the values (keys stay English), then run `./farad media check-lang` to confirm every glyph is covered by the target font.
