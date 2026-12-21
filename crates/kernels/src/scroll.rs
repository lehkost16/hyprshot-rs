/// Number of horizontal brightness bins per scanline for fast overlap matching.
pub const PROFILE_BINS: usize = 32;
const FLAT_SPAN: u8 = 2;

pub type Profile = [u8; PROFILE_BINS];

/// Computes `(hash, 32-bin luma profile, has_detail)` for a single RGB24 scanline.
/// Sampling ignores the right-most 12% so native scrollbars never poison overlap matching.
pub fn describe_rgb_line(line: &[u8]) -> (u64, Profile, bool) {
    let total_pixels = line.len() / 3;
    if total_pixels == 0 {
        return (0, [0; PROFILE_BINS], false);
    }
    // Crop right scrollbar margin (8% left .. 88% width) when wide enough.
    let (start_px, end_px) = if total_pixels >= 64 {
        let s = total_pixels / 12;
        let e = (total_pixels * 88) / 100;
        (s, e.max(s + 1))
    } else {
        (0, total_pixels)
    };
    let slice = &line[start_px * 3..end_px * 3];
    let profile = profile_rgb_slice(slice);
    let (low, high) = profile
        .iter()
        .fold((u8::MAX, 0u8), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let detailed = high.saturating_sub(low) > FLAT_SPAN || rgb_slice_has_detail(slice);
    (hash_bytes(slice), profile, detailed)
}

/// Computes mean absolute brightness difference across sampled lines.
pub fn profile_error(prev: &[Profile], cur: &[Profile], step: usize) -> f32 {
    let mut total = 0u64;
    let mut count = 0u64;
    for (a, b) in prev.iter().zip(cur).step_by(step.max(1)) {
        let mut row_diff = 0u32;
        for (&x, &y) in a.iter().zip(b) {
            row_diff += u32::from(x.abs_diff(y));
        }
        total += u64::from(row_diff);
        count += 1;
    }
    if count == 0 {
        return f32::MAX;
    }
    total as f32 / (count as f32 * PROFILE_BINS as f32)
}

/// Maximum per-bin absolute difference between two line profiles.
pub fn line_profile_max_diff(a: &Profile, b: &Profile) -> u8 {
    a.iter()
        .zip(b)
        .map(|(&x, &y)| x.abs_diff(y))
        .max()
        .unwrap_or(0)
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    const K: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut hash = bytes.len() as u64;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let word = u64::from_le_bytes(*chunk);
        hash = (hash.rotate_left(5) ^ word).wrapping_mul(K);
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 8];
        tail[..rem.len()].copy_from_slice(rem);
        hash = (hash.rotate_left(5) ^ u64::from_le_bytes(tail)).wrapping_mul(K);
    }
    hash ^= hash >> 31;
    hash.wrapping_mul(K)
}

fn rgb_slice_has_detail(slice: &[u8]) -> bool {
    let Some(first) = slice.get(..3) else {
        return false;
    };
    slice.as_chunks::<3>().0.iter().any(|px| {
        px[0].abs_diff(first[0]) > FLAT_SPAN
            || px[1].abs_diff(first[1]) > FLAT_SPAN
            || px[2].abs_diff(first[2]) > FLAT_SPAN
    })
}

fn profile_rgb_slice(slice: &[u8]) -> Profile {
    let pixels = slice.len() / 3;
    let mut profile = [0u8; PROFILE_BINS];
    for (bin, value) in profile.iter_mut().enumerate() {
        let start = bin * pixels / PROFILE_BINS;
        let end = ((bin + 1) * pixels / PROFILE_BINS)
            .max(start + 1)
            .min(pixels);
        if start >= end {
            continue;
        }
        let mut sum = 0u32;
        for px in slice[start * 3..end * 3].as_chunks::<3>().0 {
            sum += (u32::from(px[0]) * 2 + u32::from(px[1]) * 5 + u32::from(px[2])) >> 3;
        }
        *value = (sum / (end - start) as u32) as u8;
    }
    profile
}

/// Cache-friendly 32×32 tiled transpose of an RGB24 frame `(width, height) -> (height, width)`.
/// Turns horizontal scroll stitching into the exact same row-based algorithm as vertical stitching.
pub fn transpose_rgb(src: &[u8], width: usize, height: usize) -> Vec<u8> {
    let expected = width.saturating_mul(height).saturating_mul(3);
    if expected == 0 || src.len() != expected {
        return Vec::new();
    }
    let mut dst = vec![0u8; expected];
    const TILE: usize = 32;
    for y0 in (0..height).step_by(TILE) {
        let y_end = (y0 + TILE).min(height);
        for x0 in (0..width).step_by(TILE) {
            let x_end = (x0 + TILE).min(width);
            for y in y0..y_end {
                let src_row = y * width;
                for x in x0..x_end {
                    let s = (src_row + x) * 3;
                    let d = (x * height + y) * 3;
                    dst[d] = src[s];
                    dst[d + 1] = src[s + 1];
                    dst[d + 2] = src[s + 2];
                }
            }
        }
    }
    dst
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transpose_rgb_round_trips_and_swaps_coordinates() {
        let (w, h) = (5, 3);
        let mut src = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                src.extend_from_slice(&[x as u8, y as u8, (x * 10 + y) as u8]);
            }
        }
        let transposed = transpose_rgb(&src, w, h);
        assert_eq!(transposed.len(), src.len());
        // Pixel (x=4, y=2) moves to (col=2, row=4) in (h=3, w=5) layout.
        let idx = (4 * h + 2) * 3;
        assert_eq!(&transposed[idx..idx + 3], &[4, 2, 42]);
        assert_eq!(transpose_rgb(&transposed, h, w), src);
    }

    #[test]
    fn describe_line_marks_flat_rows_as_not_detailed_and_ignores_right_scrollbar() {
        let flat = vec![240u8; 100 * 3];
        let (h1, _, detail1) = describe_rgb_line(&flat);
        assert!(!detail1);

        let mut with_scrollbar = flat.clone();
        for x in 92..100 {
            with_scrollbar[x * 3] = 20;
        }
        let (h2, _, _) = describe_rgb_line(&with_scrollbar);
        assert_eq!(h1, h2);
    }
}
