//! Procedurally generated Reelix application icon (no binary assets required).

/// Render the Reelix icon at `size`×`size` RGBA pixels.
pub fn app_icon(size: u32) -> eframe::egui::IconData {
    let size = size.clamp(16, 512);
    let rgba = render_icon(size);
    eframe::egui::IconData {
        rgba,
        width: size,
        height: size,
    }
}

fn render_icon(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let samples = 3u32;
    for y in 0..size {
        for x in 0..size {
            let mut accum = [0.0f32; 4];
            for sy in 0..samples {
                for sx in 0..samples {
                    let px = (x as f32 + (sx as f32 + 0.5) / samples as f32) / size as f32 * 2.0 - 1.0;
                    let py = (y as f32 + (sy as f32 + 0.5) / samples as f32) / size as f32 * 2.0 - 1.0;
                    let c = shade(px, py);
                    for i in 0..4 {
                        accum[i] += c[i];
                    }
                }
            }
            let total = (samples * samples) as f32;
            let idx = ((y * size + x) * 4) as usize;
            // Premultiplied alpha accumulation -> straight RGBA.
            let a = accum[3] / total;
            if a > 0.0001 {
                for i in 0..3 {
                    out[idx + i] = ((accum[i] / total) / a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
            out[idx + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

/// Return premultiplied RGBA for a point in normalized [-1, 1] icon space.
fn shade(px: f32, py: f32) -> [f32; 4] {
    // Rounded-square plate.
    let half = 0.88f32;
    let radius = 0.30f32;
    let qx = (px.abs() - (half - radius)).max(0.0);
    let qy = (py.abs() - (half - radius)).max(0.0);
    let plate_dist = (qx * qx + qy * qy).sqrt() - radius;
    let plate_alpha = smooth(-plate_dist, 0.02);
    if plate_alpha <= 0.0 {
        return [0.0; 4];
    }

    // Plate color: deep ink with a soft vertical lift, plus a faint warm rim.
    let mut rgb = lerp3([0.055, 0.070, 0.100], [0.035, 0.043, 0.063], (py + 0.9) / 1.8);
    let rim = smooth(0.035 - plate_dist.abs(), 0.012) * 0.0; // reserved for future glow
    rgb[0] += rim;
    if (plate_dist + 0.025).abs() < 0.02 {
        rgb = lerp3(rgb, [0.32, 0.34, 0.40], 0.35);
    }

    // Warm gradient for the lens and record dot.
    let t = ((px + py) * 0.25 + 0.5).clamp(0.0, 1.0);
    let accent = lerp3([1.0, 0.42, 0.34], [1.0, 0.71, 0.33], t);

    // Lens ring: radius 0.50, thickness 0.115.
    let r = (px * px + py * py).sqrt();
    let ring = smooth(0.060 - (r - 0.50).abs(), 0.012);
    if ring > 0.0 {
        rgb = lerp3(rgb, accent, ring);
    }
    // Inner lens pupil.
    let pupil = smooth(0.25 - r, 0.012);
    if pupil > 0.0 {
        rgb = lerp3(rgb, accent, pupil);
    }
    // Glint on the pupil.
    let gx = px - 0.09;
    let gy = py + 0.09;
    let glint = smooth(0.065 - (gx * gx + gy * gy).sqrt(), 0.01);
    if glint > 0.0 {
        rgb = lerp3(rgb, [1.0, 1.0, 1.0], glint * 0.85);
    }

    // Record badge in the top-right corner.
    let dx = px - 0.56;
    let dy = py + 0.56;
    let d = (dx * dx + dy * dy).sqrt();
    let badge = smooth(0.17 - d, 0.012);
    if badge > 0.0 {
        rgb = lerp3(rgb, [1.0, 0.36, 0.36], badge);
    }
    let core = smooth(0.085 - d, 0.012);
    if core > 0.0 {
        rgb = lerp3(rgb, [1.0, 1.0, 1.0], core);
    }

    [
        rgb[0] * plate_alpha,
        rgb[1] * plate_alpha,
        rgb[2] * plate_alpha,
        plate_alpha,
    ]
}

/// Smooth 0→1 step around `edge`, transitioning over `softness`.
fn smooth(edge: f32, softness: f32) -> f32 {
    (edge / softness + 0.5).clamp(0.0, 1.0)
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_expected_size_and_visible_pixels() {
        let icon = app_icon(32);
        assert_eq!(icon.width, 32);
        assert_eq!(icon.height, 32);
        assert_eq!(icon.rgba.len(), 32 * 32 * 4);
        let opaque = icon.rgba.chunks_exact(4).filter(|p| p[3] > 200).count();
        assert!(opaque > 300, "icon should mostly be opaque, got {opaque}");
        let center = ((16 * 32 + 16) * 4) as usize;
        let px = &icon.rgba[center..center + 4];
        assert!(
            px[0] > 180 && px[1] < 180,
            "center should be warm accent, got {px:?}"
        );
        // Corners are transparent outside the rounded plate.
        assert_eq!(icon.rgba[3], 0);
    }

    #[test]
    fn icon_size_is_clamped() {
        let tiny = app_icon(1);
        assert_eq!(tiny.width, 16);
        let huge = app_icon(10_000);
        assert_eq!(huge.width, 512);
        assert_eq!(huge.rgba.len(), 512 * 512 * 4);
    }
}
