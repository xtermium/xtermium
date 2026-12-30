//! Pictures of a remote desktop and its clipboard, as plain bytes: what crosses the clipboard (CF_DIB, PNG)
//! and what the desktop shows. The desktop's side of it is a server's, so nothing here may trust it. It
//! needs nothing else of xtermium: checks/ builds this file on its own to fuzz and time it.

/// A picture bigger than this doesn't cross the clipboard (the helper's limit, `clip::MAX_IMAGE`): 4K
/// screenshots pass, 8K ones don't.
pub const MAX_IMAGE: usize = 60 << 20;

/// RGBA pixels as a PNG file ("" if that fails): the desktop's programs that take pictures with
/// transparency (and GNOME's, which take nothing else) paste it.
pub fn to_png(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut out = vec![];
    let enc = image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Fast,
        Default::default(),
    );
    match enc.write_image(rgba, w as u32, h as u32, image::ExtendedColorType::Rgba8) {
        Ok(()) => out,
        Err(_) => vec![],
    }
}

/// A picture from the desktop, a PNG file or a CF_DIB, as (width, height, RGBA). A PNG may not
/// unpack to more than `MAX_IMAGE`.
pub fn from_picture(d: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    if !d.starts_with(b"\x89PNG") {
        return from_dib(d);
    }
    let mut r = image::ImageReader::with_format(std::io::Cursor::new(d), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MAX_IMAGE as u64 * 2);
    r.limits(limits);
    let img = r.decode().ok()?.into_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    (w * h * 4 <= MAX_IMAGE).then(|| (w, h, img.into_raw()))
}

/// RGBA pixels (rows top to bottom) as CF_DIB, what Windows pastes pictures from: a 40-byte
/// BITMAPINFOHEADER, then 32-bit BGRA rows bottom to top.
pub fn to_dib(w: usize, h: usize, rgba: &[u8]) -> Vec<u8> {
    let mut d = Vec::with_capacity(40 + rgba.len());
    for v in [40, w as u32, h as u32] {
        d.extend_from_slice(&v.to_le_bytes());
    }
    d.extend_from_slice(&[1, 0, 32, 0]); // one plane, 32 bits a pixel
    // Uncompressed (BI_RGB), the pixels' size, then resolution and palette left out.
    for v in [0, (w * h * 4) as u32, 0, 0, 0, 0] {
        d.extend_from_slice(&v.to_le_bytes());
    }
    for row in rgba.chunks_exact(w * 4).rev() {
        for px in row.as_chunks::<4>().0 {
            d.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    d
}

/// CF_DIB (as `to_dib` makes, or 24-bit, top-down, or with BITFIELDS masks as Windows makes)
/// as (width, height, RGBA rows top to bottom). None for what isn't a 24- or 32-bit picture.
pub fn from_dib(d: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let u32_at = |i: usize| Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
    let header = u32_at(0)? as usize;
    let (w, h) = (u32_at(4)? as i32, u32_at(8)? as i32);
    let bits = usize::from(u16::from_le_bytes(d.get(14..16)?.try_into().ok()?));
    let (compression, colours) = (u32_at(16)?, u32_at(32)? as usize);
    if header < 40 || w <= 0 || h == 0 || !matches!(bits, 24 | 32) || !matches!(compression, 0 | 3) {
        return None;
    }
    let (w, top_down, h) = (w as usize, h < 0, h.unsigned_abs() as usize);
    if w.checked_mul(h)?.checked_mul(4)? > MAX_IMAGE {
        return None;
    }
    // BITFIELDS puts three colour masks after a plain header (taken as the usual BGR order).
    let masks = if compression == 3 && header == 40 { 12 } else { 0 };
    let start = header + masks + colours * 4;
    let (bpp, stride) = (bits / 8, (w * bits / 8 + 3) & !3);
    let px = d.get(start..start + stride * h)?;
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = &px[if top_down { y } else { h - 1 - y } * stride..][..w * bpp];
        for p in row.chunks_exact(bpp) {
            out.extend_from_slice(&[p[2], p[1], p[0], if bpp == 4 { p[3] } else { 0xFF }]);
        }
    }
    // Most 32-bit pictures leave alpha at 0, meaning "no alpha": shown opaque.
    if bpp == 4 && out.as_chunks::<4>().0.iter().all(|p| p[3] == 0) {
        out.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p[3] = 0xFF);
    }
    Some((w, h, out))
}

/// A remote desktop's picture as RGBA, for automation's screenshots.
#[derive(Clone, Default)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Picture {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![0; w * h * 4] }
    }

    /// Paints a frame's changed areas: `[x][y][w][h: u16 LE][w*h RGBA]`, back to back.
    pub fn paint(&mut self, mut body: &[u8]) {
        let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]) as usize;
        while body.len() >= 8 {
            let (x, y, w, h) = (u16_at(body, 0), u16_at(body, 2), u16_at(body, 4), u16_at(body, 6));
            let Some(data) = body.get(8..8 + w * h * 4) else { return };
            let n = w.min(self.w.saturating_sub(x));
            // (Beyond the right edge there is no row to paint in, not even nothing of it.)
            for row in 0..if n > 0 { h.min(self.h.saturating_sub(y)) } else { 0 } {
                let dst = ((y + row) * self.w + x) * 4;
                self.px[dst..dst + n * 4].copy_from_slice(&data[row * w * 4..][..n * 4]);
            }
            body = &body[8 + w * h * 4..];
        }
    }
}

#[cfg(test)]
mod tests {
    /// Pictures cross the clipboard as CF_DIB and come back as they went; Windows' own forms
    /// (24-bit with padded rows, top-down, alpha left at 0) read right too; PNG files both ways.
    #[test]
    fn clipboard_pictures() {
        // 3x2: red, green, blue / white, black, half-transparent grey.
        let rgba = [255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255, 9, 9, 9, 128];
        let dib = super::to_dib(3, 2, &rgba);
        assert_eq!(dib.len(), 40 + 24);
        assert_eq!(dib[40..44], [255, 255, 255, 255]); // bottom row first, as BGRA
        assert_eq!(super::from_dib(&dib), Some((3, 2, rgba.to_vec())));

        // 24-bit, top-down (negative height): rows padded to 4 bytes.
        let mut d = super::to_dib(2, 1, &[0; 8])[..40].to_vec();
        d[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        d[14] = 24;
        d.extend_from_slice(&[1, 2, 3, 4, 5, 6, 0, 0]);
        assert_eq!(super::from_dib(&d), Some((2, 1, vec![3, 2, 1, 255, 6, 5, 4, 255])));

        // 32-bit with alpha all 0: opaque.
        let zero = super::to_dib(1, 1, &[7, 8, 9, 0]);
        assert_eq!(super::from_dib(&zero), Some((1, 1, vec![7, 8, 9, 255])));
        assert_eq!(super::from_dib(&dib[..50]), None); // cut short

        let png = super::to_png(3, 2, &rgba);
        assert_eq!(super::from_picture(&png), Some((3, 2, rgba.to_vec())));
        assert_eq!(super::from_picture(&dib), Some((3, 2, rgba.to_vec())));
        assert_eq!(super::from_picture(&png[..30]), None);
    }

    /// Areas beside the desktop paint nothing. (Found by fuzzing, checks/fuzz.)
    #[test]
    fn areas_beside_the_desktop() {
        let mut p = super::Picture::new(33, 17);
        p.paint(&[0, 8, 0, 0, 0, 0, 0, 8]);
        p.paint(&[[34, 0, 0, 0, 1, 0, 1, 0], [9; 8]].concat()[..12]);
        assert!(p.px.iter().all(|&b| b == 0));
    }
}
