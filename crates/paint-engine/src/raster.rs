use paint_domain::{CanvasSize, DrawOp, PixelRect, Point, RasterImage};

use crate::blend::{blend_over, erase};
use crate::region::crop;
use crate::text::{FontLibrary, text_bounds, text_mask};

/// Rendering quality options and resources.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderOptions {
    /// Smooth (anti-aliased) brush and glyph edges.
    pub antialias: bool,
    /// Fonts used for [`DrawOp::Text`].
    pub fonts: FontLibrary,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            antialias: true,
            fonts: FontLibrary::default(),
        }
    }
}

/// Pixel area an operation may modify (clamped to the canvas).
pub fn op_bounds(op: &DrawOp, canvas: CanvasSize, options: &RenderOptions) -> PixelRect {
    match op {
        DrawOp::Stroke { width, points, .. } | DrawOp::Erase { width, points } => {
            stroke_bounds(points, width.px() as f32 / 2.0, canvas)
        }
        DrawOp::ClearRect { rect } => rect.clamp_to(canvas),
        DrawOp::Text {
            text,
            origin,
            size,
            font,
            ..
        } => text_bounds(&options.fonts, font, text, *origin, *size, canvas),
        DrawOp::Move { rect, dx, dy } => rect
            .clamp_to(canvas)
            .union(rect.translated(*dx, *dy, canvas)),
        DrawOp::Image { x, y, image } => image_bounds(*x, *y, image, canvas),
    }
}

/// Canvas area covered by `image` placed at `(x, y)`.
fn image_bounds(x: i32, y: i32, image: &RasterImage, canvas: CanvasSize) -> PixelRect {
    let at_origin = PixelRect::new(0, 0, image.width(), image.height());
    at_origin.translated(x, y, canvas)
}

