//! Software rasterizer for the annotation editor's export and preview path.
//!
//! Everything here is deterministic Rust: anti-aliased thick strokes, SDF
//! rectangle/ellipse outlines, rounded text pills with an embedded TrueType
//! font (Adwaita Sans, SIL OFL 1.1), and privacy pixelation.

use std::sync::OnceLock;

use ab_glyph::{Font, FontArc, PxScale, ScaleFont, point};
use image::{Rgba, RgbaImage};

const FONT_BYTES: &[u8] = include_bytes!("../../assets/fonts/AdwaitaSans-Regular.ttf");

/// The embedded annotation font.
pub fn annotation_font() -> &'static FontArc {
    static FONT: OnceLock<FontArc> = OnceLock::new();
    FONT.get_or_init(|| FontArc::try_from_slice(FONT_BYTES).expect("embedded Adwaita Sans font is valid"))
}

/// Composite `color` over the pixel at `(x, y)` with straight-alpha blending.
/// `coverage` (0..1) multiplies the source alpha. Out-of-bounds pixels are ignored.
pub fn blend_pixel(img: &mut RgbaImage, x: i32, y: i32, color: [u8; 4], coverage: f32) {
    if x < 0 || y < 0 || x >= img.width() as i32 || y >= img.height() as i32 {
        return;
    }
    let coverage = coverage.clamp(0.0, 1.0);
    let src_a = (color[3] as f32 / 255.0) * coverage;
    if src_a <= 0.0 {
        return;
    }
    let pixel = img.get_pixel_mut(x as u32, y as u32);
    let dst = pixel.0;
    let dst_a = dst[3] as f32 / 255.0;
    let out_a = src_a + dst_a * (1.0 - src_a);
    if out_a <= 0.0001 {
        *pixel = Rgba([0, 0, 0, 0]);
        return;
    }
    let mut out = [0u8; 4];
    for i in 0..3 {
        let value = (color[i] as f32 * src_a + dst[i] as f32 * dst_a * (1.0 - src_a)) / out_a;
        out[i] = value.round().clamp(0.0, 255.0) as u8;
    }
    out[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    *pixel = Rgba(out);
}

fn sdf_rounded_box(px: f32, py: f32, cx: f32, cy: f32, half_w: f32, half_h: f32, radius: f32) -> f32 {
    let radius = radius.min(half_w).min(half_h).max(0.0);
    let qx = (px - cx).abs() - (half_w - radius);
    let qy = (py - cy).abs() - (half_h - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    outside + qx.max(qy).min(0.0) - radius
}

/// Fill a rounded rectangle with antialiased edges.
#[allow(clippy::too_many_arguments)]
pub fn fill_rounded_rect(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
    color: [u8; 4],
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let (cx, cy) = (x + width / 2.0, y + height / 2.0);
    let (hw, hh) = (width / 2.0, height / 2.0);
    let x0 = (x.floor() as i32 - 1).max(0);
    let y0 = (y.floor() as i32 - 1).max(0);
    let x1 = ((x + width).ceil() as i32 + 1).min(img.width() as i32);
    let y1 = ((y + height).ceil() as i32 + 1).min(img.height() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let sdf = sdf_rounded_box(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hw, hh, radius);
            let coverage = (0.5 - sdf).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(img, px, py, color, coverage);
            }
        }
    }
}

/// Stroke a rectangle outline centered on its geometric edges.
#[allow(clippy::too_many_arguments)]
pub fn stroke_rect(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    stroke_width: f32,
    color: [u8; 4],
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let half_stroke = stroke_width.max(0.5) / 2.0;
    let (cx, cy) = (x + width / 2.0, y + height / 2.0);
    let (hw, hh) = (width / 2.0, height / 2.0);
    let pad = half_stroke + 1.5;
    let x0 = ((x - pad).floor() as i32).max(0);
    let y0 = ((y - pad).floor() as i32).max(0);
    let x1 = ((x + width + pad).ceil() as i32).min(img.width() as i32);
    let y1 = ((y + height + pad).ceil() as i32).min(img.height() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let sdf = sdf_rounded_box(px as f32 + 0.5, py as f32 + 0.5, cx, cy, hw, hh, 0.0);
            let coverage = (half_stroke + 0.5 - sdf.abs()).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(img, px, py, color, coverage);
            }
        }
    }
}

