//! Dynamic Filesystem Media Formats: External Icon Packs (`.icn`), Font Packs (`.fnt`),
//! and Localization Packs (`.lng`).
//!
//! Keeps non-essential icon kits, language fonts (Latin, Cyrillic, Greek, GSM-7, Japanese,
//! Chinese), and translation tables on external SPI Flash (`/user/icons/*.icn`, `/user/fonts/*.fnt`,
//! `/user/lang/*.lng`) instead of internal MCU Flash, while guaranteeing zero-heap $O(1)$ /
//! $O(\log N)$ streaming lookups and crisp built-in fallback glyphs (`□` or `?`).

use crate::draw;
use crate::icons::{FALLBACK_BOX_5, FALLBACK_BOX_8, FALLBACK_QMARK_5, FALLBACK_QMARK_8};
use crate::{Canvas, Color};

/// FourCC format identifier for binary icon packs (`"ICN1"`).
pub const FILE_ID_ICON_PACK: u32 = u32::from_be_bytes(*b"ICN1");
/// FourCC format identifier for binary external font packs (`"FNT1"`).
pub const FILE_ID_FONT_PACK: u32 = u32::from_be_bytes(*b"FNT1");
/// FourCC format identifier for binary localization packs (`"LNG1"`).
pub const FILE_ID_LANG_PACK: u32 = u32::from_be_bytes(*b"LNG1");

/// Flag bit in [`IconPackHeader::flags`]: byte 0 of each record stores variable pixel width `1..=8`,
/// followed by MSB-first row bytes (`1..=cell_h`).
pub const ICON_PACK_FLAG_VAR_WIDTH: u8 = 1 << 0;

/// Built-in visual fallback drawn when an external pack is missing or a glyph/icon ID is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FallbackStyle {
    /// Hollow tofu box `□` sized to the target cell.
    EmptyBox = 0,
    /// Boxed or standalone `?` indicator.
    QuestionMark = 1,
}

/// Declarative reference to a dynamically loaded filesystem icon (e.g. from `/user/icons/kern_kit.icn`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalIconRef<'a> {
    pub pack_path: &'a str,
    pub glyph_id: u16,
    pub fallback: FallbackStyle,
}

/// Declarative reference to a dynamically loaded filesystem font (e.g. `/user/fonts/tiny5.fnt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalFontRef<'a> {
    pub font_path: &'a str,
    pub fallback: FallbackStyle,
}

// ── Binary Icon Pack (`.icn`, FourCC `ICN1`) ──────────────────────────────────

/// 16-byte naturally-aligned header for flat binary icon packs (`.icn`).
///
/// Record payloads use exact power-of-two strides (`8`, `16`, or `32` bytes) so seeking is
/// `16 + ((id - base_id) << shift)` with zero integer division and clean KernFS sector alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct IconPackHeader {
    pub ident: u32,
    pub version: u16,
    pub count: u16,
    pub cell_w: u8,
    pub cell_h: u8,
    pub record_stride: u8,
    pub flags: u8,
    pub base_id: u16,
    pub crc16: u16,
}

const _: () = {
    assert!(core::mem::size_of::<IconPackHeader>() == 16);
    assert!(core::mem::align_of::<IconPackHeader>() == 4);
};

impl IconPackHeader {
    pub const SIZE: usize = 16;

    #[inline(always)]
    pub const fn from_bytes(b: &[u8; 16]) -> Self {
        Self {
            ident: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            version: u16::from_le_bytes([b[4], b[5]]),
            count: u16::from_le_bytes([b[6], b[7]]),
            cell_w: b[8],
            cell_h: b[9],
            record_stride: b[10],
            flags: b[11],
            base_id: u16::from_le_bytes([b[12], b[13]]),
            crc16: u16::from_le_bytes([b[14], b[15]]),
        }
    }

    /// Power-of-two shift `N` where `record_stride == 1 << N` (`8 -> 3`, `16 -> 4`, `32 -> 5`).
    #[inline(always)]
    pub const fn stride_shift(&self) -> Option<u32> {
        match self.record_stride {
            8 => Some(3),
            16 => Some(4),
            32 => Some(5),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        self.ident == FILE_ID_ICON_PACK
            && self.cell_w > 0
            && self.cell_w <= 16
            && self.cell_h > 0
            && self.cell_h <= 16
            && self.stride_shift().is_some()
    }

    #[inline(always)]
    pub const fn is_var_width(&self) -> bool {
        (self.flags & ICON_PACK_FLAG_VAR_WIDTH) != 0
    }

    /// Compute $O(1)$ byte offset `16 + ((id - base_id) << N)` without division or multiplication.
    #[inline(always)]
    pub const fn record_offset(&self, id: u16) -> Option<usize> {
        if !self.is_valid() || id < self.base_id {
            return None;
        }
        let idx = id - self.base_id;
        if idx >= self.count {
            return None;
        }
        match self.stride_shift() {
            Some(shift) => Some(Self::SIZE + ((idx as usize) << shift)),
            None => None,
        }
    }
}

/// Draw a built-in fallback glyph (empty tofu box `□` or `?`) sized to `(w, h)`.
pub fn draw_fallback_glyph(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    w: u8,
    h: u8,
    style: FallbackStyle,
    color: Color,
) {
    if w <= 5 && h <= 5 {
        let bmp = match style {
            FallbackStyle::EmptyBox => &FALLBACK_BOX_5,
            FallbackStyle::QuestionMark => &FALLBACK_QMARK_5,
        };
        draw::draw_bitmap(canvas, x, y, 5, 5, bmp, color);
    } else if w <= 8 && h <= 8 {
        let bmp = match style {
            FallbackStyle::EmptyBox => &FALLBACK_BOX_8,
            FallbackStyle::QuestionMark => FALLBACK_QMARK_8,
        };
        draw::draw_bitmap(canvas, x, y, 8, 8, bmp, color);
    } else {
        // 16x16 (or arbitrary >8px) crisp hollow box, with centered '?' when requested.
        let bw = w.max(8);
        let bh = h.max(8);
        canvas.draw_rect_i(x, y, bw as i16, bh as i16, color);
        if style == FallbackStyle::QuestionMark {
            let qx = x + ((bw as i16 - 5) >> 1);
            let qy = y + ((bh as i16 - 5) >> 1);
            draw::draw_bitmap(canvas, qx, qy, 5, 5, &FALLBACK_QMARK_5, color);
        }
    }
}

/// Draw an icon from an in-memory `.icn` pack slice; draws `fallback` if invalid or out of range.
/// Returns `true` if the icon was resolved from the pack, `false` if fallback was rendered.
pub fn draw_pack_icon(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    pack: &[u8],
    id: u16,
    fallback_w: u8,
    fallback_h: u8,
    fallback: FallbackStyle,
    color: Color,
) -> bool {
    draw_pack_icon_streaming(
        canvas,
        x,
        y,
        |off, dst| {
            if off >= pack.len() {
                return 0;
            }
            let n = dst.len().min(pack.len() - off);
            dst[..n].copy_from_slice(&pack[off..off + n]);
            n
        },
        id,
        fallback_w,
        fallback_h,
        fallback,
        color,
    )
}

/// Zero-heap streaming `.icn` icon drawer using a pre-parsed [`IconPackHeader`].
/// Performs exactly 1 storage read (`16 + ((id - base_id) << N)`) per icon.
pub fn draw_pack_icon_with_header<F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    hdr: &IconPackHeader,
    mut read_at: F,
    id: u16,
    fallback_w: u8,
    fallback_h: u8,
    fallback: FallbackStyle,
    color: Color,
) -> bool
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let Some(off) = hdr.record_offset(id) else {
        let fw = if hdr.is_valid() {
            hdr.cell_w
        } else {
            fallback_w
        };
        let fh = if hdr.is_valid() {
            hdr.cell_h
        } else {
            fallback_h
        };
        draw_fallback_glyph(canvas, x, y, fw, fh, fallback, color);
        return false;
    };

    let stride = hdr.record_stride as usize;
    let mut rec = [0u8; 32];
    if read_at(off, &mut rec[..stride]) != stride {
        draw_fallback_glyph(canvas, x, y, hdr.cell_w, hdr.cell_h, fallback, color);
        return false;
    }

    if hdr.is_var_width() {
        let w = rec[0].clamp(1, hdr.cell_w);
        draw::draw_bitmap(canvas, x, y, w, hdr.cell_h, &rec[1..stride], color);
    } else {
        draw::draw_bitmap(canvas, x, y, hdr.cell_w, hdr.cell_h, &rec[..stride], color);
    }
    true
}

/// Zero-heap streaming `.icn` icon drawer using a caller-provided `read_at(offset, buf) -> n`
/// reader (e.g. KernFS `read_file_at`). Uses only 32 bytes of stack storage.
pub fn draw_pack_icon_streaming<F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    mut read_at: F,
    id: u16,
    fallback_w: u8,
    fallback_h: u8,
    fallback: FallbackStyle,
    color: Color,
) -> bool
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let mut hdr_buf = [0u8; IconPackHeader::SIZE];
    if read_at(0, &mut hdr_buf) != IconPackHeader::SIZE {
        draw_fallback_glyph(canvas, x, y, fallback_w, fallback_h, fallback, color);
        return false;
    }
    let hdr = IconPackHeader::from_bytes(&hdr_buf);
    draw_pack_icon_with_header(
        canvas, x, y, &hdr, read_at, id, fallback_w, fallback_h, fallback, color,
    )
}

// ── External Font Pack (`.fnt`, FourCC `FNT1`) ────────────────────────────────

/// Flag bit in [`FontGlyphEntry::bmp_off_hi`]: glyph has no bitmap payload (whitespace).
pub const FONT_GLYPH_FLAG_BLANK: u8 = 1 << 7;
/// Flag bit in [`FontPackHeader::flags`]: glyph bitmaps are continuous bit-packed (`ceil(w * h / 8)` bytes).
pub const FONT_PACK_FLAG_BIT_PACKED: u8 = 1 << 1;

