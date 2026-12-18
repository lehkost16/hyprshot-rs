/// Redaction modes matching privacy workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedactMode {
    Mosaic,
    /// Noise-dithered pixelation with minimum block floor followed by multi-pass blur
    /// to prevent Depix / deconvolution recovery of sensitive text.
    SecureBlur,
    SmoothBlur,
    BlackOut,
}

/// Applies the requested redaction mode to `[x0..x0+rw, y0..y0+rh]` inside an RGBA buffer
/// and returns a standalone `(rw, rh)` RGBA patch ready to composite.
pub fn redact_patch(
    rgba: &[u8],
    frame_w: u32,
    frame_h: u32,
    region: (u32, u32, u32, u32),
    mode: RedactMode,
    strength: u32,
    seed: u64,
) -> Option<Vec<u8>> {
    let (x0, y0, rw, rh) = region;
    if rw == 0 || rh == 0 || frame_w == 0 || frame_h == 0 {
        return None;
    }
    let fw = frame_w as usize;
    let fh = frame_h as usize;
    if rgba.len() < fw.checked_mul(fh)?.checked_mul(4)? {
        return None;
    }
    let rx0 = (x0 as usize).min(fw);
    let ry0 = (y0 as usize).min(fh);
    let rw = (rw as usize).min(fw.saturating_sub(rx0));
    let rh = (rh as usize).min(fh.saturating_sub(ry0));
    if rw == 0 || rh == 0 {
        return None;
    }

    match mode {
        RedactMode::BlackOut => {
            let mut out = vec![0u8; rw * rh * 4];
            for px in out.as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[18, 20, 26, 255]);
            }
            Some(out)
        }
        RedactMode::Mosaic => {
            let block = (strength as usize).clamp(4, 64);
            Some(pixelate_patch(rgba, fw, rx0, ry0, rw, rh, block, 0, seed))
        }
        RedactMode::SmoothBlur => {
            let mut out = extract_patch(rgba, fw, rx0, ry0, rw, rh);
            let radius = (strength as usize).clamp(3, 48);
            box_blur_rgba(&mut out, rw, rh, radius, 3);
            Some(out)
        }
        RedactMode::SecureBlur => {
            // Enforce a minimum block floor relative to region height so tall characters cannot
            // be reconstructed, perturb block averages with deterministic noise, then smooth.
            let min_block = (rh / 5).clamp(8, 24);
            let block = (strength as usize).max(min_block).clamp(8, 48);
            let mut out = pixelate_patch(rgba, fw, rx0, ry0, rw, rh, block, 14, seed);
            let radius = (block / 2).clamp(6, 28);
            box_blur_rgba(&mut out, rw, rh, radius, 3);
            Some(out)
        }
    }
}

