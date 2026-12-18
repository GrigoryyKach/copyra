//! What the clipboard holds, turned into items and back. Everything here is pure (bytes in, bytes out) and
//! testable without a clipboard; the system calls live in `clip_win.rs` and `clip_linux.rs`.

use crate::store::{Kind, NewItem, MAX_HTML, MAX_PIXELS, MAX_PNG, MAX_TEXT};
use image::{ExtendedColorType, ImageEncoder, RgbaImage};

/// The longest side of a thumbnail, in pixels.
pub const THUMB: u32 = 128;
/// Image files bigger than this get no thumbnail.
pub const MAX_THUMB_FILE: u64 = 20 << 20;

/// The formats a copy may carry that say "do not record me".
#[derive(Default, Clone, Copy, Debug)]
pub struct Flags {
    /// `ExcludeClipboardContentFromMonitorProcessing` is present.
    pub exclude_monitor: bool,
    /// `CanIncludeInClipboardHistory` holds 0.
    pub no_history: bool,
    /// `Clipboard Viewer Ignore` is present.
    pub viewer_ignore: bool,
    /// Linux: `x-kde-passwordManagerHint` is `secret`, or `CLIPBOARD_STATE` is `sensitive`.
    pub secret: bool,
    /// Our own marker format: Copyra put this on the clipboard itself.
    pub own: bool,
}

impl Flags {
    pub fn recordable(&self) -> bool {
        !(self.exclude_monitor || self.no_history || self.viewer_ignore || self.secret || self.own)
    }
}

/// The raw formats read from the clipboard.
#[derive(Default, Clone)]
pub struct Raw {
    pub text: Option<String>,
    pub html: Option<Vec<u8>>,
    pub png: Option<Vec<u8>>,
    /// `CF_DIBV5` or `CF_DIB`.
    pub dib: Option<Vec<u8>>,
    pub files: Vec<String>,
    /// A format was over its size limit and was not even read: the copy is skipped whole.
    pub too_big: bool,
}

/// Decides what to record. Text wins over everything when it is not blank; then files; then an image.
/// `None`: nothing worth recording, or the copy is over a limit (it is skipped whole, never cut).
pub fn build_item(raw: &Raw, record_images: bool) -> Option<NewItem> {
    if raw.too_big {
        return None;
    }
    if let Some(t) = raw.text.as_deref().filter(|t| !t.trim().is_empty()) {
        if t.len() > MAX_TEXT {
            return None;
        }
        let html = raw.html.clone().filter(|h| h.len() <= MAX_HTML);
        return Some(NewItem { kind: Kind::Text, text: t.replace("\r\n", "\n"), html, ..Default::default() });
    }
    if !raw.files.is_empty() {
        return Some(NewItem { kind: Kind::Files, files: raw.files.clone(), ..Default::default() });
    }
    if !record_images {
        return None;
    }
    if let Some(png) = &raw.png {
        if png.len() > MAX_PNG {
            return None;
        }
        let (w, h) = png_size(png)?;
        if w as u64 * h as u64 > MAX_PIXELS {
            return None;
        }
        let thumb = if w as u64 * h as u64 <= 36_000_000 { decode_png(png).and_then(|(w, h, rgba)| thumbnail(w, h, &rgba)) } else { None };
        return Some(NewItem { kind: Kind::Image, png: Some(png.clone()), thumb, w, h, ..Default::default() });
    }
    if let Some(dib) = &raw.dib {
        let (w, h) = dib_size(dib)?;
        if w as u64 * h as u64 > MAX_PIXELS {
            return None;
        }
        let (w, h, rgba) = dib_to_rgba(dib)?;
        let png = encode_png(w, h, &rgba)?;
        if png.len() > MAX_PNG {
            return None;
        }
        let thumb = thumbnail(w, h, &rgba);
        return Some(NewItem { kind: Kind::Image, png: Some(png), thumb, w, h, ..Default::default() });
    }
    None
}

// ───────────── images ─────────────

pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(rgba.len() / 3);
    image::codecs::png::PngEncoder::new_with_quality(&mut out, image::codecs::png::CompressionType::Fast, image::codecs::png::FilterType::Sub)
        .write_image(rgba, w, h, ExtendedColorType::Rgba8)
        .ok()?;
    Some(out)
}

pub fn decode_png(png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let img = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.into_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}

/// The size from the PNG header, without decoding the picture.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    use image::ImageDecoder;
    let d = image::codecs::png::PngDecoder::new(std::io::Cursor::new(png)).ok()?;
    Some(d.dimensions())
}