/// 16-byte header for external filesystem font packs (`.fnt`, FourCC `"FNT1"`).
///
/// Supports ASCII, Latin-1/Extended, Cyrillic, Greek, GSM-7, Japanese (Kana + Kanji), Chinese
/// (Simplified + Traditional Hanzi), and any Unicode BMP script via a sorted 8-byte (`2^3`) glyph
/// index table (`16 + (idx << 3)`) followed immediately by the packed 1-bit bitmap pool (up to
/// 8 MB addressable via 23-bit per-glyph offsets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct FontPackHeader {
    pub ident: u32,
    pub version: u16,
    pub glyph_count: u16,
    pub line_height: u8,
    pub baseline: u8,
    pub encoding: u8,
    pub flags: u8,
    pub crc16: u16,
    pub reserved: u16,
}

/// Fixed 8-byte (`2^3`) glyph index entry sorted ascending by `codepoint`.
///
/// - `bmp_off_lo` + lower 7 bits of `bmp_off_hi` = 23-bit byte offset (up to 8 MB bitmap pool,
///   more than enough for full 8px–16px Japanese/Chinese CJK packs).
/// - Bit 7 of `bmp_off_hi` = `1` for blank/whitespace glyphs (0 bitmap bytes).
/// - `dim_wh`: for non-blank glyphs, high nibble = `width - 1` (`1..=16`), low nibble = `height - 1` (`1..=16`).
/// - `xy_offset`: high nibble = signed 4-bit `x_offset` (`-8..=7`), low nibble = signed 4-bit BDF `y_offset` (`-8..=7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct FontGlyphEntry {
    pub codepoint: u16,
    pub bmp_off_lo: u16,
    pub bmp_off_hi: u8,
    pub dim_wh: u8,
    pub x_advance: u8,
    pub xy_offset: u8,
}

const _: () = {
    assert!(core::mem::size_of::<FontPackHeader>() == 16);
    assert!(core::mem::align_of::<FontPackHeader>() == 4);
    assert!(core::mem::size_of::<FontGlyphEntry>() == 8);
    assert!(core::mem::align_of::<FontGlyphEntry>() == 2);
};

#[inline(always)]
const fn sext4(nibble: u8) -> i8 {
    ((nibble << 4) as i8) >> 4
}

impl FontPackHeader {
    pub const SIZE: usize = 16;

    #[inline(always)]
    pub const fn from_bytes(b: &[u8; 16]) -> Self {
        Self {
            ident: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            version: u16::from_le_bytes([b[4], b[5]]),
            glyph_count: u16::from_le_bytes([b[6], b[7]]),
            line_height: b[8],
            baseline: b[9],
            encoding: b[10],
            flags: b[11],
            crc16: u16::from_le_bytes([b[12], b[13]]),
            reserved: u16::from_le_bytes([b[14], b[15]]),
        }
    }

    /// Deterministic byte offset where the packed 1-bit bitmap pool begins (`16 + (glyph_count << 3)`).
    #[inline(always)]
    pub const fn bitmap_pool_offset(&self) -> usize {
        Self::SIZE + ((self.glyph_count as usize) << 3)
    }

    #[inline(always)]
    pub const fn is_bit_packed(&self) -> bool {
        (self.flags & FONT_PACK_FLAG_BIT_PACKED) != 0
    }

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        self.ident == FILE_ID_FONT_PACK && self.line_height > 0
    }
}

impl FontGlyphEntry {
    pub const SIZE: usize = 8;

    #[inline(always)]
    pub const fn from_bytes(b: &[u8; 8]) -> Self {
        Self {
            codepoint: u16::from_le_bytes([b[0], b[1]]),
            bmp_off_lo: u16::from_le_bytes([b[2], b[3]]),
            bmp_off_hi: b[4],
            dim_wh: b[5],
            x_advance: b[6],
            xy_offset: b[7],
        }
    }

    #[inline(always)]
    pub const fn is_blank(&self) -> bool {
        (self.bmp_off_hi & FONT_GLYPH_FLAG_BLANK) != 0
    }

    /// 23-bit byte offset into the font's bitmap pool (supports up to 8 MB of CJK bitmaps).
    #[inline(always)]
    pub const fn bitmap_offset(&self) -> usize {
        (self.bmp_off_lo as usize) | (((self.bmp_off_hi & 0x7F) as usize) << 16)
    }

    #[inline(always)]
    pub const fn width(&self) -> u8 {
        if self.is_blank() {
            0
        } else {
            (self.dim_wh >> 4) + 1
        }
    }

    #[inline(always)]
    pub const fn height(&self) -> u8 {
        if self.is_blank() {
            0
        } else {
            (self.dim_wh & 0x0F) + 1
        }
    }

    #[inline(always)]
    pub const fn x_offset(&self) -> i8 {
        sext4(self.xy_offset >> 4)
    }

    #[inline(always)]
    pub const fn y_offset(&self) -> i8 {
        sext4(self.xy_offset & 0x0F)
    }

    /// Packed byte length of this glyph's row-aligned bitmap (`((width + 7) >> 3) * height`).
    #[inline(always)]
    pub const fn bitmap_bytes(&self) -> usize {
        self.bitmap_bytes_packed(false)
    }

    /// Packed byte length of this glyph's bitmap (`bit_packed`: `ceil(w*h/8)`, else row-aligned).
    #[inline(always)]
    pub const fn bitmap_bytes_packed(&self, bit_packed: bool) -> usize {
        if self.is_blank() {
            0
        } else if bit_packed {
            ((self.width() as usize) * (self.height() as usize) + 7) >> 3
        } else {
            (((self.width() as usize) + 7) >> 3) * (self.height() as usize)
        }
    }
}

