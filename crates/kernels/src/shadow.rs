/// Generates an outer-only Gaussian drop shadow ring alpha field (zero alpha inside the inner
/// rounded rectangle) so transparent floating Pin windows never darken through translucent pixels.
pub fn build_outer_shadow_mask(
    total_w: usize,
    total_h: usize,
    pad: usize,
    corner_radius: f32,
    blur_sigma: f32,
    offset_y: f32,
    max_alpha: f32,
) -> Vec<u8> {
    let mut mask = vec![0u8; total_w * total_h];
    if total_w <= pad * 2 || total_h <= pad * 2 || blur_sigma <= 0.1 {
        return mask;
    }
    let inner_w = (total_w - pad * 2) as f32;
    let inner_h = (total_h - pad * 2) as f32;
    let half_w = inner_w * 0.5;
    let half_h = inner_h * 0.5;
    let cx = pad as f32 + half_w;
    let cy = pad as f32 + half_h;
    let r = corner_radius.min(half_w).min(half_h).max(0.0);
    let inv_norm = 1.0 / (blur_sigma * std::f32::consts::SQRT_2);

    for y in 0..total_h {
        let py = y as f32 + 0.5;
        for x in 0..total_w {
            let px = x as f32 + 0.5;
            // Distance to the actual unshifted rounded image box: strictly <= 0 means inside image.
            let dist_img = sd_rounded_box(px - cx, py - cy, half_w, half_h, r);
            if dist_img <= 0.0 {
                continue;
            }
            // Distance to the slightly downward-shifted shadow caster.
            let dist_shadow = sd_rounded_box(px - cx, py - (cy + offset_y), half_w, half_h, r);
            let falloff = 0.5 * erfc_approx(dist_shadow * inv_norm);
            let alpha = (max_alpha * falloff).clamp(0.0, 1.0);
            mask[y * total_w + x] = (alpha * 255.0).round() as u8;
        }
    }
    mask
}

fn sd_rounded_box(px: f32, py: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let qx = px.abs() - (half_w - r);
    let qy = py.abs() - (half_h - r);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Abramowitz & Stegun 7.1.26 approximation for erfc(x), max error < 1.5e-7.
fn erfc_approx(x: f32) -> f32 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * z);
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_72 + t * (1.421_413_8 + t * (-1.453_152_1 + t * 1.061_405_4))));
    let r = poly * (-z * z).exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outer_shadow_is_zero_inside_image_and_stronger_below_than_above() {
        let mask = build_outer_shadow_mask(64, 64, 16, 8.0, 6.0, 2.0, 0.34);
        assert_eq!(mask[32 * 64 + 32], 0);
        let top_edge = mask[14 * 64 + 32];
        let bottom_edge = mask[49 * 64 + 32];
        assert!(
            bottom_edge > top_edge,
            "bottom={bottom_edge}, top={top_edge}"
        );
    }
}
