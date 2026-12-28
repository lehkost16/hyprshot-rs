//! GIF scaling helpers (frames encode directly via `GifSink` + `gifski`).

pub(crate) fn scaled_gif_dimensions(w: usize, h: usize, max_width: usize) -> (usize, usize) {
    if w <= max_width {
        return (w.max(2), h.max(2));
    }
    let scaled_h = ((h as f64 * max_width as f64) / w as f64).round() as usize;
    (max_width, (scaled_h & !1).max(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_gif_dimensions_preserve_aspect_and_cap_width() {
        assert_eq!(scaled_gif_dimensions(800, 600, 1280), (800, 600));
        assert_eq!(scaled_gif_dimensions(2560, 1440, 1280), (1280, 720));
        assert_eq!(scaled_gif_dimensions(2560, 1440, 960), (960, 540));
    }
}