/// Binary-search a `.fnt` pack for `codepoint` using a streaming `read_at` reader.
pub fn lookup_font_glyph_streaming<F>(
    hdr: &FontPackHeader,
    mut read_at: F,
    codepoint: u16,
) -> Option<FontGlyphEntry>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    if !hdr.is_valid() || hdr.glyph_count == 0 {
        return None;
    }
    #[repr(C, align(4))]
    struct Aligned8([u8; 8]);
    let mut lo = 0usize;
    let mut hi = hdr.glyph_count as usize;
    let mut buf = Aligned8([0u8; 8]);
    while lo < hi {
        let mid = (lo + hi) >> 1;
        let off = FontPackHeader::SIZE + (mid << 3);
        if read_at(off, &mut buf.0) != 8 {
            return None;
        }
        let entry = FontGlyphEntry::from_bytes(&buf.0);
        if entry.codepoint == codepoint {
            return Some(entry);
        } else if entry.codepoint < codepoint {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

/// Draw a 1-bit MSB-first bitmap (`bit_packed`: continuous `w*h` bits; else row-padded) clipped to `[min_x, max_x)`.
///
/// Pre-clips `x`/`y` bounds once, marks dirty spans once per touched LCD page, and blits directly
/// into `canvas.buffer[page]` per row with zero per-pixel bounds checks or `mark_span` overhead.
pub fn draw_bitmap_clipped_mode(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    w: u8,
    h: u8,
    bitmap: &[u8],
    bit_packed: bool,
    min_x: i16,
    max_x: i16,
    color: Color,
) {
    if w == 0 || h == 0 || bitmap.is_empty() {
        return;
    }
    let clip_x0 = x.max(min_x).max(0);
    let clip_x1 = (x + w as i16).min(max_x).min(crate::LCD_WIDTH as i16);
    if clip_x0 >= clip_x1 {
        return;
    }
    let clip_y0 = y.max(0);
    let clip_y1 = (y + h as i16).min(crate::LCD_HEIGHT as i16);
    if clip_y0 >= clip_y1 {
        return;
    }

    let gx_start = (clip_x0 - x) as usize;
    let gx_end = (clip_x1 - x) as usize;
    let gy_start = (clip_y0 - y) as usize;
    let gy_end = (clip_y1 - y) as usize;
    let row_bits = if bit_packed {
        w as usize
    } else {
        (w as usize + 7) & !7
    };

    let bmp_len = bitmap.len();
    for gy in gy_start..gy_end {
        let py = (y + gy as i16) as u8;
        let base_bit = gy * row_bits;
        for gx in gx_start..gx_end {
            let bit = base_bit + gx;
            let b_idx = bit >> 3;
            if b_idx < bmp_len
                && ((unsafe { *bitmap.get_unchecked(b_idx) } >> (7 - (bit & 7))) & 1) != 0
            {
                canvas.draw_pixel((x + gx as i16) as u8, py, color);
            }
        }
    }
}

/// Draw a 1-bit MSB-first row bitmap clipped horizontally to `[min_x, max_x)`.
#[inline(always)]
pub fn draw_bitmap_clipped(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    w: u8,
    h: u8,
    bitmap: &[u8],
    min_x: i16,
    max_x: i16,
    color: Color,
) {
    draw_bitmap_clipped_mode(canvas, x, y, w, h, bitmap, false, min_x, max_x, color);
}

/// Zero-heap 32-byte (`2^5`) glyph cache slot (covers all 1..=22 B UI/CJK bitmaps).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct CachedGlyphSlot {
    pub entry: FontGlyphEntry,
    pub bmp: [u8; 22],
    pub pack_id: u8,
    pub valid: u8, // 0 = empty, 1 = hit, 2 = cached negative miss
}

const _: () = assert!(core::mem::size_of::<CachedGlyphSlot>() == 32);

impl CachedGlyphSlot {
    pub const EMPTY: Self = Self {
        entry: FontGlyphEntry {
            codepoint: 0,
            bmp_off_lo: 0,
            bmp_off_hi: 0,
            dim_wh: 0,
            x_advance: 0,
            xy_offset: 0,
        },
        bmp: [0; 22],
        pack_id: 0,
        valid: 0,
    };
}

/// Zero-heap fully-associative ring SRAM glyph cache (`1..=256` slots).
/// Eliminates both SPI Flash seeks AND direct-mapped hash conflict thrashing across Cyrillic/CJK scripts.
pub struct FontGlyphCache<const N: usize> {
    slots: [CachedGlyphSlot; N],
    next_evict: u8,
}

impl<const N: usize> FontGlyphCache<N> {
    pub const fn new() -> Self {
        assert!(N > 0 && N <= 256, "cache size must be 1..=256");
        Self {
            slots: [CachedGlyphSlot::EMPTY; N],
            next_evict: 0,
        }
    }

    pub fn clear(&mut self) {
        for s in &mut self.slots {
            s.valid = 0;
        }
        self.next_evict = 0;
    }

    /// Fully-associative cache probe: `Some(Some(slot))` on hit, `Some(None)` on cached negative miss,
    /// or `None` when not present in cache (zero conflict misses across Cyrillic/CJK codepoints).
    pub fn peek(&self, pack_id: u8, codepoint: u16) -> Option<Option<&CachedGlyphSlot>> {
        for s in &self.slots {
            if s.valid != 0 && s.entry.codepoint == codepoint && s.pack_id == pack_id {
                return Some(if s.valid != 2 { Some(s) } else { None });
            }
        }
        None
    }

    /// Record a negative miss for `(pack_id, codepoint)` so missing glyphs never re-scan Flash.
    pub fn put_miss(&mut self, pack_id: u8, codepoint: u16) {
        let idx = (self.next_evict as usize) % N;
        self.next_evict = ((idx + 1) % N) as u8;
        let s = unsafe { self.slots.get_unchecked_mut(idx) };
        s.entry.codepoint = codepoint;
        s.pack_id = pack_id;
        s.valid = 2;
    }

    /// Look up or fetch a glyph from a streaming `.fnt` pack using a pre-parsed header.
    pub fn fetch<F>(
        &mut self,
        pack_id: u8,
        hdr: &FontPackHeader,
        mut read_at: F,
        codepoint: u16,
    ) -> Option<&CachedGlyphSlot>
    where
        F: FnMut(usize, &mut [u8]) -> usize,
    {
        if let Some(Some(hit)) = self.peek(pack_id, codepoint) {
            return Some(unsafe { &*(hit as *const CachedGlyphSlot) });
        }
        let g = lookup_font_glyph_streaming(hdr, &mut read_at, codepoint)?;
        let bit_packed = hdr.is_bit_packed();
        let nbytes = g.bitmap_bytes_packed(bit_packed);
        if nbytes > 22 {
            return None;
        }
        let idx = (self.next_evict as usize) % N;
        self.next_evict = ((idx + 1) % N) as u8;
        let slot = unsafe { self.slots.get_unchecked_mut(idx) };
        if nbytes > 0 {
            let off = hdr.bitmap_pool_offset() + g.bitmap_offset();
            if read_at(off, unsafe { slot.bmp.get_unchecked_mut(..nbytes) }) != nbytes {
                slot.valid = 0;
                return None;
            }
        }
        slot.entry = g;
        slot.pack_id = pack_id;
        slot.valid = if bit_packed { 3 } else { 1 };
        Some(slot)
    }
}

#[inline(always)]
fn glyph_y_top(y: i16, h: u8, yo: i8) -> i16 {
    let top = y - h as i16 - yo as i16;
    if top < 0 && (0..=10).contains(&y) {
        0
    } else {
        top
    }
}

/// Draw a pre-fetched [`CachedGlyphSlot`] at `(x, y)` with horizontal clipping `[min_x, max_x)`.
pub fn draw_cached_glyph(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    slot: &CachedGlyphSlot,
    min_x: i16,
    max_x: i16,
    color: Color,
) -> i16 {
    let g = slot.entry;
    if !g.is_blank() {
        let bit_packed = slot.valid == 3;
        let nbytes = g.bitmap_bytes_packed(bit_packed);
        draw_bitmap_clipped_mode(
            canvas,
            x + g.x_offset() as i16,
            glyph_y_top(y, g.height(), g.y_offset()),
            g.width(),
            g.height(),
            &slot.bmp[..nbytes],
            bit_packed,
            min_x,
            max_x,
            color,
        );
    }
    g.x_advance as i16
}

/// Try rendering a BMP codepoint using a pre-parsed [`FontPackHeader`], clipped to `[min_x, max_x)`.
pub fn try_draw_font_cp_with_header<F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    codepoint: u16,
    hdr: &FontPackHeader,
    mut read_at: F,
    min_x: i16,
    max_x: i16,
    color: Color,
) -> Option<i16>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let g = lookup_font_glyph_streaming(hdr, &mut read_at, codepoint)?;
    if g.is_blank() {
        return Some(g.x_advance as i16);
    }
    let bit_packed = hdr.is_bit_packed();
    let nbytes = g.bitmap_bytes_packed(bit_packed);
    if nbytes > 32 {
        return None;
    }
    let mut bmp = [0u8; 32];
    let off = hdr.bitmap_pool_offset() + g.bitmap_offset();
    if read_at(off, &mut bmp[..nbytes]) != nbytes {
        return None;
    }
    draw_bitmap_clipped_mode(
        canvas,
        x + g.x_offset() as i16,
        glyph_y_top(y, g.height(), g.y_offset()),
        g.width(),
        g.height(),
        &bmp[..nbytes],
        bit_packed,
        min_x,
        max_x,
        color,
    );
    Some(g.x_advance as i16)
}

/// Try rendering a BMP codepoint through a [`FontGlyphCache`] (0 Flash seeks on cache hit).
pub fn try_draw_font_cp_cached<const N: usize, F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    codepoint: u16,
    pack_id: u8,
    hdr: &FontPackHeader,
    read_at: F,
    cache: &mut FontGlyphCache<N>,
    min_x: i16,
    max_x: i16,
    color: Color,
) -> Option<i16>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let slot = cache.fetch(pack_id, hdr, read_at, codepoint)?;
    Some(draw_cached_glyph(canvas, x, y, slot, min_x, max_x, color))
}

/// Try rendering a BMP codepoint from a single streaming `.fnt` pack; returns `Some(x_advance)` on
/// hit or `None` if the pack is absent/invalid or does not contain `codepoint`.
pub fn try_draw_font_cp_streaming<F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    codepoint: u16,
    mut read_at: F,
    color: Color,
) -> Option<i16>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let mut hdr_buf = [0u8; FontPackHeader::SIZE];
    if read_at(0, &mut hdr_buf) != FontPackHeader::SIZE {
        return None;
    }
    let hdr = FontPackHeader::from_bytes(&hdr_buf);
    try_draw_font_cp_with_header(canvas, x, y, codepoint, &hdr, read_at, 0, 128, color)
}

/// Draw a single Unicode BMP character from a streaming `.fnt` font pack.
/// When the pack is missing/invalid or the codepoint is absent, draws the built-in tofu `□` or `?`
/// fallback and returns its horizontal advance.
pub fn draw_font_char_streaming<F>(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    ch: char,
    mut read_at: F,
    fallback: FallbackStyle,
    color: Color,
) -> i16
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let cp_u32 = ch as u32;
    if cp_u32 <= u16::MAX as u32 {
        if let Some(adv) =
            try_draw_font_cp_streaming(canvas, x, y, cp_u32 as u16, &mut read_at, color)
        {
            return adv;
        }
    }
    draw_fallback_glyph(canvas, x, y - 5, 5, 5, fallback, color);
    6
}

#[inline(always)]
fn slice_reader(slice: &[u8]) -> impl FnMut(usize, &mut [u8]) -> usize + '_ {
    move |off, dst| {
        if off >= slice.len() {
            return 0;
        }
        let n = dst.len().min(slice.len() - off);
        dst[..n].copy_from_slice(&slice[off..off + n]);
        n
    }
}

/// Measure the horizontal advance of a single Unicode character across a `.fnt` fallback chain.
pub fn font_char_width_chain(ch: char, font_packs: &[&[u8]]) -> i16 {
    let cp_u32 = ch as u32;
    if cp_u32 <= u16::MAX as u32 {
        let cp = cp_u32 as u16;
        for &pack in font_packs {
            if pack.len() < FontPackHeader::SIZE {
                continue;
            }
            let hdr = FontPackHeader::from_bytes(pack[..16].try_into().unwrap());
            if let Some(g) = lookup_font_glyph_streaming(&hdr, slice_reader(pack), cp) {
                return g.x_advance as i16;
            }
        }
    }
    6
}

/// Measure total pixel width of a UTF-8 string across a `.fnt` fallback chain.
pub fn font_str_width_chain(text: &str, font_packs: &[&[u8]]) -> i16 {
    let mut w = 0i16;
    for ch in text.chars() {
        w += font_char_width_chain(ch, font_packs);
    }
    w
}

