use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolSettings {
    pub stroke_width: Option<f32>,
    pub stroke_color_rgba: Option<[u8; 4]>,
}

/// Explicit startup preferences, never changed by remembered tool selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPreferences {
    pub marker_pen_straight_mode: bool,
    pub auto_deactivate_tool_after_draw: bool,
    pub active_tool: String,
    pub exit_after_copy: bool,
    pub exit_after_save: bool,
}

impl Default for EditorPreferences {
    fn default() -> Self {
        Self {
            marker_pen_straight_mode: true,
            auto_deactivate_tool_after_draw: false,
            active_tool: "Rectangle".into(),
            exit_after_copy: false,
            exit_after_save: false,
        }
    }
}

/// Default appearance and clipboard-formatting preferences for floating Stage cards and notes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StagePreferences {
    pub default_tint: String,
    pub default_font_size: f32,
    pub default_opacity: f32,
    pub default_monospace: bool,
    pub auto_format_clipboard: bool,
}

impl Default for StagePreferences {
    fn default() -> Self {
        Self {
            default_tint: slate_core::NoteTint::Paper.as_key().to_string(),
            default_font_size: 14.5,
            default_opacity: 1.0,
            default_monospace: false,
            auto_format_clipboard: true,
        }
    }
}

impl StagePreferences {
    pub fn sanitize(&mut self) {
        self.default_tint = slate_core::NoteTint::from_key(&self.default_tint)
            .as_key()
            .to_string();
        if !self.default_font_size.is_finite() {
            self.default_font_size = 14.5;
        }
        self.default_font_size = self.default_font_size.clamp(12.0, 22.0);
        if !self.default_opacity.is_finite() {
            self.default_opacity = 1.0;
        }
        self.default_opacity = self.default_opacity.clamp(0.35, 1.0);
    }

    pub fn note_tint(&self) -> slate_core::NoteTint {
        slate_core::NoteTint::from_key(&self.default_tint)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorToolState {
    pub tool_settings: BTreeMap<String, ToolSettings>,
}

/// Shared capture/recording/longshot preferences edited across Settings, Hub, and Capture Overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureRuntimePrefs {
    pub file_type: String,
    pub record_format: String,
    pub record_quality: String,
    pub record_fps: u32,
    pub record_hide_cursor: bool,
    pub record_audio: bool,
    pub record_show_keys: bool,
    pub record_keys_position: String,
    pub record_after_save: String,
    pub longshot_fps: u32,
    pub longshot_after_save: String,
    pub longshot_direction: String,
}

impl Default for CaptureRuntimePrefs {
    fn default() -> Self {
        Self {
            file_type: "png".to_string(),
            record_format: "mp4".to_string(),
            record_quality: "balanced".to_string(),
            record_fps: 30,
            record_hide_cursor: false,
            record_audio: false,
            record_show_keys: false,
            record_keys_position: "bottom-center".to_string(),
            record_after_save: "save".to_string(),
            longshot_fps: 24,
            longshot_after_save: "save".to_string(),
            longshot_direction: "auto".to_string(),
        }
    }
}

impl CaptureRuntimePrefs {
    pub fn is_gif(&self) -> bool {
        is_gif_format(&self.record_format)
    }

    pub fn set_record_format(&mut self, next_format: &str) {
        let norm = normalize_record_format_key(next_format);
        self.record_format = norm.to_string();
        self.record_fps = adjust_fps_for_record_format(self.record_fps, norm);
    }

    pub fn effective_record_fps(&self) -> u32 {
        if self.is_gif() {
            effective_gif_fps(self.record_fps)
        } else {
            self.record_fps.clamp(24, 60)
        }
    }

    pub fn effective_record_audio(&self) -> bool {
        self.record_audio && !self.is_gif()
    }
}

pub fn is_gif_format(format: &str) -> bool {
    format.trim().eq_ignore_ascii_case("gif")
}

pub fn normalize_file_type_key(value: &str) -> &'static str {
    if value.trim().eq_ignore_ascii_case("jpeg") || value.trim().eq_ignore_ascii_case("jpg") {
        "jpeg"
    } else {
        "png"
    }
}

pub fn normalize_record_format_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "gif" => "gif",
        _ => "mp4",
    }
}

/// Cache path for a video recording's first-frame poster PNG (shared across platforms).
pub fn video_poster_path(video_path: &std::path::Path) -> Option<std::path::PathBuf> {
    let file_name = video_path.file_name()?.to_string_lossy();
    Some(
        slate_core::paths::cache_dir()?
            .join("posters")
            .join(format!("{file_name}.png")),
    )
}

pub fn normalize_record_quality_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "compact" => "compact",
        "high" => "high",
        _ => "balanced",
    }
}

pub fn normalize_record_after_save_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "copy" => "copy",
        "open" => "open",
        _ => "save",
    }
}

pub fn normalize_record_keys_position_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "bottom-left" | "left" | "bl" => "bottom-left",
        "bottom-right" | "right" | "br" => "bottom-right",
        "top-center" | "top" | "tc" => "top-center",
        "top-left" | "tl" => "top-left",
        "top-right" | "tr" => "top-right",
        _ => "bottom-center",
    }
}

pub fn normalize_longshot_after_save_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "copy" => "copy",
        "edit" => "edit",
        "open" => "open",
        _ => "save",
    }
}

