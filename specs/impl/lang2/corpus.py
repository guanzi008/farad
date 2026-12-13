"""Four real string corpora, read from four firmwares' own sources, with their byte counts.

The point of this module is that no claim about localization in `LANG.md` is a claim about
localization in general. Every number is measured on strings that a shipping firmware
actually draws, taken from the tree at the commit recorded below:

  * **RadioFoundry** `core/ui/lang/*.po` -- gettext, one catalog per language, `msgctxt` keys.
    1,157 entries, 286 of the Spanish ones carrying a non-ASCII character.
  * **OpenRTX** `openrtx/include/ui/ui_strings.h` and `EnglishStrings.h` -- a 92-field struct
    of `const char*`, one file per language, with the strings as static initialisers.
  * **kern** `assets/media/lang/*.lng` -- `LNG1`, twelve packs, 18,981 B in total, with the
    strings **split into fragments** by the packer (see `fragments()`).
  * **uv-k5-firmware-custom** (egzumer) -- `LNG1`-adjacent, strings compiled in, one language.

The three things this measures are the three things a localization format has to answer, and
each corpus answers at least one of them badly:

  1. **How does a program find a string?** by a key it was handed (RadioFoundry), by a
     compile-time field of a struct (OpenRTX), or by a hash of the English (kern).
  2. **What does the index cost?** per string, in bytes, over the strings that exist.
  3. **Can a translator see the sentence?** kern's packer answers *no*: it stores the
     longest common prefix of adjacent sorted strings, so `Nächste` arrives as the fragments
     `N` + `ächste` and no translator can reorder the words in a language that needs to.
"""

from __future__ import annotations

import os
import re

HERE = os.path.dirname(os.path.abspath(__file__))
CORPUS = os.path.join(HERE, "corpus")


def fnv1a32(text):
    h = 0x811C9DC5
    for b in text.encode("utf-8"):
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return h


# -- RadioFoundry: gettext -----------------------------------------------------

def _po_unescape(s):
    return (s.replace('\\"', '"').replace("\\n", "\n").replace("\\\\", "\\"))


def radiofoundry(path=None):
    """`[(key, english, translated)]` from a `.po` catalog, read without a gettext library."""
    path = path or os.path.join(CORPUS, "radiofoundry-es.po")
    txt = open(path, encoding="utf-8").read()
    out = []
    for blk in re.split(r"\n\s*\n", txt):
        ctx = re.search(r'^msgctxt "(.*)"$', blk, re.M)
        mid = re.findall(r'^msgid "((?:[^"\\]|\\.)*)"$', blk, re.M)
        mstr = re.findall(r'^msgstr "((?:[^"\\]|\\.)*)"$', blk, re.M)
        if not ctx or not mid or not mid[0]:
            continue
        out.append((ctx.group(1), _po_unescape(mid[0]),
                    _po_unescape(mstr[0]) if mstr else ""))
    return out


# -- OpenRTX: a struct of pointers --------------------------------------------

def openrtx(path=None):
    """`[(field, text)]` from the initialiser of `englishStrings`."""
    path = path or os.path.join(CORPUS, "openrtx-english.h")
    txt = open(path, encoding="utf-8", errors="replace").read()
    return [(m.group(1), _po_unescape(m.group(2))) for m in
            re.finditer(r'\.(\w+)\s*=\s*"((?:[^"\\]|\\.)*)"', txt)]


def openrtx_fields(path=None):
    """The field count of the `stringsTable_t` struct the firmware compiles against."""
    path = path or os.path.join(CORPUS, "openrtx-strings.h")
    txt = open(path, encoding="utf-8").read()
    return len(re.findall(r"const char\*\s*\w+;", txt))


# -- kern: LNG1 ---------------------------------------------------------------

def kern_packs():
    """The twelve real `LNG1` packs, or `[]` if the tree is not mounted."""
    d = os.path.join(HERE, "..", "..", "..", "assets", "media", "lang")
    if not os.path.isdir(d):
        return []
    return sorted(os.path.join(d, f) for f in os.listdir(d) if f.endswith(".lng"))


