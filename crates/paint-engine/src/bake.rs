use std::collections::HashSet;
use std::sync::Arc;

use paint_domain::{CanvasSize, DrawOp, PixelRect, RasterImage};

use crate::raster::{RenderOptions, op_bounds, render_op};
use crate::region::copy_top_left;

/// Largest area a canvas can show.
const MAX_CANVAS: CanvasSize = CanvasSize {
    width: CanvasSize::MAX_DIMENSION,
    height: CanvasSize::MAX_DIMENSION,
};

/// Size of the base after baking `ops` into `base`: large enough for
/// everything drawn within the largest possible canvas. `None` when nothing
/// is drawn there.
pub fn baked_size(
    base: Option<&RasterImage>,
    ops: &[DrawOp],
    options: &RenderOptions,
) -> Option<CanvasSize> {
    let old_area = base.map_or_else(PixelRect::default, |b| {
        PixelRect::new(0, 0, b.width(), b.height())
    });
    let area = ops
        .iter()
        .filter(|op| !matches!(op, DrawOp::Erase { .. } | DrawOp::ClearRect { .. }))
        .fold(old_area, |area, op| {
            area.union(op_bounds(op, MAX_CANVAS, options))
        });
    CanvasSize::new(area.right(), area.bottom()).ok()
}

/// Renders `ops` onto `base` and returns the result as the new base.
///
/// The base grows to [`baked_size`], so content hidden outside the current
/// canvas is kept.
pub fn bake_ops(
    base: Option<Arc<RasterImage>>,
    ops: &[DrawOp],
    options: &RenderOptions,
) -> Option<Arc<RasterImage>> {
    let Some(size) = baked_size(base.as_deref(), ops, options) else {
        return base;
    };
    let mut image = match base {
        Some(base) if base.size() == size => Arc::unwrap_or_clone(base),
        base => {
            let mut image = RasterImage::transparent(size);
            if let Some(base) = base {
                copy_top_left(&base, &mut image);
            }
            image
        }
    };
    for op in ops {
        render_op(&mut image, op, options);
    }
    Some(Arc::new(image))
}

/// Approximate memory used by `ops` in bytes. Pixels shared by several
/// operations are counted once.
pub fn ops_data_size(ops: &[DrawOp]) -> usize {
    let mut images = HashSet::new();
    ops.iter()
        .map(|op| {
            let pixels = match op {
                DrawOp::Image { image, .. } if images.insert(Arc::as_ptr(image)) => {
                    image.pixels().len()
                }
                _ => 0,
            };
            op.data_size() + pixels
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use paint_domain::{Color, Point, StrokeWidth, TextSize};

    use super::*;
    use crate::compose::render_vector_layer;

    fn size(width: u32, height: u32) -> CanvasSize {
        CanvasSize::new(width, height).unwrap()
    }

    fn stroke(points: &[(f32, f32)]) -> DrawOp {
        DrawOp::Stroke {
            color: Color::rgba(200, 30, 60, 160),
            width: StrokeWidth::Px8,
            points: points.iter().map(|&(x, y)| Point::new(x, y)).collect(),
        }
    }

    fn image(x: i32, y: i32, side: u32) -> DrawOp {
        DrawOp::Image {
            x,
            y,
            image: Arc::new(RasterImage::filled(
                size(side, side),
                Color::rgba(0, 0, 255, 200),
            )),
        }
    }

    /// Every kind of operation, some reaching outside a 64x48 canvas.
    fn all_ops() -> Vec<DrawOp> {
        vec![
            stroke(&[(5.0, 5.0), (90.5, 40.25)]),
            image(-3, 20, 20),
            DrawOp::Move {
                rect: PixelRect::new(0, 10, 30, 30),
                dx: 45,
                dy: -4,
            },
            DrawOp::Erase {
                width: StrokeWidth::Px4,
                points: vec![Point::new(0.0, 12.0), Point::new(80.0, 25.0)],
            },
            DrawOp::ClearRect {
                rect: PixelRect::new(20, 0, 5, 48),
            },
            DrawOp::Text {
                text: "ab".to_owned(),
                origin: Point::new(10.0, 10.0),
                size: TextSize::default(),
                color: Color::BLACK,
                font: String::new(),
            },
            DrawOp::Move {
                rect: PixelRect::new(40, 5, 20, 20),
                dx: -35,
                dy: 10,
            },
            image(100, 60, 8),
        ]
    }

    #[test]
    fn baking_any_prefix_renders_the_same_on_every_canvas() {
        let ops = all_ops();
        let options = RenderOptions::default();
        for first in 0..=ops.len() {
            for second in first..=ops.len() {
                let base = bake_ops(None, &ops[..first], &options);
                let base = bake_ops(base, &ops[first..second], &options);
                for canvas in [size(64, 48), size(200, 100)] {
                    assert_eq!(
                        render_vector_layer(canvas, base.as_deref(), &ops[second..], &options),
                        render_vector_layer(canvas, None, &ops, &options),
                        "baked {first} then up to {second} on {canvas:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn base_is_only_as_large_as_its_content() {
        let options = RenderOptions::default();
        let base = bake_ops(None, &[image(10, 20, 8)], &options).unwrap();
        assert_eq!(base.size(), size(18, 28));
        let base = bake_ops(Some(base), &[image(4090, 0, 8)], &options).unwrap();
        assert_eq!(base.size(), size(CanvasSize::MAX_DIMENSION, 28));
    }

    #[test]
    fn nothing_visible_needs_no_base() {
        let ops = [
            DrawOp::ClearRect {
                rect: PixelRect::new(0, 0, 9, 9),
            },
            image(-50, 0, 8),
        ];
        assert_eq!(bake_ops(None, &ops, &RenderOptions::default()), None);
    }

    #[test]
    fn shared_pixels_are_counted_once() {
        let op = image(0, 0, 100);
        let one = ops_data_size(std::slice::from_ref(&op));
        assert!(one >= 40_000);
        assert!(ops_data_size(&[op.clone(), op.clone()]) < one + 1_000);
        assert!(ops_data_size(&[op, image(0, 0, 100)]) >= 80_000);
    }
}