/// A PNG of at most `THUMB` pixels on the longest side.
pub fn thumbnail(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let img = RgbaImage::from_raw(w, h, rgba.to_vec())?;
    let (tw, th) = if w >= h { (THUMB.min(w), (h as u64 * THUMB.min(w) as u64 / w as u64).max(1) as u32) } else { ((w as u64 * THUMB.min(h) as u64 / h as u64).max(1) as u32, THUMB.min(h)) };
    let small = image::imageops::thumbnail(&img, tw, th);
    encode_png(small.width(), small.height(), small.as_raw())
}

/// A thumbnail of an image file (PNG or JPEG), or `None`.
pub fn file_thumbnail(path: &str) -> Option<Vec<u8>> {
    let lower = path.to_lowercase();
    if !(lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")) {
        return None;
    }
    if std::fs::metadata(path).ok()?.len() > MAX_THUMB_FILE {
        return None;
    }
    let img = image::open(path).ok()?;
    if img.width() as u64 * img.height() as u64 > 36_000_000 {
        return None;
    }
    let rgba = img.into_rgba8();
    thumbnail(rgba.width(), rgba.height(), rgba.as_raw())
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Width and height from a DIB header.
pub fn dib_size(dib: &[u8]) -> Option<(u32, u32)> {
    let hs = u32_at(dib, 0)?;
    if hs < 40 {
        return None;
    }
    let w = u32_at(dib, 4)? as i32;
    let h = u32_at(dib, 8)? as i32;
    (w > 0 && h != 0).then_some((w as u32, h.unsigned_abs()))
}

fn channel(px: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    let v = (px & mask) >> shift;
    if max == 255 {
        v as u8
    } else {
        (v as u64 * 255 / max as u64) as u8
    }
}

/// Converts `CF_DIB` / `CF_DIBV5` bytes to RGBA. Handles bottom-up and top-down, 24 and 32 bits, bit fields, and
/// the alpha channel that many programs leave at zero (then the picture is opaque).
pub fn dib_to_rgba(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let hs = u32_at(dib, 0)? as usize;
    let (w, h) = dib_size(dib)?;
    let top_down = (u32_at(dib, 8)? as i32) < 0;
    let bpp = u16_at(dib, 14)? as u32;
    let comp = u32_at(dib, 16)?;
    if !(bpp == 24 || bpp == 32) || !matches!(comp, 0 | 3 | 6) || (bpp == 24 && comp != 0) {
        return None;
    }
    // Bit masks: after a 40-byte header they follow it; larger headers carry them at offset 40.
    let mut masks = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0];
    let mut has_alpha_mask = false;
    let mut data_start = hs;
    if comp == 3 || comp == 6 {
        let n = if comp == 6 { 4 } else { 3 };
        for (i, m) in masks.iter_mut().take(n).enumerate() {
            *m = u32_at(dib, 40 + i * 4)?;
        }
        if hs == 40 {
            data_start += n * 4;
        }
        has_alpha_mask = n == 4 || (hs >= 56 && u32_at(dib, 52).unwrap_or(0) != 0);
        if has_alpha_mask && n == 3 {
            masks[3] = u32_at(dib, 52)?;
        }
    } else if hs >= 108 {
        // V4/V5 with plain RGB: alpha lives in the fourth byte.
        has_alpha_mask = true;
        masks[3] = 0xff00_0000;
    }
    let colors = u32_at(dib, 32).unwrap_or(0) as usize;
    if bpp <= 8 {
        data_start += colors * 4;
    }
    let stride = (w as usize * bpp as usize).div_ceil(32) * 4;
    let need = data_start.checked_add(stride.checked_mul(h as usize)?)?;
    if dib.len() < need {
        return None;
    }
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let mut any_alpha = false;
    for y in 0..h as usize {
        let src_row = if top_down { y } else { h as usize - 1 - y };
        let row = &dib[data_start + src_row * stride..][..stride];
        for x in 0..w as usize {
            let o = (y * w as usize + x) * 4;
            let (r, g, b, a);
            if bpp == 24 {
                (b, g, r, a) = (row[x * 3], row[x * 3 + 1], row[x * 3 + 2], 255);
            } else {
                let px = u32::from_le_bytes(row[x * 4..x * 4 + 4].try_into().ok()?);
                if comp == 0 {
                    (b, g, r) = ((px & 0xff) as u8, (px >> 8 & 0xff) as u8, (px >> 16 & 0xff) as u8);
                    a = if has_alpha_mask { (px >> 24) as u8 } else { 255 };
                } else {
                    (r, g, b) = (channel(px, masks[0]), channel(px, masks[1]), channel(px, masks[2]));
                    a = if has_alpha_mask { channel(px, masks[3]) } else { 255 };
                }
            }
            any_alpha |= a != 0;
            out[o..o + 4].copy_from_slice(&[r, g, b, a]);
        }
    }
    if !any_alpha {
        // An all-zero alpha channel means "not used", not "invisible".
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    Some((w, h, out))
}

/// `CF_DIB` bytes for a picture: a 40-byte header and bottom-up 32-bit BGRA rows (all programs read this).
pub fn build_dib(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity(40 + stride * h as usize);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&((stride * h as usize) as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for row in (0..h as usize).rev() {
        for px in rgba[row * stride..(row + 1) * stride].chunks_exact(4) {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    out
}

// ───────────── files ─────────────

/// The paths in a `CF_HDROP` block (`DROPFILES` header, then NUL-separated names, two NULs at the end).
pub fn parse_hdrop(b: &[u8]) -> Vec<String> {
    let (Some(off), Some(wide)) = (u32_at(b, 0), u32_at(b, 16)) else { return Vec::new() };
    let Some(rest) = b.get(off as usize..) else { return Vec::new() };
    if wide != 0 {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        units.split(|u| *u == 0).take_while(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
    } else {
        rest.split(|c| *c == 0).take_while(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect()
    }
}

pub fn build_hdrop(files: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    out.extend_from_slice(&[0u8; 8]); // pt
    out.extend_from_slice(&0u32.to_le_bytes()); // fNC
    out.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for f in files {
        for u in f.encode_utf16() {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    out.extend_from_slice(&[0, 0]);
    out
}

/// The text of `CF_UNICODETEXT` bytes: up to the first NUL.
pub fn utf16_text(b: &[u8]) -> String {
    let units: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|u| *u != 0).collect();
    String::from_utf16_lossy(&units)
}

/// `CF_UNICODETEXT` bytes: CRLF line breaks, NUL terminated.
pub fn text_to_utf16(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2 + 2);
    let mut prev_cr = false;
    for c in text.chars() {
        if c == '\n' && !prev_cr {
            out.extend_from_slice(&13u16.to_le_bytes());
        }
        prev_cr = c == '\r';
        let mut b = [0u16; 2];
        for u in c.encode_utf16(&mut b) {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }
    out.extend_from_slice(&[0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(w: i32, h: i32, bpp: u16, comp: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&40u32.to_le_bytes());
        v.extend_from_slice(&w.to_le_bytes());
        v.extend_from_slice(&h.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&bpp.to_le_bytes());
        v.extend_from_slice(&comp.to_le_bytes());
        v.extend_from_slice(&[0u8; 20]);
        v
    }

    #[test]
    fn dib_24_bit_bottom_up_with_row_padding() {
        // 1 pixel wide: each row is 3 bytes + 1 byte of padding. The first stored row is the bottom one.
        let mut d = header(1, 2, 24, 0);
        d.extend_from_slice(&[1, 2, 3, 0, /* bottom: B G R */ 10, 20, 30, 0 /* top */]);
        let (w, h, px) = dib_to_rgba(&d).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(px, vec![30, 20, 10, 255, 3, 2, 1, 255]);
    }

    #[test]
    fn dib_32_bit_top_down_and_zero_alpha_is_opaque() {
        let mut d = header(2, -1, 32, 0);
        d.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        let (_, _, px) = dib_to_rgba(&d).unwrap();
        assert_eq!(px, vec![3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn dib_bitfields_with_alpha_and_a_five_six_five_free_layout() {
        // 32-bit BI_BITFIELDS, masks after the 40-byte header: R=0xff0000 G=0xff00 B=0xff.
        let mut d = header(1, 1, 32, 3);
        for m in [0x00ff_0000u32, 0xff00, 0xff] {
            d.extend_from_slice(&m.to_le_bytes());
        }
        d.extend_from_slice(&0x0010_2030u32.to_le_bytes());
        let (_, _, px) = dib_to_rgba(&d).unwrap();
        assert_eq!(px, vec![0x10, 0x20, 0x30, 255]);
        // Version 5 header with a real alpha channel.
        let mut v5 = vec![0u8; 124];
        v5[0..4].copy_from_slice(&124u32.to_le_bytes());
        v5[4..8].copy_from_slice(&1i32.to_le_bytes());
        v5[8..12].copy_from_slice(&1i32.to_le_bytes());
        v5[12..14].copy_from_slice(&1u16.to_le_bytes());
        v5[14..16].copy_from_slice(&32u16.to_le_bytes());
        v5[16..20].copy_from_slice(&3u32.to_le_bytes());
        for (i, m) in [0x00ff_0000u32, 0xff00, 0xff, 0xff00_0000].iter().enumerate() {
            v5[40 + i * 4..44 + i * 4].copy_from_slice(&m.to_le_bytes());
        }
        v5.extend_from_slice(&0x8010_2030u32.to_le_bytes());
        let (_, _, px) = dib_to_rgba(&v5).unwrap();
        assert_eq!(px, vec![0x10, 0x20, 0x30, 0x80]);
    }

    #[test]
    fn broken_or_unsupported_dibs_are_refused() {
        assert!(dib_to_rgba(b"short").is_none());
        let mut d = header(100, 100, 24, 0);
        d.extend_from_slice(&[0; 10]);
        assert!(dib_to_rgba(&d).is_none(), "truncated pixel data");
        assert!(dib_to_rgba(&header(1, 1, 8, 0)).is_none(), "palette pictures are not handled");
    }

    #[test]
    fn png_round_trip_and_thumbnail_size() {
        let rgba: Vec<u8> = (0..40 * 20).flat_map(|i| [(i % 251) as u8, 7, 9, 255]).collect();
        let png = encode_png(40, 20, &rgba).unwrap();
        assert_eq!(png_size(&png), Some((40, 20)));
        assert_eq!(decode_png(&png).unwrap(), (40, 20, rgba.clone()));
        let big = vec![200u8; 400 * 100 * 4];
        let t = thumbnail(400, 100, &big).unwrap();
        assert_eq!(png_size(&t), Some((128, 32)));
        // From a bottom-up DIB we built ourselves, back to the same pixels.
        let dib = build_dib(40, 20, &rgba);
        assert_eq!(dib_to_rgba(&dib).unwrap().2, rgba);
    }

    #[test]
    fn hdrop_round_trip_with_cyrillic_and_spaces() {
        let files = vec!["C:\\Users\\me\\Мои файлы\\отчёт 1.pdf".to_string(), "D:\\a.txt".to_string()];
        assert_eq!(parse_hdrop(&build_hdrop(&files)), files);
        assert!(parse_hdrop(b"x").is_empty());
        assert!(parse_hdrop(&build_hdrop(&[])).is_empty());
    }

    #[test]
    fn text_round_trip_with_crlf() {
        let b = text_to_utf16("a\nb\r\nc ёж 😀");
        assert_eq!(utf16_text(&b), "a\r\nb\r\nc ёж 😀");
        assert_eq!(utf16_text(&[0x41, 0, 0, 0, 0x42, 0]), "A", "stops at the first NUL");
    }

    #[test]
    fn build_item_prefers_text_then_files_then_images_and_skips_what_is_too_big() {
        let png = encode_png(2, 2, &[255u8; 16]).unwrap();
        let raw = Raw { text: Some("hello\r\nworld".into()), png: Some(png.clone()), files: vec!["C:\\x".into()], ..Default::default() };
        let i = build_item(&raw, true).unwrap();
        assert_eq!((i.kind, i.text.as_str()), (Kind::Text, "hello\nworld"));
        // Blank text does not win.
        let raw = Raw { text: Some("  \r\n ".into()), png: Some(png.clone()), ..Default::default() };
        let i = build_item(&raw, true).unwrap();
        assert_eq!((i.kind, i.w, i.h), (Kind::Image, 2, 2));
        assert!(i.thumb.is_some());
        assert!(build_item(&raw, false).is_none(), "images off");
        let raw = Raw { files: vec!["C:\\x".into()], png: Some(png), ..Default::default() };
        assert_eq!(build_item(&raw, true).unwrap().kind, Kind::Files);
        // Over the limits: skipped whole.
        let huge = Raw { text: Some("a".repeat(MAX_TEXT + 1)), ..Default::default() };
        assert!(build_item(&huge, true).is_none());
        let at_limit = Raw { text: Some("a".repeat(MAX_TEXT)), html: Some(vec![0; MAX_HTML + 1]), ..Default::default() };
        let i = build_item(&at_limit, true).unwrap();
        assert!(i.html.is_none(), "an HTML block over 1 MB is dropped, the text stays");
        assert!(build_item(&Raw::default(), true).is_none());
    }

    #[test]
    fn privacy_flags_block_recording() {
        assert!(Flags::default().recordable());
        for f in [
            Flags { exclude_monitor: true, ..Default::default() },
            Flags { no_history: true, ..Default::default() },
            Flags { viewer_ignore: true, ..Default::default() },
            Flags { secret: true, ..Default::default() },
            Flags { own: true, ..Default::default() },
        ] {
            assert!(!f.recordable(), "{f:?}");
        }
    }
}