fn extract_patch(rgba: &[u8], fw: usize, rx0: usize, ry0: usize, rw: usize, rh: usize) -> Vec<u8> {
    let mut out = vec![0u8; rw * rh * 4];
    let row_bytes = rw * 4;
    for y in 0..rh {
        let src = ((ry0 + y) * fw + rx0) * 4;
        let dst = y * row_bytes;
        out[dst..dst + row_bytes].copy_from_slice(&rgba[src..src + row_bytes]);
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn pixelate_patch(
    rgba: &[u8],
    fw: usize,
    rx0: usize,
    ry0: usize,
    rw: usize,
    rh: usize,
    block: usize,
    noise_amp: i32,
    seed: u64,
) -> Vec<u8> {
    let mut out = vec![0u8; rw * rh * 4];
    let mut by = 0;
    while by < rh {
        let bh = block.min(rh - by);
        let mut bx = 0;
        while bx < rw {
            let bw = block.min(rw - bx);
            let mut sr = 0u64;
            let mut sg = 0u64;
            let mut sb = 0u64;
            let mut sa = 0u64;
            let count = (bw * bh) as u64;
            for dy in 0..bh {
                let row_off = ((ry0 + by + dy) * fw + (rx0 + bx)) * 4;
                for dx in 0..bw {
                    let i = row_off + dx * 4;
                    sr += u64::from(rgba[i]);
                    sg += u64::from(rgba[i + 1]);
                    sb += u64::from(rgba[i + 2]);
                    sa += u64::from(rgba[i + 3]);
                }
            }
            let mut r = (sr / count) as i32;
            let mut g = (sg / count) as i32;
            let mut b = (sb / count) as i32;
            let a = (sa / count) as u8;
            if noise_amp > 0 {
                let h = splitmix64(
                    seed ^ ((bx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                        ^ ((by as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9)),
                );
                let span = (noise_amp * 2 + 1) as u64;
                r = (r + (h % span) as i32 - noise_amp).clamp(0, 255);
                g = (g + ((h >> 16) % span) as i32 - noise_amp).clamp(0, 255);
                b = (b + ((h >> 32) % span) as i32 - noise_amp).clamp(0, 255);
            }
            let px = [r as u8, g as u8, b as u8, a];
            for dy in 0..bh {
                let dst_row = ((by + dy) * rw + bx) * 4;
                for dx in 0..bw {
                    out[dst_row + dx * 4..dst_row + dx * 4 + 4].copy_from_slice(&px);
                }
            }
            bx += block;
        }
        by += block;
    }
    out
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

/// Multi-pass O(1)-per-pixel sliding-window box blur (3 passes approximates Gaussian).
pub fn box_blur_rgba(buf: &mut [u8], w: usize, h: usize, radius: usize, passes: usize) {
    if radius == 0 || w == 0 || h == 0 || passes == 0 {
        return;
    }
    let mut tmp = vec![0u8; w * h * 4];
    let diam = (radius * 2 + 1) as u32;
    for _ in 0..passes {
        for y in 0..h {
            let row = y * w;
            let mut sum = [0u32; 4];
            for dx in -(radius as isize)..=(radius as isize) {
                let x = dx.clamp(0, (w - 1) as isize) as usize;
                let idx = (row + x) * 4;
                for c in 0..4 {
                    sum[c] += u32::from(buf[idx + c]);
                }
            }
            for x in 0..w {
                let dst = (row + x) * 4;
                for c in 0..4 {
                    tmp[dst + c] = (sum[c] / diam) as u8;
                }
                let left = (x as isize - radius as isize).clamp(0, (w - 1) as isize) as usize;
                let right = (x as isize + radius as isize + 1).clamp(0, (w - 1) as isize) as usize;
                let li = (row + left) * 4;
                let ri = (row + right) * 4;
                for c in 0..4 {
                    sum[c] = sum[c] + u32::from(buf[ri + c]) - u32::from(buf[li + c]);
                }
            }
        }
        for x in 0..w {
            let mut sum = [0u32; 4];
            for dy in -(radius as isize)..=(radius as isize) {
                let y = dy.clamp(0, (h - 1) as isize) as usize;
                let idx = (y * w + x) * 4;
                for c in 0..4 {
                    sum[c] += u32::from(tmp[idx + c]);
                }
            }
            for y in 0..h {
                let dst = (y * w + x) * 4;
                for c in 0..4 {
                    buf[dst + c] = (sum[c] / diam) as u8;
                }
                let top = (y as isize - radius as isize).clamp(0, (h - 1) as isize) as usize;
                let bot = (y as isize + radius as isize + 1).clamp(0, (h - 1) as isize) as usize;
                let ti = (top * w + x) * 4;
                let bi = (bot * w + x) * 4;
                for c in 0..4 {
                    sum[c] = sum[c] + u32::from(tmp[bi + c]) - u32::from(tmp[ti + c]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blackout_fills_solid_dark_and_secure_blur_is_deterministic_per_seed() {
        let mut img = vec![0u8; 32 * 32 * 4];
        for (i, px) in img.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            px.copy_from_slice(&[(i % 251) as u8, ((i * 7) % 251) as u8, 120, 255]);
        }
        let black =
            redact_patch(&img, 32, 32, (4, 4, 16, 16), RedactMode::BlackOut, 12, 1).unwrap();
        assert_eq!(&black[..4], &[18, 20, 26, 255]);

        let s1 = redact_patch(&img, 32, 32, (4, 4, 24, 24), RedactMode::SecureBlur, 8, 42).unwrap();
        let s2 = redact_patch(&img, 32, 32, (4, 4, 24, 24), RedactMode::SecureBlur, 8, 42).unwrap();
        let s3 = redact_patch(&img, 32, 32, (4, 4, 24, 24), RedactMode::SecureBlur, 8, 99).unwrap();
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
    }
}
