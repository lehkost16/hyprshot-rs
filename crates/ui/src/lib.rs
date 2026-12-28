pub mod annotations;
pub mod asr;
pub mod assets;
#[cfg(target_os = "linux")]
pub mod clipboard;
#[cfg(target_os = "macos")]
pub use crate::macos::clipboard;
#[cfg(target_os = "windows")]
pub use crate::windows::clipboard;
pub mod config;
pub mod drag;
pub mod image_save;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod notify;
pub mod ocr;
pub mod ocr_view;
pub mod qr;
pub mod renderer;
pub mod ui;
#[cfg(target_os = "windows")]
pub mod windows;

pub mod window_ext {
    use gpui::Window;

    pub fn configure_capture_overlay(_window: &Window) {
        #[cfg(target_os = "macos")]
        crate::macos::window_ext::configure_capture_overlay(_window);
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::configure_capture_overlay(_window);
    }

    pub fn position_capture_overlay_cloaked(
        _window: &Window,
        _physical_bounds: Option<(i32, i32, i32, i32)>,
    ) {
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::position_capture_overlay_cloaked(_window, _physical_bounds);
    }

    pub fn reveal_capture_overlay(
        _window: &Window,
        _physical_bounds: Option<(i32, i32, i32, i32)>,
    ) {
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::reveal_capture_overlay(_window, _physical_bounds);
    }

    pub fn configure_floating_window(_window: &Window) {
        #[cfg(target_os = "macos")]
        crate::macos::window_ext::configure_floating_window(_window);
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::configure_floating_window(_window);
    }

    pub fn position_floating_window_physical(_window: &Window, _x: i32, _y: i32, _w: i32, _h: i32) {
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::position_floating_window_physical(_window, _x, _y, _w, _h);
    }

    pub fn set_click_through(_window: &Window, _ignore: bool) {
        #[cfg(target_os = "macos")]
        crate::macos::window_ext::set_click_through(_window, _ignore);
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::set_click_through(_window, _ignore);
    }

    pub fn set_input_region(_window: &Window, _rects: Option<&[gpui::Bounds<gpui::Pixels>]>) {
        #[cfg(target_os = "windows")]
        crate::windows::window_ext::set_input_region(_window, _rects);
        #[cfg(not(target_os = "windows"))]
        _window.set_input_region(_rects);
    }

    pub fn match_display_by_bounds(
        displays: &[(f32, f32, f32, f32)],
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    ) -> Option<usize> {
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        displays
            .iter()
            .enumerate()
            .filter_map(|(idx, &(dx, dy, dw, dh))| {
                let ix0 = x.max(dx);
                let iy0 = y.max(dy);
                let ix1 = (x + w).min(dx + dw);
                let iy1 = (y + h).min(dy + dh);
                let overlap = (ix1 - ix0).max(0.0) * (iy1 - iy0).max(0.0);
                let contains_center = cx >= dx && cx < dx + dw && cy >= dy && cy < dy + dh;
                if overlap <= 0.0 && !contains_center {
                    return None;
                }
                let dist = (cx - (dx + dw * 0.5)).powi(2) + (cy - (dy + dh * 0.5)).powi(2);
                Some((dist, idx))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, idx)| idx)
    }

    pub fn resolve_display_id(
        displays: &[std::rc::Rc<dyn gpui::PlatformDisplay>],
        name: &str,
        mon_rect: Option<(f32, f32, f32, f32)>,
    ) -> Option<gpui::DisplayId> {
        if let Some(d) = displays.iter().find(|d| d.name().as_deref() == Some(name)) {
            return Some(d.id());
        }
        // macOS `MacDisplay` leaves `name()` as `None` and stores `CGDirectDisplayID` in `id()`.
        #[cfg(target_os = "macos")]
        if let Some(raw_id) = name
            .strip_prefix("display-")
            .and_then(|s| s.parse::<u32>().ok())
        {
            return displays
                .iter()
                .find(|d| u32::from(d.id()) == raw_id)
                .map(|d| d.id());
        }
        // Windows `WindowsDisplay` leaves `name()` as `None`; match by logical display bounds instead.
        let (x, y, w, h) = mon_rect?;
        let bounds_list: Vec<(f32, f32, f32, f32)> = displays
            .iter()
            .map(|d| {
                let b = d.bounds();
                (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                )
            })
            .collect();
        match_display_by_bounds(&bounds_list, x, y, w, h).map(|idx| displays[idx].id())
    }
}

pub use asr::{AsrLanguage, VoicePreferences};
pub use assets::{EditorAssets, SlateAssets};
pub use config::{
    CaptureRuntimePrefs, EditorPreferences, EditorToolState, StagePreferences, ToolSettings,
    adjust_fps_for_record_format, effective_gif_fps, effective_longshot_fps, gif_quality_params,
    is_gif_format, normalize_file_type_key, normalize_longshot_after_save_key,
    normalize_longshot_direction_key, normalize_record_after_save_key, normalize_record_format_key,
    normalize_record_keys_position_key, normalize_record_quality_key, parse_hotkey_spec,
    video_poster_path,
};
pub use image_save::SavePreferences;
pub use ocr::{OcrModelPreset, OcrPreferences};
pub use ocr_view::{OcrWindowAction, run_ocr_result_window};
pub use ui::theme::{BORDER_LONGSHOT, BORDER_RECORD, BorderColor};