/// Draw a UTF-8 string scrolled horizontally by `scroll_x` and strictly clipped to `[min_x, max_x)`
/// across an ordered `.fnt` pack chain (supports live marquee scrolling for Latin/Cyrillic/CJK).
pub fn draw_font_str_clipped_chain(
    canvas: &mut Canvas,
    min_x: i16,
    max_x: i16,
    scroll_x: i16,
    y: i16,
    text: &str,
    font_packs: &[&[u8]],
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    let mut x = min_x - scroll_x;
    for ch in text.chars() {
        let cp_u32 = ch as u32;
        let mut drawn = None;
        if cp_u32 <= u16::MAX as u32 {
            let cp = cp_u32 as u16;
            for &pack in font_packs {
                if pack.len() < FontPackHeader::SIZE {
                    continue;
                }
                let hdr = FontPackHeader::from_bytes(pack[..16].try_into().unwrap());
                if let Some(adv) = try_draw_font_cp_with_header(
                    canvas,
                    x,
                    y,
                    cp,
                    &hdr,
                    slice_reader(pack),
                    min_x,
                    max_x,
                    color,
                ) {
                    drawn = Some(adv);
                    break;
                }
            }
        }
        if let Some(adv) = drawn {
            x += adv;
        } else {
            let bmp = match fallback {
                FallbackStyle::EmptyBox => &FALLBACK_BOX_5,
                FallbackStyle::QuestionMark => &FALLBACK_QMARK_5,
            };
            draw_bitmap_clipped(canvas, x, y - 5, 5, 5, bmp, min_x, max_x, color);
            x += 6;
        }
        if x >= max_x {
            break;
        }
    }
    x
}

/// Draw a UTF-8 string clipped to `max_x` with `"…"` (`U+2026`, or `".."` fallback) when truncated.
pub fn draw_font_str_ellipsis_chain(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    max_x: i16,
    text: &str,
    font_packs: &[&[u8]],
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    let avail = max_x - x;
    if avail <= 0 {
        return x;
    }
    if font_str_width_chain(text, font_packs) <= avail {
        return draw_font_str_clipped_chain(
            canvas, x, max_x, 0, y, text, font_packs, fallback, color,
        );
    }
    let ell_w = font_str_width_chain("..", font_packs);
    let body_max = (max_x - ell_w).max(x);
    let mut cur_x = x;
    let mut end_byte = 0usize;
    for (idx, ch) in text.char_indices() {
        let cw = font_char_width_chain(ch, font_packs);
        if cur_x + cw > body_max {
            break;
        }
        cur_x += cw;
        end_byte = idx + ch.len_utf8();
    }
    let body_end = draw_font_str_clipped_chain(
        canvas,
        x,
        body_max,
        0,
        y,
        &text[..end_byte],
        font_packs,
        fallback,
        color,
    );
    draw_font_str_clipped_chain(
        canvas, body_end, max_x, 0, y, "..", font_packs, fallback, color,
    )
}

/// Draw an aligned (`Left`/`Center`/`Right`) UTF-8 string across a `.fnt` pack chain.
pub fn draw_font_str_align_chain(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    text: &str,
    font_packs: &[&[u8]],
    align: crate::text::Align,
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    let w = font_str_width_chain(text, font_packs);
    let start_x = match align {
        crate::text::Align::Left => x,
        crate::text::Align::Center => x - (w >> 1),
        crate::text::Align::Right => x - w,
    };
    draw_font_str_clipped_chain(
        canvas, 0, 128, -start_x, y, text, font_packs, fallback, color,
    )
}

#[inline(always)]
const fn is_cjk_breakable(ch: char) -> bool {
    let cp = ch as u32;
    cp >= 0x2E80 && cp <= 0xFFFF
}

#[inline(always)]
const fn is_cjk_no_line_start(ch: char) -> bool {
    matches!(
        ch,
        '。' | '、' | '！' | '？' | '，' | '．' | '：' | '；' | '）' | '】' | '》' | '」' | '』'
    )
}

/// CJK-aware zero-allocation line wrapper returning `(line, remaining_rest)`.
/// Splits on ASCII whitespace for Latin/Cyrillic and at CJK glyph boundaries without needing spaces.
pub fn next_wrapped_line_chain<'a>(
    text: &'a str,
    max_w: i16,
    font_packs: &[&[u8]],
) -> (&'a str, &'a str) {
    if text.is_empty() {
        return ("", "");
    }
    let mut w = 0i16;
    let mut last_break = None;
    let mut prev_cjk = false;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            return (&text[..idx], &text[idx + 1..]);
        }
        let cw = font_char_width_chain(ch, font_packs);
        if idx > 0 && w + cw > max_w {
            if let Some((brk_end, rest_start)) = last_break {
                return (&text[..brk_end], &text[rest_start..]);
            }
            return (&text[..idx], &text[idx..]);
        }
        w += cw;
        let next_idx = idx + ch.len_utf8();
        if ch == ' ' {
            last_break = Some((idx, next_idx));
            prev_cjk = false;
        } else if is_cjk_breakable(ch) {
            if prev_cjk && !is_cjk_no_line_start(ch) {
                last_break = Some((idx, idx));
            }
            prev_cjk = true;
            if next_idx < text.len() {
                let next_ch = text[next_idx..].chars().next().unwrap_or(' ');
                if !is_cjk_no_line_start(next_ch) {
                    last_break = Some((next_idx, next_idx));
                }
            }
        } else {
            prev_cjk = false;
        }
    }
    (text, "")
}

/// Draw a UTF-8 string across an ordered fallback chain of `.fnt` packs (e.g. `[tiny5, cjk_ja]`).
/// Each codepoint resolves from the first pack containing it (Latin/Cyrillic from base pack,
/// Kanji/Kana/Hanzi from optional CJK pack), falling back to built-in tofu `□` or `?` if absent.
#[inline(always)]
pub fn draw_font_str_chain(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    text: &str,
    font_packs: &[&[u8]],
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    draw_font_str_clipped_chain(canvas, x, 128, 0, y, text, font_packs, fallback, color)
}

/// Draw a raw big-endian UCS-2 / UTF-16BE byte slice (standard DMR / SMS CJK & Cyrillic payload)
/// across an ordered `.fnt` pack chain with zero heap allocation and automatic tofu fallback.
pub fn draw_font_ucs2_be_chain(
    canvas: &mut Canvas,
    mut x: i16,
    y: i16,
    ucs2_be: &[u8],
    font_packs: &[&[u8]],
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    let mut i = 0;
    while i + 1 < ucs2_be.len() {
        let cp = u16::from_be_bytes([ucs2_be[i], ucs2_be[i + 1]]);
        i += 2;
        let mut drawn = None;
        for &pack in font_packs {
            if let Some(adv) =
                try_draw_font_cp_streaming(canvas, x, y, cp, slice_reader(pack), color)
            {
                drawn = Some(adv);
                break;
            }
        }
        if let Some(adv) = drawn {
            x += adv;
        } else {
            draw_fallback_glyph(canvas, x, y - 5, 5, 5, fallback, color);
            x += 6;
        }
        if x >= 128 {
            break;
        }
    }
    x
}

/// Draw a UTF-8 string from an in-memory `.fnt` slice with automatic built-in tofu/question-mark
/// fallback for missing codepoints or missing/invalid font data.
#[inline(always)]
pub fn draw_font_str(
    canvas: &mut Canvas,
    x: i16,
    y: i16,
    text: &str,
    font_pack: &[u8],
    fallback: FallbackStyle,
    color: Color,
) -> i16 {
    draw_font_str_chain(canvas, x, y, text, &[font_pack], fallback, color)
}

// ── Binary Language Pack (`.lng`, FourCC `LNG1`) ──────────────────────────────

/// Special metadata key storing the native display name (e.g. `"日本語"`, `"Русский"`).
pub const LANG_KEY_NATIVE_NAME: &str = "__LANG_NAME__";
/// Special metadata key storing an ASCII-safe picker label (e.g. `"Japanese (JA)"`, `"Russian (RU)"`).
pub const LANG_KEY_ASCII_NAME: &str = "__LANG_ASCII__";
/// Special metadata key storing an optional localized keypad badge label (e.g. `"ES"`, `"АБВ"`, `"あ"`).
pub const LANG_KEY_KM_LABEL: &str = "__KM_LABEL__";
/// Format a localized keypad key `"__KM_0__"`..`"__KM_9__"` into an 8-byte buffer on the stack.
#[inline(always)]
pub const fn lang_km_key_bytes(digit: u8) -> [u8; 8] {
    [
        b'_',
        b'_',
        b'K',
        b'M',
        b'_',
        b'0' + (digit % 10),
        b'_',
        b'_',
    ]
}

/// Companion font hint bitflags in [`LangPackHeader::font_hint`].
pub const LANG_FONT_TINY5: u8 = 1 << 0;
pub const LANG_FONT_CJK_JA: u8 = 1 << 1;
pub const LANG_FONT_CJK_ZH: u8 = 1 << 2;

/// Flag bit in [`LangPackHeader::flags`]: string pool is compressed with a 96-byte BPE dictionary at offset 16.
pub const LANG_PACK_FLAG_BPE: u8 = 1 << 2;

/// 16-byte naturally-aligned header for external binary language packs (`/user/lang/*.lng`).
///
/// Layout: `16 B` header + `entry_count * 8 B` sorted FNV-1a index (`offset = 16 + (mid << 3)`)
/// + packed NFC-normalized UTF-8 string pool. Zero MCU Flash overhead when languages are on SPI Flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct LangPackHeader {
    pub ident: u32,
    pub version: u16,
    pub entry_count: u16,
    pub lang_code: [u8; 4],
    pub font_hint: u8,
    pub flags: u8,
    pub crc16: u16,
}

/// Fixed 8-byte (`2^3`) sorted translation index entry keyed by 32-bit FNV-1a hash of the English string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct LangEntry {
    pub key_hash: u32,
    pub str_off_lo: u16,
    pub str_off_hi: u8,
    pub str_len: u8,
}

const _: () = {
    assert!(core::mem::size_of::<LangPackHeader>() == 16);
    assert!(core::mem::align_of::<LangPackHeader>() == 4);
    assert!(core::mem::size_of::<LangEntry>() == 8);
    assert!(core::mem::align_of::<LangEntry>() == 4);
};

/// Compact 32-bit FNV-1a hash for `LNG1` English source keys (zero lookup tables).
#[inline(always)]
pub const fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut h = 0x811C_9DC5u32;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

