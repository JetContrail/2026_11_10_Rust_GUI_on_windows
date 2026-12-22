use paint_domain::{CanvasSize, PixelRect, RasterImage};

/// Copies the pixels of `rect` (clamped to the image) into a tightly packed
/// RGBA buffer, e.g. for partial GPU texture updates.
pub fn extract_region(image: &RasterImage, rect: PixelRect) -> Vec<u8> {
    let rect = rect.clamp_to(image.size());
    let stride = image.width() as usize * 4;
    let row_len = rect.width as usize * 4;
    let mut out = Vec::with_capacity(row_len * rect.height as usize);
    for y in rect.y..rect.bottom() {
        let start = y as usize * stride + rect.x as usize * 4;
        out.extend_from_slice(&image.pixels()[start..start + row_len]);
    }
    out
}

/// The pixels of `rect` (clamped to the image) as a new image; `None` when
/// the rectangle is empty.
pub fn crop(image: &RasterImage, rect: PixelRect) -> Option<RasterImage> {
    let rect = rect.clamp_to(image.size());
    let size = CanvasSize::new(rect.width, rect.height).ok()?;
    RasterImage::from_rgba(size, extract_region(image, rect)).ok()
}

/// Smallest rectangle containing every pixel that is not fully
/// transparent; `None` for a fully transparent image.
pub fn content_bounds(image: &RasterImage) -> Option<PixelRect> {
    let width = image.width() as usize;
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (u32::MAX, u32::MAX, 0, 0);
    for (i, px) in image.pixels().as_chunks::<4>().0.iter().enumerate() {
        if px[3] != 0 {
            let (x, y) = ((i % width) as u32, (i / width) as u32);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    (min_x <= max_x).then(|| PixelRect::new(min_x, min_y, max_x - min_x + 1, max_y - min_y + 1))
}

/// Copies `rect` from `src` to the same place in `dst` (images of equal size).
pub fn copy_region(src: &RasterImage, dst: &mut RasterImage, rect: PixelRect) {
    if src.size() != dst.size() {
        return;
    }
    let rect = rect.clamp_to(src.size());
    let stride = src.width() as usize * 4;
    let row_len = rect.width as usize * 4;
    for y in rect.y..rect.bottom() {
        let start = y as usize * stride + rect.x as usize * 4;
        dst.pixels_mut()[start..start + row_len]
            .copy_from_slice(&src.pixels()[start..start + row_len]);
    }
}

/// Copies `src` to the top-left corner of `dst`; parts that do not fit are
/// dropped.
pub(crate) fn copy_top_left(src: &RasterImage, dst: &mut RasterImage) {
    let rows = src.height().min(dst.height()) as usize;
    let row_len = src.width().min(dst.width()) as usize * 4;
    let (src_stride, dst_stride) = (src.width() as usize * 4, dst.width() as usize * 4);
    for row in 0..rows {
        let (s, d) = (row * src_stride, row * dst_stride);
        dst.pixels_mut()[d..d + row_len].copy_from_slice(&src.pixels()[s..s + row_len]);
    }
}

/// Writes a tightly packed RGBA buffer produced by [`extract_region`] back.
pub(crate) fn write_region(dst: &mut RasterImage, rect: PixelRect, data: &[u8]) {
    let rect = rect.clamp_to(dst.size());
    let stride = dst.width() as usize * 4;
    let row_len = rect.width as usize * 4;
    if data.len() != row_len * rect.height as usize {
        return;
    }
    for (row, y) in (rect.y..rect.bottom()).enumerate() {
        let start = y as usize * stride + rect.x as usize * 4;
        dst.pixels_mut()[start..start + row_len]
            .copy_from_slice(&data[row * row_len..(row + 1) * row_len]);
    }
}

#[cfg(test)]
mod tests {
    use paint_domain::{CanvasSize, Color};

    use super::*;

    #[test]
    fn extract_and_write_round_trip() {
        let size = CanvasSize::new(4, 4).unwrap();
        let mut img = RasterImage::transparent(size);
        img.set_pixel(1, 2, Color::rgb(1, 2, 3));
        let rect = PixelRect::new(1, 1, 2, 2);
        let data = extract_region(&img, rect);
        assert_eq!(data.len(), 16);
        assert_eq!(&data[8..12], &[1, 2, 3, 255]);

        let mut other = RasterImage::transparent(size);
        write_region(&mut other, rect, &data);
        assert_eq!(other, img);
    }

    #[test]
    fn extract_clamps_to_image() {
        let img = RasterImage::transparent(CanvasSize::new(4, 4).unwrap());
        assert_eq!(extract_region(&img, PixelRect::new(3, 3, 10, 10)).len(), 4);
    }

    #[test]
    fn crop_returns_the_clamped_rect() {
        let mut img = RasterImage::transparent(CanvasSize::new(4, 4).unwrap());
        img.set_pixel(3, 3, Color::WHITE);
        let cropped = crop(&img, PixelRect::new(2, 2, 10, 10)).unwrap();
        assert_eq!(cropped.size(), CanvasSize::new(2, 2).unwrap());
        assert_eq!(cropped.pixel(1, 1), Some(Color::WHITE));
        assert!(crop(&img, PixelRect::new(4, 0, 2, 2)).is_none());
    }

    #[test]
    fn content_bounds_skip_transparent_margins() {
        let mut img = RasterImage::transparent(CanvasSize::new(6, 5).unwrap());
        assert_eq!(content_bounds(&img), None);
        img.set_pixel(1, 3, Color::rgba(0, 0, 0, 1));
        img.set_pixel(4, 2, Color::WHITE);
        assert_eq!(content_bounds(&img), Some(PixelRect::new(1, 2, 4, 2)));
    }

    #[test]
    fn copy_region_copies_only_rect() {
        let size = CanvasSize::new(3, 3).unwrap();
        let src = RasterImage::filled(size, Color::WHITE);
        let mut dst = RasterImage::transparent(size);
        copy_region(&src, &mut dst, PixelRect::new(0, 0, 1, 3));
        assert_eq!(dst.pixel(0, 2), Some(Color::WHITE));
        assert_eq!(dst.pixel(1, 0), Some(Color::TRANSPARENT));
    }
}