pub fn normalize_longshot_direction_key(value: &str) -> &'static str {
    match value.trim().to_ascii_lowercase().as_str() {
        "vertical" => "vertical",
        "horizontal" => "horizontal",
        _ => "auto",
    }
}

/// GIF fps stays in 5..=24; higher video defaults (30/60) map to 15fps without clobbering video fps.
pub fn effective_gif_fps(fps: u32) -> u32 {
    if (5..=24).contains(&fps) { fps } else { 15 }
}

pub fn adjust_fps_for_record_format(current_fps: u32, next_format: &str) -> u32 {
    if is_gif_format(next_format) {
        current_fps
    } else if current_fps < 24 {
        30
    } else {
        current_fps
    }
}

pub fn effective_longshot_fps(fps: u32) -> u32 {
    if fps < 24 { 24 } else { fps.min(60) }
}

/// Maps recording quality tiers to `(gifski_quality, max_gif_width_px)`.
pub fn gif_quality_params(quality: &str) -> (u8, usize) {
    match normalize_record_quality_key(quality) {
        "compact" => (75, 960),
        "high" => (100, 1920),
        _ => (90, 1280),
    }
}

/// Normalizes a hotkey spec (e.g. `"alt+shift+a"`, `"cmd+shift+1"`) into `(modifiers, main_key)`.
pub fn parse_hotkey_spec(spec: &str) -> Option<(Vec<&'static str>, String)> {
    let mut has_ctrl = false;
    let mut has_alt = false;
    let mut has_shift = false;
    let mut has_super = false;
    let mut key: Option<String> = None;

    for raw in spec.split('+') {
        let tok = raw.trim();
        if tok.is_empty() {
            return None;
        }
        if key.is_some() {
            return None;
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => has_ctrl = true,
            "alt" | "option" => has_alt = true,
            "shift" => has_shift = true,
            "cmd" | "command" | "super" | "meta" | "win" => has_super = true,
            other => key = Some(other.to_ascii_lowercase()),
        }
    }

    let main_key = key?;
    let mut mods = Vec::new();
    if has_ctrl {
        mods.push("ctrl");
    }
    if has_alt {
        mods.push("alt");
    }
    if has_shift {
        mods.push("shift");
    }
    if has_super {
        mods.push("super");
    }
    Some((mods, main_key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_preferences_match_expected() {
        let prefs = EditorPreferences::default();
        assert_eq!(prefs.active_tool, "Rectangle");
        assert!(prefs.marker_pen_straight_mode);
        assert!(!prefs.auto_deactivate_tool_after_draw);
        assert!(!prefs.exit_after_copy);
        assert!(!prefs.exit_after_save);
    }

    #[test]
    fn gif_rules_adapt_fps_quality_and_disable_audio() {
        let mut prefs = CaptureRuntimePrefs {
            record_format: "mp4".into(),
            record_fps: 30,
            record_audio: true,
            ..Default::default()
        };
        assert!(prefs.effective_record_audio());
        assert_eq!(prefs.effective_record_fps(), 30);

        // Switching to GIF keeps stored 30fps intact for video roundtrips while encoding at 15fps.
        prefs.set_record_format("gif");
        assert!(prefs.is_gif());
        assert!(!prefs.effective_record_audio());
        assert_eq!(prefs.effective_record_fps(), 15);

        // Picking 10fps in GIF and switching back to MP4 restores a valid video rate (30fps).
        prefs.record_fps = 10;
        assert_eq!(prefs.effective_record_fps(), 10);
        prefs.set_record_format("mp4");
        assert_eq!(prefs.record_fps, 30);
        assert!(prefs.effective_record_audio());

        assert_eq!(gif_quality_params("compact"), (75, 960));
        assert_eq!(gif_quality_params("balanced"), (90, 1280));
        assert_eq!(gif_quality_params("high"), (100, 1920));
    }

    #[test]
    fn stage_preferences_sanitize_invalid_values() {
        let mut prefs = StagePreferences {
            default_tint: "sky".into(),
            default_font_size: 99.0,
            default_opacity: f32::NAN,
            default_monospace: true,
            auto_format_clipboard: false,
        };
        prefs.sanitize();
        assert_eq!(prefs.default_tint, "Sky");
        assert_eq!(prefs.note_tint(), slate_core::NoteTint::Sky);
        assert_eq!(prefs.default_font_size, 22.0);
        assert_eq!(prefs.default_opacity, 1.0);

        prefs.default_tint = "unknown".into();
        prefs.default_font_size = 2.0;
        prefs.default_opacity = 0.1;
        prefs.sanitize();
        assert_eq!(prefs.default_tint, "Paper");
        assert_eq!(prefs.default_font_size, 12.0);
        assert_eq!(prefs.default_opacity, 0.35);
    }

    #[test]
    fn parse_hotkey_spec_normalizes_valid_chords_and_rejects_invalid() {
        assert_eq!(
            parse_hotkey_spec("Option + Shift + A"),
            Some((vec!["alt", "shift"], "a".into()))
        );
        assert_eq!(
            parse_hotkey_spec("cmd+ctrl+1"),
            Some((vec!["ctrl", "super"], "1".into()))
        );
        assert_eq!(
            parse_hotkey_spec("Win+Shift+A"),
            Some((vec!["shift", "super"], "a".into()))
        );
        assert_eq!(parse_hotkey_spec(""), None);
        assert_eq!(parse_hotkey_spec("alt+shift"), None);
        assert_eq!(parse_hotkey_spec("shift+a+alt"), None);
    }
}