/// 32-bit FNV-1a hash for the natural compact/short variant of an English key (`key + 0x1F`).
#[inline(always)]
pub const fn fnv1a_32_short(bytes: &[u8]) -> u32 {
    (fnv1a_32(bytes) ^ 0x1F).wrapping_mul(0x0100_0193)
}

impl LangPackHeader {
    pub const SIZE: usize = 16;

    #[inline(always)]
    pub const fn from_bytes(b: &[u8; 16]) -> Self {
        Self {
            ident: u32::from_be_bytes([b[0], b[1], b[2], b[3]]),
            version: u16::from_le_bytes([b[4], b[5]]),
            entry_count: u16::from_le_bytes([b[6], b[7]]),
            lang_code: [b[8], b[9], b[10], b[11]],
            font_hint: b[12],
            flags: b[13],
            crc16: u16::from_le_bytes([b[14], b[15]]),
        }
    }

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        self.ident == FILE_ID_LANG_PACK && self.version >= 0x0100
    }

    #[inline(always)]
    pub const fn is_bpe(&self) -> bool {
        (self.flags & LANG_PACK_FLAG_BPE) != 0
    }

    /// Byte offset where the sorted 8-byte `LangEntry` index begins (`16` raw, `112` when `FLAG_BPE` set).
    #[inline(always)]
    pub const fn index_offset(&self) -> usize {
        if self.is_bpe() {
            Self::SIZE + utils::codec::BPE_DICT_BYTES
        } else {
            Self::SIZE
        }
    }

    /// Deterministic byte offset where the packed UTF-8 string pool begins.
    #[inline(always)]
    pub const fn string_pool_offset(&self) -> usize {
        self.index_offset() + ((self.entry_count as usize) << 3)
    }
}

impl LangEntry {
    pub const SIZE: usize = 8;

    #[inline(always)]
    pub const fn from_bytes(b: &[u8; 8]) -> Self {
        Self {
            key_hash: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            str_off_lo: u16::from_le_bytes([b[4], b[5]]),
            str_off_hi: b[6],
            str_len: b[7],
        }
    }

    #[inline(always)]
    pub const fn str_offset(&self) -> usize {
        (self.str_off_lo as usize) | ((self.str_off_hi as usize) << 16)
    }
}

/// Binary-search a `.lng` pack for `key_hash` using a streaming `read_at` reader.
pub fn lookup_lang_entry_streaming<F>(
    hdr: &LangPackHeader,
    mut read_at: F,
    key_hash: u32,
) -> Option<LangEntry>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    if !hdr.is_valid() || hdr.entry_count == 0 {
        return None;
    }
    let idx_base = hdr.index_offset();
    let mut lo = 0usize;
    let mut hi = hdr.entry_count as usize;
    let mut buf = [0u8; 8];
    while lo < hi {
        let mid = (lo + hi) >> 1;
        let off = idx_base + (mid << 3);
        if read_at(off, &mut buf) != 8 {
            return None;
        }
        let e = LangEntry::from_bytes(&buf);
        if e.key_hash == key_hash {
            return Some(e);
        } else if e.key_hash < key_hash {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    None
}

/// Minimal `#![no_std]` UTF-8 validator avoiding `core::str::from_utf8` table bloat on Cortex-M0+.
pub fn utf8_str(bytes: &[u8]) -> Option<&str> {
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let need = if b < 0x80 {
            1
        } else if (b & 0xE0) == 0xC0 && b >= 0xC2 {
            2
        } else if (b & 0xF0) == 0xE0 {
            3
        } else if (b & 0xF8) == 0xF0 && b <= 0xF4 {
            4
        } else {
            return None;
        };
        if i + need > bytes.len() {
            return None;
        }
        let mut k = 1;
        while k < need {
            if (bytes[i + k] & 0xC0) != 0x80 {
                return None;
            }
            k += 1;
        }
        i += need;
    }
    Some(unsafe { core::str::from_utf8_unchecked(bytes) })
}

/// Look up a translated UTF-8 string from a streaming `.lng` pack by precomputed `key_hash`.
#[inline(never)]
pub fn lookup_lang_hash_streaming<'a, F>(
    hdr: &LangPackHeader,
    mut read_at: F,
    key_hash: u32,
    out: &'a mut [u8],
) -> Option<&'a str>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let entry = lookup_lang_entry_streaming(hdr, &mut read_at, key_hash)?;
    let len = entry.str_len as usize;
    if len == 0 {
        return None;
    }
    let off = hdr.string_pool_offset() + entry.str_offset();
    if hdr.is_bpe() {
        if len > 96 {
            return None;
        }
        let mut dict = [0u8; utils::codec::BPE_DICT_BYTES];
        if read_at(LangPackHeader::SIZE, &mut dict) != utils::codec::BPE_DICT_BYTES {
            return None;
        }
        let mut raw = [0u8; 96];
        if read_at(off, &mut raw[..len]) != len {
            return None;
        }
        let dec_len = utils::codec::bpe_expand(&dict, &raw[..len], out)?;
        utf8_str(&out[..dec_len])
    } else {
        if len > out.len() || read_at(off, &mut out[..len]) != len {
            return None;
        }
        utf8_str(&out[..len])
    }
}

/// Look up a translated UTF-8 string from a streaming `.lng` pack into caller-owned `out`.
#[inline(always)]
pub fn lookup_lang_str_streaming<'a, F>(
    hdr: &LangPackHeader,
    read_at: F,
    english_key: &str,
    out: &'a mut [u8],
) -> Option<&'a str>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    lookup_lang_hash_streaming(hdr, read_at, fnv1a_32(english_key.as_bytes()), out)
}

/// Look up the natural compact/short variant of a label (e.g. `"初期化"` or `"Сброс"` for tight
/// UI slots), falling back automatically to the standard translation when no separate short form exists.
pub fn lookup_lang_short_streaming<'a, F>(
    hdr: &LangPackHeader,
    mut read_at: F,
    english_key: &str,
    out: &'a mut [u8],
) -> Option<&'a str>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let bytes = english_key.as_bytes();
    if let Some(s) = lookup_lang_hash_streaming(hdr, &mut read_at, fnv1a_32_short(bytes), out) {
        return Some(s);
    }
    lookup_lang_hash_streaming(hdr, read_at, fnv1a_32(bytes), out)
}

/// Look up a natural compact/short translation from an in-memory `.lng` pack slice.
#[inline(always)]
pub fn lookup_lang_short<'a>(pack: &[u8], english_key: &str, out: &'a mut [u8]) -> Option<&'a str> {
    if pack.len() < LangPackHeader::SIZE {
        return None;
    }
    let hdr = LangPackHeader::from_bytes(pack[..16].try_into().unwrap());
    lookup_lang_short_streaming(&hdr, slice_reader(pack), english_key, out)
}

/// Zero-overhead translator helper: returns `english_key` immediately when `hdr` is `None`
/// or the key is absent in the pack.
#[inline(always)]
pub fn tr_streaming<'a, F>(
    hdr: Option<&LangPackHeader>,
    read_at: F,
    english_key: &'a str,
    out: &'a mut [u8],
) -> &'a str
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    if let Some(h) = hdr {
        if let Some(s) = lookup_lang_str_streaming(h, read_at, english_key, out) {
            return s;
        }
    }
    english_key
}

/// Look up a translated UTF-8 string from an in-memory `.lng` pack slice.
#[inline(always)]
pub fn lookup_lang_str<'a>(pack: &[u8], english_key: &str, out: &'a mut [u8]) -> Option<&'a str> {
    if pack.len() < LangPackHeader::SIZE {
        return None;
    }
    let hdr = LangPackHeader::from_bytes(pack[..16].try_into().unwrap());
    lookup_lang_str_streaming(&hdr, slice_reader(pack), english_key, out)
}