/// Stroke an ellipse inscribed in the given bounding rectangle.
#[allow(clippy::too_many_arguments)]
pub fn stroke_ellipse(
    img: &mut RgbaImage,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    stroke_width: f32,
    color: [u8; 4],
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let half_stroke = stroke_width.max(0.5) / 2.0;
    let rx = (width / 2.0).max(0.5);
    let ry = (height / 2.0).max(0.5);
    let (cx, cy) = (x + width / 2.0, y + height / 2.0);
    let pad = half_stroke + 1.5;
    let x0 = ((x - pad).floor() as i32).max(0);
    let y0 = ((y - pad).floor() as i32).max(0);
    let x1 = ((x + width + pad).ceil() as i32).min(img.width() as i32);
    let y1 = ((y + height + pad).ceil() as i32).min(img.height() as i32);
    for py in y0..y1 {
        for px in x0..x1 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let nx = dx / rx;
            let ny = dy / ry;
            let f = (nx * nx + ny * ny).sqrt();
            let sdf = if f < 1e-4 {
                -rx.min(ry)
            } else {
                let gx = dx / (rx * rx);
                let gy = dy / (ry * ry);
                let grad = (gx * gx + gy * gy).sqrt() / f;
                if grad < 1e-6 { 0.0 } else { (f - 1.0) / grad }
            };
            let coverage = (half_stroke + 0.5 - sdf.abs()).clamp(0.0, 1.0);
            if coverage > 0.0 {
                blend_pixel(img, px, py, color, coverage);
            }
        }
    }
}

/// Stroke a polyline with round caps and joins, anti-aliased. The alpha mask is
/// accumulated with max() per pixel and composited once, so translucent strokes
/// (highlighters) do not darken at joints or overlaps.
pub fn stroke_polyline(img: &mut RgbaImage, points: &[(f32, f32)], width: f32, color: [u8; 4]) {
    if points.is_empty() {
        return;
    }
    let radius = width.max(0.5) / 2.0;
    let pad = radius + 1.5;
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for &(px, py) in points {
        min_x = min_x.min(px);
        min_y = min_y.min(py);
        max_x = max_x.max(px);
        max_y = max_y.max(py);
    }
    let bx0 = ((min_x - pad).floor() as i32).max(0);
    let by0 = ((min_y - pad).floor() as i32).max(0);
    let bx1 = ((max_x + pad).ceil() as i32).min(img.width() as i32);
    let by1 = ((max_y + pad).ceil() as i32).min(img.height() as i32);
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    let bw = (bx1 - bx0) as usize;
    let bh = (by1 - by0) as usize;
    let mut mask = vec![0.0f32; bw * bh];

    let mut splat = |cx: f32, cy: f32, ax: f32, ay: f32, bx: f32, by: f32| {
        // Bounding box of the whole segment (not just its first endpoint).
        let lx0 = ((cx.min(bx) - radius - 1.0).floor() as i32).max(bx0);
        let ly0 = ((cy.min(by) - radius - 1.0).floor() as i32).max(by0);
        let lx1 = ((cx.max(bx) + radius + 1.0).ceil() as i32).min(bx1);
        let ly1 = ((cy.max(by) + radius + 1.0).ceil() as i32).min(by1);
        let vx = bx - ax;
        let vy = by - ay;
        let len2 = vx * vx + vy * vy;
        for py in ly0..ly1 {
            for px in lx0..lx1 {
                let sx = px as f32 + 0.5;
                let sy = py as f32 + 0.5;
                let (qx, qy) = if len2 > 1e-9 {
                    let t = (((sx - ax) * vx + (sy - ay) * vy) / len2).clamp(0.0, 1.0);
                    (ax + t * vx, ay + t * vy)
                } else {
                    (ax, ay)
                };
                let dist = ((sx - qx).powi(2) + (sy - qy).powi(2)).sqrt();
                let coverage = (radius + 0.5 - dist).clamp(0.0, 1.0);
                let index = (py - by0) as usize * bw + (px - bx0) as usize;
                if coverage > mask[index] {
                    mask[index] = coverage;
                }
            }
        }
    };

    if points.len() == 1 {
        let (x, y) = points[0];
        splat(x, y, x, y, x, y);
    } else {
        for pair in points.windows(2) {
            let (ax, ay) = pair[0];
            let (bx, by) = pair[1];
            splat(ax, ay, ax, ay, bx, by);
        }
    }

    for (index, coverage) in mask.into_iter().enumerate() {
        if coverage > 0.0 {
            let x = bx0 + (index % bw) as i32;
            let y = by0 + (index / bw) as i32;
            blend_pixel(img, x, y, color, coverage);
        }
    }
}

