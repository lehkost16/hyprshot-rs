//! Pure-Rust macOS display geometry and BGRA pixel-layout helpers (compiled & tested cross-platform).

use crate::platform::compositor::MonitorInfo;
use crate::platform::geometry::Geometry;

#[allow(dead_code)]
pub(crate) fn parse_display_id(name: &str) -> Option<u32> {
    name.strip_prefix("display-")?.parse::<u32>().ok()
}

/// Converts row-strided BGRA (ScreenCaptureKit / CGImage native layout) to tightly packed RGBA8.
#[allow(dead_code)]
pub(crate) fn bgra_strided_to_rgba(
    raw: &[u8],
    width: usize,
    height: usize,
    bytes_per_row: usize,
    opaque: bool,
) -> Vec<u8> {
    let min_row = width.saturating_mul(4);
    if width == 0 || height == 0 || bytes_per_row < min_row {
        return Vec::new();
    }
    let mut out = vec![0u8; min_row.saturating_mul(height)];
    for row in 0..height {
        let src_start = row.saturating_mul(bytes_per_row);
        let Some(src_end) = src_start.checked_add(min_row) else {
            break;
        };
        if src_end > raw.len() {
            break;
        }
        let src = &raw[src_start..src_end];
        let dst = &mut out[row * min_row..(row + 1) * min_row];
        for (s, d) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<4>().0.iter_mut())
        {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = if opaque { 255 } else { s[3] };
        }
    }
    out
}

/// Converts a global logical capture selection to a display-local `SCStreamConfiguration.sourceRect`
/// clamped strictly within the display bounds (supports negative coordinates and mixed 1x/2x monitors).
#[allow(dead_code)]
pub(crate) fn compute_display_source_rect(
    mon: &MonitorInfo,
    sel: &Geometry,
) -> (f64, f64, f64, f64) {
    let x0 = (sel.x - mon.x).clamp(0, mon.width.max(1) - 1);
    let y0 = (sel.y - mon.y).clamp(0, mon.height.max(1) - 1);
    let x1 = (sel.x + sel.width - mon.x).clamp(x0 + 1, mon.width.max(1));
    let y1 = (sel.y + sel.height - mon.y).clamp(y0 + 1, mon.height.max(1));
    (x0 as f64, y0 as f64, (x1 - x0) as f64, (y1 - y0) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strided_bgra_converts_to_packed_rgba_and_source_rect_handles_negative_origin() {
        // 2x2 BGRA with 12-byte stride (4 padding bytes per row).
        let raw = [
            10, 20, 30, 128, 40, 50, 60, 200, 99, 99, 99, 99, // row 0 + padding
            1, 2, 3, 0, 4, 5, 6, 255, 88, 88, 88, 88, // row 1 + padding
        ];
        assert_eq!(
            bgra_strided_to_rgba(&raw, 2, 2, 12, true),
            vec![30, 20, 10, 255, 60, 50, 40, 255, 3, 2, 1, 255, 6, 5, 4, 255]
        );
        assert_eq!(parse_display_id("display-69733248"), Some(69733248));

        let mon = MonitorInfo {
            name: "display-2".into(),
            scale: 2.0,
            x: -1920,
            y: -120,
            width: 1920,
            height: 1080,
        };
        let sel = Geometry::new(-1800, -20, 800, 600).unwrap();
        assert_eq!(
            compute_display_source_rect(&mon, &sel),
            (120.0, 100.0, 800.0, 600.0)
        );
    }
}