/// Read the self-describing ASCII picker label (`__LANG_ASCII__`, falling back to `__LANG_NAME__`)
/// directly from a streaming `.lng` pack header+reader.
pub fn read_lang_label_streaming<'a, F>(
    mut read_at: F,
    prefer_native: bool,
    out: &'a mut [u8],
) -> Option<&'a str>
where
    F: FnMut(usize, &mut [u8]) -> usize,
{
    let mut hdr_buf = [0u8; LangPackHeader::SIZE];
    if read_at(0, &mut hdr_buf) != LangPackHeader::SIZE {
        return None;
    }
    let hdr = LangPackHeader::from_bytes(&hdr_buf);
    if !hdr.is_valid() {
        return None;
    }
    let keys = if prefer_native {
        [LANG_KEY_NATIVE_NAME, LANG_KEY_ASCII_NAME]
    } else {
        [LANG_KEY_ASCII_NAME, LANG_KEY_NATIVE_NAME]
    };
    for &key in &keys {
        if let Some(s) =
            lookup_lang_hash_streaming(&hdr, &mut read_at, fnv1a_32(key.as_bytes()), out)
        {
            return Some(s);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(c: &Canvas, x: u8, y: u8) -> bool {
        (c.buffer[(y >> 3) as usize][x as usize] & (1 << (y & 7))) != 0
    }

    fn make_icon_pack_8x8(base_id: u16, glyphs: &[[u8; 8]]) -> [u8; 48] {
        let mut buf = [0u8; 48];
        buf[0..4].copy_from_slice(b"ICN1");
        buf[4..6].copy_from_slice(&0x0100u16.to_le_bytes());
        buf[6..8].copy_from_slice(&(glyphs.len() as u16).to_le_bytes());
        buf[8] = 8;
        buf[9] = 8;
        buf[10] = 8;
        buf[11] = 0;
        buf[12..14].copy_from_slice(&base_id.to_le_bytes());
        for (i, g) in glyphs.iter().enumerate() {
            let off = 16 + (i << 3);
            buf[off..off + 8].copy_from_slice(g);
        }
        buf
    }

    #[test]
    fn icon_pack_lookup_and_missing_fallbacks() {
        let solid = [0xFFu8; 8];
        let cross = [0x81, 0x42, 0x24, 0x18, 0x18, 0x24, 0x42, 0x81];
        let pack = make_icon_pack_8x8(200, &[solid, cross]);

        let hdr = IconPackHeader::from_bytes(pack[..16].try_into().unwrap());
        assert!(hdr.is_valid());
        assert_eq!(hdr.record_offset(200), Some(16));
        assert_eq!(hdr.record_offset(201), Some(24));
        assert_eq!(hdr.record_offset(199), None);
        assert_eq!(hdr.record_offset(202), None);

        let mut canvas = Canvas::new();
        assert!(draw_pack_icon(
            &mut canvas,
            0,
            0,
            &pack,
            201,
            8,
            8,
            FallbackStyle::EmptyBox,
            Color::Fill
        ));
        // Top-left and bottom-right corners of cross are lit
        assert!(px(&canvas, 0, 0));
        assert!(px(&canvas, 7, 7));
        assert!(!px(&canvas, 3, 0));

        // Missing ID renders built-in EmptyBox tofu instead of leaving blank space
        canvas.clear();
        assert!(!draw_pack_icon(
            &mut canvas,
            10,
            0,
            &pack,
            999,
            8,
            8,
            FallbackStyle::EmptyBox,
            Color::Fill
        ));
        assert!(px(&canvas, 10, 0));
        assert!(px(&canvas, 17, 6));
        assert!(!px(&canvas, 13, 3));

        // Missing pack (empty slice) renders built-in QuestionMark fallback
        canvas.clear();
        assert!(!draw_pack_icon(
            &mut canvas,
            20,
            0,
            &[],
            200,
            8,
            8,
            FallbackStyle::QuestionMark,
            Color::Fill
        ));
        assert!(px(&canvas, 20, 0));
        assert!(px(&canvas, 24, 5)); // '?' dot inside box
    }

    #[test]
    fn font_pack_binary_search_cjk_chain_ucs2_and_tofu_fallback() {
        // Build a tiny CJK add-on pack (8x8 'あ' U+3042 and '中' U+4E2D) to test multi-font chaining
        let mut cjk = [0u8; 64];
        cjk[0..4].copy_from_slice(b"FNT1");
        cjk[4..6].copy_from_slice(&0x0101u16.to_le_bytes());
        cjk[6..8].copy_from_slice(&2u16.to_le_bytes());
        cjk[8] = 9; // line_height
        cjk[9] = 7; // baseline
        cjk[10] = 3; // Unicode BMP
        cjk[11] = 1;

        // Entry 0: 'あ' (U+3042), 8x8 at bmp_off 0, x_adv=9
        cjk[16..18].copy_from_slice(&0x3042u16.to_le_bytes());
        cjk[18..20].copy_from_slice(&0u16.to_le_bytes());
        cjk[20] = 0; // bmp_off_hi = 0 (non-blank)
        cjk[21] = (7 << 4) | 7; // 8x8
        cjk[22] = 9;
        cjk[23] = 0;

        // Entry 1: '中' (U+4E2D), 8x8 at bmp_off 8, x_adv=9
        cjk[24..26].copy_from_slice(&0x4E2Du16.to_le_bytes());
        cjk[26..28].copy_from_slice(&8u16.to_le_bytes());
        cjk[28] = 0;
        cjk[29] = (7 << 4) | 7; // 8x8
        cjk[30] = 9;
        cjk[31] = 0;

        // 8x8 'あ' and '中' bitmaps
        cjk[32..40].copy_from_slice(&[0x10, 0x7E, 0x10, 0x3C, 0x52, 0x52, 0x2C, 0x00]);
        cjk[40..48].copy_from_slice(&[0x10, 0x10, 0xFE, 0x92, 0x92, 0xFE, 0x10, 0x10]);

        let tiny5 = include_bytes!("../../../../assets/media/tiny5.fnt");
        let mut canvas = Canvas::new();

        // Mixed Latin + Cyrillic (from tiny5.fnt) + Japanese 'あ' + Chinese '中' (from cjk pack) + missing '漢' (tofu □)
        let end_x = draw_font_str_chain(
            &mut canvas,
            0,
            8,
            "AЖあ中漢",
            &[tiny5, &cjk],
            FallbackStyle::EmptyBox,
            Color::Fill,
        );
        assert!(end_x > 30);

        // UCS-2 BE payload (DMR / SMS): "Ж中" = [0x04, 0x16, 0x4E, 0x2D]
        canvas.clear();
        let ucs2_end = draw_font_ucs2_be_chain(
            &mut canvas,
            0,
            8,
            &[0x04, 0x16, 0x4E, 0x2D],
            &[tiny5, &cjk],
            FallbackStyle::EmptyBox,
            Color::Fill,
        );
        assert!(ucs2_end >= 14);

        // Missing font file (empty slice) gracefully draws tofu boxes without crashing
        canvas.clear();
        let end_missing = draw_font_str(
            &mut canvas,
            0,
            6,
            "HI",
            &[],
            FallbackStyle::EmptyBox,
            Color::Fill,
        );
        assert_eq!(end_missing, 12);
        assert!(px(&canvas, 0, 1));
        assert!(px(&canvas, 6, 1));
    }

    #[test]
    fn bundled_kern_kit_and_tiny5_packs_decode_cleanly() {
        let kit = include_bytes!("../../../../assets/media/kern_kit.icn");
        let hdr = IconPackHeader::from_bytes(kit[..16].try_into().unwrap());
        assert!(hdr.is_valid());
        assert_eq!(hdr.count, 128);
        assert_eq!(hdr.record_stride, 8);
        assert_eq!(kit.len(), 16 + 128 * 8);

        let mut canvas = Canvas::new();
        assert!(draw_pack_icon(
            &mut canvas,
            0,
            0,
            kit,
            127, // HEART
            8,
            8,
            FallbackStyle::EmptyBox,
            Color::Fill
        ));
        assert!(px(&canvas, 3, 1)); // Heart body lit

        let apps16 = include_bytes!("../../../../assets/media/kern_apps_16.icn");
        let ahdr = IconPackHeader::from_bytes(apps16[..16].try_into().unwrap());
        assert!(ahdr.is_valid());
        assert_eq!(ahdr.count, 16);
        assert_eq!(ahdr.cell_w, 16);
        assert_eq!(ahdr.cell_h, 16);
        assert_eq!(ahdr.record_stride, 32);
        assert_eq!(apps16.len(), 16 + 16 * 32);
        canvas.clear();
        assert!(draw_pack_icon(
            &mut canvas,
            0,
            0,
            apps16,
            0, // SPECTRUM
            16,
            16,
            FallbackStyle::EmptyBox,
            Color::Fill
        ));
        assert!(px(&canvas, 7, 1)); // Spectrum center peak

        let font = include_bytes!("../../../../assets/media/tiny5.fnt");
        let fhdr = FontPackHeader::from_bytes(font[..16].try_into().unwrap());
        assert!(fhdr.is_valid());
        assert!(fhdr.glyph_count >= 3600);

        // Verify full Unicode BMP coverage: ASCII, accented Latin, Greek, Cyrillic, Braille, box-drawing
        for ch in ['A', 'é', 'Ñ', 'Δ', 'Ω', 'Ж', '€', '⣿', '┌', '★', '✓'] {
            let entry = lookup_font_glyph_streaming(
                &fhdr,
                |off, dst| {
                    let n = dst.len().min(font.len().saturating_sub(off));
                    dst[..n].copy_from_slice(&font[off..off + n]);
                    n
                },
                ch as u16,
            );
            assert!(entry.is_some(), "missing glyph for {ch:?}");
        }

        canvas.clear();
        let end_x = draw_font_str(
            &mut canvas,
            0,
            8,
            "┌KERN €★✓Ж┐",
            font,
            FallbackStyle::EmptyBox,
            Color::Fill,
        );
        assert!(end_x > 36);
    }

    #[test]
    fn glyph_cache_eliminates_flash_reads_and_cjk_wraps_cleanly() {
        let font = include_bytes!("../../../../assets/media/tiny5.fnt");
        let hdr = FontPackHeader::from_bytes(font[..16].try_into().unwrap());
        let mut cache = FontGlyphCache::<16>::new();
        let reads = core::cell::Cell::new(0usize);
        let mut reader = |off: usize, dst: &mut [u8]| {
            reads.set(reads.get() + 1);
            let n = dst.len().min(font.len().saturating_sub(off));
            dst[..n].copy_from_slice(&font[off..off + n]);
            n
        };

        let mut canvas = Canvas::new();
        let a1 = try_draw_font_cp_cached(
            &mut canvas,
            0,
            8,
            'Ж' as u16,
            0,
            &hdr,
            &mut reader,
            &mut cache,
            0,
            128,
            Color::Fill,
        );
        assert!(a1.is_some());
        let after_first = reads.get();
        assert!(after_first > 0);

        // Second lookup hits SRAM cache: strictly 0 storage reads
        let a2 = try_draw_font_cp_cached(
            &mut canvas,
            10,
            8,
            'Ж' as u16,
            0,
            &hdr,
            &mut reader,
            &mut cache,
            0,
            128,
            Color::Fill,
        );
        assert_eq!(a1, a2);
        assert_eq!(reads.get(), after_first);

        // Clipped marquee scrolling stays strictly within [min_x, max_x)
        canvas.clear();
        let full_w = font_str_width_chain("Настройки радио", &[font]);
        assert!(full_w > 40);
        draw_font_str_clipped_chain(
            &mut canvas,
            10,
            40,
            8,
            8,
            "Настройки радио",
            &[font],
            FallbackStyle::EmptyBox,
            Color::Fill,
        );
        for x in 0..10u8 {
            for y in 0..16u8 {
                assert!(
                    !px(&canvas, x, y),
                    "marquee bled left of min_x at ({x},{y})"
                );
            }
        }
        for x in 40..128u8 {
            for y in 0..16u8 {
                assert!(
                    !px(&canvas, x, y),
                    "marquee bled right of max_x at ({x},{y})"
                );
            }
        }

        // CJK line wrapping splits without spaces and keeps punctuation attached
        let (l1, rest) = next_wrapped_line_chain("設定画面テスト。", 24, &[font]);
        assert!(!l1.is_empty());
        assert!(!rest.is_empty());
        assert!(!rest.starts_with('。'));
    }

    #[test]
    fn bundled_language_packs_lookup_labels_and_fallback() {
        let ru = include_bytes!("../../../../assets/media/lang/ru.lng");
        let ja = include_bytes!("../../../../assets/media/lang/ja.lng");
        let zh = include_bytes!("../../../../assets/media/lang/zh.lng");
        let es = include_bytes!("../../../../assets/media/lang/es.lng");

        let mut buf = [0u8; 48];
        assert_eq!(lookup_lang_str(ru, "Settings", &mut buf), Some("Настройки"));
        assert_eq!(lookup_lang_str(ja, "Language", &mut buf), Some("言語"));
        assert_eq!(lookup_lang_str(zh, "Contrast", &mut buf), Some("对比度"));
        assert_eq!(lookup_lang_str(es, "Battery", &mut buf), Some("Batería"));

        // Natural compact/short variants for tight UI slots + automatic fallback to full form
        assert_eq!(lookup_lang_short(ru, "Restart", &mut buf), Some("Рестарт"));
        assert_eq!(
            lookup_lang_short(ja, "Reset Settings", &mut buf),
            Some("初期化")
        );
        assert_eq!(
            lookup_lang_short(zh, "Backlight Time", &mut buf),
            Some("背光")
        );
        assert_eq!(
            lookup_lang_short(es, "Max Brightness", &mut buf),
            Some("Brillo +")
        );
        assert_eq!(lookup_lang_short(ja, "Language", &mut buf), Some("言語"));

        // Self-describing ASCII & native labels
        assert_eq!(
            read_lang_label_streaming(slice_reader(ja), false, &mut buf),
            Some("Japanese (JA)")
        );
        assert_eq!(
            read_lang_label_streaming(slice_reader(ja), true, &mut buf),
            Some("日本語")
        );

        // Zero-cost fallback to English when pack is absent or key is missing
        let missing = tr_streaming(None, slice_reader(&[]), "Contrast", &mut buf);
        assert_eq!(missing, "Contrast");
        let ru_hdr = LangPackHeader::from_bytes(ru[..16].try_into().unwrap());
        assert_eq!(
            tr_streaming(
                Some(&ru_hdr),
                slice_reader(ru),
                "Untranslated Key",
                &mut buf
            ),
            "Untranslated Key"
        );

        // Verify all 6 additional ham-radio community packs decode cleanly
        let it = include_bytes!("../../../../assets/media/lang/it.lng");
        let pt = include_bytes!("../../../../assets/media/lang/pt.lng");
        let pl = include_bytes!("../../../../assets/media/lang/pl.lng");
        let de = include_bytes!("../../../../assets/media/lang/de.lng");
        let fr = include_bytes!("../../../../assets/media/lang/fr.lng");
        let uk = include_bytes!("../../../../assets/media/lang/uk.lng");
        assert_eq!(lookup_lang_str(it, "Owner", &mut buf), Some("Nominativo"));
        assert_eq!(lookup_lang_str(pt, "Language", &mut buf), Some("Idioma"));
        assert_eq!(lookup_lang_str(pl, "Audio", &mut buf), Some("Dźwięk"));
        assert_eq!(lookup_lang_str(de, "Owner", &mut buf), Some("Rufzeichen"));
        assert_eq!(lookup_lang_str(fr, "Display", &mut buf), Some("Écran"));
        assert_eq!(
            lookup_lang_str(uk, "Backlight", &mut buf),
            Some("Підсвітка")
        );
        assert_eq!(lookup_lang_str(pl, LANG_KEY_KM_LABEL, &mut buf), Some("PL"));
        assert_eq!(
            lookup_lang_str(uk, LANG_KEY_KM_LABEL, &mut buf),
            Some("УКР")
        );
    }

    #[test]
    fn render_multilingual_ui_screenshots_verify_fit() {
        extern crate std;
        use crate::icons;
        use crate::views::{
            Charset, GridState, GridTile, GridView, ListItem, ListItemKind, ListModel, ListView,
            OptionSheet, SheetOptions, SheetView, ShortString, TextPromptState, TextPromptView,
            View,
        };

        const TINY5: &[u8] = include_bytes!("../../../../assets/media/tiny5.fnt");
        const CJK_JA: &[u8] = include_bytes!("../../../../assets/media/cjk_ja.fnt");
        const CJK_ZH: &[u8] = include_bytes!("../../../../assets/media/cjk_zh.fnt");
        fn test_draw(
            canvas: &mut Canvas,
            x: i16,
            y: i16,
            cp: u16,
            min_x: i16,
            max_x: i16,
            color: Color,
        ) -> Option<i16> {
            for pack in [TINY5, CJK_JA, CJK_ZH] {
                let hdr = FontPackHeader::from_bytes(pack[..16].try_into().unwrap());
                if let Some(adv) = try_draw_font_cp_with_header(
                    canvas,
                    x,
                    y + 1,
                    cp,
                    &hdr,
                    slice_reader(pack),
                    min_x,
                    max_x,
                    color,
                ) {
                    return Some(adv);
                }
            }
            None
        }
        fn test_width(cp: u16) -> Option<i16> {
            for pack in [TINY5, CJK_JA, CJK_ZH] {
                let hdr = FontPackHeader::from_bytes(pack[..16].try_into().unwrap());
                if let Some(g) = lookup_font_glyph_streaming(&hdr, slice_reader(pack), cp) {
                    return Some(g.x_advance as i16);
                }
            }
            None
        }

        crate::text::set_ext_font_hooks(Some(test_draw), Some(test_width));

        let dump = |name: &str, canvas: &Canvas| {
            if std::env::var_os("KERN_DUMP_SCREENSHOTS").is_some() {
                let dir = std::path::Path::new("../../target/screenshots");
                let _ = std::fs::create_dir_all(dir);
                let mut raw = [0u8; 1024];
                for p in 0..8 {
                    raw[p * 128..(p + 1) * 128].copy_from_slice(&canvas.buffer[p]);
                }
                let _ = std::fs::write(dir.join(name), &raw);
            }
        };

        // 1. Settings Root in Russian (with Globe Language row focused)
        let mut c = Canvas::new();
        let ru_items = [
            ListItem::new("Экран", ListItemKind::Submenu),
            ListItem::new("Звук", ListItemKind::Submenu),
            ListItem::new(
                "Язык",
                ListItemKind::Value(ShortString::from_str("Russian")),
            ),
            ListItem::new("Система", ListItemKind::Submenu),
        ];
        let ru_icons = [
            icons::ICON_DISPLAY,
            icons::ICON_AUDIO,
            icons::ICON_GLOBE,
            icons::ICON_SYSTEM,
        ];
        let view = ListView::new();
        view.render(
            &mut c,
            &ListModel {
                title: "Настройки",
                items: &ru_items,
                selected_idx: 2,
                icons: Some(&ru_icons),
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Настройки");
        dump("settings_root_ru.raw", &c);

        // 2. Settings Display in Polish (diacritics + values + toggle)
        c.clear();
        let pl_items = [
            ListItem::new(
                "Podświetl.",
                ListItemKind::Value(ShortString::from_str("30s")),
            ),
            ListItem::new(
                "Jasność +",
                ListItemKind::Range {
                    val: 8,
                    min: 1,
                    max: 10,
                    step: 1,
                    unit: "",
                },
            ),
            ListItem::new(
                "Kontrast",
                ListItemKind::Range {
                    val: 50,
                    min: 0,
                    max: 100,
                    step: 5,
                    unit: "%",
                },
            ),
            ListItem::new("Negatyw LCD", ListItemKind::Toggle(true)),
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "Ekran",
                items: &pl_items,
                selected_idx: 0,
                icons: None,
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Ekran · Dźwięk");
        dump("settings_display_pl.raw", &c);

        // 3. Settings Audio/System in Portuguese & Italian
        c.clear();
        let pt_items = [
            ListItem::new("Áudio", ListItemKind::Submenu),
            ListItem::new("Segurança", ListItemKind::Submenu),
            ListItem::new("Calibração", ListItemKind::Submenu),
            ListItem::new(
                "Idioma",
                ListItemKind::Value(ShortString::from_str("Português")),
            ),
        ];
        let pt_icons = [
            icons::ICON_AUDIO,
            icons::ICON_SECURITY,
            icons::ICON_SYSTEM,
            icons::ICON_GLOBE,
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "Ajustes",
                items: &pt_items,
                selected_idx: 3,
                icons: Some(&pt_icons),
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Ajustes (PT)");
        dump("settings_pt.raw", &c);

        // 4a & 4b. Separate Italian (IT) and Ukrainian (UK) screens driven live from real .lng packs
        static mut ACTIVE_TEST_PACK: &'static [u8] = &[];
        fn test_lng_hook<'a>(key: &str, short: bool, out: &'a mut [u8]) -> Option<&'a str> {
            let pack = unsafe { ACTIVE_TEST_PACK };
            if pack.len() < LangPackHeader::SIZE {
                return None;
            }
            let hdr = LangPackHeader::from_bytes(pack[..16].try_into().unwrap());
            if short {
                lookup_lang_short_streaming(&hdr, slice_reader(pack), key, out)
            } else {
                lookup_lang_str_streaming(&hdr, slice_reader(pack), key, out)
            }
        }
        const LNG_IT: &[u8] = include_bytes!("../../../../assets/media/lang/it.lng");
        const LNG_UK: &[u8] = include_bytes!("../../../../assets/media/lang/uk.lng");
        let en_display_items = [
            ListItem::new(
                "Backlight",
                ListItemKind::Value(ShortString::from_str("30s")),
            ),
            ListItem::new(
                "Max Bright",
                ListItemKind::Range {
                    val: 10,
                    min: 1,
                    max: 10,
                    step: 1,
                    unit: "",
                },
            ),
            ListItem::new(
                "Contrast",
                ListItemKind::Range {
                    val: 50,
                    min: 0,
                    max: 100,
                    step: 5,
                    unit: "%",
                },
            ),
            ListItem::new("Invert LCD", ListItemKind::Toggle(false)),
        ];

        unsafe {
            ACTIVE_TEST_PACK = LNG_IT;
        }
        crate::text::set_localize_hook(Some(test_lng_hook));
        c.clear();
        view.render(
            &mut c,
            &ListModel {
                title: "Display",
                items: &en_display_items,
                selected_idx: 1,
                icons: None,
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Display");
        dump("settings_it.raw", &c);

        unsafe {
            ACTIVE_TEST_PACK = LNG_UK;
        }
        c.clear();
        view.render(
            &mut c,
            &ListModel {
                title: "Display",
                items: &en_display_items,
                selected_idx: 0,
                icons: None,
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Display");
        dump("settings_uk.raw", &c);
        crate::text::set_localize_hook(None);

        // 5. Dynamic Language Picker OptionSheet
        c.clear();
        let sheet = OptionSheet::new(
            "Language",
            SheetOptions::Packed(
                "English\0Italian (IT)\0Polish (PL)\0Portuguese (PT)\0Russian (RU)\0",
            ),
            2,
        )
        .with_radio(true);
        let mut sheet = sheet;
        sheet.hover = 2;
        SheetView::render_slide_up_marquee(&mut c, &sheet, 0, 0, true);
        dump("lang_picker_sheet.raw", &c);

        // 6. Russian Cyrillic TextInput with active 3x3 keypad guide & live cycle strip
        c.clear();
        let mut tm = TextPromptState::new(16);
        tm.show_header = true;
        let _ = tm.custom_title.push_str("Позывной");
        let _ = tm.buffer.push_str("РАДИО Б");
        tm.locale_keymap.active = true;
        tm.locale_keymap.set_label("АБВ");
        for (i, s) in [
            " ",
            ".,?!'-",
            "АБВГ",
            "ДЕЁЖ",
            "ЗИЙК",
            "ЛМНО",
            "ПРСТ",
            "УФХЦ",
            "ЧШЩЪ",
            "ЫЬЭЮЯ",
        ]
        .iter()
        .enumerate()
        {
            tm.locale_keymap.set_key(i, s);
        }
        tm.charset = Charset::Locale;
        tm.last_key = Some(2);
        tm.press_count = 1; // Highlight 'Б' in А [Б] В Г
        tm.ticks = 5;
        tm.last_activity_tick = 2;
        TextPromptView::new().render(&mut c, &tm);
        dump("text_input_ru_guide.raw", &c);

        // 7. Polish TextInput with automatic 3x3 diacritics guide
        c.clear();
        let mut pm = TextPromptState::new(16);
        pm.show_header = true;
        let _ = pm.custom_title.push_str("Znak / Nazwa");
        let _ = pm.buffer.push_str("Łódź");
        pm.locale_keymap.active = true;
        pm.locale_keymap.set_label("PL");
        for (i, s) in [
            " ",
            ".,?!'-",
            "ąćĄĆ",
            "ęĘ",
            "łŁ",
            "ńŃ",
            "óÓ",
            "śŚ",
            "źżŹŻ",
            "°€/:+-",
        ]
        .iter()
        .enumerate()
        {
            pm.locale_keymap.set_key(i, s);
        }
        pm.charset = Charset::Locale;
        pm.last_key = Some(8);
        pm.press_count = 1; // Highlight 'ż' in ź [ż] Ź Ż
        pm.ticks = 5;
        pm.last_activity_tick = 2;
        TextPromptView::new().render(&mut c, &pm);
        dump("text_input_pl_guide.raw", &c);

        // 8. Live-localized Launcher 3x2 Grid in Russian (pure English keys translated via set_localize_hook!)
        fn test_loc_ru<'a>(key: &str, short: bool, out: &'a mut [u8]) -> Option<&'a str> {
            let s = match (key, short) {
                ("Radio", _) => "Радио",
                ("Settings", true) => "Настр.",
                ("Settings", false) => "Настройки",
                ("Torch", _) => "Фонарь",
                ("About", true) => "Инфо",
                ("About", false) => "О KERN",
                ("Home", _) => "Меню",
                _ => return None,
            };
            let b = s.as_bytes();
            if b.len() > out.len() {
                return None;
            }
            out[..b.len()].copy_from_slice(b);
            core::str::from_utf8(&out[..b.len()]).ok()
        }
        crate::text::set_localize_hook(Some(test_loc_ru));
        c.clear();
        static LAUNCHER_ITEMS: [GridTile; 4] = [
            GridTile {
                title: "Radio",
                icon_bmp: icons::ICON_16_RADIO,
            },
            GridTile {
                title: "Settings",
                icon_bmp: icons::ICON_16_SETTINGS,
            },
            GridTile {
                title: "Torch",
                icon_bmp: icons::ICON_16_FLASHLIGHT,
            },
            GridTile {
                title: "About",
                icon_bmp: icons::ICON_16_APPS,
            },
        ];
        let mut gm = GridState::new(&LAUNCHER_ITEMS, "Home");
        gm.selected_idx = 1;
        GridView::new().render(&mut c, &gm);
        crate::elements::draw_negated_header(&mut c, 0, "Home");
        dump("launcher_grid_ru.raw", &c);
        crate::text::set_localize_hook(None);

        // 9. Greek Settings Root (Ελληνικά)
        c.clear();
        let el_items = [
            ListItem::new("Οθόνη", ListItemKind::Submenu),
            ListItem::new("Ήχος", ListItemKind::Submenu),
            ListItem::new(
                "Γλώσσα",
                ListItemKind::Value(ShortString::from_str("Ελληνικά")),
            ),
            ListItem::new("Σύστημα", ListItemKind::Submenu),
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "Ρυθμίσεις",
                items: &el_items,
                selected_idx: 2,
                icons: Some(&ru_icons),
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Ρυθμίσεις");
        dump("settings_el.raw", &c);

        // 10. Greek TextInput with automatic 3x3 Greek keypad guide
        c.clear();
        let mut gm_el = TextPromptState::new(16);
        gm_el.show_header = true;
        let _ = gm_el.custom_title.push_str("Διακριτ.");
        let _ = gm_el.buffer.push_str("ΑΘΗΝ");
        gm_el.locale_keymap.active = true;
        gm_el.locale_keymap.set_label("ΑΒΓ");
        for (i, s) in [
            " ", ".,?!'-", "ΑΒΓ", "ΔΕΖ", "ΗΘΙ", "ΚΛΜ", "ΝΞΟ", "ΠΡΣ", "ΤΥΦ", "ΧΨΩ",
        ]
        .iter()
        .enumerate()
        {
            gm_el.locale_keymap.set_key(i, s);
        }
        gm_el.charset = Charset::Locale;
        gm_el.last_key = Some(6);
        gm_el.press_count = 0; // Highlight 'Ν' in [Ν] Ξ Ο
        gm_el.ticks = 5;
        gm_el.last_activity_tick = 2;
        TextPromptView::new().render(&mut c, &gm_el);
        dump("text_input_el_guide.raw", &c);

        // 11. Dutch Settings (Nederlands)
        c.clear();
        let nl_items = [
            ListItem::new(
                "Lichtduur",
                ListItemKind::Value(ShortString::from_str("30s")),
            ),
            ListItem::new(
                "Helder +",
                ListItemKind::Range {
                    val: 8,
                    min: 1,
                    max: 10,
                    step: 1,
                    unit: "",
                },
            ),
            ListItem::new(
                "Taal",
                ListItemKind::Value(ShortString::from_str("Nederlands")),
            ),
            ListItem::new("Negatief", ListItemKind::Toggle(true)),
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "Instell.",
                items: &nl_items,
                selected_idx: 2,
                icons: None,
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "Instell. (NL)");
        dump("settings_nl.raw", &c);

        // 12. Japanese Settings (日本語 via cjk_ja.fnt)
        c.clear();
        let ja_items = [
            ListItem::new("画面", ListItemKind::Submenu),
            ListItem::new("音声", ListItemKind::Submenu),
            ListItem::new("言語", ListItemKind::Value(ShortString::from_str("日本語"))),
            ListItem::new("システム", ListItemKind::Submenu),
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "設定",
                items: &ja_items,
                selected_idx: 2,
                icons: Some(&ru_icons),
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "設定 (JA)");
        dump("settings_ja.raw", &c);

        // 13. Chinese Settings (中文 via cjk_zh.fnt)
        c.clear();
        let zh_items = [
            ListItem::new("显示", ListItemKind::Submenu),
            ListItem::new("音频", ListItemKind::Submenu),
            ListItem::new("语言", ListItemKind::Value(ShortString::from_str("中文"))),
            ListItem::new("系统", ListItemKind::Submenu),
        ];
        view.render(
            &mut c,
            &ListModel {
                title: "设置",
                items: &zh_items,
                selected_idx: 2,
                icons: Some(&ru_icons),
                is_editing: false,
                is_pressed: false,
            },
        );
        crate::elements::draw_negated_header(&mut c, 0, "设置 (ZH)");
        dump("settings_zh.raw", &c);

        crate::text::set_ext_font_hooks(None, None);
    }
}