/// Mosaic (pixelate) a rectangular region for privacy redaction.
#[allow(clippy::too_many_arguments, clippy::manual_checked_ops)]
pub fn pixelate_region(img: &mut RgbaImage, x: f32, y: f32, width: f32, height: f32, block: u32) {
    let block = block.max(2) as i32;
    let x0 = (x.floor() as i32).clamp(0, img.width() as i32);
    let y0 = (y.floor() as i32).clamp(0, img.height() as i32);
    let x1 = ((x + width).ceil() as i32).clamp(0, img.width() as i32);
    let y1 = ((y + height).ceil() as i32).clamp(0, img.height() as i32);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let mut by = y0;
    while by < y1 {
        let by_end = (by + block).min(y1);
        let mut bx = x0;
        while bx < x1 {
            let bx_end = (bx + block).min(x1);
            let mut sum = [0u64; 4];
            let mut count = 0u64;
            for py in by..by_end {
                for px in bx..bx_end {
                    let p = img.get_pixel(px as u32, py as u32).0;
                    let alpha = u64::from(p[3]);
                    for i in 0..3 {
                        sum[i] += u64::from(p[i]) * alpha;
                    }
                    sum[3] += alpha;
                    count += 1;
                }
            }
            let fill = if sum[3] > 0 {
                [
                    ((sum[0] + sum[3] / 2) / sum[3]) as u8,
                    ((sum[1] + sum[3] / 2) / sum[3]) as u8,
                    ((sum[2] + sum[3] / 2) / sum[3]) as u8,
                    ((sum[3] + count / 2) / count.max(1)) as u8,
                ]
            } else {
                [0, 0, 0, 255]
            };
            for py in by..by_end {
                for px in bx..bx_end {
                    img.put_pixel(px as u32, py as u32, Rgba(fill));
                }
            }
            bx += block;
        }
        by += block;
    }
}

/// Measure text set in the embedded annotation font. Newlines are supported.
pub fn measure_text(text: &str, size_px: f32) -> (f32, f32) {
    let font = annotation_font();
    let scale = PxScale::from(size_px.max(1.0));
    let scaled = font.as_scaled(scale);
    let line_height = scaled.height();
    let mut max_width = 0.0f32;
    let mut lines = 0usize;
    for line in text.split('\n') {
        lines += 1;
        let mut width = 0.0f32;
        for ch in line.chars() {
            if ch == '\r' {
                continue;
            }
            width += scaled.h_advance(font.glyph_id(ch));
        }
        max_width = max_width.max(width);
    }
    (max_width, line_height * lines.max(1) as f32)
}

/// Draw text with its top-left origin at `(x, y)`. Returns the measured size.
pub fn draw_text(
    img: &mut RgbaImage,
    text: &str,
    x: f32,
    y: f32,
    size_px: f32,
    color: [u8; 4],
) -> (f32, f32) {
    let font = annotation_font();
    let scale = PxScale::from(size_px.max(1.0));
    let scaled = font.as_scaled(scale);
    let line_height = scaled.height();
    let ascent = scaled.ascent();
    let mut baseline = y + ascent;
    let mut max_width = 0.0f32;
    let mut lines = 0usize;
    for line in text.split('\n') {
        lines += 1;
        let mut caret = x;
        for ch in line.chars() {
            if ch == '\r' {
                continue;
            }
            let glyph_id = font.glyph_id(ch);
            let glyph = glyph_id.with_scale_and_position(scale, point(caret, baseline));
            if let Some(outlined) = font.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let origin_x = bounds.min.x.floor() as i32;
                let origin_y = bounds.min.y.floor() as i32;
                outlined.draw(|gx, gy, coverage| {
                    blend_pixel(img, origin_x + gx as i32, origin_y + gy as i32, color, coverage);
                });
            }
            caret += scaled.h_advance(glyph_id);
        }
        max_width = max_width.max(caret - x);
        baseline += line_height;
    }
    (max_width, line_height * lines.max(1) as f32)
}