fn stroke_bounds(points: &[Point], radius: f32, canvas: CanvasSize) -> PixelRect {
    let finite = points.iter().filter(|p| p.is_finite());
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let mut any = false;
    for p in finite {
        any = true;
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    if !any {
        return PixelRect::default();
    }
    let pad = radius + 1.0;
    PixelRect::from_corners(
        Point::new(min_x - pad, min_y - pad),
        Point::new(max_x + pad, max_y + pad),
        canvas,
    )
}

/// Renders `op` onto `target` and returns the modified area.
pub fn render_op(target: &mut RasterImage, op: &DrawOp, options: &RenderOptions) -> PixelRect {
    let canvas = target.size();
    let bounds = op_bounds(op, canvas, options);
    if bounds.is_empty() {
        return bounds;
    }
    match op {
        DrawOp::Stroke {
            color,
            width,
            points,
        } => {
            let mask = coverage_mask(points, width.px() as f32 / 2.0, bounds, options);
            apply_mask(target, bounds, &mask, |px, c| {
                blend_over(px, color.to_array(), c);
            });
        }
        DrawOp::Erase { width, points } => {
            let mask = coverage_mask(points, width.px() as f32 / 2.0, bounds, options);
            apply_mask(target, bounds, &mask, erase);
        }
        DrawOp::ClearRect { rect } => clear_rect(target, *rect),
        DrawOp::Text {
            text,
            origin,
            size,
            color,
            font,
        } => {
            let mut mask = text_mask(&options.fonts, font, text, *origin, *size, bounds);
            if !options.antialias {
                for c in &mut mask {
                    *c = if *c >= 0.5 { 1.0 } else { 0.0 };
                }
            }
            apply_mask(target, bounds, &mask, |px, c| {
                blend_over(px, color.to_array(), c);
            });
        }
        DrawOp::Move { rect, dx, dy } => {
            let rect = rect.clamp_to(canvas);
            if let Some(content) = crop(target, rect) {
                clear_rect(target, rect);
                draw_image(target, rect.x as i32 + dx, rect.y as i32 + dy, &content);
            }
        }
        DrawOp::Image { x, y, image } => draw_image(target, *x, *y, image),
    }
    bounds
}

fn clear_rect(target: &mut RasterImage, rect: PixelRect) {
    let stride = target.width() as usize * 4;
    let rect = rect.clamp_to(target.size());
    for y in rect.y..rect.bottom() {
        let start = y as usize * stride + rect.x as usize * 4;
        target.pixels_mut()[start..start + rect.width as usize * 4].fill(0);
    }
}

/// Draws `image` over `target` with its top-left pixel at `(x, y)`.
fn draw_image(target: &mut RasterImage, x: i32, y: i32, image: &RasterImage) {
    let bounds = image_bounds(x, y, image, target.size());
    let stride = target.width() as usize * 4;
    let src_stride = image.width() as usize * 4;
    // Offset of the bounds inside the source image.
    let sx = (i64::from(bounds.x) - i64::from(x)) as usize;
    let sy = (i64::from(bounds.y) - i64::from(y)) as usize;
    let pixels = target.pixels_mut();
    for row in 0..bounds.height as usize {
        let dst = (bounds.y as usize + row) * stride + bounds.x as usize * 4;
        let src = (sy + row) * src_stride + sx * 4;
        for col in 0..bounds.width as usize {
            let s = &image.pixels()[src + col * 4..src + col * 4 + 4];
            blend_over(
                &mut pixels[dst + col * 4..dst + col * 4 + 4],
                [s[0], s[1], s[2], s[3]],
                1.0,
            );
        }
    }
}

/// Coverage (0..=1) of a round brush of `radius` swept along `points`,
/// for every pixel of `bounds`. Overlapping segments use the maximum so
/// joints are not blended twice.
fn coverage_mask(
    points: &[Point],
    radius: f32,
    bounds: PixelRect,
    options: &RenderOptions,
) -> Vec<f32> {
    let w = bounds.width as usize;
    let mut mask = vec![0.0f32; w * bounds.height as usize];
    let points: Vec<Point> = points.iter().copied().filter(|p| p.is_finite()).collect();
    let segments: Vec<(Point, Point)> = match points.as_slice() {
        [] => return mask,
        [p] => vec![(*p, *p)],
        _ => points.windows(2).map(|s| (s[0], s[1])).collect(),
    };
    for (a, b) in segments {
        let seg = PixelRect::from_corners(
            Point::new(a.x.min(b.x) - radius - 1.0, a.y.min(b.y) - radius - 1.0),
            Point::new(a.x.max(b.x) + radius + 1.0, a.y.max(b.y) + radius + 1.0),
            CanvasSize {
                width: bounds.right(),
                height: bounds.bottom(),
            },
        );
        for y in seg.y.max(bounds.y)..seg.bottom() {
            for x in seg.x.max(bounds.x)..seg.right() {
                let c = Point::new(x as f32 + 0.5, y as f32 + 0.5);
                let d = distance_to_segment(c, a, b);
                let cov = if options.antialias {
                    (radius + 0.5 - d).clamp(0.0, 1.0)
                } else if d <= radius {
                    1.0
                } else {
                    0.0
                };
                let i = (y - bounds.y) as usize * w + (x - bounds.x) as usize;
                if cov > mask[i] {
                    mask[i] = cov;
                }
            }
        }
    }
    mask
}

fn apply_mask(
    target: &mut RasterImage,
    bounds: PixelRect,
    mask: &[f32],
    mut f: impl FnMut(&mut [u8], f32),
) {
    let stride = target.width() as usize * 4;
    let w = bounds.width as usize;
    let pixels = target.pixels_mut();
    for row in 0..bounds.height as usize {
        let y = bounds.y as usize + row;
        for col in 0..w {
            let cov = mask[row * w + col];
            if cov > 0.0 {
                let i = y * stride + (bounds.x as usize + col) * 4;
                f(&mut pixels[i..i + 4], cov);
            }
        }
    }
}

fn distance_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let len2 = dx * dx + dy * dy;
    if len2 <= f32::EPSILON {
        return p.distance(a);
    }
    let t = (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0.0, 1.0);
    p.distance(Point::new(a.x + t * dx, a.y + t * dy))
}

#[cfg(test)]
mod tests {
    use paint_domain::{Color, StrokeWidth};

    use super::*;

    const RED: Color = Color::rgb(255, 0, 0);
    fn aa() -> RenderOptions {
        RenderOptions::default()
    }

    fn crisp() -> RenderOptions {
        RenderOptions {
            antialias: false,
            ..RenderOptions::default()
        }
    }

    fn canvas() -> RasterImage {
        RasterImage::transparent(CanvasSize::new(100, 100).unwrap())
    }

    fn stroke(width: StrokeWidth, points: &[(f32, f32)]) -> DrawOp {
        DrawOp::Stroke {
            color: RED,
            width,
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        }
    }

