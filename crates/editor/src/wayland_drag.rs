//! Native Wayland cross-app file drag-out (`wl_data_device.start_drag`) with a crisp
//! scale-aligned preview icon under the pointer.

#[cfg(target_os = "linux")]
use gpui::FileDragIcon;
use gpui::Window;
use image::RgbaImage;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(any(target_os = "linux", test))]
const DRAG_ICON_MAX_SIDE: f32 = 148.0;

/// Starts a native file drag for an existing file on disk (Wayland on Linux, NSDraggingSession on macOS).
pub fn begin_file_drag(window: &Window, file_path: &Path, preview: Option<&RgbaImage>) -> bool {
    if !file_path.exists() {
        return false;
    }
    #[cfg(target_os = "macos")]
    let started = crate::macos::drag::begin_file_drag(window, file_path, preview);
    #[cfg(target_os = "windows")]
    let started = crate::windows::drag::begin_file_drag(window, file_path, preview);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let started = {
        let uri = crate::clipboard::file_uri(file_path);
        let uri_list = format!("{uri}\r\n");
        let gnome_list = format!("copy\n{uri}");
        let scale = window.scale_factor().ceil().max(1.0) as u32;
        // Callers pass pre-decoded thumbnails so file drag never blocks the UI thread on disk decode.
        let icon = preview.map(|img| build_drag_icon(img, scale));
        window.start_file_drag(&uri_list, &gnome_list, icon)
    };
    started
}

/// Writes an in-memory image to a clean staged PNG file inside `$XDG_RUNTIME_DIR/hyshot/drag/`
/// (pruning old staged files) and starts a native Wayland file drag immediately.
pub fn stage_and_begin_image_drag(window: &Window, image: &RgbaImage) -> Option<PathBuf> {
    let dir = drag_staging_dir();
    let _ = std::fs::create_dir_all(&dir);
    prune_old_staged(&dir, 8);

    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("hyshot-{stamp}.png"));
    let png = hyshot_kernels::codec::encode_png_auto(
        image.as_raw(),
        image.width(),
        image.height(),
        image::codecs::png::CompressionType::Fast,
        image::codecs::png::FilterType::Sub,
    )
    .ok()?;
    std::fs::write(&path, png).ok()?;
    begin_file_drag(window, &path, Some(image)).then_some(path)
}

fn drag_staging_dir() -> PathBuf {
    dirs::runtime_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("hyshot")
        .join("drag")
}

fn prune_old_staged(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let m = e.metadata().ok()?.modified().ok()?;
            Some((m, p))
        })
        .collect();
    files.sort_by_key(|b| std::cmp::Reverse(b.0));
    for (_, old) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(old);
    }
}

/// Builds a scale-aligned premultiplied BGRA drag icon buffer so Wayland compositors
/// never reject non-divisible buffer sizes under HiDPI scaling.
#[cfg(target_os = "linux")]
pub(crate) fn build_drag_icon(image: &RgbaImage, scale: u32) -> FileDragIcon {
    let scale = scale.max(1);
    let (w, h) = drag_icon_pixels(image.width(), image.height(), scale);
    let resized = image::imageops::thumbnail(image, w, h);
    FileDragIcon {
        width: resized.width(),
        height: resized.height(),
        scale,
        premultiplied_bgra: hyshot_kernels::codec::rgba_to_premultiplied_bgra(resized.as_raw()),
    }
}

#[cfg(any(target_os = "linux", test))]
fn drag_icon_pixels(src_w: u32, src_h: u32, scale: u32) -> (u32, u32) {
    let w = src_w.max(1) as f32;
    let h = src_h.max(1) as f32;
    let fit = (DRAG_ICON_MAX_SIDE / w.max(h)).min(1.0);
    let pts_w = (w * fit).round().max(1.0) as u32;
    let pts_h = (h * fit).round().max(1.0) as u32;
    (pts_w * scale, pts_h * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_icon_dimensions_always_divide_by_scale() {
        for scale in 1..=3 {
            for (sw, sh) in [(1920, 1080), (1000, 333), (80, 40), (1, 1)] {
                let (w, h) = drag_icon_pixels(sw, sh, scale);
                assert_eq!((w % scale, h % scale), (0, 0));
                assert!(w >= scale && h >= scale);
            }
        }
    }
}