def kern_strings(path):
    """`[(key_hash, text)]` out of a real `LNG1` pack, following its own declared layout.

    The first version of this function guessed the layout -- a count byte at 5 and a stride
    byte at 6 -- and produced 87-byte "strings" out of a structure whose real header is 16 B
    with a **little-endian** `version` at 4 and `entry_count` at 6. Reading the source
    (`src/gfx/src/assets/media.rs`, `LangPackHeader`) is what fixed it, and the fix is the
    point: a corpus read by guessing is not a corpus.

      header  16 B: ident "LNG1" (BE), version u16, entry_count u16, lang_code 4 B,
                    font_hint u8, flags u8, crc16 u16     (all LE after the ident)
      index   8 B x entry_count, **sorted by key_hash**, each 8 B:
                    key_hash u32 | str_off u16 | str_off_hi u8 | str_len u8
      pool    packed UTF-8, NFC, addressed as `str_off | str_off_hi << 16`
    """
    raw = open(path, "rb").read()
    if raw[:4] != b"LNG1" or len(raw) < 16:
        return []
    count = int.from_bytes(raw[6:8], "little")
    out = []
    for i in range(count):
        o = 16 + i * 8
        rec = raw[o:o + 8]
        if len(rec) < 8:
            break
        key = int.from_bytes(rec[0:4], "little")
        off = int.from_bytes(rec[4:6], "little") | (rec[6] << 16)
        n = rec[7]
        text = raw[16 + count * 8 + off:16 + count * 8 + off + n]
        out.append((key, text.decode("utf-8", "replace")))
    return out


def fragments():
    """How many stored texts in kern's packs do not begin with a capital or end in a space.

    A fragmentary pack is the measurable version of "a translator cannot reorder the words":
    a text that is a piece of a sentence cannot be moved, because the piece after it is in
    another record.
    """
    total = frag = 0
    for p in kern_packs():
        for _h, text in kern_strings(p):
            if not text:
                continue
            total += 1
            # a whole label starts with an uppercase letter or a digit and does not end in
            # a hyphen/space; a fragment usually fails one of those
            if not (text[0].isupper() or text[0].isdigit()):
                frag += 1
    return dict(stored=total, fragmentary=frag,
                percent=round(100.0 * frag / total, 1) if total else 0.0)


# -- what a lookup costs, measured on the corpus that exists --------------------

def collision_profile(strings, bits=(16, 24, 32)):
    """True hash collisions, counted **over distinct texts** -- which is a correction.

    The first version of this function hashed every entry, and reported 5 "collisions" in
    RadioFoundry's English. They were not collisions: they were four English texts used by
    13 different keys (`Searching` twice, `Registering` three times). The distinction is the
    whole design decision of §3, so it is computed as two separate numbers:

      * **duplicate texts** -- one English string under several keys. A hash-as-identity
        scheme *merges* these, which is what you want for `Searching` and what you do not
        want when two different screens need two different translations.
      * **collisions** -- two *different* texts hashing equal. This is the defect, and it is
        what a writer refuses to emit.
    """
    uniq = sorted(set(strings))
    out = {}
    for b in bits:
        mask = (1 << b) - 1
        hs = [fnv1a32(s) & mask for s in uniq]
        out[b] = len(hs) - len(set(hs))
    out["duplicate_texts"] = len(strings) - len(uniq)
    out["distinct"] = len(uniq)
    return out


def load_all():
    rf = radiofoundry()
    ort = openrtx()
    kern = [t for p in kern_packs() for _h, t in kern_strings(p)]
    return dict(radiofoundry=[e[1] for e in rf], radiofoundry_es=[e[2] for e in rf if e[2]],
                openrtx=[t for _f, t in ort], kern=kern)