    fn alpha(img: &RasterImage, x: u32, y: u32) -> u8 {
        img.pixel(x, y).unwrap().a
    }

    /// Number of opaque pixels in column `x`.
    fn opaque_rows(img: &RasterImage, x: u32) -> u32 {
        (0..img.height())
            .filter(|&y| alpha(img, x, y) == 255)
            .count() as u32
    }

    #[test]
    fn dot_is_drawn_at_click_position() {
        let mut img = canvas();
        render_op(
            &mut img,
            &stroke(StrokeWidth::Px1, &[(10.5, 20.5)]),
            &crisp(),
        );
        assert_eq!(img.pixel(10, 20), Some(RED));
        assert_eq!(alpha(&img, 11, 20), 0);
        assert_eq!(alpha(&img, 10, 21), 0);
    }

    #[test]
    fn horizontal_line_thickness_matches_every_width() {
        for width in StrokeWidth::ALL {
            // Odd widths are centered on a pixel center, even widths on a pixel edge.
            let y = if width.px() % 2 == 1 { 50.5 } else { 50.0 };
            let mut img = canvas();
            render_op(&mut img, &stroke(width, &[(5.0, y), (95.0, y)]), &aa());
            assert_eq!(opaque_rows(&img, 50), width.px(), "width {width:?}");
        }
    }

    #[test]
    fn line_connects_start_and_end() {
        let mut img = canvas();
        render_op(
            &mut img,
            &stroke(StrokeWidth::Px2, &[(10.0, 10.0), (90.0, 90.0)]),
            &aa(),
        );
        assert_eq!(img.pixel(10, 10), Some(RED));
        assert_eq!(img.pixel(50, 50), Some(RED));
        assert_eq!(img.pixel(89, 89), Some(RED));
        assert_eq!(alpha(&img, 90, 10), 0);
    }

    #[test]
    fn antialiasing_produces_partial_alpha_on_edges() {
        let mut img = canvas();
        render_op(&mut img, &stroke(StrokeWidth::Px8, &[(50.3, 50.3)]), &aa());
        let edge = alpha(&img, 54, 50);
        assert!(edge > 0 && edge < 255, "edge alpha {edge}");
        let mut sharp = canvas();
        render_op(
            &mut sharp,
            &stroke(StrokeWidth::Px8, &[(50.3, 50.3)]),
            &crisp(),
        );
        assert!(sharp.pixels().chunks(4).all(|p| p[3] == 0 || p[3] == 255));
    }

    #[test]
    fn color_is_applied() {
        let mut img = canvas();
        let op = DrawOp::Stroke {
            color: Color::rgb(1, 2, 3),
            width: StrokeWidth::Px4,
            points: vec![Point::new(20.0, 20.0)],
        };
        render_op(&mut img, &op, &aa());
        assert_eq!(img.pixel(20, 20), Some(Color::rgb(1, 2, 3)));
    }

    #[test]
    fn eraser_clears_pixels_along_path() {
        let mut img = RasterImage::filled(CanvasSize::new(100, 100).unwrap(), RED);
        let op = DrawOp::Erase {
            width: StrokeWidth::Px16,
            points: vec![Point::new(10.0, 50.0), Point::new(90.0, 50.0)],
        };
        render_op(&mut img, &op, &aa());
        assert_eq!(img.pixel(50, 50), Some(Color::TRANSPARENT));
        assert_eq!(img.pixel(50, 43), Some(Color::TRANSPARENT));
        assert_eq!(img.pixel(50, 20), Some(RED));
        assert_eq!(img.pixel(1, 50), Some(RED));
    }

    #[test]
    fn clear_rect_clears_exact_area() {
        let mut img = RasterImage::filled(CanvasSize::new(10, 10).unwrap(), RED);
        let dirty = render_op(
            &mut img,
            &DrawOp::ClearRect {
                rect: PixelRect::new(2, 3, 4, 5),
            },
            &aa(),
        );
        assert_eq!(dirty, PixelRect::new(2, 3, 4, 5));
        assert_eq!(img.pixel(2, 3), Some(Color::TRANSPARENT));
        assert_eq!(img.pixel(5, 7), Some(Color::TRANSPARENT));
        assert_eq!(img.pixel(6, 7), Some(RED));
        assert_eq!(img.pixel(5, 8), Some(RED));
    }