/// Padding around text inside its readability pill, in pixels.
pub const TEXT_PILL_PAD_X: f32 = 10.0;
pub const TEXT_PILL_PAD_Y: f32 = 6.0;
pub const TEXT_PILL_RADIUS: f32 = 8.0;
/// Dark translucent pill drawn behind text annotations.
pub const TEXT_PILL_COLOR: [u8; 4] = [8, 10, 16, 176];

/// Draw a text annotation with its dark readability pill. `(x, y)` is the
/// top-left of the text itself, not of the pill.
pub fn draw_text_pill(
    img: &mut RgbaImage,
    text: &str,
    x: f32,
    y: f32,
    size_px: f32,
    color: [u8; 4],
) -> (f32, f32) {
    let (text_w, text_h) = measure_text(text, size_px);
    if text.trim().is_empty() {
        return (0.0, 0.0);
    }
    fill_rounded_rect(
        img,
        x - TEXT_PILL_PAD_X,
        y - TEXT_PILL_PAD_Y,
        text_w + TEXT_PILL_PAD_X * 2.0,
        text_h + TEXT_PILL_PAD_Y * 2.0,
        TEXT_PILL_RADIUS,
        TEXT_PILL_COLOR,
    );
    draw_text(img, text, x, y, size_px, color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_pixel(w, h, Rgba([20, 20, 20, 255]))
    }

    fn changed_pixels(img: &RgbaImage, base: [u8; 4]) -> usize {
        img.pixels().filter(|p| p.0 != base).count()
    }

    #[test]
    fn font_loads_and_measures_text() {
        let (w, h) = measure_text("Hello Reelix", 32.0);
        assert!(w > 100.0 && w < 400.0, "width {w}");
        assert!(h > 30.0 && h < 80.0, "height {h}");
        let (w2, h2) = measure_text("Hello\nReelix", 32.0);
        assert!(h2 > h * 1.6, "two lines should be taller: {h} vs {h2}");
        assert!(w2 < w);
        let (zw, _) = measure_text("", 32.0);
        assert_eq!(zw, 0.0);
    }

    #[test]
    fn draws_text_with_pill_and_exact_pixels() {
        let mut img = canvas(240, 100);
        let (w, h) = draw_text_pill(&mut img, "Hi!", 30.0, 30.0, 28.0, [255, 255, 255, 255]);
        assert!(w > 20.0 && h > 20.0);
        assert!(changed_pixels(&img, [20, 20, 20, 255]) > 300);
        // Pill corner is dark translucent; center has bright glyph pixels.
        assert!(img.pixels().any(|p| p.0[0] > 230 && p.0[1] > 230 && p.0[2] > 230));
        let corner = img.get_pixel(18, 22).0;
        assert!(corner[0] < 20 + 20 && corner[3] == 255, "corner {corner:?}");
    }

    #[test]
    fn stroke_rect_draws_edges_but_not_center() {
        let mut img = canvas(120, 100);
        stroke_rect(&mut img, 20.0, 20.0, 80.0, 60.0, 4.0, [255, 0, 0, 255]);
        assert!(img.get_pixel(60, 20).0[0] > 200, "top edge colored");
        assert!(img.get_pixel(20, 50).0[0] > 200, "left edge colored");
        assert!(
            img.get_pixel(60, 50).0[0] > 200 || img.get_pixel(60, 50).0[0] == 20,
            "center untouched"
        );
        // Center must stay background because only the outline is stroked.
        assert_eq!(img.get_pixel(60, 50).0, [20, 20, 20, 255]);
        // Slightly outside the stroke stays background.
        assert_eq!(img.get_pixel(60, 14).0, [20, 20, 20, 255]);
    }

    #[test]
    fn stroke_ellipse_draws_ring_only() {
        let mut img = canvas(140, 120);
        stroke_ellipse(&mut img, 20.0, 20.0, 100.0, 80.0, 4.0, [0, 255, 0, 255]);
        assert!(img.get_pixel(70, 20).0[1] > 200, "top of ellipse");
        assert!(img.get_pixel(20, 60).0[1] > 200, "left of ellipse");
        assert_eq!(img.get_pixel(70, 60).0, [20, 20, 20, 255], "center untouched");
        assert_eq!(img.get_pixel(70, 10).0, [20, 20, 20, 255], "outside untouched");
    }

    #[test]
    fn polyline_has_round_caps_and_antialiasing() {
        let mut img = canvas(120, 80);
        let pts = [(20.0, 40.0), (100.0, 40.0)];
        stroke_polyline(&mut img, &pts, 6.0, [255, 255, 255, 255]);
        assert!(img.get_pixel(60, 40).0[0] > 250, "core of line");
        assert!(
            img.get_pixel(60, 42).0[0] > 250,
            "inside half width (pixel center 42.5, dist 2.5)"
        );
        assert!(
            img.get_pixel(60, 43).0[0] < 100,
            "edge pixel is anti-aliased or empty"
        );
        assert_eq!(img.get_pixel(60, 50).0, [20, 20, 20, 255], "outside line");
        // Round cap extends beyond the endpoint by ~radius.
        assert!(img.get_pixel(17, 40).0[0] > 100, "round cap should extend left");
        assert_eq!(img.get_pixel(10, 40).0, [20, 20, 20, 255]);
    }

    #[test]
    fn translucent_polyline_does_not_double_blend_at_joints() {
        let mut img = canvas(200, 100);
        // One straight stroke as reference.
        let mut reference = canvas(200, 100);
        stroke_polyline(
            &mut reference,
            &[(20.0, 50.0), (180.0, 50.0)],
            20.0,
            [255, 220, 0, 100],
        );
        let baseline = reference.get_pixel(150, 50).0;
        // Multi-segment stroke through the same middle line; max-mask must yield the same color.
        stroke_polyline(
            &mut img,
            &[(20.0, 50.0), (100.0, 50.0), (150.0, 50.0), (180.0, 50.0)],
            20.0,
            [255, 220, 0, 100],
        );
        let joint = img.get_pixel(100, 50).0;
        assert_eq!(joint, baseline, "joint alpha must match a flat segment");
        assert_ne!(joint, [20, 20, 20, 255]);
    }

    #[test]
    fn pixelation_reduces_detail_inside_only() {
        // Checkerboard 64x64 inside a larger canvas.
        let mut img = canvas(100, 100);
        for y in 10..74 {
            for x in 10..74 {
                let v = if (x + y) % 2 == 0 { 250 } else { 5 };
                img.put_pixel(x, y, Rgba([v, v, v, 255]));
            }
        }
        let before_center = img.get_pixel(20, 20).0;
        assert_ne!(img.get_pixel(21, 20).0, before_center);
        pixelate_region(&mut img, 10.0, 10.0, 64.0, 64.0, 16);
        // All pixels in the first 16x16 block share one averaged color.
        let block = img.get_pixel(10, 10).0;
        for y in 10..26 {
            for x in 10..26 {
                assert_eq!(img.get_pixel(x, y).0, block, "block not uniform at {x},{y}");
            }
        }
        assert!(
            block[0] > 100 && block[0] < 155,
            "block should be average gray, got {block:?}"
        );
        // Outside the region stays untouched.
        assert_eq!(img.get_pixel(5, 5).0, [20, 20, 20, 255]);
        assert_eq!(img.get_pixel(80, 80).0, [20, 20, 20, 255]);
    }

    #[test]
    fn pixelation_handles_partially_out_of_bounds_regions() {
        let mut img = canvas(40, 40);
        for y in 0..40 {
            for x in 0..40 {
                img.put_pixel(x, y, Rgba([(x * 6) as u8, (y * 6) as u8, 0, 255]));
            }
        }
        pixelate_region(&mut img, -10.0, -10.0, 25.0, 25.0, 8);
        // Blocks are anchored at the clipped region origin (0,0) and span 8px.
        assert_eq!(img.get_pixel(0, 0).0, img.get_pixel(7, 7).0);
        assert_eq!(img.get_pixel(8, 8).0, img.get_pixel(14, 14).0);
        assert_ne!(img.get_pixel(0, 0).0, img.get_pixel(8, 8).0);
        pixelate_region(&mut img, 35.0, 35.0, 50.0, 50.0, 8);
        assert_eq!(img.get_pixel(35, 35).0, img.get_pixel(39, 39).0);
    }

    #[test]
    fn rounded_fill_is_translucent_in_the_middle() {
        let mut img = canvas(40, 40);
        fill_rounded_rect(&mut img, 5.0, 5.0, 30.0, 30.0, 8.0, [0, 0, 0, 128]);
        let center = img.get_pixel(20, 20).0;
        assert!(center[0] < 20 && center[3] == 255, "center {center:?}");
        assert_eq!(img.get_pixel(0, 0).0, [20, 20, 20, 255], "corner untouched");
    }
}