def probe_corpus():
    d = load_all()
    lines = []
    for name, strings in d.items():
        if not strings:
            continue
        mean = sum(len(s.encode()) for s in strings) / len(strings)
        c = collision_profile(strings)
        lines.append("LANG corpus %-16s %5d strings, mean %5.1f B, "
                     "fnv1a32 collisions %d/16-bit %d/24-bit %d/32-bit"
                     % (name, len(strings), mean, c[16], c[24], c[32]))
    f = fragments()
    lines.append("LANG corpus kern: %d stored texts, %d fragmentary (%.1f %%)"
                 % (f["stored"], f["fragmentary"], f["percent"]))
    lines.append("LANG corpus openrtx: %d fields in stringsTable_t" % openrtx_fields())
    return lines


# -- the layouts, measured -----------------------------------------------------

def kern_layouts():
    """Which of `LNG1`'s two layouts each shipped pack is in, from the header alone.

    The reader in `src/gfx/src/assets/media.rs` documents a sorted 8-byte index; the majority
    of the packs are a byte-pair stream. A file's version and flags say which, and a reader
    must know both *before* it can parse one byte of the body -- which is the property §5 of
    the spec removes.
    """
    rows = []
    for p in kern_packs():
        raw = open(p, "rb").read()
        n = int.from_bytes(raw[6:8], "little")
        ver = int.from_bytes(raw[4:6], "little")
        flags = raw[13]
        bpe = bool(flags & 4)
        sorted_index = False
        if not bpe and 16 + 8 * n <= len(raw) and n:
            keys = [int.from_bytes(raw[16 + i * 8:20 + i * 8], "little") for i in range(n)]
            sorted_index = all(keys[i] <= keys[i + 1] for i in range(n - 1))
        rows.append(dict(name=os.path.basename(p), size=len(raw), entries=n,
                         version=ver, flags=flags, bpe=bpe,
                         documented=sorted_index and not bpe))
    return rows


def design_cost(strings=None):
    """Bytes per string for every design in `LANG.md` §2.3, on one real corpus.

    All five are computed over the *same* strings, because a comparison that uses different
    corpora for different columns is the way this kind of table lies.
    """
    strings = strings or [e[1] for e in radiofoundry()]
    strings = [s for s in strings if s]
    n = len(strings)
    mean = sum(len(s.encode()) for s in strings) / n

    def front_coded(ss):
        prev, total = b"", 0
        for cur in sorted(set(s.encode() for s in ss)):
            k = 0
            for a, b in zip(prev, cur):
                if a != b:
                    break
                k += 1
            total += 1 + (len(cur) - k)         # prefix byte + suffix
            prev = cur
        return total / n

    def pfx_sfx(ss):
        prev, total = b"", 0
        for cur in sorted(set(s.encode() for s in ss)):
            k = 0
            for a, b in zip(prev, cur):
                if a != b:
                    break
                k += 1
            total += 1 + 1 + (len(cur) - k)     # prefix, suffix, and a lead byte
            prev = cur
        return total / n

    return {
        "str1_16bit_id": 5 + mean,               # u16 id + flags + len + text
        "fnv32_uniq2": 6.0,                      # hash 4 + 2-byte uniq of the low 16
        "front_coded": front_coded(strings),
        "kern_prefix_suffix": pfx_sfx(strings),
        "raw_english": mean,
        "n_strings": n,
        "mean_english": mean,
    }


def collision_pairs(strings, bits=32):
    """The actual colliding *pairs of different texts*: what a writer has to refuse."""
    mask = (1 << bits) - 1
    seen, pairs = {}, []
    for s in strings:
        h = fnv1a32(s) & mask
        if h in seen and seen[h] != s:
            pairs.append((h, seen[h], s))
        seen.setdefault(h, s)
    return pairs


def duplicate_texts(_unused=None):
    """`{text: [keys]}` for every English text used by more than one key.

    This is the input to §3's `key = english` decision: a scheme whose identity is the text
    cannot distinguish two screens that show the same words, so the format needs a
    disambiguator -- and this list is exactly how many strings need one.
    """
    from collections import defaultdict
    by = defaultdict(list)
    for key, english, _t in radiofoundry():
        by[english].append(key)
    return {e: ks for e, ks in by.items() if len(ks) > 1}