    #[test]
    fn out_of_canvas_input_is_clipped_safely() {
        let mut img = canvas();
        let dirty = render_op(
            &mut img,
            &stroke(StrokeWidth::Px32, &[(-500.0, -500.0), (1e6, 50.0)]),
            &aa(),
        );
        assert!(dirty.right() <= 100 && dirty.bottom() <= 100);
        let nothing = render_op(
            &mut img,
            &stroke(StrokeWidth::Px4, &[(f32::NAN, 1.0)]),
            &aa(),
        );
        assert!(nothing.is_empty());
        let outside = render_op(
            &mut img,
            &stroke(StrokeWidth::Px4, &[(500.0, 500.0)]),
            &aa(),
        );
        assert!(outside.is_empty());
    }

    #[test]
    fn image_is_drawn_over_content_and_clipped() {
        let mut img = RasterImage::filled(CanvasSize::new(10, 10).unwrap(), RED);
        let mut patch = RasterImage::transparent(CanvasSize::new(4, 3).unwrap());
        patch.set_pixel(0, 0, Color::rgb(0, 0, 255));
        patch.set_pixel(3, 2, Color::rgb(0, 255, 0));
        let patch = std::sync::Arc::new(patch);
        let op = DrawOp::Image {
            x: 2,
            y: 5,
            image: patch.clone(),
        };
        let dirty = render_op(&mut img, &op, &aa());
        assert_eq!(dirty, PixelRect::new(2, 5, 4, 3));
        assert_eq!(img.pixel(2, 5), Some(Color::rgb(0, 0, 255)));
        assert_eq!(img.pixel(5, 7), Some(Color::rgb(0, 255, 0)));
        assert_eq!(
            img.pixel(3, 5),
            Some(RED),
            "transparent pixels keep content"
        );

        // Partly outside (negative origin and beyond the right edge).
        let mut img = canvas();
        let op = DrawOp::Image {
            x: -3,
            y: -2,
            image: patch.clone(),
        };
        assert_eq!(render_op(&mut img, &op, &aa()), PixelRect::new(0, 0, 1, 1));
        assert_eq!(img.pixel(0, 0), Some(Color::rgb(0, 255, 0)));
        let op = DrawOp::Image {
            x: 98,
            y: 99,
            image: patch.clone(),
        };
        assert_eq!(
            render_op(&mut img, &op, &aa()),
            PixelRect::new(98, 99, 2, 1)
        );
        assert_eq!(img.pixel(98, 99), Some(Color::rgb(0, 0, 255)));
        let outside = DrawOp::Image {
            x: 500,
            y: -500,
            image: patch,
        };
        assert!(render_op(&mut img, &outside, &aa()).is_empty());
    }

    #[test]
    fn move_takes_current_pixels_and_clips() {
        let mut img = canvas();
        img.set_pixel(10, 10, RED);
        img.set_pixel(11, 10, Color::rgb(0, 0, 255));
        // Overlapping source and destination.
        let op = DrawOp::Move {
            rect: PixelRect::new(10, 10, 2, 1),
            dx: 1,
            dy: 0,
        };
        assert_eq!(
            render_op(&mut img, &op, &aa()),
            PixelRect::new(10, 10, 3, 1)
        );
        assert_eq!(img.pixel(10, 10), Some(Color::TRANSPARENT));
        assert_eq!(img.pixel(11, 10), Some(RED));
        assert_eq!(img.pixel(12, 10), Some(Color::rgb(0, 0, 255)));

        // Content moved past the edge is dropped.
        let op = DrawOp::Move {
            rect: PixelRect::new(11, 10, 2, 1),
            dx: 88,
            dy: -10,
        };
        assert_eq!(
            render_op(&mut img, &op, &aa()),
            PixelRect::new(11, 0, 89, 11)
        );
        assert_eq!(img.pixel(99, 0), Some(RED));
        assert_eq!(img.pixel(11, 10), Some(Color::TRANSPARENT));
    }

    #[test]
    fn bounds_cover_brush_radius() {
        let size = CanvasSize::new(100, 100).unwrap();
        let b = op_bounds(&stroke(StrokeWidth::Px16, &[(50.0, 50.0)]), size, &aa());
        assert!(b.contains(42, 42) && b.contains(57, 57));
    }
}
