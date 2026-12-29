use image::{
    ExtendedColorType, ImageEncoder, ImageError,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

/// Returns true when every pixel in `rgba` has alpha == 255.
/// Expects a tightly packed RGBA buffer whose length is a multiple of 4.
pub fn is_opaque(rgba: &[u8]) -> bool {
    let (chunks, rem) = rgba.as_chunks::<4>();
    debug_assert!(rem.is_empty(), "RGBA buffer length must be a multiple of 4");
    rem.is_empty() && chunks.iter().all(|px| px[3] == 255)
}

/// Drops alpha from an already-opaque RGBA buffer into tightly packed RGB bytes.
pub fn rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    let (chunks, rem) = rgba.as_chunks::<4>();
    debug_assert!(rem.is_empty(), "RGBA buffer length must be a multiple of 4");
    let mut rgb = Vec::with_capacity(chunks.len() * 3);
    for px in chunks {
        rgb.extend_from_slice(&px[..3]);
    }
    rgb
}

/// Composites straight-alpha RGBA pixels over solid white so JPEG/PPM outputs never
/// show dark fringes around semi-transparent edges.
pub fn flatten_rgba_to_rgb_over_white(rgba: &[u8]) -> Vec<u8> {
    let (chunks, rem) = rgba.as_chunks::<4>();
    debug_assert!(rem.is_empty(), "RGBA buffer length must be a multiple of 4");
    let mut rgb = Vec::with_capacity(chunks.len() * 3);
    for px in chunks {
        let a = u16::from(px[3]);
        if a == 255 {
            rgb.extend_from_slice(&px[..3]);
        } else {
            let inv = 255 - a;
            let blend = |c: u8| ((u16::from(c) * a + 255 * inv + 127) / 255) as u8;
            rgb.push(blend(px[0]));
            rgb.push(blend(px[1]));
            rgb.push(blend(px[2]));
        }
    }
    rgb
}

/// Encodes RGBA pixels to PNG, automatically dropping the alpha channel to RGB8
/// when all pixels are fully opaque (~25% smaller and faster).
pub fn encode_png_auto(
    rgba: &[u8],
    width: u32,
    height: u32,
    compression: CompressionType,
    filter: FilterType,
) -> Result<Vec<u8>, ImageError> {
    let mut out = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut out, compression, filter);
    if is_opaque(rgba) {
        let rgb = rgba_to_rgb(rgba);
        encoder.write_image(&rgb, width, height, ExtendedColorType::Rgb8)?;
    } else {
        encoder.write_image(rgba, width, height, ExtendedColorType::Rgba8)?;
    }
    Ok(out)
}

/// Converts RGBA pixels into premultiplied little-endian BGRA (Wayland `ARGB8888`).
pub fn rgba_to_premultiplied_bgra(rgba: &[u8]) -> Vec<u8> {
    let (chunks, rem) = rgba.as_chunks::<4>();
    debug_assert!(rem.is_empty(), "RGBA buffer length must be a multiple of 4");
    let mut out = Vec::with_capacity(chunks.len() * 4);
    for px in chunks {
        let a = u16::from(px[3]);
        if a == 255 {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        } else if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let mul = |c: u8| ((u16::from(c) * a + 127) / 255) as u8;
            out.extend_from_slice(&[mul(px[2]), mul(px[1]), mul(px[0]), px[3]]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opaque_png_encodes_as_rgb8_and_transparent_stays_rgba8() {
        let opaque = vec![10, 20, 30, 255, 40, 50, 60, 255];
        let png_rgb =
            encode_png_auto(&opaque, 2, 1, CompressionType::Fast, FilterType::Sub).unwrap();
        // PNG IHDR colour type byte at offset 25: 2 = RGB, 6 = RGBA.
        assert_eq!(png_rgb[25], 2);

        let trans = vec![10, 20, 30, 128, 40, 50, 60, 255];
        let png_rgba =
            encode_png_auto(&trans, 2, 1, CompressionType::Fast, FilterType::Sub).unwrap();
        assert_eq!(png_rgba[25], 6);
    }

    #[test]
    fn flatten_over_white_blends_half_alpha() {
        let rgba = [0, 0, 0, 128, 100, 150, 200, 255];
        let rgb = flatten_rgba_to_rgb_over_white(&rgba);
        assert_eq!(&rgb[..3], &[127, 127, 127]);
        assert_eq!(&rgb[3..6], &[100, 150, 200]);
    }
}
