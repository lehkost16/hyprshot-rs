/// Applies mosaic pixelation to `[x0..x0+rw, y0..y0+rh]` inside an RGBA buffer
/// and returns a standalone `(rw, rh)` RGBA patch ready to composite.
pub fn mosaic_patch(
    rgba: &[u8],
    frame_w: u32,
    frame_h: u32,
    region: (u32, u32, u32, u32),
    block_size: u32,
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

    let block = (block_size as usize).clamp(4, 64);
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
            let px = [
                (sr / count) as u8,
                (sg / count) as u8,
                (sb / count) as u8,
                (sa / count) as u8,
            ];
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
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mosaic_patch_averages_blocks_and_clamps_bounds() {
        let mut img = vec![0u8; 16 * 16 * 4];
        for y in 0..16 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                let v = if x < 4 { 40 } else { 200 };
                img[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            }
        }
        let patch = mosaic_patch(&img, 16, 16, (2, 2, 8, 8), 4).unwrap();
        assert_eq!(patch.len(), 8 * 8 * 4);
        // First 4x4 block spans x=2..6: half 40, half 200 => average 120.
        assert_eq!(&patch[..4], &[120, 120, 120, 255]);
        // Second 4x4 block spans x=6..10: all 200.
        assert_eq!(&patch[4 * 4..4 * 4 + 4], &[200, 200, 200, 255]);
        assert!(mosaic_patch(&img, 16, 16, (0, 0, 0, 8), 4).is_none());
    }
}
